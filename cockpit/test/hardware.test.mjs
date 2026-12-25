/** CoreXY registration, homing phase, bed mesh, dock and RFID, checked on a real U1 capture. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import test from 'node:test';
import { Worker } from 'node:worker_threads';
import { createSentinel } from '../sentinel.mjs';
import { createCockpitServer, OPENAPI_SPEC } from '../server.mjs';
import {
  combineVerdict,
  computeCoreXYOrigin,
  computeTmcCoreXYOrigin,
  createJobMeshTracker,
  evaluateBedMesh,
  evaluatePreprintHomingPhase,
  evaluateRecoveryRegistrationDrift,
  parseBedMesh,
  parseDefaultMesh,
  parseStatus,
  serializeTelemetryRow,
  statusQuery,
} from '../u1-telemetry.mjs';

const SNAPSHOT_URL = new URL('../../fixtures/u1/u1_hardware_snapshot_real.json', import.meta.url);
/** A fresh copy each time, so a test may change it. */
const realStatus = () => JSON.parse(fs.readFileSync(SNAPSHOT_URL, 'utf8')).status;
const parseReal = (status = realStatus()) =>
  parseStatus({ status: { ...status, print_stats: { state: 'standby' } } });
const realOrigin = () => parseReal().sample.corexyOrigin;
const near = (actual, expected, message) => assert.ok(Math.abs(actual - expected) < 1e-9, `${message ?? ''} ${actual}`);

/** The real adaptive mesh with every probed height moved, as a new probe of the same area would be. */
function reprobed(rawMesh, profileName, offset = 0.01) {
  return {
    ...rawMesh,
    profile_name: profileName,
    probed_matrix: rawMesh.probed_matrix.map((row) => row.map((z) => z + offset)),
  };
}

test('the status query reads TMC2240, homing phase, and the full bed mesh', () => {
  const query = decodeURIComponent(statusQuery({ includeConfig: true }));
  for (const name of ['tmc2240 stepper_x', 'tmc2240 stepper_y', 'homing_precise_corexy']) {
    assert.ok(decodeURIComponent(statusQuery()).split('&').includes(name), name);
  }
  assert.ok(query.includes('bed_mesh=mesh_min,mesh_max,profile_name,probed_matrix,mesh_matrix,profiles'));
  assert.ok(!statusQuery().includes('bed_mesh'));
});

test('computeTmcCoreXYOrigin gives [227.2, 293.6] on the real U1 with zero drift against itself', () => {
  const status = realStatus();
  const origin = computeTmcCoreXYOrigin(status['tmc2240 stepper_x'], status['tmc2240 stepper_y']);
  assert.deepEqual(origin, {
    x: 227.2,
    y: 293.6,
    oA: 520.8,
    oB: -66.4,
    source: 'tmc2240',
    tempXC: 52,
    tempYC: 55,
    sgResultX: 106,
    sgResultY: 104,
  });
  const drift = evaluateRecoveryRegistrationDrift(origin, realOrigin());
  assert.equal(drift.distanceMm, 0);
  assert.equal(drift.critical, false);
  assert.deepEqual(drift.gt2ToothMultiple, { toothSlipLikely: false, estimatedTeeth: null });

  // One microstep on belt A is 3.125 um of belt, so half of that on each axis.
  const moved = computeTmcCoreXYOrigin(
    { ...status['tmc2240 stepper_x'], phase_offset_position: 520.8031249985074 + 0.003125 },
    status['tmc2240 stepper_y']
  );
  near(moved.oA - origin.oA, 0.003125, 'oA');

  // Klipper reports null phases until a stepper has been enabled.
  assert.equal(computeTmcCoreXYOrigin({ mcu_phase_offset: null, phase_offset_position: null }, status['tmc2240 stepper_y']), null);
  assert.equal(computeTmcCoreXYOrigin(undefined, undefined), null);
});

