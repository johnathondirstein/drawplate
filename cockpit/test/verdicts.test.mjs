/** A PASS or a VERIFIED seal needs all of its evidence: the file, the mesh, the spools and the counters. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { crc32 } from '../zip.mjs';
import { engineDirectory } from '../engine-directory.mjs';
import { createEngineRunner } from '../engine-runner.mjs';
import { createSentinel, deriveLivePolicyHint } from '../sentinel.mjs';
import {
  combineVerdict,
  describeException,
  evaluateBedMesh,
  feedState,
  headContractVerdict,
  isToolheadDetachException,
  liveHeadStates,
  parseBedMesh,
  parseStatus,
} from '../u1-telemetry.mjs';

const FULL_MESH = { min: [3, 3], max: [267, 267], profileName: 'default' };
const SMALL_MESH = { min: [120, 120], max: [130, 130], profileName: 'default' };
// The fixture is an excerpt, so it is made to declare the 2 layers it holds and not read as cut off.
const PLA_GCODE = fs
  .readFileSync(new URL('../../fixtures/gcode/pla-06.gcode', import.meta.url), 'utf8')
  .replace('; total layer number: 20\n', '; total layer number: 2\n')
  .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ');
const SNAPSHOT_URL = new URL('../../fixtures/u1/u1_hardware_snapshot_real.json', import.meta.url);
const realStatus = () => JSON.parse(fs.readFileSync(SNAPSHOT_URL, 'utf8')).status;
const parse = (status) => parseStatus({ status: { print_stats: { state: 'standby' }, ...status } }).payload;

/** The real sliced PLA part with its filament named, printed at `tempC`. */
const plaPart = (tempC) => Buffer.from(`; nozzle_diameter = 0.6\n; filament_type = PLA;PLA;PLA;PLA\n${PLA_GCODE.replaceAll('S220', `S${tempC}`)}`);

/** A U1 with four official PLA spools whose tags allow 190 to 230 C. */
function plaStatus() {
  const channel = { channel_state: 'load_finish', filament_detected: true, disable_auto: false, channel_error: 'ok' };
  const tag = { VENDOR: 'Snapmaker', MAIN_TYPE: 'PLA', SUB_TYPE: 'Matte', HOTEND_MIN_TEMP: 190, HOTEND_MAX_TEMP: 230, OFFICIAL: true };
  return {
    ...Object.fromEntries([0, 1, 2, 3].map((n) => [
      `filament_motion_sensor e${n}_filament`,
      { enabled: true, filament_detected: true },
    ])),
    'filament_feed left': { extruder0: channel, extruder1: channel },
    'filament_feed right': { extruder2: channel, extruder3: channel },
    filament_detect: { info: [tag, tag, tag, tag] },
    configfile: {
      settings: Object.fromEntries(['extruder', 'extruder1', 'extruder2', 'extruder3'].map((k) => [k, { nozzle_diameter: 0.6 }])),
    },
  };
}

function startEngine(t) {
  const engine = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)) });
  t.after(() => engine.terminate());
  return (action, payload) => engine.run(action, payload);
}

