/** The HTTP server, camera and Sentinel under stress. Every connection and listener has to be given back. */
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { createEventHub, EVENT_TOPICS } from '../ecosystem.mjs';
import { CHECKED_TTL_MS, createOrcaBridge } from '../orca-bridge.mjs';
import { createSentinel } from '../sentinel.mjs';
import { createCockpitServer } from '../server.mjs';
import { CAMERA_PATHS } from '../u1-camera.mjs';
import { fakeOrca, fakeProfiles, projectArchive } from './orca-fixture.mjs';
import { listen, open, openConnections, tempDir, until } from './stress-tools.mjs';

// ---- Event streams ----------------------------------------------------------------------------

test('an SSE connect and disconnect storm leaves no client, timer or connection behind', async (t) => {
  const status = { mode: 'LIVE', state: 'printing', stale: false, layer: 1, heads: [], bays: [] };
  const hub = createEventHub({ getState: () => ({ status, sentinel: null }), keepAliveMs: 1, maxClients: 1000, maxPerPeer: 1000 });
  t.after(() => hub.close());
  const responses = [];
  const server = http.createServer((_req, res) => {
    responses.push(res);
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    hub.add(res, { peer: 'test', topics: new Set(EVENT_TOPICS) });
  });
  const port = await listen(t, server);
  for (let wave = 0; wave < 10; wave += 1) {
    const clients = Array.from({ length: 20 }, () => open(port, '/'));
    // Half go away before the server has answered, the rest while events are being sent.
    for (const { req } of clients.slice(0, 10)) req.destroy();
    await Promise.all(clients.slice(10).map((c) => c.answered));
    status.layer += 1;
    hub.observe();
    for (const { req } of clients.slice(10)) req.destroy();
  }
  await until(async () => (await openConnections(server)) === 0, 'every connection closing');
  await until(() => hub.clientCount() === 0, 'every client leaving');
  assert.ok(responses.length >= 100);
  const written = responses.map((res) => res.socket?.bytesWritten ?? 0);
  hub.observe();
  await sleep(20);
  assert.deepEqual(responses.map((res) => res.socket?.bytesWritten ?? 0), written, 'nothing is sent to anyone who left');
});

test('after a storm the cockpit still has a place for the same device', async (t) => {
  const server = createCockpitServer({ demo: true });
  const port = await listen(t, server);
  for (let wave = 0; wave < 10; wave += 1) {
    const clients = Array.from({ length: 6 }, () => open(port, '/v1/printer/events'));
    const statuses = (await Promise.all(clients.map((c) => c.answered))).map((res) => res.statusCode).sort();
    // Three streams for each device. A place that leaked in an earlier wave would refuse more.
    assert.deepEqual(statuses, [200, 200, 200, 503, 503, 503], `wave ${wave}`);
    for (const { req } of clients) req.destroy();
    await until(async () => (await openConnections(server)) === 0, 'every connection closing');
  }
});

test('an event client that takes nothing is let go, and one that catches up is kept', async (t) => {
  const status = { mode: 'LIVE', state: 'printing', stale: false, layer: 1, heads: [], bays: [] };
  const hub = createEventHub({ getState: () => ({ status, sentinel: null }), keepAliveMs: 5, stallMs: 150 });
  t.after(() => hub.close());
  const client = () => {
    const res = new EventEmitter();
    res.write = () => {
      res.writableNeedDrain = true;
    };
    res.end = () => {};
    res.destroy = () => {
      res.destroyed = true;
      res.emit('close');
    };
    hub.add(res, { peer: 'test', topics: new Set(EVENT_TOPICS) });
    return res;
  };
  const stuck = client();
  const slow = client();
  const reading = setInterval(() => {
    slow.writableNeedDrain = false;
    slow.emit('drain');
  }, 20);
  t.after(() => clearInterval(reading));
  await until(() => stuck.destroyed, 'the stuck client being let go');
  assert.equal(slow.destroyed, undefined);
  assert.equal(hub.clientCount(), 1);
});

// ---- Printer connections ----------------------------------------------------------------------

