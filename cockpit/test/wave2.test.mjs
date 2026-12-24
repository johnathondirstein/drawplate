// Wave 2: head contract severity, plate edges, archive sizes, telemetry coverage and Orca installs.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { Worker } from 'node:worker_threads';
import { createEngineRunner } from '../engine-runner.mjs';
import { createOrcaBridge, discoverOrca } from '../orca-bridge.mjs';
import { createSentinel, deriveLivePolicyHint } from '../sentinel.mjs';
import {
  blockingContractFinding,
  combineVerdict,
  evaluateBedMesh,
  headContractVerdict,
  liveHeadStates,
  parseBays,
} from '../u1-telemetry.mjs';

// ---- Head contract ---------------------------------------------------------------------------------

const finding = (severity, code, head = 1) => ({ severity, code, head });
/** A contract in the shape the engine reports it. */
const contract = (findings, { identity = false, missing = [] } = {}) => ({
  findings,
  assignmentSolver: { currentIdentityValid: identity, missingMaterials: missing },
});
const NOZZLE_UNKNOWN = finding('warning', 'MISSING_LIVE_NOZZLE', 2);
const WRONG_NOZZLE = finding('error', 'NOZZLE_DIAMETER_MISMATCH', 1);
/** What the engine says about a used direct-fed head whose sensor is silent. */
const SILENT = [finding('warning', 'UNLOADED_GHOST_RFID', 4), finding('warning', 'FILAMENT_NOT_LOADED', 4)];

test('a missing live nozzle is INCOMPLETE, and never PASS or FAIL on its own', () => {
  const gap = contract([NOZZLE_UNKNOWN]);
  assert.equal(headContractVerdict(gap), 'INCOMPLETE');
  assert.equal(headContractVerdict({ ...gap, valid: false, currentValid: false }), 'INCOMPLETE');
  assert.equal(combineVerdict('PASS', { ok: true }, gap), 'INCOMPLETE');
  assert.equal(blockingContractFinding(gap), null);
});

test('a silent direct-feed head sensor is INCOMPLETE, although the engine lists its material as missing', () => {
  assert.equal(headContractVerdict(contract(SILENT, { missing: ['TPU'] })), 'INCOMPLETE');
  // A second shortage is not the silent head's own, so it is a real one.
  assert.equal(headContractVerdict(contract(SILENT, { missing: ['PLA', 'TPU'] })), 'FAIL');
  assert.equal(headContractVerdict(contract([], { missing: ['PLA'] })), 'FAIL');
  // A sensor that reads empty stays an error.
  assert.equal(headContractVerdict(contract([finding('error', 'FILAMENT_NOT_LOADED', 4)], { missing: ['TPU'] })), 'FAIL');
  // A head the file does not use changes nothing.
  assert.equal(headContractVerdict(contract([SILENT[0]], { identity: true })), 'PASS');
});

test('a real nozzle mismatch is FAIL, with or without a nozzle that is unknown', () => {
  for (const findings of [[WRONG_NOZZLE], [NOZZLE_UNKNOWN, WRONG_NOZZLE]]) {
    assert.equal(headContractVerdict(contract(findings)), 'FAIL');
    assert.equal(blockingContractFinding(contract(findings)).code, 'NOZZLE_DIAMETER_MISMATCH');
  }
});

test('four matching heads are PASS, and no contract is INCOMPLETE', () => {
  assert.equal(headContractVerdict(contract([], { identity: true })), 'PASS');
  for (const nothing of [null, undefined, {}]) assert.equal(headContractVerdict(nothing), 'INCOMPLETE');
});

test('the heads sent to the engine say which are direct-fed, except through a fault or a move', () => {
  const heads = (channel_state, disable_auto, channel_error = 'ok') =>
    liveHeadStates(
      parseBays({ 'filament_feed right': { extruder3: { channel_state, disable_auto, channel_error } } })
    )[3];
  assert.equal(heads('wait_insert', true).disableAuto, true);
  assert.equal(heads('load_finish', true).disableAuto, true);
  assert.equal(heads('load_finish', false).disableAuto, false);
  assert.equal(heads('load_finish', true, 'jam').disableAuto, false);
  assert.equal(heads('load_feeding', true).disableAuto, false);
});

test('unused bays and an unknown nozzle give no filaments and no error', () => {
  const bay = (material) => ({ material, nozzleMm: null, feed: 'loaded', filamentDetected: true });
  const hint = deriveLivePolicyHint([bay('PLA'), bay('PLA'), bay('PLA'), bay('PLA')]);
  assert.deepEqual(hint, { nozzleMm: undefined, polymers: undefined });
});

// ---- Plate edges -----------------------------------------------------------------------------------

test('Layer 1 may touch X 22, Y 24 and 248, as the engine allows, but not cross them', () => {
  const full = { min: [3, 3], max: [267, 267] };
  const edge = [22, 24, 248, 248];
  assert.deepEqual([evaluateBedMesh(edge, full).ok, evaluateBedMesh(edge, full).reason], [true, 'inside']);
  assert.equal(evaluateBedMesh(edge, null).reason, 'missing-mesh');
  for (const [i, past] of [21.999, 23.999, 248.001, 248.001].entries()) {
    const bounds = edge.with(i, past);
    assert.equal(evaluateBedMesh(bounds, full).reason, 'outside-pei', bounds.join(' '));
  }
  // The probed area is still strict.
  assert.equal(evaluateBedMesh([30, 40, 200, 200], { min: [30, 30], max: [240, 240] }).reason, 'outside-mesh');
});

// ---- What the run audit is sent --------------------------------------------------------------------

