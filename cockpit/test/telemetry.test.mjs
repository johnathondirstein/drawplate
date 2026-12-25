import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { deriveLivePolicyHint } from '../sentinel.mjs';
import { createCockpitServer } from '../server.mjs';
import {
  createSwapTracker,
  feedState,
  liveHeadStates,
  nextPollDelayMs,
  parseStatus,
  slicedHeadRequirements,
  statusQuery,
} from '../u1-telemetry.mjs';

const fixture = JSON.parse(fs.readFileSync(new URL('./fixtures/status-v2.json', import.meta.url), 'utf8'));

async function mockMoonraker(t, handler) {
  const server = http.createServer(handler);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return server.address().port;
}

async function cockpit(t, moonrakerPort, options = {}) {
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort, pollIntervalMs: 60_000, ...options });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections?.();
    return new Promise((resolve) => server.close(() => resolve()));
  });
  return { server, base: `http://127.0.0.1:${server.address().port}` };
}

/** A U1-shaped status that should normalize into the Commit 0 fixture. */
function fixtureStatus() {
  const channel = (state, material, source, color) => ({
    channel_state: state,
    material,
    material_source: source,
    color_hex: color,
  });
  return {
    print_stats: {
      state: 'printing',
      filename: fixture.jobName,
      print_duration: 5120.2,
      total_duration: 5533.4,
      filament_used: 1000,
      info: { current_layer: 61, total_layer: 121 },
    },
    virtual_sdcard: { progress: 0.504, file_size: 4182231, file_position: 1822311 },
    heater_bed: { temperature: 60.0, target: 60 },
    extruder: { temperature: 190.0, target: 190 },
    extruder1: { temperature: 237.0, target: 237 },
    extruder2: { temperature: 25.0, target: 0 },
    extruder3: { temperature: 24.0, target: 0 },
    toolhead: { extruder: 'extruder1' },
    motion_report: { live_extruder_velocity: 2.1 },
    'filament_feed left': {
      extruder0: channel('load_finish', 'PLA', 'rfid', '#2A2D32'),
      extruder1: channel('preload_finish', 'PETG', 'rfid', '0d9488ff'),
    },
    'filament_feed right': {
      extruder2: channel('load_finish', 'PLA', 'rfid', '#E8DFCE'),
      extruder3: channel('load_finish', 'TPU', 'manual', '#7A5CC8'),
    },
    'filament_switch_sensor e0_filament': { filament_detected: true },
    'filament_switch_sensor e1_filament': { filament_detected: false },
    'filament_switch_sensor e2_filament': { filament_detected: true },
    'filament_switch_sensor e3_filament': { filament_detected: true },
    'led cavity_led': { color_data: [[0, 0, 0, 1]] },
    exclude_object: { current_object: 'Bridge', excluded_objects: [] },
    configfile: {
      settings: Object.fromEntries(
        ['extruder', 'extruder1', 'extruder2', 'extruder3'].map((k) => [k, { nozzle_diameter: 0.6 }])
      ),
    },
  };
}

