import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import http from 'node:http';
import test from 'node:test';
import { setImmediate as next, setTimeout as wait } from 'node:timers/promises';
import { createLatencyRing, localPrinterLookup, printerReader } from '../printer-http.mjs';
import { createCameraHub } from '../u1-camera.mjs';
import { fetchGcode } from '../sentinel.mjs';

const host = 'drawplate-test.local';
const v4 = [{ address: '127.0.0.1', family: 4 }];
const v6 = [{ address: '::1', family: 6 }];
const local = (resolve, delay) => localPrinterLookup(host, { platform: 'darwin', resolve, delay });
const read = (lookup, all = true) => new Promise((resolve, reject) => {
  lookup(host, { all }, (e, addresses, family) => e ? reject(e) : resolve(all ? addresses : [addresses, family]));
});
const opts = { method: 'GET', redirect: 'error' };

test('mDNS acceleration leaves IP literals, non-local names and other systems on the existing transport', () => {
  for (const h of ['localhost', '::1', '192.168.1.42', 'device.local.example', 'printer.lan'])
    assert.equal(localPrinterLookup(h, { platform: 'darwin' }), undefined);
  assert.equal(localPrinterLookup(host, { platform: 'linux' }), undefined);
  assert.equal(typeof localPrinterLookup('U1.LOCAL.', { platform: 'darwin' }), 'function');
  assert.equal(printerReader(undefined), fetch);
});

test('one lookup serves concurrent reads, resolves anew next time, never waits for missing IPv6', async () => {
  const calls = [];
  const lookup = local(async (h, { family, all }) => {
    calls.push([h, family, all]);
    return v4;
  });
  const replies = await Promise.all(Array.from({ length: 100 }, () => read(lookup)));
  assert.deepEqual(replies, Array(100).fill(v4));
  assert.deepEqual(calls, [[host, 4, true]]);
  assert.deepEqual(await read(lookup, false), ['127.0.0.1', 4]);
  assert.equal(calls.length, 2);
});

test('IPv6 wins when A is missing or slow, with no second callback from a late answer', async () => {
  let answerLate;
  const calls = [];
  const lookup = local(async (_, { family }) => {
    calls.push(family);
    if (family === 4) return new Promise((resolve) => { answerLate = resolve; });
    return v6;
  }, 1);
  let callbacks = 0;
  const actual = new Promise((resolve, reject) => lookup(host, { all: true }, (err, rows) => {
    callbacks++;
    if (err) reject(err);
    else resolve(rows);
  }));
  assert.deepEqual(await actual, v6);
  answerLate(v4);
  await next();
  assert.deepEqual(await read(lookup), v6);
  assert.deepEqual(calls, [4, 6, 6]);
  assert.equal(callbacks, 1);
  const none = local(async () => { throw new Error('private address'); });
  await assert.rejects(read(none), /^Error: Printer name unavailable$/);
});

async function server(t, handler, bind = '127.0.0.1') {
  const requests = [];
  const s = http.createServer((req, res) => {
    requests.push([req.method, req.headers.host, req.url]);
    handler(req, res);
  });
  await new Promise((resolve) => s.listen(0, bind, resolve));
  t.after(() => { s.closeAllConnections(); s.close(); });
  const port = s.address().port;
  return { base: 'http://' + host + ':' + port, port, requests };
}

test('local printer sees the original name and one GET, and no redirect or non-allowlisted request', async (t) => {
  const { base, requests, port } = await server(t, (req, res) => {
    if (req.url.endsWith('list')) return res.writeHead(302, { location: '/second' }).end();
    if (req.url.includes('denied')) return res.writeHead(401).end('private');
    res.end('{"ok":true}');
  });
  const get = printerReader(local(async () => v4));
  const u = base + '/printer/objects/query';
  assert.deepEqual(await (await get(u, opts)).json(), { ok: true });
  assert.equal((await get(u + '?denied', opts)).status, 401);
  await assert.rejects(get(base + '/server/files/list', opts));
  await assert.rejects(get(base + '/other', opts));
  await assert.rejects(get(u, { ...opts, method: 'POST' }));
  assert.deepEqual(requests, ['/printer/objects/query', '/printer/objects/query?denied', '/server/files/list']
    .map((path) => ['GET', host + ':' + port, path]));
});

