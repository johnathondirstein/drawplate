// P0-02 job identity across missed polls, P1-09 retry, P1-10 long-run coverage and ecosystem verdicts.
import assert from 'node:assert/strict';
import test from 'node:test';
import { buildBadge, buildHomeAssistant, buildTotem } from '../ecosystem.mjs';
import { createSentinel, UNCONFIRMED_CONTINUITY } from '../sentinel.mjs';

const CONTRACT = { findings: [], assignmentSolver: { currentIdentityValid: true } };
const AUDIT = {
  schema: 'drawplate.run-audit/v1',
  verdict: 'VERIFIED',
  passed: true,
  chainSha256: 'sha256:chain',
  findings: [],
  telemetry: { hardwareCountersObserved: true },
};

/** A Sentinel over an engine that always passes, so only Sentinel can refuse the seal. */
function watch(t, { files = ['G28\n'], fetchImpl, ...options } = {}) {
  const seen = { downloads: 0, audits: [] };
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: fetchImpl ?? (async () => new Response(files[Math.min(seen.downloads++, files.length - 1)])),
    runEngine: async (action, payload) => {
      if (action === 'audit-run') {
        seen.audits.push(payload);
        return { result: { ...AUDIT } };
      }
      const report = { verdict: 'PASS', totalViolationCount: 0, violations: [] };
      return { result: { verdict: 'PASS', report, bedMeshCheck: { ok: true }, headContract: CONTRACT, receipt: { receiptId: 'sha256:pre' } } };
    },
    ...options,
  });
  t.after(() => sentinel.close());
  return { sentinel, seen };
}

const IDLE = { state: 'standby', file: '' };
const job = (printS, extra = {}) => ({
  state: 'printing',
  file: 'part.gcode',
  printS,
  layer: 1,
  totalLayers: 100,
  fileSizeBytes: 4,
  progressPct: 10,
  filamentUsed: 50,
  ...extra,
});
/** The printer's clocks for a job that started `startedAt` seconds into its uptime. */
const clocked = (startedAt, printS, extra = {}) => job(printS, { totalS: printS, eventTime: startedAt + printS, ...extra });

async function run(sentinel, samples) {
  for (const sample of samples) {
    if (sample === 'miss') sentinel.noteConnectionGap();
    else sentinel.observe(sample);
    await sentinel.flush();
  }
}
const receiptOf = (sentinel) => sentinel.receipt().body;

test('P0-02: two missed polls can hide a same-name, same-size replacement, so it is never sealed VERIFIED', async (t) => {
  // The chaos.md case: the printer reports no start clock, and the clocks alone look continuous.
  for (const files of [['G28\n', 'G29\n'], ['G28\n', 'G28\n']]) {
    const { sentinel } = watch(t, { files });
    await run(sentinel, [IDLE, job(1), 'miss', 'miss', job(2)]);
    const after = sentinel.status();
    assert.deepEqual([after.verdict, after.state, after.continuityConfirmed], ['INCOMPLETE', 'warn', false]);
    await run(sentinel, [job(3, { state: 'complete', progressPct: 100, layer: 100 })]);
    const receipt = receiptOf(sentinel);
    assert.equal(receipt.verdict, 'INCOMPLETE');
    assert.equal(receipt.passed, false);
    assert.deepEqual([receipt.identityConfirmed, receipt.continuityConfirmed], [false, false]);
    assert.equal(receipt.sentinelOverride.code, UNCONFIRMED_CONTINUITY);
    assert.equal(receipt.sentinelContinuity.connectionGaps, 1);
    assert.equal(sentinel.status().finalOutcome, 'INCOMPLETE');
  }
});

test('P0-02: a replacement that the printer clocks reveal becomes its own run, not the old seal', async (t) => {
  const { sentinel, seen } = watch(t, { files: ['G28\n', 'G29\n'] });
  await run(sentinel, [IDLE, clocked(100, 1), 'miss', 'miss', clocked(400, 2)]);
  assert.equal(seen.downloads, 2);
  assert.match(sentinel.status().continuityNote, /start was not watched/);
  await run(sentinel, [clocked(400, 3, { state: 'complete' })]);
  assert.equal(receiptOf(sentinel).verdict, 'INCOMPLETE');
});

