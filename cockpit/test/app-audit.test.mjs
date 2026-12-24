/** Regressions for the app audit: every place that could say "all clear" about something nobody checked. */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { MAX_UNPACKED_BYTES, unpackedSize } from '../cli-tools.mjs';
import { buildBadge, buildHomeAssistant, buildTotem } from '../ecosystem.mjs';
import { engineDirectory } from '../engine-directory.mjs';
import { createEngineRunner } from '../engine-runner.mjs';
import { createSentinel } from '../sentinel.mjs';
import { createCockpitServer } from '../server.mjs';
import { createCameraHub } from '../u1-camera.mjs';
import { zipOf } from './orca-fixture.mjs';

const COCKPIT_DIR = fileURLToPath(new URL('..', import.meta.url));
const REPO = path.resolve(COCKPIT_DIR, '..');
const four = (value) => Array(4).fill(value);

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-app-audit-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

async function until(predicate, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) assert.fail(`condition not met in ${timeoutMs} ms: ${predicate}`);
    await sleep(5);
  }
}

async function demoServer(t) {
  const server = createCockpitServer({ demo: true });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  const base = `http://127.0.0.1:${server.address().port}`;
  return (route, body = '') =>
    fetch(base + route, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body });
}

/** Sends several requests through one real MCP server and returns the results in order. */
async function mcp(calls, { root, env = {} } = {}) {
  const child = spawn(process.execPath, [path.join(COCKPIT_DIR, 'mcp.mjs'), ...(root ? ['--workspace', root] : [])], {
    env: { ...process.env, DRAWPLATE_MCP_OUT_DIR: '', ...env },
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  let out = '';
  child.stdout.on('data', (chunk) => (out += chunk));
  const closed = new Promise((resolve) => child.on('close', resolve));
  child.stdin.end(calls.map(([name, args], id) =>
    JSON.stringify(name === 'tools/list'
      ? { jsonrpc: '2.0', id, method: name }
      : { jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'drawplate_' + name, arguments: args } })
  ).join('\n') + '\n');
  assert.equal(await closed, 0);
  const replies = out.trim().split('\n').map((line) => JSON.parse(line)).sort((a, b) => a.id - b.id);
  return replies.map((reply) => reply.result);
}
const answerOf = (result) => {
  assert.notEqual(result.isError, true, result.content[0].text);
  return JSON.parse(result.content[0].text);
};

let engineModule;
async function wasm() {
  if (!engineModule) {
    const dir = engineDirectory();
    engineModule = await import(pathToFileURL(`${dir}/drawplate_wasm.js`).href);
    await engineModule.default({ module_or_path: fs.readFileSync(`${dir}/drawplate_wasm_bg.wasm`) });
  }
  return engineModule;
}

// ---- P0: Sentinel -----------------------------------------------------------------------------

/** One 24-reading print whose toolhead comes off halfway. The auditor always says VERIFIED. */
async function printWithDetach(t, atReading) {
  const audited = [];
  const downloads = [];
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async (url) => (downloads.push(url), new Response('G28\n')),
    runEngine: async (action, payload) => {
      if (action === 'verify-live') return { result: { verdict: 'PASS', report: { verdict: 'PASS', violations: [] } } };
      audited.push(Buffer.from(payload.telemetryBytes).toString().trim().split('\n').length);
      return { result: { schema: 'drawplate.run-audit/v1', verdict: 'VERIFIED', passed: true, chainSha256: 'x', findings: [] } };
    },
  });
  t.after(() => sentinel.close());
  sentinel.observe({ state: 'standby' });
  for (let i = 1; i <= 24; i += 1) {
    sentinel.observe({
      file: 'part.gcode', totalLayers: 24, layer: i, printS: i * 10,
      state: i === 24 ? 'complete' : 'printing',
      exception: i === 12 ? { code: '0002-0523-0001-0046' } : {},
    });
    if (i === 1) await sentinel.flush();
    atReading?.(i, sentinel);
  }
  await sentinel.flush();
  return { sentinel, audited, downloads };
}