test('the camera never has two upstream requests, whatever viewers and snapshots do', async (t) => {
  const picture = Buffer.concat([Buffer.from([0xff, 0xd8]), Buffer.from('frame'), Buffer.from([0xff, 0xd9])]);
  const upstream = { now: 0, most: 0, total: 0, methods: new Set() };
  const printer = http.createServer((req, res) => {
    upstream.methods.add(req.method);
    if (req.url.startsWith('/printer/objects/query')) {
      res.end(JSON.stringify({ result: { eventtime: 1, status: { print_stats: { state: 'standby' } } } }));
      return;
    }
    upstream.total += 1;
    upstream.now += 1;
    upstream.most = Math.max(upstream.most, upstream.now);
    let timer = null;
    res.on('close', () => {
      clearTimeout(timer);
      upstream.now -= 1;
    });
    if (req.url === CAMERA_PATHS.stream) {
      res.writeHead(200, { 'Content-Type': 'multipart/x-mixed-replace; boundary=frame' });
      timer = setInterval(() => {
        res.write(`--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ${picture.length}\r\n\r\n`);
        res.write(picture);
        res.write('\r\n');
      }, 5);
    } else {
      timer = setTimeout(() => {
        res.writeHead(200, { 'Content-Type': 'image/jpeg' });
        res.end(picture);
      }, 10);
    }
  });
  const upstreamPort = await listen(t, printer);
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: upstreamPort,
    cameraPort: upstreamPort,
    pollIntervalMs: 60_000,
    cameraOptions: { lockDir: tempDir(t), idleCloseMs: 20, tickMs: 5, ttlMs: 1 },
  });
  const port = await listen(t, server);
  await server.pollMoonrakerOnce();

  for (let wave = 0; wave < 6; wave += 1) {
    const snapshots = Array.from({ length: 10 }, () => open(port, '/api/camera/snapshot'));
    const viewers = Array.from({ length: 5 }, () => open(port, '/api/camera/stream'));
    const answers = await Promise.all([...snapshots, ...viewers].map((c) => c.answered));
    assert.ok(answers.every((res) => res.statusCode === 200), `wave ${wave}: ${answers.map((res) => res.statusCode)}`);
    await new Promise((resolve) => answers.at(-1).once('data', resolve));
    for (const { req } of [...snapshots, ...viewers]) req.destroy();
    // Every other wave starts only once the stream has been let go, so opening and closing overlap too.
    if (wave % 2) await until(() => upstream.now === 0, 'the camera being let go');
  }
  await until(() => upstream.now === 0 && server.cameraHub.state().viewers === 0, 'the camera being let go');
  assert.equal(upstream.most, 1);
  assert.ok(upstream.total >= 3, `${upstream.total} upstream requests`);
  assert.deepEqual([...upstream.methods], ['GET']);
});

test('status polls that the printer refuses do not keep their connections', async (t) => {
  let polls = 0;
  const printer = http.createServer((_req, res) => {
    polls += 1;
    res.writeHead(401, { 'Content-Type': 'application/json' });
    // More than one packet, and never finished: only the reader can end this.
    res.write(Buffer.alloc(64 * 1024, 32));
  });
  const printerPort = await listen(t, printer);
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort: printerPort, pollIntervalMs: 60_000 });
  const port = await listen(t, server);
  for (let i = 0; i < 15; i += 1) await server.pollMoonrakerOnce();
  assert.ok(polls >= 15);
  await until(async () => (await openConnections(printer)) === 0, 'every refused poll letting go');
  const status = await (await fetch(`http://127.0.0.1:${port}/api/status`)).json();
  assert.equal(status.connectionIssue, 'access_denied');
});

// ---- Broken and abandoned requests -------------------------------------------------------------

/** Sends raw bytes, then hangs up, or waits for the server to. Gives back what the server said. */
function raw(port, bytes, { hangUp = false } = {}) {
  return new Promise((resolve) => {
    const socket = net.connect(port, '127.0.0.1');
    let said = '';
    socket.on('data', (chunk) => (said += chunk));
    socket.on('error', () => {});
    socket.on('close', () => resolve(said));
    socket.write(bytes, () => {
      if (hangUp) socket.destroy();
    });
  });
}

