import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { buildDeterministicTarGz, buildDeterministicZip, collectCockpitEntries } from '../../scripts/package-cockpit.mjs';
import { CLI_TOOL_LIST, isCliTool } from '../cli-tools.mjs';
import { inspectOrcaPairing } from '../orca-bridge.mjs';
import { createSentinel } from '../sentinel.mjs';
import { createCockpitServer, listenUrls } from '../server.mjs';
import { createCameraHub } from '../u1-camera.mjs';
import { parseStatus } from '../u1-telemetry.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

function makeTmpDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-pkg-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

async function withServer(t, opts) {
  const server = createCockpitServer(opts);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections?.();
    return new Promise((resolve) => server.close(resolve));
  });
  return { server, base: `http://127.0.0.1:${server.address().port}` };
}

test('package-cockpit collects ESM marker, omits test files, places versioned marker last, and is deterministic', () => {
  const entries = collectCockpitEntries(REPO_ROOT);
  assert.ok(entries.length >= 25, `expected >= 25 cockpit bundle entries, got ${entries.length}`);
  assert.ok(entries.every((e) => !e.name.startsWith('cockpit/test/')), 'must never bundle cockpit/test/*');
  assert.ok(entries.every((e) => e.name !== 'web/dist/media/peel-hero-astra.jpg'), 'unreferenced hero jpg excluded');
  const esmMarker = entries.find((e) => e.name === 'web/dist/package.json');
  assert.ok(esmMarker, 'synthetic web/dist/package.json must be bundled');
  assert.deepEqual(JSON.parse(esmMarker.data.toString('utf8')), { type: 'module' });
  assert.equal(entries.at(-2)?.name, 'web/dist/index.html', 'index.html must be second-to-last');
  assert.match(entries.at(-1)?.name ?? '', /^web\/dist\/\.cockpit-v\d+\.\d+\.\d+$/, 'release marker must be strictly last');
  const tarA = buildDeterministicTarGz(entries);
  const tarB = buildDeterministicTarGz(entries);
  assert.equal(tarA.equals(tarB), true, 'tar.gz output must be byte-deterministic');
  const zipA = buildDeterministicZip(entries);
  const zipB = buildDeterministicZip(entries);
  assert.equal(zipA.equals(zipB), true, 'zip output must be byte-deterministic');

  // Verify USTAR > 100-byte path prefix splitting and > 255-byte rejection.
  const longPath = `${'a'.repeat(80)}/${'b'.repeat(60)}.txt`;
  assert.ok(longPath.length > 100);
  const longTar = buildDeterministicTarGz([{ name: longPath, mode: 0o644, data: Buffer.from('ustar-ok\n') }]);
  assert.ok(longTar.length > 0);
  assert.throws(
    () => buildDeterministicTarGz([{ name: 'x'.repeat(260), mode: 0o644, data: Buffer.alloc(0) }]),
    /USTAR/i,
  );
});

