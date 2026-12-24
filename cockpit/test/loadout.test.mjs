// P0-06 direct-feed and nozzle evidence, and P0-05 policy precedence and plate scope in the worker.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { createCockpitServer } from '../server.mjs';
import { deriveLivePolicyHint } from '../sentinel.mjs';
import { headContractVerdict, liveHeadStates, parseBays, parseStatus } from '../u1-telemetry.mjs';
import { zipOf } from './orca-fixture.mjs';

const HEADS = ['extruder', 'extruder1', 'extruder2', 'extruder3'];
const SIZES = { settings: Object.fromEntries(HEADS.map((k) => [k, { nozzle_diameter: 0.6 }])) };

test('P0-06: a direct-fed head is loaded only when the sensor at the toolhead says so', () => {
  const readings = [true, false, undefined];
  for (let bay = 0; bay < 4; bay += 1) {
    const side = bay < 2 ? 'filament_feed left' : 'filament_feed right';
    for (const direct of [true, false]) {
      for (const atHead of readings) {
        for (const atFeeder of readings) {
          const status = {
            [side]: { [HEADS[bay]]: { channel_state: 'load_finish', disable_auto: direct, filament_detected: atFeeder } },
            [`filament_motion_sensor e${bay}_filament`]: { filament_detected: atHead },
          };
          const read = parseBays(status)[bay];
          const expected = atHead ?? (direct ? null : atFeeder ?? null);
          const source = atHead !== undefined ? 'head_sensor' : !direct && atFeeder !== undefined ? 'feeder_sensor' : 'unknown';
          const label = `bay ${bay + 1} direct=${direct} head=${atHead} feeder=${atFeeder}`;
          assert.equal(read.filamentDetected, expected, label);
          assert.equal(read.filamentDetectedSource, source, label);
          assert.equal(read.feed, atHead === true ? 'loaded' : 'unknown', label);
          assert.equal(liveHeadStates([read])[0].filamentDetected, atHead ?? null, label);
        }
      }
    }
  }
});

test('P0-06: a size kept from an earlier reply is shown but never confirms a head', () => {
  const nozzles = [0.6, 0.6, 0.6, 0.6];
  const fresh = parseBays({}, nozzles);
  const stale = parseBays({}, nozzles, { staleConfig: true });
  assert.deepEqual([fresh[0].nozzleSource, stale[0].nozzleSource, stale[0].nozzleMm], ['printer-config', 'stale-cache', 0.6]);
  assert.equal(liveHeadStates(stale)[0].nozzleMm, null);
  assert.equal(deriveLivePolicyHint(stale).nozzleMm, undefined);
  assert.equal(parseBays({})[0].nozzleSource, 'unknown');
  const answered = parseStatus({ status: { print_stats: { state: 'standby' }, configfile: SIZES } }, { nozzles, staleConfig: true });
  assert.equal(answered.payload.bays[0].nozzleSource, 'printer-config');
});

/** A printer whose replies carry the settings block only while `state.config` is on. */
async function mockPrinter(t) {
  const state = { config: true, fail: false };
  const printer = http.createServer((req, res) => {
    if (state.fail) return res.writeHead(503).end();
    const status = { print_stats: { state: 'standby' } };
    if (state.config && req.url.includes('configfile')) status.configfile = SIZES;
    res.end(JSON.stringify({ result: { status } }));
  });
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => printer.close());
  return { state, port: printer.address().port };
}

test('P0-06: a failed read or a reconnect drops the cached nozzle sizes until the printer repeats them', async (t) => {
  const printer = await mockPrinter(t);
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort: printer.port, pollIntervalMs: 60_000, orca: false });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const base = `http://127.0.0.1:${server.address().port}`;
  const sources = async () => [...new Set((await (await fetch(`${base}/v1/link`)).json()).bays.map((b) => b.nozzleSource))];
  const link = (u1Connected) =>
    fetch(`${base}/v1/link`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ u1Connected }),
    });
  const settle = async () => {
    await new Promise((resolve) => setTimeout(resolve, 50));
    await server.pollMoonrakerOnce();
  };

  await settle();
  assert.deepEqual(await sources(), ['printer-config']);

  printer.state.fail = true;
  await server.pollMoonrakerOnce();
  assert.deepEqual(await sources(), ['stale-cache']);
  printer.state.fail = false;
  printer.state.config = false;
  await server.pollMoonrakerOnce();
  assert.deepEqual(await sources(), ['unknown']);

  printer.state.config = true;
  await link(false);
  await link(true);
  await settle();
  assert.deepEqual(await sources(), ['printer-config']);
  printer.state.config = false;
  await link(false);
  assert.deepEqual(await sources(), ['stale-cache']);
  await link(true);
  await settle();
  assert.deepEqual(await sources(), ['unknown']);
});

