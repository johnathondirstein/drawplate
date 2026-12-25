import type { PeelResidueMetrics, PeelSurfaceMetrics } from './watch';

/**
 * Peel Lab: how rough the underside of a print looks in a photo, and how much release filament is
 * left on it. Plain arithmetic on pixels, with no canvas and no page, so Node can test all of it.
 *
 * The test part has a 40 × 30 mm recess. Its four corners give the scale and undo the tilt of the
 * photo. Everything is then measured on one 320 × 240 picture of the recess, which is also the
 * picture a print receipt carries, so anyone can run the same numbers again.
 */

export interface RgbaImage {
  width: number;
  height: number;
  data: Uint8ClampedArray | Uint8Array;
}

/** A spot in a photo, in pixels from its top left corner. Pixel 0 covers 0 to 1. */
export type Point = { x: number; y: number };
/** Top left, top right, bottom right, bottom left. */
export type Corners = [Point, Point, Point, Point];

export const RECESS_MM = { width: 40, height: 30 } as const;
/** Pixels per millimeter of the straightened picture. */
export const CROP_PX_PER_MM = 8;
/** A photo with less detail than the straightened picture would be guessing. */
export const MIN_PHOTO_PX_PER_MM = 8;
export const MAX_EDGE_MM = 0.8;
export const MAX_CLIPPED_PCT = 2;
/** The relief map always uses this scale, so two pictures can be compared by eye. */
export const RELIEF_SCALE_PCT = 15;
/** Below this ratio, two photos of the same surface can differ as much. */
export const CLEAR_RATIO = 1.25;
/** Relief this low is mostly camera noise, so ratios never use a smaller number. */
export const RELIEF_FLOOR_PCT = 0.5;

/** Photo kept around the recess, so its rim can be used to check the focus. */
const RIM_MM = 1.5;
/** Left out along the open sides (`y = 0, 30 mm`). */
export const INSET_MM = 1.5;
/**
 * Left out beside the two 12 mm bridge legs (`x = 0, 40 mm`). Under typical indoor room light
 * (~37 deg off vertical), each 12 mm wall casts up to a 9 mm shadow onto the recess floor;
 * masking that strip stops leg shadows from swamping real surface relief.
 */
export const WALL_INSET_MM = 9;
const FINE_MM = 0.125;
/** Bead-scale roughness cutoff (1.0 mm separates 0.4-0.6 mm FDM scars from macro light rolloff). */
const BROAD_MM = 1;
const PATCH_FINE_MM = 1.5;
const PATCH_BROAD_MM = 6;
/** Smallest step in brightness, as a share of the average, that counts as an edge. */
const MIN_EDGE_CONTRAST = 0.08;

const clamp = (value: number, low: number, high: number) => Math.max(low, Math.min(high, value));
const round2 = (value: number) => Math.round(value * 100) / 100;

/* Color */

const LINEAR = Float64Array.from({ length: 256 }, (_, byte) => {
  const v = byte / 255;
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
});

/** Light, from 0 to 1, for one sRGB byte. */
export const toLinear = (byte: number) => LINEAR[byte];

export function toSrgbByte(linear: number): number {
  const v = clamp(linear, 0, 1);
  return Math.round(255 * (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055));
}

const luminanceOf = (r: number, g: number, b: number) => 0.2126 * r + 0.7152 * g + 0.0722 * b;

export type Lab = [number, number, number];

/** CIELAB for D65, from linear light. */
export function linearToLab(r: number, g: number, b: number): Lab {
  const f = (t: number) => (t > 216 / 24389 ? Math.cbrt(t) : (24389 / 27 * t + 16) / 116);
  const x = f((0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047);
  const y = f(0.2126729 * r + 0.7151522 * g + 0.072175 * b);
  const z = f((0.0193339 * r + 0.119192 * g + 0.9503041 * b) / 1.08883);
  return [116 * y - 16, 500 * (x - y), 200 * (y - z)];
}

/** `#0D9488` as Lab, or nothing when it is not a color. */
export function hexToLab(hex: string): Lab | undefined {
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex.trim());
  if (!match) return undefined;
  const [r, g, b] = match.slice(1).map((pair) => LINEAR[parseInt(pair, 16)]);
  return linearToLab(r, g, b);
}