test('P0: turning Sentinel on again while it records changes nothing, so a detach still seals FAILED', async (t) => {
  const plain = await printWithDetach(t);
  assert.deepEqual([plain.sentinel.receipt().body.verdict, plain.audited], ['FAILED', [24]]);

  for (const when of [2, 14, 22]) {
    const resent = await printWithDetach(t, (i, sentinel) => {
      if (i !== when) return;
      const before = sentinel.status();
      assert.deepEqual(sentinel.setEnabled(true), before, 'the answer is the unchanged status');
    });
    assert.deepEqual(resent.audited, [24], `resent at reading ${when}: every reading reached the audit`);
    assert.equal(resent.sentinel.receipt().body.verdict, 'FAILED', `resent at reading ${when}`);
    assert.equal(resent.downloads.length, 1, 'the job file is read once');
  }
});

test('Sentinel still pauses and resumes: a print it did not watch throughout is never sealed', async (t) => {
  const { sentinel, audited } = await printWithDetach(t, (i, s) => {
    if (i === 6) s.setEnabled(false);
    if (i === 8) assert.equal(s.setEnabled(true).coldAttached, true);
  });
  assert.deepEqual([audited, sentinel.receipt().status], [[], 404]);
});

// ---- P1: run audit over MCP -------------------------------------------------------------------

const PART = fs
  .readFileSync(path.join(REPO, 'fixtures/gcode/pla-06.gcode'), 'utf8')
  .replace('; total layer number: 20\n', '; total layer number: 2\n')
  .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ')
  .replace(/^;[ \t]*(filament_type|filament_settings_id|nozzle_diameter).*\n/gim, '');
const SMALL = `; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${PART}`;

test('P1: mcp audit_run takes the number of missing rows, and a cut record is INCOMPLETE', async (t) => {
  const root = tempDir(t);
  fs.writeFileSync(path.join(root, 'job.gcode'), SMALL);
  const telemetry = ['printing', 'complete'].map((state, i) => JSON.stringify({
    state, filename: 'job.gcode', layer: 2, total_layer: 2, print_duration: 5 * (i + 1), filament_used: 33, bedC: 65,
    corexyDriftMm: 0, fileSize: Buffer.byteLength(SMALL), e0: { error_count: 0, retry_count: 0 },
  })).join('\n');
  const job = { inputPath: 'job.gcode', telemetry };
  const [list, whole, none, cut, ...bad] = await mcp([
    ['tools/list'],
    ['audit_run', job],
    ['audit_run', { ...job, missingRows: 0 }],
    ['audit_run', { ...job, missingRows: 500 }],
    ...[-1, 1.5, '500', null].map((missingRows) => ['audit_run', { ...job, missingRows }]),
  ], { root });
  const schema = list.tools.find((tool) => tool.name === 'drawplate_audit_run').inputSchema.properties;
  assert.deepEqual([schema.missingRows.type, schema.missingRows.minimum], ['integer', 0]);
  assert.equal(answerOf(whole).verdict, 'VERIFIED');
  assert.equal(answerOf(none).verdict, 'VERIFIED');
  const audit = answerOf(cut);
  assert.deepEqual([audit.verdict, audit.passed], ['INCOMPLETE', false]);
  assert.match(JSON.stringify(audit.findings), /TELEMETRY_COVERAGE_TRUNCATED/);
  for (const reply of bad) {
    assert.equal(reply.isError, true);
    assert.match(reply.content[0].text, /missingRows/);
  }
});

// ---- P1: the nozzle a project is converted for ------------------------------------------------

/** The U1 project the engine makes for one nozzle size, with that size written in its settings. */
async function projectFor(nozzleMm) {
  const engine = await wasm();
  const handle = engine.convert_and_inspect_3mf(engine.generate_showcase_3mf(), JSON.stringify({ nozzleMm, renderXray: false }));
  try {
    return Buffer.from(handle.take3mfBytes());
  } finally {
    handle.free();
  }
}
const bare3mf = (sizes) =>
  zipOf({
    '3D/3dmodel.model':
      '<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="20"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="1" v2="2" v3="3"/><triangle v1="0" v2="3" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>',
    ...(sizes ? { 'Metadata/project_settings.config': JSON.stringify({ nozzle_diameter: sizes }) } : {}),
  });

