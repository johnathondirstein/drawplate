/** Permanent regressions for the forensic cockpit findings. Each test name starts with its ID. */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { Worker } from 'node:worker_threads';
import { createEngineRunner } from '../engine-runner.mjs';
import { createFlightRecorder } from '../flight-recorder.mjs';
import { createOrcaBridge, launchDetached, MAX_HANDOFF_FILES } from '../orca-bridge.mjs';
import { createSentinel } from '../sentinel.mjs';
import { createCockpitServer } from '../server.mjs';
import { combineVerdict, evaluateBedMesh, isToolheadDetachException, parseStatus } from '../u1-telemetry.mjs';

const COCKPIT_DIR = fileURLToPath(new URL('..', import.meta.url));
const JPEG = Buffer.from([0xff, 0xd8, 0x42, 0xff, 0xd9]);
const DETACH = { code: '0002-0523-0001-0046' };
const FULL_MESH = { min: [3, 3], max: [267, 267], profileName: 'default' };

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-hardening-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

async function until(predicate, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) assert.fail(`condition not met in ${timeoutMs} ms: ${predicate}`);
    await sleep(10);
  }
}

async function listen(t, server) {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  return `http://127.0.0.1:${server.address().port}`;
}

// ---- Sentinel -------------------------------------------------------------------------------

const BOUNDS = [100, 90, 170, 180];

/** An engine whose auditor always says VERIFIED, so only Sentinel can refuse the seal. */
function makeSentinel(t, { audit = async () => {} } = {}) {
  const calls = [];
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    runEngine: async (action, payload) => {
      calls.push(action);
      if (action === 'verify-live') {
        const report = { verdict: 'PASS', totalViolationCount: 0, violations: [], layer1BoundsMm: BOUNDS };
        const bedMeshCheck = evaluateBedMesh(BOUNDS, payload.bedMesh);
        const verdict = combineVerdict('PASS', bedMeshCheck);
        const headContract = { findings: [], assignmentSolver: { currentIdentityValid: true } };
        return { result: { verdict, receipt: { receiptId: 'sha256:pre' }, report, bedMeshCheck, headContract } };
      }
      await audit();
      return {
        result: {
          schema: 'drawplate.run-audit/v1',
          verdict: 'VERIFIED',
          passed: true,
          chainSha256: 'sha256:chain',
          findings: [],
          telemetry: { hardwareCountersObserved: true },
        },
      };
    },
  });
  t.after(() => sentinel.close());
  return { sentinel, calls };
}

const JOB = { file: 'jobs/one.gcode', totalLayers: 20 };

async function printToSeal(sentinel) {
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...JOB, state: 'printing', layer: 1, printS: 10 }, { bedMesh: FULL_MESH });
  await sentinel.flush();
  sentinel.observe({ ...JOB, state: 'complete', layer: 20, printS: 900 });
  await sentinel.flush();
  assert.equal(sentinel.receipt().body.verdict, 'VERIFIED');
  assert.equal(sentinel.status().sealedReceipt.passed, true);
}

function assertNoJobShown(sentinel, message) {
  const status = sentinel.status();
  for (const key of ['filename', 'receiptId', 'verdict', 'bedMeshOk', 'bedMeshCheck', 'checkedAt', 'sealedReceipt', 'topViolation']) {
    assert.equal(status[key], null, `${message}: ${key}`);
  }
  assert.equal(sentinel.receipt().status, 404, message);
}