test('verify-live: a 235 C PLA file fails on spools tagged 230 C, whatever the file check says', async (t) => {
  const run = startEngine(t);
  const { bays } = parse(plaStatus());
  const verify = async (tempC, overrides = {}) =>
    (await run('verify-live', {
      bytes: plaPart(tempC),
      ...deriveLivePolicyHint(bays),
      bedMesh: FULL_MESH,
      liveHeads: liveHeadStates(bays),
      ...overrides,
    })).result;

  const good = await verify(220);
  assert.deepEqual([good.staticVerdict, good.verdict], ['PASS', 'PASS'], JSON.stringify(good.headContract));

  // The original excerpt omits its size. The U1 can supply a size for the physics
  // model but that does not prove the file was sliced for the installed nozzle.
  const unnamed = await verify(220, { bytes: Buffer.from(`; filament_type = PLA;PLA;PLA;PLA\n${PLA_GCODE}`) });
  assert.deepEqual([unnamed.staticVerdict, unnamed.receipt.claim.verdict, unnamed.verdict], ['PASS', 'PASS', 'INCOMPLETE']);
  assert.ok(unnamed.headContract.findings.some((f) => f.code === 'MISSING_FILE_NOZZLE' && f.head === 1));
  assert.match(unnamed.headContractNote, /Head 1/);

  const hot = await verify(235);
  assert.deepEqual([hot.staticVerdict, hot.report.verdict, hot.bedMeshCheck.ok], ['PASS', 'PASS', true]);
  assert.equal(hot.verdict, 'FAIL');
  assert.ok(hot.headContract.findings.some((f) => f.severity === 'error' && f.code === 'RFID_TEMP_EXCEEDS_SPOOL_TAG'));

  const noMesh = await verify(220, { bedMesh: null });
  assert.deepEqual([noMesh.staticVerdict, noMesh.verdict], ['PASS', 'INCOMPLETE']);
  const noHeads = await verify(220, { liveHeads: null });
  assert.deepEqual([noHeads.headContract, noHeads.verdict], [null, 'INCOMPLETE']);
  assert.match(noHeads.headContractNote, /four heads/);
});

test('the combined verdict fails on a blocking finding or a false contract, and never passes on a gap', () => {
  const mesh = { ok: true };
  const good = { findings: [{ severity: 'warning' }], assignmentSolver: { currentIdentityValid: true } };
  assert.equal(combineVerdict('PASS', mesh, good), 'PASS');
  for (const bad of [
    { ...good, findings: [{ severity: 'error' }] },
    { ...good, findings: [{ severity: 'blocking' }] },
    { ...good, valid: false },
    { ...good, currentValid: false },
    { findings: [], assignmentSolver: { currentIdentityValid: false } },
  ]) {
    assert.equal(combineVerdict('PASS', mesh, bad), 'FAIL', JSON.stringify(bad));
    assert.equal(combineVerdict('INCOMPLETE', { ok: null }, bad), 'FAIL');
  }
  assert.equal(combineVerdict('PASS', mesh, null), 'INCOMPLETE');
  assert.equal(combineVerdict('PASS', mesh, { findings: [] }), 'INCOMPLETE');
  assert.equal(combineVerdict('PASS', { ok: null }, good), 'INCOMPLETE');
  assert.equal(headContractVerdict(undefined), 'INCOMPLETE');
});

// ---- Sentinel ---------------------------------------------------------------------------------

const HEADS_MATCH = { findings: [], assignmentSolver: { currentIdentityValid: true } };
const TOO_HOT = {
  findings: [{ severity: 'error', code: 'RFID_TEMP_EXCEEDS_SPOOL_TAG', head: 1, title: 'Too hot', detail: 'Head 1 prints at 235 C.' }],
  assignmentSolver: { currentIdentityValid: false },
};
const BOUNDS = [100, 90, 170, 180];

/** Run one whole print. The auditor always says VERIFIED, so only Sentinel can refuse the seal. */
async function sealOnePrint(t, { headContract = HEADS_MATCH, staticVerdict = 'PASS', counters = true, meshes = [FULL_MESH], verify } = {}) {
  const seen = {};
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    runEngine: async (action, payload) => {
      if (action === 'verify-live') {
        seen.liveHeads = payload.liveHeads;
        await verify?.();
        const report = { verdict: staticVerdict, totalViolationCount: 0, violations: [], layer1BoundsMm: BOUNDS };
        const bedMeshCheck = payload.bedMesh ? { ok: true, reason: 'inside' } : { ok: null, reason: 'missing-mesh' };
        return { result: { verdict: 'PASS', staticVerdict, report, bedMeshCheck, headContract } };
      }
      return {
        result: {
          schema: 'drawplate.run-audit/v1',
          verdict: 'VERIFIED',
          passed: true,
          chainSha256: 'sha256:chain',
          findings: [],
          telemetry: { hardwareCountersObserved: counters },
        },
      };
    },
  });
  t.after(() => sentinel.close());
  const { bays } = parse(plaStatus());
  const job = { file: 'part.gcode', totalLayers: 20 };
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...job, state: 'printing', layer: 0, printS: 1 }, { bedMesh: meshes[0], bays });
  await sentinel.flush();
  meshes.slice(1).forEach((bedMesh, i) => sentinel.observe({ ...job, state: 'printing', layer: 1, printS: 10 + i }, { bedMesh, bays }));
  const during = sentinel.status();
  sentinel.observe({ ...job, state: 'complete', layer: 20, printS: 900 });
  await sentinel.flush();
  return { seen, during, status: sentinel.status(), receipt: sentinel.receipt() };
}