test('without TMC2240 drivers drift is unavailable, never worked out from assumed steps per mm', () => {
  const legacy = { mcu_stepper_position: [-58685, -57725], toolhead: { position: [44.909375, 300.5] } };
  const tmc = parseReal({ ...realStatus(), ...legacy });
  assert.deepEqual([tmc.sample.corexyOrigin.source, tmc.payload.corexy.driftStatus], ['tmc2240', 'waiting']);
  const mclib = parseReal({ ...legacy, 'mclib stepper_x': {}, 'mclib stepper_y': {} });
  assert.deepEqual([mclib.sample.corexyOrigin, mclib.payload.corexy.origin], [null, null]);
  assert.equal(mclib.payload.corexy.driftStatus, 'unavailable');
  // Recorded runs with known steps/mm can still be replayed.
  const old = computeCoreXYOrigin(-58685, -57725, 44.909375, 300.5);
  assert.equal(old.source, 'mcu_stepper_position');
  // The two sources have opposite signs, so mixing them must not look like a huge shift.
  assert.equal(evaluateRecoveryRegistrationDrift(old, realOrigin()), null);
});

test('GT2 check finds whole-tooth belt slips and ignores other shifts', () => {
  const at = (x, y) => evaluateRecoveryRegistrationDrift({ x: 0, y: 0 }, { x, y });
  // The real Run 3 shift: belt A moved +8.0 mm, which is 4 teeth, but belt B moved -8.8 mm, which
  // is not a whole number. Both are whole motor cycles, so the motors lost sync instead.
  const run3 = at(-0.4, 8.4);
  assert.deepEqual(run3.gt2ToothMultiple, { toothSlipLikely: false, estimatedTeeth: null });
  assert.deepEqual(run3.motorCycleSnap, { exactCycleMatch: true, nA: 10, nB: -11 });
  assert.deepEqual(at(1, 1).motorCycleSnap, { exactCycleMatch: false, nA: null, nB: null });
  assert.deepEqual(at(0, 0).motorCycleSnap, { exactCycleMatch: false, nA: null, nB: null });
  // Belt A 2 teeth, belt B 1 tooth: both moved, both are whole teeth.
  assert.deepEqual(at(3, 1).gt2ToothMultiple, { toothSlipLikely: true, estimatedTeeth: 2 });
  // One tooth on belt A alone moves X and Y by 1 mm each.
  assert.deepEqual(at(1, 1).gt2ToothMultiple, { toothSlipLikely: true, estimatedTeeth: 1 });
  assert.equal(at(1.07, 1.07).gt2ToothMultiple.toothSlipLikely, true);
  assert.equal(at(1.1, 1.1).gt2ToothMultiple.toothSlipLikely, false);
  // Normal homing repeatability is not zero teeth of slip.
  assert.equal(at(0.05, 0.02).gt2ToothMultiple.toothSlipLikely, false);
  assert.equal(at(0.3, 0.4).critical, false, 'exactly 0.50 mm is still inside the limit');
});

test('homing phase passes on the real U1 (-0.100 mm) and flags a shift of 0.40 mm or more', () => {
  const real = realStatus().homing_precise_corexy;
  assert.deepEqual(evaluatePreprintHomingPhase(real), {
    ok: true,
    code: null,
    dxHomeMm: -0.1,
    dyHomeMm: 0,
    radialMm: 0.1,
    limitMm: 0.4,
  });
  // Half an electrical cycle on both belts is 0.40 mm in X, which is on the limit.
  const shifted = evaluatePreprintHomingPhase({ ...real, c_a_full_phase: 13.5, c_b_full_phase: 1.0 });
  assert.equal(shifted.radialMm, 0.4);
  assert.equal(shifted.ok, false);
  assert.equal(shifted.code, 'PREPRINT_COREXY_HOMING_PHASE_SHIFT');
  assert.equal(evaluatePreprintHomingPhase({ ...real, calibrated_origin: null }), null);
  assert.equal(evaluatePreprintHomingPhase(undefined), null);
});

test('parseBedMesh returns the adaptive mesh and the saved 13x13 default mesh', () => {
  const raw = realStatus().bed_mesh;
  const mesh = parseBedMesh(raw);
  assert.equal(mesh.profileName, 'adaptive-7FA179A1D0');
  assert.equal(mesh.isAdaptive, true);
  assert.deepEqual([mesh.min, mesh.max], [[88.1, 79.3], [181.88, 190.7]]);
  assert.deepEqual(mesh.probedMatrix, raw.probed_matrix);
  assert.deepEqual(mesh.meshMatrix, raw.mesh_matrix);

  const { defaultMesh } = mesh;
  assert.deepEqual([defaultMesh.min, defaultMesh.max], [[3, 3], [267, 267]]);
  assert.equal(defaultMesh.points.length, 13);
  assert.ok(defaultMesh.points.every((row) => row.length === 13));
  assert.deepEqual([defaultMesh.algo, defaultMesh.tension, defaultMesh.fadeEnd], ['bicubic', 0.2, 0]);

  assert.equal(parseBedMesh(raw, { settings: { bed_mesh: { fade_end: 10 } } }).defaultMesh.fadeEnd, 10);
  // After BED_MESH_CLEAR nothing is active, but the saved profile is still there.
  const cleared = { ...raw, profile_name: '', probed_matrix: [[]] };
  assert.equal(parseBedMesh(cleared), null);
  assert.equal(parseDefaultMesh(cleared).points.length, 13);
  assert.equal(parseDefaultMesh({}), null);
});