test('C01: a failed Layer-1 mesh check stays failed and can never complete into a VERIFIED seal', async (t) => {
  const { sentinel } = makeSentinel(t);
  const small = { min: [120, 120], max: [150, 150], profileName: 'default' };
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...JOB, state: 'printing', layer: 0, printS: 1 }, { bedMesh: small });
  await sentinel.flush();
  assert.deepEqual([sentinel.status().state, sentinel.status().bedMeshOk], ['fail', false]);

  // A later mesh that covers the part does not undo what Layer 1 was already allowed to do.
  sentinel.observe({ ...JOB, state: 'printing', layer: 1, printS: 60 }, { bedMesh: FULL_MESH });
  assert.deepEqual([sentinel.status().state, sentinel.status().verdict, sentinel.status().bedMeshOk], ['fail', 'FAIL', false]);
  assert.equal(sentinel.status().topViolation.code, 'LAYER1_OUTSIDE_BED_MESH');

  sentinel.observe({ ...JOB, state: 'complete', layer: 20, printS: 900 });
  await sentinel.flush();
  const { body } = sentinel.receipt();
  assert.deepEqual([body.verdict, body.passed, body.bedMeshCheck.ok], ['FAILED', false, false]);
  assert.deepEqual([body.sentinelOverride.code, body.sentinelOverride.engineVerdict], ['LAYER1_OUTSIDE_BED_MESH', 'VERIFIED']);
  assert.match(body.findings.at(-1), /outside the active probed bed mesh/);
  assert.equal('registrationAlert' in body, false, 'a mesh failure is not a registration alert');
  assert.deepEqual(sentinel.status().sealedReceipt, {
    schema: 'drawplate.run-audit/v1',
    verdict: 'FAILED',
    chainSha256: 'sha256:chain',
    passed: false,
  });
});

test('C02: disconnecting or reconnecting drops the old receipt and every old check result', async (t) => {
  const { sentinel } = makeSentinel(t);
  await printToSeal(sentinel);
  sentinel.setConnected(false);
  assertNoJobShown(sentinel, 'disconnected');
  assert.equal(sentinel.status().state, 'paused');

  sentinel.setConnected(true);
  assertNoJobShown(sentinel, 'reconnected');
  // The printer is now halfway through a new print of the same file.
  sentinel.observe({ ...JOB, state: 'printing', layer: 5, printS: 300 });
  assert.equal(sentinel.status().filename, 'one.gcode');
  assert.equal(sentinel.status().sealedReceipt, null);
  assert.equal(sentinel.receipt().status, 404);
});

test('C02: the next job never shows the last receipt, whatever state it is first seen in', async (t) => {
  const next = { file: 'other/one.gcode', totalLayers: 20, layer: 0, printS: 0 };
  for (const state of ['standby', 'paused', 'printing']) {
    const { sentinel } = makeSentinel(t);
    await printToSeal(sentinel);
    // An idle printer may clear the name first. That is not another job, so the seal stays.
    sentinel.observe({ state: 'standby', file: '' });
    assert.equal(sentinel.receipt().status, 200);
    sentinel.observe({ ...next, state });
    assert.equal(sentinel.status().sealedReceipt, null, state);
    assert.equal(sentinel.receipt().status, 404, state);
  }

  // The same file printed again while Sentinel is paused is another job too.
  const { sentinel } = makeSentinel(t);
  await printToSeal(sentinel);
  sentinel.setEnabled(false);
  assert.equal(sentinel.receipt().status, 200, 'pausing Sentinel keeps the finished seal');
  sentinel.observe({ ...JOB, state: 'printing', layer: 0, printS: 1 });
  assertNoJobShown(sentinel, 'reprinted while paused');
});

test('C02: an audit that finishes after the next file is selected publishes nothing', async (t) => {
  let finishAudit;
  const { sentinel } = makeSentinel(t, { audit: () => new Promise((resolve) => (finishAudit = resolve)) });
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...JOB, state: 'printing', layer: 1, printS: 10 }, { bedMesh: FULL_MESH });
  await sentinel.flush();
  sentinel.observe({ ...JOB, state: 'complete', layer: 20, printS: 900 });
  await until(() => finishAudit);
  sentinel.observe({ state: 'standby', file: 'two.gcode' });
  finishAudit();
  await sentinel.flush();
  assertNoJobShown(sentinel, 'late audit');
  assert.equal(sentinel.status().auditing, false);
});

test('C04: a detach is caught on the first printing poll', async (t) => {
  const { sentinel } = makeSentinel(t);
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...JOB, state: 'printing', layer: 1, printS: 1, exception: DETACH }, { bedMesh: FULL_MESH });
  assert.equal(sentinel.status().registrationAlert?.reason, 'toolhead-detach-latched');
  await sentinel.flush();
  assert.equal(sentinel.status().state, 'fail', 'a passing pre-flight does not hide it');
  sentinel.observe({ ...JOB, state: 'complete', layer: 20, printS: 900, exception: {} });
  await sentinel.flush();
  assert.equal(sentinel.receipt().body.verdict, 'FAILED');
});