const DEG = Math.PI / 180;
const chroma = (lab: Lab) => Math.hypot(lab[1], lab[2]);
/** Degrees from 0 to 360. */
const hue = (a: number, b: number) => (a === 0 && b === 0 ? 0 : (Math.atan2(b, a) / DEG + 360) % 360);
/** The short way around between two hues, from 0 to 180. */
const hueGap = (one: number, two: number) => {
  const gap = Math.abs(one - two) % 360;
  return gap > 180 ? 360 - gap : gap;
};

/** CIEDE2000 color difference. About 1 is the smallest a careful eye can see side by side. */
export function deltaE00([l1, a1, b1]: Lab, [l2, a2, b2]: Lab): number {
  const mean7 = ((Math.hypot(a1, b1) + Math.hypot(a2, b2)) / 2) ** 7;
  const stretch = 1 + 0.5 * (1 - Math.sqrt(mean7 / (mean7 + 25 ** 7)));
  const c1 = Math.hypot(a1 * stretch, b1),
    c2 = Math.hypot(a2 * stretch, b2);
  const h1 = hue(a1 * stretch, b1),
    h2 = hue(a2 * stretch, b2);
  const gray = c1 * c2 === 0;
  let turn = gray ? 0 : h2 - h1;
  if (turn > 180) turn -= 360;
  else if (turn < -180) turn += 360;
  const dL = l2 - l1,
    dC = c2 - c1,
    dH = 2 * Math.sqrt(c1 * c2) * Math.sin((turn / 2) * DEG);
  const L = (l1 + l2) / 2,
    C = (c1 + c2) / 2;
  let H = h1 + h2;
  if (!gray) {
    if (Math.abs(h1 - h2) > 180) H += H < 360 ? 360 : -360;
    H /= 2;
  }
  const T =
    1 -
    0.17 * Math.cos((H - 30) * DEG) +
    0.24 * Math.cos(2 * H * DEG) +
    0.32 * Math.cos((3 * H + 6) * DEG) -
    0.2 * Math.cos((4 * H - 63) * DEG);
  const sL = 1 + (0.015 * (L - 50) ** 2) / Math.sqrt(20 + (L - 50) ** 2);
  const sC = 1 + 0.045 * C;
  const sH = 1 + 0.015 * C * T;
  const C7 = C ** 7;
  const twist =
    -Math.sin(60 * Math.exp(-(((H - 275) / 25) ** 2)) * DEG) * 2 * Math.sqrt(C7 / (C7 + 25 ** 7));
  return Math.sqrt(
    (dL / sL) ** 2 + (dC / sC) ** 2 + (dH / sH) ** 2 + twist * (dC / sC) * (dH / sH),
  );
}

/* Straightening the photo */

/** The eight numbers that carry millimeters on the recess to pixels in the photo. */
function homography(corners: Corners): number[] | undefined {
  const { width, height } = RECESS_MM;
  const flat = [
    [0, 0],
    [width, 0],
    [width, height],
    [0, height],
  ];
  const rows = flat.flatMap(([u, v], i) => {
    const { x, y } = corners[i];
    return [
      [u, v, 1, 0, 0, 0, -u * x, -v * x, x],
      [0, 0, 0, u, v, 1, -u * y, -v * y, y],
    ];
  });
  // Gauss-Jordan with the largest pivot first.
  for (let col = 0; col < 8; col++) {
    let best = col;
    for (let row = col + 1; row < 8; row++)
      if (Math.abs(rows[row][col]) > Math.abs(rows[best][col])) best = row;
    if (Math.abs(rows[best][col]) < 1e-9) return undefined;
    [rows[col], rows[best]] = [rows[best], rows[col]];
    const pivot = rows[col];
    for (let row = 0; row < 8; row++) {
      if (row === col) continue;
      const share = rows[row][col] / pivot[col];
      for (let k = col; k < 9; k++) rows[row][k] -= share * pivot[k];
    }
  }
  return rows.map((row, i) => row[8] / row[i]);
}

