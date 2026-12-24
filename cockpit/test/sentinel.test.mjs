import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { createSentinel, encodeMoonrakerGcodePath } from '../sentinel.mjs';
import {
  computeCoreXYOrigin,
  evaluateBedMesh,
  evaluateRecoveryRegistrationDrift,
  isToolheadDetachException,
  parseBedMesh,
  parseStatus,
  serializeTelemetryRow,
} from '../u1-telemetry.mjs';

/** What the head contract solver says when every used head holds what the file wants. */
const HEADS_MATCH = { findings: [], assignmentSolver: { currentIdentityValid: true } };

test('parseBedMesh validates active probed meshes and rejects unprobed or inverted bounds', () => {
  assert.deepEqual(
    parseBedMesh({
      mesh_min: [22.5, 24.0],
      mesh_max: [248.0, 247.5],
      profile_name: 'default',
      probed_matrix: [[0.01, -0.02], [0.0, 0.03]],
    }),
    {
      min: [22.5, 24],
      max: [248, 247.5],
      profileName: 'default',
      isAdaptive: false,
      probedMatrix: [[0.01, -0.02], [0.0, 0.03]],
      meshMatrix: null,
      defaultMesh: null,
    }
  );
  assert.equal(parseBedMesh({ mesh_min: [200, 20], mesh_max: [100, 200], probed_matrix: [[0]] }), null);
  assert.equal(parseBedMesh({ mesh_min: [22, 24], mesh_max: [248, 248], probed_matrix: [] }), null);
  assert.equal(parseBedMesh(null), null);
});

test('evaluateBedMesh checks PEI safe zone, probed mesh, and fails closed on missing geometry/mesh', () => {
  const mesh = { min: [30, 30], max: [240, 240] };
  assert.equal(evaluateBedMesh([40, 40, 200, 200], mesh).ok, true);
  assert.equal(evaluateBedMesh([40, 40, 200, 200], mesh).reason, 'inside');
  // Boundary equality must fail strictly inside check
  assert.equal(evaluateBedMesh([30, 40, 200, 200], mesh).ok, false);
  assert.equal(evaluateBedMesh([30, 40, 200, 200], mesh).reason, 'outside-mesh');
  // PEI edge violation
  assert.equal(evaluateBedMesh([20, 40, 200, 200], mesh).reason, 'outside-pei');
  // Missing mesh -> INCOMPLETE (ok: null)
  assert.equal(evaluateBedMesh([40, 40, 200, 200], null).ok, null);
  assert.equal(evaluateBedMesh([40, 40, 200, 200], null).reason, 'missing-mesh');
  // Missing Layer-1 bounds -> unknown-geometry (ok: null)
  assert.equal(evaluateBedMesh(null, mesh).reason, 'unknown-geometry');
});

test('encodeMoonrakerGcodePath encodes safe paths and blocks traversal/injection', () => {
  assert.equal(encodeMoonrakerGcodePath('sub dir/part #1.gcode'), 'sub%20dir/part%20%231.gcode');
  assert.equal(encodeMoonrakerGcodePath('/a/b.gcode'), 'a/b.gcode');
  assert.equal(encodeMoonrakerGcodePath('../secret.gcode'), null);
  assert.equal(encodeMoonrakerGcodePath('a\\b.gcode'), null);
  assert.equal(encodeMoonrakerGcodePath('http://evil.example/a.gcode'), null);
  assert.equal(encodeMoonrakerGcodePath('bad\nname.gcode'), null);
});

