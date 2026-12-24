/** Engine worker under stress: moved and copied inputs, timeouts, cancellation, and memory given back. */
import assert from 'node:assert/strict';
import { EventEmitter, getEventListeners } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { Worker } from 'node:worker_threads';
import { createEngineRunner } from '../engine-runner.mjs';
import { settingLines, slicedHeadRequirements, slicedHeaders } from '../u1-telemetry.mjs';
import { slicedArchive, syntheticPlate } from './heavy-archive.mjs';

const COCKPIT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const WORKER_PATH = path.join(COCKPIT_DIR, 'wasm-worker.mjs');

/** Holds every request until the test answers it. */
class HeldWorker extends EventEmitter {
  static made = [];
  posted = [];
  constructor() {
    super();
    HeldWorker.made.push(this);
  }
  postMessage(msg, transfer = []) {
    this.posted.push(structuredClone(msg, { transfer }));
  }
  terminate() {
    this.terminated = true;
  }
  answer(extra = {}) {
    const { id, action } = this.posted.at(-1);
    this.emit('message', { id, ok: true, elapsedMs: 1, result: action, ...extra });
  }
}

function heldRunner(options = {}) {
  HeldWorker.made = [];
  return createEngineRunner({ createWorker: () => new HeldWorker(), ...options });
}

/** An input that owns its buffer, as a request body does. */
const input = (size = 8192, fill = 7) => new Uint8Array(size).fill(fill);

test('a disposable input is moved, and any other stays with its caller', async () => {
  const runner = heldRunner();
  const moved = input();
  const kept = input();
  const pooled = Buffer.from('G28');
  const jobs = [
    runner.run('moved', { bytes: moved }, { disposable: true }),
    runner.run('kept', { bytes: kept }),
    runner.run('pooled', { bytes: pooled }, { disposable: true }),
  ];
  const [worker] = HeldWorker.made;
  for (const job of jobs) {
    worker.answer();
    await job;
  }
  assert.deepEqual([moved.byteLength, kept.byteLength, pooled.toString()], [0, 8192, 'G28']);
  assert.deepEqual(worker.posted.map((m) => m.payload.bytes.byteLength), [8192, 8192, 3]);
});

test('a request behind one that times out reaches the next worker whole, even when it is moved', async () => {
  const runner = heldRunner({ timeoutMs: 25 });
  const stuck = runner.run('stuck', { bytes: input() }, { disposable: true });
  const next = runner.run('next', { bytes: input(4096, 9) }, { disposable: true });
  await assert.rejects(stuck, (err) => err.statusCode === 504);
  const [first, second] = HeldWorker.made;
  assert.equal(first.terminated, true);
  assert.deepEqual(first.posted.map((m) => m.action), ['stuck']);
  assert.ok(Buffer.from(second.posted[0].payload.bytes).equals(Buffer.alloc(4096, 9)));
  second.answer();
  assert.equal((await next).result, 'next');
  assert.equal(runner.pendingCount(), 0);
});

test('a cancelled request leaves the line unsent, and one already running is allowed to finish', async () => {
  const runner = heldRunner();
  const clients = Array.from({ length: 40 }, () => new AbortController());
  const jobs = clients.map((c, i) => runner.run(`job ${i}`, { bytes: input(16) }, { disposable: true, signal: c.signal }));
  const settled = Promise.allSettled(jobs);
  // Everyone goes away, including the client whose job the worker already has.
  for (const [i, client] of clients.entries()) if (i !== 20) client.abort();
  assert.equal(runner.pendingCount(), 2);
  const [worker] = HeldWorker.made;
  worker.answer();
  worker.answer();
  const results = await settled;
  assert.deepEqual(worker.posted.map((m) => m.action), ['job 0', 'job 20']);
  assert.deepEqual(results.flatMap((r, i) => (r.status === 'fulfilled' ? [i] : [])), [0, 20]);
  assert.ok(results.every((r) => r.status === 'fulfilled' || r.reason.statusCode === 499));
  assert.ok(clients.every((c) => getEventListeners(c.signal, 'abort').length === 0), 'no listener is left behind');
  await assert.rejects(runner.run('late', {}, { signal: clients[0].signal }), (err) => err.statusCode === 499);
  assert.equal(runner.pendingCount(), 0);
  assert.equal(HeldWorker.made.length, 1);
});

test('a worker that a job made big is let go when idle, and not while work keeps coming', async () => {
  const runner = heldRunner({ recycleAboveBytes: 1000, recycleIdleMs: 20 });
  const answer = async (engineBytes) => {
    const job = runner.run('job');
    HeldWorker.made.at(-1).answer({ engineBytes });
    await job;
  };
  await answer(1000);
  await sleep(60);
  assert.equal(runner.generation(), 1, 'an ordinary worker stays warm');
  await answer(1001);
  const busy = runner.run('busy');
  await sleep(60);
  assert.equal(HeldWorker.made[0].terminated, undefined, 'a job in hand is never cut off');
  HeldWorker.made[0].answer({ engineBytes: 1001 });
  await busy;
  await sleep(60);
  assert.deepEqual([runner.generation(), HeldWorker.made[0].terminated], [null, true]);
  await answer(0);
  assert.equal(runner.generation(), 2);
});

