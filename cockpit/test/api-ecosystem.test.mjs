/** Read-only token, desk totem, event stream, Home Assistant, badges, stored files and MCP solvers. */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { buildTotem, createEventHub, EVENT_TOPICS, MAX_SSE_CLIENTS } from '../ecosystem.mjs';
import { createCockpitServer, isTelemetryReadRoute, OPENAPI_SPEC } from '../server.mjs';
import { liveHeadStates, parseStatus, slicedHeadRequirements } from '../u1-telemetry.mjs';

const COCKPIT_DIR = fileURLToPath(new URL('..', import.meta.url));
const REPO_ROOT = path.resolve(COCKPIT_DIR, '..');
const SNAPSHOT_URL = new URL('../../fixtures/u1/u1_hardware_snapshot_real.json', import.meta.url);
const realStatus = () => JSON.parse(fs.readFileSync(SNAPSHOT_URL, 'utf8')).status;
const SAMPLE_GCODE = fs.readFileSync(path.join(REPO_ROOT, 'fixtures', 'gcode', 'tpu-spike-06.gcode'));

const PIN = '4829';
const TOKEN = 'totem-token-0123456789';
const BEARER = { Authorization: `Bearer ${TOKEN}` };
const DETACH = { code: '0002-0523-0001-0046' };
const JPEG = Buffer.from([0xff, 0xd8, 0x42, 0xff, 0xd9]);

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-ecosystem-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

async function until(predicate, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) assert.fail(`condition not met in ${timeoutMs} ms: ${predicate}`);
    await sleep(10);
  }
}

async function listen(t, server) {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    if (!server.listening) return void resolve();
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  return `http://127.0.0.1:${server.address().port}`;
}

/** A U1 built from the real capture. Tests change `printer.job`, `printer.extra` and `printer.files`. */
async function mockU1(t) {
  const printer = {
    job: { state: 'standby' },
    extra: { 'temperature_sensor cavity': { temperature: 34.26 } },
    files: {},
    listing: null,
    seen: [],
    down: false,
    hold: null,
  };
  let eventtime = 1000;
  const url = await listen(t, http.createServer(async (req, res) => {
    printer.seen.push({ method: req.method, url: req.url });
    if (printer.down) return void res.writeHead(500).end();
    if (printer.hold) await printer.hold;
    if (req.url.startsWith('/webcam/')) return void res.end(JPEG);
    if (req.url.startsWith('/server/files/list')) {
      return void res.end(JSON.stringify({ result: printer.listing }));
    }
    if (req.url.startsWith('/server/files/gcodes/')) {
      const file = printer.files[decodeURIComponent(req.url.slice('/server/files/gcodes/'.length))];
      if (file === 'redirect') return void res.writeHead(302, { Location: '/server/files/gcodes/ok.gcode' }).end();
      return void (file ? res.end(file) : res.writeHead(404).end());
    }
    const status = {
      ...realStatus(),
      ...printer.extra,
      print_stats: {
        state: printer.job.state,
        filename: printer.job.file ?? '',
        print_duration: printer.job.printS ?? 0,
        exception: printer.job.exception,
        info: { current_layer: printer.job.layer ?? 0, total_layer: printer.job.total ?? 0 },
      },
    };
    if (!req.url.includes('bed_mesh=')) delete status.bed_mesh;
    res.end(JSON.stringify({ result: { eventtime: (eventtime += 1), status } }));
  }));
  printer.port = Number(new URL(url).port);
  printer.count = (prefix) => printer.seen.filter((r) => r.url.startsWith(prefix)).length;
  return printer;
}

async function startLive(t, printer, options = {}) {
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.port,
    cameraPort: printer.port,
    pollIntervalMs: 60_000,
    orca: false,
    cameraOptions: { lockDir: tempDir(t) },
    sentinelOptions: {
      runEngine: async () => ({
        result: {
          verdict: 'PASS',
          receipt: { receiptId: 'sha256:pre' },
          report: { verdict: 'PASS', totalViolationCount: 0, violations: [] },
          bedMeshCheck: { ok: true, reason: 'inside' },
          headContract: { findings: [], assignmentSolver: { currentIdentityValid: true } },
        },
      }),
    },
    ...options,
  });
  const base = await listen(t, server);
  await server.pollMoonrakerOnce();
  const poll = async (job = {}, extra = {}) => {
    printer.job = { ...printer.job, ...job };
    Object.assign(printer.extra, extra);
    await server.pollMoonrakerOnce();
    await server.sentinel.flush();
    await sleep(5);
  };
  return { server, base, poll, get: (route, headers = {}) => fetch(`${base}${route}`, { headers }) };
}

const startDemo = (t, options = {}) => listen(t, createCockpitServer({ demo: true, ...options }));

/** A small SSE client that keeps every frame it receives. */
function openStream(t, base, route = '/v1/printer/events', headers = {}) {
  return new Promise((resolve, reject) => {
    const req = http.get(`${base}${route}`, { headers, agent: false }, (res) => {
      const stream = { res, status: res.statusCode, headers: res.headers, raw: '', closed: false, destroy: () => req.destroy() };
      stream.events = () =>
        stream.raw
          .split('\n\n')
          .filter((frame) => /^event: /m.test(frame))
          .map((frame) => {
            const field = (name) => new RegExp(`^${name}: (.*)$`, 'm').exec(frame)?.[1];
            return { id: Number(field('id')), type: field('event'), data: JSON.parse(field('data')) };
          });
      stream.types = () => stream.events().map((e) => e.type);
      res.setEncoding('utf8');
      res.on('data', (chunk) => (stream.raw += chunk));
      res.on('close', () => (stream.closed = true));
      res.on('error', () => {});
      resolve(stream);
    });
    req.on('error', reject);
    t.after(() => req.destroy());
  });
}

// ---- 1. Scoped read-only token ----------------------------------------------------------------

const ALLOWED = [
  '/v1/printer/status',
  '/api/status',
  '/v1/printer/totem',
  '/v1/integrations/homeassistant',
  '/v1/badge/heads.svg',
  '/v1/badge/status.svg',
  '/v1/badge/sentinel.svg',
  '/api/u1/hardware-health',
  '/api/u1/topography',
  '/api/u1/files',
  '/api/camera/snapshot',
];
const DENIED = [
  '/api/camera/screen',
  '/api/camera/stream',
  '/api/recorder',
  '/api/recorder/run/index.json',
  '/api/job/sha256',
  '/v1/orca/status',
  '/v1/link',
  '/v1/sentinel/status',
  '/v1/sentinel/receipt',
  '/v1/proofs',
  '/app',
  '/',
];
const POSTS = ['/v1/verify', '/v1/patch', '/v1/convert', '/v1/link', '/v1/recorder', '/v1/orca/open', '/v1/orca/config', '/auth', '/v1/printer/totem'];

