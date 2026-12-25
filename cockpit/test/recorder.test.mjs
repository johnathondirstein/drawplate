import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { createFlightRecorder, sanitizeJobName } from '../flight-recorder.mjs';
import { createCockpitServer, isLoopbackAddress } from '../server.mjs';

const JPEG = Buffer.from([0xff, 0xd8, 0x42, 0xff, 0xd9]);
const PLENTY = () => ({ bavail: 10_000_000, bsize: 4096 });

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-rec-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function harness(t, options = {}) {
  const baseDir = options.baseDir || tempDir(t);
  const clock = { ms: new Date(2026, 11, 22, 14, 10).getTime() };
  const recorder = createFlightRecorder({
    baseDir,
    statfs: PLENTY,
    getSnapshot: async () => ({ jpeg: JPEG, at: clock.ms }),
    now: () => new Date(clock.ms),
    ...options,
  });
  const see = (overrides = {}, swap = null) => {
    clock.ms += 1000;
    recorder.observe(
      {
        eventTime: clock.ms / 1000,
        state: 'printing',
        file: 'jobs/My Part (v2).gcode',
        layer: 0,
        head: 1,
        printS: clock.ms / 1000,
        progressPct: 1,
        bedC: 60,
        nozzleC: [200, 20, 20, 20],
        lightOn: true,
        ...overrides,
      },
      swap
    );
  };
  const manifest = (run = recorder.state().run) =>
    JSON.parse(fs.readFileSync(path.join(baseDir, run, 'manifest.json'), 'utf8'));
  return { recorder, baseDir, clock, see, manifest };
}

test('stills on start, layer, swap, pause, every 60 s paused, resume and end', async (t) => {
  const { recorder, baseDir, clock, see, manifest } = harness(t);
  assert.equal(recorder.arm(), true);
  see({ state: 'standby' });
  assert.deepEqual(fs.readdirSync(baseDir), [], 'armed but idle writes nothing');
  see();
  see({ layer: 1 });
  see({ layer: 1 });
  see({ layer: 2, head: 2 }, { from: 1, to: 2 });
  see({ layer: 2, head: 2, state: 'paused' });
  see({ layer: 2, head: 2, state: 'paused' });
  clock.ms += 60_000;
  see({ layer: 2, head: 2, state: 'paused' });
  see({ layer: 2, head: 2 });
  see({ layer: 5, head: 2 });
  see({ layer: 0, head: 2 });
  see({ layer: 5, head: 2 });
  see({ state: 'complete', layer: 5 });
  await recorder.idle();

  const m = manifest();
  assert.equal(m.schema, 'drawplate.recording/v1');
  assert.equal(m.run, '20261222-1410-My-Part-v2');
  assert.equal(m.jobFile, 'My Part (v2).gcode');
  assert.equal(m.state, 'complete');
  assert.ok(m.endedAt);
  assert.deepEqual(
    m.stills.map((s) => `${s.kind}:${s.layer}`),
    ['start:0', 'layer:1', 'layer:2', 'swap:2', 'pause:2', 'pause:2', 'resume:2', 'layer:5', 'end:5']
  );
  assert.deepEqual(m.missedLayers, [3, 4]);
  assert.deepEqual([m.stills[3].fromHead, m.stills[3].toHead], [1, 2]);
  for (const still of m.stills) {
    const bytes = fs.readFileSync(path.join(baseDir, m.run, still.file));
    assert.equal(still.sha256, createHash('sha256').update(bytes).digest('hex'));
  }
  const rows = fs.readFileSync(path.join(baseDir, m.run, 'telemetry.jsonl'), 'utf8').trim().split('\n').map(JSON.parse);
  assert.equal(rows.length, 12);
  assert.ok(rows.every((r) => Date.parse(r.at) && r.state));
  assert.deepEqual(recorder.state(), { state: 'idle', run: m.run, stills: 9, missedLayers: 2 });
  assert.ok(!fs.readdirSync(path.join(baseDir, m.run)).some((f) => f.endsWith('.tmp')));
});