test('Sentinel latches toolhead detach (523-*-46) when a new job starts directly in paused state', async (t) => {
  const gcode = 'G28\nG1 X60 Y60 E2.0 F1200\n';
  const mr = http.createServer((_req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/plain' }).end(gcode);
  });
  await new Promise((resolve) => mr.listen(0, '127.0.0.1', resolve));
  t.after(() => mr.close());

  const sentinel = createSentinel({
    enabled: true,
    demo: false,
    moonrakerBase: `http://127.0.0.1:${mr.address().port}`,
    runEngine: async (action) => {
      if (action === 'verify' || action === 'verify-live') {
        return {
          result: {
            receipt: { receiptId: 'sha256:pre-paused' },
            report: {
              verdict: 'PASS',
              passed: true,
              violations: [],
              advisories: [],
              headPolymers: ['PLA', 'PLA', 'PLA', 'PLA'],
              heads: [{ depositedMm3: 10 }, { depositedMm3: 0 }, { depositedMm3: 0 }, { depositedMm3: 0 }],
            },
            bedMeshCheck: { ok: true, checked: true },
            headContract: { ok: true, mismatches: [] },
          },
        };
      }
      return {
        result: {
          schema: 'drawplate.run-audit/v1',
          verdict: 'VERIFIED',
          passed: true,
          chainSha256: 'sha256:would-seal-if-unlatched',
          telemetry: { hardwareCountersObserved: true },
        },
      };
    },
  });
  t.after(() => sentinel.close());

  // Poll 1: idle standby.
  sentinel.observe(
    parseStatus({
      status: { print_stats: { state: 'standby', filename: '' } },
    }).sample,
  );
  // Poll 2: job started and immediately paused with toolhead detach 0002-0523-0001-0046 inside the 4 s idle window.
  sentinel.observe(
    parseStatus({
      status: {
        print_stats: {
          state: 'paused',
          filename: 'detach-start.gcode',
          print_duration: 1.5,
          total_duration: 2.0,
          filament_used: 0,
          info: { current_layer: 1, total_layer: 2 },
        },
        exception_manager: {
          exceptions: [{ id: 523, index: 1, code: 46, message: 'Toolhead detached on pickup' }],
        },
      },
    }).sample,
  );
  await sentinel.flush();
  assert.equal(sentinel.status().filename, 'detach-start.gcode');
  assert.equal(sentinel.status().registrationAlert?.code, 'SENTINEL_RECOVERY_REGISTRATION_DRIFT');

  // Poll 3: user clears dialog, resumes printing, and completes -> detach stays latched and blocks VERIFIED seal!
  sentinel.observe(
    parseStatus({
      status: {
        print_stats: {
          state: 'printing',
          filename: 'detach-start.gcode',
          print_duration: 10,
          total_duration: 12,
          filament_used: 4.0,
          info: { current_layer: 2, total_layer: 2 },
        },
        exception_manager: { exceptions: [] },
      },
    }).sample,
  );
  sentinel.observe(
    parseStatus({
      status: {
        print_stats: {
          state: 'complete',
          filename: 'detach-start.gcode',
          print_duration: 15,
          total_duration: 17,
          filament_used: 5.0,
          info: { current_layer: 2, total_layer: 2 },
        },
        exception_manager: { exceptions: [] },
      },
    }).sample,
  );
  await sentinel.flush();
  assert.equal(sentinel.status().registrationAlert?.code, 'SENTINEL_RECOVERY_REGISTRATION_DRIFT');
  assert.equal(sentinel.receipt().body.verdict, 'FAILED');
  assert.equal(sentinel.receipt().body.sentinelOverride?.code, 'SENTINEL_RECOVERY_REGISTRATION_DRIFT');
});

