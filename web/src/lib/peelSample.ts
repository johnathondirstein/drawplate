import type { Corners, RgbaImage } from './peel';

/**
 * Two made-up undersides, so Peel Lab can be tried without a print. Nobody photographed these. The
 * words "Simulated surface" are part of the pixels, so a saved copy still says so.
 *
 * The same numbers come out every time: all of the texture grows from fixed seeds.
 */

export const SAMPLE_LABEL = 'Simulated surface';
export const SAMPLE_RELEASE_HEX = '#0D9488';

const PX_PER_MM = 20;
const PART_W = 40 * PX_PER_MM,
  PART_H = 30 * PX_PER_MM;
const LEFT = 80,
  TOP = 60;
/** Room under the recess for the words. */
const BOTTOM = 120;
const WIDTH = PART_W + 2 * LEFT,
  HEIGHT = TOP + PART_H + BOTTOM;

/** Where the recess is in both pictures. */
export const SAMPLE_CORNERS: Corners = [
  { x: LEFT, y: TOP },
  { x: LEFT + PART_W, y: TOP },
  { x: LEFT + PART_W, y: TOP + PART_H },
  { x: LEFT, y: TOP + PART_H },
];

/** Light gray PLA and teal PETG, in linear light. */
const PART = [0.434, 0.445, 0.412];
const RELEASE = [0.004, 0.296, 0.246];
const INK = [0.012, 0.012, 0.012];

