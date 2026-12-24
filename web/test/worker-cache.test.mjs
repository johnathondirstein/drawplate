/** Exercise the public loaders, including actual transfer and detachment. */
import assert from 'node:assert/strict';
import { test } from 'node:test';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { pathToFileURL } from 'node:url';

const file = (name) => new URL('../public/' + name, import.meta.url);
const engine = fs.readFileSync(file('worker.js'), 'utf8').match(/WASM_CACHE_KEY = '([^']+)'/)[1];

async function instrument(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-loader-'));
  const previous = globalThis.self;
  t.after(() => {
    globalThis.self = previous;
    fs.rmSync(root, { recursive: true, force: true });
  });
  fs.mkdirSync(path.join(root, 'pkg'));
  fs.mkdirSync(path.join(root, 'sdk'));
  fs.writeFileSync(path.join(root, 'package.json'), '{"type":"module"}');
  for (const name of ['worker.js', 'sdk/drawplate.js']) fs.copyFileSync(file(name), path.join(root, name));
  fs.writeFileSync(path.join(root, 'pkg/drawplate_wasm.js'), `
    export const seen = { loaded: 0, calls: 0, frees: 0, checked: 0 };
    export default async function init() { seen.loaded++; await seen.block; }
    export function inspect_upload_kind() { return 'gcode'; }
    export function verify_gcode_receipt_json(input, options) {
      seen.checked++;
      if (input[0] === 255) throw new WebAssembly.RuntimeError('trap');
      return JSON.stringify({ byte: input[0], options: JSON.parse(options) });
    }
    export function extract_sliced_plate(input) { return input.slice(); }
    export function extract_gcode_preview_bytes(bytes, options) {
      const n = ++seen.calls;
      return {
        metadataJson() {
          if (bytes[0] === 255) throw new WebAssembly.RuntimeError('trap');
          return JSON.stringify({ n, options: JSON.parse(options) });
        },
        receiptJson() { return JSON.stringify({ n }); },
        takeSegments() { return new Float32Array([n, 0.5, bytes[bytes.length - 1]]); },
        free() {
          seen.frees++;
          if (bytes[0] === 255) throw new Error('cleanup failed');
        }
      };
    }
  `);
  const messages = [];
  globalThis.self = { postMessage: (reply, transfer) => messages.push(structuredClone(reply, { transfer })) };
  const load = (name) => import(pathToFileURL(root + '/').href + name);
  const { seen } = await load('pkg/drawplate_wasm.js?v=' + engine);
  const sdk = await load('sdk/drawplate.js');
  await load('worker.js');
  assert.deepEqual(messages.shift(), { type: 'READY', engine });
  async function request(bytes, options = {}, action = 'preview_gcode') {
    await self.onmessage({ data: structuredClone({ id: 1, action, payload: { bytes, ...options } }) });
    return messages.pop();
  }
  return { request, seen, sdk };
}

test('only byte-identical previews with identical policy may reuse an answer', async (t) => {
  const { request, seen } = await instrument(t);
  const file = new Uint8Array([1, 2, 3, 4, 5, 6, 7]);
  const a = await request(file);
  assert.equal(a.ok, true);
  a.result.meta.n = a.result.receipt.n = -1;
  new Float32Array(a.result.segmentsBuffer).fill(0);
  const { result } = await request(file.slice());
  assert.equal(result.meta.n, 1);
  assert.equal(result.receipt.n, 1);
  assert.deepEqual([...new Float32Array(result.segmentsBuffer)], [1, 0.5, 7]);
  assert.equal(seen.calls, 1);
  for (const i of [0, 3, 4, 6]) {
    file[i]++;
    const n = seen.calls;
    assert.equal((await request(file)).result.meta.n, n + 1);
    assert.equal((await request(file)).result.meta.n, n + 1);
  }
  await request(file.subarray(1));
  await request(file.slice(1));
  assert.equal(seen.calls, 6, 'unaligned subarray and identical full buffer');
  const options = {};
  const sequence = [
    { plate: 2 }, { nozzleMm: 0.6 }, { polymers: ['PLA', 'PETG', 'PLA', 'PLA'] },
    { inferredMaterials: 'archive' }, { inferredMaterials: 'live' }, { preset: 'auto' },
    { allowFullBed: true }, { allowHighSwaps: true },
  ];
  for (const next of sequence) {
    const n = seen.calls;
    Object.assign(options, next);
    const first = await request(file, options);
    const again = await request(file, options);
    assert.deepEqual(first.result.meta, { n: n + 1, options });
    assert.deepEqual(first.result, again.result);
    assert.equal(seen.calls, n + 1);
  }
  assert.equal(seen.calls, seen.frees);
  await request(file, options, 'verify_receipt');
  await request(file, options, 'verify_receipt');
  assert.equal(seen.checked, 2, 'receipt verification must run independently');
  assert.equal((await request(file, { plate: 0 })).ok, false);
});