test('C04: a detach is caught when attaching mid-print, on the first poll or a later one', (t) => {
  for (const quietPolls of [0, 1, 3]) {
    const { sentinel, calls } = makeSentinel(t);
    for (let i = 0; i < quietPolls; i += 1) {
      sentinel.observe({ ...JOB, state: 'printing', layer: 5, printS: 300 + i, exception: {} });
    }
    assert.equal(sentinel.status().registrationAlert, null);
    sentinel.observe({ ...JOB, state: 'paused', layer: 5, printS: 310, exception: DETACH });
    // Klipper clears the exception on recovery. The plate is still unverified.
    sentinel.observe({ ...JOB, state: 'printing', layer: 5, printS: 320, exception: {} });
    let status = sentinel.status();
    assert.deepEqual([status.state, status.verdict], ['fail', 'FAIL'], `${quietPolls} quiet polls`);
    assert.equal(status.registrationAlert.action, 'CANCEL_DO_NOT_RESUME');
    assert.equal(status.filename, 'one.gcode');

    sentinel.setEnabled(false);
    sentinel.setEnabled(true);
    sentinel.observe({ ...JOB, state: 'printing', layer: 6, printS: 330, exception: {} });
    status = sentinel.status();
    assert.equal(status.state, 'fail', 'switching Sentinel off and on does not clear it');
    assert.ok(status.registrationAlert);
    assert.deepEqual(calls, [], 'a print joined midway is never downloaded or audited');
  }
});

test('C04: an unrelated print_stats exception never hides a detach in exception_manager', () => {
  const parse = (exception, exceptions) =>
    parseStatus({
      status: { print_stats: { state: 'paused', exception }, exception_manager: exceptions && { exceptions } },
    }).sample.exception;
  const other = { id: 100, code: 1, message: 'door open' };
  const detach = { id: 523, code: 46 };
  assert.equal(isToolheadDetachException(parse(other, [detach])), true);
  assert.equal(isToolheadDetachException(parse(detach, [other])), true);
  assert.equal(isToolheadDetachException(parse(undefined, [detach])), true);
  assert.equal(isToolheadDetachException(parse(detach, undefined)), true);
  assert.equal(isToolheadDetachException(parse(other, [other])), false);
  assert.deepEqual(parse({}, []), {});
});

// ---- Server: bed mesh and camera across a disconnect ----------------------------------------

const MESH = {
  profile_name: 'default',
  mesh_min: [3, 3],
  mesh_max: [267, 267],
  probed_matrix: [[0, 0.01], [0.02, 0.03]],
  profiles: {
    default: { points: [[0, 0.01], [0.02, 0.03]], mesh_params: { min_x: 3, min_y: 3, max_x: 267, max_y: 267 } },
  },
};

async function mockU1(t) {
  const printer = { mesh: MESH, down: false, hold: null, seen: [] };
  const url = await listen(t, http.createServer(async (req, res) => {
    const wantsMesh = req.url.includes('bed_mesh=');
    printer.seen.push({ method: req.method, url: req.url, wantsMesh });
    if (req.url.startsWith('/webcam/snapshot.jpg')) return void res.end(JPEG);
    if (printer.down) return void res.writeHead(500).end();
    const status = { print_stats: { state: 'standby' } };
    if (wantsMesh) Object.assign(status, { bed_mesh: printer.mesh, configfile: { settings: {} } });
    if (printer.hold) await printer.hold;
    res.end(JSON.stringify({ result: { eventtime: 1, status } }));
  }));
  printer.port = Number(new URL(url).port);
  printer.queries = () => printer.seen.filter((r) => r.url.startsWith('/printer/'));
  return printer;
}

async function startCockpit(t, printer) {
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.port,
    cameraPort: printer.port,
    pollIntervalMs: 60_000,
    orca: false,
    cameraOptions: { lockDir: tempDir(t) },
  });
  const base = await listen(t, server);
  await server.pollMoonrakerOnce();
  return {
    server,
    get: async (route) => (await fetch(`${base}${route}`)).json(),
    status: async (route) => (await fetch(`${base}${route}`)).status,
    link: async (u1Connected) =>
      (await fetch(`${base}/v1/link`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ u1Connected }),
      })).json(),
  };
}

async function assertNoMesh(cockpit, message) {
  const topo = await cockpit.get('/api/u1/topography');
  assert.deepEqual([topo.activeMesh, topo.defaultMesh, topo.activeMeshFresh], [null, null, false], message);
  assert.equal((await cockpit.get('/v1/link')).bedMesh, null, message);
}

