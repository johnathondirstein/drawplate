/**
 * Where a G-code point lands in the U1 chamber camera's 1920 x 1080 picture.
 *
 * Textbook pinhole camera, x = K [R | t] X, plus two radial lens terms, because straight parts of the
 * printer are visibly bent in this camera. Four plate corners give the plane homography, and its two
 * columns give the third, vertical one (r3 = r1 x r2). No packages, no DOM.
 *
 * The U1 lowers the plate as a print grows, and the camera and the nozzle stay at their height. So
 * the picture of a point depends on how far the plate has gone down: `bedDropMm`, the Z being printed.
 */

export const FRAME_W = 1920;
export const FRAME_H = 1080;
export const PLATE_MM = 270;

export type Px = readonly [u: number, v: number];
/** Front left, front right, back right, back left. */
export type Corners = readonly [Px, Px, Px, Px];

/** Focal length and image centre in px of the full frame, and radial terms in normalized units. */
export interface Lens {
  f: number;
  cx: number;
  cy: number;
  k1: number;
  k2: number;
}

export interface CameraCalibration {
  /** The plate corners in the picture while the first layer prints (bed drop 0). */
  corners: Corners;
  lens: Lens;
}

export const PLATE_CORNERS_MM: Corners = [
  [0, 0],
  [PLATE_MM, 0],
  [PLATE_MM, PLATE_MM],
  [0, PLATE_MM],
];

/**
 * Fitted to two frames of one real U1. Front left and front right are seen. Back left has little
 * contrast, and back right is hidden behind the edge of the chamber, so those two come from the fit.
 * Two versions of the fit differ by up to 5 px. Another printer's camera can sit a little differently.
 */
export const U1_CAMERA: CameraCalibration = {
  corners: [
    [180.8, 465.9],
    [1045.7, 847.4],
    [1902.0, 537.1],
    [1061.6, 449.4],
  ],
  lens: { f: 1319.44, cx: 916.24, cy: 549.3, k1: -0.33753, k2: 0.08642 },
};

/** Row-major 3 x 3. */
export type Mat3 = readonly number[];
/** Row-major 3 x 4. */
export type Mat34 = readonly number[];

/** The homography that takes four plane points to four image points. Null when they are degenerate. */
export function solveHomography4Pt(from: Corners, to: Corners): Mat3 | null {
  // Two rows of the direct linear transform for each point, with h33 = 1.
  const m: number[][] = [];
  for (let i = 0; i < 4; i++) {
    const [x, y] = from[i],
      [u, v] = to[i];
    m.push([x, y, 1, 0, 0, 0, -u * x, -u * y, u], [0, 0, 0, x, y, 1, -v * x, -v * y, v]);
  }
  for (let c = 0; c < 8; c++) {
    let best = c;
    for (let r = c + 1; r < 8; r++) if (Math.abs(m[r][c]) > Math.abs(m[best][c])) best = r;
    if (!(Math.abs(m[best][c]) > 1e-10)) return null;
    [m[c], m[best]] = [m[best], m[c]];
    for (let r = 0; r < 8; r++) {
      if (r === c) continue;
      const by = m[r][c] / m[c][c];
      for (let k = c; k < 9; k++) m[r][k] -= by * m[c][k];
    }
  }
  return [...m.map((row, i) => row[8] / row[i]), 1];
}

/** Bends a straight-lines position (normalized) the way the lens does, and gives the pixel. */
function bend(x: number, y: number, { f, cx, cy, k1, k2 }: Lens): Px {
  const r2 = x * x + y * y,
    s = 1 + k1 * r2 + k2 * r2 * r2;
  return [cx + f * x * s, cy + f * y * s];
}

/**
 * The way back from a pixel: Newton on the distance from the image centre, held inside a bracket. When
 * the plate is far down its corners are far outside the picture, and plain repetition does not settle there.
 */
