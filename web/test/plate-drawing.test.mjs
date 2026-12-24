/** The shapes, colors and camera behind the 3D plate, checked as plain numbers with no screen. */
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bead, between, Box, bytes, creases, cross, dot, facets, perspective, sheet, Solid, stage, toHex } from '../src/components/gl.ts';

const near = (a, b, by = 1e-4) => assert.ok(Math.abs(a - b) <= by, `${a} is not ${b}`);
const corner = (at, i) => [at[i], at[i + 1], at[i + 2]];
/** How far each triangle's own front, by the order of its corners, agrees with `out`. */
function* fronts(at) {
  for (let i = 0; i < at.length; i += 9) {
    const [a, b, c] = [corner(at, i), corner(at, i + 3), corner(at, i + 6)];
    const from = (p) => p.map((v, k) => v - a[k]);
    yield { n: cross(from(b), from(c)), middle: a.map((v, k) => (v + b[k] + c[k]) / 3), i };
  }
}
/** The space inside a closed shape. It is only right, and positive, when every triangle faces out. */
const volume = (at) => {
  let sum = 0;
  for (let i = 0; i < at.length; i += 9) sum += dot(corner(at, i), cross(corner(at, i + 3), corner(at, i + 6))) / 6;
  return sum;
};

/** Twelve triangles around a 2 mm cube, each facing out. */
function cube() {
  const s = new Solid();
  for (let k = 0; k < 3; k++)
    for (const side of [1, -1]) {
      const at = (u, v) => { const p = [0, 0, 0]; p[k] = side; p[(k + 1) % 3] = u; p[(k + 2) % 3] = v; return p; };
      const ring = [at(-1, -1), at(1, -1), at(1, 1), at(-1, 1)];
      const out = at(0, 0);
      s.quad(side > 0 ? ring : ring.reverse(), [out]);
    }
  return s.shape();
}

test('a color survives the trip to light and back, and mixing starts and ends where it says', () => {
  for (const hex of ['#000000', '#c3a873', '#ffffff', '#0d9488']) {
    assert.equal(toHex(bytes(hex)), hex);
    assert.equal(between(hex, '#123456', 0), hex);
    assert.equal(between('#123456', hex, 1), hex);
  }
});

test('every triangle faces out, so nothing is lit from the inside', () => {
  near(volume(cube().at), 8);
  const { at, turn } = cube();
  assert.deepEqual([...facets(at)], [...turn], 'the directions worked out from the corners are the true ones');

  const slab = new Solid().slab([10, 4, 6], [0, 0, 0], 1).shape();
  assert.ok(volume(slab.at) > 220 && volume(slab.at) < 240, 'a box a little under 240 for its round edges');
  for (const { n, i } of fronts(slab.at))
    if (Math.hypot(...n) > 1e-6) assert.ok(dot(n, [slab.turn[(i / 3) * 4], slab.turn[(i / 3) * 4 + 1], slab.turn[(i / 3) * 4 + 2]]) > 0);

  const cone = new Solid().lathe([[0, 0], [2, 0], [2, 3], [0, 3]], 48).shape();
  near(volume(cone.at), Math.PI * 4 * 3, 0.15);

  for (const fine of [true, false]) {
    const round = bead(fine).at;
    assert.ok(volume(round) > 1.5, 'a closed ball');
    for (const { n, middle } of fronts(round)) if (Math.hypot(...n) > 1e-6) assert.ok(dot(n, middle) > 0);
  }
});

test('only real edges are drawn: the twelve of a cube, and none across a flat side', () => {
  const lines = creases(cube().at);
  assert.equal(lines.length / 6, 12);
  for (let i = 0; i < lines.length; i += 6)
    assert.equal([0, 1, 2].filter((k) => lines[i + k] !== lines[i + 3 + k]).length, 1, 'along one side, never a diagonal');
  assert.equal(creases(sheet(0, 0, 4, 4, 0).at).length / 6, 4, 'a flat sheet has its outline');
});

test('the box around things starts empty and holds what is put in it', () => {
  const box = new Box();
  assert.equal(box.isEmpty(), true);
  box.add(1, 2, 3).add(-1, 5, 3);
  assert.equal(box.isEmpty(), false);
  assert.deepEqual([box.size(), box.center()], [[2, 3, 0], [0, 3.5, 3]]);
  const copy = box.clone();
  copy.add(9, 9, 9);
  assert.equal(box.max.x, 1, 'a copy is its own');
  assert.equal(new Set(box.corners().map(String)).size, 4);
});

test('the camera puts what it looks at in the middle, and moves it by the shift alone', () => {
  const see = (shift, [x, y, z]) => {
    const { view: m } = perspective([0, 0, 10], [1, 0, 0], [0, 1, 0], [0, 0, 1], 0.5, 2, 1, 100, shift);
    const at = (row) => m[row] * x + m[4 + row] * y + m[8 + row] * z + m[12 + row];
    return [at(0) / at(3), at(1) / at(3), at(2) / at(3)];
  };
  const [x, y] = see([0, 0], [0, 0, 0]);
  near(x, 0);
  near(y, 0);
  const [right, top] = see([0, 0], [10, 5, 0]);
  near(right, 1);
  near(top, 1);
  const moved = see([0.25, -0.5], [0, 0, 0]);
  near(moved[0], 0.25);
  near(moved[1], -0.5);
  near(see([0, 0], [0, 0, 9])[2], -1);
  near(see([0, 0], [0, 0, -90])[2], 1, 1e-3);
});

test('without WebGL 2 the stage says so at once, and the page draws the plate in 2D', () => {
  assert.throws(() => stage({ getContext: () => null }), /WebGL 2 unavailable/);
});