test('sentinel skips cold attachment, verifies Direct-Send before Layer 1, and auto-seals on complete', async (t) => {
  const gcodeText = '; layer_height = 0.2\nG28\n';
  let downloaded = 0;
  let auditedRows = 0;
  const requests = [];

  const mr = http.createServer((req, res) => {
    requests.push(`${req.method} ${req.url}`);
    if (req.url === '/server/files/gcodes/dir%20a/part%201.gcode') {
      downloaded += 1;
      res.writeHead(200, { 'Content-Type': 'text/plain', 'Content-Length': String(gcodeText.length) });
      res.end(gcodeText);
    } else if (req.url.includes('redirect')) {
      res.writeHead(302, { Location: '/elsewhere' }).end();
    } else {
      res.writeHead(404).end();
    }
  });
  await new Promise((resolve) => mr.listen(0, '127.0.0.1', resolve));
  t.after(() => mr.close());
  const moonrakerBase = `http://127.0.0.1:${mr.address().port}`;

  const sentinel = createSentinel({
    enabled: true,
    demo: false,
    moonrakerBase,
    runEngine: async (action, payload) => {
      if (action === 'verify-live') {
        return {
          result: {
            verdict: 'PASS',
            receipt: { receiptId: 'sha256:pre123' },
            report: { verdict: 'PASS', totalViolationCount: 0, violations: [] },
            bedMeshCheck: { ok: true, reason: 'inside' },
            headContract: HEADS_MATCH,
          },
        };
      }
      if (action === 'audit-run') {
        const lines = Buffer.from(payload.telemetryBytes).toString('utf8').trim().split('\n');
        auditedRows = lines.length;
        const parsedLast = JSON.parse(lines.at(-1));
        assert.equal(parsedLast.state, 'complete');
        assert.deepEqual(parsedLast.e0, { error_count: 0, retry_count: 0 });
        return {
          result: {
            schema: 'drawplate.run-audit/v1',
            verdict: 'VERIFIED',
            passed: true,
            chainSha256: 'sha256:sealed999',
            telemetry: { hardwareCountersObserved: true },
          },
        };
      }
      throw new Error(`unexpected ${action}`);
    },
  });
  t.after(() => sentinel.close());

  const makeSample = (overrides) => ({
    eventTime: 100,
    state: 'standby',
    file: '',
    layer: 0,
    totalLayers: 10,
    head: 1,
    activeExtruder: 'extruder',
    filamentUsed: 0,
    extruderVelocity: 0,
    printS: 0,
    totalS: 0,
    progressPct: 0,
    bedC: 60,
    nozzleC: [220, 25, 25, 25],
    lightOn: true,
    hwCounters: [
      { error_count: 0, retry_count: 0 },
      { error_count: 0, retry_count: 0 },
      { error_count: 0, retry_count: 0 },
      { error_count: 0, retry_count: 0 },
    ],
    exception: {},
    ...overrides,
  });

  // Initial standby establishes baseline
  sentinel.observe(makeSample({ state: 'standby' }), {});
  assert.equal(downloaded, 0);

  // Transition standby -> printing starts Direct-Send verification before Layer 1
  sentinel.observe(makeSample({ state: 'printing', file: 'dir a/part 1.gcode', layer: 0, filamentUsed: 0 }), {
    bedMesh: { min: [22, 24], max: [248, 248], profileName: 'default' },
  });
  await sentinel.flush();
  assert.equal(downloaded, 1);
  assert.equal(sentinel.status().state, 'pass');
  assert.equal(sentinel.status().timing, 'before-layer-1');
  assert.equal(sentinel.status().receiptId, 'sha256:pre123');

  // Pause & resume continues same run WITHOUT re-downloading
  sentinel.observe(makeSample({ state: 'paused', file: 'dir a/part 1.gcode', layer: 5, printS: 40 }), {});
  sentinel.observe(makeSample({ state: 'printing', file: 'dir a/part 1.gcode', layer: 5, printS: 45 }), {});
  assert.equal(downloaded, 1);

  // Completion mints Proof-of-Print seal
  sentinel.observe(makeSample({ state: 'complete', file: 'dir a/part 1.gcode', layer: 10, printS: 100, totalS: 110 }), {});
  await sentinel.flush();
  assert.equal(auditedRows, 4);
  assert.equal(sentinel.status().sealedReceipt?.chainSha256, 'sha256:sealed999');
  assert.equal(sentinel.receipt().status, 200);
  assert.equal(sentinel.receipt().body.chainSha256, 'sha256:sealed999');
  assert.deepEqual([sentinel.receipt().body.verdict, sentinel.receipt().body.passed], ['VERIFIED', true]);
  assert.ok(requests.every((r) => r.startsWith('GET ')));
});

