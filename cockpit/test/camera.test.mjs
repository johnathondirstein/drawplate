import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import zlib from 'node:zlib';
import { createCockpitServer } from '../server.mjs';
import { CAMERA_PATHS, createCameraHub, createMjpegParser, cropPngTop, MAX_FRAME_BYTES } from '../u1-camera.mjs';

/** Every request any mock printer in this file receives, checked by the last test. */
const seen = [];

const jpeg = (label) => Buffer.concat([Buffer.from([0xff, 0xd8]), Buffer.from(label), Buffer.from([0xff, 0xd9])]);
const part = (body, withLength = true) =>
  Buffer.concat([
    Buffer.from(`--frame\r\nContent-Type: image/jpeg\r\n${withLength ? `Content-Length: ${body.length}\r\n` : ''}\r\n`),
    body,
    Buffer.from('\r\n'),
  ]);

async function until(predicate, timeoutMs = 4000) {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) assert.fail(`condition not met in ${timeoutMs} ms: ${predicate}`);
    await sleep(5);
  }
}

async function mockPrinter(t, config = {}) {
  const mock = {
    stream: 'multipart',
    snapshotDelayMs: 0,
    snapshotStatus: 200,
    screen: null,
    counts: { stream: 0, snapshot: 0, screen: 0 },
    openStreams: 0,
    ...config,
  };
  const server = http.createServer((req, res) => {
    seen.push({ method: req.method, url: req.url });
    if (req.url.startsWith('/printer/objects/query')) {
      res.end(JSON.stringify({ result: { eventtime: 1, status: { print_stats: { state: 'standby' } } } }));
    } else if (req.url === CAMERA_PATHS.snapshot) {
      mock.counts.snapshot += 1;
      setTimeout(() => {
        res.writeHead(mock.snapshotStatus, { 'Content-Type': 'image/jpeg', Location: '/elsewhere' });
        res.end(jpeg(`still-${mock.counts.snapshot}`));
      }, mock.snapshotDelayMs);
    } else if (req.url === CAMERA_PATHS.screen) {
      mock.counts.screen += 1;
      res.end(mock.screen);
    } else if (req.url === CAMERA_PATHS.stream) {
      mock.counts.stream += 1;
      if (mock.stream === 'jpeg') {
        res.writeHead(200, { 'Content-Type': 'image/jpeg' });
        res.end(jpeg('not-a-stream'));
        return;
      }
      mock.openStreams += 1;
      res.writeHead(200, { 'Content-Type': 'multipart/x-mixed-replace; boundary=frame' });
      res.flushHeaders();
      let n = 0;
      const timer = setInterval(() => {
        if (mock.stream === 'stall') return;
        const bytes = part(jpeg(`stream-${(n += 1)}`));
        // Split inside the boundary so the parser must join chunks.
        res.write(bytes.subarray(0, 4));
        res.write(bytes.subarray(4));
      }, 15);
      res.on('close', () => {
        clearInterval(timer);
        mock.openStreams -= 1;
      });
    } else {
      res.writeHead(404).end();
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  mock.port = server.address().port;
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return mock;
}

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-cam-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function hubFor(t, mock, options = {}) {
  const hub = createCameraHub({
    host: '127.0.0.1',
    port: mock.port,
    lockDir: tempDir(t),
    idleCloseMs: 60,
    tickMs: 10,
    ...options,
  });
  t.after(() => hub.stop());
  return hub;
}

function viewer({ slow = false } = {}) {
  const res = new EventEmitter();
  res.writes = [];
  res.writeHead = (status) => {
    res.status = status;
  };
  res.write = (chunk) => {
    res.writes.push(chunk);
    return !slow;
  };
  res.end = () => {
    res.writableEnded = true;
  };
  res.destroy = () => {
    res.destroyed = true;
    res.emit('close');
  };
  return res;
}

test('10 parallel snapshots share one upstream request, then the TTL allows one more', async (t) => {
  const mock = await mockPrinter(t, { snapshotDelayMs: 30 });
  const hub = hubFor(t, mock, { ttlMs: 80 });
  const frames = await Promise.all(Array.from({ length: 10 }, () => hub.snapshot()));
  assert.equal(mock.counts.snapshot, 1);
  assert.ok(frames.every((f) => f.jpeg.equals(frames[0].jpeg) && f.source === 'stills'));
  await hub.snapshot();
  assert.equal(mock.counts.snapshot, 1, 'fresh frame is reused');
  await sleep(100);
  await hub.snapshot();
  assert.equal(mock.counts.snapshot, 2);
});

test('5 viewers share one upstream stream, which closes after the last one leaves', async (t) => {
  const mock = await mockPrinter(t);
  const hub = hubFor(t, mock);
  const viewers = Array.from({ length: 5 }, () => viewer());
  viewers.forEach((v) => hub.addViewer({}, v));
  await until(() => viewers.every((v) => v.writes.length >= 3));
  assert.equal(mock.counts.stream, 1);
  assert.equal(mock.openStreams, 1);
  assert.match(viewers[0].writes[0].toString('latin1'), /^--drawplate\r\nContent-Type: image\/jpeg\r\nContent-Length: \d+/);
  assert.deepEqual(hub.state().source, 'stream');

  viewers.slice(0, 4).forEach((v) => v.emit('close'));
  await sleep(100);
  assert.equal(mock.openStreams, 1, 'one viewer keeps the stream');
  viewers[4].emit('close');
  await until(() => mock.openStreams === 0);
  assert.equal(mock.counts.stream, 1);
  assert.equal(hub.state().viewers, 0);
});

test('snapshot during a stream, even while it is connecting, makes no extra request', async (t) => {
  const mock = await mockPrinter(t);
  const hub = hubFor(t, mock);
  hub.addViewer({}, viewer());
  const first = await hub.snapshot();
  assert.equal(first.source, 'stream');
  for (let i = 0; i < 10; i += 1) {
    await sleep(10);
    assert.equal((await hub.snapshot()).source, 'stream');
  }
  assert.equal(mock.counts.snapshot, 0);
  assert.equal(mock.counts.stream, 1);
});

test('a slow viewer skips frames without queueing or stalling a fast viewer', async (t) => {
  const mock = await mockPrinter(t);
  const hub = hubFor(t, mock);
  const slow = viewer({ slow: true });
  const fast = viewer();
  hub.addViewer({}, slow);
  hub.addViewer({}, fast);
  await until(() => fast.writes.length >= 10);
  assert.equal(slow.writes.length, 1, 'nothing more is written until drain');
  slow.emit('drain');
  await until(() => slow.writes.length === 2);
});

test('the 13th viewer is refused with 503', async (t) => {
  const mock = await mockPrinter(t);
  const hub = hubFor(t, mock);
  for (let i = 0; i < 12; i += 1) assert.equal(hub.addViewer({}, viewer()), true);
  const extra = viewer();
  assert.equal(hub.addViewer({}, extra), false);
  assert.equal(extra.status, 503);
  assert.equal(hub.state().viewers, 12);
});

test('parser handles byte-by-byte boundaries, with and without Content-Length, and enforces caps', () => {
  for (const withLength of [true, false]) {
    const frames = [];
    const parser = createMjpegParser('frame', (f) => frames.push(f));
    const bodies = [jpeg('a\r\n--fra'), jpeg('bb'), jpeg('ccc')];
    const inputs = withLength ? bodies : [jpeg('a'), jpeg('bb'), jpeg('ccc')];
    const wire = Buffer.concat([...inputs.map((b) => part(b, withLength)), Buffer.from('--frame--\r\n')]);
    for (let i = 0; i < wire.length; i += 1) parser.push(wire.subarray(i, i + 1));
    assert.deepEqual(frames, inputs, `withLength=${withLength}`);
  }
  const junk = [];
  createMjpegParser('frame', (f) => junk.push(f)).push(part(Buffer.from('<html>')));
  assert.equal(junk.length, 0, 'non-JPEG parts are dropped');

  const header = () => createMjpegParser('frame', () => {}).push(Buffer.from(`--frame\r\nX: ${'y'.repeat(9000)}`));
  assert.throws(header, /header exceeds/);
  const declared = () =>
    createMjpegParser('frame', () => {}).push(Buffer.from(`--frame\r\nContent-Length: ${MAX_FRAME_BYTES + 1}\r\n\r\n`));
  assert.throws(declared, /frame exceeds/);
  const endless = () => {
    const parser = createMjpegParser('frame', () => {}, { maxFrameBytes: 100 });
    parser.push(Buffer.from('--frame\r\n\r\n'));
    parser.push(Buffer.alloc(200));
  };
  assert.throws(endless, /frame exceeds/);
});

test('CRP-E12: the webcam never has two requests open, whatever the stream does', async (t) => {
  const mock = await mockPrinter(t, { snapshotDelayMs: 40 });
  // Counted where it matters, at the printer, for the stream and the stills together.
  let open = 0;
  let most = 0;
  const realRequest = http.request;
  t.mock.method(http, 'request', (options, ...rest) => {
    const req = realRequest(options, ...rest);
    if (options.port === mock.port && options.path !== CAMERA_PATHS.screen) {
      most = Math.max(most, (open += 1));
      req.on('close', () => (open -= 1));
    }
    return req;
  });
  let calm = false;
  const hub = hubFor(t, mock, {
    ttlMs: 20, requestTimeoutMs: 120, stallTimeoutMs: 5000, isCalm: () => calm, calmIntervalMs: 30, backoffMs: [10],
  });
  const v = viewer();
  hub.addViewer({}, v);
  await until(() => v.writes.length > 0);

  // The camera pauses for longer than a frame stays fresh. The next frame answers, not a new request.
  mock.stream = 'stall';
  await sleep(60);
  const waiting = hub.snapshot();
  await sleep(30);
  assert.equal(mock.counts.snapshot, 0);
  mock.stream = 'multipart';
  assert.equal((await waiting).source, 'stream');
  assert.deepEqual([mock.counts.stream, mock.counts.snapshot], [1, 0]);

  // It stays silent. The stream closes first, and only then is one still asked for.
  mock.stream = 'stall';
  await sleep(60);
  const stills = await Promise.all([hub.snapshot(), hub.snapshot(), hub.snapshot()]);
  assert.ok(stills.every((frame) => frame.source === 'stills'));
  assert.equal(mock.counts.snapshot, 1);

  // Changing between stream and stills over and over, with snapshots all the way through.
  mock.stream = 'multipart';
  for (let i = 0; i < 12; i += 1) {
    calm = !calm;
    // A still takes 40 ms, so the turn of the stream has to last longer than that.
    for (let n = 0; n < 4; n += 1) await Promise.allSettled([hub.snapshot(), sleep(20)]);
  }
  assert.ok(mock.counts.stream > 1 && mock.counts.snapshot > 1, JSON.stringify(mock.counts));
  assert.equal(most, 1);
});

test('two Drawplates that only take stills share the camera one request at a time', async (t) => {
  const mock = await mockPrinter(t, { snapshotDelayMs: 40 });
  const lockDir = tempDir(t);
  const hubs = [hubFor(t, mock, { lockDir }), hubFor(t, mock, { lockDir })];
  const frames = await Promise.all(hubs.map((hub) => hub.snapshot()));
  assert.ok(frames.every((frame) => frame.source === 'stills'));
  assert.equal(mock.counts.snapshot, 2);
  assert.deepEqual(fs.readdirSync(lockDir), [], 'the lock is only held while a request is open');
});

test('a non-multipart upstream falls back to a 1 fps multipart built from stills', async (t) => {
  const mock = await mockPrinter(t, { stream: 'jpeg' });
  const hub = hubFor(t, mock, { stillsIntervalMs: 40, ttlMs: 20 });
  const v = viewer();
  hub.addViewer({}, v);
  await until(() => v.writes.length >= 3);
  assert.equal(mock.counts.stream, 1);
  assert.ok(mock.counts.snapshot >= 3);
  assert.equal(hub.state().source, 'stills');
});

test('a stalled stream backs off, the breaker opens after 5 failures, then allows one probe', async (t) => {
  const mock = await mockPrinter(t, { stream: 'stall' });
  const hub = hubFor(t, mock, {
    stallTimeoutMs: 30,
    backoffMs: [10, 20, 30, 40],
    breakerCooldownMs: 600,
    idleCloseMs: 5000,
  });
  hub.addViewer({}, viewer());
  await until(() => mock.counts.stream === 5);
  await until(() => hub.state().state === 'offline');
  await sleep(250);
  assert.equal(mock.counts.stream, 5, 'breaker blocks further attempts');
  await until(() => mock.counts.stream === 6);
  await sleep(250);
  assert.equal(mock.counts.stream, 6, 'exactly one probe, then open again');
});

test('never reconnects while the printer is unhealthy', async (t) => {
  const mock = await mockPrinter(t);
  let healthy = false;
  const hub = hubFor(t, mock, { isHealthy: () => healthy });
  const v = viewer();
  hub.addViewer({}, v);
  await assert.rejects(hub.snapshot(), /not reachable/);
  await sleep(60);
  assert.deepEqual(mock.counts, { stream: 0, snapshot: 0, screen: 0 });
  healthy = true;
  await until(() => v.writes.length > 0);
  assert.equal(mock.counts.stream, 1);
});

test('calm mode drops the stream and serves stills at the slow interval, then resumes', async (t) => {
  const mock = await mockPrinter(t);
  let calm = false;
  const hub = hubFor(t, mock, { isCalm: () => calm, calmIntervalMs: 100, ttlMs: 20 });
  const v = viewer();
  hub.addViewer({}, v);
  await until(() => mock.openStreams === 1 && v.writes.length > 0);
  calm = true;
  await until(() => mock.openStreams === 0 && mock.counts.snapshot >= 1);
  const before = mock.counts.snapshot;
  await sleep(330);
  const pulls = mock.counts.snapshot - before;
  assert.ok(pulls >= 2 && pulls <= 4, `about one still per 100 ms, got ${pulls}`);
  assert.equal(hub.state().calm, true);
  assert.equal(hub.state().source, 'stills');
  calm = false;
  await until(() => mock.openStreams === 1);
  assert.equal(mock.counts.stream, 2);
});

test('a second hub for the same printer does not open a second stream', async (t) => {
  const mock = await mockPrinter(t);
  const lockDir = tempDir(t);
  const first = hubFor(t, mock, { lockDir });
  const second = hubFor(t, mock, { lockDir, stillsIntervalMs: 40, ttlMs: 20 });
  const a = viewer();
  const b = viewer();
  first.addViewer({}, a);
  await until(() => a.writes.length > 0);
  second.addViewer({}, b);
  await assert.rejects(second.snapshot(), { code: 'camera-in-use', statusCode: 503 });
  assert.equal(second.state().busyElsewhere, true);
  assert.deepEqual([mock.counts.stream, mock.counts.snapshot], [1, 0], 'not even a still beside the stream');
  assert.equal(b.writes.length, 0);
  first.stop();
  await until(() => mock.counts.stream === 2 && b.writes.length > 0);
  assert.equal('busyElsewhere' in second.state(), false);
  second.stop();
  assert.deepEqual(fs.readdirSync(lockDir), [], 'lock file is released');
});

test('a lock left by a dead process is reclaimed', async (t) => {
  const mock = await mockPrinter(t);
  const lockDir = tempDir(t);
  const probe = hubFor(t, mock, { lockDir });
  probe.addViewer({}, viewer());
  const [name] = fs.readdirSync(lockDir);
  assert.ok(!name.includes('127.0.0.1'), 'printer address is hashed');
  probe.stop();
  fs.writeFileSync(path.join(lockDir, name), JSON.stringify({ pid: 2 ** 22, token: 'gone' }));
  const hub = hubFor(t, mock, { lockDir });
  const v = viewer();
  hub.addViewer({}, v);
  await until(() => v.writes.length > 0 && hub.state().source === 'stream');
});

test('redirects are refused, never followed', async (t) => {
  const mock = await mockPrinter(t, { snapshotStatus: 302 });
  const hub = hubFor(t, mock);
  await assert.rejects(hub.snapshot(), /HTTP 302/);
  assert.ok(!seen.some((r) => r.url === '/elsewhere'));
});

// An independent PNG reader and writer, so the crop is not checked against itself.
function makePng(width, height, rows, filters) {
  const bpp = 3;
  const raw = [];
  rows.forEach((row, y) => {
    const filter = filters[y % filters.length];
    const prev = y ? rows[y - 1] : Buffer.alloc(width * bpp);
    const out = Buffer.alloc(row.length);
    for (let i = 0; i < row.length; i += 1) {
      const a = i >= bpp ? row[i - bpp] : 0;
      const b = prev[i];
      const c = i >= bpp ? prev[i - bpp] : 0;
      out[i] = (row[i] - predictor(filter, a, b, c)) & 0xff;
    }
    raw.push(Buffer.from([filter]), out);
  });
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const data = zlib.deflateSync(Buffer.concat(raw));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('tEXt', Buffer.from('secret\0ssid')),
    chunk('IDAT', data.subarray(0, 5)),
    chunk('IDAT', data.subarray(5)),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

function predictor(filter, a, b, c) {
  if (filter === 1) return a;
  if (filter === 2) return b;
  if (filter === 3) return (a + b) >> 1;
  if (filter !== 4) return 0;
  const p = a + b - c;
  const [pa, pb, pc] = [Math.abs(p - a), Math.abs(p - b), Math.abs(p - c)];
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

function crc(buf) {
  let c = 0xffffffff;
  for (const byte of buf) {
    c ^= byte;
    for (let k = 0; k < 8; k += 1) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, 'latin1'), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc(body), body.length + 4);
  return out;
}

function readPng(png) {
  const chunks = [];
  for (let off = 8; off < png.length; ) {
    const len = png.readUInt32BE(off);
    const body = png.subarray(off + 4, off + 8 + len);
    assert.equal(png.readUInt32BE(off + 8 + len), crc(body), 'chunk CRC is valid');
    chunks.push({ type: body.toString('latin1', 0, 4), data: body.subarray(4) });
    off += 12 + len;
  }
  const ihdr = chunks.find((c) => c.type === 'IHDR').data;
  const width = ihdr.readUInt32BE(0);
  const height = ihdr.readUInt32BE(4);
  const raw = zlib.inflateSync(Buffer.concat(chunks.filter((c) => c.type === 'IDAT').map((c) => c.data)));
  const stride = width * 3 + 1;
  assert.equal(raw.length, stride * height);
  const rows = [];
  for (let y = 0; y < height; y += 1) {
    const row = Buffer.from(raw.subarray(y * stride + 1, (y + 1) * stride));
    const prev = y ? rows[y - 1] : Buffer.alloc(width * 3);
    for (let i = 0; i < row.length; i += 1) {
      const a = i >= 3 ? row[i - 3] : 0;
      row[i] = (row[i] + predictor(raw[y * stride], a, prev[i], i >= 3 ? prev[i - 3] : 0)) & 0xff;
    }
    rows.push(row);
  }
  return { width, height, rows, types: chunks.map((c) => c.type) };
}

const ROWS = Array.from({ length: 25 }, (_, y) => Buffer.from(Array.from({ length: 12 }, (_, x) => (y * 37 + x * 11) & 0xff)));

test('PNG top crop removes exactly the masked rows for every filter type', () => {
  for (const filters of [[0], [1], [2], [3], [4], [2, 4, 3, 1, 0]]) {
    const out = readPng(cropPngTop(makePng(4, 25, ROWS, filters), 12));
    assert.equal(out.width, 4);
    assert.equal(out.height, 22, '12% of 25 rows rounds up to 3');
    assert.deepEqual(out.rows, ROWS.slice(3), `filters ${filters}`);
    assert.deepEqual(out.types, ['IHDR', 'IDAT', 'IEND'], 'text chunks are dropped');
  }
  assert.equal(readPng(cropPngTop(makePng(4, 25, ROWS, [4]), 90)).height, 12, 'mask is clamped to 50%');
  const interlaced = makePng(4, 25, ROWS, [0]);
  interlaced[8 + 8 + 12] = 1;
  assert.throws(() => cropPngTop(interlaced, 12), /interlaced/, 'fails closed instead of passing through');
  assert.throws(() => cropPngTop(makePng(4, 25, ROWS, [0]).subarray(0, 60), 12), /Cannot mask/);
});

test('screen(): PNG is cropped server-side and cached; JPEG is flagged for a client mask', async (t) => {
  const mock = await mockPrinter(t, { screen: makePng(4, 25, ROWS, [4]) });
  const hub = hubFor(t, mock, { screenTtlMs: 80 });
  const [a, b] = await Promise.all([hub.screen(), hub.screen()]);
  assert.equal(mock.counts.screen, 1);
  assert.equal(a.mask, 'server');
  assert.equal(b.contentType, 'image/png');
  assert.equal(readPng(a.body).height, 22);
  await sleep(100);
  mock.screen = jpeg('screen');
  const c = await hub.screen();
  assert.equal(c.mask, 'client');
  assert.ok(c.body.equals(jpeg('screen')));
  await sleep(100);
  mock.screen = Buffer.from('BM not an image we can mask');
  await assert.rejects(hub.screen(), /neither PNG nor JPEG/);
});

async function cockpit(t, mock, options = {}) {
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: mock.port,
    cameraPort: mock.port,
    pollIntervalMs: 60_000,
    cameraOptions: { lockDir: tempDir(t), idleCloseMs: 60 },
    ...options,
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => (server.listening ? server.close(() => resolve()) : resolve())));
  await server.pollMoonrakerOnce();
  return { server, base: `http://127.0.0.1:${server.address().port}` };
}

test('camera routes serve frames with timestamps and masks', async (t) => {
  const mock = await mockPrinter(t, { screen: jpeg('screen') });
  const { base } = await cockpit(t, mock);
  const head = await fetch(`${base}/api/camera/snapshot`, { method: 'HEAD' });
  assert.equal(head.status, 200);
  assert.equal(mock.counts.snapshot, 0, 'HEAD never touches the printer');
  const snap = await fetch(`${base}/api/camera/snapshot`);
  assert.equal(snap.status, 200);
  assert.equal(snap.headers.get('content-type'), 'image/jpeg');
  assert.ok(Date.parse(snap.headers.get('x-drawplate-frame-at')));
  assert.equal(snap.headers.get('cross-origin-resource-policy'), 'same-origin');
  const screen = await fetch(`${base}/api/camera/screen`);
  assert.equal(screen.headers.get('x-drawplate-mask'), 'client');
  assert.equal((await fetch(`${base}/api/camera/nothing`)).status, 404);
});

test('camera routes need the PIN, and demo mode has none', async (t) => {
  const mock = await mockPrinter(t);
  const { base } = await cockpit(t, mock, { pin: '4829' });
  for (const route of ['/api/camera/snapshot', '/api/camera/stream', '/api/camera/screen', '/api/job/sha256', '/api/recorder']) {
    assert.equal((await fetch(base + route)).status, 401, route);
  }
  assert.deepEqual(mock.counts, { stream: 0, snapshot: 0, screen: 0 });

  const demo = createCockpitServer({ demo: true });
  await new Promise((resolve) => demo.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => demo.close(resolve)));
  for (const route of ['/api/camera/snapshot', '/api/camera/stream', '/api/camera/screen', '/api/job/sha256']) {
    assert.equal((await fetch(`http://127.0.0.1:${demo.address().port}${route}`)).status, 404, route);
  }
});

test('server.close() resolves promptly with a stream viewer attached', async (t) => {
  const mock = await mockPrinter(t);
  const { server, base } = await cockpit(t, mock);
  let received = 0;
  const response = await new Promise((resolve) => http.get(`${base}/api/camera/stream`, { agent: false }, resolve));
  assert.equal(response.headers['content-type'], 'multipart/x-mixed-replace; boundary=drawplate');
  response.on('data', (c) => (received += c.length));
  response.on('error', () => {});
  await until(() => received > 0);
  const started = Date.now();
  await new Promise((resolve) => server.close(resolve));
  assert.ok(Date.now() - started < 2000);
  await until(() => mock.openStreams === 0);
});

test('the mock printer only ever saw GET on allowlisted paths', () => {
  const allowed = new Set(Object.values(CAMERA_PATHS));
  assert.ok(seen.length > 20);
  for (const { method, url } of seen) {
    assert.equal(method, 'GET', url);
    assert.ok(allowed.has(url) || url.startsWith('/printer/objects/query?'), `unexpected path ${url}`);
  }
});

test('a hub whose lock was taken over closes its stream and leaves the new lock alone', async (t) => {
  const mock = await mockPrinter(t);
  const lockDir = tempDir(t);
  const first = hubFor(t, mock, { lockDir });
  const second = hubFor(t, mock, { lockDir });
  const a = viewer();
  first.addViewer({}, a);
  await until(() => a.writes.length > 0);
  const [name] = fs.readdirSync(lockDir);
  const file = path.join(lockDir, name);
  // The first process slept: its lock looks abandoned and a second one takes it.
  const old = new Date(Date.now() - 20_000);
  fs.utimesSync(file, old, old);
  const b = viewer();
  second.addViewer({}, b);
  await until(() => b.writes.length > 0);
  const owner = fs.readFileSync(file, 'utf8');
  await until(() => mock.counts.stream === 2 && mock.openStreams === 1);
  await sleep(100);
  assert.deepEqual([mock.counts.stream, mock.openStreams], [2, 1]);
  first.stop();
  assert.equal(fs.readFileSync(file, 'utf8'), owner);
});

test('a stale holder that stops before noticing the takeover leaves the new lock alone', async (t) => {
  const mock = await mockPrinter(t);
  const lockDir = tempDir(t);
  const hub = hubFor(t, mock, { lockDir });
  hub.addViewer({}, viewer());
  await until(() => mock.openStreams === 1);
  const file = path.join(lockDir, fs.readdirSync(lockDir)[0]);
  // Taken over, and stopped inside the 2 s before the next lock refresh would see it.
  const theirs = JSON.stringify({ pid: process.pid, token: 'someone-else' });
  fs.writeFileSync(file, theirs);
  hub.stop();
  assert.equal(fs.readFileSync(file, 'utf8'), theirs);
});

test('a temp folder that cannot hold a lock still streams past the first lock refresh', async (t) => {
  const mock = await mockPrinter(t);
  const warn = t.mock.method(console, 'warn', () => {});
  const hub = hubFor(t, mock, { lockDir: path.join(tempDir(t), 'missing') });
  hub.addViewer({}, viewer());
  await until(() => mock.openStreams === 1);
  await sleep(2200);
  assert.deepEqual([mock.counts.stream, mock.openStreams], [1, 1]);
  assert.equal(warn.mock.callCount(), 1, 'it says once that it cannot see another Drawplate');
  assert.match(warn.mock.calls[0].arguments[0], /Run only one Drawplate/);
});

test('a lock file cleared from the temp folder is taken again without dropping the stream', async (t) => {
  const mock = await mockPrinter(t);
  const lockDir = tempDir(t);
  const hub = hubFor(t, mock, { lockDir });
  hub.addViewer({}, viewer());
  await until(() => mock.openStreams === 1);
  const [name] = fs.readdirSync(lockDir);
  fs.rmSync(path.join(lockDir, name));
  await until(() => fs.existsSync(path.join(lockDir, name)));
  assert.deepEqual([mock.counts.stream, mock.openStreams], [1, 1]);
});
