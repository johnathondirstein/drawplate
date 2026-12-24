// Wave 3: what Snapmaker Orca 2.4.3 does to a project when sliced headless, pairing across Orca
// accounts, cancelling, the job hash path, and a wrong spool behind another head's gap.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { createOrcaBridge, inspectOrcaPairing } from '../orca-bridge.mjs';
import {
  SETTINGS_ENTRY,
  brimWidth,
  findPlateTowerSpot,
  findProfilesDir,
  flattenProfile,
  moveTowers,
  projectNozzle,
  readSlicedArchive,
  readSlicedPlate,
  replaceZipEntry,
} from '../orca-slicing.mjs';
import { createCockpitServer } from '../server.mjs';
import { headContractVerdict, liveHeadStates, wrongSpoolFindings } from '../u1-telemetry.mjs';
import { fakeOrca, fakeProfiles, projectArchive, zipOf } from './orca-fixture.mjs';

const PROJECT = { nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'], filament_type: ['PLA', 'PETG', 'PLA', 'TPU'] };
const EASY_PEEL_B = {
  ...PROJECT,
  support_interface_filament: '2',
  support_filament: '1',
  wipe_tower_filament: '1',
  elefant_foot_compensation: '0',
  initial_layer_line_width: '0.72',
};

function tmp(t, prefix = 'drawplate-wave3-') {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function makeBridge(t, { orca = {}, live = {}, ...options } = {}) {
  const profiles = fakeProfiles(t);
  const calls = [];
  const bridge = createOrcaBridge({
    handoffDir: tmp(t),
    platform: 'linux',
    discoverFn: () => ({ available: true, binaryPath: '/opt/orca', appBundlePath: null }),
    pairFn: () => ({ paired: true }),
    profilesDirFn: () => profiles,
    getLiveContext: () => live,
    runEngine: async (action, payload) => {
      if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
      return { result: { verdict: 'PASS', output3mf: Buffer.from('checked') } };
    },
    execFileFn: fakeOrca({ calls, ...orca }),
    ...options,
  });
  t.after(() => bridge.close());
  return { bridge, calls };
}

const slice = async (t, settings, options, request = {}) => {
  const made = makeBridge(t, options);
  const out = await made.bridge.sliceVerify({ bytes: projectArchive(settings), ...request });
  return { ...made, out, audit: out.effectiveSettingsAudit };
};

// ---- Project settings ------------------------------------------------------------------------------

test('Easy-peel B keeps its interface filament, tower filament and first layer through headless slicing', async (t) => {
  const { out, calls, audit } = await slice(t, EASY_PEEL_B);
  for (const key of [
    'support_interface_filament',
    'support_filament',
    'wipe_tower_filament',
    'elefant_foot_compensation',
    'initial_layer_line_width',
  ]) {
    assert.equal(calls[0].process[key], EASY_PEEL_B[key], key);
  }
  assert.equal(out.verdict, 'PASS');
  assert.equal(audit.checks.find((c) => c.id === 'supportInterfaceFilament').effective, '2');
});

test('every other support, tower, brim and infill request survives too', async (t) => {
  const keys = [
    'enable_support_interface',
    'support_interface_bottom_layers',
    'support_bottom_interface_spacing',
    'independent_support_layer_height',
    'support_threshold_angle',
    'prime_tower_wall_extruder',
    'wipe_tower_no_sparse_layers',
    'wipe_tower_wall_type',
    'brim_type',
    'brim_width',
    'brim_object_gap',
    'adaptive_layer_height',
    'sparse_infill_pattern',
    'flush_into_infill',
    'flush_into_support',
  ];
  const requests = Object.fromEntries(keys.map((key) => [key, `asked-${key}`]));
  requests.support_interface_bottom_layers = '4';
  requests.support_bottom_interface_spacing = '0.35';
  const { calls, audit } = await slice(t, { ...PROJECT, ...requests });
  for (const key of keys) assert.equal(calls[0].process[key], requests[key], key);
  assert.equal(audit.checks.find((c) => c.id === 'supportInterfaceBottomLayers').effective, '4');
  assert.equal(audit.checks.find((c) => c.id === 'supportBottomInterfaceSpacing').effective, '0.35');
});

// ---- Bed type --------------------------------------------------------------------------------------

test('a project that names no plate is sliced for the Textured PEI Plate', async (t) => {
  const { calls, audit, out } = await slice(t, PROJECT);
  assert.equal(calls[0].process.curr_bed_type, 'Textured PEI Plate');
  assert.deepEqual([out.verdict, audit.ok], ['PASS', true]);
});

test('a cold plate with PLA is blocked, and the plate is named', async (t) => {
  for (const plate of ['Cool Plate', 'Engineering Plate']) {
    const { out, audit, calls } = await slice(t, { ...PROJECT, curr_bed_type: plate }, { orca: { bedC: 35 } });
    assert.equal(calls[0].process.curr_bed_type, plate, 'the choice is passed on, not rewritten');
    assert.deepEqual(audit.blocking, ['currBedType']);
    assert.deepEqual([out.verdict, out.output3mfBase64, out.checkedRefId], ['INCOMPLETE', null, null]);
    assert.match(audit.checks.find((c) => c.id === 'currBedType').detail, new RegExp(`${plate}.*35 C`));
  }
});

test('a High Temp Plate chosen on purpose is kept and disclosed, not rewritten or blocked', async (t) => {
  for (const plate of ['High Temp Plate', 'Graphic Effect Plate']) {
    const { out, audit, calls } = await slice(t, { ...PROJECT, curr_bed_type: plate });
    assert.equal(calls[0].process.curr_bed_type, plate);
    assert.deepEqual([out.verdict, audit.ok, audit.drift, audit.blocking], ['PASS', false, ['currBedType'], []]);
  }
});

test('output sliced for another plate than the one Orca was given is blocked', async (t) => {
  const { out, audit } = await slice(t, PROJECT, { orca: { effective: { curr_bed_type: 'High Temp Plate' } } });
  assert.deepEqual([out.verdict, audit.blocking], ['INCOMPLETE', ['currBedType']]);
});

// ---- Blocking drift --------------------------------------------------------------------------------

test('a drifted setting that changes the print is blocking', async (t) => {
  const tower = [20, 20];
  for (const [id, effective, settings] of [
    ['layerHeight', { layer_height: '0.3' }],
    ['firstLayerHeight', { initial_layer_print_height: '0.3' }],
    ['primeTowerBrimWidth', { prime_tower_brim_width: '0' }],
    ['enablePrimeTower', { enable_prime_tower: '0' }],
    ['supportInterfaceFilament', { support_interface_filament: '0' }, EASY_PEEL_B],
    ['filamentMapping', { filament_type: 'PLA;PLA;PLA;PLA' }],
  ]) {
    const { out, audit } = await slice(t, settings ?? PROJECT, { orca: { tower, effective } });
    assert.deepEqual(audit.blocking, [id]);
    assert.deepEqual([out.verdict, out.output3mfBase64], ['INCOMPLETE', null], id);
  }
});

test('a nozzle other than the one on the printer is blocking', async (t) => {
  const { out, audit } = await slice(t, PROJECT, { live: { nozzleMm: 0.4 } });
  assert.deepEqual([out.verdict, audit.blocking], ['INCOMPLETE', ['printerNozzle']]);
});

test('the filaments are compared with the spools the caller named, on the tools that print', async (t) => {
  const wrong = await slice(t, PROJECT, {}, { polymers: ['PETG', 'PETG', 'PLA', 'TPU'] });
  assert.deepEqual([wrong.out.verdict, wrong.audit.blocking], ['INCOMPLETE', ['filamentMapping']]);
  // Only T0 prints, so what the other heads hold changes nothing. A brand name is still its polymer.
  const spare = await slice(t, PROJECT, {}, { polymers: ['Snapmaker PLA SnapSpeed', 'ABS', 'ASA', 'PC'] });
  assert.deepEqual([spare.out.verdict, spare.audit.blocking], ['PASS', []]);
});

// ---- Prime tower -----------------------------------------------------------------------------------

/** A plate whose G-code records both plates' tower positions, as Orca's does. */
const towerPlate = (x, y, recordedX, recordedY) =>
  [
    'M190 S60',
    'M109 S220',
    'M83',
    ';TYPE:Outer wall',
    'G1 X100 Y100',
    'G1 X140 Y100 E1',
    '; WIPE_TOWER_START',
    `G1 X${x} Y${y}`,
    `G1 X${x + 30} Y${y + 30} E1`,
    '; WIPE_TOWER_END',
    '; CONFIG_BLOCK_START',
    `; wipe_tower_x = ${recordedX}`,
    `; wipe_tower_y = ${recordedY}`,
    '; CONFIG_BLOCK_END',
  ].join('\n');

test('moving the tower of plate 2 leaves plate 1 where it was', () => {
  const plates = readSlicedArchive(
    zipOf({
      'Metadata/plate_1.gcode': towerPlate(50, 60, '50,5', '60,240'),
      'Metadata/plate_2.gcode': towerPlate(5, 240, '50,5', '60,240'),
    })
  );
  const spot = findPlateTowerSpot(plates[1]);
  assert.ok(spot);
  const moved = moveTowers({ wipe_tower_x: ['50', '5'], wipe_tower_y: ['60', '240'] }, plates, new Map([[2, spot]]));
  assert.deepEqual([moved.wipe_tower_x[0], moved.wipe_tower_y[0]], ['50', '60']);
  assert.deepEqual(
    [moved.wipe_tower_x[1], moved.wipe_tower_y[1]],
    [(5 + spot[0]).toFixed(3), (240 + spot[1]).toFixed(3)]
  );
  // A list naming one plate takes the second plate's position from what Orca recorded for it.
  const short = moveTowers({ wipe_tower_x: ['50'], wipe_tower_y: ['60'] }, plates, new Map([[2, [10, -10]]]));
  assert.deepEqual([short.wipe_tower_x, short.wipe_tower_y], [['50', '15.000'], ['60', '230.000']]);
});

test('a plate with no known tower position is never given another plate’s, or "undefined"', () => {
  const plates = [
    { plate: 1, config: new Map() },
    { plate: 2, config: new Map([['wipe_tower_x', '50']]) },
  ];
  const moved = moveTowers({ wipe_tower_x: ['50'] }, plates, new Map([[2, [10, 10]]]));
  assert.deepEqual(moved, { wipe_tower_x: ['50'] });
  assert.doesNotMatch(JSON.stringify(moved), /undefined|NaN/);
});

test('the Layer 1 skirt, heat waits with R and the bead of each nozzle are read from the G-code', () => {
  const gcode = (nozzle, skirt) =>
    [
      'M190 R60',
      'M109 R220',
      'M83',
      ';LAYER_CHANGE',
      ';TYPE:Outer wall',
      'G1 X100 Y100',
      'G1 X140 Y100 E1',
      `;TYPE:${skirt}`,
      'G1 X94 Y94',
      'G1 X146 Y94 E1',
      'G1 X146 Y106 E1',
      ';LAYER_CHANGE',
      'G1 X200 Y200 E1',
      '; CONFIG_BLOCK_START',
      `; nozzle_diameter = ${Array(4).fill(nozzle).join(',')}`,
      '; CONFIG_BLOCK_END',
    ].join('\n');
  for (const skirt of ['Skirt', 'Skirt/Brim']) {
    const plate = readSlicedPlate(gcode('0.4', skirt));
    assert.deepEqual(plate.heating, { bedWaitBeforeExtrusion: true, nozzleWaitBeforeExtrusion: true });
    assert.equal(plate.bedTempC, 60);
    assert.deepEqual(plate.skirt, [93.6, 93.6, 146.4, 106.4]);
    assert.equal(plate.skirtMargin, 6);
    assert.ok(plate.skirtCells.has('120,94') && !plate.occupied.has('120,94'));
  }
  assert.deepEqual(readSlicedPlate(gcode('0.6', 'Skirt')).skirt, [93.5, 93.5, 146.6, 106.5]);
});

test('a tower is moved far enough in for its skirt to stay on the heated area', async (t) => {
  const { out, calls } = await slice(
    t,
    { ...PROJECT, wipe_tower_x: ['30'], wipe_tower_y: ['30'] },
    { orca: { tower: [20, 20], skirt: 10 } }
  );
  assert.equal(calls.length, 2, 'the tower itself was on the heated area, its skirt was not');
  assert.ok(Number(calls[1].settings.wipe_tower_x[0]) >= 38);
  assert.ok(Number(calls[1].settings.wipe_tower_y[0]) >= 38);
  assert.deepEqual([out.verdict, out.movedPrimeTowers, out.placementBlockers], ['PASS', [1], []]);
});

// ---- Small guards ----------------------------------------------------------------------------------

test('an empty or unusable brim width is left to the profile', async (t) => {
  for (const unusable of ['', '  ', null, [''], 'NaN', 'Infinity', Infinity, '-1']) {
    assert.equal(brimWidth(unusable), null, JSON.stringify(unusable));
    // JSON has no Infinity, so it reaches the archive as null.
    const { calls, out } = await slice(t, { ...PROJECT, prime_tower_brim_width: unusable });
    assert.equal(calls[0].args.includes('--prime-tower-brim-width'), false, String(unusable));
    assert.equal(calls[0].process.prime_tower_brim_width, '5');
    assert.equal(out.verdict, 'PASS');
  }
  const { calls } = await slice(t, { ...PROJECT, prime_tower_brim_width: '0' });
  assert.equal(calls[0].args[calls[0].args.indexOf('--prime-tower-brim-width') + 1], '0');
});

test('Orca is given a private data folder that goes with the slice', async (t) => {
  let seen = null;
  const slicer = fakeOrca();
  await slice(t, PROJECT, {
    execFileFn: (bin, args, opts) => {
      const dir = args[args.indexOf('--datadir') + 1];
      seen = { dir, cwd: opts.cwd, mode: fs.statSync(dir).mode & 0o777 };
      return slicer(bin, args, opts);
    },
  });
  assert.equal(path.dirname(seen.dir), seen.cwd);
  if (process.platform !== 'win32') assert.equal(seen.mode, 0o700);
  assert.equal(fs.existsSync(seen.dir), false);
});

test('a slice that runs out of time is a timeout, not a cancel', async (t) => {
  const { bridge } = makeBridge(t, {
    execFileFn: async () => {
      throw Object.assign(new Error('killed'), { killed: true });
    },
  });
  await assert.rejects(bridge.sliceVerify({ bytes: projectArchive(PROJECT) }), { statusCode: 504, code: 'SLICE_TIMEOUT' });
});

test('a retry after a cancel waits for the first Orca to exit', async (t) => {
  let [running, most, started] = [0, 0, 0];
  const slicer = fakeOrca();
  const { bridge } = makeBridge(t, {
    execFileFn: async (bin, args, opts) => {
      most = Math.max(most, ++running);
      try {
        if (++started > 1) return await slicer(bin, args, opts);
        // Told to stop, this one takes a while to do it.
        await new Promise((resolve) => opts.signal.addEventListener('abort', () => setTimeout(resolve, 150)));
        throw Object.assign(new Error('killed'), { killed: true });
      } finally {
        running -= 1;
      }
    },
  });
  const gone = new AbortController();
  const first = assert.rejects(bridge.sliceVerify({ bytes: projectArchive(PROJECT), signal: gone.signal }), {
    code: 'ORCA_CANCELLED',
  });
  while (started < 1) await new Promise((resolve) => setTimeout(resolve, 5));
  gone.abort();
  assert.equal(bridge.status().sliceBusy, false);
  const retry = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  await first;
  assert.deepEqual([retry.verdict, started, most], ['PASS', 2, 1]);
});

test('nothing is held for opening once the bridge has closed', async (t) => {
  let bridge;
  ({ bridge } = makeBridge(t, {
    runEngine: async (action, payload) => {
      if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
      bridge.close();
      return { result: { verdict: 'PASS', output3mf: Buffer.from('checked') } };
    },
  }));
  const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  assert.equal(out.checkedRefId, null);
});

test('profiles are found under either spelling of the resources folder', () => {
  const bundle = path.join(path.sep, 'Applications', 'Snapmaker Orca.app');
  const binaryPath = path.join(path.sep, 'opt', 'orca', 'snapmaker-orca');
  for (const [expected, where] of [
    [path.join(bundle, 'Contents', 'resources', 'profiles', 'Snapmaker'), { appBundlePath: bundle }],
    [path.join(path.dirname(binaryPath), 'Resources', 'profiles', 'Snapmaker'), { binaryPath }],
  ]) {
    const found = findProfilesDir({ ...where, env: {}, existsSync: (p) => p === path.join(expected, 'machine') });
    assert.equal(found, expected);
  }
});

test('a nozzle list written as one string is read, and a broken archive is refused in words', () => {
  assert.equal(projectNozzle({ nozzle_diameter: '0.4,0.4,0.4,0.4' }), 0.4);
  assert.equal(projectNozzle({ nozzle_diameter: '0.4;0.6' }), null);
  assert.throws(() => replaceZipEntry(Buffer.from('not a zip'), SETTINGS_ENTRY, Buffer.from('{}')), {
    statusCode: 422,
    code: 'INVALID_3MF',
  });
});

// ---- Pairing across accounts -----------------------------------------------------------------------

test('presets left in an old account do not count for the account Orca now uses', (t) => {
  const config = tmp(t);
  const user = path.join(config, 'Snapmaker_Orca', 'user');
  const hook = path.join(config, 'hook.sh');
  const verifier = path.join(config, 'verifier');
  for (const file of [hook, verifier]) fs.writeFileSync(file, '#!/bin/sh\n', { mode: 0o755 });
  const age = (file, seconds) => fs.utimesSync(file, seconds, seconds);
  const own = (account, seconds) => {
    const dir = path.join(user, account, 'process');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'My preset.json'), '{}');
    age(path.join(dir, 'My preset.json'), seconds);
    return dir;
  };
  const pair = (dir) => {
    const files = {};
    for (const name of ['Drawplate Safe 0.6mm U1.json', 'Drawplate Safe 0.4mm U1.json']) {
      fs.writeFileSync(path.join(dir, name), '{}\n');
      files[name] = `sha256:${createHash('sha256').update('{}\n').digest('hex')}`;
    }
    fs.writeFileSync(path.join(dir, '.drawplate-pair.json'), JSON.stringify({ schema: 'drawplate.orca-pair/v1', hookPath: hook, files }));
  };
  const inspect = () => inspectOrcaPairing({ platform: 'linux', env: { XDG_CONFIG_HOME: config, DRAWPLATE_BIN: verifier } });

  const stale = own('default', 1_000);
  const current = own('20481234', 2_000);
  pair(stale);
  const shadowed = inspect();
  assert.deepEqual([shadowed.paired, shadowed.presetsInstalled, shadowed.profileDir], [false, false, current]);
  assert.match(shadowed.problem, /--profile-dir/);
  assert.deepEqual(
    shadowed.profiles.map((p) => [p.account, p.active, p.pairedReady]),
    [['20481234', true, false], ['default', false, true]]
  );
  pair(current);
  const ready = inspect();
  assert.deepEqual([ready.pairedReady, ready.profileDir], [true, current]);

  const bridge = createOrcaBridge({ runEngine: async () => ({}), discoverFn: () => ({}), pairFn: () => ready });
  assert.deepEqual(bridge.status().profiles[0], {
    account: '20481234',
    active: true,
    pairedReady: true,
    presetsInstalled: true,
  });
});