test('live status matches the status/v2 fixture contract and keeps the v1 fields', async (t) => {
  let step = { head: 'extruder', eventtime: 81223.0, velocity: 2 };
  const port = await mockMoonraker(t, (req, res) => {
    const status = fixtureStatus();
    status.toolhead.extruder = step.head;
    status.motion_report.live_extruder_velocity = step.velocity;
    res.end(JSON.stringify({ result: { eventtime: step.eventtime, status } }));
  });
  const { server, base } = await cockpit(t, port);
  await server.pollMoonrakerOnce();
  step = { head: 'extruder1', eventtime: 81224.0, velocity: 0 };
  await server.pollMoonrakerOnce();
  step = { head: 'extruder1', eventtime: 81234.51, velocity: 2 };
  // The stopwatch treats this jump as a poll gap, which the last swap must report.
  await server.pollMoonrakerOnce();
  const body = await (await fetch(`${base}/api/status`)).json();

  assert.deepEqual(
    Object.keys(body).sort(),
    Object.keys(fixture).filter((key) => key !== 'hardwareWhenNotReported').sort()
  );
  for (const key of ['schema', 'mode', 'stale', 'jobName', 'state', 'layer', 'totalLayers', 'progressPct', 'bedTempC', 'bedTargetC', 'activeHead', 'eventTime', 'note']) {
    assert.deepEqual(body[key], fixture[key], key);
  }
  for (const key of ['job', 'light', 'objects', 'corexy', 'dockSummary']) assert.deepEqual(body[key], fixture[key], key);
  // This mock reports no hardware fields; hardware.test.mjs checks their values on a real capture.
  const { rfid, ...headHardware } = fixture.hardwareWhenNotReported;
  assert.deepEqual(body.heads, fixture.heads.map((head) => ({ ...head, ...headHardware })));
  assert.deepEqual(body.bays, fixture.bays.map((bay) => ({ ...bay, rfid, ...headHardware })));
  assert.deepEqual(Object.keys(body.camera).sort(), Object.keys(fixture.camera).sort());
  assert.deepEqual(Object.keys(body.recorder).sort(), Object.keys(fixture.recorder).sort());
  for (const key of Object.keys(fixture.swaps)) assert.ok(key in body.swaps, `swaps.${key}`);
  assert.deepEqual(Object.keys(body.swaps.last).sort(), Object.keys(fixture.swaps.last).sort());
  assert.equal(body.swaps.last.reason, 'poll-gap');
});

test('demo status carries the v2 blocks from the recorded file', async (t) => {
  const server = createCockpitServer({ demo: true });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections?.();
    return new Promise((resolve) => server.close(resolve));
  });
  const body = await (await fetch(`http://127.0.0.1:${server.address().port}/api/status`)).json();
  assert.equal(body.schema, 'drawplate.status/v2');
  assert.equal(body.mode, 'RECORDED_DEMO');
  assert.equal(body.bays.length, 4);
  assert.equal(body.swaps.medianS, null, 'no invented swap timing in the demo');
  assert.equal(body.camera.state, 'unsupported');
  assert.deepEqual(body.light, { on: true });
  assert.equal(body.recorder.state, 'idle');
});

test('channel states normalize, and preload_finish is not loaded', () => {
  const cases = {
    load_finish: 'loaded',
    preload_finish: 'preloaded',
    loading: 'moving',
    preloading: 'moving',
    unloading: 'moving',
    auto_feeding: 'moving',
    load_start: 'moving',
    load_heating: 'moving',
    load_feeding: 'moving',
    preload_prepare: 'moving',
    unload_start: 'moving',
    unload_finish: 'empty',
    empty: 'empty',
    load_fail: 'error',
    feed_error: 'error',
    something_new: 'unknown',
  };
  for (const [input, expected] of Object.entries(cases)) assert.equal(feedState(input), expected, input);
  assert.equal(feedState(undefined), 'unknown');
});

test('missing or odd objects become null instead of throwing', () => {
  for (const status of [
    { print_stats: { state: 'standby' } },
    {
      print_stats: { state: 'standby', info: null },
      toolhead: null,
      extruder: 7,
      'filament_feed left': 'nope',
      'led cavity_led': {},
      exclude_object: [],
      configfile: { settings: null },
    },
  ]) {
    const { payload, sample } = parseStatus({ status });
    assert.equal(payload.job, null);
    assert.equal(payload.bedTempC, null);
    assert.equal(payload.eventTime, null);
    assert.equal(payload.objects, null);
    assert.deepEqual(payload.light, { on: null });
    assert.equal(sample.head, null);
    // No tool was reported, so none is named.
    assert.equal(payload.activeHead, null);
    assert.equal(payload.bays.length, 4);
    for (const bay of payload.bays) {
      assert.deepEqual(
        [bay.filamentDetected, bay.channelState, bay.feed, bay.material, bay.colorHex, bay.nozzleMm, bay.nozzleSource],
        [null, null, 'unknown', null, null, null, 'unknown']
      );
    }
  }
});

