/**
 * Local Snapmaker Orca Bridge: Discovery, Safe Handoff, and Headless Slice + Verify.
 * Zero npm dependencies (Node.js 20+ built-ins only).
 *
 * Security invariants:
 * - Never runs in --demo mode or when disabled by --no-orca / runtime pause.
 * - Starts programs with fixed argument arrays and shell: false ONLY.
 * - Sanitizes untrusted .3mf project_settings.config (strips post_process) before slicing.
 * - Deletes only the handoff files it named itself, never other files in that folder.
 * - Enforces a synchronous single-flight lock (409 SLICE_BUSY) and cleans temporary dirs in finally.
 * - Only reads installed Orca profiles. Orca is given flattened copies in the slice's own temp folder.
 */

import { execFile, spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { codedError } from './http-util.mjs';
import {
  SETTINGS_ENTRY,
  auditEffectiveSettings,
  brimWidth,
  coreOverflow,
  describeBlocker,
  findPlateTowerSpot,
  findProfilesDir,
  moveTowers,
  projectNozzle,
  projectSettings,
  readSlicedArchive,
  replaceZipEntry,
  resolveSliceProfiles,
  towerFootprint,
} from './orca-slicing.mjs';
import { sliceSetupIssues } from './u1-telemetry.mjs';
import { asBuffer } from './zip.mjs';

/** How long a checked output stays openable by reference, and how many are kept. */
export const CHECKED_TTL_MS = 10 * 60_000;
const MAX_CHECKED_OUTPUTS = 2;
const KILL_GRACE_MS = 1500;
const CLOSE_WAIT_MS = 1000;
/** How long a new slice waits for a cancelled Orca process to exit: the grace period and a margin. */
const PREVIOUS_EXIT_MS = KILL_GRACE_MS + 1500;

export const MAX_HANDOFF_BYTES = 32 * 1024 * 1024;
export const MAX_SLICED_OUTPUT_BYTES = 64 * 1024 * 1024;
export const MAX_HANDOFF_FILES = 10;
export const SLICE_TIMEOUT_MS = 90_000;

function checkTowerConflict(log) {
  // Orca 2.4.3 reports this on stdout. Its stderr may contain only unrelated diagnostics.
  if (/gcode path conflicts found between (?:WipeTower and |[^\r\n]+ and WipeTower\b)/i.test(`${log?.stdout ?? ''}\n${log?.stderr ?? ''}`)) {
    throw codedError(422, 'TOWER_CONFLICT',
      'Snapmaker Orca found a part or support in the path of the prime tower. Move the tower to an open spot and slice again.');
  }
}

export function sanitizeHandoffBase(rawName) {
  const cleaned = path.posix
    .basename(String(rawName || 'drawplate-project.3mf').replace(/\\/g, '/'))
    .replace(/\.gcode\.3mf$/i, '')
    .replace(/\.3mf$/i, '')
    .replace(/[^A-Za-z0-9._-]+/g, '-')
    .replace(/^[-.]+/, '')
    .slice(0, 48)
    .replace(/[-.]+$/, '');
  return cleaned || 'drawplate-project';
}

function defaultIsFile(p, existsSync = fs.existsSync) {
  try {
    return existsSync(p) && fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

function defaultIsDir(p, existsSync = fs.existsSync) {
  try {
    return existsSync(p) && fs.statSync(p).isDirectory();
  } catch {
    return false;
  }
}

/** The version a macOS bundle names in its Info.plist, or null. Nothing is run to find out. */
function bundleVersion(appBundlePath, readFileSync) {
  if (!appBundlePath) return null;
  try {
    const plist = String(readFileSync(path.join(appBundlePath, 'Contents', 'Info.plist'), 'utf8'));
    return /<key>CFBundleShortVersionString<\/key>\s*<string>([^<]+)<\/string>/.exec(plist)?.[1].trim() ?? null;
  } catch {
    return null;
  }
}

/** Where Snapmaker Orca installs itself on each system, in the order they are preferred. */
function defaultInstalls(platform, env, isDir) {
  if (platform === 'darwin') {
    return ['/Applications/Snapmaker Orca.app', path.join(os.homedir(), 'Applications', 'Snapmaker Orca.app')].map(
      (bundle) => ({
        binaryPath: path.join(bundle, 'Contents', 'MacOS', 'Snapmaker_Orca'),
        appBundlePath: () => (isDir(bundle) ? bundle : null),
      })
    );
  }
  let bins;
  if (platform === 'win32') {
    const programFiles = env?.ProgramFiles || 'C:\\Program Files';
    const localAppData = env?.LOCALAPPDATA || '';
    bins = [
      path.join(programFiles, 'Snapmaker Orca', 'snapmaker-orca.exe'),
      path.join(programFiles, 'Snapmaker_Orca', 'snapmaker-orca.exe'),
      localAppData ? path.join(localAppData, 'Programs', 'Snapmaker Orca', 'snapmaker-orca.exe') : '',
    ].filter(Boolean);
  } else {
    const pathDirs = String(env?.PATH || '')
      .split(path.delimiter)
      .filter(Boolean);
    bins = [
      ...pathDirs.map((d) => path.join(d, 'snapmaker-orca')),
      ...pathDirs.map((d) => path.join(d, 'Snapmaker_Orca')),
      '/usr/bin/snapmaker-orca',
      '/usr/local/bin/snapmaker-orca',
      '/opt/snapmaker-orca/snapmaker-orca',
    ];
  }
  return bins.map((binaryPath) => ({ binaryPath, appBundlePath: () => null }));
}

/**
 * Discover installed Snapmaker Orca executable across macOS, Windows, and Linux. `candidates` lists
 * every install found, and `selectionSource` says why the first one is used: `env` for
 * DRAWPLATE_ORCA_BIN, `default` for a standard install path, `none` when there is no install.
 */
export function discoverOrca({
  platform = process.platform,
  env = process.env,
  existsSync = fs.existsSync,
  isFile = (p) => defaultIsFile(p, existsSync),
  isDir = (p) => defaultIsDir(p, existsSync),
  readFileSync = fs.readFileSync,
} = {}) {
  const installs = [];
  const override = String(env?.DRAWPLATE_ORCA_BIN || '').trim();
  const fromEnv = Boolean(override && isFile(override));
  if (fromEnv) {
    const appMatch = platform === 'darwin' ? override.match(/^(.+\.app)\/Contents\/MacOS\/[^/]+$/) : null;
    installs.push({ binaryPath: override, appBundlePath: appMatch ? appMatch[1] : null });
  }
  for (const { binaryPath, appBundlePath } of defaultInstalls(platform, env, isDir)) {
    if (!installs.some((i) => i.binaryPath === binaryPath) && isFile(binaryPath)) {
      installs.push({ binaryPath, appBundlePath: appBundlePath() });
    }
  }
  const chosen = installs[0];
  return {
    available: Boolean(chosen),
    binaryPath: chosen?.binaryPath ?? null,
    appBundlePath: chosen?.appBundlePath ?? null,
    platform,
    candidates: installs.map((install, i) => ({
      path: install.binaryPath,
      version: bundleVersion(install.appBundlePath, readFileSync),
      selected: i === 0,
    })),
    selectionSource: !chosen ? 'none' : fromEnv ? 'env' : 'default',
  };
}

const REQUIRED_PRESETS = ['Drawplate Safe 0.6mm U1.json', 'Drawplate Safe 0.4mm U1.json'];

const UNPAIRED = Object.freeze({
  paired: false,
  pairedReady: false,
  presetsInstalled: false,
  profileDir: null,
  hookReady: false,
  hookExecutable: false,
  verifierReady: false,
  verifierPath: null,
  verifierSource: null,
  problem: null,
});

/**
 * When Orca last wrote a profile in this account, from file times. Drawplate's own files are left
 * out, so that pairing an account does not make it look like the one in use.
 */
function lastUsed(accountDir, { readdirSync, statSync }) {
  let newest = 0;
  for (const folder of ['.', 'process', 'filament', path.join('filament', 'base'), 'machine']) {
    let entries;
    try {
      entries = readdirSync(path.join(accountDir, folder), { withFileTypes: true });
    } catch {
      continue;
    }
    for (const ent of entries) {
      if (ent.isDirectory() || ent.name.startsWith('.') || /^drawplate/i.test(ent.name)) continue;
      try {
        newest = Math.max(newest, statSync(path.join(accountDir, folder, ent.name)).mtimeMs);
      } catch {
        // A file that vanished says nothing.
      }
    }
  }
  return newest;
}

/**
 * Active Snapmaker Orca account configured in `Snapmaker_Orca.conf` (`app.preset_folder`), matching
 * `pair_orca.rs` while tolerating Orca's trailing `# MD5 checksum ...` comment line.
 */
function configuredOrcaAccount(orcaRoot, { existsSync, readFileSync }) {
  const confPath = path.join(orcaRoot, 'Snapmaker_Orca.conf');
  if (!orcaRoot || !existsSync(confPath)) return null;
  try {
    const raw = readFileSync(confPath, 'utf8');
    const end = raw.lastIndexOf('}');
    if (end < 0) return null;
    const conf = JSON.parse(raw.slice(0, end + 1));
    const folderRaw = conf?.app?.preset_folder;
    const folder = typeof folderRaw === 'string' ? folderRaw.trim() : '';
    if (!folder) return { account: 'default', explicit: true };
    if (
      folder === '.' ||
      folder === '..' ||
      folder.includes('/') ||
      folder.includes('\\') ||
      folder.includes(':') ||
      [...folder].some((ch) => ch.charCodeAt(0) < 0x20)
    ) {
      return null;
    }
    return { account: folder, explicit: true };
  } catch {
    return null;
  }
}

/**
 * Check whether `drawplate pair-orca` has installed valid, hash-verified presets. Orca keeps one
 * profile folder per account, preferring `Snapmaker_Orca.conf` (`app.preset_folder`) when present and
 * falling back to recent profile activity. `profiles` lists every account found.
 */
export function inspectOrcaPairing({
  platform = process.platform,
  env = process.env,
  homedir = os.homedir(),
  existsSync = fs.existsSync,
  readFileSync = fs.readFileSync,
  readdirSync = fs.readdirSync,
  statSync = fs.statSync,
} = {}) {
  const runnable = (file) => isRunnable(file, { platform, statSync });
  const accounts = [];
  let configured = null;
  const explicit = String(env?.DRAWPLATE_ORCA_PROFILE_DIR || '').trim();
  if (explicit) {
    accounts.push({ account: path.basename(path.dirname(explicit)), dir: explicit, used: 0 });
  } else {
    let orcaRoot = '';
    if (platform === 'darwin') {
      orcaRoot = path.join(homedir, 'Library', 'Application Support', 'Snapmaker_Orca');
    } else if (platform === 'win32') {
      const appData = env?.APPDATA || path.join(homedir, 'AppData', 'Roaming');
      orcaRoot = path.join(appData, 'Snapmaker_Orca');
    } else {
      const xdg = env?.XDG_CONFIG_HOME || path.join(homedir, '.config');
      orcaRoot = path.join(xdg, 'Snapmaker_Orca');
    }
    configured = configuredOrcaAccount(orcaRoot, { existsSync, readFileSync });
    const root = path.join(orcaRoot, 'user');
    try {
      if (existsSync(root)) {
        for (const ent of readdirSync(root, { withFileTypes: true })) {
          if (!ent.isDirectory()) continue;
          const accountDir = path.join(root, ent.name);
          accounts.push({
            account: ent.name,
            dir: path.join(accountDir, 'process'),
            used: lastUsed(accountDir, { readdirSync, statSync }),
          });
        }
      }
      if (configured?.explicit && !accounts.some((a) => a.account === configured.account)) {
        accounts.push({
          account: configured.account,
          dir: path.join(root, configured.account, 'process'),
          used: 0,
        });
      }
    } catch {
      // Unreadable profile root counts as unpaired.
    }
  }

  /** What the manifest in one process folder proves, or null when there is no usable one. */
  const inspectDir = (dir) => {
    const manifestPath = path.join(dir, '.drawplate-pair.json');
    if (!existsSync(manifestPath)) return null;
    try {
      const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
      if (
        manifest?.schema !== 'drawplate.orca-pair/v1' ||
        !manifest.files ||
        typeof manifest.files !== 'object' ||
        Array.isArray(manifest.files)
      ) {
        return null;
      }
      const allValid = REQUIRED_PRESETS.every((requiredName) => {
        const expectedRaw = manifest.files[requiredName];
        if (typeof expectedRaw !== 'string' || !expectedRaw.trim()) return false;
        const expectedHex = expectedRaw.trim().replace(/^sha256:/i, '').toLowerCase();
        const presetPath = path.join(dir, path.basename(requiredName));
        if (!existsSync(presetPath)) return false;
        return createHash('sha256').update(readFileSync(presetPath)).digest('hex') === expectedHex;
      });
      if (!allValid) return null;
      const hookPath = typeof manifest.hookPath === 'string' && manifest.hookPath.trim() ? manifest.hookPath.trim() : null;
      // A folder or a dangling link at the hook path would fail on every export.
      const hookExecutable = Boolean(hookPath && runnable(hookPath));
      const verifier = hookExecutable ? resolveVerifier(hookPath, { platform, env, runnable }) : null;
      const pairedReady = hookExecutable && verifier !== null;
      return {
        paired: pairedReady,
        pairedReady,
        presetsInstalled: true,
        profileDir: dir,
        hookReady: hookExecutable,
        hookExecutable,
        verifierReady: verifier !== null,
        verifierPath: verifier?.path ?? null,
        verifierSource: verifier?.source ?? null,
        problem: !hookExecutable
          ? 'The post-processing hook is missing or cannot be run.'
          : !verifier
            ? 'The hook cannot find the drawplate verifier.'
            : null,
      };
    } catch {
      // Corrupt manifest counts as unpaired.
      return null;
    }
  };

  const rank = (a) => (a.state?.pairedReady ? 2 : a.state ? 1 : 0);
  const isConfigured = (a) => (configured && a.account === configured.account ? 1 : 0);
  const ranked = accounts
    .map((a) => ({ ...a, state: inspectDir(a.dir) }))
    .sort((a, b) => isConfigured(b) - isConfigured(a) || b.used - a.used || rank(b) - rank(a));
  const [current] = ranked;
  const activeAccount = current?.account ?? null;
  const profiles = ranked.map(({ account, dir, state }) => ({
    account,
    profileDir: dir,
    active: dir === current.dir,
    pairedReady: Boolean(state?.pairedReady),
    presetsInstalled: Boolean(state),
  }));

  if (current?.state) return { ...current.state, activeAccount, profiles };
  if (ranked.some((a) => a.state?.pairedReady)) {
    const why =
      configured && current.account === configured.account
        ? `is currently active`
        : `was used most recently`;
    return {
      ...UNPAIRED,
      activeAccount,
      profileDir: current.dir,
      problem:
        `Another Snapmaker Orca account is paired, but "${current.account}" ${why} and is not. ` +
        `Run drawplate pair-orca --profile-dir "${current.dir}".`,
      profiles,
    };
  }
  return { ...(ranked.find((a) => a.state)?.state ?? UNPAIRED), activeAccount, profiles };
}

function isRunnable(file, { platform, statSync }) {
  try {
    const stat = statSync(file);
    return stat.isFile() && (platform === 'win32' ? /\.(?:exe|cmd|bat)$/i.test(file) : (stat.mode & 0o111) !== 0);
  } catch {
    return false;
  }
}

/** The `drawplate` the hook would run: DRAWPLATE_BIN, beside the hook, PATH, then a local build. */
function resolveVerifier(hookPath, { platform, env, runnable }) {
  const exe = platform === 'win32' ? 'drawplate.exe' : 'drawplate';
  const beside = path.dirname(hookPath);
  const chosen = String(env?.DRAWPLATE_BIN || '').trim().replace(/^"(.*)"$/, '$1');
  const pathDirs = String(env?.PATH || '')
    .split(platform === 'win32' ? ';' : ':')
    .filter(Boolean);
  const envPathCandidates =
    chosen && !chosen.includes('/') && !chosen.includes('\\')
      ? pathDirs.flatMap((dir) =>
          platform === 'win32' && !/\.(?:exe|cmd|bat)$/i.test(chosen)
            ? [
                { source: 'env', path: path.join(dir, chosen) },
                { source: 'env', path: path.join(dir, `${chosen}.exe`) },
              ]
            : [{ source: 'env', path: path.join(dir, chosen) }]
        )
      : [];
  const candidates = [
    chosen && { source: 'env', path: chosen },
    ...envPathCandidates,
    { source: 'sibling', path: path.join(beside, '..', exe) },
    { source: 'sibling', path: path.join(beside, exe) },
    ...pathDirs.map((dir) => ({ source: 'path', path: path.join(dir, exe) })),
    { source: 'build', path: path.join(beside, '..', 'target', 'release', exe) },
    { source: 'build', path: path.join(beside, '..', 'target', 'debug', exe) },
  ];
  return candidates.find((c) => c && runnable(c.path)) || null;
}

/**
 * Run a program and settle only once it has exited. A cancel asks it to stop, then forces it after a
 * grace period, so nothing is cleared away under a process that is still writing. `forceSignal` is
 * for shutdown, which cannot wait out that period: it kills at once.
 */
export function defaultExecFileAsync(file, args, { signal, forceSignal, ...opts } = {}) {
  return new Promise((resolve, reject) => {
    let force = null;
    const kill = () => child.kill('SIGKILL');
    const stop = () => {
      child.kill('SIGTERM');
      force = setTimeout(() => child.kill('SIGKILL'), KILL_GRACE_MS);
      force.unref?.();
    };
    const child = execFile(file, args, { ...opts, killSignal: 'SIGKILL', shell: false }, (err, stdout, stderr) => {
      clearTimeout(force);
      signal?.removeEventListener('abort', stop);
      forceSignal?.removeEventListener('abort', kill);
      if (err) {
        err.stdout = stdout;
        err.stderr = stderr;
        reject(err);
      } else {
        resolve({ stdout, stderr });
      }
    });
    if (signal?.aborted) stop();
    else signal?.addEventListener('abort', stop, { once: true });
    if (forceSignal?.aborted) kill();
    else forceSignal?.addEventListener('abort', kill, { once: true });
  });
}

/**
 * Start a desktop app and leave it running. It resolves once the app has started, sets no time
 * limit, and does not keep this process alive.
 */
export function launchDetached(file, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(file, args, { detached: true, stdio: 'ignore', shell: false });
    child.once('error', reject);
    child.once('spawn', () => {
      child.unref();
      resolve();
    });
  });
}

/** Exactly the names `handoffName` produces, so nobody else's file can match by accident. */
const HANDOFF_NAME = /^drawplate-[A-Za-z0-9._-]+-[0-9a-f]{6}(\.gcode)?\.3mf$/;

function handoffName(rawName, ext) {
  const stem = sanitizeHandoffBase(rawName);
  const owned = stem.startsWith('drawplate-') ? stem : `drawplate-${stem}`;
  return `${owned}-${randomBytes(3).toString('hex')}${ext}`;
}

function ensureSafeDir(dirPath) {
  fs.mkdirSync(dirPath, { recursive: true, mode: 0o700 });
  const stat = fs.lstatSync(dirPath);
  if (!stat.isDirectory() || stat.isSymbolicLink()) {
    throw codedError(500, 'UNSAFE_HANDOFF_DIR', 'Handoff directory is not a safe local folder.');
  }
}

function pruneOldHandoffs(dirPath) {
  try {
    const entries = fs
      .readdirSync(dirPath, { withFileTypes: true })
      .filter((e) => e.isFile() && !e.isSymbolicLink() && HANDOFF_NAME.test(e.name))
      .map((e) => {
        const full = path.join(dirPath, e.name);
        const st = fs.lstatSync(full);
        return { full, mtimeMs: st.mtimeMs };
      })
      .sort((a, b) => b.mtimeMs - a.mtimeMs);
    for (const stale of entries.slice(MAX_HANDOFF_FILES)) {
      try {
        fs.unlinkSync(stale.full);
      } catch {
        // Best-effort cleanup of old handoffs.
      }
    }
  } catch {
    // Ignore pruning errors.
  }
}

export function createOrcaBridge({
  enabled = true,
  demo = false,
  runEngine,
  getLiveContext = () => ({ bedMesh: null, nozzleMm: null, polymers: null, sentinelEnabled: false }),
  refreshLiveContext = async () => {},
  execFileFn = defaultExecFileAsync,
  launchFn = launchDetached,
  discoverFn = discoverOrca,
  pairFn = inspectOrcaPairing,
  handoffDir = path.join(os.homedir(), 'drawplate-handoff'),
  timeoutMs = SLICE_TIMEOUT_MS,
  platform = process.platform,
  profilesDirFn = findProfilesDir,
  now = Date.now,
} = {}) {
  const cliDisabled = !enabled;
  let userEnabled = true;
  /** The abort controller of the slice that holds the single-flight lock, or null. */
  let activeSliceAbort = null;
  /** Settles when the Orca process last started for a slice has exited. */
  let orcaExit = null;
  const activeOpens = new Set();
  // Running slices and their temp folders, so that shutdown can end both.
  const slices = new Set();
  const workDirs = new Set();
  const shutdown = new AbortController();
  /** Outputs that passed, by reference, so opening one does not upload it through the browser again. */
  const checkedOutputs = new Map();
  let closed = false;

  function disabledBy() {
    if (demo) return 'demo';
    if (cliDisabled) return 'cli';
    if (!userEnabled) return 'user';
    return null;
  }

  function isEnabled() {
    return disabledBy() === null;
  }

  function status() {
    const live = getLiveContext();
    if (demo) {
      return {
        ok: true,
        available: false,
        binaryPath: null,
        candidates: [],
        selectionSource: 'none',
        paired: false,
        enabled: false,
        sentinelEnabled: false,
        sliceBusy: false,
        disabledBy: 'demo',
      };
    }
    const disc = discoverFn();
    const pair = pairFn();
    return {
      ok: true,
      available: Boolean(disc?.available),
      binaryPath: disc?.binaryPath || null,
      candidates: disc?.candidates ?? [],
      selectionSource: disc?.selectionSource ?? 'none',
      // True only when an export would really be checked: presets, a runnable hook and its verifier.
      paired: Boolean(pair?.paired),
      pairedReady: Boolean(pair?.pairedReady ?? pair?.paired),
      presetsInstalled: Boolean(pair?.presetsInstalled ?? pair?.paired),
      hookExecutable: Boolean(pair?.hookExecutable ?? pair?.paired),
      verifierReady: Boolean(pair?.verifierReady ?? pair?.paired),
      verifierPath: pair?.verifierPath ?? null,
      pairingProblem: pair?.problem ?? null,
      profiles: (pair?.profiles ?? []).map(({ account, active, pairedReady, presetsInstalled }) => ({
        account,
        active,
        pairedReady,
        presetsInstalled,
      })),
      enabled: isEnabled(),
      sentinelEnabled: Boolean(live?.sentinelEnabled),
      sliceBusy: activeSliceAbort !== null,
      disabledBy: disabledBy(),
    };
  }

  function setEnabled(next) {
    if (demo) {
      throw codedError(409, 'DEMO_MODE', 'Orca bridge is unavailable in demo mode.');
    }
    if (cliDisabled && next) {
      throw codedError(409, 'CLI_DISABLED', 'Orca bridge was disabled at server startup (--no-orca).');
    }
    userEnabled = Boolean(next);
    if (!userEnabled) abortActive();
    return status();
  }

  /** Cancel running work for good. Switching the bridge back on does not revive it. */
  function abortActive() {
    activeSliceAbort?.abort();
    for (const controller of activeOpens) controller.abort();
  }

  /** Sanitizing takes a while, so ask again before anything is written or started. */
  function assertStillWanted(...signals) {
    if (closed) throw codedError(503, 'SERVER_CLOSING', 'Server is shutting down.');
    const why = disabledBy();
    if (why) throw codedError(409, 'ORCA_DISABLED', `Snapmaker Orca bridge is paused (${why}).`);
    if (signals.some((signal) => signal?.aborted)) {
      throw codedError(409, 'ORCA_CANCELLED', 'This request was cancelled before Snapmaker Orca started.');
    }
  }

  async function open(request) {
    const controller = new AbortController();
    activeOpens.add(controller);
    try {
      return await openWith(request, controller.signal);
    } finally {
      activeOpens.delete(controller);
    }
  }

  function dropChecked(ref) {
    clearTimeout(checkedOutputs.get(ref)?.timer);
    checkedOutputs.delete(ref);
  }

  function pruneChecked() {
    for (const [ref, held] of checkedOutputs) if (held.expires <= now()) dropChecked(ref);
    while (checkedOutputs.size > MAX_CHECKED_OUTPUTS) dropChecked(checkedOutputs.keys().next().value);
  }

  function keepChecked(bytes) {
    const ref = randomBytes(16).toString('hex');
    // An output can be 64 MB, so it goes when its time is up, not when somebody next asks.
    const timer = setTimeout(() => dropChecked(ref), CHECKED_TTL_MS);
    timer.unref();
    checkedOutputs.set(ref, { bytes, expires: now() + CHECKED_TTL_MS, timer });
    pruneChecked();
    return ref;
  }

  async function openWith({ bytes: sent, ref = null, name = 'drawplate-project.3mf', signal = null }, paused) {
    assertStillWanted();
    pruneChecked();
    const held = ref === null ? null : checkedOutputs.get(ref);
    if (ref !== null && !held) {
      throw codedError(410, 'CHECKED_OUTPUT_EXPIRED', 'That checked file is no longer held. Slice it again, or save it and open the saved copy.');
    }
    // A held output was made here and is bounded by the slice output cap, so no upload cap applies.
    const bytes = held ? held.bytes : sent;
    if (!bytes || bytes.length === 0) throw codedError(400, 'EMPTY_BODY', 'Empty .3mf request body.');
    if (!held && bytes.length > MAX_HANDOFF_BYTES) {
      throw codedError(413, 'PAYLOAD_TOO_LARGE', `Archive exceeds ${MAX_HANDOFF_BYTES} byte limit.`);
    }

    const disc = discoverFn();
    if (!disc?.available || !disc.binaryPath) {
      throw codedError(503, 'ORCA_NOT_FOUND', 'Snapmaker Orca was not found on this computer.');
    }

    let safeBytes;
    let isSliced = false;
    try {
      const { result } = await runEngine('sanitize-3mf', { bytes });
      safeBytes = asBuffer(result.sanitized);
      isSliced = result.kind === 'sliced_3mf';
    } catch (err) {
      throw codedError(422, 'INVALID_3MF', err instanceof Error ? err.message : 'Invalid .3mf archive.');
    }

    // Nothing below waits until the launch itself, so one check here covers the write as well.
    assertStillWanted(paused, signal);

    ensureSafeDir(handoffDir);
    const ext = isSliced || /\.gcode\.3mf$/i.test(String(name || '')) ? '.gcode.3mf' : '.3mf';
    const filename = handoffName(name, ext);
    const destPath = path.join(handoffDir, filename);

    try {
      fs.writeFileSync(destPath, safeBytes, { flag: 'wx', mode: 0o600 });
      pruneOldHandoffs(handoffDir);
    } catch (err) {
      throw codedError(500, 'HANDOFF_WRITE_FAILED', err instanceof Error ? err.message : 'Could not write handoff file.');
    }

    try {
      if (platform === 'darwin' && disc.appBundlePath) {
        // `open` hands the file to Launch Services and exits at once, so a time limit is safe.
        await execFileFn('/usr/bin/open', ['-a', disc.appBundlePath, destPath], { timeout: 15_000 });
      } else {
        // Here the child process is Orca itself, so it must outlive this request.
        await launchFn(disc.binaryPath, [destPath]);
      }
    } catch (err) {
      throw codedError(502, 'ORCA_LAUNCH_FAILED', `Could not launch Snapmaker Orca: ${err instanceof Error ? err.message : String(err)}`);
    }

    return { ok: true, filename, launched: true };
  }

  /**
   * A cancelled slice frees the lock before its Orca process has gone, so the next one waits here
   * and two never run side by side.
   */
  async function previousOrcaExit(signal) {
    if (!orcaExit) return;
    let timer = null;
    let stopWaiting = null;
    const exited = await Promise.race([
      orcaExit.then(() => true),
      new Promise((resolve) => {
        stopWaiting = () => resolve(false);
        timer = setTimeout(stopWaiting, PREVIOUS_EXIT_MS);
        signal.addEventListener('abort', stopWaiting, { once: true });
      }),
    ]);
    clearTimeout(timer);
    signal.removeEventListener('abort', stopWaiting);
    assertStillWanted(signal);
    if (!exited) throw codedError(409, 'SLICE_BUSY', 'The cancelled slice is still stopping. Try again in a moment.');
  }

  /** A connected U1, or one already read, owes this slice a printer comparison. */
  const comparesPrinter = (context) => Boolean(context?.u1Connected) || context?.liveHeads !== undefined;

  /**
   * The cached printer context, read again when it expired during the slice (reading a large
   * output blocks the polls). The age limit stays with `getLiveContext`: this only asks for a
   * newer reading, and without one the comparison is held.
   */
  async function currentContext(before, signal) {
    let context = getLiveContext();
    // A poll that was under way during the block can time out, so there is one retry.
    for (let tries = 0; tries < 2 && comparesPrinter(before) && context?.liveHeads === undefined; tries += 1) {
      await Promise.resolve(refreshLiveContext()).catch(() => {});
      assertStillWanted(signal);
      context = getLiveContext();
    }
    return context;
  }

  function sliceVerify(request) {
    const run = runSlice(request);
    const done = () => slices.delete(run);
    slices.add(run);
    run.then(done, done);
    return run;
  }

  async function runSlice({ bytes, autoPatch = false, nozzleMm = null, polymers = null, inferredMaterials, signal = null }) {
    assertStillWanted();
    if (activeSliceAbort !== null) throw codedError(409, 'SLICE_BUSY', 'A slice is already running.');
    if (!bytes || bytes.length === 0) throw codedError(400, 'EMPTY_BODY', 'Empty .3mf request body.');
    if (bytes.length > MAX_HANDOFF_BYTES) {
      throw codedError(413, 'PAYLOAD_TOO_LARGE', `Archive exceeds ${MAX_HANDOFF_BYTES} byte limit.`);
    }

    const disc = discoverFn();
    if (!disc?.available || !disc.binaryPath) {
      throw codedError(503, 'ORCA_NOT_FOUND', 'Snapmaker Orca was not found on this computer.');
    }

    // Acquire single-flight lock synchronously before any await!
    const t0 = performance.now();
    const controller = new AbortController();
    activeSliceAbort = controller;
    // A cancelled slice frees the lock at once. It keeps its own folder until Orca has exited.
    const release = () => {
      if (activeSliceAbort === controller) activeSliceAbort = null;
    };
    controller.signal.addEventListener('abort', release, { once: true });
    const gone = () => controller.abort();
    if (signal?.aborted) gone();
    else signal?.addEventListener('abort', gone, { once: true });
    let workDir = null;
    try {
      let safeBytes;
      try {
        const { result } = await runEngine('sanitize-3mf', { bytes });
        if (result.kind !== 'project_3mf') {
          throw new Error('Expected an unsliced project .3mf archive.');
        }
        safeBytes = asBuffer(result.sanitized);
      } catch (err) {
        throw codedError(422, 'INVALID_3MF', err instanceof Error ? err.message : 'Invalid .3mf project archive.');
      }
      assertStillWanted(controller.signal);

      const initial = getLiveContext();
      let settings = projectSettings(safeBytes);
      // The nozzle asked for, else the one the project is set up for, else the one on the printer.
      const target = nozzleMm ?? projectNozzle(settings) ?? initial?.nozzleMm;
      if (target !== 0.4 && target !== 0.6) {
        throw codedError(422, 'NOZZLE_UNKNOWN', 'Choose a 0.4 or 0.6 mm nozzle: neither the project nor the printer says which.');
      }
      const profiles = resolveSliceProfiles(profilesDirFn(disc), target, settings);

      workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-slice-'));
      workDirs.add(workDir);
      fs.chmodSync(workDir, 0o700);
      const write = (name, content) => {
        const file = path.join(workDir, name);
        fs.writeFileSync(file, content, { flag: 'wx', mode: 0o600 });
        return file;
      };
      const machinePath = write('machine.json', JSON.stringify(profiles.machine));
      const processPath = write('process.json', JSON.stringify(profiles.process));
      const brim = brimWidth(settings.prime_tower_brim_width);
      // Orca's own data folder, so that a headless slice leaves the user's and an open window's alone.
      const dataDir = path.join(workDir, 'orca-data');
      fs.mkdirSync(dataDir, { mode: 0o700 });
      fs.chmodSync(dataDir, 0o700);
      const outputName = 'output.gcode.3mf';
      const outputPath = path.join(workDir, outputName);

      const slice = async (inputPath) => {
        fs.rmSync(outputPath, { force: true });
        await previousOrcaExit(controller.signal);
        try {
          const run = execFileFn(
            disc.binaryPath,
            [
              '--datadir', dataDir,
              '--load-settings', `${machinePath};${processPath}`,
              ...(brim === null ? [] : ['--prime-tower-brim-width', String(brim)]),
              '--slice', '0', '--arrange', '0', '--outputdir', workDir, '--export-3mf', outputName, inputPath,
            ],
            {
              cwd: workDir,
              windowsHide: true,
              timeout: timeoutMs,
              maxBuffer: 4 * 1024 * 1024,
              signal: controller.signal,
              forceSignal: shutdown.signal,
            }
          );
          orcaExit = Promise.resolve(run).then(
            () => {},
            () => {}
          );
          checkTowerConflict(await run);
        } catch (err) {
          if (controller.signal.aborted) throw codedError(409, 'ORCA_CANCELLED', 'The slice was cancelled.');
          if (err?.killed || err?.code === 'ABORT_ERR' || err?.signal === 'SIGTERM') {
            throw codedError(504, 'SLICE_TIMEOUT', 'Snapmaker Orca slicing timed out.');
          }
          if (err?.code === 'TOWER_CONFLICT') throw err;
          checkTowerConflict(err);
          const detail = String(err?.stderr || err?.message || 'Unknown Orca error').trim().slice(0, 280);
          throw codedError(502, 'SLICE_FAILED', `Snapmaker Orca failed to slice this project: ${detail}`);
        }
        assertStillWanted(controller.signal);

        let outStat;
        try {
          outStat = fs.lstatSync(outputPath);
        } catch {
          throw codedError(502, 'SLICE_NO_OUTPUT', 'Snapmaker Orca exited without creating output.gcode.3mf.');
        }
        if (!outStat.isFile() || outStat.isSymbolicLink() || outStat.size <= 0) {
          throw codedError(502, 'SLICE_BAD_OUTPUT', 'Snapmaker Orca produced an invalid output file.');
        }
        if (outStat.size > MAX_SLICED_OUTPUT_BYTES) {
          throw codedError(413, 'SLICE_OUTPUT_TOO_LARGE', 'Sliced output archive exceeds 64 MiB limit.');
        }
        return fs.readFileSync(outputPath);
      };

      let slicedBytes = await slice(write('input.3mf', safeBytes));
      let plates = readSlicedArchive(slicedBytes);

      // An in-bounds tower can still cross the part. Check both the original and the rerun.
      const moves = new Map();
      for (const plate of plates) {
        const spot = plate.tower && (plate.towerConflict || coreOverflow(towerFootprint(plate))) ? findPlateTowerSpot(plate) : null;
        if (spot) moves.set(plate.plate, spot);
      }
      if (moves.size) {
        settings = moveTowers(settings, plates, moves);
        const moved = replaceZipEntry(safeBytes, SETTINGS_ENTRY, Buffer.from(JSON.stringify(settings)));
        slicedBytes = await slice(write('input-moved.3mf', moved));
        plates = readSlicedArchive(slicedBytes);
      }
      const blocked = plates
        .filter((p) => p.tower && (p.towerConflict || coreOverflow(towerFootprint(p))))
        .map((p) => {
          const bounds = towerFootprint(p);
          const overflowMm = coreOverflow(bounds);
          const message = overflowMm
            ? describeBlocker(p.plate, bounds, overflowMm, p.skirtMargin > 0)
            : `The prime tower on plate ${p.plate} is too close to a part or its supports. Move it to an open spot in Snapmaker Orca and slice again.`;
          return { plate: p.plate, bounds, overflowMm, message };
        });
      // Orca can take longer than a printer reading stays fresh, so ask again
      // before checking the output.
      const live = await currentContext(initial, controller.signal);
      let verified;
      try {
        const res = await runEngine('verify-slice', {
          bytes: slicedBytes,
          autoPatch: Boolean(autoPatch),
          nozzleMm: target,
          polymers: polymers ?? live?.polymers ?? undefined,
          inferredMaterials: polymers ? inferredMaterials : live?.polymers ? 'live' : undefined,
          // Filaments chosen by hand have no stand-ins in them.
          unloadedHeads: polymers ? undefined : live?.unloadedHeads,
          bedMesh: live?.bedMesh ?? null,
          liveHeads: live?.liveHeads,
        }, { disposable: true });
        verified = res.result;
      } catch (err) {
        // An engine timeout or crash says nothing about the file, so it keeps its own status.
        const status = err?.statusCode >= 500 ? err.statusCode : 422;
        throw codedError(status, 'SLICE_UNSUPPORTED', err instanceof Error ? err.message : String(err));
      }

      // A blocked tower or a setting that did not take can only lower the answer, never raise it.
      const audit = auditEffectiveSettings({
        plates,
        settings,
        profiles,
        nozzleMm: target,
        printerNozzleMm: live?.nozzleMm,
        polymers,
        interfacePlates: verified.interfacePlates,
      });
      // A file check stands on its own only with no U1 connected. A connected one that
      // gives no fresh reading, or is lost during the slice, cannot count as a match.
      let issues = verified.setupIssues ?? [];
      if (comparesPrinter(initial) || comparesPrinter(live)) {
        // The retries above are already spent when there is still no reading.
        const latest = live?.liveHeads === undefined ? live : await currentContext(live, controller.signal);
        if (!latest?.liveHeads || !live?.liveHeads ||
            (initial?.liveHeads !== undefined && initial.linkSession !== live.linkSession) ||
            latest.linkSession !== live.linkSession) {
          issues = [{
            id: 'printerReading', plate: null, ok: false, critical: true,
            detail: 'Check the U1 connection and slice again for a fresh printer reading.',
          }];
        } else if (!issues.length) {
          issues = sliceSetupIssues(verified.requirements ?? [], { liveHeads: latest.liveHeads });
        }
      }
      for (const issue of issues) {
        audit.ok = false;
        audit.checks.push(issue);
        if (!audit.blocking.includes(issue.id)) audit.blocking.push(issue.id);
        if (!audit.drift.includes(issue.id)) audit.drift.push(issue.id);
      }
      const verdict = blocked.length
        ? 'FAIL'
        : verified.verdict === 'PASS' && audit.blocking.length
          ? 'INCOMPLETE'
          : verified.verdict;
      const output = verdict === 'PASS' && verified.output3mf ? asBuffer(verified.output3mf) : null;
      const plateCount = verified.plateInfo?.plateCount ?? verified.plates?.length ?? null;
      const elapsedMs = Number((performance.now() - t0).toFixed(1));
      return {
        ok: true,
        verdict,
        receipt: verified.receipt,
        report: verified.report,
        bedMeshCheck: verified.bedMeshCheck,
        patched: Boolean(verified.patched),
        output3mfBase64: output ? output.toString('base64') : null,
        // Nothing is held after close(), which has already let go of everything.
        checkedRefId: output && !closed ? keepChecked(output) : null,
        // Every plate is checked here, and `report` is the worst one's.
        checkedScope: 'all_plates',
        plateIndex: verified.plateInfo?.plate ?? null,
        plateCount,
        // With several plates, say which one that is and list them all.
        ...(verified.plates?.length > 1 ? { plateInfo: verified.plateInfo, plates: verified.plates } : {}),
        effectiveSettingsAudit: audit,
        ...(issues.length ? { setupIssue: (plateCount > 1 && issues[0].plate ? `Plate ${issues[0].plate}. ` : '') + issues[0].detail } : {}),
        movedPrimeTowers: [...moves.keys()],
        placementBlockers: blocked,
        elapsedMs,
      };
    } finally {
      release();
      signal?.removeEventListener('abort', gone);
      if (workDir) {
        removeWorkDir(workDir);
      }
    }
  }

  function removeWorkDir(dir) {
    workDirs.delete(dir);
    try {
      fs.rmSync(dir, { recursive: true, force: true });
    } catch {
      // Best-effort temp cleanup.
    }
  }

  /**
   * Stop everything now. Resolves when running slices have cleared up after themselves, and after a
   * second at most, so that a slow engine check cannot hold the process open or leave its folder.
   */
  async function close() {
    closed = true;
    abortActive();
    shutdown.abort();
    for (const ref of [...checkedOutputs.keys()]) dropChecked(ref);
    let timer = null;
    await Promise.race([
      Promise.allSettled([...slices]),
      new Promise((resolve) => {
        timer = setTimeout(resolve, CLOSE_WAIT_MS);
      }),
    ]);
    clearTimeout(timer);
    for (const dir of [...workDirs]) removeWorkDir(dir);
  }

  return { status, open, sliceVerify, setEnabled, close };
}