test('C08: the bed mesh is forgotten on disconnect and read again first thing on reconnect', async (t) => {
  const printer = await mockU1(t);
  const cockpit = await startCockpit(t, printer);
  assert.equal((await cockpit.get('/v1/link')).bedMesh.profileName, 'default');
  assert.equal((await cockpit.get('/api/u1/topography')).defaultMesh.points.length, 2);

  assert.equal((await cockpit.link(false)).bedMesh, null);
  await assertNoMesh(cockpit, 'disconnected by the user');

  const before = printer.queries().length;
  await cockpit.link(true);
  await cockpit.server.pollMoonrakerOnce();
  assert.equal(printer.queries()[before].wantsMesh, true, 'the first request after reconnecting asks for the mesh');
  assert.equal((await cockpit.get('/v1/link')).bedMesh.profileName, 'default');
  assert.ok(printer.seen.every((r) => r.method === 'GET'));
});

test('C08: a config reading without a mesh, or a lost printer, clears the mesh', async (t) => {
  const printer = await mockU1(t);
  const cockpit = await startCockpit(t, printer);
  printer.down = true;
  await cockpit.server.pollMoonrakerOnce();
  await assertNoMesh(cockpit, 'printer unreachable');

  printer.down = false;
  await cockpit.server.pollMoonrakerOnce();
  assert.equal((await cockpit.get('/v1/link')).bedMesh.profileName, 'default', 'back at the first good poll');

  // The next config reading succeeds and says there is no mesh at all.
  printer.mesh = null;
  await cockpit.link(false);
  await cockpit.link(true);
  await cockpit.server.pollMoonrakerOnce();
  assert.equal((await cockpit.get('/api/status')).mode, 'LIVE');
  await assertNoMesh(cockpit, 'bed_mesh: null');
});

test('C08: an answer from before a disconnect never counts after reconnecting', async (t) => {
  const printer = await mockU1(t);
  const cockpit = await startCockpit(t, printer);
  let release;
  printer.hold = new Promise((resolve) => (release = resolve));
  const before = printer.queries().length;
  const old = cockpit.server.pollMoonrakerOnce();
  await until(() => printer.queries().length === before + 1);
  assert.equal(printer.queries()[before].wantsMesh, false);
  await cockpit.link(false);
  printer.hold = null;
  await cockpit.link(true);
  await cockpit.server.pollMoonrakerOnce();
  release();
  await old;
  assert.equal(printer.queries()[before + 1].wantsMesh, true, 'the new connection does not share the old request');
  const status = await cockpit.get('/api/status');
  assert.deepEqual([status.mode, status.stale], ['LIVE', false], 'the aborted request is not a new failure');
});

test('C22: disconnecting pauses the camera and reconnecting brings it back', async (t) => {
  const printer = await mockU1(t);
  const cockpit = await startCockpit(t, printer);
  const shots = () => printer.seen.filter((r) => r.url.startsWith('/webcam/')).length;
  assert.equal(await cockpit.status('/api/camera/snapshot'), 200);
  for (let round = 1; round <= 2; round += 1) {
    await cockpit.link(false);
    const quiet = shots();
    assert.equal(await cockpit.status('/api/camera/snapshot'), 503);
    assert.equal(await cockpit.status('/api/camera/stream'), 503);
    assert.equal(shots(), quiet, 'no cached picture and no request while disconnected');

    await cockpit.link(true);
    await cockpit.server.pollMoonrakerOnce();
    assert.equal(await cockpit.status('/api/camera/snapshot'), 200, `round ${round}`);
    assert.equal(shots(), quiet + 1);
  }
});

// ---- Engine workers -------------------------------------------------------------------------

/** Stands in for a worker thread, so a test decides when each event arrives. */
class FakeWorker extends EventEmitter {
  posted = [];
  terminated = false;
  postMessage(msg) {
    this.posted.push(msg);
  }
  terminate() {
    this.terminated = true;
  }
  answer(ok, value, index = this.posted.length - 1) {
    this.emit('message', { id: this.posted[index].id, ok, elapsedMs: 1, ...(ok ? { result: value } : { error: value }) });
  }
}