test('real capture: RFID details, Bay 4 ghost tag, pressure advance and counters', () => {
  const { payload, sample } = parseReal();
  const [bay1, bay2, , bay4] = payload.bays;
  assert.deepEqual(bay1.rfid, {
    present: true,
    vendor: 'Snapmaker',
    manufacturer: 'Polymaker',
    mainType: 'PETG-CF',
    subType: null,
    sku: 34308,
    hotendMinC: 240,
    hotendMaxC: 270,
    bedTempC: 80,
    firstLayerTempC: 255,
    otherLayerTempC: 255,
    dryingTempC: 65,
    dryingHours: 8,
    official: true,
    ghostRfid: false,
  });
  assert.deepEqual(payload.bays.map((b) => b.rfid.ghostRfid), [false, false, false, true]);
  // The tag is a ghost to the feeder, yet TPU is fed directly and the toolhead sensor sees it.
  assert.deepEqual([bay4.channelState, bay4.feed, bay4.filamentDetected], ['wait_insert', 'loaded', true]);
  assert.equal(bay4.pressureAdvance, 0.14);
  assert.deepEqual(payload.bays.map((b) => b.pressureAdvance), [0.011073, 0.014201, 0.015, 0.14]);
  assert.deepEqual(bay2.counters, { switchCount: 291, retryCount: 0, errorCount: 1 });
  assert.equal(payload.heads[3].pressureAdvance, 0.14);

  assert.equal(payload.corexy, sample.corexy);
  assert.deepEqual([payload.corexy.tmcTempXC, payload.corexy.tmcTempYC, payload.corexy.homing.ok], [52, 55, true]);

  const row = serializeTelemetryRow(sample, '2026-12-22T00:00:00.000Z');
  assert.deepEqual(row.e1, { switch_count: 291, error_count: 1, retry_count: 0 });
  assert.deepEqual([row.e0, row.e2, row.e3].map((e) => e.switch_count), [198, 204, 343]);
  assert.deepEqual([row.corexyOrigin.x, row.corexyOrigin.y], [227.2, 293.6]);
  assert.equal('registrationAlert' in row, false);

  // Same tag with the spool back in the channel is no longer a ghost.
  const status = realStatus();
  Object.assign(status['filament_feed right'].extruder3, { channel_state: 'load_finish', filament_detected: true });
  assert.equal(parseReal(status).payload.bays[3].rfid.ghostRfid, false);
});

test('all 12 dock Hall pins: any single wrong pin marks exactly that head', () => {
  const { dockSummary, bays } = parseReal().payload;
  assert.deepEqual(dockSummary, { healthy: true, activeCount: 1, anomalyHeads: [], maxOffsetZSpreadMm: 0.135833 });
  assert.deepEqual(bays.map((b) => b.dock.state), ['PARKED', 'PARKED', 'ACTIVATE', 'PARKED']);
  assert.deepEqual(bays[2].dock, {
    state: 'ACTIVATE',
    parkPin: false,
    activePin: true,
    grabValidPin: true,
    healthy: true,
  });

  for (const [idx, key] of ['extruder', 'extruder1', 'extruder2', 'extruder3'].entries()) {
    for (const pin of ['park_pin', 'active_pin', 'grab_valid_pin']) {
      const status = realStatus();
      status[key][pin] = !status[key][pin];
      const { dockSummary: summary } = parseReal(status).payload;
      assert.deepEqual([summary.healthy, summary.anomalyHeads], [false, [idx + 1]], `${key}.${pin}`);
    }
  }

  const unreported = realStatus();
  delete unreported.extruder.grab_valid_pin;
  assert.equal(parseReal(unreported).payload.dockSummary.healthy, null, 'a missing pin is unknown, not healthy');
  const twoActive = realStatus();
  twoActive.extruder = { ...twoActive.extruder2 };
  assert.equal(parseReal(twoActive).payload.dockSummary.healthy, false);
});