test('ro-token: a Bearer token opens telemetry only, and never leaks where the printer is', async (t) => {
  const printer = await mockU1(t);
  printer.listing = [];
  const { server, get, base } = await startLive(t, printer, { pin: PIN, roToken: TOKEN });

  for (const route of ALLOWED) {
    assert.equal((await get(route)).status, 401, `${route} without credentials`);
    const res = await get(route, BEARER);
    assert.equal(res.status, 200, route);
    const text = await res.text();
    assert.ok(!text.includes('127.0.0.1') && !text.includes(REPO_ROOT), route);
  }
  const stream = await openStream(t, base, '/v1/printer/events', BEARER);
  assert.equal(stream.status, 200);
  assert.equal((await fetch(`${base}/v1/printer/totem`, { method: 'HEAD', headers: BEARER })).status, 200);

  for (const route of DENIED) {
    const res = await get(route, BEARER);
    assert.equal(res.status, 403, route);
    assert.deepEqual((({ ok, code }) => ({ ok, code }))(await res.json()), { ok: false, code: 'INSUFFICIENT_SCOPE' }, route);
  }
  for (const route of POSTS) {
    const res = await fetch(`${base}${route}`, { method: 'POST', headers: BEARER, body: '{}' });
    assert.deepEqual([res.status, (await res.json()).code], [403, 'INSUFFICIENT_SCOPE'], `POST ${route}`);
  }
  assert.equal(printer.count('/screen/'), 0, 'the touchscreen was never read');
  assert.equal('recorder' in (await (await get('/api/status', BEARER)).json()), false);

  // The PIN cookie keeps its full scope, but a token in the same request narrows it.
  const login = await fetch(`${base}/auth`, { method: 'POST', body: JSON.stringify({ pin: PIN }) });
  const Cookie = login.headers.get('set-cookie').split(';')[0];
  assert.equal((await get('/v1/link', { Cookie })).status, 200);
  assert.equal((await get('/v1/printer/totem', { Cookie })).status, 200);
  assert.equal((await get('/v1/link', { Cookie, ...BEARER })).status, 403);

  const health = await (await get('/v1/health', BEARER)).json();
  assert.deepEqual([health.roAuth, health.eventsSchema, health.authRequired], [true, 'drawplate.events/v1', true]);

  printer.down = true;
  await server.pollMoonrakerOnce();
  const offline = await (await get('/api/status', BEARER)).json();
  assert.deepEqual([offline.mode, offline.note], ['DISCONNECTED', 'Printer is not reachable. Never substitutes recorded data.']);
  assert.ok(printer.seen.every((r) => r.method === 'GET'));
});

test('ro-token: a token in the URL is refused, even when no PIN is set', async (t) => {
  const locked = await startDemo(t, { pin: PIN, roToken: TOKEN });
  const open = await startDemo(t, { roToken: TOKEN });
  for (const base of [locked, open]) {
    for (const key of ['token', 'access_token', 'ro_token']) {
      const res = await fetch(`${base}/v1/printer/totem?${key}=${TOKEN}`);
      assert.deepEqual([res.status, (await res.json()).code], [401, 'TOKEN_IN_QUERY'], key);
    }
  }
  assert.equal((await fetch(`${open}/v1/link`)).status, 200, 'this computer stays open without a PIN');
  assert.equal((await fetch(`${open}/v1/link`, { headers: BEARER })).status, 403, 'a token is limited there too');
});

test('ro-token: five failures lock the address, for the token and the PIN together', async (t) => {
  const base = await startDemo(t, { pin: PIN, roToken: TOKEN });
  const totem = (token) => fetch(`${base}/v1/printer/totem`, { headers: { Authorization: `Bearer ${token}` } });
  const auth = (pin) => fetch(`${base}/auth`, { method: 'POST', body: JSON.stringify({ pin }) });

  const login = await auth(PIN);
  const Cookie = login.headers.get('set-cookie').split(';')[0];
  assert.equal((await totem('wrong-token-000000000')).status, 401);
  assert.equal((await totem('')).status, 401);
  assert.equal((await auth('0000')).status, 401);
  assert.equal((await auth('1111')).status, 401);
  // A token holder must not be able to reset the count and keep guessing the PIN.
  assert.equal((await totem(TOKEN)).status, 200);
  assert.equal((await totem('wrong-token-000000001')).status, 401);

  const refused = await totem(TOKEN);
  assert.deepEqual([refused.status, (await refused.json()).code], [429, 'LOCKED_OUT']);
  assert.ok(Number(refused.headers.get('retry-after')) > 290);
  assert.equal((await auth(PIN)).status, 429);
  assert.equal((await fetch(`${base}/v1/link`, { headers: { Cookie } })).status, 200, 'an open session keeps working');
});

test('ro-token: PIN guesses sent side by side cannot outrun the lockout', async (t) => {
  const base = await startDemo(t, { pin: PIN, roToken: TOKEN });
  const guesses = Array.from({ length: 20 }, (_, i) =>
    fetch(`${base}/auth`, { method: 'POST', body: JSON.stringify({ pin: `99${String(i).padStart(2, '0')}` }) })
  );
  const statuses = (await Promise.all(guesses)).map((res) => res.status);
  assert.equal(statuses.filter((s) => s === 401).length, 5);
  assert.equal(statuses.filter((s) => s === 429).length, 15);
});

test('ro-token: weak tokens are refused at startup, and it never replaces the PIN', () => {
  assert.throws(() => createCockpitServer({ demo: true, roToken: 'short' }), (err) => {
    assert.match(err.message, /at least 16/);
    return !err.message.includes('short');
  });
  assert.throws(() => createCockpitServer({ demo: true, roToken: 'sixteen chars with spaces' }), /printable ASCII/);
  const same = 'same-secret-for-both';
  assert.throws(() => createCockpitServer({ demo: true, pin: same, roToken: same }), /must differ/);
  assert.throws(() => createCockpitServer({ demo: true, host: '0.0.0.0', roToken: TOKEN }), /without a PIN/);
});

test('ro-token: devices never switch the printer to fast polling, but a person looking does', async (t) => {
  const pollsAfter = async (use) => {
    const printer = await mockU1(t);
    let release;
    printer.hold = new Promise((resolve) => (release = resolve));
    const server = createCockpitServer({
      printer: '127.0.0.1',
      moonrakerPort: printer.port,
      roToken: TOKEN,
      orca: false,
      cameraOptions: { lockDir: tempDir(t) },
    });
    const base = await listen(t, server);
    // Asked while the first poll is open, because its end decides when the next one runs.
    await use(base);
    printer.hold = null;
    release();
    await sleep(1600);
    return printer.count('/printer/');
  };
  const devices = async (base) => {
    for (const route of ['/api/status', '/v1/printer/totem', '/v1/integrations/homeassistant', '/v1/badge/heads.svg']) {
      assert.equal((await fetch(`${base}${route}`, { headers: BEARER })).status, 200);
    }
    // Without the token too, on a computer that has no PIN.
    assert.equal((await fetch(`${base}/v1/printer/totem`)).status, 200);
    await openStream(t, base);
  };
  const person = async (base) => assert.equal((await fetch(`${base}/api/status`)).status, 200);
  const [byDevices, byPerson] = await Promise.all([pollsAfter(devices), pollsAfter(person)]);
  assert.equal(byDevices, 1);
  assert.ok(byPerson >= 2, `${byPerson}`);
});

// ---- 2. Totem ---------------------------------------------------------------------------------