// ---- Job hash --------------------------------------------------------------------------------------

test('the job hash refuses the same file names as every other download', async (t) => {
  let filename = '';
  const downloads = [];
  const printer = http.createServer((req, res) => {
    if (req.url.startsWith('/server/files')) {
      downloads.push(req.url);
      return res.end('G28\n');
    }
    res.end(JSON.stringify({ result: { status: { print_stats: { state: 'complete', filename } } } }));
  });
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => printer.close());
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort: printer.address().port, pollIntervalMs: 60_000 });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const get = () => fetch(`http://127.0.0.1:${server.address().port}/api/job/sha256`);
  for (filename of ['a\\b.gcode', 'bad\nname.gcode', 'bell\u0007.gcode', '../secret.gcode']) {
    assert.equal((await get()).status, 404, JSON.stringify(filename));
  }
  assert.deepEqual(downloads, []);
});

// ---- A wrong spool ---------------------------------------------------------------------------------

const bay = (head, material, over = {}) => ({
  head,
  material,
  nozzleMm: 0.6,
  nozzleSource: 'printer-config',
  feed: 'loaded',
  filamentDetected: true,
  ...over,
});
const needs = (...materials) =>
  [0, 1, 2, 3].map((toolIndex) => ({ toolIndex, used: Boolean(materials[toolIndex]), material: materials[toolIndex] ?? '' }));