test('C27: a trap rejects its own request first, and an old exit never touches the new worker', async () => {
  const workers = [];
  const runner = createEngineRunner({
    createWorker: () => {
      workers.push(new FakeWorker());
      return workers.at(-1);
    },
  });
  const trapped = runner.run('verify');
  const waiting = runner.run('patch');
  const settledBeforeTeardown = [];
  workers[0].terminate = () => settledBeforeTeardown.push(runner.pendingCount());
  workers[0].answer(false, 'RuntimeError: unreachable', 0);
  await assert.rejects(trapped, (err) => err.statusCode === 500 && /unreachable/.test(err.message));
  await assert.rejects(waiting, /unreachable/);
  assert.deepEqual(settledBeforeTeardown, [0], 'nothing was still waiting when the worker went down');

  const next = runner.run('verify');
  assert.equal(workers.length, 2);
  const generation = runner.generation();
  workers[0].emit('exit', 1);
  workers[0].emit('error', new Error('late'));
  workers[0].emit('message', { id: workers[1].posted[0].id, ok: true, result: 'stale' });
  assert.equal(runner.generation(), generation);
  workers[1].answer(true, 'fresh');
  assert.equal((await next).result, 'fresh');

  // An ordinary refusal keeps the worker. A crash or a timeout does not.
  const refused = runner.run('verify');
  workers[1].answer(false, 'Empty G-code.');
  await assert.rejects(refused, (err) => err.statusCode === 400);
  assert.equal(runner.generation(), generation);
  const crashed = runner.run('verify');
  workers[1].emit('exit', 134);
  await assert.rejects(crashed, /exited \(134\)/);
  assert.equal(runner.generation(), null);

  const unsendable = createEngineRunner({ createWorker: () => Object.assign(new FakeWorker(), {
    postMessage() {
      throw new Error('DataCloneError');
    },
  }) });
  await assert.rejects(unsendable.run('verify'), /DataCloneError/);
  assert.equal(unsendable.pendingCount(), 0);
});

/** Crashes in the way named by the request, and answers anything else. */
const CRASHING_WORKER = `
import { parentPort } from 'node:worker_threads';
parentPort.on('message', ({ id, payload }) => {
  const text = Buffer.from(payload.bytes ?? []).toString();
  if (text === 'trap') parentPort.postMessage({ id, ok: false, elapsedMs: 1, error: 'RuntimeError: unreachable' });
  else if (text === 'throw') throw new Error('worker threw');
  else if (text === 'exit') process.exit(3);
  else parentPort.postMessage({ id, ok: true, elapsedMs: 1, result: { report: { verdict: 'PASS' }, receipt: null } });
});
`;

test('C27: over HTTP, every kind of worker crash answers 500 at once and the next request works', async (t) => {
  const workerPath = path.join(tempDir(t), 'worker.mjs');
  fs.writeFileSync(workerPath, CRASHING_WORKER);
  const base = await listen(t, createCockpitServer({ demo: true, workerPath }));
  const verify = (body) =>
    fetch(`${base}/v1/verify`, {
      method: 'POST',
      headers: { 'Content-Type': 'text/plain' },
      body,
      signal: AbortSignal.timeout(5000),
    });
  for (const crash of ['trap', 'throw', 'exit']) {
    assert.equal((await verify(crash)).status, 500, crash);
    assert.equal((await verify('G28')).status, 200, `after ${crash}`);
  }
});