test('P1: /v1/convert keeps the nozzle a project was saved with, and says where the size came from', async (t) => {
  const post = await demoServer(t);
  const [p06, p04] = await Promise.all([projectFor(0.6), projectFor(0.4)]);
  const nozzleOf = async (route, body) => {
    const res = await post(route, body);
    const json = await res.json();
    assert.equal(res.status, 200, JSON.stringify(json));
    return json.nozzle;
  };
  assert.deepEqual(await nozzleOf('/v1/convert', p06), { mm: 0.6, source: 'project' });
  assert.deepEqual(await nozzleOf('/v1/convert', p04), { mm: 0.4, source: 'project' });
  const chosen = await nozzleOf('/v1/convert?nozzle=0.4', p06);
  assert.deepEqual([chosen.mm, chosen.source], [0.4, 'requested']);
  assert.match(chosen.warning, /saved for a 0\.6 mm nozzle/);
  const assumed = await nozzleOf('/v1/convert', bare3mf());
  assert.deepEqual([assumed.mm, assumed.source], [0.4, 'assumed']);
  assert.match(assumed.warning, /does not say which nozzle/i);

  // Bytes have no room for words, so the same facts are in the headers.
  const file = await post('/v1/convert?emit=3mf', p06);
  assert.deepEqual([file.headers.get('x-drawplate-nozzle-mm'), file.headers.get('x-drawplate-nozzle-source')], ['0.6', 'project']);
  assert.equal(Buffer.from(await file.arrayBuffer()).equals(await projectAgain(p06, 0.6)), true, 'converted for 0.6 mm');

  for (const sizes of [['0.4', '0.6', '0.4', '0.4'], ['0.2'], ['nonsense']]) {
    const res = await post('/v1/convert', bare3mf(sizes));
    assert.equal(res.status, 400, String(sizes));
    assert.match((await res.json()).error, /Choose 0\.4 or 0\.6 mm/);
    assert.equal((await post('/v1/convert?nozzle=0.6', bare3mf(sizes))).status, 200, 'a chosen size settles it');
  }
});

async function projectAgain(bytes, nozzleMm) {
  const handle = (await wasm()).convert_and_inspect_3mf(bytes, JSON.stringify({ nozzleMm, renderXray: false }));
  try {
    return Buffer.from(handle.take3mfBytes());
  } finally {
    handle.free();
  }
}

test('P1: mcp convert_3mf keeps the nozzle a project was saved with', async (t) => {
  const root = tempDir(t);
  fs.writeFileSync(path.join(root, 'six.3mf'), await projectFor(0.6));
  fs.writeFileSync(path.join(root, 'mixed.3mf'), bare3mf(['0.4', '0.6', '0.4', '0.4']));
  const [kept, chosen, mixed] = await mcp([
    ['convert_3mf', { inputPath: 'six.3mf' }],
    ['convert_3mf', { inputPath: 'six.3mf', nozzleMm: 0.4 }],
    ['convert_3mf', { inputPath: 'mixed.3mf' }],
  ], { root });
  assert.deepEqual(answerOf(kept).nozzle, { mm: 0.6, source: 'project' });
  assert.deepEqual([answerOf(chosen).nozzle.mm, answerOf(chosen).nozzle.source], [0.4, 'requested']);
  assert.equal(mixed.isError, true);
  assert.match(mixed.content[0].text, /Choose 0\.4 or 0\.6 mm/);
});

// ---- P1: which plates a patch covers ----------------------------------------------------------

const twoPlates = () =>
  zipOf({
    'Metadata/project_settings.config': JSON.stringify({ printer_model: 'Snapmaker U1' }),
    'Metadata/plate_1.gcode': SMALL,
    // A nozzle this hot fails in any filament.
    'Metadata/plate_4.gcode': SMALL.replace(/S2\d\d\b/g, 'S390'),
  });

