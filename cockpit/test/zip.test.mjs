/** The shared archive reader, and the live-heads check that reads a plate while it unpacks. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { deflateRawSync } from 'node:zlib';
import { engineDirectory } from '../engine-directory.mjs';
import { createEngineRunner } from '../engine-runner.mjs';
import { createSettingLines, settingLines } from '../u1-telemetry.mjs';
import { listZip, packedBytes, unpack, unpackInPieces } from '../zip.mjs';
import { slicedArchive, syntheticPlate, zipOf } from './heavy-archive.mjs';
import { tempDir } from './stress-tools.mjs';

const COCKPIT_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');

/** The same archive, with its one entry and its end record pointing at ZIP64 fields. */
function asZip64(zip) {
  const end = zip.length - 22;
  const at = zip.readUInt32LE(end + 16);
  const entry = Buffer.from(zip.subarray(at, end));
  const field = Buffer.alloc(20);
  field.writeUInt16LE(1, 0);
  field.writeUInt16LE(16, 2);
  field.writeBigUInt64LE(BigInt(entry.readUInt32LE(24)), 4);
  field.writeBigUInt64LE(BigInt(entry.readUInt32LE(20)), 12);
  entry.writeUInt32LE(0xffffffff, 20);
  entry.writeUInt32LE(0xffffffff, 24);
  entry.writeUInt16LE(field.length, 30);
  const record = Buffer.alloc(56);
  record.writeUInt32LE(0x06064b50, 0);
  record.writeBigUInt64LE(1n, 32);
  record.writeBigUInt64LE(BigInt(at), 48);
  const locator = Buffer.alloc(20);
  locator.writeUInt32LE(0x07064b50, 0);
  locator.writeBigUInt64LE(BigInt(at + entry.length + field.length), 8);
  const last = Buffer.from(zip.subarray(end));
  last.writeUInt16LE(0xffff, 10);
  last.writeUInt32LE(0xffffffff, 16);
  return Buffer.concat([zip.subarray(0, at), entry, field, record, locator, last]);
}

test('an archive reads the same with and without ZIP64 fields', () => {
  const zip = zipOf({ 'a.txt': 'hello '.repeat(50) });
  for (const bytes of [zip, new Uint8Array(zip), asZip64(zip)]) {
    const [entry, ...others] = listZip(bytes);
    assert.deepEqual([entry.name, entry.size, others.length], ['a.txt', 300, 0]);
    assert.equal(unpack(entry, packedBytes(bytes, entry), 1000).toString(), 'hello '.repeat(50));
  }
});

test('a damaged archive is never read as a shorter one', () => {
  const zip = zipOf({ 'a.txt': 'a', 'b.txt': 'b' });
  assert.equal(listZip(Buffer.alloc(0)), null);
  assert.equal(listZip(Buffer.from('G28\n'.repeat(20))), null);
  // Cut anywhere, the list is either gone or refused.
  for (let length = 0; length < zip.length; length += 1) assert.equal(listZip(zip.subarray(0, length)), null, `${length} bytes`);
  const wide = asZip64(zipOf({ 'a.txt': 'a' }));
  wide.writeUInt32LE(0, wide.length - 42);
  assert.throws(() => listZip(wide), /ZIP64/);
  const [entry] = listZip(zip);
  assert.equal(packedBytes(zip, { ...entry, packedSize: zip.length }), null);
  assert.equal(packedBytes(zip, { ...entry, local: zip.length - 10 }), null);
});

test('an entry in pieces is the whole entry, and one of another size is refused', async () => {
  const text = syntheticPlate(400_000);
  const read = async (entry, packed) => {
    const pieces = [];
    // A piece is only good until the next one.
    for await (const piece of unpackInPieces(entry, packed)) pieces.push(Buffer.from(piece));
    return Buffer.concat(pieces);
  };
  for (const [method, packed] of [[0, text], [8, deflateRawSync(text)]]) {
    assert.ok((await read({ method, size: text.length }, packed)).equals(text));
    for (const size of [text.length - 1, text.length + 1]) await assert.rejects(read({ method, size }, packed), /not the size/);
  }
  await assert.rejects(read({ method: 8, size: text.length }, deflateRawSync(text).subarray(0, 5000)));
  await assert.rejects(read({ method: 12, size: text.length }, text), /packing method 12/);
});