/** The real worker over an engine that answers the audit with the bytes and options it was given. */
function auditRecorder(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-wave2-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const pkg = path.join(root, 'web', 'pkg');
  const cockpit = path.join(root, 'cockpit');
  fs.mkdirSync(pkg, { recursive: true });
  fs.mkdirSync(cockpit);
  for (const name of ['wasm-worker.mjs', 'engine-directory.mjs', 'u1-telemetry.mjs', 'zip.mjs']) {
    fs.copyFileSync(fileURLToPath(new URL(`../${name}`, import.meta.url)), path.join(cockpit, name));
  }
  fs.writeFileSync(path.join(pkg, 'package.json'), '{"type":"module"}');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm_bg.wasm'), 'unused');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm.js'), `
    export default async function init() {}
    export const inspect_upload_kind = (bytes) => (bytes[0] === 80 ? 'sliced_3mf' : 'gcode');
    export const inspect_sliced_3mf = () =>
      JSON.stringify({ isU1Printer: true, plates: [{ index: 1, entryName: 'Metadata/plate_1.gcode' }] });
    export const extract_sliced_plate = () => new TextEncoder().encode('G28');
    export const audit_print_run_json = (bytes, telemetry, peel, options) =>
      JSON.stringify({ gcodeBytes: bytes.length, options: JSON.parse(options) });
  `);
  const runner = createEngineRunner({ createWorker: () => new Worker(path.join(cockpit, 'wasm-worker.mjs')) });
  t.after(() => runner.terminate());
  return async (bytes) =>
    (await runner.run('audit-run', { bytes, telemetryBytes: Buffer.from('{}\n') })).result;
}

test('a plate taken out of a .gcode.3mf is audited with the size of the archive', async (t) => {
  const audit = auditRecorder(t);
  const archive = Buffer.from('PK-an-archive-of-this-length');
  const fromArchive = await audit(archive);
  assert.equal(fromArchive.gcodeBytes, 3);
  assert.equal(fromArchive.options.containerBytes, archive.length);
  const plain = await audit(Buffer.from('G28\n'));
  assert.equal('containerBytes' in plain.options, false);
});

test('a truncated record names the first omitted reading under one key only', async (t) => {
  let coverage;
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    maxTelemetryRows: 20,
    runEngine: async (action, payload) => {
      if (action === 'audit-run') {
        coverage = payload.coverage;
        return { result: { verdict: 'INCOMPLETE', passed: false, findings: [] } };
      }
      return { result: { verdict: 'PASS', report: { verdict: 'PASS', violations: [] } } };
    },
  });
  t.after(() => sentinel.close());
  const job = { file: 'part.gcode', totalLayers: 100, layer: 1 };
  sentinel.observe({ state: 'standby' });
  for (let printS = 1; printS <= 40; printS += 1) sentinel.observe({ ...job, state: 'printing', printS });
  await sentinel.flush();
  sentinel.observe({ ...job, state: 'complete', printS: 41 });
  await sentinel.flush();
  assert.deepEqual(
    Object.keys(coverage).filter((key) => key.startsWith('firstOmitted')),
    ['firstOmittedTs']
  );
});

test('a print joined midway says so until it ends', () => {
  const sentinel = createSentinel({ moonrakerBase: 'http://printer.test', runEngine: async () => ({}) });
  const job = { file: 'part.gcode', state: 'printing', layer: 12, printS: 500 };
  sentinel.observe(job);
  assert.deepEqual([sentinel.status().coldAttached, sentinel.status().state], [true, 'idle']);
  sentinel.observe({ ...job, printS: 502 });
  assert.equal(sentinel.status().coldAttached, true);
  sentinel.observe({ ...job, state: 'complete', printS: 900 });
  assert.equal(sentinel.status().coldAttached, false);
  sentinel.close();
});

// ---- Orca installs ---------------------------------------------------------------------------------

const SYSTEM = '/Applications/Snapmaker Orca.app';
const MINE = path.join(os.homedir(), 'Applications', 'Snapmaker Orca.app');
const binary = (bundle) => path.join(bundle, 'Contents', 'MacOS', 'Snapmaker_Orca');
const plist = (version) => `<key>CFBundleShortVersionString</key>\n\t<string>${version}</string>`;
const find = (files, env = {}) =>
  discoverOrca({
    platform: 'darwin',
    env,
    isFile: (p) => files.includes(p),
    isDir: () => true,
    readFileSync: (p) => {
      if (p.startsWith(SYSTEM)) return plist('2.2.1');
      throw new Error('unreadable');
    },
  });

test('every Orca install is listed, with its version and why one was chosen', () => {
  const both = find([binary(SYSTEM), binary(MINE)]);
  assert.equal(both.selectionSource, 'default');
  assert.deepEqual(both.candidates, [
    { path: binary(SYSTEM), version: '2.2.1', selected: true },
    { path: binary(MINE), version: null, selected: false },
  ]);

  const chosen = find([binary(SYSTEM), binary(MINE)], { DRAWPLATE_ORCA_BIN: binary(MINE) });
  assert.deepEqual([chosen.selectionSource, chosen.binaryPath], ['env', binary(MINE)]);
  assert.deepEqual(chosen.candidates.map((c) => [c.path, c.selected]), [[binary(MINE), true], [binary(SYSTEM), false]]);

  const none = find([]);
  assert.deepEqual([none.available, none.selectionSource, none.candidates], [false, 'none', []]);
});

test('the bridge status carries the installs and the choice', () => {
  const bridge = createOrcaBridge({
    runEngine: async () => ({}),
    discoverFn: () => find([binary(SYSTEM)]),
    pairFn: () => ({ paired: false }),
  });
  const status = bridge.status();
  assert.equal(status.binaryPath, binary(SYSTEM));
  assert.equal(status.selectionSource, 'default');
  assert.equal(status.candidates.length, 1);
});