/** A small seeded generator (mulberry32), from 0 up to 1. */
function random(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Smooth noise from -1 to 1 with features about one unit wide. */
function noise(x: number, y: number, seed: number) {
  const corner = (i: number, j: number) => {
    let n = (Math.imul(i, 374761393) + Math.imul(j, 668265263) + Math.imul(seed, 1274126177)) | 0;
    n = Math.imul(n ^ (n >>> 13), 1274126177);
    return ((n ^ (n >>> 16)) >>> 0) / 2147483648 - 1;
  };
  const i = Math.floor(x),
    j = Math.floor(y);
  const ease = (t: number) => t * t * (3 - 2 * t);
  const u = ease(x - i),
    v = ease(y - j);
  return (
    (corner(i, j) * (1 - u) + corner(i + 1, j) * u) * (1 - v) +
    (corner(i, j + 1) * (1 - u) + corner(i + 1, j + 1) * u) * v
  );
}

/** One line across the part every `pitch` millimeters, from 0 between lines to 1 on top of one. */
function ridge(at: number, pitch: number) {
  const phase = at / pitch - Math.floor(at / pitch);
  return Math.max(0, 1 - Math.abs(phase - 0.5) / 0.3);
}

/**
 * Supports printed in the same material as the part: lines that stayed behind, torn stubs that catch
 * the light on one side and throw a shadow on the other, and pale stressed patches.
 */
function scarred(): Float32Array {
  const shade = new Float32Array(PART_W * PART_H);
  for (let j = 0; j < PART_H; j++)
    for (let i = 0; i < PART_W; i++) {
      const x = i / PX_PER_MM,
        y = j / PX_PER_MM;
      const torn = noise(x / 3, y / 1.4, 11) > -0.2 ? 1 : 0.15;
      shade[j * PART_W + i] =
        0.12 * torn * ridge(y + 0.12 * noise(x / 2, y / 2, 12), 1.6) +
        0.06 * noise(x / 3.5, y / 3.5, 13) +
        0.012 * noise(x * 7, y * 7, 14);
    }
  const next = random(4107);
  for (let n = 0; n < 72; n++) {
    const cx = 1 + next() * 38,
      cy = 1 + next() * 28;
    const long = 0.5 + next() * 1.5,
      thick = 0.14 + next() * 0.16;
    const lift = 0.16 + next() * 0.12;
    const x0 = Math.max(0, Math.floor((cx - long - 0.2) * PX_PER_MM)),
      x1 = Math.min(PART_W - 1, Math.ceil((cx + long + 0.2) * PX_PER_MM));
    const y0 = Math.max(0, Math.floor((cy - 3 * thick) * PX_PER_MM)),
      y1 = Math.min(PART_H - 1, Math.ceil((cy + 5 * thick) * PX_PER_MM));
    for (let j = y0; j <= y1; j++)
      for (let i = x0; i <= x1; i++) {
        const x = i / PX_PER_MM - cx,
          y = j / PX_PER_MM - cy;
        const end = Math.max(0, 1 - (x / long) ** 4);
        const bump = (offset: number) => Math.exp(-(((y - offset) / thick) ** 2)) * end;
        shade[j * PART_W + i] += lift * (bump(0) - 1.1 * bump(1.8 * thick));
      }
  }
  return shade;
}

/** Supports with a release layer: only the fine lines of the bridge itself. */
function clean(): Float32Array {
  const shade = new Float32Array(PART_W * PART_H);
  for (let j = 0; j < PART_H; j++)
    for (let i = 0; i < PART_W; i++) {
      const x = i / PX_PER_MM,
        y = j / PX_PER_MM;
      shade[j * PART_W + i] =
        0.03 * ridge(y + 0.04 * noise(x / 4, y / 4, 21), 0.65) +
        0.016 * noise(x / 3.5, y / 3.5, 22) +
        0.01 * noise(x * 7, y * 7, 23);
    }
  return shade;
}

/** Bits left behind by the release layer: center and radius in millimeters. */
const SPECKS = [
  [9.4, 21.2, 0.32],
  [23.7, 8.6, 0.26],
  [33.1, 17.9, 0.3],
];

/** Five-by-seven letters, one number to a row, with the leftmost dot in the highest bit. */
const LETTERS: Record<string, number[]> = {
  ' ': [0, 0, 0, 0, 0, 0, 0],
  S: [14, 17, 16, 14, 1, 17, 14],
  a: [0, 0, 14, 1, 15, 17, 15],
  c: [0, 0, 14, 16, 16, 17, 14],
  d: [1, 1, 13, 19, 17, 17, 15],
  e: [0, 0, 14, 17, 31, 16, 14],
  f: [6, 9, 8, 28, 8, 8, 8],
  i: [4, 0, 12, 4, 4, 4, 14],
  l: [12, 4, 4, 4, 4, 4, 14],
  m: [0, 0, 26, 21, 21, 21, 21],
  r: [0, 0, 22, 25, 16, 16, 16],
  s: [0, 0, 15, 16, 14, 1, 30],
  t: [8, 8, 28, 8, 8, 9, 6],
  u: [0, 0, 17, 17, 17, 19, 13],
};
const DOT = 6;
const LABEL_TOP = TOP + PART_H + 52;

/** Is this pixel ink in the words under the recess? */
function inLabel(x: number, y: number) {
  const row = Math.floor((y - LABEL_TOP) / DOT),
    column = Math.floor((x - LEFT) / DOT);
  if (row < 0 || row > 6 || column < 0) return false;
  const letter = LETTERS[SAMPLE_LABEL[Math.floor(column / 6)]];
  const dot = column % 6;
  return !!letter && dot < 5 && !!((letter[row] >> (4 - dot)) & 1);
}

function byte(linear: number) {
  const v = Math.max(0, Math.min(1, linear));
  return Math.round(255 * (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055));
}

function render(shade: Float32Array, specks: number[][]): RgbaImage {
  const data = new Uint8ClampedArray(WIDTH * HEIGHT * 4);
  for (let y = 0; y < HEIGHT; y++)
    for (let x = 0; x < WIDTH; x++) {
      const i = x - LEFT,
        j = y - TOP;
      let color = PART,
        light = 1.12;
      if (i >= 0 && j >= 0 && i < PART_W && j < PART_H) {
        light = 1 + shade[j * PART_W + i];
        const mmX = (i + 0.5) / PX_PER_MM,
          mmY = (j + 0.5) / PX_PER_MM;
        if (specks.some(([sx, sy, r]) => Math.hypot(mmX - sx, mmY - sy) < r)) color = RELEASE;
      } else if (inLabel(x, y)) color = INK;
      else {
        // The recess wall: a dark line 0.4 mm wide around the surface that is measured.
        const out = Math.max(-i - 1, i - PART_W, -j - 1, j - PART_H);
        if (out < 0.4 * PX_PER_MM) light = 0.5;
      }
      const at = (y * WIDTH + x) * 4;
      for (let c = 0; c < 3; c++) data[at + c] = byte(color[c] * light);
      data[at + 3] = 255;
    }
  return { width: WIDTH, height: HEIGHT, data };
}

/** A is peeled off supports in its own material. B is peeled off a release layer. */
export function peelSample(): { a: RgbaImage; b: RgbaImage } {
  return { a: render(scarred(), []), b: render(clean(), SPECKS) };
}
