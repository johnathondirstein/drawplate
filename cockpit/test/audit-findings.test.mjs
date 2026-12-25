/** Regressions for the forensic audit: filament names, unloaded bays, forwarded options and plates. */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { Worker } from 'node:worker_threads';
import { crc32 } from '../zip.mjs';
import { engineDirectory } from '../engine-directory.mjs';
import { createEngineRunner } from '../engine-runner.mjs';
import { createOrcaBridge } from '../orca-bridge.mjs';
import { createSentinel, deriveLivePolicyHint } from '../sentinel.mjs';
import { createCockpitServer } from '../server.mjs';
import { fakeOrca, fakeProfiles } from './orca-fixture.mjs';

const COCKPIT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

const bay = (material, extra = {}) => ({ material, nozzleMm: 0.4, feed: 'loaded', filamentDetected: true, ...extra });
const EMPTY = bay(null, { feed: 'empty', filamentDetected: false });

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-audit-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

// ---- Filament names and unloaded bays ----------------------------------------------------------

test('every bay filament is read by whole words, whatever the vendor wrote first', () => {
  const names = {
    'Snapmaker PLA Matte': 'PLA',
    'PLA-CF': 'PLA',
    'Generic PETG': 'PETG',
    PCTG: 'PETG',
    'CPE HG100': 'PETG',
    'PETG CF': 'PETG-CF',
    'Generic TPU 95A': 'TPU',
    TPU95A: 'TPU',
    'Fiberon TPE': 'TPU',
    'PolyFlex TPU90': 'TPU',
    'PEBA 90A': 'PEBA',
    'Polymaker ASA': 'ASA',
    'PC-ABS': 'PC',
    BVOH: 'PVA',
    'PA6-CF': 'PA',
    'PAHT-CF': 'PA',
    Nylon: 'PA',
  };
  for (const [material, family] of Object.entries(names)) {
    const hint = deriveLivePolicyHint([bay(material), bay('PLA'), bay('PLA'), bay('PLA')]);
    assert.equal(hint.polymers?.[0], family, material);
  }
});

test('an unloaded bay keeps the other heads, and is listed for the worker', () => {
  assert.deepEqual(deriveLivePolicyHint([bay('PETG'), bay('ABS'), EMPTY, bay('PA')]), {
    nozzleMm: 0.4,
    polymers: ['PETG', 'ABS', 'PLA', 'PA'],
    unloadedHeads: [3],
  });
  // A spool that is in but has no name the engine knows is never guessed at.
  for (const unknown of [bay(null), bay('HIPS')]) {
    assert.equal(deriveLivePolicyHint([bay('PLA'), unknown, bay('PLA'), bay('PLA')]).polymers, undefined);
  }
  assert.equal(deriveLivePolicyHint([EMPTY, EMPTY, EMPTY, EMPTY]).polymers, undefined);
  // The engine takes no filaments without a nozzle size.
  const mixed = [bay('PLA', { nozzleMm: 0.6 }), bay('PLA'), EMPTY, bay('PLA')];
  assert.equal(deriveLivePolicyHint(mixed).polymers, undefined);
});

test('Sentinel tells both engine calls which bays were unloaded', async (t) => {
  const sent = {};
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    runEngine: async (action, payload) => {
      sent[action] = payload.unloadedHeads;
      if (action === 'audit-run') return { result: { verdict: 'INCOMPLETE', passed: false, findings: [] } };
      return { result: { verdict: 'PASS', report: { verdict: 'PASS', violations: [] } } };
    },
  });
  t.after(() => sentinel.close());
  const job = { file: 'part.gcode', totalLayers: 2 };
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...job, state: 'printing', layer: 0, printS: 1 }, { bays: [bay('PLA'), EMPTY, bay('PLA'), EMPTY] });
  await sentinel.flush();
  sentinel.observe({ ...job, state: 'complete', layer: 2, printS: 9 });
  await sentinel.flush();
  assert.deepEqual(sent, { 'verify-live': [2, 4], 'audit-run': [2, 4] });
});

// ---- What reaches the engine -------------------------------------------------------------------