test('a rerun in the same minute gets a new folder and never touches the old one', async (t) => {
  const first = harness(t);
  first.recorder.arm();
  first.see();
  first.see({ state: 'cancelled' });
  await first.recorder.idle();
  const run = first.recorder.state().run;
  const snapshotOf = () =>
    fs.readdirSync(path.join(first.baseDir, run)).map((f) => [f, fs.readFileSync(path.join(first.baseDir, run, f), 'hex')]);
  const before = snapshotOf();

  const again = harness(t, { baseDir: first.baseDir });
  again.recorder.arm();
  again.see();
  again.see({ state: 'error' });
  await again.recorder.idle();
  assert.equal(again.recorder.state().run, `${run}-2`);
  assert.deepEqual(again.manifest().stills.map((s) => s.kind), ['start', 'error']);
  assert.deepEqual(snapshotOf(), before);
});

test('a new print seen without an idle gap starts its own run', async (t) => {
  const { recorder, baseDir, see } = harness(t);
  recorder.arm();
  see({ layer: 40, printS: 900 });
  see({ layer: 1, printS: 5 });
  see({ state: 'complete', layer: 1 });
  await recorder.idle();
  assert.equal(fs.readdirSync(baseDir).length, 2);
});

test('below the free-space floor recording stops and nothing is deleted', async (t) => {
  let free = 10_000_000;
  const { recorder, baseDir, see, manifest } = harness(t, { statfs: () => ({ bavail: free, bsize: 4096 }) });
  recorder.arm();
  see();
  await recorder.idle();
  const run = recorder.state().run;
  const before = fs.readdirSync(path.join(baseDir, run)).sort();
  free = 1000;
  see({ layer: 1 });
  see({ layer: 2 });
  await recorder.idle();
  assert.equal(recorder.state().state, 'disk-low');
  assert.equal(recorder.isArmed(), false);
  assert.equal(manifest(run).state, 'disk-low');
  assert.deepEqual(fs.readdirSync(path.join(baseDir, run)).sort(), before);
  assert.equal(recorder.arm(), false, 'cannot re-arm while the disk is full');
});

test('a dark chamber is logged, and a dead camera does not stop the log', async (t) => {
  t.mock.method(console, 'warn', () => {});
  const { recorder, baseDir, see, manifest } = harness(t, {
    getSnapshot: async () => {
      throw new Error('connect ECONNREFUSED 192.168.77.5:80');
    },
  });
  recorder.arm();
  see({ lightOn: false });
  see({ layer: 1, lightOn: false });
  await recorder.idle();
  const run = recorder.state().run;
  assert.equal(manifest(run).lightOffWarned, true);
  assert.equal(console.warn.mock.callCount(), 1);
  assert.equal(manifest(run).stills.length, 0);
  const log = fs.readFileSync(path.join(baseDir, run, 'telemetry.jsonl'), 'utf8');
  assert.ok(log.includes('still-failed'));
  assert.ok(!log.includes('192.168'), 'camera errors are never written with their address');
});

test('a camera that falls behind loses intermediate stills, is logged, and keeps the last one', async (t) => {
  let release;
  const gate = new Promise((resolve) => (release = resolve));
  const { recorder, baseDir, see, manifest } = harness(t, {
    getSnapshot: () => gate.then(() => ({ jpeg: JPEG, at: Date.now() })),
  });
  recorder.arm();
  for (let layer = 0; layer < 20; layer += 1) see({ layer });
  see({ state: 'complete', layer: 19 });
  release();
  await recorder.idle();
  const kinds = manifest().stills.map((s) => s.kind);
  assert.equal(kinds.length, 9);
  assert.equal(kinds.at(-1), 'end');
  const log = fs.readFileSync(path.join(baseDir, recorder.state().run, 'telemetry.jsonl'), 'utf8');
  assert.equal(log.match(/still-skipped/g).length, 12);
});