function unbend([u, v]: Px, { f, cx, cy, k1, k2 }: Lens): Px {
  const dx = (u - cx) / f,
    dy = (v - cy) / f,
    bent = Math.hypot(dx, dy);
  if (!bent) return [0, 0];
  const over = (r: number) => r * (1 + r * r * (k1 + k2 * r * r)) - bent;
  let lo = 0,
    hi = 1;
  while (over(hi) < 0) {
    lo = hi;
    hi *= 2;
    // This lens never bends that far out.
    if (hi > 1e6) return [NaN, NaN];
  }
  let r = Math.min(hi, Math.max(lo, bent));
  for (let i = 0; i < 60; i++) {
    const miss = over(r);
    if (Math.abs(miss) < 1e-13 * bent) break;
    if (miss > 0) hi = r;
    else lo = r;
    const next = r - miss / (1 + r * r * (3 * k1 + 5 * k2 * r * r));
    r = next > lo && next < hi ? next : (lo + hi) / 2;
  }
  return [(dx * r) / bent, (dy * r) / bent];
}

/** Closer to the camera than this, a point is behind it or as good as. */
const NEAR_MM = 5;

const cross = (a: number[], b: number[]) => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const dot = (a: number[], b: number[]) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

/** [R | t] up to scale, in mm, or null when the four corners cannot be a square plate seen from above. */
function solvePose({ corners, lens }: CameraCalibration): Mat34 | null {
  const h = solveHomography4Pt(PLATE_CORNERS_MM, corners.map((c) => unbend(c, lens)) as unknown as Corners);
  if (!h) return null;
  let a = [h[0], h[3], h[6]],
    b = [h[1], h[4], h[7]],
    t = [h[2], h[5], h[8]];
  const na = Math.hypot(...a),
    nb = Math.hypot(...b);
  if (!(na > 0 && nb > 0)) return null;
  // Millimetres: a real rotation has columns of length one.
  const scale = 1 / Math.sqrt(na * nb);
  [a, b, t] = [a, b, t].map((col) => col.map((v) => v * scale));
  // A square plate gives columns that are nearly equal and at right angles. Dragged corners may be a bit off.
  if (na / nb > 1.6 || nb / na > 1.6 || Math.abs(dot(a, b)) > 0.5) return null;
  const c = cross(a, b);
  // Every corner is in front of the camera, and the camera is above the plate.
  for (const [x, y] of PLATE_CORNERS_MM) if (!(a[2] * x + b[2] * y + t[2] >= NEAR_MM)) return null;
  if (!(-dot(c, t) > 0)) return null;
  return [a[0], b[0], c[0], t[0], a[1], b[1], c[1], t[1], a[2], b[2], c[2], t[2]];
}

const poses = new WeakMap<CameraCalibration, Mat34 | null>();
function poseOf(cal: CameraCalibration): Mat34 | null {
  let pose = poses.get(cal);
  if (pose === undefined) poses.set(cal, (pose = solvePose(cal)));
  return pose;
}

/** False when the corners are crossed, folded or otherwise not a plate. */
export const isUsable = (cal: CameraCalibration) => poseOf(cal) !== null;

/** The 3 x 4 matrix P = K [R | t], before the lens bends the picture. */
export function projectionMatrix(cal: CameraCalibration): Mat34 | null {
  const m = poseOf(cal);
  if (!m) return null;
  const { f, cx, cy } = cal.lens;
  return [0, 1, 2].flatMap((row) =>
    [0, 1, 2, 3].map((i) =>
      row === 0 ? f * m[i] + cx * m[8 + i] : row === 1 ? f * m[4 + i] + cy * m[8 + i] : m[8 + i],
    ),
  );
}