test('P1-09: the retry route is same-origin only and answers why there is nothing to retry', async (t) => {
  const printer = await mockPrinter(t);
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort: printer.port, pollIntervalMs: 60_000 });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const url = `http://127.0.0.1:${server.address().port}/v1/sentinel/retry`;
  const post = (headers) => fetch(url, { method: 'POST', headers, body: '{}' });
  await server.pollMoonrakerOnce();
  assert.equal((await post({ 'Content-Type': 'application/json', Origin: 'https://evil.example' })).status, 403);
  assert.equal((await post({ 'Content-Type': 'text/plain' })).status, 415);
  const res = await post({ 'Content-Type': 'application/json' });
  assert.deepEqual([res.status, (await res.json()).code], [409, 'NO_ACTIVE_JOB']);
});

// ---- The worker ------------------------------------------------------------------------------------

function engine(t) {
  const runner = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)) });
  t.after(() => runner.terminate());
  return async (action, payload) => (await runner.run(action, payload)).result;
}

// The fixture is an excerpt, so it is made to declare the 2 layers it holds and not read as cut off.
const PART = fs
  .readFileSync(new URL('../../fixtures/gcode/pla-06.gcode', import.meta.url), 'utf8')
  .replace('; total layer number: 20\n', '; total layer number: 2\n')
  .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ');
const PLA = Buffer.from(`; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${PART}`);
const MESH = { min: [3, 3], max: [267, 267], profileName: 'default' };
const bay = (nozzleMm, material = 'PLA') => ({
  head: 0,
  material,
  nozzleMm,
  nozzleSource: nozzleMm === null ? 'unknown' : 'printer-config',
  feed: material ? 'loaded' : 'empty',
  filamentDetected: material ? true : false,
});
const four = (...bays) => bays.map((b, i) => ({ ...b, head: i + 1 }));

test('a live policy cannot substitute its own nozzles or spools for file evidence on any head', async (t) => {
  const run = engine(t);
  const pla = Array(4).fill('PLA');
  const uniform = four(...pla.map(() => bay(0.6)));
  const live = { liveHeads: liveHeadStates(uniform), ...deriveLivePolicyHint(uniform), bedMesh: MESH };
  for (let i = 0; i < 4; i++) {
    const part = PART.replaceAll('T0', `T${i}`);
    const archive = (size, material) => zipOf({
      'Metadata/project_settings.config': JSON.stringify({
        printer_model: 'Snapmaker U1', nozzle_diameter: [size], filament_type: Array(4).fill(material),
      }),
      'Metadata/plate_1.gcode': part,
    });
    for (const [size, material, held] of [['0.6', 'PLA', null], ['0.4', 'PLA', 'printerNozzle'], ['0.6', 'PETG', 'filamentMapping']]) {
      const bytes = archive(size, material);
      const raw = Buffer.from(`; nozzle_diameter = ${Array(4).fill(size).join(',')}\n; filament_type = ${Array(4).fill(material).join(';')}\n${part}`);
      const paired = await run('verify-live', { ...live, bytes });
      const unpacked = await run('verify-live', { ...live, bytes: raw });
      assert.deepEqual([paired.verdict, unpacked.verdict], Array(2).fill(held ? 'FAIL' : 'PASS'));
      const sliced = await run('verify-slice', { ...live, bytes, inferredMaterials: 'live' });
      assert.equal(sliced.verdict, held ? 'INCOMPLETE' : 'PASS');
      assert.equal(!!sliced.output3mf, !held);
      assert.deepEqual(sliced.setupIssues.map((issue) => [issue.head, issue.id]), held ? [[i + 1, held]] : []);
      assert.deepEqual(sliced.receipt, paired.receipt);
      assert.equal(sliced.receipt.claim.verdict, sliced.report.verdict);
    }
  }
});

test('a partial header keeps its position and a quoted preset does not advance a head', async (t) => {
  const run = engine(t);
  const liveHeads = liveHeadStates(four(bay(0.4), bay(0.6), bay(0.6), bay(0.4)));
  const archive = (tool) => zipOf({
    'Metadata/project_settings.config': JSON.stringify({
      printer_model: 'Snapmaker U1', nozzle_diameter: ['0.6'], filament_type: Array(4).fill('PETG'),
    }),
    'Metadata/plate_1.gcode': [
      'G90 ; nozzle_diameter = 0.4', '; FiLaMent_SeTTings_Id : "Generic PETG, clear; blue";PLA;PLA;PLA',
      '; Nozzle_Diameter = 0.6,,0.6,0.6', PART.replaceAll('T0', `T${tool}`),
    ].join('\n'),
  });
  const verify = (tool) => run('verify-live', { bytes: archive(tool), bedMesh: MESH, liveHeads, nozzleMm: 0.6 });
  const blank = await verify(1);
  assert.notEqual(blank.verdict, 'PASS');
  assert.ok(blank.headContract.findings.some((f) => f.code === 'MISSING_FILE_NOZZLE' && f.head === 2));
  const third = await verify(2);
  assert.equal(headContractVerdict(third.headContract), 'PASS', JSON.stringify(third.headContract));
  const fourth = await verify(3);
  assert.ok(fourth.headContract.findings.some((f) => f.code === 'NOZZLE_DIAMETER_MISMATCH' && f.head === 4));
});