const BOUNDS = [100, 90, 170, 180];
/** Engine stand-in whose auditor always says VERIFIED, so only Sentinel can fail the run. */
function fakeEngine(seen = {}) {
  return async (action, payload) => {
    if (action === 'verify-live') {
      seen.mesh = payload.bedMesh;
      const report = { verdict: 'PASS', totalViolationCount: 0, violations: [], layer1BoundsMm: BOUNDS };
      const bedMeshCheck = evaluateBedMesh(BOUNDS, payload.bedMesh);
      return {
        result: {
          verdict: combineVerdict('PASS', bedMeshCheck),
          receipt: { receiptId: 'sha256:pre' },
          report,
          bedMeshCheck,
          headContract: { findings: [], assignmentSolver: { currentIdentityValid: true } },
        },
      };
    }
    seen.rows = Buffer.from(payload.telemetryBytes).toString('utf8').trim().split('\n').map(JSON.parse);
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
  };
}

function makeSentinel(t, seen) {
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl: async () => new Response('G28\n'),
    runEngine: fakeEngine(seen),
  });
  t.after(() => sentinel.close());
  return sentinel;
}

const FULL_MESH = { min: [3, 3], max: [267, 267], profileName: 'default' };

test('a latched detach or drift alert can never complete into a VERIFIED seal', async (t) => {
  const origin = realOrigin();
  const cases = {
    'corexy-origin-drift': { corexyOrigin: { ...origin, x: origin.x - 0.4, y: origin.y + 8.4 } },
    'toolhead-detach-latched': { exception: { code: '0002-0523-0001-0046' } },
  };
  for (const [reason, fault] of Object.entries(cases)) {
    const seen = {};
    const sentinel = makeSentinel(t, seen);
    const job = { file: 'part.gcode', totalLayers: 20, corexyOrigin: origin, exception: {} };
    const ctx = { bedMesh: FULL_MESH };
    sentinel.observe({ state: 'standby' });
    sentinel.observe({ ...job, state: 'printing', layer: 1, printS: 10 }, ctx);
    await sentinel.flush();
    assert.equal(sentinel.status().state, 'pass');
    sentinel.observe({ ...job, ...fault, state: 'paused', layer: 14, printS: 4000 }, ctx);
    // Firmware recovers, homes back to the exact baseline, and the print runs to the end.
    sentinel.observe({ ...job, state: 'printing', layer: 15, printS: 4100 }, ctx);
    sentinel.observe({ ...job, state: 'complete', layer: 20, printS: 5000 }, ctx);
    await sentinel.flush();

    const status = sentinel.snapshot();
    assert.equal(status.state, 'fail', reason);
    assert.equal(status.verdict, 'FAIL');
    assert.equal(status.registrationAlert.reason, reason);
    assert.equal(status.registrationAlert.action, 'CANCEL_DO_NOT_RESUME');
    assert.equal(status.sealedReceipt.passed, false);
    assert.equal(status.sealedReceipt.verdict, 'FAILED');
    const { body } = sentinel.receipt();
    assert.deepEqual([body.passed, body.verdict, body.registrationAlert.reason], [false, 'FAILED', reason]);
    assert.deepEqual([body.sentinelOverride.engineVerdict, body.sentinelOverride.enginePassed], ['VERIFIED', true]);

    // The auditor saw the origin in every row, and the alert from the moment it was raised.
    assert.equal(seen.rows.length, 4);
    assert.ok(seen.rows.every((row) => typeof row.corexyOrigin.x === 'number'));
    assert.deepEqual(seen.rows.map((row) => row.registrationAlert?.reason), [undefined, reason, reason, reason]);
  }
});