/** The real worker over an engine that only answers with the options it was given. */
function recordingWorker(t) {
  const root = tempDir(t);
  const pkg = path.join(root, 'web', 'pkg');
  fs.mkdirSync(pkg, { recursive: true });
  fs.mkdirSync(path.join(root, 'cockpit'));
  for (const name of ['mcp.mjs', 'cli-tools.mjs', 'engine-runner.mjs', 'wasm-worker.mjs', 'engine-directory.mjs', 'u1-telemetry.mjs', 'zip.mjs']) {
    fs.copyFileSync(path.join(COCKPIT_DIR, name), path.join(root, 'cockpit', name));
  }
  fs.writeFileSync(path.join(pkg, 'package.json'), '{"type":"module"}');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm_bg.wasm'), 'unused');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm.js'), `
    export default async function init() {}
    export const inspect_upload_kind = () => 'gcode';
    export const verify_gcode_receipt_json = (bytes, options) => JSON.stringify({ options: JSON.parse(options) });
    export const audit_print_run_json = (bytes, telemetry, peel, options) => JSON.stringify({ options: JSON.parse(options) });
  `);
  return path.join(root, 'cockpit');
}

test('the worker passes on allowances only when they are exactly true', async (t) => {
  const cockpit = recordingWorker(t);
  const runner = createEngineRunner({ createWorker: () => new Worker(path.join(cockpit, 'wasm-worker.mjs')) });
  t.after(() => runner.terminate());
  const options = async (payload) => (await runner.run('verify', { bytes: Buffer.from('G28'), ...payload })).result.options;
  assert.deepEqual(await options({ allowFullBed: true, allowHighSwaps: true }), { allowFullBed: true, allowHighSwaps: true });
  assert.deepEqual(await options({ allowFullBed: 'false', allowHighSwaps: false }), {});
});

test('the worker refuses a bad plate number for raw G-code, as the engine does', async (t) => {
  const runner = createEngineRunner({ workerPath: path.join(COCKPIT_DIR, 'wasm-worker.mjs') });
  t.after(() => runner.terminate());
  for (const action of ['verify', 'patch']) {
    const run = (plate) => runner.run(action, { bytes: Buffer.from('G28\n'), plate });
    for (const plate of [0, -1, 1.5, '1']) {
      await assert.rejects(run(plate), /Plate numbers are whole numbers starting at 1/, `${action} ${JSON.stringify(plate)}`);
    }
    for (const plate of [undefined, null, 1]) await run(plate);
  }
});

test('mcp: drawplate_verify_gcode offers and forwards both allowances', async (t) => {
  const cockpit = recordingWorker(t);
  const child = spawn(process.execPath, [path.join(cockpit, 'mcp.mjs')], { stdio: ['pipe', 'pipe', 'inherit'] });
  t.after(() => child.kill());
  let out = '';
  child.stdout.on('data', (chunk) => (out += chunk));
  const done = new Promise((resolve) => child.on('close', resolve));
  const call = { name: 'drawplate_verify_gcode', arguments: { gcode: 'G28', allowFullBed: true, allowHighSwaps: true } };
  child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list' })}\n`);
  child.stdin.end(`${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: call })}\n`);
  await done;
  const replies = Object.fromEntries(out.trim().split('\n').map(JSON.parse).map((r) => [r.id, r.result]));
  const schema = replies[1].tools.find((tool) => tool.name === 'drawplate_verify_gcode').inputSchema.properties;
  assert.deepEqual([schema.allowFullBed.type, schema.allowHighSwaps.type], ['boolean', 'boolean']);
  assert.deepEqual(JSON.parse(replies[2].content[0].text).options, { allowFullBed: true, allowHighSwaps: true });
});

async function listen(t, server) {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  return `http://127.0.0.1:${server.address().port}`;
}

const post = (url, body = 'G28\n') =>
  fetch(url, { method: 'POST', headers: { 'content-type': 'application/octet-stream' }, body });

