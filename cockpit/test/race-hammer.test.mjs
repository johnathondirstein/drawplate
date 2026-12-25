/** Races on purpose: a failing camera, a worker let go as a check arrives, and a printer that answers badly. */
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import http from 'node:http';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { createCockpitServer } from '../server.mjs';
import { CAMERA_PATHS } from '../u1-camera.mjs';
import { listen, open, openConnections, tempDir, until } from './stress-tools.mjs';

const WORKER_PATH = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'wasm-worker.mjs');
const G28 = 'G28\nG1 X10 Y10 E1 F600\n';

let clock = 0;
/** A Moonraker answer whose clock moves on, as the clock of a printer that is running does. */
const moonraker = (status = {}) =>
  JSON.stringify({ result: { eventtime: (clock += 1), status: { print_stats: { state: 'standby' }, ...status } } });

// ---- (a) Camera ---------------------------------------------------------------------------------

test('20 clients that drop mid-frame share one camera request while the camera stalls and reconnects', async (t) => {
  const picture = Buffer.concat([Buffer.from([0xff, 0xd8]), Buffer.alloc(2000, 7), Buffer.from([0xff, 0xd9])]);
  const head = `--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ${picture.length}\r\n\r\n`;
  const half = picture.subarray(0, 1000);
  const seen = { now: 0, most: 0, methods: new Set(), troubles: new Set() };
  let broken = true;

  const camera = http.createServer((req, res) => {
    seen.methods.add(req.method);
    seen.now += 1;
    seen.most = Math.max(seen.most, seen.now);
    let timer = null;
    res.on('close', () => {
      clearInterval(timer);
      seen.now -= 1;
    });
    const kind = req.url === CAMERA_PATHS.stream ? 'stream' : 'still';
    seen[kind] = (seen[kind] ?? 0) + 1;
    const trouble = broken ? ['none', 'stalls', 'drops', 'silent'][seen[kind] % 4] : 'none';
    seen.troubles.add(`${kind} ${trouble}`);
    if (trouble === 'silent') return;
    if (kind === 'still') {
      res.writeHead(200, { 'Content-Type': 'image/jpeg', 'Content-Length': picture.length });
      if (trouble === 'none') res.end(picture);
      else res.write(half, () => trouble === 'drops' && res.destroy());
      return;
    }
    res.writeHead(200, { 'Content-Type': 'multipart/x-mixed-replace; boundary=frame' });
    let frames = 0;
    timer = setInterval(() => {
      frames += 1;
      if (trouble === 'none' || frames < 3) {
        res.write(head);
        res.write(picture);
        res.write('\r\n');
        return;
      }
      clearInterval(timer);
      res.write(head);
      res.write(half, () => trouble === 'drops' && res.destroy());
    }, 3);
  });
  const cameraPort = await listen(t, camera);
  // Counted on this side too: a request that was dropped but has not closed yet still counts as open.
  const sent = { now: 0, most: 0 };
  const realRequest = http.request;
  t.mock.method(http, 'request', (...args) => {
    const req = realRequest(...args);
    if (args[0].port === cameraPort) {
      sent.now += 1;
      sent.most = Math.max(sent.most, sent.now);
      req.on('close', () => (sent.now -= 1));
    }
    return req;
  });
  const printerPort = await listen(t, http.createServer((_req, res) => res.end(moonraker())));
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printerPort,
    cameraPort,
    pollIntervalMs: 100,
    cameraOptions: {
      lockDir: tempDir(t), idleCloseMs: 5, tickMs: 3, ttlMs: 1, stallTimeoutMs: 30, requestTimeoutMs: 40,
      backoffMs: [2], breakerCooldownMs: 5,
    },
  });
  const port = await listen(t, server);
  await server.pollMoonrakerOnce();

  const twenty = () => Array.from({ length: 20 }, (_, i) => open(port, i % 2 ? '/api/camera/stream' : '/api/camera/snapshot'));
  let droppedMidStream = 0;
  for (let wave = 0; wave < 25; wave += 1) {
    await Promise.all(twenty().map(async ({ req, answered }, i) => {
      // Some leave before any answer, some with a body half read.
      if (i % 5 === 0) await sleep((wave + i) % 7);
      else {
        const res = await Promise.race([answered, sleep(60)]);
        res?.once('data', () => {});
        await sleep((wave * 3 + i) % 11);
        if (res && !res.complete) droppedMidStream += 1;
      }
      req.destroy();
    }));
  }
  assert.ok(droppedMidStream > 50, `${droppedMidStream} clients left in the middle of an answer`);
  for (const trouble of ['stalls', 'drops', 'silent']) assert.ok(seen.troubles.has(`stream ${trouble}`), trouble);

  // The camera is well again, so the next client gets a whole picture.
  broken = false;
  await until(async () => {
    const res = await open(port, '/api/camera/snapshot').answered;
    const body = Buffer.concat(await res.toArray());
    return res.statusCode === 200 && body.equals(picture);
  }, 'a picture after the trouble');

  // Closed while 20 clients are on it.
  const last = twenty();
  await Promise.all(last.map((c) => c.answered));
  const closed = new Promise((resolve) => server.close(resolve));
  server.closeAllConnections();
  await closed;
  await until(() => seen.now === 0, 'the camera being let go');
  assert.equal(sent.now, 0);
  const maxConcurrentUpstreamRequests = Math.max(seen.most, sent.most);
  const activeSocketsAfterClose = (await openConnections(camera)) + (await openConnections(server));
  assert.deepEqual({ maxConcurrentUpstreamRequests, activeSocketsAfterClose }, { maxConcurrentUpstreamRequests: 1, activeSocketsAfterClose: 0 });
  assert.deepEqual([...seen.methods], ['GET']);
});