test('totem: small, fixed shape, integer colors, ETag and 304', async (t) => {
  const printer = await mockU1(t);
  printer.files['jobs/part.gcode'] = 'G28\n';
  const { get, poll } = await startLive(t, printer);
  await poll(
    { state: 'printing', file: 'jobs/part.gcode', layer: 299, total: 500, printS: 10 },
    { virtual_sdcard: { progress: 0.667 }, heater_bed: { temperature: 60.2, target: 60 } }
  );
  const res = await get('/v1/printer/totem');
  const text = await res.text();
  assert.ok(Buffer.byteLength(text) < 600, `${text.length} bytes`);
  const body = JSON.parse(text);
  assert.deepEqual(Object.keys(body), [
    'schema', 'online', 'state', 'pct', 'layer', 'totalLayers', 'bedC', 'cavityC', 'safePeel', 'sentinel', 'active', 'heads',
  ]);
  const { heads, ...top } = body;
  assert.deepEqual(top, {
    schema: 'drawplate.totem/v1',
    online: true,
    state: 'printing',
    pct: 66,
    layer: 299,
    totalLayers: 500,
    bedC: 60,
    cavityC: 34,
    safePeel: false,
    sentinel: 'ok',
    active: 3,
  });
  assert.deepEqual(heads.map((h) => h.id), [1, 2, 3, 4]);
  assert.equal(heads[0].mat, 'PETG-CF');
  for (const head of heads) {
    assert.deepEqual(Object.keys(head), ['id', 'rgb', 'mat', 't', 'tgt']);
    assert.ok(head.rgb.length === 3 && head.rgb.every((c) => Number.isInteger(c) && c >= 0 && c <= 255));
  }

  const etag = res.headers.get('etag');
  const same = await get('/v1/printer/totem', { 'If-None-Match': `"other", W/${etag}` });
  assert.deepEqual([same.status, await same.text(), same.headers.get('etag')], [304, '', etag]);
  await poll({ layer: 300 });
  assert.equal((await get('/v1/printer/totem', { 'If-None-Match': etag })).status, 200, 'a new layer is a new ETag');
  assert.equal((await get('/v1/printer/totem?format=xml')).status, 400);
});

test('totem: safePeel needs a finished job and a bed that is known to be cold', () => {
  const totem = (state, bedTempC, extra = {}) => buildTotem({ mode: 'LIVE', stale: false, state, bedTempC, ...extra }, {});
  assert.equal(totem('complete', 31.9).safePeel, true);
  assert.equal(totem('standby', 25).safePeel, true);
  assert.equal(totem('complete', 32).safePeel, false);
  assert.equal(totem('complete', null).safePeel, false, 'an unknown temperature is not a cold one');
  assert.equal(totem('printing', 25).safePeel, false);
  assert.equal(totem('complete', 25, { stale: true }).safePeel, false);
  assert.equal(totem('standby', 25, { bedTargetC: 0 }).safePeel, true);
  assert.equal(totem('standby', 25, { bedTargetC: null }).safePeel, true);
  assert.equal(totem('standby', 25, { bedTargetC: 60 }).safePeel, false, 'a cold bed that has started to heat');

  // Nobody is checking, so the desk light must not say that all is well.
  const level = (sentinel) => buildTotem({ mode: 'LIVE', state: 'printing' }, sentinel).sentinel;
  assert.deepEqual(['idle', 'checking', 'pass'].map((state) => level({ state })), ['ok', 'ok', 'ok']);
  assert.deepEqual([undefined, {}, { state: 'error' }, { state: 'paused' }].map(level), Array(4).fill('unknown'));
  assert.deepEqual([level({ state: 'warn' }), level({ state: 'fail' })], ['warn', 'stop']);

  // Long, odd and missing values keep the shape and the size limit.
  const bays = [1, 2, 3, 4].map(() => ({ material: '"\\'.repeat(40) + '\u00e9', colorHex: 'nonsense' }));
  const heads = [1, 2, 3, 4].map(() => ({ tempC: 299.9, targetC: 300 }));
  const worst = totem('"'.repeat(99), 119.9, { bays, heads, layer: 99999, totalLayers: 99999, cavityTempC: 99, activeHead: 4 });
  assert.ok(Buffer.byteLength(JSON.stringify(worst)) < 600);
  assert.deepEqual(worst.heads[0].rgb, [200, 200, 200]);
  assert.equal(totem('standby', 25).heads.length, 4);

  const offline = totem('disconnected', 60, { mode: 'DISCONNECTED', stale: true, bays, heads, layer: 5 });
  assert.deepEqual([offline.online, offline.bedC, offline.layer, offline.heads[0].t], [false, null, 0, null]);
});

test('totem: WLED output lights the active spool, and a Sentinel stop blinks Vermilion', async (t) => {
  const printer = await mockU1(t);
  const { get, poll } = await startLive(t, printer);
  const wled = async () => (await get('/v1/printer/totem?format=wled')).json();
  assert.deepEqual([(await wled()).on, (await wled()).bri], [true, 90]);

  await poll({ state: 'printing', file: 'part.gcode', layer: 1, total: 20, printS: 10 });
  const totem = await (await get('/v1/printer/totem')).json();
  let light = await wled();
  assert.equal(light.bri, 210);
  assert.equal(light.seg.length, 4);
  assert.deepEqual(light.seg[2], { id: 2, on: true, bri: 255, col: [totem.heads[2].rgb], fx: 0 });
  assert.ok([0, 1, 3].every((i) => light.seg[i].bri < 60), 'the other heads are dim');

  await poll({ state: 'paused', layer: 5, printS: 300, exception: DETACH });
  assert.equal((await (await get('/v1/printer/totem')).json()).sentinel, 'stop');
  light = await wled();
  assert.deepEqual([light.seg[0].col, light.seg[0].fx, light.seg[0].bri], [[[200, 67, 18]], 1, 255]);
  assert.equal(light.seg[2].fx, 0);
});

// ---- 3. Events --------------------------------------------------------------------------------

test('events: typed status, layer, swap, sentinel and job events, then replay after a reconnect', async (t) => {
  const printer = await mockU1(t);
  const { server, base, poll } = await startLive(t, printer);
  const stream = await openStream(t, base);
  assert.match(stream.headers['content-type'], /^text\/event-stream; charset=utf-8$/);
  assert.deepEqual([stream.headers['cache-control'], stream.headers['x-accel-buffering']], ['no-store', 'no']);
  await until(() => stream.events().length === 1);
  assert.equal(stream.events()[0].data.schema, 'drawplate.totem/v1', 'the current status comes first');

  const before = printer.seen.length;
  const extruding = (extruder, velocity) => ({ toolhead: { extruder }, motion_report: { live_extruder_velocity: velocity } });
  await poll({ state: 'printing', file: 'part.gcode', layer: 1, total: 20, printS: 1 }, extruding('extruder', 2));
  await poll({ layer: 2, printS: 2 }, extruding('extruder1', 2));
  await until(() => stream.types().includes('swap.completed'));
  await poll({ state: 'paused', printS: 3, exception: DETACH });
  await until(() => stream.types().includes('sentinel.alert'));

  const events = stream.events();
  const of = (type) => events.filter((e) => e.type === type).map((e) => e.data);
  assert.deepEqual(of('layer.changed').map((d) => d.layer), [1, 2]);
  assert.deepEqual(of('job.milestone').map((d) => d.milestone), ['started', 'paused']);
  assert.deepEqual([of('swap.completed')[0].from, of('swap.completed')[0].to], [1, 2]);
  const alert = of('sentinel.alert').at(-1);
  assert.deepEqual([alert.level, alert.reason, alert.action], ['stop', 'toolhead-detach-latched', 'CANCEL_DO_NOT_RESUME']);
  assert.ok(events.every((e, i) => i === 0 || e.id > events[i - 1].id), 'ids only go up');
  // One request per poll, plus the config readings at job start and Layer 1, and the G-code itself.
  assert.ok(printer.seen.length - before <= 6, `${printer.seen.length - before}`);

  // The device drops off, the print goes on, and it catches up from the last id it saw.
  const last = events.at(-1).id;
  stream.destroy();
  await poll({ state: 'printing', layer: 7, printS: 60, exception: undefined });
  await poll({ state: 'complete', layer: 20, printS: 900 });
  const polled = printer.seen.length;
  const back = await openStream(t, base, '/v1/printer/events', { 'Last-Event-ID': String(last) });
  await until(() => back.types().includes('status'));
  assert.ok(back.events().every((e) => e.id > last));
  assert.deepEqual(back.events().filter((e) => e.type === 'job.milestone').map((e) => e.data.milestone), ['resumed', 'complete']);
  assert.ok(back.events().some((e) => e.type === 'layer.changed' && e.data.layer === 7));
  assert.equal(back.types().filter((type) => type === 'status').length, 1, 'only the newest status is worth replaying');
  assert.equal(printer.seen.length, polled, 'connecting asks the printer nothing');

  // The bed is still warm. The event comes once, when it drops below 32 C.
  for (const temperature of [40, 31.5, 32.5, 31.4]) await poll({}, { heater_bed: { temperature, target: 0 } });
  await until(() => back.events().some((e) => e.data.milestone === 'safe_to_peel'));
  assert.equal(back.events().filter((e) => e.data.milestone === 'safe_to_peel').length, 1);

  await new Promise((resolve) => server.close(resolve));
  await until(() => back.closed);
});