test('a clean run still seals, and homing or handling the head around it raises nothing', async (t) => {
  const origin = realOrigin();
  const seen = {};
  const sentinel = makeSentinel(t, seen);
  const job = { file: 'part.gcode', totalLayers: 20, exception: {} };
  const ctx = { bedMesh: FULL_MESH };
  const homing = parseReal().sample.corexy;
  sentinel.observe({ state: 'standby' });
  // The gantry was moved by hand while the motors were off, then the start G-code homes.
  sentinel.observe({ ...job, state: 'printing', layer: 0, printS: 0, corexyOrigin: { ...origin, x: origin.x + 60 } }, ctx);
  await sentinel.flush();
  assert.equal(sentinel.snapshot().corexyDrift, null, 'no baseline before Layer 1');
  sentinel.observe({ ...job, state: 'printing', layer: 1, printS: 60, corexyOrigin: origin, corexy: homing }, ctx);
  sentinel.observe({ ...job, state: 'printing', layer: 2, printS: 90, corexyOrigin: { ...origin, x: origin.x + 0.06 } }, ctx);
  const { corexyDrift } = sentinel.snapshot();
  near(corexyDrift.distanceMm, 0.06);
  assert.equal(corexyDrift.baselineOrigin.x, 227.2);
  sentinel.observe({ ...job, state: 'complete', layer: 20, printS: 900, corexyOrigin: origin, corexy: homing }, ctx);
  await sentinel.flush();
  assert.equal(sentinel.snapshot().homingCheck.radialMm, 0.1);
  sentinel.observe({
    ...job,
    state: 'complete',
    layer: 20,
    printS: 900,
    corexyOrigin: { ...origin, y: origin.y + 30 },
    exception: { code: '0002-0523-0001-0046' },
  });

  const status = sentinel.snapshot();
  assert.equal(status.state, 'pass');
  assert.equal(status.registrationAlert, null);
  assert.deepEqual([status.sealedReceipt.passed, status.sealedReceipt.verdict], [true, 'VERIFIED']);
  assert.equal('sentinelOverride' in sentinel.receipt().body, false);
  // The layer 1 row sets the baseline, so it carries no measurement of its own.
  assert.deepEqual(seen.rows.map((row) => row.corexyDriftMm ?? null), [null, null, 0.06, 0]);
});

test('a job mesh tracker never lets an adaptive mesh certify a later job', () => {
  const raw = realStatus().bed_mesh;
  const first = parseBedMesh(raw);
  const second = parseBedMesh(reprobed(raw, 'adaptive-B'));
  const tracker = createJobMeshTracker();
  tracker.startJob(first);
  assert.deepEqual(tracker.state(), { latest: first, certified: null, fresh: false });
  tracker.offer(second);
  assert.deepEqual(tracker.state(), { latest: second, certified: second, fresh: true });
  tracker.offer(null);
  assert.equal(tracker.state().certified, second, 'a missing reading does not undo this job');

  // The start reading failed this time, and the printer still shows either older mesh.
  tracker.startJob(null);
  for (const old of [second, first]) {
    tracker.offer(old);
    assert.equal(tracker.state().certified, null);
  }
  // The same area probed again gets the same name but new heights.
  tracker.offer(parseBedMesh(reprobed(raw, 'adaptive-B', 0.02)));
  assert.equal(tracker.state().fresh, true);
  // A saved full-bed profile is not tied to a job.
  tracker.startJob(FULL_MESH);
  assert.equal(tracker.state().certified, FULL_MESH);
});

test('Sentinel itself refuses a stale adaptive mesh, then certifies on the fresh one', async (t) => {
  const seen = {};
  const sentinel = makeSentinel(t, seen);
  const raw = realStatus().bed_mesh;
  const stale = parseBedMesh(raw);
  const job = { file: 'next.gcode', totalLayers: 20 };
  sentinel.observe({ state: 'standby' });
  sentinel.observe({ ...job, state: 'printing', layer: 0, printS: 0, filamentUsed: 0 }, { bedMesh: stale });
  await sentinel.flush();
  assert.equal(seen.mesh, null, 'the stale mesh never reaches the engine');
  assert.deepEqual([sentinel.status().state, sentinel.status().bedMeshOk], ['warn', null]);

  // Leveling was off: Layer 1 starts and the old mesh is still active.
  sentinel.observe({ ...job, state: 'printing', layer: 1, printS: 50 }, { bedMesh: parseBedMesh(raw) });
  assert.deepEqual([sentinel.status().state, sentinel.status().bedMeshOk], ['warn', null]);

  sentinel.observe({ ...job, state: 'printing', layer: 1, printS: 60 }, { bedMesh: parseBedMesh(reprobed(raw, 'adaptive-B')) });
  assert.deepEqual([sentinel.status().state, sentinel.status().bedMeshOk], ['pass', true]);
  // A fresh mesh that does not cover Layer 1 fails.
  const small = { ...parseBedMesh(reprobed(raw, 'adaptive-C', 0.03)), max: [150, 150] };
  sentinel.observe({ ...job, state: 'printing', layer: 1, printS: 70 }, { bedMesh: small });
  assert.equal(sentinel.status().topViolation.code, 'LAYER1_OUTSIDE_BED_MESH');
});