test('the preview budget includes the document, segments and metadata', async (t) => {
  const { request, seen } = await instrument(t);
  const large = new Uint8Array(32 * 1024 * 1024 - 1);
  const small = new Uint8Array([7]);
  for (const input of [small, large, large, small, small]) assert.equal((await request(input)).ok, true);
  assert.equal(seen.calls, 4);
  assert.equal(seen.frees, 4);
});

test('a WASM trap stays an engine fault when cleanup also fails', async (t) => {
  const { request, seen } = await instrument(t);
  await request(new Uint8Array([1]));
  const broken = await request(new Uint8Array([255]));
  assert.equal(broken.engineFailure, true);
  assert.match(broken.error, /trap/);
  assert.equal(seen.frees, 2);
});

test('an extracted plate keeps its BOM and invalid UTF-8 is a file error', async (t) => {
  const { request } = await instrument(t);
  const extract = (bytes) => request(bytes, { entryName: 'plate.gcode' }, 'extract_sliced_plate');
  const good = Uint8Array.of(0xef, 0xbb, 0xbf, 71, 49, 10);
  assert.deepEqual((await extract(good)).result.plateBytes, good);
  const bad = await extract(Uint8Array.of(255));
  assert.equal(bad.ok, false);
  assert.equal(bad.engineFailure, false);
});

test('the SDK checks the bytes and choices provided at call time, including Node buffers', async (t) => {
  const { sdk } = await instrument(t);
  const options = { nozzleMm: 0.4, polymers: ['PLA', 'PETG', 'PLA', 'PLA'] };
  const bytes = Buffer.from([72, 48, 10]);
  const result = sdk.verify(bytes, options);
  bytes[0] = 70;
  options.polymers[0] = 'TPU';
  options.nozzleMm = 0.6;
  assert.deepEqual(await result, { byte: 72, options: { nozzleMm: 0.4, polymers: ['PLA', 'PETG', 'PLA', 'PLA'] } });
});

test('a trapped SDK engine cannot produce another verdict until a reload', async (t) => {
  const { sdk, seen } = await instrument(t);
  await assert.rejects(sdk.verify(Uint8Array.of(255)), /trap/);
  await assert.rejects(sdk.verify(Uint8Array.of(0)), /reload/i);
  assert.equal(seen.checked, 1);
});

async function clientFixture(t) {
  const before = globalThis.Worker;
  const instances = [];
  globalThis.Worker = class {
    calls = [];
    constructor() { instances.push(this); }
    postMessage(m, transfer) { this.calls.push(structuredClone(m, { transfer })); }
    reply(data) { this.onmessage({ data }); }
    terminate() { this.stopped = true; }
  };
  const { studioWorker: client, isEngineFailure, isUpdateRequired } =
    await import('../src/lib/drawplate.ts?case=' + encodeURIComponent(t.name));
  t.after(() => { client.cancelPending(); globalThis.Worker = before; });
  return { client, instances, isEngineFailure, isUpdateRequired };
}