test('a frozen or replayed printer reading never becomes fresh again on another HTTP success', async (t) => {
  let shift = 0;
  const now = performance.now.bind(performance);
  t.mock.method(performance, 'now', () => now() + shift);
  const raw = JSON.parse(fs.readFileSync(new URL('./fixtures/u1/live-status.json', import.meta.url)));
  const original = raw.result.eventtime;
  const port = await mockMoonraker(t, (req, res) => {
    assert.equal(req.method, 'GET');
    res.end(JSON.stringify(raw));
  });
  const { server, base } = await cockpit(t, port, { orca: false, sentinel: false });
  const get = async (route) => (await fetch(base + route)).json();
  const read = async () => {
    await server.pollMoonrakerOnce();
    return get('/api/status');
  };
  const first = await read();
  assert.equal(first.stale, false);
  await sleep(10);
  assert.equal((await read()).observedAtIso, first.observedAtIso);
  shift = 5001;
  for (const route of ['/api/status', '/v1/link', '/api/u1/topography', '/api/u1/hardware-health'])
    assert.equal((await get(route)).stale, true, route);
  assert.equal((await read()).connectionIssue, 'stale_reading');
  raw.result.eventtime = 1;
  raw.result.status.print_stats.filename = 'replacement.gcode';
  raw.result.status['filament_motion_sensor e3_filament'].filament_detected = false;
  const changed = await read();
  assert.equal(changed.stale, true, 'a backwards jump needs a second reading');
  assert.equal(changed.jobName, 'replacement.gcode');
  assert.equal(changed.bays[3].filamentDetected, false);
  raw.result.eventtime = original;
  raw.result.status.print_stats.filename = 'earlier.gcode';
  assert.equal((await read()).stale, true, 'old reply after reset');
  assert.equal((await get('/v1/link')).jobName, 'replacement.gcode');
  raw.result.eventtime = 2;
  assert.equal((await read()).stale, false, 'the clock is moving again');
  raw.result.eventtime = original;
  assert.equal((await read()).stale, true, 'an earlier clock cannot replace the new one');
  raw.result.eventtime = 3;
  assert.equal((await read()).stale, false);
  raw.result.status['filament_motion_sensor e3_filament'].filament_detected = true;
  assert.equal((await read()).stale, true, 'contradictory readings on one tick');
  assert.equal((await read()).stale, true, 'repetition is not new evidence');
  raw.result.eventtime = 4;
  assert.equal((await read()).stale, false);
});

test('access denied differs from a lost connection, and unknown layers stay unknown on both routes', async (t) => {
  let code = 401;
  let time = 0;
  const info = { total_layer: 100 };
  const port = await mockMoonraker(t, (req, res) => {
    if (code !== 200) return res.writeHead(code).end();
    const status = { print_stats: { state: 'printing', info } };
    res.end(JSON.stringify({ result: { status, eventtime: ++time } }));
  });
  const { server, base } = await cockpit(t, port, { orca: false, sentinel: false });
  const get = async (route) => (await fetch(base + route)).json();
  for (code of [401, 403, 503, 200]) {
    await server.pollMoonrakerOnce();
    for (const route of ['/api/status', '/v1/link']) {
      const body = await get(route);
      assert.equal(body.connectionIssue, code === 401 || code === 403 ? 'access_denied' : undefined);
      assert.equal(body.stale, code !== 200);
    }
  }
  for (const layer of [undefined, -4, 103, 3.5, 0, 100]) {
    info.current_layer = layer;
    await server.pollMoonrakerOnce();
    for (const route of ['/api/status', '/v1/link']) {
      const body = await get(route);
      assert.equal(body.layer, [0, 100].includes(layer) ? layer : null);
    }
  }
});

test('the status query asks for configfile only on request and only reads objects', () => {
  const query = statusQuery();
  assert.ok(query.includes('filament_feed%20left&filament_feed%20right'));
  assert.ok(query.includes('filament_motion_sensor%20e3_filament'));
  assert.ok(query.includes('filament_detect'));
  assert.ok(query.includes('motion_report'));
  assert.ok(!query.includes('configfile'));
  assert.ok(statusQuery({ includeConfig: true }).endsWith('&configfile=settings'));
});