// ---- (b) Checks and the worker that is let go ------------------------------------------------------

/** A worker that took more memory than it may keep. Its answers come when the test says so. */
class SwollenWorker extends EventEmitter {
  sent = [];
  postMessage(msg) {
    this.sent.push(structuredClone(msg));
  }
  terminate() {
    this.ended = true;
  }
  answer() {
    const { id, action } = this.sent.at(-1);
    this.emit('message', { id, ok: true, elapsedMs: 1, result: action, engineBytes: 33 * 1024 * 1024 });
  }
}

/** A runner with its real 5 s limit, on a clock that the test moves, after one check that swelled the worker. */
async function swollenRunner(t, beforeFirst = () => {}) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const workers = [];
  const runner = createEngineRunner({
    createWorker: () => {
      workers.push(new SwollenWorker());
      return workers.at(-1);
    },
  });
  beforeFirst(runner);
  const first = runner.run('first');
  workers[0].answer();
  await first;
  return { runner, workers };
}

for (const [when, ms, workersUsed] of [['1 ms before', 4999, 1], ['on', 5000, 2], ['1 ms after', 5001, 2]]) {
  test(`a check that arrives ${when} the 5 s limit is answered`, async (t) => {
    const { runner, workers } = await swollenRunner(t);
    t.mock.timers.tick(ms);
    const checks = ['verify', 'verify-live'].map((action) => runner.run(action));
    // The old worker's exit comes late, after the new check was sent.
    if (workersUsed === 2) workers[0].emit('exit', 1);
    for (const check of checks) {
      workers.at(-1).answer();
      assert.ok(['verify', 'verify-live'].includes((await check).result));
    }
    assert.deepEqual([workers.length, workers[0].ended ?? false], [workersUsed, workersUsed === 2]);
    assert.equal(runner.pendingCount(), 0);
  });
}

test('a check sent in the same millisecond, before or after the worker is let go, is answered once', async (t) => {
  const checks = [];
  let runner;
  // Timers of the same millisecond run in the order they were set, so these run on both sides of the limit.
  const arrive = () => setTimeout(() => checks.push(runner.run('verify')), 5000);
  const started = await swollenRunner(t, arrive);
  runner = started.runner;
  arrive();
  t.mock.timers.tick(5000);
  assert.equal(checks.length, 2);
  // The first of them came in time and kept the worker.
  assert.equal(started.workers.length, 1);
  for (const check of checks) {
    started.workers[0].answer();
    assert.equal((await check).result, 'verify');
  }
  assert.deepEqual(started.workers[0].sent.map((m) => m.action), ['first', 'verify', 'verify']);
  t.mock.timers.tick(5000);
  assert.equal(started.workers[0].ended, true, 'and it is let go after the last one');
});

test('a big worker is still let go after a request that could not be sent', async (t) => {
  const { runner, workers } = await swollenRunner(t);
  t.mock.timers.tick(3000);
  await assert.rejects(runner.run('bad', { callback: () => {} }), /could not be cloned/);
  assert.equal(workers[0].ended, undefined);
  t.mock.timers.tick(5000);
  assert.deepEqual([workers[0].ended, runner.generation()], [true, null]);
});