test('Sentinel seals VERIFIED only when every check passed, and it checks the captured heads', async (t) => {
  const { seen, during, status, receipt } = await sealOnePrint(t);
  assert.deepEqual([during.state, during.staticVerdict, during.headContractOk], ['pass', 'PASS', true]);
  assert.deepEqual([receipt.body.verdict, receipt.body.passed, status.sealedReceipt.passed], ['VERIFIED', true, true]);
  assert.equal('sentinelOverride' in receipt.body, false);
  assert.deepEqual(seen.liveHeads.map((h) => [h.head, h.material, h.rfidHotendMaxC]), [1, 2, 3, 4].map((n) => [n, 'PLA Matte', 230]));
});

test('Sentinel never seals VERIFIED when evidence is missing', async (t) => {
  const cases = {
    'no bed mesh': [{ meshes: [null] }, /bed mesh/],
    'heads not compared': [{ headContract: null }, /loaded spools/],
    'file check incomplete': [{ staticVerdict: 'INCOMPLETE' }, /checked completely/],
    'no hardware counters': [{ counters: false }, /error counters/],
    'the first check crashed': [{ verify: async () => { throw new Error('engine stopped'); } }, /did not finish/],
  };
  for (const [name, [options, finding]] of Object.entries(cases)) {
    const { status, receipt } = await sealOnePrint(t, options);
    assert.deepEqual([receipt.status, receipt.body.verdict, receipt.body.passed], [200, 'INCOMPLETE', false], name);
    assert.match(receipt.body.findings.join(' '), finding, name);
    assert.deepEqual([receipt.body.sentinelOverride.engineVerdict, receipt.body.sentinelOverride.code], ['VERIFIED', 'EVIDENCE_INCOMPLETE'], name);
    assert.deepEqual([status.sealedReceipt.verdict, status.sealedReceipt.passed], ['INCOMPLETE', false], name);
  }
  // A mesh that arrives after leveling closes the gap.
  assert.equal((await sealOnePrint(t, { meshes: [null, FULL_MESH] })).receipt.body.verdict, 'VERIFIED');
});

test('Sentinel fails the seal on a head contract error, and a later mesh does not drop it', async (t) => {
  for (const meshes of [[FULL_MESH], [null, FULL_MESH]]) {
    const { during, receipt } = await sealOnePrint(t, { headContract: TOO_HOT, meshes });
    assert.deepEqual([during.state, during.verdict, during.staticVerdict, during.headContractOk], ['fail', 'FAIL', 'PASS', false]);
    assert.deepEqual([during.topViolation.code, during.violationCount], ['RFID_TEMP_EXCEEDS_SPOOL_TAG', 1]);
    assert.deepEqual([receipt.body.verdict, receipt.body.passed], ['FAILED', false]);
    assert.equal(receipt.body.sentinelOverride.code, 'RFID_TEMP_EXCEEDS_SPOOL_TAG');
  }
  assert.equal((await sealOnePrint(t, { staticVerdict: 'FAIL' })).receipt.body.verdict, 'FAILED');
  assert.equal((await sealOnePrint(t, { meshes: [null, SMALL_MESH] })).receipt.body.verdict, 'FAILED');
});