test('events: topics filter, and unknown topics are refused', async (t) => {
  const printer = await mockU1(t);
  const { base, poll } = await startLive(t, printer);
  const layers = await openStream(t, base, '/v1/printer/events?topics=layer,job');
  await poll({ state: 'printing', file: 'part.gcode', layer: 3, total: 20, printS: 1 });
  await until(() => layers.events().length === 2);
  assert.deepEqual(layers.types().sort(), ['job.milestone', 'layer.changed']);
  assert.deepEqual(EVENT_TOPICS, ['status', 'layer', 'swap', 'sentinel', 'job']);
  assert.equal((await fetch(`${base}/v1/printer/events?topics=layer,everything`)).status, 400);
  assert.equal((await fetch(`${base}/v1/printer/events`, { method: 'HEAD' })).status, 200);
});

test('events: 8 streams at most, 3 per device, and a closed one frees its place', async (t) => {
  assert.equal(MAX_SSE_CLIENTS, 8);
  // Every connection in this test comes from one address, so the per-device limit is lifted here.
  const base = await startDemo(t, { eventOptions: { maxPerPeer: 100 } });
  const open = [];
  for (let i = 0; i < 8; i += 1) open.push(await openStream(t, base));
  assert.ok(open.every((s) => s.status === 200));
  const ninth = await fetch(`${base}/v1/printer/events`);
  assert.deepEqual([ninth.status, (await ninth.json()).code, ninth.headers.get('retry-after')], [503, 'EVENTS_FULL', '30']);
  open[0].destroy();
  let retry;
  for (let i = 0; i < 100 && retry?.status !== 200; i += 1) {
    await sleep(10);
    retry = await openStream(t, base);
  }
  assert.equal(retry.status, 200);

  const strict = await startDemo(t);
  for (let i = 0; i < 3; i += 1) assert.equal((await openStream(t, strict)).status, 200);
  assert.equal((await openStream(t, strict)).status, 503, 'the 4th from one device');
});