test('checks, live checks and clients that leave, around a real worker that is let go all the time', { timeout: 30_000 }, async (t) => {
  // A lost check would run into this limit, and fail the test.
  const runner = createEngineRunner({ workerPath: WORKER_PATH, timeoutMs: 10_000, recycleAboveBytes: 0, recycleIdleMs: 4 });
  t.after(() => runner.terminate());
  const bytes = Buffer.from(G28);
  const expected = {};
  for (const action of ['verify', 'verify-live']) expected[action] = (await runner.run(action, { bytes })).result.receipt.receiptId;
  const generations = new Set();
  for (let round = 0; round < 40; round += 1) {
    const client = new AbortController();
    const leaving = [
      runner.run('verify', { bytes: new Uint8Array(bytes) }, { disposable: true, signal: client.signal }),
      runner.run('verify-live', { bytes: new Uint8Array(bytes) }, { disposable: true, signal: client.signal }),
    ];
    const staying = ['verify', 'verify-live'].map((action) => runner.run(action, { bytes: new Uint8Array(bytes) }, { disposable: true }));
    generations.add(runner.generation());
    if (round % 2) client.abort();
    else setTimeout(() => client.abort(), round % 5);
    const left = await Promise.allSettled(leaving);
    assert.ok(left.every((r) => r.status === 'fulfilled' || r.reason.statusCode === 499), 'only a cancelled check may fail');
    const ids = (await Promise.all(staying)).map(({ result }) => result.receipt.receiptId);
    assert.deepEqual(ids, [expected.verify, expected['verify-live']], `round ${round}`);
    // From well before the limit to just after it.
    const until = performance.now() + 2 + (round % 9) * 0.5;
    while (performance.now() < until) await new Promise(setImmediate);
  }
  assert.equal(runner.pendingCount(), 0);
  assert.ok(generations.size > 3, `${generations.size} workers were used`);
});

test('verify, a check of a stored file, and clients that leave, all at once over HTTP', async (t) => {
  const printer = http.createServer((req, res) => res.end(req.url.startsWith('/server/files/gcodes/') ? G28 : moonraker()));
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort: await listen(t, printer), pollIntervalMs: 100 });
  const port = await listen(t, server);
  await server.pollMoonrakerOnce();
  const verify = (body) => open(port, '/v1/verify', { method: 'POST', body, headers: { 'Content-Type': 'application/octet-stream' } });
  const read = async ({ answered }) => {
    const res = await answered;
    return { status: res.statusCode, body: JSON.parse(Buffer.concat(await res.toArray())) };
  };
  const receipts = { verify: new Set(), stored: new Set() };
  for (let round = 0; round < 15; round += 1) {
    const leaving = Array.from({ length: 6 }, () => verify(Buffer.alloc(200_000, 'G1 X1\n')));
    const checks = [verify(G28), verify(G28)].map(read);
    const stored = [1, 2].map(() => read(open(port, '/api/u1/files/verify?name=a.gcode')));
    leaving.forEach(({ req }, i) => setTimeout(() => req.destroy(), (round + i) % 6));
    for (const { status, body } of await Promise.all(checks)) {
      assert.equal(status, 200, JSON.stringify(body));
      receipts.verify.add(body.receipt.receiptId);
    }
    for (const { status, body } of await Promise.all(stored)) {
      assert.equal(status, 200, JSON.stringify(body));
      receipts.stored.add(body.receipt.receiptId);
    }
  }
  assert.deepEqual([receipts.verify.size, receipts.stored.size], [1, 1], 'every answer was about the same file');
});

// ---- (c) A printer that answers badly ----------------------------------------------------------------

async function badPrinter(t) {
  // An answer is open until it is read to its end or dropped. Idle connections may stay for the next poll.
  const printer = { polls: 0, openAnswers: 0, reply: (res) => res.end(moonraker()) };
  const upstream = http.createServer((_req, res) => {
    printer.polls += 1;
    printer.openAnswers += 1;
    res.on('close', () => (printer.openAnswers -= 1));
    printer.reply(res);
  });
  const server = createCockpitServer({ printer: '127.0.0.1', moonrakerPort: await listen(t, upstream), pollIntervalMs: 60_000 });
  const port = await listen(t, server);
  await server.pollMoonrakerOnce();
  const status = async () => (await fetch(`http://127.0.0.1:${port}/api/status`)).json();
  return { printer, server, port, status };
}