test('disconnect during name lookup makes no request, even after a late reply', async (t) => {
  const { base, requests } = await server(t, (_, res) => res.end());
  let respond;
  const get = printerReader(local(() => new Promise((resolve) => { respond = resolve; })));
  const c = new AbortController();
  const p = get(base + '/printer/objects/query', { ...opts, signal: c.signal });
  c.abort();
  await assert.rejects(p, { name: 'AbortError' });
  respond(v4);
  await next();
  assert.deepEqual(requests, []);
});

test('a truncated or oversized local download cannot become a checked job', async (t) => {
  const { base } = await server(t, (req, res) => {
    res.writeHead(200, { 'content-length': 9, connection: 'close' });
    res.end(req.url.endsWith('cut.gcode') ? 'G1 X5' : 'G1 X5.123');
  });
  const fetchImpl = printerReader(local(async () => v4));
  const load = (file, maxBytes) => fetchGcode({ moonrakerBase: base, encodedPath: file, maxBytes, fetchImpl });
  assert.deepEqual(await load('good.gcode', 9), Buffer.from('G1 X5.123'));
  await assert.rejects(load('over.gcode', 8), { statusCode: 413 });
  await assert.rejects(load('cut.gcode', 9));
});

test('a fast unusable A record cannot keep the printer offline or change the camera preference', async (t) => {
  const status = await server(t, (_, res) => res.end('live'), '::1');
  const jpeg = Buffer.from([0xff, 0xd8, 0x31, 0x32, 0xff, 0xd9]);
  const camera = await server(t, (_, res) => res.end(jpeg));
  const resolve = async (_, { family }) => {
    if (family === 4) return v4;
    await wait(30);
    return v6;
  };
  const get = printerReader(local(resolve, 5));
  const url = status.base + '/printer/objects/query';
  const hub = createCameraHub({ host, port: camera.port, lookup: local(resolve, 5) });
  t.after(() => hub.stop());
  await assert.rejects(get(url, opts), /Printer did not answer/);
  assert.equal(await (await get(url, opts)).text(), 'live');
  const frames = await Promise.all(Array.from({ length: 8 }, () => hub.snapshot()));
  assert.deepEqual(frames.map((f) => f.jpeg), Array(8).fill(jpeg));
  assert.deepEqual(status.requests.map((r) => r[2]), ['/printer/objects/query']);
  assert.deepEqual(camera.requests.map((r) => r[2]), ['/webcam/snapshot.jpg']);
});

test('mid-body cancellation, chunked truncation and streaming size caps reject incomplete files', async (t) => {
  const ctrl = new AbortController();
  const { base } = await server(t, (req, res) => {
    res.writeHead(200, { 'transfer-encoding': 'chunked' });
    res.write('G1 X1');
    if (req.url.endsWith('cut.gcode')) return setImmediate(() => res.destroy());
    if (req.url.endsWith('wait.gcode')) return setImmediate(() => ctrl.abort());
    res.end(Buffer.alloc(128 * 1024));
  });
  const fetchImpl = printerReader(local(async () => v4));
  const load = (file, signal) => fetchGcode({ moonrakerBase: base, encodedPath: file, maxBytes: 4096, signal, fetchImpl });
  await assert.rejects(load('large.gcode'), { statusCode: 413 });
  await assert.rejects(load('cut.gcode'));
  await assert.rejects(load('wait.gcode', ctrl.signal));
  assert.equal(ctrl.signal.aborted, true);
});