test('a print that ends during the first check is sealed only after that check', async (t) => {
  let finish;
  const held = new Promise((resolve) => (finish = resolve));
  const calls = [];
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    runEngine: async (action) => {
      calls.push(action);
      if (action === 'verify-live') {
        await held;
        const report = { verdict: 'PASS', totalViolationCount: 0, violations: [], layer1BoundsMm: BOUNDS };
        return { result: { verdict: 'FAIL', report, bedMeshCheck: { ok: true }, headContract: TOO_HOT } };
      }
      return { result: { verdict: 'VERIFIED', passed: true, chainSha256: 'sha256:c', telemetry: { hardwareCountersObserved: true } } };
    },
  });
  t.after(() => sentinel.close());
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ file: 'a.gcode', state: 'printing', layer: 1, printS: 1 }, { bedMesh: FULL_MESH });
  while (!calls.length) await new Promise((resolve) => setImmediate(resolve));
  sentinel.observe({ file: 'a.gcode', state: 'complete', layer: 2, printS: 9 });
  assert.deepEqual([calls, sentinel.receipt().status], [['verify-live'], 404]);
  finish();
  await sentinel.flush();
  assert.deepEqual([calls, sentinel.receipt().body.verdict], [['verify-live', 'audit-run'], 'FAILED']);
});

test('official spools keep their product name in the policy hint, and others only their family', () => {
  const { bays } = parse(realStatus());
  assert.deepEqual(deriveLivePolicyHint(bays).polymers, [
    'Snapmaker PETG-CF',
    'Snapmaker PETG HF',
    'Snapmaker PLA Matte',
    'Snapmaker TPU 95A HF',
  ]);
  const polymer = (material, rfid) => deriveLivePolicyHint(bays.map((b, i) => (i ? b : { ...b, material, rfid }))).polymers[0];
  assert.equal(polymer('PLA Matte', { official: false, vendor: 'Snapmaker' }), 'PLA');
  assert.equal(polymer('PLA Matte', { official: true, vendor: 'Other' }), 'PLA');
  assert.equal(polymer('PETG HF', null), 'PETG', 'a material typed in by hand');
  assert.equal(polymer('Snapmaker PLA Matte', { official: true, vendor: 'Snapmaker' }), 'Snapmaker PLA Matte');
  assert.equal(polymer('TPU', { official: true, vendor: 'Snapmaker' }), 'TPU', 'no hardness on the tag, so the stricter limit');
});

// ---- The real engine: the run seal and sliced archives -----------------------------------------

test('Sentinel with the real engine seals a clean print VERIFIED, matched by its filename', async (t) => {
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response(plaPart(220)),
    runEngine: startEngine(t),
  });
  t.after(() => sentinel.close());
  const reading = (state, layer, printS) => {
    const status = plaStatus();
    status.print_stats = {
      state,
      filename: 'jobs/part.gcode',
      print_duration: printS,
      total_duration: printS,
      filament_used: layer * 40,
      info: { current_layer: layer, total_layer: 2 },
    };
    status.toolhead = { extruder: 'extruder' };
    status.heater_bed = { temperature: 60, target: 65 };
    for (const key of ['extruder', 'extruder1', 'extruder2', 'extruder3']) {
      status[key] = { temperature: 220, target: 220, error_count: 0, retry_count: 0, switch_count: 0 };
    }
    status['tmc2240 stepper_x'] = { phase_offset_position: 10, mcu_phase_offset: 0 };
    status['tmc2240 stepper_y'] = { phase_offset_position: 5, mcu_phase_offset: 0 };
    return parseStatus({ eventtime: 100 + printS, status });
  };
  const see = ({ sample, payload }) => sentinel.observe(sample, { bedMesh: FULL_MESH, bays: payload.bays });

  sentinel.observe({ state: 'standby' });
  see(reading('printing', 0, 1));
  await sentinel.flush();
  assert.equal(sentinel.status().verdict, 'PASS', JSON.stringify(sentinel.status()));
  for (const [layer, printS] of [[1, 30], [2, 60], [2, 800]]) see(reading('printing', layer, printS));
  see(reading('complete', 2, 900));
  await sentinel.flush();

  const { status, body } = sentinel.receipt();
  assert.equal(status, 200, JSON.stringify(sentinel.status()));
  const check = (id) => body.checks.find((c) => c.id === id);
  assert.deepEqual([check('job_identity').passed, check('registration_integrity').passed], [true, true]);
  assert.deepEqual([body.verdict, body.passed], ['VERIFIED', true], JSON.stringify(body.findings));
  assert.equal('sentinelOverride' in body, false);
});

