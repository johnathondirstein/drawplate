/**
 * Direct-Send Auto-Sentinel & Automatic Proof-of-Print Sealer.
 * Zero npm dependencies (Node.js 20+ built-ins only).
 *
 * Security invariants:
 * - Strictly READ-ONLY against the configured Snapmaker U1 Moonraker origin (GET only, redirect: 'error').
 * - Never sends control commands to the printer; on FAIL, advises the user to tap Pause on the U1 screen.
 * - Never runs in --demo mode or when disabled by --no-sentinel / runtime pause / user disconnect.
 * - Uses run generation tokens so stale async downloads or audits can never cross print runs.
 */

import path from 'node:path';
import { codedError, deadline, getOk, httpError, readBody } from './http-util.mjs';
import {
  ACTIVE_STATES,
  blockingContractFinding,
  combineVerdict,
  createJobMeshTracker,
  evaluateBedMesh,
  evaluatePreprintHomingPhase,
  evaluateRecoveryRegistrationDrift,
  headContractVerdict,
  isToolheadDetachException,
  liveHeadStates,
  polymerFamily,
  serializeTelemetryRow,
} from './u1-telemetry.mjs';

export const DEFAULT_MAX_GCODE_BYTES = 16 * 1024 * 1024;
export const DEFAULT_DOWNLOAD_TIMEOUT_MS = 30_000;
export const DEFAULT_MAX_TELEMETRY_ROWS = 20_000;

const TERMINAL_STATES = new Set(['complete', 'cancelled', 'error']);
/** Float jitter only: a print clock that goes back at all belongs to another run (9 s to 8 s too). */
const CLOCK_JITTER_S = 0.01;
const PROGRESS_DROP_PCT = 1;
/** How far two readings of one job's start time may differ before they describe two jobs. */
const START_DRIFT_S = 0.25;
const MAX_TAIL_ROWS = 500;
const MAX_CRITICAL_ALERTS = 100;
export const UNCONFIRMED_CONTINUITY = 'UNCONFIRMED_CONTINUITY_AFTER_GAP';
/** The engine takes all four filaments or none, so an unloaded bay holds the stock U1's. */
const STOCK_POLYMERS = ['PLA', 'PETG', 'PLA', 'TPU'];

/**
 * An official Snapmaker tag names the exact product, and the engine has its own limits for each one.
 * Everything else is only known by its family. A bare "TPU" tag has no hardness, so it keeps the
 * stricter family limit.
 */
function bayPolymer(bay) {
  const family = polymerFamily(bay?.material);
  const { official, vendor } = bay?.rfid ?? {};
  if (!family || official !== true || (vendor && !/^snapmaker$/i.test(vendor))) return family;
  const name = String(bay.material).trim().replace(/^snapmaker\s+/i, '');
  // The engine does not know the name CPE, only that it prints like PETG.
  return /^tpu$/i.test(name) || /\bcpe/i.test(name) ? family : `Snapmaker ${name}`;
}

/**
 * The nozzle and filaments the printer reports. A bay with no filament does not cost the other heads
 * theirs: it takes the stock filament and is listed in `unloadedHeads` (1 to 4), so the engine worker
 * can use what the file says for that head. A loaded bay with an unknown filament still gives none.
 */
export function deriveLivePolicyHint(bays) {
  if (!Array.isArray(bays) || bays.length !== 4) return { nozzleMm: undefined, polymers: undefined };
  // The bays that report a size agree on one, or there is none. A bay that reports nothing (often an
  // unused one) does not take the size from the others: the head contract names every head the file
  // prints with whose size is missing. A size from an earlier reply confirms nothing.
  const sizes = new Set(
    bays.filter((b) => b?.nozzleSource !== 'stale-cache').map((b) => b?.nozzleMm).filter((n) => n === 0.4 || n === 0.6)
  );
  const nozzleMm = sizes.size === 1 ? [...sizes][0] : undefined;
  const mapped = bays.map(bayPolymer);
  const unloadedHeads = [1, 2, 3, 4].filter((head) => {
    const bay = bays[head - 1];
    return !mapped[head - 1] && (bay?.feed === 'empty' || bay?.filamentDetected === false);
  });
  const usable =
    unloadedHeads.length < 4 &&
    mapped.every((p, i) => p || unloadedHeads.includes(i + 1)) &&
    // The engine takes filaments only with a nozzle size.
    nozzleMm !== undefined;
  if (!usable) return { nozzleMm, polymers: undefined };
  const polymers = mapped.map((p, i) => p ?? STOCK_POLYMERS[i]);
  return unloadedHeads.length ? { nozzleMm, polymers, unloadedHeads } : { nozzleMm, polymers };
}

const finite = (v) => (Number.isFinite(v) ? v : null);

/** When the printing job started, on the printer's own clock. It stays put for as long as one job runs. */
const startClock = (sample) =>
  ACTIVE_STATES.has(sample.state) && Number.isFinite(sample.eventTime) && Number.isFinite(sample.totalS)
    ? sample.eventTime - sample.totalS
    : null;

/** What one job has shown so far. A reading that leaves a value out does not erase it. */
function noteSeen(last, sample) {
  const base = last && last.file === sample.file ? last : { file: sample.file };
  const read = {
    printS: finite(sample.printS),
    layer: finite(sample.layer),
    progressPct: finite(sample.progressPct),
    sizeBytes: sample.fileSizeBytes > 0 ? sample.fileSizeBytes : null,
    startClock: startClock(sample),
  };
  return { ...base, ...Object.fromEntries(Object.entries(read).filter(([, v]) => v !== null)) };
}

/**
 * Why an active reading cannot belong to the job seen before under the same name, or null. Only the
 * print clock, progress, layer and file size are used: none of them goes back within one job.
 */