/** The pixel of a G-code point, or null when it is behind the camera or no number. It can be outside the frame. */
export function projectBedPoint(
  xMm: number,
  yMm: number,
  zMm: number,
  cal: CameraCalibration = U1_CAMERA,
  bedDropMm = 0,
): Px | null {
  const m = poseOf(cal);
  if (!m) return null;
  const z = zMm - bedDropMm;
  const depth = m[8] * xMm + m[9] * yMm + m[10] * z + m[11];
  if (!(depth >= NEAR_MM)) return null;
  const p = bend(
    (m[0] * xMm + m[1] * yMm + m[2] * z + m[3]) / depth,
    (m[4] * xMm + m[5] * yMm + m[6] * z + m[7]) / depth,
    cal.lens,
  );
  return Number.isFinite(p[0] + p[1]) ? p : null;
}

/** Where the four corners of the plate are now that it has gone down. */
export function cornersAt(cal: CameraCalibration, bedDropMm: number): Corners | null {
  const at = PLATE_CORNERS_MM.map(([x, y]) => projectBedPoint(x, y, 0, cal, bedDropMm));
  return at.every((p) => p !== null) ? (at as unknown as Corners) : null;
}

/** A calibration from corners set while the plate was already down. Null when they make no plate. */
export function calibrationFrom(corners: Corners, lens: Lens, bedDropMm = 0): CameraCalibration | null {
  const now = { corners, lens };
  if (!isUsable(now)) return null;
  if (!bedDropMm) return now;
  const first = cornersAt(now, -bedDropMm);
  const cal = first && { corners: first, lens };
  return cal && isUsable(cal) ? cal : null;
}

/** Reads what was saved. Anything that is not four pairs of numbers that make a plate is ignored. */
export function parseCalibration(raw: string | null): CameraCalibration | null {
  try {
    const c: unknown = JSON.parse(raw ?? 'null');
    if (!Array.isArray(c) || c.length !== 4) return null;
    if (!c.every((p) => Array.isArray(p) && p.length === 2 && p.every((n) => Number.isFinite(n)))) return null;
    return calibrationFrom(c as unknown as Corners, U1_CAMERA.lens);
  } catch {
    return null;
  }
}

/* Lines */

export type Point3 = readonly [x: number, y: number, z: number];

/** Longer pieces than this are split, because the lens bends straight lines. */
const STEP_MM = 12;
/** A step shorter than this in the picture is left out. */
const MIN_STEP_PX = 0.6;
const px = (p: Px) => `${p[0].toFixed(1)} ${p[1].toFixed(1)}`;

/** Turns pen moves into the shortest SVG path that looks the same. */
function pen(cal: CameraCalibration, drop: number) {
  let d = '';
  let end: Point3 | undefined, drawn: Px | null = null, waiting: Px | null = null;
  const flush = () => {
    if (waiting) d += 'L' + px(waiting);
    waiting = null;
  };
  return {
    line(a: Point3, b: Point3) {
      const length = Math.hypot(b[0] - a[0], b[1] - a[1], b[2] - a[2]);
      if (!Number.isFinite(length)) return;
      if (!end || a[0] !== end[0] || a[1] !== end[1] || a[2] !== end[2] || !drawn) {
        flush();
        drawn = projectBedPoint(...a, cal, drop);
        if (drawn) d += 'M' + px(drawn);
      }
      const parts = Math.max(1, Math.ceil(length / STEP_MM));
      for (let i = 1; i <= parts; i++) {
        const t = i / parts;
        const p = projectBedPoint(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, cal, drop);
        if (!p) {
          flush();
          drawn = null;
        } else if (!drawn) {
          d += 'M' + px(p);
          drawn = p;
        } else if (Math.hypot(p[0] - drawn[0], p[1] - drawn[1]) < MIN_STEP_PX) waiting = p;
        else {
          d += 'L' + px(p);
          drawn = p;
          waiting = null;
        }
      }
      end = b;
    },
    done() {
      flush();
      return d;
    },
  };
}

