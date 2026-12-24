import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { test } from 'node:test';
import {
  cameraDisplayMode,
  canCaptureCamera,
  displayedFeed,
  evaluatePreflight,
  fileColorsFrom,
  FRESH_MS,
  spoolKey,
  stillConfirmed,
} from '../src/lib/preflight.ts';
import { parseStatus } from '../../cockpit/u1-telemetry.mjs';
import { cockpitPost, firstReadingWindow, readingAgeMs, troubleOf } from '../src/lib/printerLink.ts';

const fixture = JSON.parse(
  readFileSync(new URL('../../cockpit/test/fixtures/status-v2.json', import.meta.url), 'utf8'),
);
const READ_AT = Date.parse(fixture.observedAtIso);
const NO_COLORS = [null, null, null, null];

/** The fixture printer, not printing. `bays` changes single heads: { 2: { feed: 'loaded' } }. */
function printer(bays = {}, rest = {}) {
  const status = structuredClone(fixture);
  status.state = 'standby';
  status.bays = status.bays.map((bay) => ({ ...bay, ...bays[bay.head] }));
  return { ...status, ...rest };
}

/** A checked file that uses the given heads, with the filaments the fixture printer has. */
function file(used, rest = {}) {
  return {
    verdict: 'PASS',
    heads: [1, 2, 3, 4].map((head) => ({ head, used: used.includes(head) })),
    headPolymers: ['PLA', 'PETG', 'PLA', 'TPU'],
    headNozzleMm: [0.6, 0.6, 0.6, 0.6],
    materialSources: ['detected', 'detected', 'detected', 'detected'],
    ...rest,
  };
}

const check = (report, status, { confirmed = [], colors = NO_COLORS, now = READ_AT } = {}) =>
  evaluatePreflight(report, colors, status, confirmed, now);

