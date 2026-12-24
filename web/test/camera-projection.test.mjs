import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  calibrationFrom,
  changedInAll,
  convexHull,
  cornersAt,
  diffAgainstEmptyPlate,
  envelopeRings,
  headsUsed,
  isUsable,
  layerPath,
  linePath,
  medianPicture,
  parseCalibration,
  PLATE_CORNERS_MM,
  platePolygon,
  projectBedPoint,
  projectionMatrix,
  solveHomography4Pt,
  toolheadZone,
  traceLayer,
  U1_CAMERA,
} from '../src/components/watch/cameraProjection.ts';

const gap = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1]);
const near = (a, b, px, words) => assert.ok(gap(a, b) < px, `${words}: ${a} is ${gap(a, b).toFixed(2)} px from ${b}`);

test('the four plate corners come back within 1 px', () => {
  PLATE_CORNERS_MM.forEach(([x, y], i) =>
    near(projectBedPoint(x, y, 0, U1_CAMERA), U1_CAMERA.corners[i], 0.01, `corner ${i}`),
  );
});

test('a homography maps its own points and one it was not given', () => {
  const truth = [0.8, -0.2, 300, 0.1, 0.5, 200, 0.0004, -0.0006, 1];
  const map = (h, [x, y]) => {
    const w = h[6] * x + h[7] * y + h[8];
    return [(h[0] * x + h[1] * y + h[2]) / w, (h[3] * x + h[4] * y + h[5]) / w];
  };
  const h = solveHomography4Pt(PLATE_CORNERS_MM, PLATE_CORNERS_MM.map((p) => map(truth, p)));
  near(map(h, [97, 181]), map(truth, [97, 181]), 1e-6, 'inner point');
  assert.equal(solveHomography4Pt([[0, 0], [1, 1], [2, 2], [3, 3]], PLATE_CORNERS_MM), null);
});

// Measured in the real frames. None of these is a plate corner, so the four corners do not fix them.
test('real plate edges in frame 0002 lie on the projected plate', () => {
  const toEdge = (at, uv) => {
    let best = Infinity;
    for (let i = 0; i <= 2700; i++) best = Math.min(best, gap(at(i / 10), uv));
    return best;
  };
  const right = (y) => projectBedPoint(270, y, 0);
  for (const uv of [[1150, 819], [1200, 803.5], [1250, 788]]) assert.ok(toEdge(right, uv) < 4, `right edge at ${uv}: ${toEdge(right, uv)}`);
  const left = (y) => projectBedPoint(0, y, 0);
  for (const uv of [[210, 465], [250, 463], [350, 459.5], [400, 457]]) assert.ok(toEdge(left, uv) < 3, `left edge at ${uv}`);
  // Low contrast: a soft dark line that was picked by hand.
  const front = (x) => projectBedPoint(x, 0, 0);
  for (const uv of [[470, 607], [700, 700], [1000, 835]]) assert.ok(toEdge(front, uv) < 8, `front edge at ${uv}`);
});

test('the height axis agrees with the docked heads in frame 0001', () => {
  // Warning triangles on four docked heads, one dock pitch (67.81 mm, from telemetry) apart. Their depth and
  // height come from the same fit, so this checks that r1 x r2 rebuilds the fitted vertical axis.
  [[1211.2, 305.5], [1382.5, 303.0], [1580.5, 306.5], [1792.5, 318.8]].forEach((uv, i) =>
    near(projectBedPoint(24.8 + 67.81 * i, 314.3, 50.2), uv, 4, `head ${i + 1}`),
  );
});

test('the first extrusion of layer 1 lands on the tip under the toolhead in frame 0002', () => {
  // Held out of the fit. The bright tip under the shroud is at (1740, 524).
  near(projectBedPoint(234.795, 238.449, 0.3, U1_CAMERA, 0.3), [1740, 524], 12, 'nozzle');
});

test('higher is always further up in the picture', () => {
  for (let x = 0; x <= 270; x += 30)
    for (let y = 30; y <= 270; y += 30) {
      let last = Infinity;
      for (let z = 0; z <= 60; z += 2) {
        const v = projectBedPoint(x, y, z)[1];
        assert.ok(v < last, `at ${x}, ${y}, ${z}`);
        last = v;
      }
    }
});