test('P1: /v1/patch names the plate it checked and the ones it did not', async (t) => {
  const post = await demoServer(t);
  const bytes = twoPlates();
  const first = await (await post('/v1/patch', bytes)).json();
  assert.equal(first.afterReport.verdict, 'PASS', JSON.stringify(first.afterReport.violations));
  assert.deepEqual(
    [first.checkedPlate, first.totalPlates, first.unverifiedPlates, first.checkedScope],
    [1, 2, [4], 'single_plate'],
  );
  assert.match(first.scopeNote, /Plate 1 only.*Plate 4/);
  const second = await (await post('/v1/patch?plate=4', bytes)).json();
  assert.deepEqual([second.checkedPlate, second.unverifiedPlates], [4, [1]]);
  assert.equal((await (await post('/v1/verify?plate=4', bytes)).json()).report.verdict, 'FAIL', 'the plate left out is bad');

  const text = await post('/v1/patch?emit=gcode', bytes);
  assert.deepEqual(
    ['checked-plate', 'total-plates', 'unverified-plates'].map((name) => text.headers.get(`x-drawplate-${name}`)),
    ['1', '2', '4'],
  );
  const verified = await (await post('/v1/verify', bytes)).json();
  assert.deepEqual([verified.checkedPlate, verified.totalPlates, verified.unverifiedPlates], [1, 2, [4]]);

  // Loose G-code has no plates to leave out.
  const loose = await (await post('/v1/patch', SMALL)).json();
  assert.deepEqual([loose.checkedPlate, loose.unverifiedPlates, 'scopeNote' in loose], [null, [], false]);
});

test('P1: mcp verify and patch list the plates nobody checked', async (t) => {
  const root = tempDir(t);
  fs.writeFileSync(path.join(root, 'two.gcode.3mf'), twoPlates());
  const replies = await mcp([
    ['verify_gcode', { inputPath: 'two.gcode.3mf' }],
    ['patch_gcode', { inputPath: 'two.gcode.3mf' }],
  ], { root });
  for (const reply of replies) assert.deepEqual(answerOf(reply).unverifiedPlates, [4]);
});

// ---- P2: the Sentinel badge -------------------------------------------------------------------