test('old loaders, worker crashes and rapid replacement settle every outstanding request', async (t) => {
  const { client, instances, isEngineFailure, isUpdateRequired } = await clientFixture(t);
  const bytes = Uint8Array.of(71, 49, 10);
  const open = () => client.inspectUpload(bytes);
  const a = open(), b = open();
  instances[0].reply({ type: 'READY', engine: 'obsolete' });
  for (const answer of [a, b]) await assert.rejects(answer, (e) => isEngineFailure(e) && isUpdateRequired(e));
  assert.equal(instances[0].stopped, true);
  const c = open(), d = open();
  instances[1].reply({ type: 'READY', engine });
  instances[1].reply({ id: 3, engineFailure: true });
  for (const answer of [c, d]) await assert.rejects(answer, isEngineFailure);
  assert.equal(instances[1].stopped, true);
  const next = open();
  client.cancelPending();
  await assert.rejects(next, { name: 'AbortError' });
  const good = open();
  const id = instances[3].calls[0].id;
  instances[2].reply({ id, ok: true, result: { kind: 'project_3mf' } });
  instances[3].reply({ type: 'READY', engine });
  instances[3].reply({ id, ok: true, result: { kind: 'gcode' } });
  assert.equal(await good, 'gcode');
  assert.deepEqual([...bytes], [71, 49, 10]);
  client.cancelPending();
  assert.ok(!instances[3].stopped);
});

test('stalled startup is bounded and a long calculation can still finish', async (t) => {
  const { client, instances, isEngineFailure } = await clientFixture(t);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const file = Uint8Array.of(71, 49, 10);
  const first = client.inspectUpload(file);
  t.mock.timers.tick(31_000);
  assert.equal(instances[0].stopped, true);
  await assert.rejects(first, isEngineFailure);
  const second = client.inspectUpload(file);
  const worker = instances[1];
  worker.reply({ type: 'READY', engine });
  t.mock.timers.tick(240_000);
  assert.ok(!worker.stopped);
  worker.reply({ id: worker.calls[0].id, ok: true, result: { kind: 'gcode' } });
  assert.equal(await second, 'gcode');
});

test('a stalled binary load fails the operation and a new load can succeed', async (t) => {
  const { request, seen } = await instrument(t);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  seen.block = new Promise(() => {});
  const first = request(Uint8Array.of(1));
  t.mock.timers.tick(31_000);
  const stalled = await first;
  assert.equal(stalled.ok, false);
  assert.equal(stalled.engineFailure, true);
  assert.equal(seen.calls, 0);
  seen.block = undefined;
  const second = await request(Uint8Array.of(2));
  assert.equal(second.ok, true);
  assert.equal(seen.calls, 1);
});

test('the local slice never releases a mismatched setting or shows internal field names', async () => {
  const { sliceReason, slicePassed } = await import('../src/lib/verdictScope.ts');
  const keys = [
    'supportInterfaceSpeed', 'supportInterfacePattern', 'supportInterfaceSpacing',
    'supportBottomInterfaceSpacing', 'supportBottomZDistance', 'supportTopZDistance',
    'supportInterfaceLoopPattern', 'supportAngle', 'supportInterfaceTopLayers',
    'supportInterfaceBottomLayers', 'enableSupportInterface', 'topShellLayers', 'unknownSetting',
  ];
  for (const field of keys) {
    const changed = { verdict: 'PASS', effectiveSettingsAudit: { blocking: [field] } };
    assert.equal(slicePassed(changed), false);
    const reason = sliceReason(changed);
    assert.ok(reason.includes('Snapmaker Orca'));
    assert.ok(!reason.includes(field));
    if (field !== 'unknownSetting') assert.ok(!reason.includes('print profile'));
  }
  assert.equal(slicePassed({ verdict: 'PASS', effectiveSettingsAudit: { blocking: [] } }), true);
  const setupIssue = 'Head 2 needs PETG. The U1 reports PLA. Check the spool and slice again.';
  const changed = { verdict: 'PASS', setupIssue, effectiveSettingsAudit: { blocking: ['filamentMapping'] } };
  assert.equal(slicePassed({ verdict: 'PASS', setupIssue }), false);
  assert.equal(sliceReason(changed), setupIssue);
});