export function jobBoundary(last, sample) {
  if (!last || !sample.file || last.file !== sample.file || !ACTIVE_STATES.has(sample.state)) return null;
  if (sample.fileSizeBytes > 0 && last.sizeBytes && sample.fileSizeBytes !== last.sizeBytes) return 'file-size';
  if (Number.isFinite(sample.printS) && sample.printS < last.printS - CLOCK_JITTER_S) return 'print-clock';
  if (Number.isFinite(sample.progressPct) && last.progressPct - sample.progressPct > PROGRESS_DROP_PCT) return 'progress';
  if (Number.isFinite(sample.layer) && sample.layer < last.layer) return 'layer';
  return null;
}

/** True or false when the printer's clocks say whether this is the same job, or null when they cannot. */
function sameStart(last, sample) {
  const now = startClock(sample);
  if (now === null || !Number.isFinite(last?.startClock)) return null;
  return Math.abs(now - last.startClock) <= START_DRIFT_S;
}

/** Nothing has been laid down yet, so a job first seen now has not printed anything unwatched. */
const nothingPrintedYet = (sample) =>
  Number.isFinite(sample.filamentUsed) && sample.filamentUsed <= 0.1 && !(sample.layer >= 1);

/** Validate and percent-encode a Moonraker gcodes path segment by segment. */
export function encodeMoonrakerGcodePath(rawFilename) {
  const s = String(rawFilename || '');
  if (!s || s.length > 512 || !s.isWellFormed()) return null;
  if (/[\x00-\x1f\x7f\\]/.test(s)) return null;
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(s)) return null;
  const trimmed = s.replace(/^\/+/, '');
  if (!trimmed) return null;
  const segments = trimmed.split('/');
  if (segments.some((seg) => seg === '' || seg === '.' || seg === '..')) return null;
  return segments.map((seg) => encodeURIComponent(seg)).join('/');
}

/**
 * One read-only GET of a file under gcodes, refusing redirects and anything over `maxBytes`.
 * Errors carry the HTTP status that a route may answer with.
 */
export async function fetchGcode({ moonrakerBase, encodedPath, maxBytes, signal, fetchImpl = fetch, cap = 'read' }) {
  const res = await getOk(fetchImpl, `${moonrakerBase}/server/files/gcodes/${encodedPath}`, signal, (status) =>
    httpError(status === 404 ? 404 : 502, `Moonraker returned HTTP ${status} for job file.`));
  if (Number(res.headers?.get?.('content-length')) > maxBytes) {
    await res.body?.cancel?.();
    throw httpError(413, `Job file exceeds ${maxBytes} byte ${cap} cap.`);
  }
  return readBody(res, maxBytes, () => httpError(413, `Job file exceeded ${maxBytes} byte ${cap} stream cap.`));
}

function registrationFailure(alert, violationCount) {
  return {
    state: 'fail',
    verdict: 'FAIL',
    violationCount: Math.max(1, violationCount),
    topViolation: { line: 0, code: alert.code, detail: alert.detail },
    registrationAlert: alert,
  };
}

/** The verdict on the file alone, before this printer's mesh and spools are taken into account. */
const staticVerdictOf = (result) => result?.staticVerdict ?? result?.report?.verdict ?? 'INVALID';

/** Why the loaded spools cannot print this file, or null when they can or when nobody knows. */
function contractViolation(contract) {
  if (headContractVerdict(contract) !== 'FAIL') return null;
  const finding = blockingContractFinding(contract);
  return {
    line: 0,
    code: String(finding?.code || 'HEAD_CONTRACT_MISMATCH'),
    detail: String(
      finding?.detail ||
        finding?.title ||
        contract.assignmentSolver?.summary ||
        'The loaded spools do not match the heads this file uses.'
    ),
  };
}

/**
 * The auditor only compares the job file with the telemetry. `VERIFIED` also needs a passing file,
 * matching spools, a mesh that covers Layer 1, the hardware counters, and no alert during the run.
 * A failure of one of these makes the seal `FAILED`, and a gap makes it `INCOMPLETE`. The chain hash
 * still commits to the engine's own verdict, so keep that too.
 */
function sealAudit(audit, runRef) {
  const { verification: done, latchedCriticalAlert: alert, rows, unconfirmed } = runRef;
  const meshCheck = runRef.latchedMeshFailure ? runRef.failedMeshCheck : done?.bedMeshCheck ?? null;
  const contract = done?.result.headContract ?? null;
  const fileVerdict = done ? staticVerdictOf(done.result) : null;
  const failures = [
    alert,
    topViolationFromReport(null, meshCheck),
    contractViolation(contract),
    (fileVerdict === 'FAIL' || fileVerdict === 'INVALID') &&
      (topViolationFromReport(done.result.report) ?? {
        code: 'STATIC_CHECK_FAILED',
        detail: 'The job file did not pass its own check.',
      }),
    // The auditor reads only the rows that were kept, so a fault in a dropped row is raised here.
    rows.omitted > 0 &&
      runRef.exceptions.size > 0 && {
        code: 'PRINTER_EXCEPTION',
        detail: `The printer reported an exception during the print: ${[...runRef.exceptions].join(', ')}.`,
      },
  ].filter(Boolean);
  const gaps = [
    unconfirmed && { code: UNCONFIRMED_CONTINUITY, detail: unconfirmed },
    rows.omitted > 0 && {
      code: 'TELEMETRY_COVERAGE_TRUNCATED',
      detail: `The print record is incomplete: ${rows.total - rows.omitted} readings kept and ${rows.omitted} left out.`,
    },
    !done && { detail: 'The check at the start of the print did not finish.' },
    fileVerdict === 'INCOMPLETE' && { detail: 'The job file could not be checked completely.' },
    done && typeof meshCheck?.ok !== 'boolean' && { detail: 'No bed mesh was confirmed to cover Layer 1.' },
    done &&
      headContractVerdict(contract) === 'INCOMPLETE' && {
        detail: runRef.contractNote || 'The loaded spools could not be compared with the job file.',
      },
    !audit.telemetry?.hardwareCountersObserved && { detail: 'The printer did not report its feed error counters.' },
  ].filter(Boolean);
  const disclosed = {
    ...(runRef.connectionGaps || unconfirmed
      ? {
          sentinelContinuity: {
            connectionGaps: runRef.connectionGaps,
            continuityConfirmed: !unconfirmed,
            reason: unconfirmed,
          },
        }
      : {}),
    ...(unconfirmed ? { identityConfirmed: false, continuityConfirmed: false } : {}),
    ...(rows.omitted > 0 ? { coverage: coverageOf(runRef) } : {}),
  };
  if (!failures.length && !gaps.length) return { ...audit, ...disclosed };

  const engineFailed = audit.passed === false && audit.verdict === 'FAILED';
  const failed = failures.length > 0 || engineFailed;
  const sealed = {
    ...audit,
    ...disclosed,
    verdict: failed ? 'FAILED' : 'INCOMPLETE',
    passed: false,
    ...(alert ? { registrationAlert: alert } : {}),
    ...(meshCheck ? { bedMeshCheck: meshCheck } : {}),
  };
  const findings = [
    ...(Array.isArray(audit.findings) ? audit.findings : []),
    ...[...failures, ...gaps].map((f) => f.detail),
  ];
  if (engineFailed) return { ...sealed, findings };
  return {
    ...sealed,
    findings,
    sentinelOverride: {
      code: failures[0]?.code ?? gaps[0]?.code ?? 'EVIDENCE_INCOMPLETE',
      engineVerdict: audit.verdict ?? null,
      enginePassed: Boolean(audit.passed),
      note: `Sentinel ${failed ? 'failed' : 'could not verify'} this run after the engine audit. chainSha256 covers engineVerdict.`,
    },
  };
}