/** All four turns go the same way, and none is nearly straight. */
function isConvex(corners: Corners): boolean {
  let sign = 0;
  for (let i = 0; i < 4; i++) {
    const a = corners[i],
      b = corners[(i + 1) % 4],
      c = corners[(i + 2) % 4];
    const cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
    const size = Math.hypot(b.x - a.x, b.y - a.y) * Math.hypot(c.x - b.x, c.y - b.y);
    if (size < 1 || Math.abs(cross) < 0.1 * size) return false;
    if (sign && Math.sign(cross) !== sign) return false;
    sign = Math.sign(cross);
  }
  return true;
}

/** Photo pixels per millimeter along the side with the least detail. */
export function photoPxPerMm([tl, tr, br, bl]: Corners): number {
  const side = (p: Point, q: Point, mm: number) => Math.hypot(q.x - p.x, q.y - p.y) / mm;
  return Math.min(
    side(tl, tr, RECESS_MM.width),
    side(bl, br, RECESS_MM.width),
    side(tl, bl, RECESS_MM.height),
    side(tr, br, RECESS_MM.height),
  );
}

function straighten(photo: RgbaImage, h: number[], pxPerMm: number) {
  const s = CROP_PX_PER_MM;
  const rim = Math.round(RIM_MM * s);
  const cropW = RECESS_MM.width * s,
    cropH = RECESS_MM.height * s;
  const w = cropW + 2 * rim,
    tall = cropH + 2 * rim;
  const crop: RgbaImage = {
    width: cropW,
    height: cropH,
    data: new Uint8ClampedArray(cropW * cropH * 4),
  };
  const light = new Float32Array(w * tall);
  // A photo with more detail is averaged down in linear light, never skipped over.
  const n = clamp(Math.round(pxPerMm / s), 1, 4);
  const { data, width, height } = photo;
  let clipped = 0;
  for (let j = 0; j < tall; j++) {
    for (let i = 0; i < w; i++) {
      const inside = i >= rim && j >= rim && i < rim + cropW && j < rim + cropH;
      let r = 0,
        g = 0,
        b = 0;
      for (let sub = 0; sub < n * n; sub++) {
        const u = (i + ((sub % n) + 0.5) / n) / s - RIM_MM,
          v = (j + (Math.floor(sub / n) + 0.5) / n) / s - RIM_MM;
        const depth = h[6] * u + h[7] * v + 1;
        const x = clamp((h[0] * u + h[1] * v + h[2]) / depth - 0.5, 0, width - 1),
          y = clamp((h[3] * u + h[4] * v + h[5]) / depth - 0.5, 0, height - 1);
        const x0 = Math.floor(x),
          y0 = Math.floor(y);
        const x1 = Math.min(x0 + 1, width - 1),
          y1 = Math.min(y0 + 1, height - 1);
        const fx = x - x0,
          fy = y - y0;
        const p00 = (y0 * width + x0) * 4,
          p10 = (y0 * width + x1) * 4,
          p01 = (y1 * width + x0) * 4,
          p11 = (y1 * width + x1) * 4;
        const w00 = (1 - fx) * (1 - fy),
          w10 = fx * (1 - fy),
          w01 = (1 - fx) * fy,
          w11 = fx * fy;
        const mix = (c: number) =>
          w00 * LINEAR[data[p00 + c]] +
          w10 * LINEAR[data[p10 + c]] +
          w01 * LINEAR[data[p01 + c]] +
          w11 * LINEAR[data[p11 + c]];
        r += mix(0);
        g += mix(1);
        b += mix(2);
        if (inside) {
          const near = (Math.round(y) * width + Math.round(x)) * 4;
          const top = Math.max(data[near], data[near + 1], data[near + 2]);
          if (top >= 250 || top <= 5) clipped++;
        }
      }
      r /= n * n;
      g /= n * n;
      b /= n * n;
      light[j * w + i] = luminanceOf(r, g, b);
      if (inside) {
        const at = ((j - rim) * cropW + i - rim) * 4;
        crop.data[at] = toSrgbByte(r);
        crop.data[at + 1] = toSrgbByte(g);
        crop.data[at + 2] = toSrgbByte(b);
        crop.data[at + 3] = 255;
      }
    }
  }
  return {
    crop,
    light,
    width: w,
    height: tall,
    clippedPct: (100 * clipped) / (cropW * cropH * n * n),
  };
}