/** A stored zip, which is all a sliced archive needs to be. */
function zip(files) {
  const local = [];
  const central = [];
  let offset = 0;
  for (const [name, content] of Object.entries(files)) {
    const path = Buffer.from(name);
    const data = Buffer.from(content);
    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50, 0);
    header.writeUInt32LE(crc32(data), 14);
    header.writeUInt32LE(data.length, 18);
    header.writeUInt32LE(data.length, 22);
    header.writeUInt16LE(path.length, 26);
    const entry = Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50, 0);
    entry.writeUInt32LE(crc32(data), 16);
    entry.writeUInt32LE(data.length, 20);
    entry.writeUInt32LE(data.length, 24);
    entry.writeUInt16LE(path.length, 28);
    entry.writeUInt32LE(offset, 42);
    local.push(header, path, data);
    central.push(entry, path);
    offset += header.length + path.length + data.length;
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

/** A sliced archive as Orca writes it: its settings file names only the bare filament families. */
const archive = (plates) =>
  zip({
    'Metadata/project_settings.config': JSON.stringify({
      printer_model: 'Snapmaker U1',
      nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'],
      filament_type: ['PETG', 'PLA', 'TPU', 'PLA'],
    }),
    ...Object.fromEntries(Object.entries(plates).map(([n, gcode]) => [`Metadata/plate_${n}.gcode`, gcode])),
  });

/** The real engine called straight, with no Cockpit in between. */
async function directEngine() {
  const dir = engineDirectory();
  const wasm = await import(pathToFileURL(`${dir}/drawplate_wasm.js`).href);
  await wasm.default({ module_or_path: fs.readFileSync(`${dir}/drawplate_wasm_bg.wasm`) });
  return (bytes, options = {}) => JSON.parse(wasm.verify_gcode_receipt_json(bytes, JSON.stringify(options)));
}

const PRESETS = ['Snapmaker PETG HF', 'Snapmaker PLA Matte', 'Snapmaker TPU 95A HF', 'Snapmaker PLA Matte'];
const FAMILIES = ['PETG', 'PLA', 'TPU', 'PLA'];
/** About 7.7 mm3/s on the TPU head: inside the 95A HF limit and far over the plain TPU one. */
const TPU_BODY = [
  '; nozzle_diameter = 0.6,0.6,0.6,0.6',
  'G90', 'M83', 'G28', 'M190 S50', 'T2', 'M109 T2 S230',
  ';LAYER_CHANGE', ';TYPE:Outer wall',
  'G1 Z0.24 F1200', 'G1 X50 Y50 F12000', 'G1 X120 E3.2 F4200',
  '',
].join('\n');
const NAMED = `; filament_type = ${FAMILIES.join(';')}\n; filament_settings_id = ${PRESETS.join(';')}\n${TPU_BODY}`;

test('a .gcode.3mf keeps the presets its plate names, with the same receipt as the bare engine', async (t) => {
  const run = startEngine(t);
  const direct = await directEngine();
  const bytes = archive({ 1: NAMED });
  const expected = direct(bytes);
  assert.equal(expected.report.verdict, 'PASS', JSON.stringify(expected.report.violations));

  const { result: worker } = await run('verify', { bytes });
  assert.deepEqual([worker.receipt, worker.report], [expected.receipt, expected.report]);
  const { result: slice } = await run('verify-slice', { bytes });
  assert.deepEqual([slice.receipt, slice.report], [expected.receipt, expected.report]);

  // Choosing the plain families by hand is still honored, and they are stricter.
  const { result: chosen } = await run('verify', { bytes, nozzleMm: 0.6, polymers: FAMILIES });
  assert.equal(chosen.report.verdict, 'FAIL');

  // A plate that names no filament takes the families from the archive.
  const unnamed = archive({ 1: TPU_BODY });
  const { result: fallback } = await run('verify', { bytes: unnamed });
  const opts = { nozzleMm: 0.6, polymers: FAMILIES };
  // A file-supplied fallback is not a person's confirmation, even when the
  // four family names are identical. Check both paths against the bare engine.
  const inferred = direct(Buffer.from(TPU_BODY), { sourceArchive: { nozzlesMm: [0.6], polymers: FAMILIES } });
  const scope = { checkedScope: 'all_plates', plateCount: 1, plateIndex: 1 };
  assert.deepEqual([fallback.receipt, fallback.report], [inferred.receipt, { ...inferred.report, ...scope }]);
  const packed = direct(unnamed);
  assert.deepEqual([fallback.receipt, fallback.report], [packed.receipt, packed.report]);
  const explicit = direct(Buffer.from(TPU_BODY), opts);
  const { result: manual } = await run('verify', { bytes: unnamed, ...opts });
  assert.deepEqual([manual.receipt, manual.report], [explicit.receipt, { ...explicit.report, ...scope }]);
  assert.notEqual(fallback.receipt.receiptId, explicit.receipt.receiptId);
});