test('a connect that hangs without an address moves to the other family; a quick cancel does not', async () => {
  let clock = 0;
  const lookup = localPrinterLookup(host, {
    platform: 'darwin', now: () => clock,
    resolve: async (_, { family }) => (family === 4 ? v4 : v6),
  });
  // One attempt as Node reports it: a socket, its DNS answer, then whatever happens next.
  const attempt = async ({ lookupMs = 0, openMs, connects = false }) => {
    const req = new EventEmitter();
    const socket = Object.assign(new EventEmitter(), { connecting: true });
    lookup.track(req);
    req.emit('socket', socket);
    const rows = await read(lookup);
    clock += lookupMs;
    if (openMs === undefined) return void socket.emit('close');
    socket.emit('lookup', null, rows[0].address, rows[0].family, host);
    if (connects) socket.emit('connect');
    clock += openMs;
    socket.emit('close');
  };
  const family = async () => (await read(lookup))[0].family;
  await attempt({ openMs: 100 });
  assert.equal(await family(), 4, 'a quick cancel says nothing');
  await attempt({ lookupMs: 9000 });
  assert.equal(await family(), 4, 'nor does a slow lookup that never tried an address');
  await attempt({ openMs: 9000, connects: true });
  assert.equal(await family(), 4, 'nor does a long reply on a connection that opened');
  await attempt({ openMs: 2500 });
  assert.equal(await family(), 6, 'a silent hang does');
  await attempt({ openMs: 5000 });
  assert.equal(await family(), 4, 'and it moves back if the other one hangs too');
});

test('a real socket that never connects is seen by the tracker', async (t) => {
  let clock = 0;
  const families = [];
  const lookup = localPrinterLookup(host, {
    platform: 'darwin', now: () => clock,
    // TEST-NET-1 never answers. A short real delay stands in for the system resolver.
    resolve: async (_, { family }) => {
      await wait(5);
      families.push(family);
      return family === 4 ? [{ address: '192.0.2.1', family: 4 }] : v6;
    },
  });
  const req = http.request({ host, port: 9, lookup, agent: false });
  t.after(() => req.destroy());
  req.on('error', () => {});
  lookup.track(req);
  const socket = await new Promise((resolve) => req.once('socket', resolve));
  // With no route the network refuses at once, which the address path already covers.
  const looked = await new Promise((resolve) => {
    socket.once('lookup', () => resolve(true));
    socket.once('error', () => resolve(false));
  });
  assert.equal(looked, true);
  clock += 3000;
  const closed = new Promise((resolve) => socket.once('close', resolve));
  req.destroy();
  await closed;
  assert.equal((await read(lookup))[0].family, 6);
});

test('an address family that resolves to nothing falls back, and two of them end in an error', async () => {
  const calls = [];
  const lookup = local(async (_, { family }) => {
    calls.push(family);
    return family === 4 ? [] : v6;
  });
  assert.deepEqual(await read(lookup), v6);
  assert.deepEqual(calls, [4, 6]);
  const none = local(async () => []);
  await assert.rejects(read(none), /^Error: Printer name unavailable$/);
  await assert.rejects(read(none, false), /^Error: Printer name unavailable$/);
});

test('createLatencyRing tracks rolling p50/p95 RTT, wraps at capacity, and clears cleanly', () => {
  const ring = createLatencyRing(5);
  assert.equal(ring.summary(), null);
  ring.record(NaN);
  ring.record(-4);
  assert.equal(ring.summary(), null);
  for (const ms of [12.2, 18.8, 25.1, 40.4, 190.2]) ring.record(ms);
  assert.deepEqual(ring.summary(), { samples: 5, lastMs: 190, p50Ms: 25, p95Ms: 190 });
  // Wrapping evicts the oldest samples (12 and 19) so stale spikes eventually age out.
  for (const ms of [14, 15, 16, 17, 18]) ring.record(ms);
  assert.deepEqual(ring.summary(), { samples: 5, lastMs: 18, p50Ms: 16, p95Ms: 18 });
  ring.clear();
  assert.equal(ring.summary(), null);
});