test('P2: with the printer out of reach, no view of Sentinel says that all is well', () => {
  const live = { mode: 'LIVE', stale: false, state: 'printing' };
  const gone = [{ mode: 'DISCONNECTED', stale: true, state: 'disconnected' }, { ...live, stale: true }];
  assert.match(buildBadge('sentinel', live, { state: 'pass' }), />pass<[\s\S]*/);
  assert.match(buildBadge('sentinel', live, { state: 'pass' }), /#2F7D4F/);
  for (const status of gone) {
    for (const state of ['pass', 'idle', 'checking']) {
      const svg = buildBadge('sentinel', status, { state });
      assert.match(svg, />unavailable</, state);
      assert.doesNotMatch(svg, /#2F7D4F/, state);
      assert.equal(buildTotem(status, { state }).sentinel, 'unknown', state);
      assert.equal(buildHomeAssistant(status, { state }).sentinel_state, 'unavailable', state);
    }
    // What was already wrong stays wrong, and a finished audit is history, not a live claim.
    assert.match(buildBadge('sentinel', status, { state: 'fail' }), />STOP</);
    assert.equal(buildTotem(status, { state: 'fail' }).sentinel, 'stop');
    assert.equal(buildTotem(status, { state: 'warn' }).sentinel, 'warn');
    assert.match(buildBadge('sentinel', status, { state: 'pass', finalOutcome: 'FAILED' }), /#C84312/);
    assert.match(buildBadge('sentinel', status, { state: 'pass', finalOutcome: 'VERIFIED' }), />verified</);
  }
});

// ---- P2: one slow job -------------------------------------------------------------------------

/** Answers in order, like the real worker: `slow` never answers, and anything else waits its `ms`. */
class SerialWorker extends EventEmitter {
  static made = [];
  jobs = Promise.resolve();
  constructor() {
    super();
    SerialWorker.made.push(this);
  }
  postMessage({ id, action, payload }) {
    this.jobs = this.jobs.then(async () => {
      if (action === 'slow') await new Promise(() => {});
      await sleep(payload.ms ?? 0);
      if (!this.dead) this.emit('message', { id, ok: true, elapsedMs: 1, result: action });
    });
  }
  terminate() {
    this.dead = true;
  }
}

test('P2: a job that times out fails alone, and the ones behind it still get their answer', async () => {
  SerialWorker.made = [];
  const runner = createEngineRunner({ createWorker: () => new SerialWorker(), timeoutMs: 60 });
  const slow = runner.run('slow');
  const waiting = [runner.run('a'), runner.run('b')];
  await assert.rejects(slow, (err) => err.statusCode === 504);
  assert.deepEqual((await Promise.all(waiting)).map((r) => r.result), ['a', 'b']);
  assert.deepEqual([SerialWorker.made.length, runner.pendingCount()], [2, 0]);
});

test('P2: time spent waiting behind other jobs does not count against a job', async () => {
  const runner = createEngineRunner({ createWorker: () => new SerialWorker(), timeoutMs: 200 });
  const jobs = Array.from({ length: 5 }, (_, i) => runner.run(`job ${i}`, { ms: 80 }));
  assert.equal((await Promise.all(jobs)).length, 5);
});

// ---- P3: a viewer that stopped reading --------------------------------------------------------

test('P3: a viewer that stops reading is let go, and then the printer stream closes', async (t) => {
  let open = 0;
  const picture = Buffer.concat([Buffer.from([0xff, 0xd8]), Buffer.from('frame'), Buffer.from([0xff, 0xd9])]);
  const printer = http.createServer((_req, res) => {
    open += 1;
    res.writeHead(200, { 'Content-Type': 'multipart/x-mixed-replace; boundary=frame' });
    const timer = setInterval(() => {
      res.write(`--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ${picture.length}\r\n\r\n`);
      res.write(picture);
      res.write('\r\n');
    }, 10);
    res.on('close', () => {
      clearInterval(timer);
      open -= 1;
    });
  });
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => (printer.closeAllConnections(), printer.close()));
  const hub = createCameraHub({
    host: '127.0.0.1', port: printer.address().port, lockDir: tempDir(t), idleCloseMs: 40, tickMs: 10, viewerStallMs: 80,
  });
  t.after(() => hub.stop());
  const viewer = (accepts) => Object.assign(new EventEmitter(), {
    writes: 0,
    writeHead() {},
    end() {},
    write() {
      this.writes += 1;
      return accepts;
    },
    destroy() {
      this.destroyed = true;
      this.emit('close');
    },
  });
  const [healthy, stuck] = [viewer(true), viewer(false)];
  hub.addViewer({}, healthy);
  hub.addViewer({}, stuck);
  await until(() => stuck.destroyed);
  assert.equal(stuck.writes, 1);
  await until(() => healthy.writes > 20);
  assert.deepEqual([hub.state().viewers, healthy.destroyed], [1, undefined], 'a viewer that keeps up stays');

  // One that catches up in time stays too.
  const slow = viewer(false);
  hub.addViewer({}, slow);
  for (let i = 0; i < 10; i += 1) {
    await sleep(20);
    slow.emit('drain');
  }
  assert.equal(slow.destroyed, undefined);

  healthy.emit('close');
  await until(() => slow.destroyed);
  await until(() => open === 0);
});

// ---- Replies are moved, not copied ------------------------------------------------------------

/** The real worker over a made-up engine, so a test decides which memory each reply is in. */
function stubEngine(t, source) {
  const root = tempDir(t);
  const pkg = path.join(root, 'web', 'pkg');
  fs.mkdirSync(pkg, { recursive: true });
  fs.mkdirSync(path.join(root, 'cockpit'));
  for (const name of ['wasm-worker.mjs', 'engine-directory.mjs', 'u1-telemetry.mjs', 'zip.mjs']) {
    fs.copyFileSync(path.join(COCKPIT_DIR, name), path.join(root, 'cockpit', name));
  }
  fs.writeFileSync(path.join(pkg, 'package.json'), '{"type":"module"}');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm_bg.wasm'), 'unused');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm.js'), `export default async function init() {}\n${source}`);
  const runner = createEngineRunner({ workerPath: path.join(root, 'cockpit', 'wasm-worker.mjs') });
  t.after(() => runner.terminate());
  return async (action, payload = {}) => (await runner.run(action, { bytes: Buffer.from('PK'), ...payload })).result;
}