test('P0-02: a gap during the same run, proved by clocks and bytes, keeps the run sealable', async (t) => {
  const { sentinel } = watch(t);
  await run(sentinel, [IDLE, clocked(100, 1), 'miss', clocked(100, 30)]);
  assert.equal(sentinel.status().continuityConfirmed, true);
  await run(sentinel, [clocked(100, 60, { state: 'complete' })]);
  const receipt = receiptOf(sentinel);
  assert.equal(receipt.verdict, 'VERIFIED');
  assert.deepEqual(receipt.sentinelContinuity, { connectionGaps: 1, continuityConfirmed: true, reason: null });
});

test('P0-02: changed bytes after a gap, or a print that ended unread, are not sealed VERIFIED', async (t) => {
  const changed = watch(t, { files: ['G28\n', 'G29\n'] });
  await run(changed.sentinel, [IDLE, clocked(100, 1), 'miss', clocked(100, 30), clocked(100, 60, { state: 'complete' })]);
  assert.equal(receiptOf(changed.sentinel).verdict, 'INCOMPLETE');

  const unread = watch(t);
  await run(unread.sentinel, [IDLE, clocked(100, 1), 'miss', clocked(100, 60, { state: 'complete' })]);
  assert.equal(receiptOf(unread.sentinel).verdict, 'INCOMPLETE');
  assert.match(receiptOf(unread.sentinel).sentinelContinuity.reason, /ended while the printer could not be read/);
});

test('P0-02: a seal already issued is marked historical when the printer drops out', async (t) => {
  const { sentinel } = watch(t);
  await run(sentinel, [IDLE, job(1), job(2, { state: 'complete' })]);
  assert.equal(sentinel.status().sealedReceipt.historical, undefined);
  await run(sentinel, ['miss']);
  assert.deepEqual([sentinel.status().sealedReceipt.historical, sentinel.status().connectionGap], [true, true]);
  assert.equal(receiptOf(sentinel).verdict, 'VERIFIED');
});

test('P0-02: pause and resume, and a restart that was watched, stay sealable', async (t) => {
  const paused = watch(t);
  await run(paused.sentinel, [IDLE, job(1), job(9, { state: 'paused' }), job(9), job(10, { state: 'complete' })]);
  assert.equal(receiptOf(paused.sentinel).verdict, 'VERIFIED');
  assert.equal(paused.seen.downloads, 1);

  const restarted = watch(t);
  await run(restarted.sentinel, [IDLE, job(9), job(9, { state: 'cancelled' })]);
  assert.equal(restarted.sentinel.status().finalOutcome, 'CANCELLED');
  await run(restarted.sentinel, [job(1, { layer: 0, filamentUsed: 0, progressPct: 0 }), job(2, { state: 'complete' })]);
  assert.equal(restarted.seen.downloads, 2);
  assert.equal(receiptOf(restarted.sentinel).verdict, 'VERIFIED');
});

test('P0-02: a one second rewind, a progress drop or a layer drop each mean another run', async (t) => {
  for (const [before, after] of [
    [job(9), job(8)],
    [job(9, { progressPct: 40 }), job(10, { progressPct: 2 })],
    [job(9, { layer: 30 }), job(10, { layer: 2 })],
  ]) {
    const { sentinel, seen } = watch(t);
    await run(sentinel, [IDLE, before, after]);
    assert.equal(seen.downloads, 2);
  }
});

test('P0-02: attaching mid-print downloads nothing, with or without a gap', async (t) => {
  const { sentinel, seen } = watch(t);
  await run(sentinel, [job(50), 'miss', job(60)]);
  assert.equal(seen.downloads, 0);
});

// ---- P1-09 retry -----------------------------------------------------------------------------------

test('P1-09: retry reads the same job again after a failed download, and says Layer 1 was passed', async (t) => {
  let fail = true;
  const { sentinel } = watch(t, { fetchImpl: async () => (fail ? new Response('no', { status: 404 }) : new Response('G28\n')) });
  await assert.rejects(sentinel.retry(), { statusCode: 409, code: 'NO_ACTIVE_JOB' });
  await run(sentinel, [IDLE, job(1, { layer: 3 })]);
  assert.equal(sentinel.status().state, 'error');
  fail = false;
  const status = await sentinel.retry();
  assert.deepEqual([status.state, status.verdict, status.retried, status.timing, status.error], ['pass', 'PASS', true, 'late', null]);
  sentinel.noteConnectionGap();
  await assert.rejects(sentinel.retry(), { statusCode: 503, code: 'PRINTER_UNREACHABLE' });
  sentinel.setEnabled(false);
  await assert.rejects(sentinel.retry(), { statusCode: 409, code: 'SENTINEL_OFF' });
});