/** How much of the run the telemetry given to the auditor covers. Times are Unix seconds. */
function coverageOf({ rows, criticalAlerts }) {
  const seconds = (iso) => (iso ? Date.parse(iso) / 1000 : null);
  return {
    capturedRows: rows.total - rows.omitted,
    omittedRows: rows.omitted,
    firstTs: seconds(rows.firstAt),
    lastTs: seconds(rows.lastAt),
    firstOmittedTs: seconds(rows.firstOmittedAt),
    criticalAlerts: [...criticalAlerts.values()],
  };
}

function topViolationFromReport(report, bedMeshCheck) {
  const first = Array.isArray(report?.violations) ? report.violations[0] : null;
  if (first) {
    return {
      line: Number(first.line || 0),
      code: String(first.code || 'VIOLATION'),
      detail: String(first.detail || ''),
    };
  }
  if (bedMeshCheck && bedMeshCheck.ok === false) {
    return {
      line: 0,
      code: bedMeshCheck.reason === 'outside-pei' ? 'LAYER1_OUTSIDE_PEI' : 'LAYER1_OUTSIDE_BED_MESH',
      detail:
        bedMeshCheck.reason === 'outside-pei'
          ? 'Layer 1 extends into the Textured PEI plate edge/notch keepout zone.'
          : 'Layer 1 extends outside the active probed bed mesh area.',
    };
  }
  return null;
}

/** Everything the status says about one job. None of it may outlive that job. */
const NO_JOB = Object.freeze({
  filename: null,
  receiptId: null,
  verdict: null,
  staticVerdict: null,
  violationCount: null,
  topViolation: null,
  bedMeshOk: null,
  bedMeshCheck: null,
  headContractOk: null,
  headContractNote: null,
  registrationAlert: null,
  corexyDrift: null,
  checkedAt: null,
  timing: null,
  sealedReceipt: null,
  finalOutcome: null,
  retried: false,
  error: null,
});

/** A print Sentinel joined midway. It is never downloaded or sealed, but alerts still latch. */
function coldRun(file, printS) {
  return { file, lastPrintS: printS ?? null, detachLatched: false, detachAt: null, latchedCriticalAlert: null };
}