test('the worker moves large replies, and never memory that something else shares', async (t) => {
  const run = stubEngine(t, `
    const shared = new Uint8Array(64).fill(7);
    let last = null;
    export const inspect_upload_kind = () => 'project_3mf';
    export const api_version = () => 'last reply ' + (last === null ? 'none' : last.byteLength ? 'copied' : 'moved');
    const own = () => (last = new Uint8Array(1000).fill(5));
    export const sanitize_project_3mf = own;
    export const translate_3mf_xy = () => (last = shared.subarray(8, 24));
    export const convert_and_inspect_3mf = () => ({
      reportJson: () => '{}', take3mfBytes: own, takeXrayPng: () => shared.subarray(0, 8), free() {},
    });
  `);
  assert.equal((await run('sanitize-3mf')).sanitized.length, 1000);
  assert.equal(await run('version'), 'last reply moved');
  const converted = await run('convert');
  assert.deepEqual([converted.output3mf.length, [...converted.xrayPng]], [1000, Array(8).fill(7)]);
  assert.equal(await run('version'), 'last reply moved');
  // The engine still uses this memory, so it has to survive every reply that shows part of it.
  for (let i = 0; i < 2; i += 1) {
    assert.deepEqual([...(await run('translate3mfXy', { dxMm: 1, dyMm: 1 })).output3mf], Array(16).fill(7));
    assert.equal(await run('version'), 'last reply copied');
  }
});

// ---- MCP tools over the command line program --------------------------------------------------

const TPU_SPIKE = path.join(REPO, 'fixtures/gcode/tpu-spike-06.gcode');
const MACHINE = path.join(REPO, 'fixtures/u1/u1_hardware_snapshot_real.json');
const spool = (head) => ({ head, material: 'PLA', color: 'black', nozzleMm: 0.6, tempC: [190, 230], printTempC: 220, bedC: [35, 65] });