/** Drive a tracker with 4 Hz samples on a synthetic Klipper clock. */
function simulator(tracker) {
  let now = 1000;
  let used = 0;
  const base = { state: 'printing', file: 'a.gcode', layer: 1, totalLayers: 10, head: 1, extruding: true };
  return {
    run(seconds, overrides = {}) {
      Object.assign(base, overrides);
      const started = [];
      for (let i = 0; i < Math.round(seconds * 4); i += 1) {
        now += 0.25;
        if (base.extruding) used += 1;
        const { swapStarted } = tracker.update({
          ...base,
          eventTime: now,
          printS: now,
          filamentUsed: used,
          extruderVelocity: base.velocity === null ? null : base.extruding ? 2 : 0,
        });
        if (swapStarted) started.push(swapStarted);
      }
      return started;
    },
    jump(seconds) {
      now += seconds;
    },
  };
}

function swapTo(sim, head, seconds) {
  const started = sim.run(seconds - 0.25, { head, extruding: false });
  sim.run(2, { extruding: true });
  return started;
}

test('swap durations need an advancing printer clock, including between the two active heads', () => {
  for (const times of [
    [null, null, null, null, null],
    [50, 50.25, null, 50.75, 51],
    [50, 50.25, 50.25, 50.75, 51],
    [50, 50.25, 50.5, 50.75, 51],
  ]) {
    const tracker = createSwapTracker();
    times.forEach((eventtime, i) => {
      const status = {
        print_stats: { state: 'printing', filename: 'test.gcode', info: { current_layer: 1, total_layer: 2 } },
        toolhead: { extruder: i < 2 ? 'extruder' : 'extruder1' },
        motion_report: { live_extruder_velocity: i === 0 || i === 4 ? 2 : 0 },
      };
      tracker.update(parseStatus({ eventtime, status }).sample);
    });
    const { count, timed, medianS, last } = tracker.summary();
    const valid = times[2] === 50.5;
    assert.equal(count, 1);
    assert.equal(timed, valid ? 1 : 0);
    assert.equal(medianS, valid ? 1 : null);
    assert.equal(last.clean, valid);
    assert.equal(last.activeToActiveS, valid ? 1 : null);
  }
});

test('disabled filament sensors provide no evidence, even above a full feeder', () => {
  const raw = JSON.parse(fs.readFileSync(new URL('./fixtures/u1/live-status.json', import.meta.url)));
  for (const enabled of [false, 0, 'false', null]) {
    const s = raw.result.status;
    for (const i of [0, 3]) s[`filament_motion_sensor e${i}_filament`].enabled = enabled;
    const { bays } = parseStatus(raw.result).payload;
    for (const i of [0, 3]) {
      const bay = bays[i];
      assert.deepEqual([bay.feed, bay.filamentDetected, bay.filamentDetectedSource], ['unknown', null, 'unknown']);
      assert.equal(liveHeadStates(bays)[i].filamentDetected, null);
    }
  }
});

test('swap stopwatch: median and range exclude pauses and poll gaps', () => {
  const tracker = createSwapTracker();
  const sim = simulator(tracker);
  sim.run(3);
  assert.deepEqual(swapTo(sim, 2, 10), [{ from: 1, to: 2 }]);
  swapTo(sim, 1, 14);
  swapTo(sim, 2, 11);

  // Paused in the middle of a swap: counted, not timed.
  sim.run(1, { head: 3, extruding: false });
  sim.run(40, { state: 'paused' });
  sim.run(1, { state: 'printing' });
  sim.run(1, { extruding: true });
  assert.equal(tracker.summary().last.reason, 'pause');
  assert.equal(tracker.summary().last.clean, false);

  // A hole in the polling hides when things happened.
  sim.run(1, { head: 4, extruding: false });
  sim.jump(5);
  sim.run(1, { extruding: true });
  assert.equal(tracker.summary().last.reason, 'poll-gap');

  const summary = tracker.summary();
  assert.equal(summary.count, 5);
  assert.equal(summary.timed, 3);
  assert.equal(summary.medianS, 11);
  assert.equal(summary.minS, 10);
  assert.equal(summary.maxS, 14);
  assert.equal(summary.plusMinusS, 0.5, 'two 250 ms poll gaps');
  assert.equal(summary.events.length, 5);
  assert.ok(summary.events.every((e) => e.dockToDockS === null && !('errorS' in e)));
});