test('truncated and malformed requests get an answer or a hang-up, and the server carries on', async (t) => {
  const server = createCockpitServer({ demo: true, pin: '4829' });
  const port = await listen(t, server);
  const auth = `Host: 127.0.0.1:${port}\r\nConnection: close\r\n`;
  const request = (line, headers, body = '') => `${line} HTTP/1.1\r\n${auth}${headers}\r\n${body}`;

  // A body that stops halfway must not hold its request open.
  for (const [route, type] of [['/auth', 'application/json'], ['/v1/verify', 'application/octet-stream'], ['/v1/link', 'application/json']]) {
    await raw(port, request(`POST ${route}`, `Content-Type: ${type}\r\nContent-Length: 900\r\n`, '{"pin":'), { hangUp: true });
  }
  assert.match(await raw(port, 'NOT HTTP AT ALL\r\n\r\n'), /^HTTP\/1\.1 400/);
  assert.match(await raw(port, request('GET /%E0%A4%A', '')), /^HTTP\/1\.1 400[^]*Malformed request URI/);
  assert.match(await raw(port, request('POST /auth', 'Content-Length: 8\r\n', '{"pin":1')), /^HTTP\/1\.1 400/);
  assert.match(await raw(port, request('POST /auth', 'Content-Length: 4\r\n', 'null')), /^HTTP\/1\.1 400/);
  assert.match(
    await raw(port, request('POST /auth', 'Content-Length: 5000\r\n', 'x'.repeat(5000))),
    /^HTTP\/1\.1 413[^]*PIN payload too large/
  );
  // None of that was a wrong PIN, so the right one is still accepted.
  const login = await fetch(`http://127.0.0.1:${port}/auth`, { method: 'POST', body: '{"pin":"4829"}' });
  assert.equal(login.status, 200);
  await login.arrayBuffer();
  const cookie = login.headers.get('set-cookie').split(';')[0];
  const link = await fetch(`http://127.0.0.1:${port}/v1/link`, {
    method: 'POST', headers: { cookie, 'content-type': 'application/json' }, body: '{"u1Connected":',
  });
  assert.deepEqual([link.status, (await link.json()).code], [400, 'INVALID_JSON']);
});

test('a check whose client has gone never reaches the engine', async (t) => {
  const dir = tempDir(t);
  const go = path.join(dir, 'go');
  const workerPath = path.join(dir, 'held.mjs');
  // The first job waits for the file, so everything after it has to queue.
  fs.writeFileSync(workerPath, `
    import fs from 'node:fs';
    import { parentPort } from 'node:worker_threads';
    let jobs = 0;
    parentPort.on('message', ({ id, payload }) => {
      jobs += 1;
      while (!fs.existsSync(${JSON.stringify(go)})) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5);
      parentPort.postMessage({ id, ok: true, elapsedMs: 0, result: { receipt: { jobs, size: payload.bytes.length }, report: {} } });
    });
  `);
  const server = createCockpitServer({ demo: true, workerPath });
  const port = await listen(t, server);
  const verify = (body) => open(port, '/v1/verify', { method: 'POST', body, headers: { 'Content-Type': 'application/octet-stream' } });
  const receipt = async (client) => {
    const res = await client.answered;
    return JSON.parse(Buffer.concat(await res.toArray())).receipt;
  };
  const first = verify('G28\n');
  await until(async () => (await openConnections(server)) === 1, 'the first check arriving');
  await sleep(50);
  const leaving = Array.from({ length: 12 }, () => verify(Buffer.alloc(100_000, 32)));
  await until(async () => (await openConnections(server)) === 13, 'the others arriving');
  for (const { req } of leaving) req.destroy();
  await until(async () => (await openConnections(server)) === 1, 'the others leaving');
  fs.writeFileSync(go, '');
  assert.deepEqual(await receipt(first), { jobs: 1, size: 4 });
  assert.deepEqual(await receipt(verify('G28 X\n')), { jobs: 2, size: 6 });
});

// ---- Sentinel ---------------------------------------------------------------------------------