test('job names are sanitized and run or still paths cannot escape', (t) => {
  assert.equal(sanitizeJobName('../../etc/passwd'), 'passwd');
  assert.equal(sanitizeJobName('plate 1.gcode.3mf'), 'plate-1');
  assert.equal(sanitizeJobName('..'), 'job');
  assert.equal(sanitizeJobName(''), 'job');
  const { recorder, baseDir } = harness(t);
  const run = '20261222-1410-x';
  fs.mkdirSync(path.join(baseDir, run));
  fs.writeFileSync(path.join(baseDir, run, '0001-start-L0.jpg'), JPEG);
  fs.writeFileSync(path.join(baseDir, 'outside.jpg'), JPEG);
  fs.symlinkSync(path.join(baseDir, 'outside.jpg'), path.join(baseDir, run, '0002-layer-L1.jpg'));
  fs.symlinkSync(path.join(baseDir, run), path.join(baseDir, '20261222-1411-link'));
  assert.ok(recorder.stillPath(run, '0001-start-L0.jpg'));
  assert.equal(recorder.stillPath(run, '0002-layer-L1.jpg'), null);
  assert.equal(recorder.stillPath('20261222-1411-link', '0001-start-L0.jpg'), null);
  assert.equal(recorder.stillPath('..', '0001-start-L0.jpg'), null);
  assert.equal(recorder.stillPath(run, '../outside.jpg'), null);
});

async function mockU1(t) {
  const printer = { state: 'printing', layer: 1, head: 'extruder' };
  const server = http.createServer((req, res) => {
    if (req.url.startsWith('/webcam/snapshot.jpg')) return res.end(JPEG);
    res.end(
      JSON.stringify({
        result: {
          eventtime: Date.now() / 1000,
          status: {
            print_stats: {
              state: printer.state,
              filename: 'bracket.gcode',
              info: { current_layer: printer.layer, total_layer: 9 },
            },
            toolhead: { extruder: printer.head },
          },
        },
      })
    );
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  printer.port = server.address().port;
  return printer;
}

async function cockpit(t, printer, options = {}) {
  const dir = tempDir(t);
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.port,
    cameraPort: printer.port,
    pollIntervalMs: 60_000,
    recordDir: dir,
    cameraOptions: { lockDir: tempDir(t) },
    recorderOptions: { statfs: PLENTY },
    ...options,
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const close = () => new Promise((resolve) => (server.listening ? server.close(() => resolve()) : resolve()));
  t.after(close);
  await server.pollMoonrakerOnce();
  return { server, dir, close, base: `http://127.0.0.1:${server.address().port}` };
}

const toggle = (base, recording, headers = {}) =>
  fetch(`${base}/v1/recorder`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...headers },
    body: JSON.stringify({ recording }),
  });

test('end to end: arm over HTTP, record, browse, and leak no printer address', async (t) => {
  const printer = await mockU1(t);
  const { server, dir, base, close } = await cockpit(t, printer);
  const armed = await (await toggle(base, true)).json();
  assert.equal(armed.armed, true);
  await server.pollMoonrakerOnce();
  Object.assign(printer, { layer: 2, head: 'extruder2' });
  await server.pollMoonrakerOnce();
  await server.recorder.idle();

  const listing = await (await fetch(`${base}/api/recorder`)).json();
  assert.equal(listing.state, 'recording');
  assert.equal(listing.runs.length, 1);
  const { run } = listing;
  const manifest = await (await fetch(`${base}/api/recorder/${run}/index.json`)).json();
  assert.deepEqual(manifest.stills.map((s) => s.kind), ['start', 'layer', 'swap']);
  const still = await fetch(`${base}/api/recorder/${run}/${manifest.stills[0].file}`);
  assert.equal(still.headers.get('content-type'), 'image/jpeg');
  assert.deepEqual(Buffer.from(await still.arrayBuffer()), JPEG);
  const status = await (await fetch(`${base}/api/status`)).json();
  assert.deepEqual(status.recorder, { state: 'recording', run, stills: 3, missedLayers: 0 });

  for (const bad of [
    `${run}/manifest.json`,
    `${run}/telemetry.jsonl`,
    `${run}/..%2F..%2Fsecret`,
    '..%2F..%2Fetc/index.json',
    '%2e%2e/index.json',
    'nope/index.json',
  ]) {
    assert.equal((await fetch(`${base}/api/recorder/${bad}`)).status, 404, bad);
  }

  // Shutdown closes the run that is still open.
  await close();
  const final = JSON.parse(fs.readFileSync(path.join(dir, run, 'manifest.json'), 'utf8'));
  assert.equal(final.state, 'idle');
  assert.ok(final.endedAt);
  for (const file of ['manifest.json', 'telemetry.jsonl']) {
    const text = fs.readFileSync(path.join(dir, run, file), 'utf8');
    assert.ok(!text.includes('127.0.0.1') && !text.includes(String(printer.port)), file);
  }
});