// ---- P1-10 long runs -------------------------------------------------------------------------------

async function longRun(t, rows, { exceptionAt = null } = {}) {
  const { sentinel, seen } = watch(t);
  await run(sentinel, [IDLE, job(1)]);
  for (let i = 2; i < rows; i += 1) {
    sentinel.observe(job(i, i === exceptionAt ? { exception: { code: 42, message: 'jam' } } : {}));
  }
  await run(sentinel, [job(rows, { state: 'complete' })]);
  return { sentinel, seen, status: sentinel.status(), receipt: sentinel.receipt() };
}

test('P1-10: up to 20,000 readings the record is whole', async (t) => {
  for (const rows of [19_999, 20_000]) {
    const { status, receipt, seen } = await longRun(t, rows);
    assert.deepEqual([status.coverageTruncated, status.capturedRows, status.omittedRows], [false, rows, 0], String(rows));
    assert.equal(receipt.body.verdict, 'VERIFIED', String(rows));
    assert.equal(seen.audits[0].coverage, undefined);
  }
});

test('P1-10: past the row cap there is still a receipt, INCOMPLETE, with the coverage counted', async (t) => {
  for (const rows of [20_001, 43_201, 86_401]) {
    const { status, receipt, seen } = await longRun(t, rows);
    assert.equal(receipt.status, 200, String(rows));
    assert.equal(receipt.body.verdict, 'INCOMPLETE', String(rows));
    assert.equal(receipt.body.sentinelOverride.code, 'TELEMETRY_COVERAGE_TRUNCATED');
    assert.deepEqual([status.coverageTruncated, status.capturedRows, status.omittedRows], [true, 20_000, rows - 20_000]);
    assert.equal(status.finalOutcome, 'INCOMPLETE');
    assert.ok(Date.parse(status.firstOmittedAt) > 0);
    const { coverage } = seen.audits[0];
    assert.deepEqual([coverage.capturedRows, coverage.omittedRows], [20_000, rows - 20_000]);
    assert.ok(coverage.firstTs <= coverage.firstOmittedTs && coverage.firstOmittedTs <= coverage.lastTs);
    assert.equal(seen.audits[0].telemetryBytes.toString('utf8').trimEnd().split('\n').length, 20_000);
  }
});

test('P1-10: a critical alert in a reading that was left out still fails the run', async (t) => {
  const { receipt, status } = await longRun(t, 43_201, { exceptionAt: 20_500 });
  assert.equal(receipt.body.verdict, 'FAILED');
  assert.equal(status.finalOutcome, 'FAILED');
  assert.ok(receipt.body.coverage.criticalAlerts.some((alert) => alert.includes('exception 42')));
});

test('P1-10: badge, Home Assistant and totem report the final audit, not the earlier pre-flight', () => {
  const status = { mode: 'LIVE', stale: false, state: 'complete', bays: [], heads: [] };
  const sentinel = (finalOutcome) => ({ enabled: true, state: 'pass', verdict: 'PASS', finalOutcome });
  for (const [outcome, level, state, text] of [
    [null, 'ok', 'pass', 'pass'],
    ['VERIFIED', 'ok', 'pass', 'verified'],
    ['FAILED', 'stop', 'fail', 'failed'],
    ['INCOMPLETE', 'warn', 'warn', 'incomplete'],
  ]) {
    assert.equal(buildTotem(status, sentinel(outcome)).sentinel, level, String(outcome));
    const flat = buildHomeAssistant(status, sentinel(outcome));
    assert.deepEqual([flat.sentinel_state, flat.sentinel_outcome], [state, outcome]);
    assert.match(buildBadge('sentinel', status, sentinel(outcome)), new RegExp(`aria-label="sentinel: ${text}"`));
  }
});