test('mcp: each file tool answers with the program\'s own words, and says what the answer is worth', async (t) => {
  const root = tempDir(t);
  fs.copyFileSync(TPU_SPIKE, path.join(root, 'spike.gcode'));
  fs.copyFileSync(MACHINE, path.join(root, 'u1.json'));
  fs.writeFileSync(path.join(root, 'two.gcode.3mf'), twoPlates());
  fs.writeFileSync(path.join(root, 'part.gcode'), SMALL);
  const before = fs.readdirSync(root).sort();
  const finish = { inputPath: 'part.gcode', failedHead: 1, stopLayer: 1, spools: [spool(1), spool(2)] };
  const [promise, bill, passport, asked, fit, inlineFit, small, plan] = (await mcp([
    ['surface_promise', { inputPath: 'spike.gcode', interfaceMaterial: 'PETG', supportHeads: [2] }],
    ['swap_bill', { inputPath: 'spike.gcode', materials: ['PLA', null, null, 'TPU'], swapSeconds: 12.5 }],
    ['passport', { inputPath: 'two.gcode.3mf' }],
    ['asked_vs_got', { inputPath: 'two.gcode.3mf' }],
    ['my_u1_fit', { inputPath: 'spike.gcode', machinePath: 'u1.json' }],
    ['my_u1_fit', { gcode: SMALL, machineStatus: {}, headMap: [1, 2, 3, 4] }],
    ['shrink', { inputPath: 'spike.gcode', code: 'VOLUMETRIC_OVERFLOW' }],
    ['finish_part', finish],
  ], { root })).map(answerOf);
  assert.deepEqual([promise.result.schema, promise.command], ['drawplate.surface-promise/v1', 'surface-promise']);
  assert.equal(promise.outcome, { KEPT: 'GOOD', BROKEN: 'PROBLEM_FOUND', UNKNOWN: 'NOT_ENOUGH_INFORMATION' }[promise.result.overall]);
  assert.equal(bill.outcome, 'GOOD');
  assert.equal(bill.result.schema.startsWith('drawplate.swap-bill/'), true);
  assert.deepEqual([passport.result.verdict, passport.outcome], ['REFUSE', 'PROBLEM_FOUND']);
  assert.equal(asked.result.length, 2, 'one answer per plate');
  assert.deepEqual([fit.result.verdict, fit.outcome], ['PASS', 'GOOD']);
  // An empty status says nothing about the machine, and that is not a pass.
  assert.deepEqual([inlineFit.result.verdict, inlineFit.outcome], ['UNKNOWN_MACHINE_PROFILE', 'NOT_ENOUGH_INFORMATION']);
  assert.deepEqual([small.result.shrunkFails, small.outputPath], [true, null]);
  assert.deepEqual([plan.result.verdict, plan.result.printTested, plan.outputPath], ['PROVEN', false, null]);
  assert.match(plan.result.warning, /ever been printed/);
  assert.match(plan.note, /Nothing was saved/);
  assert.deepEqual(fs.readdirSync(root).sort(), before, 'nothing was written');

  const saved = { ...finish, outputPath: 'finish.gcode' };
  const [kept, again] = await mcp([['finish_part', saved], ['finish_part', saved]], { root });
  assert.equal(fs.realpathSync(answerOf(kept).outputPath), fs.realpathSync(path.join(root, 'finish.gcode')));
  assert.equal(again.isError, true, 'a second run never writes over the first');
});