test('--record arms from startup', async (t) => {
  const printer = await mockU1(t);
  const record = tempDir(t);
  const { server } = await cockpit(t, printer, { record });
  await server.recorder.idle();
  assert.equal(fs.readdirSync(record).length, 1);
});

/** Deliver a request whose socket peer is chosen by the test. */
function fromPeer(server, remoteAddress, headers) {
  return new Promise((resolve) => {
    const req = Object.assign(new EventEmitter(), {
      method: 'POST',
      url: '/v1/recorder',
      headers: { 'content-type': 'application/json', ...headers },
      socket: { remoteAddress },
    });
    let status = 0;
    server.emit('request', req, {
      writeHead: (code) => {
        status = code;
      },
      end: () => resolve(status),
    });
  });
}

test('POST /v1/recorder is 403 off loopback, even with a forged Host, and checks everything else', async (t) => {
  const printer = await mockU1(t);
  const { server, base } = await cockpit(t, printer, { host: '0.0.0.0', pin: '4829-test-pin' });
  const host = { host: 'localhost:7894' };
  assert.equal(await fromPeer(server, '192.168.1.50', host), 403);
  assert.equal(await fromPeer(server, '::ffff:10.0.0.7', host), 403);
  assert.equal(await fromPeer(server, '127.0.0.1', { host: '192.168.1.20:7894' }), 403);
  assert.equal(server.recorder.isArmed(), false);
  assert.equal((await toggle(base, true, { Origin: 'https://evil.example' })).status, 403);
  assert.equal((await toggle(base, true)).status, 401);
  assert.deepEqual(
    ['127.0.0.1', '::1', '::ffff:127.0.0.1', '10.0.0.1', '127.0.0.1.evil', undefined].map(isLoopbackAddress),
    [true, true, true, false, false, false]
  );

  const open = await cockpit(t, printer);
  const send = (body, type) =>
    fetch(`${open.base}/v1/recorder`, { method: 'POST', headers: { 'Content-Type': type }, body });
  assert.equal((await send('recording=true', 'application/x-www-form-urlencoded')).status, 415);
  assert.equal((await send('{"recording":"yes"}', 'application/json')).status, 400);
  assert.equal((await send('{', 'application/json')).status, 400);
  assert.equal((await send(' '.repeat(2000), 'application/json')).status, 413);
  assert.equal(open.server.recorder.isArmed(), false);
  assert.equal((await toggle(open.base, true)).status, 200);
  assert.equal((await (await toggle(open.base, false)).json()).armed, false);
  for (const method of ['PUT', 'PATCH', 'DELETE']) {
    assert.equal((await fetch(`${open.base}/v1/recorder`, { method })).status, 405);
  }
});

test('demo mode never records and never lists local recordings', async (t) => {
  const server = createCockpitServer({ demo: true });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const base = `http://127.0.0.1:${server.address().port}`;
  assert.equal((await toggle(base, true)).status, 409);
  const listing = await (await fetch(`${base}/api/recorder`)).json();
  assert.deepEqual([listing.armed, listing.state, listing.runs], [false, 'idle', []]);
});
