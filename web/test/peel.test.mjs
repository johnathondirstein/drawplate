import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  analyzeSurface,
  compareRelief,
  deltaE00,
  findResidue,
  measureSurface,
  toLinear,
  toSrgbByte,
} from '../src/lib/peel.ts';
import { peelSample, SAMPLE_CORNERS, SAMPLE_RELEASE_HEX } from '../src/lib/peelSample.ts';

const PX_PER_MM = 20;
const WIDTH = 960,
  HEIGHT = 780;
const [{ x: LEFT, y: TOP }] = SAMPLE_CORNERS;
const GRAY = [178, 180, 174],
  TEAL = [13, 148, 136];

/** A photo with its recess at SAMPLE_CORNERS. `color` gets millimeters from the recess corner. */
function photo(color) {
  const data = new Uint8ClampedArray(WIDTH * HEIGHT * 4);
  for (let y = 0; y < HEIGHT; y++)
    for (let x = 0; x < WIDTH; x++)
      data.set(
        [...color((x + 0.5 - LEFT) / PX_PER_MM, (y + 0.5 - TOP) / PX_PER_MM), 255],
        (y * WIDTH + x) * 4,
      );
  return { width: WIDTH, height: HEIGHT, data };
}

/** The same photo with less light on it. */
function darker(image, share) {
  const data = image.data.map((byte, i) => (i % 4 === 3 ? byte : toSrgbByte(toLinear(byte) * share)));
  return { ...image, data };
}

function measured(image) {
  const result = analyzeSurface(image, SAMPLE_CORNERS);
  assert.equal(result.ok, true, result.message);
  return result;
}

function refused(image, corners = SAMPLE_CORNERS) {
  const result = analyzeSurface(image, corners);
  assert.equal(result.ok, false);
  return result.reason;
}

const sample = peelSample();

test('a flat surface has almost no relief', () => {
  const { metrics } = measured(photo(() => GRAY));
  assert.ok(metrics.relief < 0.05, `relief ${metrics.relief}`);
  assert.equal(metrics.edges, 0);
});

test('an even slope of light is not relief', () => {
  const { metrics } = measured(
    photo((x) => {
      const byte = toSrgbByte(0.4 + 0.004 * x);
      return [byte, byte, byte];
    }),
  );
  assert.ok(metrics.relief < 0.5, `relief ${metrics.relief}`);
});

test('with 0.7 times the light, relief changes by less than 2%', () => {
  const full = measured(sample.a).metrics.relief,
    dim = measured(darker(sample.a, 0.7)).metrics.relief;
  assert.ok(full > 1, `relief ${full}`);
  assert.ok(Math.abs(dim / full - 1) < 0.02, `${full} became ${dim}`);
});

test('a step edge blurred past 0.8 mm is refused, and a sharp one is measured', () => {
  /** Brightness goes from dark to light over `mm` millimeters, halfway across. */
  const step = (mm) =>
    photo((x) => {
      const t = Math.max(0, Math.min(1, (x - 20) / mm + 0.5));
      const byte = toSrgbByte(0.25 + 0.3 * t);
      return [byte, byte, byte];
    });
  assert.equal(refused(step(2)), 'blur');
  const { metrics } = measured(step(0.05));
  assert.ok(metrics.edgeWidthMm < 0.8, `edge ${metrics.edgeWidthMm}`);
});

test('more than 2% clipped pixels is refused, for white and for black', () => {
  // A band as wide as the recess. 0.9 mm of 30 mm is 3%, and 0.3 mm is 1%.
  const band = (mm, color) => photo((_, y) => (y >= 10 && y < 10 + mm ? color : GRAY));
  assert.equal(refused(band(0.9, [255, 255, 255])), 'clipped');
  assert.equal(refused(band(0.9, [0, 0, 0])), 'clipped');
  measured(band(0.3, [255, 255, 255]));
});

test('a photo with too little detail, or crossed corners, is refused', () => {
  const small = [
    { x: 100, y: 100 },
    { x: 380, y: 100 },
    { x: 380, y: 310 },
    { x: 100, y: 310 },
  ];
  assert.equal(refused(photo(() => GRAY), small), 'resolution');
  const [tl, tr, br, bl] = SAMPLE_CORNERS;
  assert.equal(refused(photo(() => GRAY), [tr, tl, br, bl]), 'corners');
});

test('a planted 1 mm² teal patch is measured within 15%', () => {
  const radius = Math.sqrt(1 / Math.PI);
  const patches = {
    round: (x, y) => Math.hypot(x - 21.3, y - 13.7) < radius,
    square: (x, y) => x >= 12 && x < 13 && y >= 8 && y < 9,
  };
  for (const [name, inside] of Object.entries(patches)) {
    const { crop } = measured(photo((x, y) => (inside(x, y) ? TEAL : GRAY)));
    const { metrics } = findResidue(crop, SAMPLE_RELEASE_HEX);
    assert.equal(metrics.specks, 1, name);
    assert.ok(Math.abs(metrics.areaMm2 - 1) < 0.15, `${name}: ${metrics.areaMm2} mm²`);
  }
});

test('a clean surface has 0 specks, even when it is rough', () => {
  for (const image of [photo(() => GRAY), sample.a]) {
    const { metrics } = findResidue(measured(image).crop, SAMPLE_RELEASE_HEX);
    assert.equal(metrics.specks, 0);
    assert.equal(metrics.areaMm2, 0);
  }
});

test('release filament that color cannot tell apart is not counted as clean', () => {
  const { crop } = measured(photo(() => TEAL));
  assert.equal(findResidue(crop, SAMPLE_RELEASE_HEX).metrics, null);
  assert.equal(findResidue(crop, '#808080').reason, 'neutral');
});

test('the built-in sample shows a clear difference and three specks', () => {
  const a = measured(sample.a),
    b = measured(sample.b);
  assert.equal(compareRelief(a.metrics.relief, b.metrics.relief).rougher, 'a');
  assert.equal(findResidue(b.crop, SAMPLE_RELEASE_HEX).metrics.specks, 3);
});

test('a ratio under 1.25 is no clear difference', () => {
  assert.equal(compareRelief(5, 4.1).clear, false);
  assert.equal(compareRelief(5, 4).clear, true);
  // Two very smooth surfaces differ mostly by camera noise.
  assert.equal(compareRelief(0.1, 0.4).clear, false);
});

test('the saved crop gives the same numbers again', () => {
  const { crop, metrics } = measured(sample.a);
  const { relief, edges, patchiness } = measureSurface(crop);
  assert.deepEqual([relief, edges, patchiness], [metrics.relief, metrics.edges, metrics.patchiness]);
});

test('CIEDE2000 matches published pairs from Sharma, Wu and Dalal', () => {
  const pairs = [
    [[50, 2.6772, -79.7751], [50, 0, -82.7485], 2.0425],
    [[50, 2.5, 0], [73, 25, -18], 27.1492],
  ];
  for (const [one, two, expected] of pairs)
    assert.ok(Math.abs(deltaE00(one, two) - expected) < 0.0001, `${deltaE00(one, two)}`);
});

test('a 5 mm shadow cast by the 12 mm bridge leg does not inflate relief', () => {
  const shadowed = photo((x) => {
    const shade = x < 5 ? 0.35 : 1;
    const byte = toSrgbByte(toLinear(GRAY[0]) * shade);
    return [byte, byte, byte];
  });
  const { metrics } = measured(shadowed);
  assert.ok(metrics.relief < 1.5, `leg shadow leaked into relief: ${metrics.relief}`);
});