test('a feeder alone never clears the print, even after the channel has finished loading', async (t) => {
  const run = engine(t);
  for (const detected of [true, false, undefined]) {
    const bays = parseBays({
      'filament_feed left': { extruder0: { channel_state: 'load_finish', filament_detected: true, material: 'PLA' } },
      'filament_motion_sensor e0_filament': { enabled: true, filament_detected: detected },
    }, Array(4).fill(0.6));
    const result = await run('verify-live', { bytes: PLA, liveHeads: liveHeadStates(bays), bedMesh: MESH });
    assert.equal(result.staticVerdict, 'PASS');
    if (detected === true) assert.equal(result.verdict, 'PASS');
    else {
      assert.notEqual(result.verdict, 'PASS');
      assert.ok(result.headContract.findings.some((f) => f.code === 'FILAMENT_NOT_LOADED' && f.head === 1));
    }
  }
});

test('P0-06: a required head with no known nozzle is INCOMPLETE and named, whatever the spares report', async (t) => {
  const run = engine(t);
  const verify = (bays) =>
    run('verify-live', { bytes: PLA, ...deriveLivePolicyHint(bays), bedMesh: MESH, liveHeads: liveHeadStates(bays) });

  const spares = [
    [bay(0.6), bay(0.6), bay(0.6)],
    [bay(null, null), bay(null, null), bay(null, null)],
    [bay(0.4, null), bay(null), bay(0.6, null)],
  ];
  for (const rest of spares) {
    const good = await verify(four(bay(0.6), ...rest));
    assert.equal(good.verdict, 'PASS', JSON.stringify(good.headContract));
    const unknown = await verify(four(bay(null), ...rest));
    assert.equal(unknown.verdict, 'INCOMPLETE');
    const finding = unknown.headContract.findings.find((f) => f.code === 'MISSING_LIVE_NOZZLE');
    assert.equal(finding.head, 1);
    assert.match(finding.detail, /head 1\b.*0\.6 mm/i);
    assert.match(unknown.headContractNote, /head 1\b/i);
    const wrong = await verify(four(bay(0.4), ...rest));
    assert.equal(wrong.verdict, 'FAIL');
    assert.match(wrong.headContract.findings.find((f) => f.code === 'NOZZLE_DIAMETER_MISMATCH').detail, /Head 1 .*0\.4 mm.*0\.6 mm/);
  }
  // A size the printer has not reported is unknown even when another engine calls it an error.
  const contract = { findings: [{ severity: 'error', code: 'MISSING_LIVE_NOZZLE' }], assignmentSolver: { currentIdentityValid: false } };
  assert.equal(headContractVerdict(contract), 'INCOMPLETE');
  contract.findings.push({ severity: 'error', code: 'FILAMENT_NOT_LOADED' });
  assert.equal(headContractVerdict(contract), 'FAIL');
});

test('P0-06: materials without a nozzle size take the file header, or say which sizes it names', async (t) => {
  const run = engine(t);
  const polymers = ['PLA', 'PLA', 'PLA', 'PLA'];
  const named = await run('verify', { bytes: PLA, polymers });
  assert.equal(named.report.verdict, 'PASS');
  await assert.rejects(
    run('verify', { bytes: Buffer.from('; nozzle_diameter = 0.4,0.6,0.4,0.4\nG28\n'), polymers }),
    /Head 1 0\.4 mm, Head 2 0\.6 mm/
  );
  await assert.rejects(run('verify', { bytes: Buffer.from('G28\n'), polymers }), /Heads 1 to 4/);
});

test('P0-05: the plate header outranks the archive for the nozzle, and a partial check says so', async (t) => {
  const run = engine(t);
  const archive = (plates, nozzle) =>
    zipOf({
      'Metadata/project_settings.config': JSON.stringify({
        printer_model: 'Snapmaker U1',
        nozzle_diameter: Array(4).fill(nozzle),
        filament_type: ['PLA', 'PLA', 'PLA', 'PLA'],
      }),
      ...Object.fromEntries(Array.from({ length: plates }, (_, i) => [`Metadata/plate_${i + 1}.gcode`, gcode])),
    });
  const gcode = `; nozzle_diameter = 0.4,0.4,0.4,0.4\n${PART}`;
  const one = await run('verify', { bytes: archive(1, '0.6') });
  assert.deepEqual(one.report.headNozzleMm, [0.4, 0.4, 0.4, 0.4]);
  assert.deepEqual([one.plateIndex, one.plateCount, one.checkedScope, one.plateScope], [1, 1, 'all_plates', undefined]);
  const several = await run('verify', { bytes: archive(2, '0.6'), plate: 2 });
  assert.deepEqual([several.plateIndex, several.plateCount, several.checkedScope, several.plateScope], [2, 2, 'single_plate', 'partial']);
  const sliced = await run('verify-slice', { bytes: archive(2, '0.6') });
  assert.deepEqual([sliced.plateCount, sliced.checkedScope], [2, 'all_plates']);
});