/** An SVG path through points in G-code mm. */
export function linePath(points: readonly Point3[], cal: CameraCalibration, bedDropMm = 0, close = false): string {
  const p = pen(cal, bedDropMm);
  for (let i = 1; i < points.length; i++) p.line(points[i - 1], points[i]);
  if (close && points.length > 2) p.line(points[points.length - 1], points[0]);
  return p.done();
}

/** The part of a sliced preview that this file reads. Seven numbers for each move, see Monitor.tsx. */
export interface Sliced {
  segments: Float32Array;
  /** `decimated` is set when the engine left moves out of a large file. */
  meta: { layerZMm: number[]; layerSegmentOffsets: number[]; decimated?: boolean };
}

/** A move that puts down plastic, at four real numbers. */
const isPrinted = (a: Float32Array, i: number) => a[i + 6] !== 1 && Number.isFinite(a[i] + a[i + 1] + a[i + 2] + a[i + 3]);

/** What one head prints in one layer. `index` counts from 0. */
export function layerPath({ segments: a, meta }: Sliced, index: number, head: number, cal: CameraCalibration, bedDropMm: number): string {
  const z = meta.layerZMm[index];
  if (z === undefined) return '';
  const p = pen(cal, bedDropMm);
  const to = (meta.layerSegmentOffsets[index + 1] ?? a.length / 7) * 7;
  for (let i = meta.layerSegmentOffsets[index] * 7; i < to; i += 7)
    if (a[i + 4] === head && isPrinted(a, i)) p.line([a[i], a[i + 1], z], [a[i + 2], a[i + 3], z]);
  return p.done();
}

/** Where lines go. A Path2D is one. */
export interface Pen {
  moveTo(u: number, v: number): void;
  lineTo(u: number, v: number): void;
}

/**
 * One layer for a canvas, with a pen for each head. The same lines as `layerPath`, in one pass and with
 * nothing allocated for a move, because a layer can have 50,000 of them. Steps under `minStepPx` are joined.
 */
export function traceLayer({ segments: a, meta }: Sliced, index: number, cal: CameraCalibration, bedDropMm: number, pens: readonly Pen[], minStepPx = MIN_STEP_PX) {
  const m = poseOf(cal),
    zMm = meta.layerZMm[index];
  if (!m || zMm === undefined) return;
  const { f, cx, cy, k1, k2 } = cal.lens,
    z = zMm - bedDropMm;
  // A layer is flat, so its height is worked out once.
  const x0 = m[2] * z + m[3],
    y0 = m[6] * z + m[7],
    d0 = m[10] * z + m[11];
  let u = 0,
    v = 0;
  const see = (x: number, y: number) => {
    const depth = m[8] * x + m[9] * y + d0;
    if (!(depth >= NEAR_MM)) return false;
    const p = (m[0] * x + m[1] * y + x0) / depth,
      q = (m[4] * x + m[5] * y + y0) / depth,
      r2 = p * p + q * q,
      s = 1 + r2 * (k1 + k2 * r2);
    u = cx + f * p * s;
    v = cy + f * q * s;
    return true;
  };
  const near = minStepPx * minStepPx,
    to = (meta.layerSegmentOffsets[index + 1] ?? a.length / 7) * 7;
  const heads = pens.map((pen) => ({ pen, x: NaN, y: NaN, u: 0, v: 0, down: false, waiting: false, wu: 0, wv: 0 }));
  for (let i = meta.layerSegmentOffsets[index] * 7; i < to; i += 7) {
    const h = heads[a[i + 4]];
    if (!h || !isPrinted(a, i)) continue;
    const ax = a[i],
      ay = a[i + 1],
      dx = a[i + 2] - ax,
      dy = a[i + 3] - ay;
    if (!h.down || ax !== h.x || ay !== h.y) {
      if (h.waiting) h.pen.lineTo(h.wu, h.wv);
      h.waiting = false;
      h.down = see(ax, ay);
      if (h.down) h.pen.moveTo((h.u = u), (h.v = v));
    }
    const long = dx * dx + dy * dy,
      parts = long > STEP_MM * STEP_MM ? Math.ceil(Math.sqrt(long) / STEP_MM) : 1;
    for (let n = 1; n <= parts; n++) {
      // The end itself, and not a sum, so that the next move is seen to start there.
      const seen = n === parts ? see(a[i + 2], a[i + 3]) : see(ax + (dx * n) / parts, ay + (dy * n) / parts);
      if (!seen) {
        if (h.waiting) h.pen.lineTo(h.wu, h.wv);
        h.waiting = h.down = false;
      } else if (!h.down) {
        h.pen.moveTo((h.u = u), (h.v = v));
        h.down = true;
      } else if ((u - h.u) * (u - h.u) + (v - h.v) * (v - h.v) < near) {
        h.waiting = true;
        h.wu = u;
        h.wv = v;
      } else {
        h.pen.lineTo((h.u = u), (h.v = v));
        h.waiting = false;
      }
    }
    h.x = a[i + 2];
    h.y = a[i + 3];
  }
  for (const h of heads) if (h.waiting) h.pen.lineTo(h.wu, h.wv);
}