test('setting lines are the same wherever the file is cut', () => {
  const files = [
    '\ufeff; filament_type = PLA;PETG\r\nG1 X1\r\n  T1\r\n\r\n; nozzle_diameter = 0.4\r\n',
    'G1 X1\u2028; filament_type = ABS\u2029T2\n\u00a0; name = Würfel 🧊\nG1 X2\nSET_PRESSURE_ADVANCE ADVANCE=0.03',
    '\n\n\r;a\rG1\rT0',
  ];
  for (const text of files) {
    const bytes = Buffer.from(text);
    const whole = settingLines(bytes);
    assert.ok(whole.length > 0);
    for (let a = 0; a <= bytes.length; a += 1) {
      for (const b of [a, a + 1, a + 5]) {
        const lines = createSettingLines();
        for (const piece of [bytes.subarray(0, a), bytes.subarray(a, b), bytes.subarray(b)]) lines.push(piece);
        assert.equal(lines.end(), whole, `cut at ${a} and ${b}`);
      }
    }
  }
});

test('a check against live heads never takes the plate out, and still refuses a damaged one', async (t) => {
  // The real engine, except that it will not hand a plate over.
  const root = tempDir(t);
  const pkg = path.join(root, 'web', 'pkg');
  fs.mkdirSync(pkg, { recursive: true });
  fs.mkdirSync(path.join(root, 'cockpit'));
  for (const name of ['wasm-worker.mjs', 'engine-directory.mjs', 'u1-telemetry.mjs', 'zip.mjs']) {
    fs.copyFileSync(path.join(COCKPIT_DIR, name), path.join(root, 'cockpit', name));
  }
  const engine = engineDirectory();
  const real = JSON.stringify(pathToFileURL(path.join(engine, 'drawplate_wasm.js')).href);
  fs.copyFileSync(path.join(engine, 'drawplate_wasm_bg.wasm'), path.join(pkg, 'drawplate_wasm_bg.wasm'));
  fs.writeFileSync(path.join(pkg, 'package.json'), '{"type":"module"}');
  fs.writeFileSync(path.join(pkg, 'drawplate_wasm.js'), `
    export * from ${real};
    export { default } from ${real};
    export const extract_sliced_plate = () => { throw new Error('the plate was taken out'); };
  `);
  const strict = createEngineRunner({ workerPath: path.join(root, 'cockpit', 'wasm-worker.mjs') });
  const normal = createEngineRunner({ workerPath: path.join(COCKPIT_DIR, 'wasm-worker.mjs') });
  t.after(() => [strict, normal].forEach((runner) => runner.terminate()));

  const archive = slicedArchive({ 1: syntheticPlate(300_000) });
  const heads = (material) => [1, 2, 3, 4].map((head) => ({ head, material, nozzleMm: 0.4, feedState: 'loaded', filamentDetected: true }));
  const check = async (runner, bytes, material) =>
    (await runner.run('verify-live', { bytes, liveHeads: heads(material), nozzleMm: 0.4 })).result;
  const right = await check(strict, archive, 'PLA');
  assert.deepEqual([right.staticVerdict, right.headContract.findings], ['PASS', []]);
  const wrong = await check(strict, archive, 'TPU');
  // What the file needs can only have come from its setting lines.
  assert.deepEqual([wrong.verdict, wrong.headContract.findings[0].detail], ['FAIL', 'Head 1 has TPU. The file needs PLA.']);
  assert.equal(right.receipt.receiptId, (await check(normal, archive, 'PLA')).receipt.receiptId);

  // One wrong byte in the packed plate: the engine still checks all of it.
  const plate = listZip(archive).find((entry) => entry.name.endsWith('.gcode'));
  const damaged = Buffer.from(archive);
  damaged[packedBytes(damaged, plate).byteOffset - damaged.byteOffset + (plate.packedSize >> 1)] ^= 0x55;
  await assert.rejects(check(normal, damaged, 'PLA'));
});