/** A close look at a few millimeters around `center`, taken from the photo itself. For looking only. */
export function magnify(
  photo: RgbaImage,
  corners: Corners,
  center: Point,
  widthMm: number,
  outWidth: number,
): RgbaImage | undefined {
  const h = isConvex(corners) ? homography(corners) : undefined;
  if (!h) return undefined;
  const outHeight = Math.round((outWidth * RECESS_MM.height) / RECESS_MM.width);
  const out = new Uint8ClampedArray(outWidth * outHeight * 4);
  const { data, width, height } = photo;
  const step = widthMm / outWidth;
  for (let j = 0; j < outHeight; j++)
    for (let i = 0; i < outWidth; i++) {
      const u = center.x + (i + 0.5 - outWidth / 2) * step,
        v = center.y + (j + 0.5 - outHeight / 2) * step;
      const depth = h[6] * u + h[7] * v + 1;
      const x = clamp((h[0] * u + h[1] * v + h[2]) / depth - 0.5, 0, width - 1),
        y = clamp((h[3] * u + h[4] * v + h[5]) / depth - 0.5, 0, height - 1);
      const x0 = Math.floor(x),
        y0 = Math.floor(y);
      const x1 = Math.min(x0 + 1, width - 1),
        y1 = Math.min(y0 + 1, height - 1);
      const at = (j * outWidth + i) * 4;
      for (let c = 0; c < 3; c++) {
        const above =
          data[(y0 * width + x0) * 4 + c] * (1 - x + x0) + data[(y0 * width + x1) * 4 + c] * (x - x0);
        const below =
          data[(y1 * width + x0) * 4 + c] * (1 - x + x0) + data[(y1 * width + x1) * 4 + c] * (x - x0);
        out[at + c] = above * (1 - y + y0) + below * (y - y0);
      }
      out[at + 3] = 255;
    }
  return { width: outWidth, height: outHeight, data: out };
}

/* Filters */

/** Gaussian blur. Near the border it averages only what is there. */
function blur(source: Float32Array, w: number, h: number, sigma: number): Float32Array {
  const radius = Math.max(1, Math.ceil(3 * sigma));
  const kernel = Float64Array.from({ length: radius + 1 }, (_, i) =>
    Math.exp(-(i * i) / (2 * sigma * sigma)),
  );
  const pass = (from: Float32Array, length: number, lines: number, step: number, next: number) => {
    const to = new Float32Array(from.length);
    for (let i = 0; i < length; i++) {
      const low = Math.max(-radius, -i),
        high = Math.min(radius, length - 1 - i);
      let weight = 0;
      for (let k = low; k <= high; k++) weight += kernel[Math.abs(k)];
      for (let line = 0; line < lines; line++) {
        const at = line * next + i * step;
        let sum = 0;
        for (let k = low; k <= high; k++) sum += kernel[Math.abs(k)] * from[at + k * step];
        to[at] = sum / weight;
      }
    }
    return to;
  };
  return pass(pass(source, w, h, 1, w), h, w, w, 1);
}

/** Divides out the average brightness and any even slope of the light across the part. */
function evenOut(light: Float32Array, w: number, h: number): Float32Array {
  const midX = (w - 1) / 2,
    midY = (h - 1) / 2;
  let sum = 0,
    alongX = 0,
    alongY = 0;
  for (let j = 0; j < h; j++)
    for (let i = 0; i < w; i++) {
      const v = light[j * w + i];
      sum += v;
      alongX += v * (i - midX);
      alongY += v * (j - midY);
    }
  const mean = sum / (w * h);
  const out = new Float32Array(w * h).fill(1);
  if (mean < 1e-6) return out;
  let slopeX = alongX / ((h * w * (w * w - 1)) / 12),
    slopeY = alongY / ((w * h * (h * h - 1)) / 12);
  // Light that falls to almost nothing on one side is not an even slope.
  if (Math.abs(slopeX) * midX + Math.abs(slopeY) * midY > 0.8 * mean) slopeX = slopeY = 0;
  for (let j = 0; j < h; j++)
    for (let i = 0; i < w; i++)
      out[j * w + i] = light[j * w + i] / (mean + slopeX * (i - midX) + slopeY * (j - midY));
  return out;
}