/** Which of the four heads put anything down in this file. */
export function headsUsed({ segments: a }: Sliced): boolean[] {
  const used = [false, false, false, false];
  for (let i = 0; i + 6 < a.length; i += 7) if (a[i + 4] in used && !used[a[i + 4]] && isPrinted(a, i)) used[a[i + 4]] = true;
  return used;
}

/** The outline around a set of plane points (Andrew's monotone chain). */
export function convexHull(points: readonly Px[]): Px[] {
  const s = [...points].sort((p, q) => p[0] - q[0] || p[1] - q[1]);
  if (s.length < 3) return s;
  const half = (list: Px[]) => {
    const out: Px[] = [];
    for (const p of list) {
      while (out.length > 1) {
        const [a, b] = [out[out.length - 2], out[out.length - 1]];
        if ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0) break;
        out.pop();
      }
      out.push(p);
    }
    return out.slice(0, -1);
  };
  return [...half(s), ...half(s.reverse())];
}

/** Rows of this depth keep only their ends, which is all an outline can use. */
const ROW_MM = 0.5;

/** The outermost points of one layer, few enough to sort, from any number of moves. */
function extremes(a: Float32Array, from: number, to: number): Px[] {
  const rows = new Map<number, [left: Px, right: Px]>();
  const add = (x: number, y: number) => {
    const row = Math.floor(y / ROW_MM),
      ends = rows.get(row);
    if (!ends) rows.set(row, [[x, y], [x, y]]);
    else if (x < ends[0][0]) ends[0] = [x, y];
    else if (x > ends[1][0]) ends[1] = [x, y];
  };
  for (let i = from; i < to; i += 7)
    if (isPrinted(a, i)) {
      add(a[i], a[i + 1]);
      add(a[i + 2], a[i + 3]);
    }
  return [...rows.values()].flat();
}

export interface Ring {
  z: number;
  points: Px[];
}

/** The outline around everything printed, at up to `count` heights from the first layer to the last. */
export function envelopeRings({ segments: a, meta }: Sliced, count = 9): Ring[] {
  const { layerZMm, layerSegmentOffsets } = meta,
    last = layerZMm.length - 1;
  if (last < 0) return [];
  const picked = new Set(Array.from({ length: count }, (_, i) => Math.round((i * last) / Math.max(1, count - 1))));
  return [...picked].flatMap((l) => {
    const points = extremes(a, layerSegmentOffsets[l] * 7, (layerSegmentOffsets[l + 1] ?? a.length / 7) * 7);
    return points.length > 2 ? [{ z: layerZMm[l], points: convexHull(points) }] : [];
  });
}

/* Comparing with the empty plate */

