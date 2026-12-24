/** Regressions for the forensic audit: plates, filament names and what the engine is sent. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { footprintOfTriangles, onFirstPlate } from '../src/lib/bedTopography.ts';
import { drawplateWorker, NOZZLE_WINDOW_C } from '../src/lib/drawplate.ts';
import { family, solveHeads } from '../src/lib/headSolver.ts';
import { polymerFamily } from '../src/lib/polymer.ts';
import { evaluatePreflight } from '../src/lib/preflight.ts';
import { polymerFamily as cockpitFamily } from '../../cockpit/u1-telemetry.mjs';

const source = (file) => fs.readFileSync(new URL(`../${file}`, import.meta.url), 'utf8');

/* P0-3: plates in rows */

test('parts on the second row of plates never join the first plate', () => {
  const at = (x, y) => [x, y, 0, x + 20, y, 0, x, y + 20, 0];
  const first = at(10, 20),
    right = at(400, 20),
    nextRow = at(10, -300),
    left = at(-300, 20);
  assert.deepEqual(footprintOfTriangles([...first, ...right, ...nextRow, ...left]), {
    minX: 10,
    maxX: 30,
    minY: 20,
    maxY: 40,
  });
  assert.equal(footprintOfTriangles(nextRow), undefined);
  // A part that hangs a little over the front or left edge is still on this plate.
  assert.equal(onFirstPlate(at(-20, -20), 0), true);
});