test('events: a slow client skips frames and catches up, and quiet streams get a ping', async () => {
  let layer = 1;
  const hub = createEventHub({
    firstId: 100,
    keepAliveMs: 20,
    getState: () => ({ status: { mode: 'LIVE', stale: false, state: 'printing', jobName: 'a', layer, totalLayers: 99 }, sentinel: {} }),
  });
  const slow = Object.assign(new EventEmitter(), {
    out: '',
    writableNeedDrain: false,
    write(text) {
      this.out += text;
    },
    end() {
      this.emit('close');
    },
  });
  hub.observe();
  hub.add(slow, { peer: 'a', topics: new Set(EVENT_TOPICS) });
  slow.out = '';
  slow.writableNeedDrain = true;
  for (layer = 2; layer <= 4; layer += 1) hub.observe();
  await sleep(60);
  assert.equal(slow.out, '', 'nothing is queued for a client that cannot keep up, not even a ping');
  slow.writableNeedDrain = false;
  slow.emit('drain');
  assert.deepEqual([...slow.out.matchAll(/event: layer\.changed\ndata: \{"layer":(\d)/g)].map((m) => m[1]), ['2', '3', '4']);
  assert.equal(slow.out.match(/event: status/g).length, 1);
  await sleep(60);
  assert.match(slow.out, /: ping\n\n/);

  // The ring keeps 50 events, and an id from another life gets all of them.
  for (layer = 5; layer <= 90; layer += 1) hub.observe();
  const late = Object.assign(Object.create(slow), { out: '', _events: undefined });
  hub.add(late, { peer: 'b', topics: new Set(EVENT_TOPICS), lastEventId: 999_999 });
  assert.equal(late.out.match(/^id: /gm).length, 50);
  hub.close();
  assert.equal(hub.clientCount(), 0);
});

test('events: losing the printer is not an event in the print', async (t) => {
  const printer = await mockU1(t);
  const { server, base, poll } = await startLive(t, printer);
  await poll({ state: 'printing', file: 'part.gcode', layer: 4, total: 20, printS: 10 });
  const stream = await openStream(t, base);
  await until(() => stream.events().length === 1);
  printer.down = true;
  await server.pollMoonrakerOnce();
  await until(() => stream.events().length === 2);
  assert.equal(stream.events()[1].data.online, false);
  printer.down = false;
  await poll({ layer: 5, printS: 40 });
  await until(() => stream.types().includes('layer.changed'));
  assert.deepEqual(stream.types(), ['status', 'status', 'status', 'layer.changed']);
});

// ---- 4 and 5. Home Assistant and badges -------------------------------------------------------

test('home assistant: one flat object with the chamber temperature and every head', async (t) => {
  const printer = await mockU1(t);
  const { get, poll, server } = await startLive(t, printer);
  await poll({ state: 'printing', file: 'jobs/part.gcode', layer: 2, total: 20, printS: 5 });
  const flat = await (await get('/v1/integrations/homeassistant')).json();
  for (const [key, value] of Object.entries(flat)) assert.ok(value === null || typeof value !== 'object', `${key} is nested`);
  const head = ['temp_c', 'target_c', 'material', 'color', 'feed', 'error_count'];
  assert.deepEqual(Object.keys(flat), [
    'state', 'online', 'mode', 'job_name', 'progress_pct', 'layer', 'total_layers', 'bed_temp_c', 'bed_target_c',
    'cavity_temp_c', 'safe_to_peel', 'active_head', 'sentinel_state', 'sentinel_outcome', 'sentinel_coverage_truncated',
    'corexy_drift_mm', 'dock_healthy',
    ...[1, 2, 3, 4].flatMap((n) => head.map((key) => `head_${n}_${key}`)),
  ]);
  assert.deepEqual([flat.cavity_temp_c, flat.job_name, flat.dock_healthy], [34.3, 'part.gcode', true]);
  assert.deepEqual([flat.head_1_material, flat.head_2_error_count, flat.head_4_feed], ['PETG-CF', 1, 'loaded']);
  assert.equal((await (await get('/api/status')).json()).cavityTempC, 34.3);

  printer.down = true;
  await server.pollMoonrakerOnce();
  const offline = await (await get('/v1/integrations/homeassistant')).json();
  assert.deepEqual([offline.online, offline.state, offline.bed_temp_c, offline.head_1_temp_c], [false, 'disconnected', null, null]);

  const demo = await (await fetch(`${await startDemo(t)}/v1/integrations/homeassistant`)).json();
  assert.equal(demo.mode, 'RECORDED_DEMO');
});

/** Enough of an XML reader to catch bad nesting, stray `<` or `&`, and unquoted attributes. */
function assertWellFormed(xml) {
  const stack = [];
  const token = /<(\/?)([a-zA-Z]+)((?:\s+[a-zA-Z:-]+="[^"<]*")*)\s*(\/?)>|([^<]+)/gy;
  let end = 0;
  for (const [all, closing, name, attrs, empty, text] of xml.matchAll(token)) {
    end += all.length;
    assert.doesNotMatch(`${attrs ?? ''}${text ?? ''}`, /&(?!(amp|lt|gt|quot|apos);)/);
    if (name && closing) assert.equal(stack.pop(), name);
    else if (name && !empty) stack.push(name);
  }
  assert.deepEqual([end, stack], [xml.length, []], xml);
}

test('badges: valid SVG with live spool colors, an active ring and escaped labels', async (t) => {
  const printer = await mockU1(t);
  const { get, poll } = await startLive(t, printer);
  const status = realStatus();
  status.filament_detect.info[1].MAIN_TYPE = `<script>&"'\u0007`;
  status.print_task_config.filament_color_rgba = ['1A2B3CFF', 'FF0000FF', '00FF00FF', '0000FFFF'];
  await poll({ state: 'printing', file: 'p.gcode', layer: 1, total: 9, printS: 1 }, {
    filament_detect: status.filament_detect,
    print_task_config: status.print_task_config,
    virtual_sdcard: { progress: 0.5 },
  });

  const res = await get('/v1/badge/heads.svg');
  const svg = await res.text();
  assert.match(res.headers.get('content-type'), /^image\/svg\+xml/);
  assert.equal(res.headers.get('cache-control'), 'no-cache, max-age=5');
  assertWellFormed(svg);
  assert.ok(svg.length < 2048, `${svg.length} bytes`);
  for (const color of ['#1A2B3C', '#FF0000', '#00FF00', '#0000FF']) assert.ok(svg.includes(`fill="${color}"`), color);
  assert.equal(svg.match(/fill="none"/g).length, 1, 'one ring, around the active head');
  assert.ok(svg.includes('Head 2: &lt;script&gt;&amp;&quot;&apos;'));
  assert.ok(!svg.includes('<script') && !svg.includes('\u0007') && !svg.includes('style='));
  assert.equal((await get('/v1/badge/heads.svg', { 'If-None-Match': res.headers.get('etag') })).status, 304);

  const statusBadge = await (await get('/v1/badge/status.svg')).text();
  assertWellFormed(statusBadge);
  assert.ok(statusBadge.includes('printing 50%'));
  await poll({ state: 'paused', printS: 9, exception: DETACH });
  const sentinel = await (await get('/v1/badge/sentinel.svg')).text();
  assertWellFormed(sentinel);
  assert.ok(sentinel.includes('>STOP<'));
  assert.equal((await get('/v1/badge/other.svg')).status, 404);
});

// ---- 6. Stored files --------------------------------------------------------------------------

test('stored files: newest 50, cleaned up, and read with GET only', async (t) => {
  const printer = await mockU1(t);
  printer.listing = [
    ...Array.from({ length: 60 }, (_, i) => ({ path: `plate ${i}.gcode`, size: i, modified: 1000 + i, permissions: 'rw' })),
    { path: '../escape.gcode', size: 1, modified: 9999 },
    { path: 'notes.txt', size: 1, modified: 9999 },
    { path: '.thumbs/a.png', size: 1, modified: 9999 },
    { path: 'odd.gcode', size: 'big', modified: null },
    { size: 3 },
    null,
  ];
  const { get, base } = await startLive(t, printer);
  const [body, again] = await Promise.all([0, 1].map(async () => (await get('/api/u1/files')).json()));
  assert.deepEqual([body.ok, body.mode, body.total, body.files.length], [true, 'LIVE', 61, 50]);
  assert.deepEqual(body.files[0], { path: 'plate 59.gcode', size: 59, modified: 1059 });
  assert.ok(body.files.every((f, i) => i === 0 || f.modified <= body.files[i - 1].modified));
  assert.deepEqual(again, body);
  assert.equal(printer.count('/server/files/list'), 1, 'callers share one request');
  assert.equal(printer.seen.find((r) => r.url.startsWith('/server/files/list')).url, '/server/files/list?root=gcodes');
  assert.ok(printer.seen.every((r) => r.method === 'GET'));

  // Nothing is read from the printer after the user disconnects it.
  const link = { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{"u1Connected":false}' };
  await fetch(`${base}/v1/link`, link);
  assert.equal((await get('/api/u1/files')).status, 503);
  assert.equal((await get('/api/u1/files/verify?name=plate%201.gcode')).status, 503);
  assert.equal(printer.count('/server/files/'), 1);

  const demo = await startDemo(t);
  const listed = await (await fetch(`${demo}/api/u1/files`)).json();
  assert.deepEqual([listed.mode, listed.files], ['RECORDED_DEMO', []]);
  assert.match(listed.label, /Demo/);
  assert.equal((await fetch(`${demo}/api/u1/files/verify?name=a.gcode`)).status, 409);
});

test('stored files: verify against the loaded spools, and never on a stale adaptive mesh', async (t) => {
  const printer = await mockU1(t);
  printer.files = { 'sub/tpu #1.gcode': SAMPLE_GCODE, 'moved.gcode': 'redirect', 'huge.gcode': Buffer.alloc(16 * 1024 * 1024 + 1, 59) };
  const { get, base } = await startLive(t, printer, { pin: PIN, roToken: TOKEN });
  const verify = async (route) => {
    const res = await get(route, BEARER);
    return { status: res.status, body: await res.json() };
  };

  // The only active mesh is the adaptive one of an earlier job, so Layer 1 cannot be confirmed.
  const { status, body } = await verify(`/api/u1/files/verify?name=${encodeURIComponent('sub/tpu #1.gcode')}`);
  assert.equal(status, 200, JSON.stringify(body));
  assert.deepEqual([body.ok, body.filename], [true, 'sub/tpu #1.gcode']);
  assert.match(body.receipt.receiptId, /^sha256:/);
  assert.deepEqual([body.bedMeshCheck.ok, body.bedMeshCheck.reason], [null, 'missing-mesh']);
  assert.deepEqual(body.loadout, {
    nozzleMm: 0.6,
    polymers: ['Snapmaker PETG-CF', 'Snapmaker PETG HF', 'Snapmaker PLA Matte', 'Snapmaker TPU 95A HF'],
  });
  assert.deepEqual(body.report.headPolymers, ['PETG-CF', 'PETG', 'PLA', 'TPU'], 'the report names families');
  assert.equal(body.staticVerdict, body.report.verdict);
  assert.notEqual(body.verdict, 'PASS');
  // The file wants PLA in Head 1, which holds PETG-CF. An older engine build says why it cannot tell.
  if (body.headContract) {
    assert.deepEqual([body.headContract.assignmentSolver.currentIdentityValid, body.verdict], [false, 'FAIL']);
  } else assert.match(body.headContractNote, /Rebuild/);

  // A saved full-bed mesh is not tied to a job, and it is read again for each check.
  const mesh = realStatus().bed_mesh;
  const { points } = mesh.profiles.default;
  printer.extra.bed_mesh = { ...mesh, profile_name: 'default', mesh_min: [3, 3], mesh_max: [267, 267], probed_matrix: points };
  const viaPath = await verify(`/api/u1/files/${encodeURIComponent('sub/tpu #1.gcode')}/verify`);
  assert.deepEqual([viaPath.status, viaPath.body.bedMeshCheck.ok], [200, true]);

  for (const name of ['../secret.gcode', 'a/../b.gcode', 'http://evil/x.gcode', 'printer.cfg', '/sub/tpu #1.gcode', '//a.gcode', '']) {
    assert.equal((await verify(`/api/u1/files/verify?name=${encodeURIComponent(name)}`)).status, 400, name);
  }
  assert.equal((await verify('/api/u1/files/verify?name=gone.gcode')).status, 404);
  assert.equal((await verify('/api/u1/files/verify?name=moved.gcode')).status, 502, 'redirects are refused');
  assert.equal((await verify('/api/u1/files/verify?name=huge.gcode')).status, 413);
  const head = await fetch(`${base}/api/u1/files/verify?name=gone.gcode`, { method: 'HEAD', headers: BEARER });
  assert.equal(head.status, 405);
  assert.ok(printer.seen.every((r) => r.method === 'GET'));
});

test('stored files: one check at a time, and an engine failure shows no local path', async (t) => {
  const printer = await mockU1(t);
  printer.files = { 'a.gcode': 'G28\n', 'b.gcode': 'G28\n' };
  const workerPath = path.join(tempDir(t), 'worker.mjs');
  fs.writeFileSync(workerPath, `
    import { parentPort } from 'node:worker_threads';
    parentPort.on('message', ({ id }) => setTimeout(() => parentPort.postMessage({
      id, ok: false, elapsedMs: 1, error: "ENOENT: no such file, open '/Users/someone/web/pkg/drawplate_wasm_bg.wasm'",
    }), 300));
  `);
  const { get } = await startLive(t, printer, { workerPath });
  const verify = async (name) => {
    const res = await get(`/api/u1/files/verify?name=${name}`);
    return [res.status, (await res.json()).code];
  };
  const first = verify('a.gcode');
  await until(() => printer.count('/server/files/gcodes/') === 1);
  assert.deepEqual(await verify('b.gcode'), [409, 'VERIFY_BUSY']);
  assert.deepEqual(await Promise.all([first, verify('a.gcode')]), [[503, 'ENGINE_UNAVAILABLE'], [503, 'ENGINE_UNAVAILABLE']]);
  assert.equal(printer.count('/server/files/gcodes/'), 1, 'the same file joins the running check');
});

test('stored files: an earlier reading cannot pass after the used head changes or the link closes', async (t) => {
  const printer = await mockU1(t);
  printer.files = { 'check.gcode': 'G28\n' };
  const dir = tempDir(t);
  const workerPath = path.join(dir, 'worker.mjs');
  fs.writeFileSync(workerPath, `
    import fs from 'node:fs';
    import { parentPort } from 'node:worker_threads';
    parentPort.on('message', ({ id }) => {
      const flag = new URL('./checking', import.meta.url);
      fs.writeFileSync(flag, '');
      const wait = setInterval(() => {
        if (fs.existsSync(flag)) return;
        clearInterval(wait);
        const heads = [true, false, false, false].map((used) => ({ used }));
        parentPort.postMessage({ id, ok: true, elapsedMs: 1, result: { verdict: 'PASS', report: { heads } } });
      }, 10);
    });
  `);
  const { base, get, poll } = await startLive(t, printer, { workerPath });
  const check = async (change) => {
    const request = get('/api/u1/files/verify?name=check.gcode');
    const flag = path.join(dir, 'checking');
    await until(() => fs.existsSync(flag));
    await change();
    fs.unlinkSync(flag);
    const response = await request;
    const body = await response.json();
    return [response.status, body.verdict ?? body.code];
  };
  const empty = { enabled: true, filament_detected: false };
  assert.deepEqual(await check(() => poll({}, { 'filament_motion_sensor e1_filament': empty })), [200, 'PASS']);
  assert.deepEqual(await check(() => poll({}, { 'filament_motion_sensor e0_filament': empty })), [409, 'SETUP_CHANGED']);
  const closed = await check(() => fetch(`${base}/v1/link`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{"u1Connected":false}',
  }));
  assert.equal(closed[0], 503);
  assert.ok(printer.seen.every((r) => r.method === 'GET'));
});

test('stored files: head requirements come from the file, not from the loaded spools', () => {
  const gcode = [
    '; nozzle_diameter = 0.6,0.6,0.6,0.6',
    '; filament_type = PETG;PLA;PLA;PLA',
    '; nozzle_temperature_initial_layer = 245,215,215,215',
    '; nozzle_temperature = 237,215,215,215',
    '; layer_height = 0.24',
    'T0',
    'SET_PRESSURE_ADVANCE ADVANCE=0.03',
    'T1',
    'SET_PRESSURE_ADVANCE EXTRUDER=extruder3 ADVANCE=0.04',
  ].join('\r\n');
  const report = { heads: [{ used: true, maxTempTargetC: 245 }, { used: true, maxTempTargetC: 215 }, {}, {}] };
  const requirements = slicedHeadRequirements(gcode, report);
  assert.deepEqual(requirements[0], {
    toolIndex: 0,
    used: true,
    material: 'PETG',
    nozzleMm: 0.6,
    firstLayerTempC: 245,
    minTempC: 237,
    maxTempC: 245,
    minDepositionTempC: null,
    maxDepositionTempC: null,
    hasExplicitPa: true,
    layerHeightMm: 0.24,
  });
  assert.deepEqual(requirements.map((r) => r.hasExplicitPa), [true, false, false, true]);
  assert.equal(slicedHeadRequirements('G28\n', report), null, 'no headers, no guess');
  assert.equal(slicedHeadRequirements(gcode, { heads: [] }), null);

  const { bays } = parseStatus({ status: { ...realStatus(), print_stats: { state: 'standby' } } }).payload;
  const live = liveHeadStates(bays);
  assert.deepEqual(live.map((h) => h.head), [1, 2, 3, 4]);
  assert.deepEqual([live[0].rfidHotendMinC, live[0].rfidSku, live[2].dockState, live[3].feedState], [240, 34308, 'ACTIVATE', 'loaded']);
  // The first layer temperature on each tag reaches the engine too, which warns when the file is cooler.
  assert.equal(live[0].rfidFirstLayerC, 255);
  assert.deepEqual(live.map((h) => h.rfidFirstLayerC), bays.map((bay) => bay.rfid.firstLayerTempC));
});

test('stored files: a lone header temperature is never spread across different heads', () => {
  // The Showdown header: four filaments, and one scalar temperature that belongs to PETG-CF.
  const gcode = [
    '; filament_type = PETG-CF;PETG;PLA;TPU',
    '; nozzle_temperature = 255',
    '; nozzle_temperature_initial_layer = 255',
  ].join('\n');
  const heads = [[255, 255], [245, 255], [215, 215], [230, 230]].map(([min, max]) => ({
    used: true,
    minDepositionTempC: min,
    maxDepositionTempC: max,
    maxTempTargetC: max,
  }));
  const temps = (r) => [r.firstLayerTempC, r.minTempC, r.maxTempC];
  const requirements = slicedHeadRequirements(gcode, { heads });
  assert.deepEqual([requirements[2].material, ...temps(requirements[2])], ['PLA', null, 215, 215]);
  assert.deepEqual(requirements.map(temps), [[null, 255, 255], [null, 245, 255], [null, 215, 215], [null, 230, 230]]);

  // With one head printing, the lone value can only mean that head.
  const alone = slicedHeadRequirements(gcode, { heads: [{}, {}, { used: true }, {}] });
  assert.deepEqual(temps(alone[2]), [255, 255, 255]);
  assert.deepEqual(temps(alone[0]), [null, null, null]);
  // What that head was measured printing at still wins over the header.
  const measured = slicedHeadRequirements(gcode, { heads: [{}, {}, heads[2], {}] })[2];
  assert.deepEqual([measured.minTempC, measured.maxTempC], [215, 215]);
});

// ---- 7. MCP and OpenAPI -----------------------------------------------------------------------

/** Runs one MCP process and returns the result of each call, in order. */
async function mcp(calls, { script = path.join(COCKPIT_DIR, 'mcp.mjs'), workspace, env = {} } = {}) {
  const args = [script, ...(workspace ? ['--workspace', workspace] : [])];
  const child = spawn(process.execPath, args, {
    stdio: ['pipe', 'pipe', 'inherit'],
    env: { ...process.env, DRAWPLATE_MCP_OUT_DIR: '', DRAWPLATE_RO_TOKEN: '', ...env },
  });
  let out = '';
  child.stdout.on('data', (chunk) => (out += chunk));
  calls.forEach(([method, params], i) => child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: i + 1, method, params })}\n`));
  child.stdin.end();
  assert.equal(await new Promise((resolve) => child.on('close', resolve)), 0);
  const replies = out.trim().split('\n').map(JSON.parse).sort((a, b) => a.id - b.id);
  return replies.map((r) => r.result);
}
const call = (name, args = {}) => ['tools/call', { name: `drawplate_${name}`, arguments: args }];
const text = (result) => result.content[0].text;

const MESH = { profileName: 'default', meshMin: [3, 3], meshMax: [267, 267], points: [[0, 0.1], [0.1, 0.2]], fadeEnd: 0 };
const FOOTPRINT = { minX: 100, maxX: 170, minY: 90, maxY: 180 };
const HEADS = [1, 2, 3, 4].map((head) => ({ head, material: 'PLA', feedState: 'loaded' }));
const NEEDS = [{ toolIndex: 0, used: true, material: 'PLA' }];
const TELEMETRY = `${JSON.stringify({ at: '2026-12-22T00:00:00.000Z', state: 'complete', layer: 1, totalLayers: 1 })}\n`;

test('mcp: the four solver tools are listed and run on the real engine', async () => {
  const [list, bed, heads, audit] = await mcp([
    ['tools/list'],
    call('analyze_bed_topography', { mesh: MESH, footprint: FOOTPRINT }),
    call('evaluate_head_contract', { requirements: NEEDS, live: HEADS }),
    call('audit_run', { sample: 'clean-four-head', telemetry: TELEMETRY }),
  ]);
  const names = list.tools.map((tool) => tool.name);
  for (const name of ['analyze_bed_topography', 'translate_3mf_xy', 'evaluate_head_contract', 'audit_run']) {
    assert.ok(names.includes(`drawplate_${name}`), name);
  }
  assert.ok(list.tools.every((tool) => tool.inputSchema.type === 'object' && tool.description));
  for (const result of [bed, heads]) {
    // web/pkg may hold an engine from before these solvers. Any other failure is a real one.
    if (result.isError) assert.match(text(result), /does not include \w+ yet\. Rebuild/);
    else assert.ok(JSON.parse(text(result)));
  }
  assert.equal(audit.isError, undefined, text(audit));
  assert.equal(JSON.parse(text(audit)).schema, 'drawplate.run-audit/v1');
});

test('mcp: every solver argument reaches the engine, and files stay inside the workspace', async (t) => {
  // The real server and worker, with an engine that answers with what it was given.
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
    const text = (bytes) => new TextDecoder().decode(bytes);
    export default async function init() {}
    export const inspect_upload_kind = (bytes) => text(bytes).startsWith('SLICED') ? 'sliced_3mf' : 'project_3mf';
    export const analyze_bed_topography_json = (mesh, footprint) => JSON.stringify({ mesh: JSON.parse(mesh), footprint: JSON.parse(footprint) });
    export const evaluate_head_contract_json = (requirements, live) => JSON.stringify({ requirements: JSON.parse(requirements), live: JSON.parse(live) });
    export const translate_3mf_xy = (bytes, dx, dy) => new TextEncoder().encode(text(bytes) + ' moved ' + dx + ' ' + dy);
    export const audit_print_run_json = (gcode, telemetry, peel) => JSON.stringify({ gcode: text(gcode), telemetry: text(telemetry), peel: peel && text(peel) });
  `);
  const workspace = tempDir(t);
  const files = { 'part.3mf': 'PROJECT', 'done.gcode.3mf': 'SLICED', 'run.jsonl': TELEMETRY, 'peel.json': '{"peel":1}', 'taken.3mf': 'KEEP' };
  for (const [name, body] of Object.entries(files)) fs.writeFileSync(path.join(workspace, name), body);
  const script = path.join(root, 'cockpit', 'mcp.mjs');
  const move = { inputPath: 'part.3mf', outputPath: 'moved.3mf', dxMm: -4, dyMm: 2.5 };

  const [bed, heads, moved, audit, ...refused] = await mcp([
    call('analyze_bed_topography', { mesh: MESH, footprint: FOOTPRINT }),
    call('evaluate_head_contract', { requirements: NEEDS, live: HEADS }),
    call('translate_3mf_xy', move),
    call('audit_run', { gcode: 'G28', telemetryPath: 'run.jsonl', peelReceiptPath: 'peel.json' }),
    call('translate_3mf_xy', { ...move, outputPath: 'taken.3mf' }),
    call('translate_3mf_xy', { ...move, outputPath: '../out.3mf' }),
    call('translate_3mf_xy', { ...move, outputPath: undefined }),
    call('translate_3mf_xy', { ...move, outputPath: 'x.3mf', dxMm: '4' }),
    call('translate_3mf_xy', { ...move, outputPath: 'x.3mf', inputPath: 'done.gcode.3mf' }),
    call('analyze_bed_topography', { mesh: MESH }),
    call('audit_run', { gcode: 'G28' }),
    call('audit_run', { gcode: 'G28', telemetryPath: 'part.3mf' }),
  ], { script, workspace });
  assert.deepEqual(JSON.parse(text(bed)), { mesh: MESH, footprint: FOOTPRINT });
  assert.deepEqual(JSON.parse(text(heads)), { requirements: NEEDS, live: HEADS });
  assert.deepEqual(JSON.parse(text(audit)), { gcode: 'G28', telemetry: TELEMETRY, peel: '{"peel":1}' });
  const { outputPath, output3mfBytes } = JSON.parse(text(moved));
  assert.equal(fs.readFileSync(outputPath, 'utf8'), 'PROJECT moved -4 2.5');
  assert.equal(output3mfBytes, 20);
  refused.forEach((result, i) => assert.equal(result.isError, true, `refusal ${i}`));
  assert.match(text(refused[4]), /slice it again/);
  assert.equal(fs.readFileSync(path.join(workspace, 'taken.3mf'), 'utf8'), 'KEEP');
  assert.deepEqual(fs.readdirSync(workspace).sort(), [...Object.keys(files), 'moved.3mf'].sort());

  const [noWorkspace] = await mcp([call('translate_3mf_xy', { base64_3mf: 'UEs=', outputPath: 'a.3mf', dxMm: 1, dyMm: 1 })], { script });
  assert.match(text(noWorkspace), /--workspace/);
});