test('HTTP: /v1/verify forwards the allowances and /v1/convert forwards the filaments', async (t) => {
  const workerPath = path.join(tempDir(t), 'echo.mjs');
  fs.writeFileSync(workerPath, `
    import { parentPort } from 'node:worker_threads';
    parentPort.on('message', ({ id, action, payload }) => {
      const { bytes, ...sent } = payload;
      const result = action === 'convert' ? { report: sent } : { receipt: sent, report: {} };
      parentPort.postMessage({ id, ok: true, elapsedMs: 0, result });
    });
  `);
  const base = await listen(t, createCockpitServer({ demo: true, workerPath }));

  const verified = await (await post(`${base}/v1/verify?allowFullBed=true&allowHighSwaps=1`)).json();
  assert.deepEqual([verified.receipt.allowFullBed, verified.receipt.allowHighSwaps], [true, true]);
  const plain = await (await post(`${base}/v1/verify?allowFullBed=false`)).json();
  assert.equal('allowFullBed' in plain.receipt, false);
  assert.equal((await post(`${base}/v1/verify?allowFullBed=maybe`)).status, 400);

  const converted = await (await post(`${base}/v1/convert?polymers=PETG,ABS,PLA,TPU`, 'PK')).json();
  assert.deepEqual(converted.report.polymers, ['PETG', 'ABS', 'PLA', 'TPU']);
  assert.equal((await post(`${base}/v1/convert?polymers=PETG`, 'PK')).status, 400);
});

// ---- The real engine: unloaded heads and archives with several plates ---------------------------

/** A stored zip, which is all a sliced archive needs to be. */
function zip(files) {
  const local = [];
  const central = [];
  let offset = 0;
  for (const [name, content] of Object.entries(files)) {
    const file = Buffer.from(name);
    const data = Buffer.from(content);
    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50, 0);
    header.writeUInt32LE(crc32(data), 14);
    header.writeUInt32LE(data.length, 18);
    header.writeUInt32LE(data.length, 22);
    header.writeUInt16LE(file.length, 26);
    const entry = Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50, 0);
    entry.writeUInt32LE(crc32(data), 16);
    entry.writeUInt32LE(data.length, 20);
    entry.writeUInt32LE(data.length, 24);
    entry.writeUInt16LE(file.length, 28);
    entry.writeUInt32LE(offset, 42);
    local.push(header, file, data);
    central.push(entry, file);
    offset += header.length + file.length + data.length;
  }
  const directory = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(central.length / 2, 8);
  end.writeUInt16LE(central.length / 2, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, directory, end]);
}

const archive = (plates) =>
  zip({
    'Metadata/project_settings.config': JSON.stringify({
      printer_model: 'Snapmaker U1',
      nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'],
      filament_type: ['PETG', 'PLA', 'TPU', 'PLA'],
    }),
    ...Object.fromEntries(Object.entries(plates).map(([n, gcode]) => [`Metadata/plate_${n}.gcode`, gcode])),
  });

/** About 7.7 mm3/s on the TPU head: inside the 95A HF limit and far over the plain TPU one. */
const TPU_BODY = [
  '; nozzle_diameter = 0.6,0.6,0.6,0.6',
  'G90', 'M83', 'G28', 'M190 S50', 'T2', 'M109 T2 S230',
  ';LAYER_CHANGE', ';TYPE:Outer wall',
  'G1 Z0.24 F1200', 'G1 X50 Y50 F12000', 'G1 X120 E3.2 F4200',
  '',
].join('\n');
const TYPES = '; filament_type = PETG;PLA;TPU;PLA\n';
const GOOD = `${TYPES}; filament_settings_id = Snapmaker PETG HF;Snapmaker PLA Matte;Snapmaker TPU 95A HF;Snapmaker PLA Matte\n${TPU_BODY}`;
const TOO_FAST = `${TYPES}${TPU_BODY}`;

function startEngine(t) {
  const engine = createEngineRunner({ workerPath: path.join(COCKPIT_DIR, 'wasm-worker.mjs') });
  t.after(() => engine.terminate());
  return async (action, payload) => (await engine.run(action, payload)).result;
}

async function directEngine() {
  const dir = engineDirectory();
  const wasm = await import(pathToFileURL(`${dir}/drawplate_wasm.js`).href);
  await wasm.default({ module_or_path: fs.readFileSync(`${dir}/drawplate_wasm_bg.wasm`) });
  return (bytes, options = {}) => JSON.parse(wasm.verify_gcode_receipt_json(Buffer.from(bytes), JSON.stringify(options)));
}