test('C27: the MCP server answers a crashed call with an error and keeps working', async (t) => {
  const dir = tempDir(t);
  for (const name of ['mcp.mjs', 'cli-tools.mjs', 'engine-runner.mjs', 'zip.mjs']) fs.copyFileSync(path.join(COCKPIT_DIR, name), path.join(dir, name));
  fs.writeFileSync(path.join(dir, 'wasm-worker.mjs'), CRASHING_WORKER);
  const child = spawn(process.execPath, [path.join(dir, 'mcp.mjs')], { stdio: ['pipe', 'pipe', 'inherit'] });
  t.after(() => child.kill());
  let out = '';
  child.stdout.on('data', (chunk) => (out += chunk));
  const replies = () => out.split('\n').filter(Boolean).map(JSON.parse);
  let id = 0;
  for (const [gcode, isError] of [['trap', true], ['G28', false], ['throw', true], ['exit', true], ['G28', false]]) {
    const params = { name: 'drawplate_verify_gcode', arguments: { gcode } };
    child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: (id += 1), method: 'tools/call', params })}\n`);
    await until(() => replies().length === id);
    assert.equal(Boolean(replies().at(-1).result.isError), isError, `${id}: ${gcode}`);
  }
  child.stdin.end();
  assert.equal(await new Promise((resolve) => child.on('close', resolve)), 0);
});

test('C12: a WASM build without the sanitizer refuses the handoff instead of passing bytes through', async (t) => {
  const root = tempDir(t);
  const pkg = path.join(root, 'web', 'pkg');
  fs.mkdirSync(pkg, { recursive: true });
  fs.mkdirSync(path.join(root, 'cockpit'));
  for (const name of ['wasm-worker.mjs', 'engine-directory.mjs', 'u1-telemetry.mjs', 'zip.mjs']) {
    fs.copyFileSync(path.join(COCKPIT_DIR, name), path.join(root, 'cockpit', name));
  }
  fs.writeFileSync(path.join(pkg, 'package.json'), '{"type":"module"}');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm_bg.wasm'), 'unused');
  fs.writeFileSync(
    path.join(pkg, 'drawplate_wasm.js'),
    "export default async function init() {}\nexport const inspect_upload_kind = () => 'project_3mf';\n"
  );
  const runner = createEngineRunner({ createWorker: () => new Worker(path.join(root, 'cockpit', 'wasm-worker.mjs')) });
  t.after(() => runner.terminate());
  const refusal = 'WASM build lacks sanitize_project_3mf; handoff refused.';
  await assert.rejects(runner.run('sanitize-3mf', { bytes: Buffer.from('PK') }), { message: refusal });

  const handoffDir = path.join(root, 'handoff');
  const launched = [];
  const bridge = makeBridge({ handoffDir, launched, runEngine: runner.run });
  await assert.rejects(bridge.open({ bytes: Buffer.from('PK'), name: 'part.3mf' }), { message: refusal });
  assert.deepEqual([launched, fs.existsSync(handoffDir)], [[], false]);
});

// ---- Orca bridge ----------------------------------------------------------------------------

function makeBridge({ handoffDir, launched, ...options }) {
  return createOrcaBridge({
    platform: 'linux',
    handoffDir,
    discoverFn: () => ({ available: true, binaryPath: '/opt/orca', appBundlePath: null }),
    pairFn: () => ({ paired: true }),
    runEngine: async (_action, { bytes }) => ({ result: { kind: 'project_3mf', sanitized: bytes } }),
    launchFn: async (bin, args) => void launched.push([bin, ...args]),
    execFileFn: async (bin) => {
      launched.push([bin, 'execFile']);
      throw new Error('execFile must not run here');
    },
    ...options,
  });
}

test('C17: pruning old handoffs never deletes a file Drawplate did not create', async (t) => {
  const handoffDir = tempDir(t);
  const theirs = ['benchy.3mf', 'my-part-abc123.3mf', 'drawplate-notes.3mf', 'plate.gcode.3mf', 'DRAWPLATE-x-ABCDEF.3MF'];
  for (const name of theirs) {
    fs.writeFileSync(path.join(handoffDir, name), 'keep');
    fs.utimesSync(path.join(handoffDir, name), 1, 1);
  }
  const bridge = makeBridge({ handoffDir, launched: [] });
  const ours = [];
  for (let i = 0; i < MAX_HANDOFF_FILES + 3; i += 1) {
    const { filename } = await bridge.open({ bytes: Buffer.from('PK'), name: i % 2 ? 'part.gcode.3mf' : 'drawplate-project.3mf' });
    assert.match(filename, i % 2 ? /^drawplate-part-[0-9a-f]{6}\.gcode\.3mf$/ : /^drawplate-project-[0-9a-f]{6}\.3mf$/);
    fs.utimesSync(path.join(handoffDir, filename), 100 + i, 100 + i);
    ours.push(filename);
  }
  const left = fs.readdirSync(handoffDir);
  for (const name of theirs) assert.ok(left.includes(name), name);
  assert.deepEqual(left.filter((n) => !theirs.includes(n)).sort(), ours.slice(-MAX_HANDOFF_FILES).sort());
});

test('C18: off macOS, Orca is started detached with no time limit and outlives this process', async (t) => {
  const dir = tempDir(t);
  const launched = [];
  const { filename } = await makeBridge({ handoffDir: dir, launched }).open({ bytes: Buffer.from('PK'), name: 'part.3mf' });
  assert.deepEqual(launched, [['/opt/orca', path.join(dir, filename)]]);

  // A stand-in for Orca that is still running after the process that launched it has gone.
  const marker = path.join(dir, 'still-running');
  const app = `setTimeout(() => require('fs').writeFileSync(${JSON.stringify(marker)}, ''), 900)`;
  const launcher = `
    import { launchDetached } from ${JSON.stringify(new URL('../orca-bridge.mjs', import.meta.url).href)};
    await launchDetached(process.execPath, ['-e', ${JSON.stringify(app)}]);
  `;
  const parent = spawn(process.execPath, ['--input-type=module', '-e', launcher], { stdio: 'inherit' });
  assert.equal(await new Promise((resolve) => parent.on('close', resolve)), 0);
  assert.equal(fs.existsSync(marker), false, 'the launcher did not wait for the app');
  await until(() => fs.existsSync(marker));

  await assert.rejects(launchDetached(path.join(dir, 'missing-binary'), []), /ENOENT/);
});

test('C19: pausing, closing or cancelling during sanitization never starts Orca', async (t) => {
  const cancels = {
    ORCA_DISABLED: (bridge) => bridge.setEnabled(false),
    // Switching it straight back on does not revive the request that was cancelled.
    ORCA_CANCELLED: (bridge) => {
      bridge.setEnabled(false);
      bridge.setEnabled(true);
    },
    SERVER_CLOSING: (bridge) => bridge.close(),
  };
  for (const method of ['open', 'sliceVerify']) {
    for (const [code, cancel] of Object.entries(cancels)) {
      const handoffDir = path.join(tempDir(t), 'handoff');
      const launched = [];
      let finish;
      const bridge = makeBridge({
        handoffDir,
        launched,
        runEngine: (_action, { bytes }) =>
          new Promise((resolve) => (finish = () => resolve({ result: { kind: 'project_3mf', sanitized: bytes } }))),
      });
      const request = bridge[method]({ bytes: Buffer.from('PK'), name: 'part.3mf' });
      cancel(bridge);
      finish();
      await assert.rejects(request, { code }, `${method} ${code}`);
      assert.deepEqual([launched, fs.existsSync(handoffDir)], [[], false], `${method} ${code}`);
    }
  }

  const launched = [];
  const gone = new AbortController();
  const bridge = makeBridge({
    handoffDir: path.join(tempDir(t), 'handoff'),
    launched,
    runEngine: async (_action, { bytes }) => {
      gone.abort();
      return { result: { kind: 'project_3mf', sanitized: bytes } };
    },
  });
  await assert.rejects(bridge.open({ bytes: Buffer.from('PK'), signal: gone.signal }), { code: 'ORCA_CANCELLED' });
  assert.deepEqual(launched, []);
});

// ---- Flight recorder ------------------------------------------------------------------------

test('C24: a recording ends with the real outcome and only a finished print says complete', async (t) => {
  const record = async (last) => {
    const baseDir = tempDir(t);
    const recorder = createFlightRecorder({
      baseDir,
      statfs: () => ({ bavail: 10_000_000, bsize: 4096 }),
      getSnapshot: async () => ({ jpeg: JPEG, at: Date.now() }),
    });
    recorder.arm();
    recorder.observe({ state: 'printing', file: 'a.gcode', layer: 3, printS: 100 });
    recorder.observe({ file: 'a.gcode', layer: 3, printS: 101, ...last });
    await recorder.idle();
    return recorder.listRuns().map((run) => `${run.jobFile} ${run.state}`).sort();
  };
  for (const state of ['complete', 'cancelled', 'error', 'standby']) {
    assert.deepEqual(await record({ state }), [`a.gcode ${state}`]);
  }
  // Another file, or the same file from the start, took over without an idle poll in between.
  assert.deepEqual(await record({ state: 'printing', file: 'b.gcode', printS: 1 }), ['a.gcode replaced', 'b.gcode recording']);
  assert.deepEqual(await record({ state: 'printing', printS: 1 }), ['a.gcode recording', 'a.gcode replaced']);
});