/** The plate in the picture, with its bent edges. */
export function platePolygon(cal: CameraCalibration, bedDropMm: number, insetMm = 4): Px[] {
  const lo = insetMm,
    hi = PLATE_MM - insetMm,
    n = 10;
  const at = (i: number) => lo + ((hi - lo) * i) / n;
  const side = Array.from({ length: n }, (_, i) => i);
  return [
    ...side.map((i) => [at(i), lo]),
    ...side.map((i) => [hi, at(i)]),
    ...side.map((i) => [at(n - i), hi]),
    ...side.map((i) => [lo, at(n - i)]),
  ].flatMap(([x, y]) => projectBedPoint(x, y, 0, cal, bedDropMm) ?? []).reduce<Px[]>(
    (out, v, i, all) => (i % 2 ? [...out, [all[i - 1], v] as const] : out),
    [],
  );
}

/** How far the toolhead reaches around its nozzle, with some room to spare. */
const HEAD_REACH = { side: 38, front: 55, back: 35, up: 130 };

/**
 * Everything the toolhead can cover while it prints this layer. The printer does not report where the
 * nozzle is, so this is the whole area of the layer and not one spot.
 */
export function toolheadZone({ segments: a, meta }: Sliced, index: number, cal: CameraCalibration): Px[] {
  let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity;
  const to = (meta.layerSegmentOffsets[index + 1] ?? a.length / 7) * 7;
  for (let i = meta.layerSegmentOffsets[index] * 7; i < to; i += 7) {
    if (!isPrinted(a, i)) continue;
    x0 = Math.min(x0, a[i], a[i + 2]);
    x1 = Math.max(x1, a[i], a[i + 2]);
    y0 = Math.min(y0, a[i + 1], a[i + 3]);
    y1 = Math.max(y1, a[i + 1], a[i + 3]);
  }
  if (x0 > x1) return [];
  const { side, front, back, up } = HEAD_REACH;
  // The nozzle plane is height 0 for the camera, whatever the layer.
  const box = [x0 - side, x1 + side].flatMap((x) =>
    [y0 - front, y1 + back].flatMap((y) => [0, up].map((z) => projectBedPoint(x, y, z, cal))),
  );
  // Part of it can be beside or behind the camera. Then it can cover anything.
  if (box.some((p) => !p)) return [[0, 0], [FRAME_W, 0], [FRAME_W, FRAME_H], [0, FRAME_H]];
  return convexHull(box as Px[]);
}

export interface MaskOptions {
  width: number;
  height: number;
  /** Look only in here, in px of the full 1920 x 1080 frame. */
  within?: readonly Px[];
  /** And never in here, for example where the toolhead can be. */
  ignore?: readonly (readonly Px[])[];
  /** Nor where this is not 0, one value for each pixel, for example the print itself. */
  skip?: ArrayLike<number>;
  /** A pixel brighter than this in either picture is glare from the lamp and says nothing. */
  glareLuma?: number;
  /** Glare spills over, so its neighbours up to this many px away are left out as well. */
  glareGrowPx?: number;
  /** How much brighter or darker, of 255, counts as changed. */
  threshold?: number;
}

export interface PlateDiff {
  /** For each pixel: 0 the same, 1 changed, 2 not compared, 3 not compared because of glare. */
  mask: Uint8Array;
  changed: number;
  compared: number;
  /** Set when the two pictures cannot be compared, and then `changed` is 0. */
  problem?: 'too-little-visible' | 'scene-differs';
}

const lumaOf = (a: ArrayLike<number>, i: number) => 0.299 * a[i] + 0.587 * a[i + 1] + 0.114 * a[i + 2];

function inside(poly: readonly Px[], x: number, y: number) {
  let hit = false;
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    const [xi, yi] = poly[i],
      [xj, yj] = poly[j];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) hit = !hit;
  }
  return hit;
}

/**
 * Marks what is on the plate now and was not in the picture of the empty plate. Both pictures must be
 * taken with the plate at the same height. It points at a place to look at. It does not know what it sees.
 */