test('mcp: an audit of a workspace file checks the telemetry against its filename', async (t) => {
  const workspace = tempDir(t);
  const row = { state: 'printing', layer: 1, totalLayers: 1, filename: 'part.gcode' };
  const jsonl = [row, { ...row, state: 'complete' }].map((r) => JSON.stringify(r)).join('\n');
  for (const name of ['part.gcode', 'other.gcode']) fs.writeFileSync(path.join(workspace, name), SAMPLE_GCODE);
  fs.writeFileSync(path.join(workspace, 'run.jsonl'), jsonl);

  const results = await mcp([
    call('audit_run', { inputPath: 'part.gcode', telemetryPath: 'run.jsonl' }),
    call('audit_run', { inputPath: 'other.gcode', telemetryPath: 'run.jsonl' }),
    call('audit_run', { gcode: SAMPLE_GCODE.toString('utf8'), telemetryPath: 'run.jsonl' }),
  ], { workspace });
  const [same, different, inline] = results.map((r) => JSON.parse(text(r)).checks.find((c) => c.id === 'job_identity'));
  assert.deepEqual([same.passed, same.status], [true, undefined], same.detail);
  assert.deepEqual([different.passed, different.status], [false, undefined], different.detail);
  assert.deepEqual([inline.passed, inline.status], [false, 'UNCONFIRMED'], inline.detail);
});