/** Standard deviation in percent, away from the leg walls and open edges. */
function spreadPct(
  field: Float32Array,
  w: number,
  h: number,
  insetX: number,
  insetY: number,
): number {
  let count = 0,
    sum = 0,
    squares = 0;
  for (let j = insetY; j < h - insetY; j++)
    for (let i = insetX; i < w - insetX; i++) {
      const v = field[j * w + i];
      count++;
      sum += v;
      squares += v * v;
    }
  if (!count) return 0;
  const mean = sum / count;
  return 100 * Math.sqrt(Math.max(0, squares / count - mean * mean));
}

/**
 * Width in millimeters of the sharpest edges, from 10% to 90% of the step. Undefined when nothing
 * in the picture has enough contrast to judge the focus by.
 */
function sharpestEdgeMm(raw: Float32Array, w: number, h: number): number | undefined {
  let sum = 0;
  for (const v of raw) sum += v;
  const mean = sum / raw.length;
  if (mean < 1e-6) return undefined;
  const light = blur(raw, w, h, 1);
  for (let i = 0; i < light.length; i++) light[i] /= mean;
  const at = (x: number, y: number) => {
    const cx = clamp(x, 0, w - 1),
      cy = clamp(y, 0, h - 1);
    const x0 = Math.floor(cx),
      y0 = Math.floor(cy);
    const x1 = Math.min(x0 + 1, w - 1),
      y1 = Math.min(y0 + 1, h - 1);
    const fx = cx - x0,
      fy = cy - y0;
    return (
      (light[y0 * w + x0] * (1 - fx) + light[y0 * w + x1] * fx) * (1 - fy) +
      (light[y1 * w + x0] * (1 - fx) + light[y1 * w + x1] * fx) * fy
    );
  };

  const slope = new Float32Array(w * h);
  let steepest = 0;
  for (let j = 1; j < h - 1; j++)
    for (let i = 1; i < w - 1; i++) {
      const dx = light[j * w + i + 1] - light[j * w + i - 1],
        dy = light[(j + 1) * w + i] - light[(j - 1) * w + i];
      const size = Math.hypot(dx, dy) / 2;
      slope[j * w + i] = size;
      steepest = Math.max(steepest, size);
    }
  if (steepest < 1e-4) return undefined;

  const spots: number[] = [];
  for (let j = 1; j < h - 1; j++)
    for (let i = 1; i < w - 1; i++)
      if (slope[j * w + i] >= 0.5 * steepest) spots.push(j * w + i);
  const every = Math.max(1, Math.floor(spots.length / 400));

  const reach = Math.round(2.5 * CROP_PX_PER_MM);
  const widths: number[] = [];
  for (let s = 0; s < spots.length; s += every) {
    const i = spots[s] % w,
      j = Math.floor(spots[s] / w);
    const dx = light[j * w + i + 1] - light[j * w + i - 1],
      dy = light[(j + 1) * w + i] - light[(j - 1) * w + i];
    const size = Math.hypot(dx, dy);
    const ux = dx / size,
      uy = dy / size;
    const profile = (k: number) => at(i + ux * k, j + uy * k);
    /** Follows the step up or down until it has been level for half a millimeter. */
    const climb = (way: 1 | -1) => {
      let best = profile(0),
        bestAt = 0;
      for (let k = 1; k <= reach; k++) {
        const v = profile(way * k);
        if (way * (v - best) > 1e-4) {
          best = v;
          bestAt = k;
        } else if (k - bestAt >= CROP_PX_PER_MM / 2) break;
      }
      return { level: best, end: bestAt };
    };
    const up = climb(1),
      down = climb(-1);
    const step = up.level - down.level;
    if (step < MIN_EDGE_CONTRAST) continue;
    /** Where the profile first passes `level`, walking from the dark end. */
    const crossing = (level: number) => {
      let before = profile(-down.end);
      for (let k = -down.end + 1; k <= up.end; k++) {
        const v = profile(k);
        if (v >= level) return v === before ? k : k - 1 + (level - before) / (v - before);
        before = v;
      }
      return up.end;
    };
    widths.push(crossing(down.level + 0.9 * step) - crossing(down.level + 0.1 * step));
  }
  if (widths.length < 8) return undefined;
  widths.sort((a, b) => a - b);
  // The sharpest fifth. A photo in focus has some crisp edges even if most of the part is soft.
  return widths[Math.floor(widths.length / 5)] / CROP_PX_PER_MM;
}