test('every view of the first plate uses the same test for it', () => {
  for (const file of [
    'src/components/ProjectMode.tsx',
    'src/components/ToolpathViewport.tsx',
    'src/components/studio/ShareCardButton.tsx',
  ]) {
    assert.match(source(file), /onFirstPlate\(p, /, file);
    assert.doesNotMatch(source(file), /\b297\b/, file);
  }
});

/* P0-4 and P1-8: filament names */

const NAMES = {
  'Snapmaker PLA Matte': 'PLA',
  'PLA+': 'PLA',
  'PLA SnapSpeed': 'PLA',
  'PLA-CF': 'PLA',
  'PLA CF': 'PLA',
  'Generic PETG': 'PETG',
  PCTG: 'PETG',
  CPE: 'PETG',
  'PETG-CF': 'PETG-CF',
  'PETG CF': 'PETG-CF',
  'PETG-GF': 'PETG-CF',
  'Generic TPU 95A': 'TPU',
  TPU95A: 'TPU',
  TPE: 'TPU',
  'Generic FLEX': 'TPU',
  'PEBA 90A': 'PEBA',
  'Polymaker ASA': 'ASA',
  'Generic ABS-GF': 'ABS',
  'PA-CF': 'PA',
  'PA6-CF': 'PA',
  'PA12-CF': 'PA',
  PAHT: 'PA',
  'PPA-CF': 'PA',
  Nylon: 'PA',
  'PolyMax PC': 'PC',
  BVOH: 'PVA',
  'eSUN PVA': 'PVA',
  // Everyday words in a preset name, read as the engine reads them (bambu_color.rs).
  'PLA PA0.02': 'PLA',
  'PLA PA 0.02': 'PLA',
  'PETG PA settings': 'PETG',
  'PLA PC-look': 'PLA',
  'PLA flex plate': 'PLA',
  'Z-Bolt PA @0.4 nozzle': 'PA',
  'PA0.4 nozzle': 'PA',
  'Anker Generic PA 0.2 nozzle': 'PA',
  'PA-CF 0.6 nozzle': 'PA',
};

test('a vendor name never changes which polymer a spool is', () => {
  for (const [name, expected] of Object.entries(NAMES)) {
    assert.equal(polymerFamily(name), expected, name);
    assert.equal(family(name), expected, name);
  }
  for (const name of ['', 'HIPS', 'Paramount', 'Unknown', null, undefined]) assert.equal(polymerFamily(name), null);
});

test('the cockpit reads names the same way as the web app', () => {
  for (const name of [...Object.keys(NAMES), '', 'HIPS', 'Polymaker PolyLite', 'PC-ABS', 'PETG-CF10', null]) {
    assert.equal(cockpitFamily(name), polymerFamily(name), String(name));
  }
});

test('the pre-flight does not hold a spool over its vendor name', () => {
  const now = Date.parse('2026-12-01T00:00:00Z');
  const go = (wanted, loaded) =>
    evaluatePreflight(
      {
        verdict: 'PASS',
        heads: [{ used: true }, {}, {}, {}],
        headPolymers: [wanted],
        headNozzleMm: [0.4],
        materialSources: ['detected'],
      },
      [null, null, null, null],
      {
        mode: 'LIVE',
        stale: false,
        state: 'standby',
        observedAtIso: new Date(now).toISOString(),
        bays: [{ head: 1, material: loaded, nozzleMm: 0.4, feed: 'loaded', channelState: 'load_finish', filamentDetected: true }],
      },
      [],
      now,
    ).go;
  for (const [wanted, loaded] of [
    ['PLA', 'Snapmaker PLA Matte'],
    ['PETG', 'Generic PETG'],
    ['PETG', 'PCTG'],
    ['ASA', 'Polymaker ASA'],
    ['TPU', 'Generic TPU 95A'],
    ['PA', 'Nylon'],
    ['HIPS', 'hips'],
  ])
    assert.equal(go(wanted, loaded), true, `${wanted} on ${loaded}`);
  for (const [wanted, loaded] of [
    ['PLA', 'Generic PETG'],
    ['PETG', 'PETG-CF'],
    ['PC', 'PCTG'],
    ['ABS', 'Polymaker ASA'],
  ])
    assert.equal(go(wanted, loaded), false, `${wanted} on ${loaded}`);
});

test('the head solver finds spools with a vendor, a grade or a trade name', () => {
  const spools = ['Snapmaker PLA', 'Generic TPU 95A', 'PA6-CF', 'PCTG'];
  const live = spools.map((material, i) => ({
    head: i + 1,
    material,
    nozzleMm: 0.4,
    feedState: 'loaded',
    filamentDetected: true,
    disableAuto: false,
    rfidPresent: false,
  }));
  const job = ['PLA', 'TPU', 'PA', 'PETG'].map((material, toolIndex) => ({ toolIndex, used: true, material }));
  const solved = solveHeads(job, live);
  assert.deepEqual([solved.currentIdentityValid, solved.missingMaterials], [true, []]);
});

/* P2-12 */

test('TPU and ASA windows match the engine', () => {
  assert.deepEqual([NOZZLE_WINDOW_C.TPU, NOZZLE_WINDOW_C.ASA], [[200, 255], [235, 285]]);
});

/* P1-7 and P1-11: what reaches the engine */

/** The page's client over a stand-in worker that keeps what it is sent. */
async function sent(call) {
  let message;
  drawplateWorker.worker = {
    postMessage(m) {
      message = m;
      drawplateWorker.pending.get(m.id).reject(new Error('seen'));
    },
  };
  await assert.rejects(call(), /seen/);
  return message.payload;
}

test('the client leaves the split nozzle to the project and passes every option on', async () => {
  const bytes = new Uint8Array([1]);
  assert.equal((await sent(() => drawplateWorker.splitPlates3mf({ bytes }))).nozzleMm, undefined);
  assert.equal((await sent(() => drawplateWorker.splitPlates3mf({ bytes, nozzleMm: 0.6 }))).nozzleMm, 0.6);

  const allow = { allowFullBed: true, allowHighSwaps: true };
  const audit = await sent(() =>
    drawplateWorker.auditPrintRun({ gcodeBytes: bytes, telemetryBytes: bytes, plate: 2, expectedFilename: 'a.gcode', ...allow }),
  );
  assert.deepEqual([audit.plate, audit.expectedFilename, audit.allowFullBed, audit.allowHighSwaps], [2, 'a.gcode', true, true]);
  for (const method of ['previewGcode', 'verifyReceipt', 'suggestSafePatch']) {
    const payload = await sent(() => drawplateWorker[method](bytes, allow));
    assert.deepEqual([payload.allowFullBed, payload.allowHighSwaps], [true, true], method);
  }
  assert.equal((await sent(() => drawplateWorker.suggestSafePatch(bytes, { plate: 2 }))).plate, 2);
});

/** A copy of one public script beside an engine that only records the options it is given. */
async function withRecorder(t, file) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-web-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'package.json'), '{"type":"module"}');
  fs.mkdirSync(path.join(root, 'pkg'));
  fs.mkdirSync(path.join(root, path.dirname(file)), { recursive: true });
  fs.copyFileSync(fileURLToPath(new URL(`../public/${file}`, import.meta.url)), path.join(root, file));
  fs.writeFileSync(path.join(root, 'pkg', 'drawplate_wasm.js'), `
    export const seen = [];
    export default async function init() {}
    const record = (at) => (...args) => (seen.push(JSON.parse(args[at])), '{}');
    export const verify_gcode_receipt_json = record(1);
    export const suggest_safe_gcode_patch_json = record(1);
    export const audit_print_run_json = record(3);
    const handle = (options) => (seen.push(JSON.parse(options)), {
      reportJson: () => '{}', plateCount: () => 0, free() {}, take3mfBytes: () => new Uint8Array(0),
      takeMeshPositions: () => new Float32Array(0), takeMeshExtruders: () => new Uint8Array(0),
      takeXrayPng: () => null,
    });
    export const analyze_and_split_3mf_plates = (bytes, options) => handle(options);
    export const convert_and_inspect_3mf = (bytes, options) => handle(options);
    export const inspect_upload_kind = () => 'project_3mf';
  `);
  // The cache key stays a query, so the recorder is the same module the script loads.
  return (name, query = '') => import(pathToFileURL(path.join(root, name)).href + query);
}