test('sentinel cold-attaches mid-print without downloading and refuses redirects or cancelled seals', async (t) => {
  let hits = 0;
  const mr = http.createServer((req, res) => {
    hits += 1;
    res.writeHead(302, { Location: '/evil' }).end();
  });
  await new Promise((resolve) => mr.listen(0, '127.0.0.1', resolve));
  t.after(() => mr.close());

  const sentinel = createSentinel({
    enabled: true,
    demo: false,
    moonrakerBase: `http://127.0.0.1:${mr.address().port}`,
    runEngine: async () => {
      throw new Error('should not verify redirected download');
    },
  });
  t.after(() => sentinel.close());

  // Cold attachment already printing -> no download on Poll 1 OR Poll 2 of the same run
  sentinel.observe({ state: 'printing', file: 'already-running.gcode', layer: 12, printS: 500 }, {});
  sentinel.observe({ state: 'printing', file: 'already-running.gcode', layer: 13, printS: 502 }, {});
  assert.equal(hits, 0);
  assert.equal(sentinel.status().timing, 'unknown');

  // New redirected job -> redirect refused -> error state
  sentinel.observe({ state: 'standby', file: '', layer: 0, printS: 0 }, {});
  sentinel.observe({ state: 'printing', file: 'redirect.gcode', layer: 0, printS: 1 }, {});
  await sentinel.flush();
  assert.equal(sentinel.status().state, 'error');
  assert.equal(sentinel.receipt().status, 404);
});

test('sentinel keeps a detach alert latched when pending verification passes or throws', async (t) => {
  for (const throws of [false, true]) {
    let finishVerification;
    const pending = new Promise((resolve) => { finishVerification = resolve; });
    let signalStarted;
    const started = new Promise((resolve) => { signalStarted = resolve; });
    const bedMeshCheck = { ok: true, reason: 'inside' };
    const sentinel = createSentinel({
      moonrakerBase: 'http://printer.test',
      fetchImpl: async () => new Response('G28\n'),
      runEngine: async (action) => {
        signalStarted(action);
        await pending;
        if (throws) throw new Error('verification failed');
        return { result: {
          verdict: 'PASS',
          receipt: { receiptId: 'sha256:late' },
          report: { totalViolationCount: 0, violations: [] },
          bedMeshCheck,
        } };
      },
    });
    t.after(() => sentinel.close());

    const job = { file: 'part.gcode', layer: 1, printS: 10 };
    sentinel.observe({ state: 'standby' });
    sentinel.observe({ ...job, state: 'printing' });
    assert.equal(await started, 'verify-live');
    sentinel.observe({ ...job, state: 'paused', exception: { code: '0002-0523-0001-0046' } });
    const alert = sentinel.status().registrationAlert;
    assert.equal(alert?.reason, 'toolhead-detach-latched');
    assert.equal(sentinel.status().state, 'fail');
    finishVerification();
    await sentinel.flush();

    const status = sentinel.status();
    assert.equal(status.state, 'fail');
    assert.equal(status.verdict, 'FAIL');
    assert.deepEqual(status.registrationAlert, alert);
    assert.deepEqual(status.topViolation, { line: 0, code: alert.code, detail: alert.detail });
    assert.equal(status.violationCount, 1);
    if (throws) {
      assert.equal(status.error, 'verification failed');
    } else {
      assert.equal(status.receiptId, 'sha256:late');
      assert.equal(status.bedMeshOk, true);
      assert.deepEqual(status.bedMeshCheck, bedMeshCheck);
      assert.ok(status.checkedAt);
      assert.equal(status.timing, 'late');
    }
  }
});