test('mcp: the live snapshot reads the local cockpit with the read-only token', async (t) => {
  const base = await startDemo(t, { pin: PIN, roToken: TOKEN });
  const env = { DRAWPLATE_PORT: new URL(base).port };
  const [ok] = await mcp([call('live_snapshot')], { env: { ...env, DRAWPLATE_RO_TOKEN: TOKEN } });
  const { status, hardwareHealth } = JSON.parse(text(ok));
  assert.deepEqual([status.mode, status.heads.length, hardwareHealth.bays.length], ['RECORDED_DEMO', 4, 4]);
  const [denied] = await mcp([call('live_snapshot')], { env });
  assert.equal(denied.isError, true);
  assert.match(text(denied), /DRAWPLATE_RO_TOKEN/);
});

test('openapi: the documented token scope is exactly what the server allows', () => {
  const sample = (route) => route.replace('{kind}', 'heads').replace('{path}', 'a.gcode');
  for (const [route, methods] of Object.entries(OPENAPI_SPEC.paths)) {
    for (const [method, op] of Object.entries(methods)) {
      const documented = op.security.some((s) => 'readOnlyToken' in s);
      assert.equal(documented, method === 'get' && isTelemetryReadRoute(sample(route)), `${method} ${route}`);
      assert.ok(op.summary && op.responses, `${method} ${route}`);
      for (const [, name] of route.matchAll(/\{(\w+)\}/g)) {
        assert.ok(op.parameters?.some((p) => p.in === 'path' && p.name === name), `${route} documents ${name}`);
      }
    }
  }
  for (const route of [...ALLOWED, ...DENIED].filter((r) => !/\/(run|heads|status|sentinel)[/.]|^\/(app)?$/.test(r))) {
    assert.ok(OPENAPI_SPEC.paths[route], route);
  }
  // The reference names every route the schema has.
  const docs = fs.readFileSync(path.join(REPO_ROOT, 'docs', 'api.md'), 'utf8');
  for (const route of Object.keys(OPENAPI_SPEC.paths)) assert.ok(docs.includes(route), `docs/api.md is missing ${route}`);
});