/* Relief */

export interface SurfaceMeasure {
  /** Spread of brightness at the size of scars, in percent. */
  relief: number;
  /** Share of the surface, in percent, where brightness jumps by 10% within half a millimeter. */
  edges: number;
  /** Spread of brightness at the size of blotches, in percent. */
  patchiness: number;
  /** Local brightness over its surroundings, minus 1. One value per pixel of the crop. */
  field: Float32Array;
}

/**
 * The whole formula, on the straightened picture:
 *
 *   ratio = blur(Y, 0.125 mm) / blur(Y, 1 mm) - 1
 *   relief = 100 × standard deviation of ratio
 *
 * Y is linear light with its average and any even slope divided out, so a darker or brighter photo
 * of the same part gives the same number.
 */
export function measureSurface(crop: RgbaImage): SurfaceMeasure {
  const { width: w, height: h, data } = crop;
  const scale = w / RECESS_MM.width;
  const insetX = Math.min(Math.round(WALL_INSET_MM * scale), Math.floor(w / 4));
  const insetY = Math.min(Math.round(INSET_MM * scale), Math.floor(h / 4));
  // Filter only the shadow-free interior away from both 12 mm bridge legs and open edges so
  // cast leg shadows and edge seams never tilt evenOut() or bleed across the 1 mm Gaussian blur.
  const iw = w - 2 * insetX;
  const ih = h - 2 * insetY;
  const raw = new Float32Array(iw * ih);
  for (let j = 0; j < ih; j++)
    for (let i = 0; i < iw; i++) {
      const p = ((j + insetY) * w + (i + insetX)) * 4;
      raw[j * iw + i] = luminanceOf(LINEAR[data[p]], LINEAR[data[p + 1]], LINEAR[data[p + 2]]);
    }
  const light = evenOut(raw, iw, ih);
  const ratio = (small: number, large: number) => {
    const near = blur(light, iw, ih, small * scale),
      far = blur(light, iw, ih, large * scale);
    return near.map((v, i) => v / Math.max(far[i], 1e-6) - 1);
  };
  const innerField = ratio(FINE_MM, BROAD_MM);
  const innerBlotches = ratio(PATCH_FINE_MM, PATCH_BROAD_MM);

  // Scatter back into full recess dimensions (masked edge/leg strips stay 0 on the relief map).
  const field = new Float32Array(w * h);
  for (let j = 0; j < ih; j++)
    for (let i = 0; i < iw; i++) field[(j + insetY) * w + (i + insetX)] = innerField[j * iw + i];

  let steep = 0,
    count = 0;
  for (let j = 1; j < ih - 1; j++)
    for (let i = 1; i < iw - 1; i++) {
      const at = j * iw + i;
      const perPx =
        Math.hypot(
          innerField[at + 1] - innerField[at - 1],
          innerField[at + iw] - innerField[at - iw],
        ) / 2;
      if (perPx * scale * 0.5 > 0.1) steep++;
      count++;
    }
  return {
    relief: round2(spreadPct(innerField, iw, ih, 0, 0)),
    edges: round2(count ? (100 * steep) / count : 0),
    patchiness: round2(spreadPct(innerBlotches, iw, ih, 0, 0)),
    field,
  };
}

/** Relief around each pixel in percent, for drawing the map. */
export function reliefMap(field: Float32Array, w: number, h: number): Float32Array {
  const local = blur(
    field.map((v) => v * v),
    w,
    h,
    (0.4 * w) / RECESS_MM.width,
  );
  return local.map((v) => 100 * Math.sqrt(v));
}