test('a malformed printer answer never passes for a reading, and the next good one counts', async (t) => {
  const { printer, server, status } = await badPrinter(t);
  const good = printer.reply;
  const raw = (text) => (res) => res.socket.end(Buffer.from(text, 'latin1'));
  const cases = {
    'cut JSON': (res) => res.end(moonraker().slice(0, -9)),
    'an HTML page': (res) => res.end('<html>Bad gateway</html>'),
    'an empty body': (res) => res.end(),
    null: (res) => res.end('null'),
    'a list': (res) => res.end('[]'),
    'no status': (res) => res.end('{"result":{"eventtime":1}}'),
    'two answers in one': (res) => res.end(`${moonraker()}${moonraker()}`),
    'a character cut at the end': (res) => res.end(Buffer.concat([Buffer.from('{"result":"'), Buffer.from([0xf0, 0x9f, 0xa7])])),
    'a hang-up before the end': (res) => {
      res.writeHead(200, { 'Content-Length': 5000 });
      res.write('{"result":', () => res.destroy());
    },
    'a broken chunk size': raw('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nZZ\r\n{"result":{}}\r\n0\r\n\r\n'),
    'a missing last chunk': raw('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n'),
  };
  for (const [name, reply] of Object.entries(cases)) {
    printer.reply = reply;
    await server.pollMoonrakerOnce();
    const bad = await status();
    assert.deepEqual([bad.mode, bad.stale], ['DISCONNECTED', true], name);
    printer.reply = good;
    await server.pollMoonrakerOnce();
    const next = await status();
    assert.deepEqual([next.mode, next.stale], ['LIVE', false], `after ${name}`);
  }
  await until(() => printer.openAnswers === 0, 'every broken answer being let go');
});

test('a file name survives an answer that arrives one byte at a time', async (t) => {
  const { printer, server, status } = await badPrinter(t);
  const filename = 'Würfel-日本語-🧊.gcode';
  printer.reply = async (res) => {
    res.socket.setNoDelay(true);
    for (const byte of Buffer.from(moonraker({ print_stats: { state: 'standby', filename } }))) {
      res.write(Buffer.of(byte));
      await new Promise(setImmediate);
    }
    res.end();
  };
  await server.pollMoonrakerOnce();
  const { mode, jobName } = await status();
  assert.deepEqual([mode, jobName], ['LIVE', filename]);
});

test('a printer answer without an end is cut off by its size', async (t) => {
  const { printer, server, status } = await badPrinter(t);
  const block = Buffer.alloc(1024 * 1024, 32);
  let sent = 0;
  printer.reply = (res) => {
    const more = () => {
      if (res.destroyed) return;
      sent += 1;
      if (res.write(block)) setImmediate(more);
      else res.once('drain', more);
    };
    more();
  };
  await server.pollMoonrakerOnce();
  const { mode, note } = await status();
  assert.equal(mode, 'DISCONNECTED');
  assert.match(note, /over 16777216 bytes/);
  assert.ok(sent < 64, `${sent} MiB were sent`);
  await until(() => printer.openAnswers === 0, 'the answer being let go');
});

test('a printer that sends a byte at a time holds up nothing, and is let go in time', async (t) => {
  const { printer, server, port, status } = await badPrinter(t);
  const { polls } = printer;
  printer.reply = (res) => {
    res.write('{');
    const drip = setInterval(() => res.write(' '), 20);
    res.on('close', () => clearInterval(drip));
  };
  const t0 = performance.now();
  let waiting = true;
  // Everyone who asks meanwhile waits for the same request.
  const all = Promise.all(Array.from({ length: 20 }, () => server.pollMoonrakerOnce())).finally(() => (waiting = false));
  let answers = 0;
  while (waiting) {
    assert.ok(performance.now() - t0 < 15_000, 'slow-drip poll did not abort within 15 s');
    const res = await fetch(`http://127.0.0.1:${port}/v1/health`);
    assert.equal(res.status, 200);
    await res.arrayBuffer();
    answers += 1;
    await sleep(50);
  }
  await all;
  const took = performance.now() - t0;
  assert.ok(took > 3000 && took < 6000, `the poll took ${took.toFixed(0)} ms`);
  assert.ok(answers > 10, `${answers} answers while the poll waited`);
  assert.equal(printer.polls - polls, 1);
  assert.equal((await status()).mode, 'DISCONNECTED');
  await until(() => printer.openAnswers === 0, 'the answer being let go');
});