test('the web app sends the same settings for a sliced archive', { skip: !process.features.typescript }, async () => {
  const { archiveSettings } = await import('../../web/src/lib/archiveSettings.ts');
  const direct = await directEngine();
  const info = { archiveNozzlesMm: [0.6], archivePolymers: FAMILIES };
  const named = direct(Buffer.from(NAMED), archiveSettings(info));
  assert.deepEqual(named, direct(Buffer.from(NAMED)));
  assert.equal(named.report.verdict, 'PASS');
  for (const raw of [NAMED, TPU_BODY]) {
    const extracted = direct(Buffer.from(raw), archiveSettings(info));
    assert.deepEqual(extracted.receipt, direct(archive({ 1: raw })).receipt);
    assert.equal(extracted.report.overrideActive, false);
  }
});

test('a plate is picked by its stored number, not by its place in the archive', async (t) => {
  const run = startEngine(t);
  const bytes = archive({ 2: `${NAMED}; two\n`, 10: `${NAMED}; ten\n` });
  const direct = await directEngine();
  for (const [plate, stored] of [[2, 2], [10, 10], [undefined, 2]]) {
    const { result } = await run('verify', { bytes, plate });
    assert.deepEqual(result.plateInfo, { plate: stored, plateCount: 2, entryName: `Metadata/plate_${stored}.gcode` });
    assert.deepEqual(result.receipt, direct(bytes, { plate: stored }).receipt);
  }
  for (const plate of [1, 3]) {
    await assert.rejects(run('verify', { bytes, plate }), new RegExp(`Plate ${plate} not found.*2, 10`));
  }
});

// ---- The bed panel in the web app, against the check here -------------------------------------

test('a flat spot the web app suggests always passes the plate check', { skip: !process.features.typescript }, async () => {
  const { analyzeBedTopography, isSafeSpot, SAFE_ZONE } = await import('../../web/src/lib/bedTopography.ts');
  const corner = [SAFE_ZONE.minX, SAFE_ZONE.minY, SAFE_ZONE.maxX, SAFE_ZONE.maxY];
  assert.equal(evaluateBedMesh(corner, FULL_MESH).ok, true, 'the whole zone, edges included');

  const { min, max, points } = parseBedMesh(realStatus().bed_mesh).defaultMesh;
  const mesh = { profileName: 'default', meshMin: min, meshMax: max, points };
  // A tilted bed pulls the flattest spot of a tall part into a corner.
  const tilted = { ...mesh, points: points.map((row, j) => row.map((_, i) => (i + j) ** 2 / 100)) };
  for (const bed of [mesh, tilted, { ...tilted, points: tilted.points.toReversed().map((row) => row.toReversed()) }]) {
    for (const [w, h] of [[68, 30], [20, 200], [225, 223], [224, 10]]) {
      const part = { minX: 10, maxX: 10 + w, minY: 5, maxY: 5 + h };
      const at = analyzeBedTopography(bed, part).optimalPlacement;
      assert.ok(isSafeSpot(at, part), `${w} x ${h}`);
      const placed = [at.optMinX, at.optMinY, at.optMinX + w, at.optMinY + h];
      assert.equal(evaluateBedMesh(placed, FULL_MESH).ok, true, `${w} x ${h} at ${placed}`);
    }
  }
  assert.equal(analyzeBedTopography(mesh, { minX: 10, maxX: 236, minY: 10, maxY: 20 }).optimalPlacement, null);
});