/** Dark blue through gray to pale yellow. It stays in order without color vision. */
const HEAT: [number, number, number, number][] = [
  [0, 24, 27, 32],
  [4, 40, 70, 126],
  [8, 124, 114, 122],
  [12, 222, 168, 78],
  [15, 255, 238, 196],
];
export function heatColor(pct: number): [number, number, number] {
  const v = clamp(pct, 0, RELIEF_SCALE_PCT);
  const next = Math.max(
    1,
    HEAT.findIndex(([stop]) => stop >= v),
  );
  const low = HEAT[next - 1],
    high = HEAT[next];
  const t = (v - low[0]) / (high[0] - low[0]);
  const mix = (c: number) => Math.round(low[c] + (high[c] - low[c]) * t);
  return [mix(1), mix(2), mix(3)];
}

/* One photo, start to finish */

export type Refusal = 'corners' | 'resolution' | 'clipped' | 'blur';

export type SurfaceResult =
  | {
      ok: true;
      crop: RgbaImage;
      field: Float32Array;
      /** Everything a receipt needs but the picture, which takes a canvas to encode. */
      metrics: Omit<PeelSurfaceMetrics, 'cropPngBase64'>;
    }
  | { ok: false; reason: Refusal; message: string };

/** Measures one photo, or says why it cannot be measured. It never returns a number it doubts. */
export function analyzeSurface(photo: RgbaImage, corners: Corners): SurfaceResult {
  const refuse = (reason: Refusal, message: string): SurfaceResult => ({
    ok: false,
    reason,
    message,
  });
  const onPhoto = corners.every(
    ({ x, y }) => x >= 0 && y >= 0 && x <= photo.width && y <= photo.height,
  );
  const map = onPhoto && isConvex(corners) ? homography(corners) : undefined;
  if (!map)
    return refuse('corners', 'Put one marker on each corner of the recess. The sides cannot cross.');
  const pxPerMm = photoPxPerMm(corners);
  if (pxPerMm < MIN_PHOTO_PX_PER_MM)
    return refuse(
      'resolution',
      `The recess is too small in this photo: ${pxPerMm.toFixed(1)} pixels per mm, and it takes ${MIN_PHOTO_PX_PER_MM}. Move closer and take it again.`,
    );
  const straight = straighten(photo, map, pxPerMm);
  if (straight.clippedPct > MAX_CLIPPED_PCT)
    return refuse(
      'clipped',
      `${straight.clippedPct.toFixed(0)}% of the surface is pure white or pure black, so its detail is gone. Use softer light and take it again.`,
    );
  const edgeMm = sharpestEdgeMm(straight.light, straight.width, straight.height);
  if (edgeMm !== undefined && edgeMm > MAX_EDGE_MM)
    return refuse(
      'blur',
      `This photo is out of focus. Its sharpest edge is ${edgeMm.toFixed(1)} mm wide, and the limit is ${MAX_EDGE_MM} mm.`,
    );
  const { field, ...numbers } = measureSurface(straight.crop);
  return {
    ok: true,
    crop: straight.crop,
    field,
    metrics: {
      pxPerMm: round2(pxPerMm),
      ...numbers,
      clippedPct: round2(straight.clippedPct),
      ...(edgeMm !== undefined && { edgeWidthMm: round2(edgeMm) }),
    },
  };
}

/** Which of two surfaces is rougher, and by how much. */
export function compareRelief(a: number, b: number) {
  const one = Math.max(a, RELIEF_FLOOR_PCT),
    two = Math.max(b, RELIEF_FLOOR_PCT);
  const ratio = Math.max(one, two) / Math.min(one, two);
  const clear = ratio >= CLEAR_RATIO;
  return { ratio, clear, rougher: clear ? (one > two ? ('a' as const) : ('b' as const)) : null };
}

/* Release filament left on the part */

export type ResidueResult = {
  /** Null when color cannot tell the two filaments apart. `reason` says why. */
  metrics: PeelResidueMetrics | null;
  reason: 'neutral' | 'similar' | null;
  /** 1 where release filament was found, one byte per pixel of the crop. */
  mask: Uint8Array;
};