export function diffAgainstEmptyPlate(emptyRgba: ArrayLike<number>, liveRgba: ArrayLike<number>, opts: MaskOptions): PlateDiff {
  const { width: w, height: h, within, ignore = [], skip, glareLuma = 245, glareGrowPx = 2, threshold = 28 } = opts;
  const n = w * h;
  if (emptyRgba.length !== n * 4 || liveRgba.length !== n * 4) throw new RangeError('Both pictures must be width x height RGBA.');
  const mask = new Uint8Array(n),
    empty = new Float32Array(n),
    live = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    empty[i] = lumaOf(emptyRgba, i * 4);
    live[i] = lumaOf(liveRgba, i * 4);
  }
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const u = ((x + 0.5) * FRAME_W) / w,
        v = ((y + 0.5) * FRAME_H) / h;
      if (skip?.[y * w + x] || (within && !inside(within, u, v)) || ignore.some((p) => inside(p, u, v))) mask[y * w + x] = 2;
    }
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const i = y * w + x;
      if (empty[i] <= glareLuma && live[i] <= glareLuma) continue;
      for (let yy = Math.max(0, y - glareGrowPx); yy <= Math.min(h - 1, y + glareGrowPx); yy++)
        for (let xx = Math.max(0, x - glareGrowPx); xx <= Math.min(w - 1, x + glareGrowPx); xx++) {
          const j = yy * w + xx;
          if (mask[j] !== 2) mask[j] = 3;
        }
    }

  const at: number[] = [];
  for (let i = 0; i < n; i++) if (!mask[i]) at.push(i);
  const compared = at.length;
  if (compared < n * 0.01) return { mask, changed: 0, compared, problem: 'too-little-visible' };

  // The camera sets its own exposure, so the middle brightness of the two is made equal first.
  const middle = (a: Float32Array) => Float32Array.from(at, (i) => a[i]).sort()[compared >> 1];
  const gain = (middle(live) + 1) / (middle(empty) + 1);
  if (gain > 3 || gain < 1 / 3) return { mask, changed: 0, compared, problem: 'scene-differs' };

  const raw = new Uint8Array(n);
  for (const i of at) if (Math.abs(live[i] - ((empty[i] + 1) * gain - 1)) > threshold) raw[i] = 1;
  // One noisy pixel is not a thing on the plate: most of its neighbours must agree.
  let changed = 0;
  for (const i of at) {
    if (!raw[i]) continue;
    const x = i % w,
      y = (i - x) / w;
    let near = 0;
    for (let yy = Math.max(0, y - 1); yy <= Math.min(h - 1, y + 1); yy++)
      for (let xx = Math.max(0, x - 1); xx <= Math.min(w - 1, x + 1); xx++) near += raw[yy * w + xx];
    if (near < 5) continue;
    mask[i] = 1;
    changed++;
  }
  if (changed > compared * 0.4) {
    for (const i of at) mask[i] = 0;
    return { mask, changed: 0, compared, problem: 'scene-differs' };
  }
  return { mask, changed, compared };
}

/** The middle of several pictures, pixel by pixel. What moves through them, like the toolhead, drops out. */
export function medianPicture(pictures: readonly ArrayLike<number>[]): Uint8ClampedArray {
  const out = new Uint8ClampedArray(pictures[0]?.length ?? 0),
    row = new Float32Array(pictures.length);
  for (let i = 0; i < out.length; i++) {
    for (let k = 0; k < row.length; k++) row[k] = pictures[k][i];
    row.sort();
    out[i] = row[row.length >> 1];
  }
  return out;
}

/** 1 where every mask says changed. The toolhead moves on between pictures, and a thing on the plate stays. */
export function changedInAll(masks: readonly Uint8Array[]): Uint8Array {
  return (masks[0] ?? new Uint8Array()).map((_, i) => (masks.every((m) => m[i] === 1) ? 1 : 0));
}