test('the web app never uses an adaptive mesh from an earlier job', { skip: !process.features.typescript }, async () => {
  const { liveBedMesh } = await import('../../web/src/lib/bedTopography.ts');
  const parsed = parseBedMesh(realStatus().bed_mesh);
  const answer = { ok: true, mode: 'LIVE', defaultMesh: parsed.defaultMesh, activeMesh: parsed, activeMeshFresh: true };
  assert.deepEqual([liveBedMesh(answer).staleAdaptive, liveBedMesh(answer).mesh.activeMin], [false, parsed.min]);
  for (const activeMeshFresh of [false, undefined]) {
    const { staleAdaptive, mesh } = liveBedMesh({ ...answer, activeMeshFresh });
    assert.deepEqual([staleAdaptive, mesh.activeProfileName, mesh.activePoints], [true, undefined, undefined]);
  }
  assert.equal(liveBedMesh({ ...answer, mode: 'RECORDED_DEMO' }), undefined);
  assert.equal(liveBedMesh(undefined), undefined);
});

// ---- Telemetry --------------------------------------------------------------------------------

test('a channel error outranks load_finish', () => {
  for (const channelError of ['filament_stuck', 'runout', 3]) {
    assert.equal(feedState('load_finish', { channelError }), 'error', String(channelError));
  }
  assert.equal(feedState('load_finish', { channelErrorState: 'load_fail' }), 'error');
  for (const channelError of ['ok', 'none', '', 0, null, undefined]) {
    assert.equal(feedState('load_finish', { channelError }), 'loaded', String(channelError));
  }
  const status = plaStatus();
  const left = status['filament_feed left'];
  left.extruder0 = { ...left.extruder0, channel_error: 'filament_stuck' };
  const { bays } = parse(status);
  assert.deepEqual(bays.map((b) => b.feed), ['error', 'loaded', 'loaded', 'loaded']);
  assert.equal(liveHeadStates(bays)[0].feedState, 'error');
});

test('direct-fed TPU without a sensor reading is unknown, never empty and never a ghost tag', () => {
  const bay4 = (detected) => {
    const status = realStatus();
    status['filament_motion_sensor e3_filament'] = detected === undefined ? {} : { filament_detected: detected };
    const { feed, rfid } = parse(status).bays[3];
    return [feed, rfid.ghostRfid];
  };
  assert.deepEqual(bay4(undefined), ['unknown', false]);
  assert.equal(bay4(true)[0], 'loaded');
  assert.equal(bay4(false)[0], 'empty');
});

test('progress falls back to display_status, but a reported zero stays zero', () => {
  assert.equal(parse({ display_status: { progress: 0.42 } }).progressPct, 42);
  assert.equal(parse({ display_status: { progress: 0.42 }, virtual_sdcard: { progress: 0 } }).progressPct, 0);
});

test('firmware exceptions are listed with their code, and other modules are not a detach', () => {
  const listed = parse({
    exception_manager: {
      exceptions: [
        { id: 530, index: 0, code: 27, message: 'Filament detached from the feeder' },
        { code: '0002-0531-0000-0026', message: 'Feeder jam' },
        '523-2-0',
      ],
    },
  }).exceptions;
  assert.deepEqual(listed, [
    { code: '530-0-27', message: 'Filament detached from the feeder' },
    { code: '531-0-26', message: 'Feeder jam' },
    { code: '523-2-0', message: null },
  ]);
  for (const exception of listed) assert.equal(isToolheadDetachException(exception), false, exception.code);
  assert.equal(isToolheadDetachException({ code: '0002-0523-0001-0046' }), true);
  assert.equal(describeException({}), null);
  assert.deepEqual(parse({}).exceptions, []);
});