export function createSentinel({
  enabled = true,
  demo = false,
  moonrakerBase = '',
  runEngine,
  fetchImpl = fetch,
  now = () => new Date(),
  maxGcodeBytes = DEFAULT_MAX_GCODE_BYTES,
  downloadTimeoutMs = DEFAULT_DOWNLOAD_TIMEOUT_MS,
  maxTelemetryRows = DEFAULT_MAX_TELEMETRY_ROWS,
} = {}) {
  const cliDisabled = !enabled;
  let userEnabled = true;
  let connected = !demo;
  let closed = false;
  let initialized = false;
  let generation = 0;
  let prevState = null;
  let lastObservedFile = '';
  let lastObservedPrintS = null;
  let lastSample = null;
  /** What the job under observation has shown, for telling it from the next one. */
  let seen = null;
  /** True from a failed status read until the next good one. */
  let connectionGap = false;
  /** A job that began while the printer could not be read, after printing had started. */
  let startUnwatched = false;
  let coldSkipped = null;

  let activeRun = null;
  let activeAbort = null;
  /** Downloads that only compare the job file again. Nobody needs them once the job is dropped. */
  const rechecks = new Set();
  let auditing = false;
  let fullSealedReceipt = null;
  let pendingWork = Promise.resolve();
  const meshes = createJobMeshTracker();
  let lastMesh = null;
  let homingCheck = null;

  /** Full path of the job `current` describes, or null when it describes none. */
  let shownFile = null;

  let current = {
    enabled: !demo && !cliDisabled,
    state: demo || cliDisabled ? 'paused' : 'idle',
    ...NO_JOB,
  };

  function disabledBy() {
    if (demo) return 'demo';
    if (cliDisabled) return 'cli';
    if (!connected) return 'disconnected';
    if (!userEnabled) return 'user';
    return null;
  }

  function isActive() {
    return !closed && disabledBy() === null && Boolean(moonrakerBase);
  }

  function abortActive(reasonState = 'paused') {
    generation += 1;
    activeAbort?.abort();
    activeAbort = null;
    for (const controller of rechecks) controller.abort();
    activeRun = null;
    auditing = false;
    current = {
      ...current,
      enabled: isActive(),
      state: reasonState,
    };
  }

  /** Drop the shown job, its seal, and any check or audit still running for it. */
  function forgetJob() {
    abortActive(isActive() ? 'idle' : 'paused');
    fullSealedReceipt = null;
    shownFile = null;
    current = { ...current, ...NO_JOB };
  }

  function showColdJob(file) {
    shownFile = file;
    current = { ...current, ...NO_JOB, filename: path.posix.basename(file), timing: 'unknown' };
  }

  function setEnabled(next) {
    if (demo) {
      throw codedError(409, 'DEMO_MODE', 'Sentinel is unavailable in demo mode.');
    }
    if (cliDisabled && next) {
      throw codedError(409, 'CLI_DISABLED', 'Sentinel was disabled at startup (--no-sentinel).');
    }
    // Already on: whatever is being recorded carries on. Starting over here would drop the readings
    // so far, and any detach among them, from a run that could then seal as VERIFIED.
    if (next && userEnabled) return status();
    userEnabled = Boolean(next);
    if (!userEnabled) {
      abortActive('paused');
    } else {
      if (ACTIVE_STATES.has(prevState) && lastObservedFile) {
        coldSkipped = coldRun(lastObservedFile, lastObservedPrintS);
        if (shownFile !== lastObservedFile) showColdJob(lastObservedFile);
        // Pausing Sentinel does not verify the plate, so this print keeps its alert.
        coldSkipped.latchedCriticalAlert = current.registrationAlert;
        coldSkipped.detachLatched = Boolean(current.registrationAlert?.detachLatched);
      }
      const resumed = current.registrationAlert ? 'fail' : 'idle';
      current = { ...current, enabled: isActive(), state: connected ? resumed : 'paused', error: null };
    }
    return status();
  }

  function setConnected(next) {
    connected = Boolean(next);
    // Jobs may come and go while disconnected, so nothing seen or shown before still applies.
    initialized = false;
    coldSkipped = null;
    prevState = null;
    lastObservedFile = '';
    lastObservedPrintS = null;
    lastSample = null;
    seen = null;
    connectionGap = false;
    startUnwatched = false;
    homingCheck = null;
    forgetJob();
  }

  /**
   * A status read failed. Whatever happens before the next good one is unknown: the job may be paused,
   * cancelled or replaced. Nothing already sealed is erased, but it is now history.
   */
  function noteConnectionGap() {
    if (!initialized || connectionGap) return;
    connectionGap = true;
    if (current.sealedReceipt) {
      current = { ...current, sealedReceipt: { ...current.sealedReceipt, historical: true } };
    }
    if (activeRun && !activeRun.auditStarted && !activeRun.pendingAudit) activeRun.connectionGaps += 1;
  }

  /** From here on this run can never be sealed VERIFIED, and its preflight PASS no longer stands. */
  function markUnconfirmed(runRef, reason) {
    if (runRef.unconfirmed) return;
    runRef.unconfirmed = reason;
    if (runRef === activeRun) applyContinuity(runRef);
  }

  function applyContinuity(runRef) {
    if (!runRef.unconfirmed || current.state === 'fail') return;
    if (current.verdict === 'PASS') current = { ...current, state: 'warn', verdict: 'INCOMPLETE' };
  }

  /** After a gap, read the job file again: other bytes mean the check no longer describes this job. */
  function recheckIdentity(runRef) {
    const work = (async () => {
      await runRef.download;
      if (runRef !== activeRun || !isActive()) return;
      const limit = deadline(downloadTimeoutMs);
      rechecks.add(limit.controller);
      let same = null;
      try {
        const bytes = await fetchGcode({
          moonrakerBase,
          encodedPath: encodeMoonrakerGcodePath(runRef.file),
          maxBytes: maxGcodeBytes,
          signal: limit.signal,
          fetchImpl,
          cap: 'Sentinel',
        });
        if (runRef.gcodeBytes) same = runRef.gcodeBytes.equals(bytes);
      } catch {
        // Unreadable stays unknown.
      } finally {
        limit.clear();
        rechecks.delete(limit.controller);
      }
      if (same !== true) {
        markUnconfirmed(
          runRef,
          same === false
            ? 'The job file on the printer changed while the printer could not be read.'
            : 'The job file could not be compared again after the printer could not be read.'
        );
      }
    })();
    // Two gaps close together start two of these, and the audit has to wait for both.
    runRef.recheck = Promise.all([runRef.recheck, work]);
    pendingWork = Promise.all([pendingWork, work]);
  }

  /** The job file and the readings are many MB. Once a run is over and sealed, nothing reads them again. */
  function releaseEvidence(runRef) {
    runRef.gcodeBytes = null;
    runRef.rows.head = [];
    runRef.rows.tail = [];
  }

  async function runCompletionAudit(gen, runRef) {
    try {
      await sealRun(gen, runRef);
    } finally {
      await runRef.recheck;
      releaseEvidence(runRef);
    }
  }

  async function sealRun(gen, runRef) {
    if (gen !== generation || !isActive()) return;
    if (!runRef.sealable || runRef.hadCancelOrError) return;
    if (!runRef.gcodeBytes) {
      current = { ...current, finalOutcome: 'INCOMPLETE' };
      return;
    }
    auditing = true;
    try {
      await runRef.recheck;
      if (gen !== generation || !isActive()) return;
      const rows = [...runRef.rows.head, ...runRef.rows.tail];
      const bytes = runRef.gcodeBytes;
      runRef.gcodeBytes = null;
      const { result: engineAudit } = await runEngine('audit-run', {
        bytes,
        telemetryBytes: Buffer.from(rows.map((r) => JSON.stringify(r)).join('\n') + '\n', 'utf8'),
        nozzleMm: runRef.policyHint.nozzleMm,
        polymers: runRef.policyHint.polymers,
        inferredMaterials: runRef.policyHint.polymers ? 'live' : undefined,
        unloadedHeads: runRef.policyHint.unloadedHeads,
        // The auditor matches this against the filename in the telemetry rows.
        expectedFilename: runRef.file,
        ...(runRef.rows.omitted > 0 ? { coverage: coverageOf(runRef) } : {}),
      }, { disposable: true });
      if (gen !== generation || !isActive()) return;
      const latched = runRef.latchedCriticalAlert;
      const audit = sealAudit(engineAudit, runRef);
      fullSealedReceipt = audit;
      current = {
        ...current,
        ...(latched ? registrationFailure(latched, current.violationCount ?? 0) : {}),
        finalOutcome: audit.verdict ?? 'INCOMPLETE',
        sealedReceipt: {
          schema: audit.schema || 'drawplate.run-audit/v1',
          verdict: audit.verdict,
          chainSha256: audit.chainSha256,
          passed: Boolean(audit.passed),
          ...(connectionGap ? { historical: true } : {}),
        },
      };
    } catch (err) {
      if (gen !== generation) return;
      current = {
        ...current,
        finalOutcome: 'INCOMPLETE',
        error: err instanceof Error ? err.message : 'Run audit failed.',
      };
    } finally {
      if (gen === generation) auditing = false;
    }
  }

  /**
   * Publish the pre-flight result. A latched registration alert always outranks it, and a failed
   * Layer-1 mesh check stays failed for the whole run, even if a later mesh reading would pass.
   */
  function publishVerification(runRef) {
    const { result, bedMeshCheck: latestCheck } = runRef.verification;
    if (latestCheck?.ok === false) {
      runRef.latchedMeshFailure = true;
      runRef.failedMeshCheck = latestCheck;
    }
    const bedMeshCheck = runRef.latchedMeshFailure ? runRef.failedMeshCheck : latestCheck;
    // Worked out here from its three parts, so a later mesh can never drop the spools' answer.
    const contract = result.headContract ?? null;
    const spools = contractViolation(contract);
    const staticVerdict = staticVerdictOf(result);
    const verdict = combineVerdict(staticVerdict, bedMeshCheck ?? { ok: null }, contract);
    // 'before-layer-1' needs evidence: layer 0, or no filament used. A layer nobody reported is not 0.
    const { latestLayer: layer, latestFilamentUsed: used } = runRef;
    const dry = used !== null && used <= 0.1;
    const timing =
      layer >= 1 ? 'late' : (layer === 0 && (used === null || dry)) || (layer === null && dry) ? 'before-layer-1' : 'unknown';
    const state = verdict === 'PASS' ? 'pass' : verdict === 'INCOMPLETE' ? 'warn' : 'fail';
    const violationCount =
      Number(result.report?.totalViolationCount || 0) + (bedMeshCheck?.ok === false ? 1 : 0) + (spools ? 1 : 0);
    current = {
      ...current,
      enabled: true,
      filename: path.posix.basename(runRef.file),
      receiptId: result.receipt?.receiptId || null,
      ...(runRef.latchedCriticalAlert
        ? registrationFailure(runRef.latchedCriticalAlert, violationCount)
        : { state, verdict, violationCount, topViolation: topViolationFromReport(result.report, bedMeshCheck) ?? spools }),
      staticVerdict,
      bedMeshOk: bedMeshCheck?.ok ?? null,
      bedMeshCheck: bedMeshCheck ?? null,
      headContractOk: { PASS: true, FAIL: false }[headContractVerdict(contract)] ?? null,
      headContractNote: result.headContractNote ?? null,
      checkedAt: now().toISOString(),
      timing,
      error: null,
    };
    runRef.contractNote = result.headContractNote ?? null;
    applyContinuity(runRef);
  }

  /** Adaptive leveling finishes after the pre-flight, so check Layer 1 again on the real mesh. */
  function recheckBedMesh(runRef) {
    const mesh = meshes.state().certified;
    const done = runRef.verification;
    // Only the probed area matters here, so a routine re-read of the same mesh changes nothing.
    const area = (m) => m && String([m.min, m.max]);
    if (!done || !mesh || area(mesh) === area(done.mesh)) return;
    const bedMeshCheck = evaluateBedMesh(done.result.report?.layer1BoundsMm, mesh);
    runRef.verification = { ...done, mesh, bedMeshCheck };
    publishVerification(runRef);
  }

  async function downloadAndVerify(gen, runRef) {
    let fetched;
    runRef.download = new Promise((resolve) => (fetched = resolve));
    const before = runRef.gcodeBytes;
    const encoded = encodeMoonrakerGcodePath(runRef.file);
    if (!encoded) {
      if (gen === generation) {
        current = {
          ...current,
          state: runRef.latchedCriticalAlert ? 'fail' : 'error',
          error: 'Printer reported an invalid job filename.',
        };
      }
      fetched();
      return;
    }
    const limit = deadline(downloadTimeoutMs);
    activeAbort = limit.controller;
    try {
      const gcodeBytes = await fetchGcode({
        moonrakerBase,
        encodedPath: encoded,
        maxBytes: maxGcodeBytes,
        signal: limit.signal,
        fetchImpl,
        cap: 'Sentinel',
      });
      if (gen !== generation || !isActive()) return;
      // A retry that reads other bytes than the first check did has not checked what started.
      if (before && !before.equals(gcodeBytes)) markUnconfirmed(runRef, 'The job file on the printer changed during this print.');
      runRef.gcodeBytes = gcodeBytes;
      fetched();

      const mesh = meshes.state().certified;
      const { result } = await runEngine('verify-live', {
        bytes: gcodeBytes,
        nozzleMm: runRef.policyHint.nozzleMm,
        polymers: runRef.policyHint.polymers,
        unloadedHeads: runRef.policyHint.unloadedHeads,
        bedMesh: mesh && { min: mesh.min, max: mesh.max, profileName: mesh.profileName },
        liveHeads: runRef.liveHeads,
      });
      if (gen !== generation || !isActive()) return;

      runRef.verification = { result, mesh, bedMeshCheck: result.bedMeshCheck ?? null };
      publishVerification(runRef);
      // The fresh mesh may have arrived while the engine was busy.
      recheckBedMesh(runRef);
    } catch (err) {
      if (gen !== generation || !isActive()) return;
      current = {
        ...current,
        enabled: true,
        state: runRef.latchedCriticalAlert ? 'fail' : 'error',
        filename: path.posix.basename(runRef.file),
        error: err instanceof Error ? err.message : 'Direct-Send Sentinel check failed.',
      };
    } finally {
      limit.clear();
      fetched();
      if (activeAbort === limit.controller) activeAbort = null;
      runRef.checkDone = true;
    }
    // The print ended while the check was still running. Its answer decides the seal, so it waited.
    if (runRef.pendingAudit && !runRef.auditStarted) {
      runRef.auditStarted = true;
      await runCompletionAudit(gen, runRef);
    }
  }

  /** The spools and nozzles as they are now. Null heads tell the engine that nobody knows. */
  function loadoutOf(bays) {
    return {
      policyHint: deriveLivePolicyHint(bays),
      liveHeads: Array.isArray(bays) && bays.length === 4 ? liveHeadStates(bays) : null,
    };
  }

  function createRun(sample, liveContext, { sealable }) {
    // Any adaptive mesh active right now was probed for an earlier job.
    lastMesh = liveContext?.bedMesh ?? null;
    meshes.startJob(lastMesh);
    return {
      file: sample.file,
      sealable,
      lastPrintS: sample.printS,
      latestLayer: finite(sample.layer),
      latestFilamentUsed: sample.filamentUsed ?? null,
      ...loadoutOf(liveContext?.bays),
      gcodeBytes: null,
      download: null,
      recheck: null,
      verification: null,
      checkDone: false,
      rows: { head: [], tail: [], total: 0, omitted: 0, firstAt: null, lastAt: null, firstOmittedAt: null },
      exceptions: new Set(),
      criticalAlerts: new Map(),
      connectionGaps: 0,
      unconfirmed: null,
      contractNote: null,
      hadCancelOrError: false,
      pendingAudit: false,
      auditStarted: false,
      detachLatched: false,
      detachAt: null,
      baselineOrigin: null,
      baselineLocked: false,
      latchedCriticalAlert: null,
      latchedMeshFailure: false,
      failedMeshCheck: null,
    };
  }

  /** Give the run a fresh generation, so nothing still under way for an older one can land. */
  function beginCheck(runRef) {
    generation += 1;
    runRef.gen = generation;
    activeAbort?.abort();
    activeAbort = null;
    activeRun = runRef;
    shownFile = runRef.file;
    runRef.checkDone = false;
    runRef.verification = null;
  }

  function startNewRun(sample, liveContext) {
    fullSealedReceipt = null;
    auditing = false;
    const runRef = createRun(sample, liveContext, { sealable: true });
    beginCheck(runRef);
    current = { ...NO_JOB, enabled: true, state: 'checking', filename: path.posix.basename(sample.file) };
    if (startUnwatched) {
      runRef.unconfirmed = 'This print began while the printer could not be read, so its start was not watched.';
      startUnwatched = false;
    }
    latchDetach(runRef, sample);
    recordRow(runRef, sample, trackCoreXY(runRef, sample));
    pendingWork = downloadAndVerify(runRef.gen, runRef);
  }

  /**
   * Keep the start of the run and its latest rows within `maxTelemetryRows`. What falls between is
   * counted, critical events in it are kept, and a run with anything left out is never VERIFIED.
   */
  function recordRow(runRef, sample, drift) {
    const at = now().toISOString();
    const row = serializeTelemetryRow({ ...sample, corexyOrigin: resolveSampleOrigin(sample) }, at, {
      registrationAlert: runRef.latchedCriticalAlert,
      corexyDriftMm: drift?.distanceMm ?? null,
    });
    const { rows } = runRef;
    const tailCap = Math.min(MAX_TAIL_ROWS, Math.max(1, Math.floor(maxTelemetryRows / 10)));
    rows.total += 1;
    rows.firstAt ??= at;
    rows.lastAt = at;
    if (rows.head.length < maxTelemetryRows - tailCap) {
      rows.head.push(row);
    } else {
      rows.tail.push(row);
      if (rows.tail.length > tailCap) {
        const dropped = rows.tail.shift();
        rows.omitted += 1;
        rows.firstOmittedAt ??= dropped.at;
      }
    }
    if (Object.keys(row.exception).length) {
      const code = String(row.exception.code ?? 'unnamed');
      runRef.exceptions.add(code);
      noteCritical(runRef, `exception ${code}`, at);
    }
    const alert = runRef.latchedCriticalAlert;
    if (alert) noteCritical(runRef, `${alert.code} ${alert.reason ?? ''}: ${alert.detail}`, at);
  }

  function noteCritical(runRef, text, at) {
    if (runRef.criticalAlerts.size < MAX_CRITICAL_ALERTS && !runRef.criticalAlerts.has(text)) {
      runRef.criticalAlerts.set(text, `${at} ${text}`);
    }
  }

  /**
   * Radial drift from the Layer-1 baseline, or null when there is nothing to compare yet. The print's
   * own G28 moves the origin legitimately, so the baseline follows it until Layer 1 and then locks.
   * The reading that sets the baseline is never measured against itself: a zero from one reading
   * would seal as proof that the gantry held its place. Only a later reading gives a number.
   */
  function trackCoreXY(runRef, sample) {
    const origin = resolveSampleOrigin(sample);
    if (!origin) return null;
    if (!runRef.baselineLocked) {
      runRef.baselineOrigin = origin;
      // Files without layer info lock on the first extrusion instead.
      runRef.baselineLocked = sample.layer >= 1 || (!(sample.totalLayers > 0) && sample.filamentUsed > 0);
      return null;
    }
    const drift = evaluateRecoveryRegistrationDrift(runRef.baselineOrigin, origin);
    if (drift) current = { ...current, corexyDrift: { ...drift, baselineOrigin: runRef.baselineOrigin } };
    return drift;
  }

  /** Only TMC2240 drivers report an origin. Other hardware has no drift reading at all. */
  function resolveSampleOrigin(sample) {
    const origin = sample?.corexyOrigin;
    return typeof origin?.x === 'number' && typeof origin.y === 'number' ? origin : null;
  }

  function escalateRegistrationAlert(runRef, alert) {
    // Latched for the whole run. A later alert may only replace it when the measured shift is worse.
    const latched = runRef.latchedCriticalAlert;
    const worse = !latched || (alert.distanceMm ?? 0) > (latched.distanceMm ?? 0);
    const next = worse ? alert : { ...latched, detachLatched: runRef.detachLatched };
    runRef.latchedCriticalAlert = next;
    current = { ...current, ...registrationFailure(next, current.violationCount ?? 0) };
  }

  /** Latch a toolhead detach for this run. Clearing the firmware exception never clears it. */
  function latchDetach(runRef, sample) {
    if (runRef.detachLatched || !isToolheadDetachException(sample.exception)) return;
    runRef.detachLatched = true;
    runRef.detachAt = now().toISOString();
    escalateRegistrationAlert(runRef, {
      code: 'SENTINEL_RECOVERY_REGISTRATION_DRIFT',
      reason: 'toolhead-detach-latched',
      detachLatched: true,
      dxMm: null,
      dyMm: null,
      distanceMm: null,
      action: 'CANCEL_DO_NOT_RESUME',
      detail:
        'Toolhead detach (523-*-46 / FFF) detected. Physical XY and PEI plate registration are now unverified; cancel rather than resuming.',
    });
  }

  /** Has the printer moved on from the job seen before? An empty filename is not a new job. */
  function isAnotherJob(sample, afterGap) {
    if (!sample.file) return false;
    if (shownFile !== null && sample.file !== shownFile) return true;
    if (!ACTIVE_STATES.has(sample.state)) return false;
    if (shownFile !== null && !ACTIVE_STATES.has(prevState)) return true;
    // While printing was not being read, only the clocks can show that a job started over.
    return jobBoundary(seen, sample) !== null || (afterGap && sameStart(seen, sample) === false);
  }

  /** Decide what a run that was unreadable for a while can still claim. */
  function resumeAfterGap(sample) {
    const run = activeRun;
    if (!run || run.auditStarted || run.pendingAudit || run.file !== sample.file) return;
    if (ACTIVE_STATES.has(sample.state)) {
      if (sameStart(seen, sample) !== true) {
        markUnconfirmed(run, 'The printer could not be read for a while, and nothing it reports shows that this is still the same run.');
      }
      recheckIdentity(run);
    } else if (TERMINAL_STATES.has(sample.state)) {
      markUnconfirmed(run, 'The print ended while the printer could not be read.');
    }
  }

  function observe(sample, liveContext = {}) {
    if (!sample) return;
    const afterGap = connectionGap;
    connectionGap = false;
    // First, so an old seal is gone even while Sentinel is paused.
    const replaced = isAnotherJob(sample, afterGap);
    if (replaced) {
      forgetJob();
      coldSkipped = null;
    }
    const active = ACTIVE_STATES.has(sample.state);
    if (afterGap && active && (replaced || !ACTIVE_STATES.has(prevState))) startUnwatched = !nothingPrintedYet(sample);
    else if (!active) startUnwatched = false;
    if (afterGap && !replaced) resumeAfterGap(sample);
    if (replaced) seen = noteSeen(null, sample);
    else if (active) seen = noteSeen(seen, sample);
    lastSample = sample;
    lastObservedFile = sample.file || '';
    lastObservedPrintS = sample.printS ?? null;
    homingCheck = sample.corexy?.homing ?? evaluatePreprintHomingPhase(sample.homingPrecise);
    if (!isActive()) {
      prevState = sample.state;
      return;
    }

    if (!initialized) {
      initialized = true;
      prevState = sample.state;
      if (active && sample.file) {
        // Cold attachment mid-print: establish baseline without unsolicited mid-print download.
        coldSkipped = coldRun(sample.file, sample.printS);
        fullSealedReceipt = null;
        showColdJob(sample.file);
        current = { ...current, enabled: true, state: 'idle' };
        latchDetach(coldSkipped, sample);
      }
      return;
    }

    if (!active) {
      coldSkipped = null;
    } else if (coldSkipped) {
      // A job that started over was already told apart above, and cleared `coldSkipped`.
      if (sample.file === coldSkipped.file) {
        if (sample.printS !== null && sample.printS !== undefined) {
          coldSkipped.lastPrintS = sample.printS;
        }
        latchDetach(coldSkipped, sample);
        prevState = sample.state;
        return;
      }
      coldSkipped = null;
    }

    const restarted =
      active && Boolean(sample.file) && (!ACTIVE_STATES.has(prevState) || !activeRun || sample.file !== activeRun.file);

    if (restarted && sample.state === 'printing') {
      startNewRun(sample, liveContext);
      prevState = sample.state;
      return;
    }

    if (activeRun) {
      if (Number.isFinite(sample.layer)) activeRun.latestLayer = Math.max(activeRun.latestLayer ?? 0, sample.layer);
      if (sample.filamentUsed !== null && sample.filamentUsed !== undefined) {
        activeRun.latestFilamentUsed = sample.filamentUsed;
      }
      if (sample.printS !== null && sample.printS !== undefined) {
        activeRun.lastPrintS = sample.printS;
      }

      // P0-4: Persistent toolhead-detach latch & CoreXY recovery registration drift detector.
      // Handling the toolhead or homing after the print ended says nothing about the print.
      const monitored = active || ACTIVE_STATES.has(prevState);
      if (monitored) latchDetach(activeRun, sample);

      const drift = monitored ? trackCoreXY(activeRun, sample) : null;
      if (drift?.critical) {
        const { exactCycleMatch, nA, nB } = drift.motorCycleSnap;
        const signed = (n) => `${n > 0 ? '+' : ''}${n}`;
        const cause = exactCycleMatch
          ? ` The motors jumped whole electrical cycles (belt A ${signed(nA)}, belt B ${signed(nB)}, 0.800 mm each).`
          : '';
        escalateRegistrationAlert(activeRun, {
          code: 'SENTINEL_RECOVERY_REGISTRATION_DRIFT',
          reason: 'corexy-origin-drift',
          detachLatched: activeRun.detachLatched,
          dxMm: drift.dxMm,
          dyMm: drift.dyMm,
          distanceMm: drift.distanceMm,
          limitMm: drift.limitMm,
          gt2ToothMultiple: drift.gt2ToothMultiple,
          motorCycleSnap: drift.motorCycleSnap,
          action: 'CANCEL_DO_NOT_RESUME',
          detail: `CoreXY origin shifted by dX=${drift.dxMm.toFixed(3)} mm, dY=${drift.dyMm.toFixed(3)} mm (radial ${drift.distanceMm.toFixed(3)} mm > ${drift.limitMm.toFixed(2)} mm limit).${cause} Cancel print immediately; do NOT resume.`,
        });
      }
      // Recorded after the checks above, so the row that raised an alert also carries it.
      // The record ends with the run: a finished job can stay on the printer for days.
      if (!activeRun.auditStarted && !activeRun.hadCancelOrError) recordRow(activeRun, sample, drift);

      if (active && liveContext.bedMesh && liveContext.bedMesh !== lastMesh) {
        lastMesh = liveContext.bedMesh;
        meshes.offer(lastMesh);
        recheckBedMesh(activeRun);
      }

      if (sample.state === 'complete' && !activeRun.auditStarted) {
        if (activeRun.checkDone) {
          activeRun.auditStarted = true;
          pendingWork = runCompletionAudit(activeRun.gen, activeRun);
        } else {
          activeRun.pendingAudit = true;
        }
      } else if ((sample.state === 'cancelled' || sample.state === 'error') && !activeRun.hadCancelOrError) {
        activeRun.hadCancelOrError = true;
        activeAbort?.abort();
        const ended = activeRun;
        // A comparison that is still running reads the file once more.
        Promise.resolve(ended.recheck).then(() => releaseEvidence(ended));
        // The pre-flight answer no longer says how this run went.
        current = { ...current, finalOutcome: sample.state.toUpperCase() };
      }
    }

    prevState = sample.state;
  }

  function status() {
    const rows = activeRun?.rows;
    return {
      ...current,
      enabled: isActive(),
      disabledBy: disabledBy(),
      // Joined after the print started and not read since, so nothing was checked before Layer 1.
      coldAttached: isActive() && coldSkipped !== null,
      auditing,
      homingCheck,
      connectionGap,
      continuityConfirmed: activeRun ? !activeRun.unconfirmed : null,
      continuityNote: activeRun?.unconfirmed ?? null,
      coverageTruncated: Boolean(rows?.omitted),
      capturedRows: rows ? rows.total - rows.omitted : null,
      omittedRows: rows ? rows.omitted : null,
      firstOmittedAt: rows?.firstOmittedAt ?? null,
    };
  }

  /**
   * The person asked for the current job to be read and checked again. It reads the file from the
   * printer and nothing else. A print Sentinel joined midway is checked but still never sealed.
   */
  async function retry(liveContext = {}) {
    if (!isActive()) throw codedError(409, 'SENTINEL_OFF', 'Turn Sentinel on and connect the printer first.');
    if (connectionGap) throw codedError(503, 'PRINTER_UNREACHABLE', 'The printer cannot be reached right now.');
    const sample = lastSample;
    if (!sample?.file || !ACTIVE_STATES.has(sample.state)) {
      throw codedError(409, 'NO_ACTIVE_JOB', 'No print is running, so there is nothing to check again.');
    }
    let run = activeRun?.file === sample.file ? activeRun : null;
    if (run && !run.checkDone) {
      await pendingWork;
      return status();
    }
    if (run) {
      Object.assign(run, loadoutOf(liveContext.bays));
    } else {
      run = createRun(sample, liveContext, { sealable: false });
      run.latchedCriticalAlert = coldSkipped?.latchedCriticalAlert ?? null;
      run.detachLatched = Boolean(coldSkipped?.detachLatched);
      coldSkipped = null;
    }
    beginCheck(run);
    current = {
      ...current,
      enabled: true,
      state: run.latchedCriticalAlert ? 'fail' : 'checking',
      filename: path.posix.basename(run.file),
      retried: true,
      error: null,
    };
    pendingWork = downloadAndVerify(run.gen, run);
    await pendingWork;
    return status();
  }

  function receipt() {
    if (auditing) return { status: 409, body: { ok: false, code: 'AUDIT_IN_PROGRESS', error: 'Proof-of-Print audit is still running.' } };
    if (!fullSealedReceipt) {
      return { status: 404, body: { ok: false, code: 'NO_RECEIPT', error: 'No completed Proof-of-Print receipt is available yet.' } };
    }
    return { status: 200, body: fullSealedReceipt };
  }

  function close() {
    closed = true;
    abortActive('paused');
  }

  return {
    observe,
    status,
    snapshot: status,
    receipt,
    setEnabled,
    setConnected,
    noteConnectionGap,
    retry,
    close,
    flush: () => pendingWork,
  };
}