test('the plate goes down in the picture as it does in the printer, and the nozzle plane stays', () => {
  assert.ok(projectBedPoint(100, 100, 0, U1_CAMERA, 20)[1] > projectBedPoint(100, 100, 0, U1_CAMERA, 0)[1]);
  assert.deepEqual(projectBedPoint(100, 100, 20, U1_CAMERA, 20), projectBedPoint(100, 100, 0, U1_CAMERA, 0));
  // Parked 275 mm down, as in frame 0001, no corner of the plate is in the picture.
  for (const c of cornersAt(U1_CAMERA, 275)) assert.ok(c[1] > 1080, `corner at ${c}`);
});

test('P = K [R | t] is the same projection for a lens without bend', () => {
  // A camera 400 mm in front of the plate and 300 mm up, looking at its middle, worked out by hand:
  // forward (0, .8720, -.4895), down (0, -.4895, -.8720), right (1, 0, 0).
  const lens = { ...U1_CAMERA.lens, k1: 0, k2: 0 };
  const length = Math.hypot(535, 300), fwd = [0, 535 / length, -300 / length], down = [0, -300 / length, -535 / length];
  const see = ([x, y, z]) => {
    const d = [x - 135, y + 400, z - 300], depth = d[1] * fwd[1] + d[2] * fwd[2];
    return [lens.cx + (lens.f * d[0]) / depth, lens.cy + (lens.f * (d[1] * down[1] + d[2] * down[2])) / depth];
  };
  const straight = calibrationFrom(PLATE_CORNERS_MM.map(([x, y]) => see([x, y, 0])), lens);
  const P = projectionMatrix(straight);
  near(projectBedPoint(50, 60, 70, straight), see([50, 60, 70]), 1e-6, 'a point 70 mm up, from the corners alone');
  const [u, v, w] = [0, 4, 8].map((r) => P[r] * 50 + P[r + 1] * 60 + P[r + 2] * 70 + P[r + 3]);
  near(projectBedPoint(50, 60, 70, straight), [u / w, v / w], 1e-6, 'P');
});

test('corners set while the plate is down are the same calibration', () => {
  const cal = calibrationFrom(cornersAt(U1_CAMERA, 9), U1_CAMERA.lens, 9);
  cal.corners.forEach((c, i) => near(c, U1_CAMERA.corners[i], 0.05, `corner ${i}`));
});

test('corners that make no plate are refused, and so is a damaged save', () => {
  const [a, b, c, d] = U1_CAMERA.corners;
  assert.equal(isUsable({ ...U1_CAMERA, corners: [b, a, c, d] }), false);
  assert.equal(isUsable({ ...U1_CAMERA, corners: [a, a, c, d] }), false);
  assert.equal(projectBedPoint(1, 1, 0, { ...U1_CAMERA, corners: [a, a, c, d] }), null);
  for (const raw of [null, '', '{', '[]', '[[1,2],[3,4],[5,6],["7",8]]', JSON.stringify([b, a, c, d])]) assert.equal(parseCalibration(raw), null);
  assert.deepEqual(parseCalibration(JSON.stringify(U1_CAMERA.corners)).corners, U1_CAMERA.corners);
});

const sliced = {
  // x0 y0 x1 y1 head _ travel
  segments: new Float32Array([
    [200, 200, 240, 200, 2, 0, 0], [240, 200, 240, 240, 2, 0, 0], [0, 0, 270, 270, 2, 0, 1], [50, 50, 60, 50, 1, 0, 0],
    [200, 200, 240, 240, 2, 0, 0], [240, 240, 200, 240, 2, 0, 0],
  ].flat()),
  meta: { layerZMm: [0.3, 0.54], layerSegmentOffsets: [0, 4, 6] },
};

test('a layer is drawn for one head without its travel moves', () => {
  const path = layerPath(sliced, 0, 2, U1_CAMERA, 0.3);
  assert.equal(path.match(/M/g).length, 1);
  assert.ok(!/NaN|Infinity/.test(path));
  assert.equal(layerPath(sliced, 0, 0, U1_CAMERA, 0.3), '');
  assert.equal(layerPath(sliced, 9, 2, U1_CAMERA, 0.3), '');
  assert.equal(envelopeRings(sliced).length, 2);
  assert.equal(convexHull([[0, 0], [2, 0], [2, 2], [0, 2], [1, 1]]).length, 4);
  // One straight edge across the plate is split, so that it can follow the lens.
  assert.ok(linePath([[0, 0, 0], [0, 270, 0]], U1_CAMERA).match(/L/g).length > 15);
});