test('serializeTelemetryRow includes audit-compatible hardware counters and exceptions', () => {
  const row = serializeTelemetryRow(
    {
      eventTime: 12.3,
      state: 'complete',
      file: '/gcodes/test.gcode',
      layer: 10,
      totalLayers: 10,
      head: 1,
      activeExtruder: 'extruder',
      printS: 90,
      totalS: 105,
      hwCounters: [{ error_count: 0, retry_count: 0 }, null, null, null],
      exception: {},
    },
    '2026-12-22T00:00:00.000Z'
  );
  assert.equal(row.filename, 'gcodes/test.gcode');
  assert.equal(row.total_duration, 105);
  assert.equal(row.active_extruder, 'extruder');
  assert.deepEqual(row.e0, { error_count: 0, retry_count: 0 });
  assert.equal('e1' in row, false);
});

test('P0-4: CoreXY recovery registration drift replays Run 3 exact coordinates and latches detach 523-*-46', async (t) => {
  // Replay exact Run 3 klippy.log numbers: First pause vs final pause = (-0.400, +8.400) mm
  const startOrigin = computeCoreXYOrigin(-58685, -57725, 44.909375, 300.5);
  const recoveryOrigin = computeCoreXYOrigin(-56125, -60541, 44.909375, 300.5);
  const drift = evaluateRecoveryRegistrationDrift(startOrigin, recoveryOrigin);
  assert.equal(drift.dxMm, -0.4);
  assert.equal(drift.dyMm, 8.4);
  assert.ok(Math.abs(drift.distanceMm - 8.409518) < 1e-4);
  assert.equal(drift.critical, true);

  // Normal Run 2 -> Run 3 homing repeatability (~0.084 mm) passes cleanly
  const normalDrift = evaluateRecoveryRegistrationDrift(
    { x: -100.0, y: -301.81875 },
    { x: -100.057813, y: -301.757812 }
  );
  assert.equal(normalDrift.critical, false);

  assert.equal(isToolheadDetachException({ code: '0002-0523-0001-0046' }), true);
  assert.equal(isToolheadDetachException({ exceptions: [{ id: 523, code: 46 }] }), true);
  assert.equal(isToolheadDetachException({}), false);

  const mr = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/plain' }).end('; layer_height = 0.2\nG28\n');
  });
  await new Promise((resolve) => mr.listen(0, '127.0.0.1', resolve));
  t.after(() => mr.close());

  const sentinel = createSentinel({
    enabled: true,
    demo: false,
    moonrakerBase: `http://127.0.0.1:${mr.address().port}`,
    runEngine: async () => ({
      result: {
        verdict: 'PASS',
        receipt: { receiptId: 'sha256:run3' },
        report: { verdict: 'PASS', totalViolationCount: 0, violations: [] },
        bedMeshCheck: { ok: true, reason: 'inside' },
        headContract: HEADS_MATCH,
      },
    }),
  });
  t.after(() => sentinel.close());

  sentinel.observe({ state: 'standby', file: '', layer: 0, printS: 0 }, {});
  sentinel.observe(
    {
      state: 'printing',
      file: 'PlateB1a.gcode',
      layer: 1,
      printS: 10,
      corexyOrigin: startOrigin,
      exception: {},
    },
    {}
  );
  await sentinel.flush();
  assert.equal(sentinel.status().state, 'pass');

  // Toolhead detach 523-0001-0046 fires -> latches critical alert
  sentinel.observe(
    {
      state: 'paused',
      file: 'PlateB1a.gcode',
      layer: 14,
      printS: 4000,
      corexyOrigin: startOrigin,
      exception: { code: '0002-0523-0001-0046' },
    },
    {}
  );
  assert.equal(sentinel.status().state, 'fail');
  assert.equal(sentinel.status().registrationAlert?.code, 'SENTINEL_RECOVERY_REGISTRATION_DRIFT');
  assert.equal(sentinel.status().registrationAlert?.detachLatched, true);

  // Even after Klipper clears the exception on recovery, the origin drift keeps it CRITICAL!
  sentinel.observe(
    {
      state: 'printing',
      file: 'PlateB1a.gcode',
      layer: 14,
      printS: 4060,
      corexyOrigin: recoveryOrigin,
      exception: {},
    },
    {}
  );
  assert.equal(sentinel.status().state, 'fail');
  assert.equal(sentinel.status().registrationAlert?.reason, 'corexy-origin-drift');
  assert.equal(sentinel.status().registrationAlert?.detachLatched, true);
  assert.equal(sentinel.status().registrationAlert?.dyMm, 8.4);
});