test('S-21: a head change that spans a poll gap is counted and never given a time', () => {
  // The gap falls after the old head stops and before the change is seen, then during the change.
  for (const before of [true, false]) {
    const tracker = createSwapTracker();
    const sim = simulator(tracker);
    sim.run(3);
    sim.run(1, { extruding: false });
    if (before) sim.jump(30);
    sim.run(1, { head: 2 });
    if (!before) sim.jump(30);
    sim.run(1, { extruding: true });
    const { count, timed, medianS, last } = tracker.summary();
    assert.deepEqual([count, timed, medianS], [1, 0, null]);
    assert.deepEqual([last.activeToActiveS, last.reason, last.clean], [null, 'poll-gap', false]);
  }
});

test('swap stopwatch works from filament_used when velocity is absent', () => {
  const tracker = createSwapTracker();
  const sim = simulator(tracker);
  sim.run(3, { velocity: null });
  swapTo(sim, 2, 8);
  assert.equal(tracker.summary().medianS, 8);

  // A rise seen in the same sample as the head change may be the old head's, so it waits.
  sim.run(1, { head: 3, extruding: true });
  assert.equal(tracker.summary().count, 2);
  assert.equal(tracker.summary().last.activeToActiveS, 0.5);
});

test('swaps before layer 1 are ignored, errors are flagged, and a new job resets', () => {
  const tracker = createSwapTracker();
  const sim = simulator(tracker);
  sim.run(1, { layer: 0 });
  swapTo(sim, 2, 4);
  assert.equal(tracker.summary().count, 0, 'start-gcode priming is not a swap');
  sim.run(1, { layer: 1 });
  sim.run(1, { head: 3, extruding: false });
  assert.equal(tracker.swapPending(), true);
  sim.run(0.5, { state: 'error' });
  assert.equal(tracker.swapPending(), false);
  assert.deepEqual([tracker.summary().count, tracker.summary().last.reason], [1, 'error']);
  assert.equal(tracker.summary().medianS, null);
  sim.run(1, { state: 'standby' });
  sim.run(1, { state: 'printing', file: 'b.gcode', extruding: true, head: 3 });
  assert.equal(tracker.summary().count, 0);
});

test('adaptive poll cadence', () => {
  assert.equal(nextPollDelayMs({ swapPending: true, state: 'printing' }), 250);
  for (const busy of [{ state: 'printing' }, { state: 'paused' }, { feedMoving: true }, { watched: true }]) {
    assert.equal(nextPollDelayMs(busy), 1000);
  }
  assert.equal(nextPollDelayMs({ state: 'standby' }), 4000);
  assert.deepEqual(
    [1, 2, 3, 4, 5, 50].map((failures) => nextPollDelayMs({ failures, swapPending: true })),
    [2000, 4000, 8000, 16_000, 30_000, 30_000]
  );
});

test('a 1 Hz poll against a 3 s printer never has two requests in flight', async (t) => {
  let inFlight = 0;
  let peak = 0;
  let total = 0;
  const port = await mockMoonraker(t, (req, res) => {
    total += 1;
    peak = Math.max(peak, (inFlight += 1));
    const timer = setTimeout(() => {
      inFlight -= 1;
      res.end(JSON.stringify({ result: { status: { print_stats: { state: 'printing' } } } }));
    }, 3000);
    t.after(() => clearTimeout(timer));
  });
  const { server } = await cockpit(t, port, { pollIntervalMs: 1000 });
  await Promise.all([server.pollMoonrakerOnce(), server.pollMoonrakerOnce(), server.pollMoonrakerOnce()]);
  assert.equal(total, 1, 'concurrent callers share one request');
  await sleep(4500);
  assert.equal(peak, 1);
  assert.equal(total, 2, 'the next poll is scheduled after the previous one finishes');
});

