import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { analyzeSurface, findResidue } from '../src/lib/peel.ts';
import { peelSample, SAMPLE_CORNERS, SAMPLE_RELEASE_HEX } from '../src/lib/peelSample.ts';
import {
  bindFile,
  buildPrintReceipt,
  receiptSha256,
  telemetryFrom,
  verifyPrintReceipt,
} from '../src/lib/printReceipt.ts';
import { sha256Hex } from '../src/lib/sha256.ts';

const fixture = (name) =>
  JSON.parse(
    readFileSync(new URL('../../cockpit/test/fixtures/' + name, import.meta.url), 'utf8'),
  );

test('sha256 matches the NIST vectors', () => {
  const vectors = {
    '': 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
    abc: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
    abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq:
      '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1',
  };
  for (const [text, hash] of Object.entries(vectors)) assert.equal(sha256Hex(text), hash);
});

/* Node has no canvas, so in these tests a crop is saved as its plain pixels instead of a PNG. */
const encode = (crop) => Buffer.from(crop.data).toString('base64');
const decode = async (base64) => {
  const data = new Uint8ClampedArray(Buffer.from(base64, 'base64'));
  return { width: 320, height: 240, data };
};

function peelResult() {
  const { a, b } = peelSample();
  const [one, two] = [a, b].map((image) => {
    const result = analyzeSurface(image, SAMPLE_CORNERS);
    assert.equal(result.ok, true, result.message);
    return result;
  });
  return {
    method: 'drawplate.peel/v1',
    origin: 'simulated',
    a: { ...one.metrics, cropPngBase64: encode(one.crop) },
    b: { ...two.metrics, cropPngBase64: encode(two.crop) },
    residue: findResidue(two.crop, SAMPLE_RELEASE_HEX).metrics,
  };
}

const status = fixture('status-v2.json');
const receipt = buildPrintReceipt({
  gcode: { receipt: null, archiveSha256: null },
  binding: bindFile({ name: status.job.file, size: status.job.sizeBytes }, status),
  telemetry: telemetryFrom([status]),
  stills: [],
  peel: peelResult(),
});
const copy = () => structuredClone(receipt);
const stateOf = (check, name) => check.sections.find((section) => section.name === name).state;

test('a saved receipt verifies after a round trip through JSON', async () => {
  const check = await verifyPrintReceipt(JSON.parse(JSON.stringify(receipt, null, 2)), decode);
  assert.equal(check.problem, null);
  assert.equal(check.ok, true);
  assert.equal(stateOf(check, 'Whole receipt'), 'hash');
  assert.equal(stateOf(check, 'Underside'), 'recomputed');
  // Nobody can work out a temperature again, so it is never called verified.
  assert.equal(stateOf(check, 'Printer readings'), 'reported');
});

test('the order of the fields does not matter', async () => {
  const turned = Object.fromEntries(Object.entries(receipt).reverse());
  assert.equal((await verifyPrintReceipt(turned, decode)).ok, true);
});

test('changing 1 byte anywhere fails', async () => {
  const text = JSON.stringify(receipt);
  const places = {
    'a temperature': text.indexOf('"max":60') + 6,
    'the file name': text.indexOf('peel_test_B') + 10,
    'a pixel': text.indexOf('"cropPngBase64":"') + 5000,
    'the hash': text.indexOf('"selfSha256":"') + 20,
  };
  for (const [name, at] of Object.entries(places)) {
    const swap = { 0: '1', 6: '7', B: 'C' }[text[at]] ?? (text[at] === 'a' ? 'b' : 'a');
    const changed = text.slice(0, at) + swap + text.slice(at + 1);
    assert.equal(changed.length, text.length);
    const check = await verifyPrintReceipt(JSON.parse(changed), decode);
    assert.equal(check.ok, false, name);
    assert.equal(stateOf(check, 'Whole receipt'), 'mismatch', name);
  }
});

test('better numbers with a new hash still fail, because the pictures are measured again', async () => {
  const forged = copy();
  forged.peel.b.relief = 0.1;
  forged.selfSha256 = receiptSha256(forged);
  const check = await verifyPrintReceipt(forged, decode);
  assert.equal(stateOf(check, 'Whole receipt'), 'hash');
  assert.equal(stateOf(check, 'Underside'), 'mismatch');
  assert.equal(check.ok, false);
});

test('pictures that cannot be opened are reported, not called recomputed', async () => {
  assert.equal(stateOf(await verifyPrintReceipt(copy()), 'Underside'), 'reported');
});

test('the shared fixture has the same shape, and its placeholder hash does not pass', async () => {
  const shared = fixture('print-receipt-v1.json');
  assert.equal((await verifyPrintReceipt(shared, decode)).ok, false);
  shared.selfSha256 = receiptSha256(shared);
  assert.equal((await verifyPrintReceipt(shared, decode)).ok, true);
});

test('anything else is turned away without an error', async () => {
  for (const input of [null, 'text', 7, [], {}, { schema: 'drawplate.print-receipt/v1' }]) {
    const check = await verifyPrintReceipt(input, decode);
    assert.equal(check.ok, false);
    assert.ok(check.problem);
  }
});

/* The rules every new file under web/src has to keep */

const SRC = new URL('../src/', import.meta.url);
const PURE = ['sha256', 'preflight', 'peel', 'peelSample', 'printReceipt'].map((n) => `lib/${n}.ts`);
const FILES = [
  ...PURE,
  'data/peelProof.ts',
  'pages/Tools.tsx',
  'pages/watch.css',
  ...readdirSync(new URL('components/watch/', SRC)).map((name) => 'components/watch/' + name),
];
const sources = FILES.map((name) => [name, readFileSync(new URL(name, SRC), 'utf8')]);

test('new sources have no inline styles, outside addresses or banned words', () => {
  assert.ok(FILES.length >= 13, `only ${FILES.length} files found`);
  const banned = {
    'style={{': /style=\{\{/,
    '.style.': /\.style\./,
    'an outside URL': /https?:\/\/|url\(\s*['"]?\/\//i,
    'an em dash': /\u2014/,
    'a middot': /\u00b7/,
    'the word coupon': /coupon/i,
  };
  for (const [name, text] of sources)
    for (const [what, pattern] of Object.entries(banned))
      assert.doesNotMatch(text, pattern, `${name} has ${what}`);
});

test('no text in the watch styles is under 13px', () => {
  const css = sources.find(([name]) => name === 'pages/watch.css')[1];
  for (const [rule, size, unit] of css.matchAll(/font-size:[^;]*?([\d.]+)(px|rem)/g))
    assert.ok(Number(size) * (unit === 'rem' ? 16 : 1) >= 13, rule);
});

test('the measuring code needs neither Vite nor a page', () => {
  for (const [name, text] of sources) {
    if (!PURE.includes(name)) continue;
    assert.doesNotMatch(text, /import\.meta|\bdocument\.|\bwindow\./, name);
    for (const [line] of text.matchAll(/^import .*from '\.\/(drawplate|watch)';$/gm))
      assert.match(line, /^import type /, name);
  }
});