test('the toolhead zone covers the toolhead that is in frame 0002', () => {
  const zone = toolheadZone(sliced, 1, U1_CAMERA);
  const us = zone.map((p) => p[0]), vs = zone.map((p) => p[1]);
  assert.ok(Math.min(...us) < 1515 && Math.max(...us) > 1840 && Math.max(...vs) > 520, JSON.stringify(zone));
});

test('corners set at any plate height are the same calibration, also when they are far outside the picture', () => {
  for (const drop of [60, 90, 120, 200, 270]) {
    const cal = calibrationFrom(cornersAt(U1_CAMERA, drop), U1_CAMERA.lens, drop);
    cal.corners.forEach((c, i) => near(c, U1_CAMERA.corners[i], 0.05, `corner ${i} at ${drop} mm`));
  }
});

test('a coordinate that is no number neither hangs nor spoils the good moves beside it', () => {
  for (const bad of [NaN, Infinity, -Infinity]) {
    assert.equal(projectBedPoint(bad, 1, 0), null);
    assert.equal(projectBedPoint(1, 1, 0, U1_CAMERA, bad), null);
    const file = {
      segments: new Float32Array([[50, 50, 60, 50, 1, 0, 0], [70, 50, bad, 50, 1, 0, 0], [80, 50, 90, 50, 1, 0, 0]].flat()),
      meta: { layerZMm: [0.3], layerSegmentOffsets: [0, 3] },
    };
    assert.equal(layerPath(file, 0, 1, U1_CAMERA, 0.3).match(/M/g).length, 2);
    assert.ok(!/NaN|Infinity/.test(JSON.stringify(envelopeRings(file)) + layerPath(file, 0, 1, U1_CAMERA, 0.3)));
  }
});

/** A pen that writes the path down the way layerPath does. */
const pens = () => {
  const px = (u, v) => `${u.toFixed(1)} ${v.toFixed(1)}`;
  return Array.from({ length: 4 }, () => ({ d: '', moveTo(u, v) { this.d += 'M' + px(u, v); }, lineTo(u, v) { this.d += 'L' + px(u, v); } }));
};

test('the canvas gets the same lines as the path, for every head', () => {
  for (const [index, drop] of [[0, 0.3], [1, 0.54], [0, 60]]) {
    const all = pens();
    traceLayer(sliced, index, U1_CAMERA, drop, all);
    all.forEach(({ d }, head) => assert.equal(d, layerPath(sliced, index, head, U1_CAMERA, drop), `layer ${index}, head ${head}`));
  }
  const none = pens();
  for (const index of [-1, 9, NaN]) traceLayer(sliced, index, U1_CAMERA, 0.3, none);
  assert.equal(none.map((p) => p.d).join(''), '');
});

test('short steps are joined, and the end of a line is kept', () => {
  const n = 2000, row = (i) => [100 + i * 0.05, 100, 100 + (i + 1) * 0.05, 100, 0, 0, 0];
  const file = { segments: new Float32Array(Array.from({ length: n }, (_, i) => row(i)).flat()), meta: { layerZMm: [0.3], layerSegmentOffsets: [0, n] } };
  const all = pens();
  traceLayer(file, 0, U1_CAMERA, 0.3, all, 3);
  const points = all[0].d.split(/[ML]/).slice(1).map((p) => p.split(' ').map(Number));
  assert.ok(points.length < 200, String(points.length));
  near(points.at(-1), projectBedPoint(200, 100, 0.3, U1_CAMERA, 0.3), 0.5, 'the end');
});

test('the heads in a file are the ones that print, and not the ones that only move', () => {
  assert.deepEqual(headsUsed(sliced), [false, true, true, false]);
  assert.deepEqual(headsUsed({ segments: new Float32Array([1, 1, 9, 9, 3, 0, 1, 1, 1, 9, 9, 7, 0, 0]), meta: { layerZMm: [0.3], layerSegmentOffsets: [0, 2] } }), [false, false, false, false]);
  assert.deepEqual(envelopeRings({ segments: new Float32Array(0), meta: { layerZMm: [], layerSegmentOffsets: [] } }), []);
});