test('copy: no long dashes, middots or banned words in the files behind this API', () => {
  const banned = new RegExp(`[\\u2013\\u2014\\u00b7]|\\b${['cou', 'pon'].join('')}`, 'i');
  const files = fs.readdirSync(COCKPIT_DIR).filter((f) => f.endsWith('.mjs')).map((f) => path.join(COCKPIT_DIR, f));
  files.push(fileURLToPath(import.meta.url), path.join(REPO_ROOT, 'docs', 'api.md'));
  for (const file of files) assert.doesNotMatch(fs.readFileSync(file, 'utf8'), banned, file);
});

test('stored files: a tool change is not a setup change, a dock fault or two picked-up heads is', async (t) => {
  const printer = await mockU1(t);
  printer.files = { 'swap.gcode': 'G28\n' };
  const dir = tempDir(t);
  const workerPath = path.join(dir, 'worker.mjs');
  fs.writeFileSync(workerPath, `
    import fs from 'node:fs';
    import { parentPort } from 'node:worker_threads';
    parentPort.on('message', ({ id }) => {
      const flag = new URL('./checking', import.meta.url);
      fs.writeFileSync(flag, '');
      const wait = setInterval(() => {
        if (fs.existsSync(flag)) return;
        clearInterval(wait);
        const heads = [true, true, false, false].map((used) => ({ used }));
        parentPort.postMessage({ id, ok: true, elapsedMs: 1, result: { verdict: 'PASS', report: { heads } } });
      }, 10);
    });
  `);
  const { get, poll } = await startLive(t, printer, { workerPath });
  const parked = { state: 'PARKED', park_pin: true, active_pin: false, grab_valid_pin: false };
  const picked = { state: 'ACTIVATE', park_pin: false, active_pin: true, grab_valid_pin: true };
  const moving = { state: 'PARKED', park_pin: undefined, active_pin: undefined, grab_valid_pin: undefined };
  const names = ['extruder', 'extruder1', 'extruder2', 'extruder3'];
  const docks = (...list) => Object.fromEntries(names.map((name, i) => [name, { ...realStatus()[name], ...list[i] }]));
  const check = async (before, after) => {
    await poll({}, docks(...before));
    const request = get('/api/u1/files/verify?name=swap.gcode');
    const flag = path.join(dir, 'checking');
    await until(() => fs.existsSync(flag));
    await poll({}, docks(...after));
    fs.unlinkSync(flag);
    const response = await request;
    const body = await response.json();
    return [response.status, body.verdict ?? body.code];
  };
  const one = [picked, parked, parked, parked];
  const two = [parked, picked, parked, parked];
  const changed = [409, 'SETUP_CHANGED'];
  assert.deepEqual(await check(one, two), [200, 'PASS'], 'a normal swap');
  assert.deepEqual(await check(one, [moving, parked, parked, parked]), [200, 'PASS'], 'a head on the move');
  assert.deepEqual(await check(one, [{ ...picked, park_pin: true }, parked, parked, parked]), changed, 'a used head at fault');
  assert.deepEqual(await check(one, [parked, parked, picked, picked]), changed, 'two heads picked up, neither used');
});