const PASS = { verdict: 'PASS', report: { verdict: 'PASS', violations: [] }, bedMeshCheck: { ok: true }, receipt: { receiptId: 'r' } };
const AUDIT = { verdict: 'VERIFIED', passed: true, findings: [], telemetry: { hardwareCountersObserved: true } };
const printing = (printS, extra = {}) => ({
  state: 'printing', file: 'part.gcode', printS, totalS: printS, eventTime: 100 + printS,
  layer: 1, totalLayers: 9, fileSizeBytes: 4, progressPct: 10, filamentUsed: 5, ...extra,
});

function watch(t, fetchImpl) {
  const sentinel = createSentinel({
    moonrakerBase: 'http://printer.test',
    fetchImpl,
    runEngine: async (action) => ({ result: action === 'audit-run' ? { ...AUDIT } : PASS }),
  });
  t.after(() => sentinel.close());
  return sentinel;
}

test('Sentinel stops comparing the job file when it is closed or disconnected', async (t) => {
  for (const stop of [(s) => s.close(), (s) => s.setConnected(false)]) {
    const signals = [];
    const sentinel = watch(t, async (_url, { signal }) => {
      signals.push(signal);
      if (signals.length === 1) return new Response('G28\n');
      return new Promise((_resolve, reject) => signal.addEventListener('abort', () => reject(signal.reason)));
    });
    sentinel.observe({ state: 'standby', file: '' });
    sentinel.observe(printing(1));
    await sentinel.flush();
    sentinel.noteConnectionGap();
    sentinel.observe(printing(2));
    await until(() => signals.length === 2, 'the second download');
    stop(sentinel);
    assert.equal(signals[1].aborted, true);
    await sentinel.flush();
  }
});

test('the seal waits for every comparison, and nothing is recorded after it', async (t) => {
  let downloads = 0;
  let sendChanged;
  const sentinel = watch(t, async () => {
    downloads += 1;
    // The comparison after the first gap is the slow one, and the one that finds another file.
    if (downloads === 2) return new Promise((resolve) => (sendChanged = () => resolve(new Response('G29\n'))));
    return new Response('G28\n');
  });
  sentinel.observe({ state: 'standby', file: '' });
  sentinel.observe(printing(1));
  await sentinel.flush();
  for (const printS of [2, 3]) {
    sentinel.noteConnectionGap();
    sentinel.observe(printing(printS));
  }
  await until(() => downloads === 3, 'both comparisons');
  const done = printing(4, { state: 'complete', layer: 9, progressPct: 100 });
  sentinel.observe(done);
  await sleep(20);
  assert.equal(sentinel.receipt().status, 409, 'the audit is still waiting');
  sendChanged();
  await sentinel.flush();
  assert.equal(sentinel.receipt().body.verdict, 'INCOMPLETE');
  assert.equal(sentinel.receipt().body.identityConfirmed, false);

  const { capturedRows } = sentinel.status();
  for (let i = 0; i < 500; i += 1) sentinel.observe(done);
  assert.deepEqual([capturedRows, sentinel.status().capturedRows], [4, 4]);
});

// ---- Orca -------------------------------------------------------------------------------------

test('a checked output is let go when its time is up, even when nobody asks for it', async (t) => {
  const profiles = fakeProfiles(t);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const bridge = createOrcaBridge({
    handoffDir: tempDir(t),
    platform: 'linux',
    discoverFn: () => ({ available: true, binaryPath: '/opt/orca', appBundlePath: null }),
    pairFn: () => ({ paired: true }),
    profilesDirFn: () => profiles,
    runEngine: async (action, payload) =>
      action === 'sanitize-3mf'
        ? { result: { kind: 'project_3mf', sanitized: payload.bytes } }
        : { result: { verdict: 'PASS', output3mf: Buffer.from('checked') } },
    execFileFn: fakeOrca(),
    launchFn: async () => {},
    // This clock stands still, so only the timer can end the wait.
    now: () => 0,
  });
  t.after(() => bridge.close());
  const project = projectArchive({ nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'], filament_type: ['PLA', 'PETG', 'PLA', 'TPU'] });
  const { checkedRefId: ref } = await bridge.sliceVerify({ bytes: project });
  assert.equal((await bridge.open({ ref })).launched, true);
  t.mock.timers.tick(CHECKED_TTL_MS);
  await assert.rejects(bridge.open({ ref }), { statusCode: 410 });
});