test('worker.js forwards the options to the engine', async (t) => {
  const load = await withRecorder(t, 'worker.js');
  const replies = [];
  const before = globalThis.self;
  globalThis.self = { postMessage: (m) => replies.push(m) };
  t.after(() => (globalThis.self = before));
  await load('worker.js');
  const { seen } = await load('pkg/drawplate_wasm.js', '?v=0.1.0-v14');
  const run = async (action, payload) => {
    seen.length = 0;
    await globalThis.self.onmessage({ data: { id: 1, action, payload: { bytes: new Uint8Array([1]), ...payload } } });
    assert.equal(replies.at(-1).ok, true, replies.at(-1).error);
    return seen[0];
  };
  const allow = { allowFullBed: true, allowHighSwaps: true };
  assert.equal('nozzleMm' in (await run('split_plates', {})), false);
  assert.equal((await run('split_plates', { nozzleMm: 0.6 })).nozzleMm, 0.6);
  assert.deepEqual(await run('verify_receipt', allow), allow);
  assert.deepEqual(await run('suggest_safe_patch', { plate: 2, ...allow }), { plate: 2, ...allow });
  const audit = { plate: 2, expectedFilename: 'a.gcode', ...allow };
  assert.deepEqual(await run('audit_print_run', audit), audit);
  assert.deepEqual(await run('verify_receipt', { allowFullBed: 'false' }), {});
});

test('a run audit keeps every field from the client through worker.js to the engine', async (t) => {
  const bytes = new Uint8Array([1]);
  const fields = {
    coverage: { capturedRows: 2, omittedRows: 500 }, containerBytes: 4321,
    inferredMaterials: 'archive', sourceArchive: { nozzlesMm: [0.6], polymers: ['PLA'] },
  };
  const payload = await sent(() => drawplateWorker.auditPrintRun({ gcodeBytes: bytes, telemetryBytes: bytes, ...fields }));
  const load = await withRecorder(t, 'worker.js');
  const before = globalThis.self;
  globalThis.self = { postMessage() {} };
  t.after(() => (globalThis.self = before));
  await load('worker.js');
  const { seen } = await load('pkg/drawplate_wasm.js', '?v=0.1.0-v14');
  await globalThis.self.onmessage({ data: { id: 1, action: 'audit_print_run', payload } });
  assert.deepEqual(seen, [fields]);
});

test('the SDK forwards the options and converts for a 0.4 mm nozzle unless told otherwise', async (t) => {
  const load = await withRecorder(t, 'sdk/drawplate.js');
  const sdk = await load('sdk/drawplate.js');
  const { seen } = await load('pkg/drawplate_wasm.js', '?v=0.1.0-v14');
  const options = { plate: 2, allowFullBed: true, allowHighSwaps: true };
  await sdk.verify('G28', options);
  await sdk.patch('G28', options);
  await sdk.convert('PK');
  await sdk.convert('PK', { nozzleMm: 0.6 });
  assert.deepEqual(seen, [options, options, { nozzleMm: 0.4 }, { nozzleMm: 0.6 }]);
});