/* The comparison */

const W = 192, H = 108;
function scene(seed = 1) {
  const a = new Uint8ClampedArray(W * H * 4);
  let s = seed;
  for (let i = 0; i < a.length; i += 4) {
    s = (s * 16807) % 2147483647;
    a[i] = a[i + 1] = a[i + 2] = 60 + (s % 9);
    a[i + 3] = 255;
  }
  return a;
}
const paint = (a, x0, y0, x1, y1, value) => {
  const out = a.slice();
  for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) out.fill(value, (y * W + x) * 4, (y * W + x) * 4 + 3);
  return out;
};
const size = { width: W, height: H };

test('the same picture twice has no difference at all', () => {
  const a = scene();
  assert.equal(diffAgainstEmptyPlate(a, a, size).changed, 0);
  assert.equal(diffAgainstEmptyPlate(a, a, { ...size, within: platePolygon(U1_CAMERA, 0) }).changed, 0);
});

test('camera noise and a change of exposure are not a difference', () => {
  assert.equal(diffAgainstEmptyPlate(scene(1), scene(77), size).changed, 0);
  assert.equal(diffAgainstEmptyPlate(scene(), scene().map((v, i) => (i % 4 === 3 ? 255 : v * 1.5)), size).changed, 0);
});

test('a thing on the plate is found, and the same thing as glare is not', () => {
  const a = scene();
  const found = diffAgainstEmptyPlate(a, paint(a, 80, 50, 100, 60, 180), size);
  assert.ok(found.changed > 150 && found.changed <= 200, String(found.changed));
  const glare = diffAgainstEmptyPlate(a, paint(a, 80, 50, 100, 60, 250), size);
  assert.equal(glare.changed, 0);
  assert.equal(glare.mask[55 * W + 90], 3);
  // Glare that was only in the empty picture counts as well.
  assert.equal(diffAgainstEmptyPlate(paint(a, 80, 50, 100, 60, 250), a, size).changed, 0);
});

test('nothing is reported where the toolhead can be or off the plate', () => {
  const a = scene(), b = paint(a, 80, 50, 100, 60, 180);
  const box = [[700, 400], [1100, 400], [1100, 700], [700, 700]];
  assert.equal(diffAgainstEmptyPlate(a, b, { ...size, ignore: [box] }).changed, 0);
  assert.equal(diffAgainstEmptyPlate(a, b, { ...size, within: [[0, 0], [600, 0], [600, 1080], [0, 1080]] }).changed, 0);
});

test('two pictures that do not match are refused, not marked all over', () => {
  const a = scene();
  assert.equal(diffAgainstEmptyPlate(a, paint(a, 0, 0, 90, H, 200), size).problem, 'scene-differs');
  assert.equal(diffAgainstEmptyPlate(a, scene().fill(240), size).problem, 'scene-differs');
  assert.equal(diffAgainstEmptyPlate(a, scene().fill(255), size).problem, 'too-little-visible');
  assert.throws(() => diffAgainstEmptyPlate(a, a.slice(4), size), RangeError);
});

test('a toolhead that moves on leaves no mark, and a thing that stays does', () => {
  const a = scene();
  const spots = [10, 60, 130];
  // The toolhead is somewhere else in each picture of the empty plate, and drops out of the reference.
  const empty = medianPicture(spots.map((x) => paint(a, x, 40, x + 20, 60, 230)));
  assert.deepEqual(empty, a);
  const thing = paint(a, 90, 80, 100, 90, 180);
  const masks = spots.map((x) => diffAgainstEmptyPlate(empty, paint(thing, x, 40, x + 20, 60, 230), size).mask);
  const all = changedInAll(masks);
  assert.equal(all[50 * W + 70], 0);
  assert.equal(all[85 * W + 95], 1);
  assert.equal(changedInAll([]).length, 0);
});

test('the print itself is left out when it is given as a mask', () => {
  const a = scene(), b = paint(a, 80, 50, 100, 60, 180);
  const skip = new Uint8Array(W * H);
  for (let y = 48; y < 62; y++) skip.fill(1, y * W + 78, y * W + 102);
  assert.equal(diffAgainstEmptyPlate(a, b, { ...size, skip }).changed, 0);
});