test('job sha256 is read only when the printer is not busy, by GET, without redirects', async (t) => {
  const file = Buffer.from('G28\n'.repeat(5000));
  const requests = [];
  let state = 'printing';
  let mode = 'ok';
  const port = await mockMoonraker(t, (req, res) => {
    requests.push(`${req.method} ${req.url.split('?')[0]}`);
    if (req.url.startsWith('/printer/objects/query')) {
      res.end(JSON.stringify({ result: { status: { print_stats: { state, filename: 'sub dir/part #1.gcode' } } } }));
    } else if (mode === 'redirect') {
      res.writeHead(302, { Location: '/elsewhere' }).end();
    } else if (mode === 'slow') {
      res.write(file);
      state = 'printing';
    } else {
      res.end(file);
    }
  });
  const { server, base } = await cockpit(t, port);
  const get = () => fetch(`${base}/api/job/sha256`);

  assert.equal((await get()).status, 409);
  assert.ok(!requests.some((r) => r.includes('/server/files')), 'nothing is downloaded mid-print');

  state = 'complete';
  const ok = await get();
  assert.equal(ok.status, 200);
  const body = await ok.json();
  assert.equal(body.sha256, createHash('sha256').update(file).digest('hex'));
  assert.equal(body.sizeBytes, file.length);
  assert.equal(body.file, 'part #1.gcode');
  assert.equal(requests.at(-1), 'GET /server/files/gcodes/sub%20dir/part%20%231.gcode');

  mode = 'redirect';
  assert.equal((await get()).status, 502);
  assert.ok(!requests.includes('GET /elsewhere'));

  // A print that starts during the download aborts it.
  mode = 'slow';
  const pending = get();
  await sleep(150);
  await server.pollMoonrakerOnce();
  assert.equal((await pending).status, 409);
  assert.ok(requests.every((r) => r.startsWith('GET ')));
});

test('real captured Snapmaker U1 wire schema parses RFID, filament_motion_sensor, direct-feed TPU, and extruder nozzles', () => {
  const raw = JSON.parse(
    fs.readFileSync(new URL('./fixtures/u1/live-status.json', import.meta.url), 'utf8')
  );
  const { payload } = parseStatus(raw.result);
  assert.equal(payload.bays.length, 4);
  assert.deepEqual(
    payload.bays.map((b) => ({
      head: b.head,
      feed: b.feed,
      material: b.material,
      materialSource: b.materialSource,
      colorHex: b.colorHex,
      nozzleMm: b.nozzleMm,
      filamentDetected: b.filamentDetected,
    })),
    [
      { head: 1, feed: 'loaded', material: 'PETG-CF', materialSource: 'rfid', colorHex: '#606068', nozzleMm: 0.6, filamentDetected: true },
      { head: 2, feed: 'loaded', material: 'PETG HF', materialSource: 'rfid', colorHex: '#FB7E1B', nozzleMm: 0.6, filamentDetected: true },
      { head: 3, feed: 'loaded', material: 'PLA Matte', materialSource: 'rfid', colorHex: '#FFFFFF', nozzleMm: 0.6, filamentDetected: true },
      { head: 4, feed: 'loaded', material: 'TPU 95A HF', materialSource: 'rfid', colorHex: '#000000', nozzleMm: 0.6, filamentDetected: true },
    ]
  );
  assert.equal(payload.light.on, true);
});

test('direct feed uses an empty channel’s retained tag only when the task confirms it', () => {
  const { result } = JSON.parse(
    fs.readFileSync(new URL('./fixtures/u1/live-status.json', import.meta.url), 'utf8')
  );
  const captured = parseStatus(result).payload.bays[3];
  assert.equal(captured.rfid.ghostRfid, true);
  assert.equal(captured.material, 'TPU 95A HF');
  for (const task of ['TPU', '']) {
    const wire = structuredClone(result);
    Object.assign(wire.status.filament_detect.info[3], { MAIN_TYPE: 'PLA', SUB_TYPE: 'Matte' });
    wire.status.print_task_config.filament_type[3] = task;
    const { bays } = parseStatus(wire).payload;
    const head = bays[3];
    assert.equal(head.feed, 'loaded', 'the head sensor still detects physical filament');
    assert.equal(head.rfid.ghostRfid, true);
    assert.deepEqual([head.material, head.materialSource, head.colorHex], [null, 'unknown', null]);
    assert.equal(deriveLivePolicyHint(bays).polymers, undefined);
    const live = liveHeadStates(bays)[3];
    assert.equal(live.material, null);
    assert.equal(live.rfidPresent, false);
    assert.equal(live.rfidHotendMaxC, null);
  }
});