test('a wrong spool is not hidden by a silent head whose shortage it does not explain', () => {
  const silent = bay(4, 'TPU', { filamentDetected: null, feed: 'unknown' });
  const live = liveHeadStates([bay(1, 'PETG'), bay(2, 'PLA'), bay(3, 'TPU'), silent]);
  const added = wrongSpoolFindings(needs('PLA', null, null, 'TPU'), live);
  assert.deepEqual(added.map((f) => [f.severity, f.code, f.head]), [['error', 'HEAD_CONTRACT_MISMATCH', 1]]);
  const contract = {
    findings: [{ severity: 'warning', code: 'FILAMENT_NOT_LOADED', head: 4 }],
    assignmentSolver: { currentIdentityValid: false, missingMaterials: ['PLA'] },
  };
  assert.equal(headContractVerdict(contract), 'INCOMPLETE', 'the shortages alone look like the silent head');
  contract.findings.push(...added);
  assert.equal(headContractVerdict(contract), 'FAIL');
});

test('only a head that sees filament of another polymer is called wrong', () => {
  const findings = (bays, ...materials) => wrongSpoolFindings(needs(...materials), liveHeadStates(bays));
  const four = (first) => [first, bay(2, 'PLA'), bay(3, 'PLA'), bay(4, 'PLA')];
  assert.deepEqual(findings(four(bay(1, 'Snapmaker PLA Matte')), 'PLA'), []);
  assert.deepEqual(findings(four(bay(1, 'PETG', { filamentDetected: null })), 'PLA'), []);
  assert.deepEqual(findings(four(bay(1, 'PETG', { filamentDetected: false })), 'PLA'), []);
  assert.match(findings(four(bay(1, null)), 'PLA')[0].detail, /no material named/);
});