const MIN_CHROMA = 10;
const HUE_WINDOW = 30;
const MIN_DELTA_E = 10;
const MIN_SPECK_MM2 = 0.05;

const middle = (values: Float32Array) => values.slice().sort()[values.length >> 1];

/**
 * Finds specks in the color of the release filament. A pixel counts when it has the same hue, enough
 * color, and a clear difference from the part around it. Pixels on the rim of a speck count for the
 * share they are covered, so a small speck is not measured a whole pixel too wide.
 */
export function findResidue(crop: RgbaImage, releaseHex: string): ResidueResult {
  const { width: w, height: h, data } = crop;
  const scale = w / RECESS_MM.width;
  const mask = new Uint8Array(w * h);
  const release = hexToLab(releaseHex);
  if (!release || chroma(release) < 12) return { metrics: null, reason: 'neutral', mask };
  const releaseHue = hue(release[1], release[2]);

  const L = new Float32Array(w * h),
    A = new Float32Array(w * h),
    B = new Float32Array(w * h);
  for (let i = 0; i < L.length; i++) {
    const lab = linearToLab(LINEAR[data[i * 4]], LINEAR[data[i * 4 + 1]], LINEAR[data[i * 4 + 2]]);
    L[i] = lab[0];
    A[i] = lab[1];
    B[i] = lab[2];
  }
  const part: Lab = [middle(L), middle(A), middle(B)];
  if (chroma(part) >= 12 && hueGap(hue(part[1], part[2]), releaseHue) < HUE_WINDOW + 5)
    return { metrics: null, reason: 'similar', mask };

  const enough = Math.max(MIN_CHROMA, 0.35 * chroma(release));
  const inset = Math.max(1, Math.round(0.5 * scale));
  for (let j = inset; j < h - inset; j++)
    for (let i = inset; i < w - inset; i++) {
      const at = j * w + i;
      if (Math.hypot(A[at], B[at]) < enough) continue;
      if (hueGap(hue(A[at], B[at]), releaseHue) > HUE_WINDOW) continue;
      if (deltaE00([L[at], A[at], B[at]], part) >= MIN_DELTA_E) mask[at] = 1;
    }

  const seen = new Uint8Array(w * h);
  let specks = 0,
    total = 0,
    largest = 0;
  for (let start = 0; start < mask.length; start++) {
    if (!mask[start] || seen[start]) continue;
    // The speck and the ring of pixels around it. Masked pixels never touch the picture's border.
    const speck = [start],
      ring: number[] = [];
    seen[start] = 1;
    for (let n = 0; n < speck.length; n++)
      for (const next of [-w - 1, -w, -w + 1, -1, 1, w - 1, w, w + 1]) {
        const at = speck[n] + next;
        if (seen[at]) continue;
        seen[at] = 1;
        (mask[at] ? speck : ring).push(at);
      }
    // The quarter with the most color shows what a fully covered pixel looks like here.
    const strongest = speck
      .slice()
      .sort((p, q) => Math.hypot(A[q], B[q]) - Math.hypot(A[p], B[p]))
      .slice(0, Math.max(1, speck.length >> 2));
    const da = strongest.reduce((sum, at) => sum + A[at], 0) / strongest.length - part[1],
      db = strongest.reduce((sum, at) => sum + B[at], 0) / strongest.length - part[2];
    let covered = 0;
    for (const at of [...speck, ...ring]) {
      const share = ((A[at] - part[1]) * da + (B[at] - part[2]) * db) / (da * da + db * db);
      if (share > 0.1) covered += Math.min(1, share);
    }
    const area = covered / (scale * scale);
    if (area < MIN_SPECK_MM2) {
      for (const at of speck) mask[at] = 0;
      continue;
    }
    specks++;
    total += area;
    largest = Math.max(largest, area);
  }
  return {
    metrics: {
      releaseHex: releaseHex.trim().toUpperCase(),
      specks,
      areaMm2: round2(total),
      largestMm2: round2(largest),
    },
    reason: null,
    mask,
  };
}