async function listen(t, server) {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  return `http://127.0.0.1:${server.address().port}`;
}

test('server: the last job\'s adaptive mesh never certifies the next job, and only GETs are sent', async (t) => {
  const real = realStatus();
  const meshA = real.bed_mesh;
  const meshB = reprobed(meshA, 'adaptive-B');
  const printer = { state: 'standby', file: '', layer: 0, printS: 0, mesh: meshA, failMesh: false };
  const requests = [];
  let eventtime = 1000;
  const base = await listen(t, http.createServer((req, res) => {
    const wantsMesh = req.url.includes('bed_mesh=');
    requests.push({ method: req.method, wantsMesh });
    if (req.url.startsWith('/server/files/')) return void res.end('G28\n');
    if (wantsMesh && printer.failMesh) return void res.writeHead(500).end();
    const status = {
      ...real,
      print_stats: {
        state: printer.state,
        filename: printer.file,
        print_duration: printer.printS,
        info: { current_layer: printer.layer, total_layer: 20 },
      },
    };
    delete status.bed_mesh;
    if (wantsMesh) {
      status.bed_mesh = printer.mesh;
      status.configfile = { settings: { bed_mesh: { fade_end: 0 }, extruder: { nozzle_diameter: 0.6 } } };
    }
    res.end(JSON.stringify({ result: { eventtime: (eventtime += 1), status } }));
  }));

  const seen = {};
  const cockpit = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: Number(new URL(base).port),
    pollIntervalMs: 60_000,
    sentinelOptions: { runEngine: fakeEngine(seen) },
  });
  const url = await listen(t, cockpit);
  const get = async (route) => (await fetch(`${url}${route}`)).json();
  /** Apply a change, poll once, and report how many of the requests asked for the mesh. */
  const step = async (change = {}) => {
    Object.assign(printer, change);
    const before = requests.length;
    await cockpit.pollMoonrakerOnce();
    await cockpit.sentinel.flush();
    return requests.slice(before).filter((r) => r.wantsMesh).length;
  };

  await step();
  assert.equal((await get('/v1/link')).bedMesh, null, 'an adaptive mesh is not offered for the next slice');

  // Job 1 starts while the mesh of the job before it is still active.
  assert.equal(await step({ state: 'printing', file: 'one.gcode' }), 1, 'idle to printing refreshes at once');
  let topo = await get('/api/u1/topography');
  assert.deepEqual([topo.activeMesh.profileName, topo.activeMeshFresh], ['adaptive-7FA179A1D0', false]);
  assert.equal(seen.mesh, null);
  assert.equal(cockpit.sentinel.status().bedMeshOk, null);
  assert.equal(await step({ printS: 5 }), 0, 'no refresh without a reason');

  // The refresh at Layer 1 fails once, and the next poll picks it up.
  await step({ layer: 1, printS: 60, mesh: meshB, failMesh: true });
  assert.equal(cockpit.sentinel.status().bedMeshOk, null);
  assert.equal((await get('/api/status')).mode, 'LIVE', 'a failed mesh read does not drop the connection');
  assert.equal(await step({ printS: 62, failMesh: false }), 1);
  topo = await get('/api/u1/topography');
  assert.deepEqual([topo.activeMesh.profileName, topo.activeMeshFresh], ['adaptive-B', true]);
  assert.deepEqual([cockpit.sentinel.status().state, cockpit.sentinel.status().bedMeshOk], ['pass', true]);
  const health = await get('/api/u1/hardware-health');
  assert.deepEqual([health.mode, health.corexy.driftMm, health.corexy.baselineOrigin.x], ['LIVE', 0, 227.2]);
  assert.ok(
    health.moonrakerLatency &&
      health.moonrakerLatency.samples >= 1 &&
      health.moonrakerLatency.p95Ms >= health.moonrakerLatency.p50Ms,
    'live hardware-health includes bounded Moonraker p50/p95 RTT summary',
  );

  // Job 2 starts with job 1's mesh active, and leveling never runs.
  await step({ state: 'complete', layer: 20, printS: 900 });
  assert.equal(await step({ state: 'printing', file: 'two.gcode', layer: 0, printS: 0 }), 1);
  assert.equal(cockpit.sentinel.status().bedMeshOk, null);
  assert.equal(await step({ layer: 1, printS: 40 }), 1, 'Layer 1 refreshes at once');
  topo = await get('/api/u1/topography');
  assert.deepEqual([topo.activeMesh.profileName, topo.activeMeshFresh], ['adaptive-B', false]);
  assert.deepEqual([cockpit.sentinel.status().state, cockpit.sentinel.status().bedMeshOk], ['warn', null]);
  assert.equal(topo.defaultMesh.points.length, 13, 'the saved full-bed mesh survives job changes');

  assert.ok(requests.every((r) => r.method === 'GET'));
});