test('mcp: file tools refuse values that could become another option, and paths outside the folder', async (t) => {
  const root = tempDir(t);
  const outside = tempDir(t);
  fs.writeFileSync(path.join(outside, 'secret.json'), '{}');
  fs.symlinkSync(path.join(outside, 'secret.json'), path.join(root, 'link.json'));
  const gcode = SMALL;
  const refused = {
    'surface_promise --': { gcode, interfaceMaterial: '--json' },
    'surface_promise comma': { gcode, interfaceMaterial: 'PETG,PLA' },
    'surface_promise none': { gcode },
    'swap_bill': { gcode, materials: ['PLA', '; touch x'] },
    'swap_bill plate': { gcode, plate: '1 --fix out' },
    'swap_bill seconds': { gcode, swapSeconds: '5' },
    'passport': { base64_file: Buffer.from(gcode).toString('base64') },
    'asked_vs_got': { gcode, projectPath: '../secret.3mf' },
    'my_u1_fit link': { gcode, machinePath: 'link.json' },
    'my_u1_fit none': { gcode },
    'shrink': { gcode, code: '--out' },
    'shrink missing': { gcode, code: 'NOT_IN_THIS_FILE' },
    'shrink output': { gcode, code: 'VOLUMETRIC_OVERFLOW', outputPath: 'x.sh' },
    'finish_part stops': { gcode, failedHead: 1, stopLayer: 1, stopLine: 5, spools: [spool(1)] },
    'finish_part flag': { gcode, failedHead: 1, stopLayer: 1, spools: [spool(1)], allowMaterialChange: 'true' },
  };
  const replies = await mcp(Object.entries(refused).map(([name, args]) => [name.split(' ')[0], args]), { root });
  Object.keys(refused).forEach((name, i) => {
    assert.equal(replies[i].isError, true, name);
    assert.doesNotMatch(replies[i].content[0].text, /drawplate-mcp-|\/Users\/|\/var\/|\/tmp\//, name);
  });
  assert.deepEqual(fs.readdirSync(root), ['link.json']);
});

test('CRP-E11: file tools refuse an archive that unpacks to over 256 MB before they start the program', async (t) => {
  const root = tempDir(t);
  // Sizes as the file list gives them. The files themselves stay tiny.
  const claiming = (sizes) => {
    const zip = Buffer.from(zipOf(Object.fromEntries(sizes.map((_, i) => [`Metadata/plate_${i + 1}.gcode`, 'G28\n']))));
    let at = zip.indexOf(Buffer.from('PK\x01\x02'));
    for (const size of sizes) {
      zip.writeUInt32LE(size, at + 24);
      at = zip.indexOf(Buffer.from('PK\x01\x02'), at + 46);
    }
    return zip;
  };
  const MB = 1024 * 1024;
  assert.equal(unpackedSize(claiming([100 * MB, 156 * MB])), MAX_UNPACKED_BYTES);
  assert.equal(unpackedSize(claiming([0xffffffff])), null, 'a size it cannot read is not a small one');
  assert.equal(unpackedSize(Buffer.from('PK\x03\x04 cut off')), null);

  // The program leaves a mark when it runs, so a refusal after the start would show.
  const mark = path.join(root, 'started');
  const cli = path.join(root, 'cli');
  fs.writeFileSync(cli, `#!${process.execPath}\nrequire('fs').writeFileSync(${JSON.stringify(mark)}, ''); console.log('{}');`, { mode: 0o755 });
  fs.writeFileSync(path.join(root, 'big.gcode.3mf'), claiming([200 * MB, 100 * MB]));
  fs.writeFileSync(path.join(root, 'fits.gcode.3mf'), claiming([200 * MB, 56 * MB]));
  fs.writeFileSync(path.join(root, 'project.3mf'), claiming([300 * MB]));
  const call = (args) => mcp([['asked_vs_got', args]], { root, env: { DRAWPLATE_CLI: cli } });
  for (const [args, words] of [
    [{ inputPath: 'big.gcode.3mf' }, /This archive unpacks to 300 MB, and the limit here is 256 MB/],
    [{ inputPath: 'fits.gcode.3mf', projectPath: 'project.3mf' }, /The project unpacks to 300 MB/],
  ]) {
    const [reply] = await call(args);
    assert.equal(reply.isError, true);
    assert.match(reply.content[0].text, words);
    assert.equal(fs.existsSync(mark), false);
  }
  assert.equal((await call({ inputPath: 'fits.gcode.3mf' }))[0].isError, undefined);
  assert.equal(fs.existsSync(mark), true);
});

test('mcp: file tools say how to get a missing or old program, and pass it no tokens', async (t) => {
  const dir = tempDir(t);
  const program = (name, body) => {
    const file = path.join(dir, name);
    fs.writeFileSync(file, `#!${process.execPath}\n${body}`, { mode: 0o755 });
    return file;
  };
  const call = async (cli, env = {}) =>
    (await mcp([['swap_bill', { gcode: 'G28\n' }]], { env: { DRAWPLATE_CLI: cli, ...env } }))[0];
  const missing = await call(path.join(dir, 'nope'));
  assert.match(missing.content[0].text, /cargo build --locked --release -p drawplate-cli/);
  const old = await call(program('old', 'console.error("Unknown command: swap-bill"); process.exit(2);'));
  assert.match(old.content[0].text, /too old/);
  const spy = answerOf(await call(
    program('spy', 'console.log(JSON.stringify({ argv: process.argv.slice(2), env: Object.keys(process.env), cwd: process.cwd() }));'),
    { DRAWPLATE_RO_TOKEN: 'secret' },
  )).result;
  assert.deepEqual(spy.argv, ['swap-bill', 'input.gcode', '--json']);
  assert.ok(!spy.env.some((name) => /DRAWPLATE|TOKEN/.test(name)), String(spy.env));
  assert.equal(fs.existsSync(spy.cwd), false, 'the private folder is gone');
});