test('a lost reply to a local action times out before or after headers without repeating the POST', async (t) => {
  const seen = [];
  const server = createServer((req, res) => {
    seen.push([req.method, req.url, req.headers['content-type']]);
    if (req.url === '/body') {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.write('{"ok":');
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const address = `http://127.0.0.1:${server.address().port}`;
  const deadline = AbortSignal.timeout(1500);
  const timedOut = (e) => ['AbortError', 'TimeoutError'].includes(e.name);
  await Promise.all([
    assert.rejects(cockpitPost(address + '/headers', '{}', deadline), timedOut),
    assert.rejects(cockpitPost(address + '/body', new Uint8Array([1]), deadline), timedOut),
  ]);
  assert.deepEqual(seen.sort(), [
    ['POST', '/body', 'application/octet-stream'],
    ['POST', '/headers', 'application/json'],
  ]);
});

test('preload_finish holds and says the filament is only preloaded', () => {
  const result = check(file([1, 2]), printer());
  assert.equal(result.go, false);
  assert.equal(result.heads[1].tone, 'hold');
  assert.match(result.heads[1].headline, /only preloaded/);
  assert.equal(result.heads[0].tone, 'go');
  assert.equal(result.headline, 'Head 2 is not ready');
  // A person cannot confirm away filament that never reached the nozzle.
  assert.equal(check(file([1, 2]), printer(), { confirmed: [2] }).go, false);
});

test('load_finish with filament at the sensor is a go', () => {
  const loaded = { feed: 'loaded', channelState: 'load_finish', filamentDetected: true };
  const result = check(file([1, 2]), printer({ 2: loaded }));
  assert.equal(result.go, true);
  assert.equal(result.jobHoldReason, null);
  assert.equal(result.heads[1].tone, 'go');
  assert.equal(result.headline, 'Loaded for this file');
  const pending = firstReadingWindow();
  assert.equal(pending(true, 0), true);
  assert.equal(pending(true, 8001), false, 'a cached start cannot hide a failed connection forever');
  assert.equal(pending(true, 8250), false);
  assert.equal(pending(false, 8500), false);
  assert.equal(pending(true, 9000), true, 'a new connection gets its own first read');
  assert.equal(check(file([1]), printer({}, { connecting: true }), { confirmed: [1] }).go, false);
  for (const report of [
    { verdict: 'INCOMPLETE' },
    { verdict: undefined },
    { layer1BoundsMm: [15, 25, 100, 120] },
  ]) {
    const held = check(file([1], report), printer(), { confirmed: [1] });
    assert.equal(held.go, false);
    assert.ok(held.jobHoldReason);
  }
});

test('load_finish without filament at the sensor holds', () => {
  for (const filamentDetected of [false, null])
    assert.equal(check(file([1]), printer({ 1: { filamentDetected } })).go, false);
});

test('a reading holds once it is more than 5 seconds old', () => {
  assert.equal(FRESH_MS, 5000);
  assert.equal(check(file([1]), printer(), { now: READ_AT + 5000 }).go, true);
  const old = check(file([1]), printer(), { now: READ_AT + 5001 });
  assert.equal(old.go, false);
  assert.equal(old.heads[0].tone, 'hold');
  assert.equal(check(file([1]), printer({}, { stale: true })).go, false);
  assert.equal(check(file([1]), printer({}, { observedAtIso: undefined })).go, false);
});

test('the server supplies reading age, and a refusal differs from a stale or unreachable U1', () => {
  const when = new Date(READ_AT + 999).toISOString();
  const headers = new Headers({ Date: new Date(READ_AT).toUTCString() });
  assert.equal(readingAgeMs(when, headers), 0, 'HTTP Date does not include milliseconds');
  assert.equal(readingAgeMs(new Date(READ_AT + 1000).toISOString(), headers), null);
  headers.set('X-Drawplate-Reading-Age-Ms', '5100');
  assert.equal(readingAgeMs(when, headers), 5100);
  for (const invalid of ['', 'not a time', '-1']) {
    headers.set('X-Drawplate-Reading-Age-Ms', invalid);
    assert.equal(readingAgeMs(when, headers), null);
  }
  for (const issue of ['access_denied', 'stale_reading']) {
    const status = { mode: 'DISCONNECTED', stale: true, connectionIssue: issue };
    assert.equal(troubleOf(status, true), issue);
    assert.equal(troubleOf(status, false), 'host_unreachable');
    assert.equal(troubleOf({ ...status, disconnectedByUser: true }, true), 'user_disconnected');
  }
});

test('the printer must report a usable clock and an idle state, even with every head confirmed', () => {
  for (const state of ['error', 'paused', 'printing', 'unrecognized_busy_state', '', undefined]) {
    const result = check(file([1]), printer({}, { state }), { confirmed: [1] });
    assert.equal(result.go, false, String(state));
    assert.ok(result.jobHoldReason);
  }
  for (const state of ['idle', 'standby', 'complete'])
    assert.equal(check(file([1]), printer({}, { state })).go, true, state);
  assert.equal(check(file([1]), printer(), { now: READ_AT - 1 }).go, false);
  for (const eventTime of [null, -1, NaN])
    assert.equal(check(file([1]), printer({}, { eventTime })).go, false);
  assert.equal(check(file([1]), printer({}, { mode: 'UNKNOWN' })).go, false);
});

test('active faults, unsettled docks and a disabled filament sensor all hold independently', () => {
  const raw = JSON.parse(
    readFileSync(new URL('../../cockpit/test/fixtures/u1/live-status.json', import.meta.url), 'utf8'),
  );
  const verify = (change) => {
    const result = structuredClone(raw.result);
    change(result.status);
    return check(file([4]), { ...fixture, ...parseStatus(result).payload }, { confirmed: [4] });
  };
  assert.equal(verify(() => {}).go, true);
  for (const change of [
    (s) => { s.exception_manager.exceptions = [{ code: '530-0-27' }]; },
    (s) => { s.print_stats.exception = { message: 'Printer fault' }; },
    (s) => { s.extruder2.grab_valid_pin = false; },
    (s) => { s.extruder2.grab_valid_pin = 0; },
    (s) => { s['filament_motion_sensor e3_filament'].enabled = false; },
  ]) assert.equal(verify(change).go, false, String(change));
  for (const filamentDetectedSource of ['feeder_sensor', 'unknown']) {
    assert.equal(check(file([1]), printer({ 1: { filamentDetectedSource } })).go, false);
    assert.equal(displayedFeed(printer({ 1: { filamentDetectedSource } }).bays[0]), 'unknown');
  }
  assert.equal(displayedFeed(printer({ 1: { feed: 'empty' } }).bays[0]), 'unknown');
  assert.equal(displayedFeed(printer().bays[0]), 'loaded');
});

test('a printer that says nothing, or not enough, holds', () => {
  assert.equal(check(file([1]), null).go, false);
  assert.equal(check(file([1]), printer({}, { mode: 'DISCONNECTED' })).go, false);
  assert.equal(check(file([1]), printer({}, { bays: undefined })).go, false);
  const unknown = printer({ 1: { feed: 'unknown', channelState: null } });
  assert.equal(check(file([1]), unknown).heads[0].tone, 'hold');
});

test('an empty head the file does not use is skipped and does not block', () => {
  const empty = { feed: 'empty', channelState: null, filamentDetected: false, material: null };
  const result = check(file([1, 3]), printer({ 4: empty }));
  assert.equal(result.heads[3].tone, 'skip');
  assert.equal(result.heads[3].used, false);
  // Head 2 is only preloaded, and this file does not need it either.
  assert.equal(result.heads[1].tone, 'skip');
  assert.equal(result.go, true);
});

test('the wrong filament holds, and cannot be confirmed away', () => {
  const status = printer({ 1: { material: 'PETG' } });
  const result = check(file([1]), status, { confirmed: [1] });
  assert.equal(result.go, false);
  assert.equal(result.heads[0].headline, 'File needs PLA, PETG is loaded');
  assert.equal(result.heads[0].needsUserConfirm, false);
});

test('the wrong nozzle holds, and cannot be confirmed away', () => {
  const result = check(file([1]), printer({ 1: { nozzleMm: 0.4 } }), { confirmed: [1] });
  assert.equal(result.go, false);
  assert.equal(result.heads[0].headline, 'File needs a 0.6 mm nozzle, this is 0.4 mm');
});

test('PLA blends and PLA-CF count as PLA, and PETG-CF does not count as PETG', () => {
  assert.equal(check(file([1]), printer({ 1: { material: 'PLA SnapSpeed' } })).go, true);
  assert.equal(check(file([1]), printer({ 1: { material: 'PLA-CF' } })).go, true);
  assert.equal(check(file([2]), printer({ 2: { material: 'PETG-CF', feed: 'loaded', channelState: 'load_finish', filamentDetected: true } })).go, false);
});

test('an unknown filament holds until a person confirms it, and says who did', () => {
  const status = printer({ 1: { material: null, materialSource: 'unknown' } });
  const before = check(file([1]), status);
  assert.equal(before.go, false);
  assert.equal(before.heads[0].tone, 'hold');
  assert.equal(before.heads[0].needsUserConfirm, true);
  assert.equal(before.heads[0].confirmedByUser, false);

  const after = check(file([1]), status, { confirmed: [1] });
  assert.equal(after.go, true);
  assert.equal(after.heads[0].confirmedByUser, true);
  assert.match(after.heads[0].headline, /^You confirmed/);
  // Confirming another head changes nothing here.
  assert.equal(check(file([1]), status, { confirmed: [2] }).go, false);
});

test('an unnamed spool cannot regain a prior confirmation after it leaves the head', () => {
  const status = printer({ 1: { material: null, materialSource: 'unknown' } });
  const approved = { 1: spoolKey(status.bays[0]) };
  assert.deepEqual(stillConfirmed(approved, status.bays), approved);
  for (const change of [
    { filamentDetected: false }, { feed: 'empty' }, { channelState: 'load_heating' },
    { nozzleMm: 0.4 }, { disableAuto: true }, { rfid: { present: true, sku: 999 } },
  ]) {
    const altered = [{ ...status.bays[0], ...change }];
    const retained = stillConfirmed(approved, altered);
    assert.deepEqual(retained, {});
    assert.deepEqual(stillConfirmed(retained, status.bays), {});
  }
  assert.deepEqual(stillConfirmed(approved, []), {});
  assert.deepEqual(stillConfirmed(approved), {});
});

test('Watch compares one named plate, even when the first member passes and another plate needs different heads', () => {
  const compare = (plate, used, report = {}) =>
    evaluatePreflight(file(used, report), NO_COLORS, printer(), [], READ_AT, { plate, plates: 2 });
  const one = compare(1, [1]);
  assert.equal(one.go, true);
  assert.equal(one.headline, 'Filaments match plate 1 of 2');
  assert.equal(one.heads[1].headline, 'Not used on Plate 1');
  const two = compare(2, [2]);
  assert.equal(two.go, false);
  assert.equal(two.headline, 'Plate 2 of 2. Head 2 is not ready');
  assert.equal(compare(2, [1], { verdict: 'FAIL' }).headline, 'Plate 2 of 2. Drawplate found a problem on this plate');
  assert.equal(compare(7, [1]).headline, 'Filaments match plate 7 (2 plates in the file)');
  const anotherColor = evaluatePreflight(file([1]), ['#FF0000'], printer(), [], READ_AT, { plate: 1, plates: 2 });
  assert.equal(anotherColor.headline, 'Filaments loaded for plate 1 of 2');
  assert.doesNotMatch(compare(7, [1]).headline, /7 of 2/);
});

test('another color is only a note', () => {
  const result = check(file([1]), printer(), { colors: ['#FF0000', null, null, null] });
  assert.equal(result.heads[0].tone, 'note');
  assert.equal(result.go, true);
});

test('a failed file or a busy printer holds the whole job', () => {
  assert.equal(check(file([1], { verdict: 'FAIL' }), printer()).go, false);
  const busy = check(file([1]), printer({}, { state: 'printing' }));
  assert.equal(busy.go, false);
  assert.match(busy.jobHoldReason, /busy/);
  assert.equal(check(file([]), printer()).go, false);
});

test('spool colors are read from the slicer settings', () => {
  assert.deepEqual(fileColorsFrom('G1 X1\n; filament_colour = #2A2D32;#0D9488\n'), [
    '#2A2D32',
    '#0D9488',
    null,
    null,
  ]);
  assert.deepEqual(fileColorsFrom('G1 X1'), NO_COLORS);
});

test('real U1 direct-feed TPU (wait_insert + disable_auto + detected) passes pre-flight while empty wait_insert holds', () => {
  const liveRaw = JSON.parse(
    readFileSync(new URL('../../cockpit/test/fixtures/u1/live-status.json', import.meta.url), 'utf8'),
  );
  const parsed = parseStatus(liveRaw.result);
  const fourHeadFile = file([1, 2, 3, 4], {
    headPolymers: ['PETG-CF', 'PETG', 'PLA', 'TPU'],
  });
  const liveStatus = { ...fixture, ...parsed.payload, state: 'standby' };
  const result = evaluatePreflight(fourHeadFile, NO_COLORS, liveStatus, [], READ_AT);
  assert.equal(result.go, true);
  assert.equal(result.heads[3].tone, 'go');

  const emptyDirect = printer({
    4: { feed: 'empty', channelState: 'wait_insert', filamentDetected: false, material: 'TPU' },
  });
  assert.equal(check(file([4]), emptyDirect).go, false);
});

test('idle lazy camera hub starts streaming on /watch and allows Peel Lab capture', () => {
  const idle = { state: 'idle', source: 'none', viewers: 0, frameAgeMs: null, calm: false };
  assert.equal(cameraDisplayMode(idle), 'stream');
  assert.equal(canCaptureCamera(idle), true);
  assert.equal(cameraDisplayMode({ ...idle, source: 'stills', state: 'live' }), 'stills');
  assert.equal(cameraDisplayMode({ ...idle, state: 'offline' }), 'offline');
  assert.equal(canCaptureCamera({ ...idle, state: 'offline' }), false);
  assert.equal(cameraDisplayMode({ ...idle, state: 'unsupported' }), 'unsupported');
  assert.equal(canCaptureCamera({ ...idle, state: 'unsupported' }), false);
});