test('demo endpoints serve the labelled real capture and need the PIN', async (t) => {
  const url = await listen(t, createCockpitServer({ demo: true }));
  const topo = await (await fetch(`${url}/api/u1/topography`)).json();
  assert.equal(topo.label, 'Real U1 13x13 hardware capture (demo mode)');
  assert.equal(topo.mode, 'RECORDED_DEMO');
  assert.deepEqual([topo.fadeEndMm, topo.activeMeshFresh], [0, false]);
  assert.deepEqual(topo.defaultMesh.points, realStatus().bed_mesh.profiles.default.points);
  assert.equal(topo.activeMesh.profileName, 'adaptive-7FA179A1D0');
  assert.deepEqual(topo.safePeiBounds, { min: [22, 24], max: [248, 248] });

  const health = await (await fetch(`${url}/api/u1/hardware-health`)).json();
  assert.match(health.label, /demo mode/);
  assert.deepEqual([health.corexy.origin.x, health.corexy.origin.y, health.corexy.origin.source], [227.2, 293.6, 'tmc2240']);
  assert.deepEqual(health.bays.map((b) => b.counters.errorCount), [0, 1, 0, 0]);
  assert.deepEqual([health.bays[3].rfid.ghostRfid, health.bays[3].pressureAdvance], [true, 0.14]);
  assert.equal(health.dockSummary.healthy, true);
  assert.equal(health.moonrakerLatency, null, 'demo mode never fabricates live LAN ping times');
  assert.deepEqual(health.livePolicyHint, {
    nozzleMm: 0.6,
    polymers: ['Snapmaker PETG-CF', 'Snapmaker PETG HF', 'Snapmaker PLA Matte', 'Snapmaker TPU 95A HF'],
  });

  const locked = await listen(t, createCockpitServer({ demo: true, pin: '4829' }));
  for (const route of ['/api/u1/topography', '/api/u1/hardware-health']) {
    assert.ok(OPENAPI_SPEC.paths[route].get);
    assert.equal((await fetch(`${locked}${route}`)).status, 401);
    assert.equal((await fetch(`${url}${route}`, { method: 'POST' })).status, 405);
  }
});

test('worker hands the new actions to WASM, or explains that the build is older', async (t) => {
  const worker = new Worker(new URL('../wasm-worker.mjs', import.meta.url));
  t.after(() => worker.terminate());
  const ask = (action, payload) => new Promise((resolve, reject) => {
    worker.once('message', resolve);
    worker.once('error', reject);
    worker.postMessage({ id: 1, action, payload });
  });
  const { defaultMesh } = parseBedMesh(realStatus().bed_mesh);
  const sample = await ask('sample', { variant: 'nozzle-caddy-3mf' });
  const calls = {
    analyzeBedTopography: {
      mesh: {
        profileName: 'default',
        meshMin: defaultMesh.min,
        meshMax: defaultMesh.max,
        points: defaultMesh.points,
        fadeEnd: 0,
      },
      footprint: { minX: 100, maxX: 170, minY: 90, maxY: 180 },
    },
    translate3mfXy: { bytes: sample.result, dxMm: 1, dyMm: 1 },
    evaluateHeadContract: {
      requirements: [{ toolIndex: 0, used: true, material: 'PETG-CF' }],
      live: [1, 2, 3, 4].map((head) => ({ head, material: 'PETG-CF', feedState: 'loaded' })),
    },
  };
  for (const [action, payload] of Object.entries(calls)) {
    const reply = await ask(action, payload);
    // The export may not be built yet, but any other failure means the call shapes disagree.
    if (!reply.ok) assert.match(reply.error, /does not include \w+ yet\. Rebuild/, action);
  }
});