/** A clean PLA part on the third head, which the captured U1 holds a PLA Matte spool on. */
const T2_PLA_PART = [
  '; filament_type = PETG-CF;PETG;PLA;TPU',
  '; nozzle_diameter = 0.6,0.6,0.6,0.6',
  '; layer_height = 0.24',
  'G90', 'M83', 'G28', 'M190 S60', 'T2', 'M109 S215',
  ';LAYER_CHANGE', ';TYPE:Outer wall',
  'G1 Z0.24 F1200', 'G1 X110 Y100 F12000', 'G1 X160 E2.0 F1800',
  '',
].join('\n');

test('real engine: one origin reading never seals VERIFIED, and a second one does', async (t) => {
  const engine = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)) });
  t.after(() => engine.terminate());
  const snapshot = JSON.parse(
    fs.readFileSync(new URL('../../fixtures/u1/u1_hardware_snapshot_real.json', import.meta.url), 'utf8')
  );
  const mesh = { min: [3, 3], max: [267, 267], profileName: 'default' };
  // Printing on layer 0, the layer 1 reading that sets the baseline, layer 2, then complete.
  const steps = [['printing', 0, 1], ['printing', 1, 30], ['printing', 2, 60], ['complete', 2, 90]];

  /** Replay one clean print. Only the readings listed in `withOrigin` report the TMC2240 drivers. */
  async function replay(withOrigin) {
    const sentinel = createSentinel({
      moonrakerBase: 'http://printer.test',
      fetchImpl: async () => new Response(T2_PLA_PART),
      runEngine: (action, payload) => engine.run(action, payload),
    });
    t.after(() => sentinel.close());
    sentinel.observe({ state: 'standby' });
    for (const [index, [state, layer, printS]] of steps.entries()) {
      const status = structuredClone(snapshot.status);
      status.print_stats = {
        state,
        filename: 'part.gcode',
        print_duration: printS,
        total_duration: printS,
        filament_used: layer * 40,
        info: { current_layer: layer, total_layer: 2 },
      };
      status.heater_bed = { temperature: 60, target: 60 };
      Object.assign(status.extruder2, { temperature: 215, target: 215 });
      if (!withOrigin.includes(index)) {
        delete status['tmc2240 stepper_x'];
        delete status['tmc2240 stepper_y'];
      }
      const { sample, payload } = parseStatus({ eventtime: 100 + printS, status });
      assert.equal(Boolean(sample.corexyOrigin), withOrigin.includes(index));
      sentinel.observe(sample, { bedMesh: mesh, bays: payload.bays });
      await sentinel.flush();
    }
    const receipt = sentinel.receipt();
    assert.equal(receipt.status, 200, JSON.stringify(sentinel.status()));
    return receipt.body;
  }

  // One reading at layer 1, one before it, or one of each: nothing was compared with anything.
  for (const withOrigin of [[1], [0], [0, 1]]) {
    const body = await replay(withOrigin);
    assert.deepEqual([body.verdict, body.passed], ['INCOMPLETE', false], `origin on readings ${withOrigin}`);
    // Registration is the only gap, so it alone holds the seal back.
    assert.deepEqual(
      body.checks.filter((c) => !c.passed).map((c) => [c.id, c.status]),
      [['registration_integrity', 'UNCONFIRMED']]
    );
  }
  for (const withOrigin of [[1, 2], [1, 3], [0, 1, 2, 3]]) {
    const body = await replay(withOrigin);
    assert.deepEqual([body.verdict, body.passed], ['VERIFIED', true], `${withOrigin}: ${JSON.stringify(body.findings)}`);
  }
});