test('a lone first-layer scalar never outweighs what the one printing head was measured at', async (t) => {
  const engine = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)) });
  t.after(() => engine.terminate());
  const { status } = JSON.parse(
    fs.readFileSync(new URL('../../fixtures/u1/u1_hardware_snapshot_real.json', import.meta.url), 'utf8')
  );
  const { bays } = parseStatus({ status: { ...status, print_stats: { state: 'standby' } } }).payload;
  assert.equal(bays[2].rfid.hotendMaxC, 230, 'the captured PLA Matte tag');

  // One head prints: T2 PLA. The scalar 255 in the header belongs to some other filament.
  const verify = async (tempC) =>
    (await engine.run('verify-live', {
      bytes: Buffer.from(
        [
          '; filament_type = PETG-CF;PETG;PLA;TPU',
          '; nozzle_diameter = 0.6,0.6,0.6,0.6',
          '; nozzle_temperature_initial_layer = 255',
          '; layer_height = 0.24',
          'G90', 'M83', 'G28', 'M190 S60', 'T2', `M109 S${tempC}`,
          ';LAYER_CHANGE', ';TYPE:Outer wall',
          'G1 Z0.24 F1200', 'G1 X110 Y100 F12000', 'G1 X160 E2.0 F1800',
          '',
        ].join('\n')
      ),
      ...deriveLivePolicyHint(bays),
      bedMesh: { min: [3, 3], max: [267, 267], profileName: 'default' },
      liveHeads: liveHeadStates(bays),
    })).result;

  const good = await verify(215);
  assert.deepEqual([good.staticVerdict, good.verdict], ['PASS', 'PASS'], JSON.stringify(good.headContract));
  // The tag still binds what the toolpaths really do.
  const hot = await verify(235);
  assert.equal(hot.verdict, 'FAIL');
  assert.ok(hot.headContract.findings.some((f) => f.code === 'RFID_TEMP_EXCEEDS_SPOOL_TAG'));
});

test('a first-layer value listed per head is still asked of that head', () => {
  const head = { used: true, minDepositionTempC: 215, maxDepositionTempC: 215 };
  const need = (value, measured = head) =>
    slicedHeadRequirements(
      `; filament_type = PETG;PETG;PLA;TPU\n; nozzle_temperature_initial_layer = ${value}\n`,
      { heads: [{}, {}, measured, {}] }
    )[2].firstLayerTempC;
  assert.equal(need('245,245,225,230'), 225);
  assert.equal(need('255'), null);
  // With nothing measured, the lone value is all there is to go by.
  assert.equal(need('255', { used: true }), 255);
});

test('sleep cannot revive old spools or turn a reply delayed across wake into a new reading', async (t) => {
  const realNow = Date.now;
  let wallShift = 0;
  let suspended = false;
  t.mock.method(Date, 'now', () => realNow() + wallShift);
  const raw = JSON.parse(fs.readFileSync(new URL('./fixtures/u1/live-status.json', import.meta.url)));
  const port = await mockMoonraker(t, (req, res) => {
    assert.equal(req.method, 'GET');
    if (suspended) wallShift += 60_000;
    res.end(JSON.stringify(raw));
  });
  const { server, base } = await cockpit(t, port, { orca: false, sentinel: false });
  const link = async () => (await fetch(base + '/v1/link')).json();
  await server.pollMoonrakerOnce();
  assert.equal((await link()).stale, false);
  wallShift = 60_000;
  const old = await link();
  assert.equal(old.stale, true, 'wall clock moved while elapsed timer stayed still');
  assert.ok(old.readingAgeMs >= wallShift);
  wallShift = 0;
  assert.equal((await link()).stale, true, 'a correction to the wall clock cannot renew a sample');
  raw.result.eventtime++;
  await server.pollMoonrakerOnce();
  assert.equal((await link()).stale, false);
  suspended = true;
  raw.result.eventtime++;
  await server.pollMoonrakerOnce();
  assert.equal((await link()).stale, true, 'do not accept a query that took a minute');
  suspended = false;
  raw.result.eventtime++;
  await server.pollMoonrakerOnce();
  assert.equal((await link()).stale, false);
});