test('POST /auth rejects cross-origin Origin headers with 403 before counting lockout attempts, and listenUrls/Range behave per RFC', async (t) => {
  assert.equal(listenUrls('::1', 7894).primary, 'http://[::1]:7894/watch');
  const { base } = await withServer(t, {
    demoMode: true,
    pin: 'correct-pin-8chars',
    roToken: 'ro-token-minimum-16-chars',
  });

  // 6 cross-origin brute-force POSTs from an attacker page must all get 403 and NEVER lock out 127.0.0.1.
  for (let i = 0; i < 6; i += 1) {
    const res = await fetch(`${base}/auth`, {
      method: 'POST',
      headers: {
        Origin: 'https://evil.example',
        'Content-Type': 'application/x-www-form-urlencoded',
      },
      body: 'pin=wrong-pin',
    });
    assert.equal(res.status, 403);
  }

  // Scoped Bearer token and valid local PIN login both still succeed (0 lockout).
  const roRes = await fetch(`${base}/api/status`, {
    headers: { Authorization: 'Bearer ro-token-minimum-16-chars' },
  });
  assert.equal(roRes.status, 200);

  const loginRes = await fetch(`${base}/auth`, {
    method: 'POST',
    headers: {
      Origin: base,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: 'pin=correct-pin-8chars',
  });
  assert.equal(loginRes.status, 200);
  const cookie = loginRes.headers.get('set-cookie')?.split(';')[0] ?? '';

  // RFC 9110 Range end past file length clamps to size - 1 (206) instead of 416, and HEAD / If-Range ignore Range (200).
  const rangeRes = await fetch(`${base}/favicon.svg`, {
    headers: { Cookie: cookie, Range: 'bytes=0-99999999' },
  });
  assert.equal(rangeRes.status, 206);
  assert.match(rangeRes.headers.get('content-range') ?? '', /^bytes 0-\d+\/\d+$/);

  const headRangeRes = await fetch(`${base}/favicon.svg`, {
    method: 'HEAD',
    headers: { Cookie: cookie, Range: 'bytes=0-4' },
  });
  assert.equal(headRangeRes.status, 200);

  const ifRangeRes = await fetch(`${base}/favicon.svg`, {
    headers: { Cookie: cookie, Range: 'bytes=0-4', 'If-Range': '"stale-etag"' },
  });
  assert.equal(ifRangeRes.status, 200);
});

test('inspectOrcaPairing follows Snapmaker_Orca.conf preset_folder across sign-in/sign-out and enforces win32/PATH verifier parity', (t) => {
  const home = makeTmpDir(t);
  const orcaRoot = path.join(home, 'Library', 'Application Support', 'Snapmaker_Orca');
  const defaultProc = path.join(orcaRoot, 'user', 'default', 'process');
  const signedProc = path.join(orcaRoot, 'user', '88442211', 'process');
  fs.mkdirSync(defaultProc, { recursive: true });
  fs.mkdirSync(signedProc, { recursive: true });
  // Give default an older non-Drawplate preset so mtime ranking alone would pick "default".
  fs.writeFileSync(path.join(defaultProc, 'Custom.json'), '{}\n');

  const hookPath = path.join(home, 'orca-postprocess.sh');
  const binDir = path.join(home, 'bin');
  fs.mkdirSync(binDir, { recursive: true });
  const verifier = path.join(binDir, 'custom-drawplate');
  fs.writeFileSync(hookPath, '#!/bin/sh\n', { mode: 0o755 });
  fs.writeFileSync(verifier, '#!/bin/sh\n', { mode: 0o755 });

  const files = {};
  for (const name of ['Drawplate Safe 0.6mm U1.json', 'Drawplate Safe 0.4mm U1.json']) {
    fs.writeFileSync(path.join(signedProc, name), '{}\n');
    files[name] = `sha256:${createHash('sha256').update('{}\n').digest('hex')}`;
  }
  fs.writeFileSync(
    path.join(signedProc, '.drawplate-pair.json'),
    JSON.stringify({ schema: 'drawplate.orca-pair/v1', hookPath, files }),
  );
  fs.writeFileSync(
    path.join(orcaRoot, 'Snapmaker_Orca.conf'),
    '{\n  "app": { "preset_folder": "88442211" }\n}\n# MD5 checksum 0123456789abcdef\n',
  );

  // Bare DRAWPLATE_BIN resolved via PATH + active signed-in account from Snapmaker_Orca.conf.
  const signedIn = inspectOrcaPairing({
    platform: 'darwin',
    homedir: home,
    env: { DRAWPLATE_BIN: 'custom-drawplate', PATH: binDir },
  });
  assert.equal(signedIn.pairedReady, true);
  assert.equal(signedIn.activeAccount, '88442211');
  assert.equal(signedIn.verifierPath, verifier);

  // Sign out or omitted preset_folder in Snapmaker_Orca.conf without user/default directory -> active account is unpaired "default".
  fs.rmSync(path.join(orcaRoot, 'user', 'default'), { recursive: true, force: true });
  fs.writeFileSync(path.join(orcaRoot, 'Snapmaker_Orca.conf'), '{\n  "app": {}\n}\n');
  const signedOut = inspectOrcaPairing({
    platform: 'darwin',
    homedir: home,
    env: { DRAWPLATE_BIN: 'custom-drawplate', PATH: binDir },
  });
  assert.equal(signedOut.pairedReady, false);
  assert.equal(signedOut.activeAccount, 'default');
  assert.match(signedOut.problem ?? '', /"default" is currently active/);

  // Windows requires .exe, .cmd, or .bat rather than arbitrary text files.
  const txtHook = path.join(home, 'hook.txt');
  fs.writeFileSync(txtHook, 'rem not executable\r\n');
  fs.writeFileSync(
    path.join(signedProc, '.drawplate-pair.json'),
    JSON.stringify({ schema: 'drawplate.orca-pair/v1', hookPath: txtHook, files }),
  );
  const winCheck = inspectOrcaPairing({
    platform: 'win32',
    homedir: home,
    env: { DRAWPLATE_ORCA_PROFILE_DIR: signedProc, DRAWPLATE_BIN: verifier },
  });
  assert.equal(winCheck.hookExecutable, false);
});

test('MCP CLI tools expose drawplate_fit_check with optional projectPath and plate', () => {
  assert.equal(isCliTool('drawplate_fit_check'), true);
  const tool = CLI_TOOL_LIST.find((t) => t.name === 'drawplate_fit_check');
  assert.ok(tool);
  assert.ok(tool.inputSchema.properties.projectPath);
  assert.ok(tool.inputSchema.properties.plate);
});

test('Camera lock shares one lock across DNS vs IP spellings and fails closed on an undeletable stale lock', async (t) => {
  const jpeg = Buffer.from([0xff, 0xd8, 0xff, 0xd9]);
  let snapshotHits = 0;
  const cam = http.createServer((req, res) => {
    if (req.url === '/webcam/snapshot.jpg') {
      snapshotHits += 1;
      res.writeHead(200, { 'Content-Type': 'image/jpeg', 'Content-Length': String(jpeg.length) }).end(jpeg);
      return;
    }
    if (req.url === '/webcam/stream.mjpg') {
      res.writeHead(200, { 'Content-Type': 'multipart/x-mixed-replace; boundary=frame' });
      res.write(`--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ${jpeg.length}\r\n\r\n`);
      res.write(jpeg);
      res.write('\r\n--frame\r\n');
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise((resolve) => cam.listen(0, '127.0.0.1', resolve));
  const port = cam.address().port;
  t.after(() => {
    cam.closeAllConnections?.();
    cam.close();
  });

  const lockDir = makeTmpDir(t);
  const fakeLookup = (name, opts, cb) => {
    const addr = name === 'other.example' ? '127.0.0.2' : '127.0.0.1';
    if (typeof opts === 'function') return opts(null, addr, 4);
    if (opts && opts.all) return cb(null, [{ address: addr, family: 4 }]);
    return cb(null, addr, 4);
  };
  const hubDns = createCameraHub({ host: 'printer.local.', port, lockDir, lookup: fakeLookup, idleCloseMs: 500, requestTimeoutMs: 120 });
  const hubIp = createCameraHub({ host: '127.0.0.1', port, lockDir, idleCloseMs: 500, requestTimeoutMs: 120 });
  const hubOtherPrinter = createCameraHub({
    host: '192.168.1.51',
    port,
    lockDir,
    idleCloseMs: 500,
    requestTimeoutMs: 120,
  });
  t.after(() => {
    hubDns.stop();
    hubIp.stop();
    hubOtherPrinter.stop();
  });

  // Hub 1 opens MJPEG stream via DNS ('printer.local.') resolving to 127.0.0.1 -> Hub 2 using IP ('127.0.0.1') shares the lock!
  const viewer = { writeHead() {}, write() {}, end() {}, on() {}, destroy() {} };
  hubDns.addViewer({}, viewer);
  await new Promise((r) => setTimeout(r, 80));
  await assert.rejects(() => hubIp.snapshot(), { code: 'camera-in-use', statusCode: 503 });
  assert.equal(snapshotHits, 0);

  // A separate printer IP ('192.168.1.51') on the same port uses a distinct lock key (not blocked by Printer 1's lock)!
  const lockFilesWhileStreaming = fs.readdirSync(lockDir);
  assert.equal(lockFilesWhileStreaming.length, 1);
  const expectedSameKey = createHash('sha256').update(`127.0.0.1:${port}`).digest('hex').slice(0, 16);
  const expectedOtherKey = createHash('sha256').update(`192.168.1.51:${port}`).digest('hex').slice(0, 16);
  assert.equal(lockFilesWhileStreaming[0], `drawplate-camera-${expectedSameKey}.lock`);
  assert.notEqual(expectedSameKey, expectedOtherKey);
  const [lockFileName] = lockFilesWhileStreaming;
  hubDns.stop();

  // Plant a stale lock inside a read-only directory (POSIX non-root) -> acquire() fails closed without throwing.
  if (process.platform !== 'win32' && typeof process.getuid === 'function' && process.getuid() !== 0) {
    const roDir = path.join(lockDir, 'readonly');
    fs.mkdirSync(roDir);
    const staleLock = path.join(roDir, lockFileName || `drawplate-camera-${expectedSameKey}.lock`);
    fs.writeFileSync(staleLock, JSON.stringify({ pid: 99999999, token: 'stale' }));
    const past = new Date(Date.now() - 60_000);
    fs.utimesSync(staleLock, past, past);
    fs.chmodSync(roDir, 0o500);
    try {
      const hubBlocked = createCameraHub({ host: '127.0.0.1', port, lockDir: roDir, requestTimeoutMs: 120 });
      try {
        await assert.rejects(() => hubBlocked.snapshot(), { code: 'camera-in-use', statusCode: 503 });
      } finally {
        hubBlocked.stop();
      }
    } finally {
      fs.chmodSync(roDir, 0o700);
    }
  }
});