test('memory is given back after a heavy archive, and the next check still works', async (t) => {
  const exits = [];
  const runner = createEngineRunner({
    // Streaming 3MF verification keeps even a 34 MB plate well under 32 MiB; lower the threshold
    // to 2 MiB here so worker recycling after crossing recycleAboveBytes is deterministically tested.
    recycleAboveBytes: 2 * 1024 * 1024,
    recycleIdleMs: 0,
    createWorker: () => {
      const worker = new Worker(WORKER_PATH);
      worker.on('exit', () => exits.push(worker.threadId));
      return worker;
    },
  });
  t.after(() => runner.terminate());
  const bytes = new Uint8Array(slicedArchive({ 1: syntheticPlate(34e6) }));
  const { result } = await runner.run('verify', { bytes }, { disposable: true });
  assert.equal(result.report.verdict, 'PASS');
  assert.equal(result.checkedPlate, 1);
  assert.equal(bytes.byteLength, 0, 'the archive was moved, not copied');
  const deadline = Date.now() + 5000;
  while (!exits.length && Date.now() < deadline) await sleep(5);
  assert.equal(exits.length, 1, 'bloated worker exited promptly');
  assert.equal(runner.generation(), null);
  const small = await runner.run('verify', { bytes: Buffer.from('G28\n') });
  assert.ok(small.result.receipt.receiptId);
  assert.equal(runner.generation(), 2);
});

test('checking an archive never takes the plate out of the engine', async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-stress-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const pkg = path.join(root, 'web', 'pkg');
  fs.mkdirSync(pkg, { recursive: true });
  fs.mkdirSync(path.join(root, 'cockpit'));
  for (const name of ['wasm-worker.mjs', 'engine-directory.mjs', 'u1-telemetry.mjs', 'zip.mjs']) {
    fs.copyFileSync(path.join(COCKPIT_DIR, name), path.join(root, 'cockpit', name));
  }
  fs.writeFileSync(path.join(pkg, 'package.json'), '{"type":"module"}');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm_bg.wasm'), 'unused');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm.js'), `
    export default async function init() {}
    export const inspect_upload_kind = () => 'sliced_3mf';
    export const inspect_sliced_3mf = () => JSON.stringify({
      isU1Printer: true,
      plates: [{ index: 2, entryName: 'Metadata/plate_2.gcode' }, { index: 5, entryName: 'Metadata/plate_5.gcode' }],
    });
    export const extract_sliced_plate = () => { throw new Error('the plate was taken out'); };
    export const verify_gcode_receipt_json = (bytes, options) =>
      JSON.stringify({ receipt: { size: bytes.length, plate: JSON.parse(options).plate }, report: { verdict: 'PASS' } });
  `);
  const runner = createEngineRunner({ workerPath: path.join(root, 'cockpit', 'wasm-worker.mjs') });
  t.after(() => runner.terminate());
  const archive = { bytes: Buffer.from('PK archive') };
  for (const action of ['verify', 'verify-live']) {
    const { result } = await runner.run(action, { ...archive, plate: 5 });
    assert.deepEqual([result.receipt, result.checkedPlate, result.unverifiedPlates], [{ size: 10, plate: 5 }, 5, [2]], action);
  }
  const sliced = await runner.run('verify-slice', archive);
  assert.deepEqual(sliced.result.plates.map((p) => p.plate), [2, 5]);
  // A job that needs the G-code itself still asks for it.
  await assert.rejects(runner.run('patch', archive), /the plate was taken out/);
});

test('the setting lines read the same as the whole file', () => {
  const settings = [
    '; filament_type = PLA;PETG;PLA;TPU',
    '  ;nozzle_diameter = 0.4,0.4,0.6,0.4',
    '; nozzle_temperature_initial_layer = 220,240,220,230',
  ];
  const moves = ['G1 X10 Y10 E1 ; filament_type = ABS', 'T1', 'SET_PRESSURE_ADVANCE ADVANCE=0.03', '\tT3', 'set_pressure_advance EXTRUDER=extruder2 ADVANCE=0.02', 'M104 S200 T0'];
  const report = { heads: [0, 1, 2, 3].map((toolIndex) => ({ toolIndex, used: true })) };
  const files = {
    unix: [...moves, ...settings].join('\n'),
    windows: [...settings, ...moves].join('\r\n'),
    'old mac': [...settings, ...moves].join('\r'),
    'byte order mark': `\ufeff${[...settings, ...moves].join('\n')}`,
    'no-break space': `\u00a0${settings.join('\n\u00a0')}\n${moves.join('\n')}`,
    'line separator': `G1 X1\u2028${settings.join('\u2028')}\n${moves.join('\u2029')}`,
    'no settings': 'G28\nG1 X1\n',
    empty: '',
  };
  for (const [name, text] of Object.entries(files)) {
    const bytes = Buffer.from(text);
    const whole = new TextDecoder().decode(bytes);
    const lines = settingLines(bytes);
    assert.deepEqual([...slicedHeaders(lines)], [...slicedHeaders(whole)], name);
    assert.deepEqual(slicedHeadRequirements(lines, report), slicedHeadRequirements(whole, report), name);
  }
  // The point of it: a plate is nearly all moves.
  const plate = syntheticPlate(1e6);
  assert.ok(settingLines(plate).length < plate.length / 100);
});