test('with the real engine, a swapped spool fails beside an unreported nozzle', async (t) => {
  const runner = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)) });
  t.after(() => runner.terminate());
  const part = fs
    .readFileSync(new URL('../../fixtures/gcode/pla-06.gcode', import.meta.url), 'utf8')
    .replace('; total layer number: 20\n', '; total layer number: 2\n')
    .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ');
  const unknownNozzle = { nozzleMm: null, nozzleSource: 'unknown' };
  const bays = [bay(1, 'PETG', unknownNozzle), bay(2, 'PLA'), bay(3, 'PLA'), bay(4, 'PLA')];
  const { result } = await runner.run('verify-live', {
    bytes: Buffer.from(`; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${part}`),
    bedMesh: { min: [3, 3], max: [267, 267], profileName: 'default' },
    liveHeads: liveHeadStates(bays),
  });
  const { findings } = result.headContract;
  assert.ok(findings.some((f) => f.code === 'MISSING_LIVE_NOZZLE' && f.head === 1));
  assert.ok(
    findings.some((f) => f.code === 'MATERIAL_MISMATCH' && f.severity === 'error' && f.head === 1),
    JSON.stringify(findings)
  );
  assert.ok(
    !findings.some((f) => f.code === 'HEAD_CONTRACT_MISMATCH' && f.head === 1),
    'must not duplicate the engine MATERIAL_MISMATCH finding'
  );
  assert.equal(result.verdict, 'FAIL');
});

test('flattenProfile accepts system profiles saved with a UTF-8 BOM (real Orca 2.4.3 0.4 mm)', (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dp-bom-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.writeFileSync(path.join(dir, 'parent.json'), '\uFEFF' + JSON.stringify({ type: 'process', layer_height: '0.2' }));
  fs.writeFileSync(path.join(dir, 'child.json'), '\uFEFF' + JSON.stringify({ inherits: 'parent', name: 'child', brim_width: '4' }));
  const flat = flattenProfile(dir, 'child');
  assert.equal(flat.layer_height, '0.2');
  assert.equal(flat.brim_width, '4');
  assert.equal(flat.inherits, undefined);
});