test('an unloaded head is checked as the file says, never as the stand-in filament', async (t) => {
  const run = startEngine(t);
  const direct = await directEngine();
  const hint = deriveLivePolicyHint([
    bay('PETG', { nozzleMm: 0.6 }), bay('PLA', { nozzleMm: 0.6 }),
    { ...EMPTY, nozzleMm: 0.6 }, bay('PLA', { nozzleMm: 0.6 }),
  ]);
  assert.deepEqual([hint.polymers[2], hint.unloadedHeads], ['PLA', [3]]);

  // Read as the stand-in PLA this file would pass. It prints TPU, so it must not.
  assert.equal(direct(TOO_FAST, { nozzleMm: 0.6, polymers: hint.polymers }).report.verdict, 'PASS');
  const plain = await run('verify', { bytes: Buffer.from(TOO_FAST), ...hint });
  assert.equal(plain.report.verdict, 'FAIL');
  assert.deepEqual(plain.receipt, direct(TOO_FAST, { nozzleMm: 0.6, polymers: ['PETG', 'PLA', 'TPU', 'PLA'] }).receipt);

  // A preset the engine has limits for is kept.
  const named = await run('verify', { bytes: Buffer.from(GOOD), ...hint });
  assert.equal(named.report.verdict, 'PASS', JSON.stringify(named.report.violations));
});

test('verify-slice checks every plate and answers with the worst one', async (t) => {
  const run = startEngine(t);
  const bytes = archive({ 1: GOOD, 2: TOO_FAST });
  const all = await run('verify-slice', { bytes });
  assert.deepEqual(all.plates.map((p) => [p.plate, p.verdict]), [[1, 'PASS'], [2, 'FAIL']]);
  assert.deepEqual([all.verdict, all.report.verdict, all.output3mf], ['FAIL', 'FAIL', null]);
  assert.deepEqual(all.plateInfo, { plate: 2, plateCount: 2, entryName: 'Metadata/plate_2.gcode' });

  const clean = archive({ 1: GOOD, 3: GOOD });
  const passed = await run('verify-slice', { bytes: clean });
  assert.deepEqual([passed.verdict, passed.plates.map((p) => p.plate)], ['PASS', [1, 3]]);
  assert.deepEqual(Buffer.from(passed.output3mf), clean);
});

test('verify-slice takes a plate number, and keeps back an archive it only partly checked', async (t) => {
  const run = startEngine(t);
  const bytes = archive({ 1: GOOD, 2: TOO_FAST });
  const one = await run('verify-slice', { bytes, plate: 1 });
  assert.deepEqual([one.verdict, one.plates.length, one.plateInfo.plate], ['PASS', 1, 1]);
  assert.equal(one.output3mf, null, 'plate 2 was not looked at');
  await assert.rejects(run('verify-slice', { bytes, plate: 5 }), /Plate 5 not found.*1, 2/);
});

test('the Orca bridge sends the unloaded bays and reports each plate', async (t) => {
  const sent = [];
  const plates = [1, 2].map((plate) => ({ plate, verdict: 'PASS' }));
  const profiles = fakeProfiles(t);
  const bridge = createOrcaBridge({
    discoverFn: () => ({ available: true, binaryPath: '/fake/Snapmaker_Orca', appBundlePath: null }),
    pairFn: () => ({ paired: true }),
    profilesDirFn: () => profiles,
    getLiveContext: () => ({ nozzleMm: 0.4, polymers: ['PLA', 'PETG', 'PLA', 'TPU'], unloadedHeads: [3] }),
    runEngine: async (action, payload) => {
      if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
      sent.push(payload.unloadedHeads);
      return { result: { verdict: 'PASS', plates, plateInfo: { plate: 1, plateCount: 2 } } };
    },
    execFileFn: fakeOrca(),
  });
  t.after(() => bridge.close());
  const live = await bridge.sliceVerify({ bytes: Buffer.from('PK') });
  assert.deepEqual([live.plates, live.plateInfo.plateCount], [plates, 2]);
  // Filaments chosen by hand have no stand-ins.
  await bridge.sliceVerify({ bytes: Buffer.from('PK'), polymers: ['PLA', 'PLA', 'PLA', 'PLA'] });
  assert.deepEqual(sent, [[3], undefined]);
});

test('the browser build and API agree even with stale top-level web/pkg files', async (t) => {
  const root = tempDir(t);
  fs.mkdirSync(path.join(root, 'cockpit'));
  const mod = path.join(root, 'cockpit', 'engine-directory.mjs');
  fs.copyFileSync(path.join(COCKPIT_DIR, 'engine-directory.mjs'), mod);
  const { engineDirectory: directory } = await import(pathToFileURL(mod).href);
  function pair(folder) {
    const dir = path.join(root, 'web', folder);
    fs.mkdirSync(dir, { recursive: true });
    for (const name of ['drawplate_wasm.js', 'drawplate_wasm_bg.wasm']) fs.writeFileSync(path.join(dir, name), folder);
    return fs.realpathSync(dir);
  }
  const legacy = pair('pkg');
  assert.equal(directory(), legacy);
  const source = pair('public/pkg');
  const dist = pair('dist/pkg');
  assert.equal(directory(), source);
  fs.writeFileSync(path.join(root, 'web', 'dist', 'index.html'), 'built');
  assert.equal(directory(), dist);
});

test('a pending first reading is distinct from a failure, disconnect or live printer', async (t) => {
  const { createServer } = await import('node:http');
  const { setTimeout: delay } = await import('node:timers/promises');
  const reads = [];
  const printer = createServer((req, res) => {
    assert.equal(req.method, 'GET');
    assert.ok(req.url.startsWith('/printer/objects/query?'));
    reads.push(res);
  });
  await listen(t, printer);
  const base = await listen(t, createCockpitServer({
    printer: '127.0.0.1', moonrakerPort: printer.address().port,
    sentinel: false, orca: false, pollIntervalMs: 60_000,
  }));
  const get = async (route) => (await fetch(base + route)).json();
  const toggle = async (u1Connected) => {
    const response = await fetch(base + '/v1/link', {
      method: 'POST', headers: { 'content-type': 'application/json', origin: base },
      body: JSON.stringify({ u1Connected }),
    });
    assert.equal(response.status, 200);
    return response.json();
  };
  async function until(predicate) {
    for (let n = 0; n < 100; n++) {
      const reply = await get('/v1/link');
      if (predicate(reply)) return reply;
      await delay(10);
    }
    assert.fail('Connection state did not settle');
  }
  await until(() => reads.length === 1);
  for (const path of ['/api/status', '/v1/link']) {
    const reply = await get(path);
    assert.equal(reply.connecting, true);
    assert.equal(reply.stale, true);
    assert.equal(reply.mode, 'DISCONNECTED');
  }
  reads[0].writeHead(403).end();
  const stopped = await until((r) => !r.connecting);
  assert.equal(stopped.stale, true);
  assert.equal(stopped.connectionIssue, 'access_denied');
  assert.equal((await toggle(false)).u1Connected, false);
  assert.equal((await toggle(true)).connecting, true);
  await until(() => reads.length === 2);
  // Disconnect before the held response can report back.
  assert.ok(!(await toggle(false)).connecting);
  const retry = await toggle(true);
  assert.ok(retry.connecting && retry.stale);
  await until(() => reads.length === 3);
  reads[2].end(JSON.stringify({ result: { eventtime: 201, status: { print_stats: { state: 'standby' } } } }));
  const live = await until((r) => r.mode === 'LIVE');
  assert.ok(!live.stale && !live.connecting);
  assert.equal(live.connectionIssue, undefined);
  assert.equal(reads.length, 3);
  const demo = await listen(t, createCockpitServer({ demo: true }));
  assert.ok(!(await (await fetch(demo + '/v1/link')).json()).connecting);
});

// ---- Run audit: chosen filaments are not a live reading ----------------------------------------

/** The PLA excerpt made whole, with the given headers in front of it. */
const auditPart = (headers) =>
  Buffer.from(
    headers +
      fs
        .readFileSync(path.join(COCKPIT_DIR, '..', 'fixtures', 'gcode', 'pla-06.gcode'), 'utf8')
        .replace('; total layer number: 20\n', '; total layer number: 2\n')
        .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ')
        .replace(/^;[ \t]*(filament_type|filament_settings_id|nozzle_diameter).*\n/gim, ''),
  );

const finishedTrace = (filename, fileSize) =>
  ['printing', 'complete']
    .map((state, i) =>
      JSON.stringify({
        state, filename, layer: 2, total_layer: 2, print_duration: 5 * (i + 1),
        filament_used: 33, bedC: 65, corexyDriftMm: 0, fileSize,
        e0: { error_count: 0, retry_count: 0 },
      }),
    )
    .join('\n') + '\n';

test('audit-run with chosen filaments gives one chain from the CLI, the SDK and the worker', async (t) => {
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) =>
    String(url).startsWith('file:')
      ? new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } })
      : realFetch(url, init);
  t.after(() => (globalThis.fetch = realFetch));
  const sdk = await import('../../web/public/sdk/drawplate.js');
  const runner = createEngineRunner({ workerPath: path.join(COCKPIT_DIR, 'wasm-worker.mjs') });
  t.after(() => runner.terminate());
  const dir = tempDir(t);
  const cli = path.join(COCKPIT_DIR, '..', 'target', 'debug', 'drawplate');
  const options = { polymers: ['PLA', 'PLA', 'PLA', 'PLA'], nozzleMm: 0.6 };

  // The second file disagrees with itself: its type says PLA and its preset says PETG.
  for (const [label, preset] of [['matching header', 'Generic PLA'], ['conflicting header', 'Generic PETG']]) {
    const bytes = auditPart(
      `; filament_type = PLA;PLA;PLA;PLA\n; filament_settings_id = ${Array(4).fill(`"${preset}"`).join(';')}\n` +
        '; nozzle_diameter = 0.6,0.6,0.6,0.6\n',
    );
    const trace = finishedTrace('job.gcode', bytes.length);
    fs.writeFileSync(path.join(dir, 'job.gcode'), bytes);
    fs.writeFileSync(path.join(dir, 'trace.jsonl'), trace);
    const fromCli = await new Promise((resolve, reject) => {
      const child = spawn(cli, [
        'audit-run', path.join(dir, 'job.gcode'), '--telemetry', path.join(dir, 'trace.jsonl'),
        '--polymers', options.polymers.join(','), '--nozzle', '0.6', '--json',
      ]);
      let out = '';
      child.stdout.on('data', (chunk) => (out += chunk));
      child.on('error', reject);
      child.on('close', () => resolve(JSON.parse(out)));
    });
    const call = { ...options, expectedFilename: 'job.gcode' };
    const fromSdk = await sdk.auditRun(bytes, trace, call);
    const fromWorker = (await runner.run('audit-run', { bytes, telemetryBytes: Buffer.from(trace), ...call })).result;
    assert.equal(fromSdk.chainSha256, fromCli.chainSha256, `${label}: SDK and CLI`);
    assert.equal(fromWorker.chainSha256, fromCli.chainSha256, `${label}: worker and CLI`);
    assert.equal(fromWorker.verdict, fromCli.verdict, label);
    assert.equal(fromWorker.verdict, 'VERIFIED', `${label}: ${JSON.stringify(fromWorker.findings)}`);
  }
});

test('the worker keeps a stated material source and the archive size for a run audit', async (t) => {
  const cockpit = recordingWorker(t);
  const runner = createEngineRunner({ createWorker: () => new Worker(path.join(cockpit, 'wasm-worker.mjs')) });
  t.after(() => runner.terminate());
  const options = async (extra) =>
    (await runner.run('audit-run', {
      bytes: Buffer.from('G28'), telemetryBytes: Buffer.from('{}'),
      polymers: ['PLA', 'PLA', 'PLA', 'PLA'], nozzleMm: 0.6, ...extra,
    })).result.options;
  assert.equal((await options({})).inferredMaterials, undefined, 'a choice is not a reading');
  assert.equal((await options({ inferredMaterials: 'archive' })).inferredMaterials, 'archive');
  assert.equal((await options({ inferredMaterials: 'live' })).inferredMaterials, 'live');
  assert.equal((await options({ containerBytes: 4321 })).containerBytes, 4321);
});

test('Sentinel says its run-audit filaments came from the printer', async (t) => {
  const sent = {};
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    runEngine: async (action, payload) => {
      sent[action] = [payload.polymers?.length, payload.inferredMaterials];
      if (action === 'audit-run') return { result: { verdict: 'INCOMPLETE', passed: false, findings: [] } };
      return { result: { verdict: 'PASS', report: { verdict: 'PASS', violations: [] } } };
    },
  });
  t.after(() => sentinel.close());
  const job = { file: 'part.gcode', totalLayers: 2 };
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...job, state: 'printing', layer: 0, printS: 1 }, { bays: [bay('PLA'), bay('PLA'), bay('PLA'), bay('PLA')] });
  await sentinel.flush();
  sentinel.observe({ ...job, state: 'complete', layer: 2, printS: 9 });
  await sentinel.flush();
  assert.deepEqual(sent['audit-run'], [4, 'live']);
});
