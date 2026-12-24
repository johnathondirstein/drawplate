import { HEAD_COLORS } from '../lib/basics';
import type { GcodePreviewPayload } from '../lib/drawplate';
import { bead, between, Box, bytes, light, RUN_BYTES, sheet, Solid, toHex, type Item, type Vec } from './gl';
import type { View } from './ToolpathViewport';

/**
 * Segment stride 7 from the engine: x0, y0, x1, y1, head, flow ratio, flag.
 * Flow ratio is speed over what the filament can melt, so 1 is the safe cap.
 * Flag 1 is a travel move and flag 2 is a move the engine marked as a problem.
 */
export type PathData = Pick<GcodePreviewPayload, 'meta' | 'segments'>;
export type Coloring = 'Filament' | 'Workload' | 'Problems';

export const isTravel = (a: Float32Array, i: number) => a[i + 6] === 1;
export const isProblem = (a: Float32Array, i: number) => a[i + 6] === 2 || a[i + 5] > 1;

const TONES = {
  light: {
    quiet: '#B4BFD0',
    easy: '#B8DDD7',
    hard: '#0F766E',
    ink: '#0B1220',
    edge: '#FFFFFF',
    fault: '#C8242F',
    safe: '#16A34A',
  },
  dark: {
    quiet: '#56637A',
    easy: '#1F4E4A',
    hard: '#2DD4BF',
    ink: '#EEF3FB',
    edge: '#0E131D',
    fault: '#FF6B63',
    safe: '#3DDC84',
  },
};
export const tones = (dark: boolean) => (dark ? TONES.dark : TONES.light);

/**
 * A filament color as drawn in the dark chamber. Near-black plastic is raised to a steel gray with
 * the same hue, or its edges would sink into the plate. Every other color is left alone.
 */
export function legible(color: string, dark: boolean): string {
  if (!dark) return color;
  const [r, g, b] = bytes(color).map((c) => c / 255);
  const high = Math.max(r, g, b),
    low = Math.min(r, g, b),
    span = high - low,
    now = (high + low) / 2;
  if (now >= 0.34) return color;
  // The same hue and strength of color, at a lightness of 0.34.
  const strength = span ? (span / (now > 0.5 ? 2 - high - low : high + low)) * 0.34 : 0;
  return toHex([r, g, b].map((c) => (0.34 + (span ? ((c - now) / span) * 2 * strength : 0)) * 255));
}
const DARK_HEADS = HEAD_COLORS.map((color) => legible(color, true));

const STEPS = 16;
function shades(dark: boolean) {
  const { easy, hard } = tones(dark);
  return Array.from({ length: STEPS + 1 }, (_, n) => between(easy, hard, n / STEPS));
}
const ramp = { light: shades(false), dark: shades(true) };

/**
 * Color of one move. A move the engine flagged is red in every mode. Workload shades
 * the real flow ratio from quiet to strong teal as it nears the safe limit.
 */
export function paint(a: Float32Array, i: number, mode: Coloring, dark: boolean): string {
  const { quiet, fault } = tones(dark);
  if (isProblem(a, i)) return fault;
  if (mode === 'Filament') return (dark ? DARK_HEADS : HEAD_COLORS)[a[i + 4]] ?? quiet;
  if (mode === 'Problems') return quiet;
  const step = Math.round(Math.max(0, Math.min(1, a[i + 5])) * STEPS);
  return (dark ? ramp.dark : ramp.light)[step];
}

export function width(data: PathData, i: number) {
  const a = data.segments,
    nozzle = data.meta.report.headNozzleMm[a[i + 4]] ?? 0.6;
  return (nozzle + 0.15) * (0.95 + 0.1 * Math.min(1, a[i + 5]));
}

/** Where the nozzle is on the layer being looked at, if one should show. `since` is when it started. */
export function nozzleSpot(v: View, since: number): Vec | undefined {
  if (!v.data || v.focus || !(v.playing || v.scrubbed)) return undefined;
  const { segments: a, meta } = v.data,
    from = meta.layerSegmentOffsets[v.layer - 1] ?? 0,
    to = meta.layerSegmentOffsets[v.layer] ?? 0;
  if (to <= from) return undefined;
  const done = v.playing ? Math.min(1, ((performance.now() - since) * v.playSpeed) / 1000) : 1;
  const t = from + (to - from) * done,
    s = Math.min(to - 1, Math.floor(t)),
    i = s * 7,
    k = t - s;
  return [a[i] + (a[i + 2] - a[i]) * k, meta.layerZMm[v.layer - 1] ?? 0, -(a[i + 1] + (a[i + 3] - a[i + 1]) * k)];
}

/**
 * Printed moves as round beads. The graphics card keeps the whole stack and stretches one small shape
 * along every move, so showing a single layer only changes where it starts to read.
 */
export function beads(
  data: PathData,
  color: (i: number) => string,
  pick: (i: number) => boolean = () => true,
  swell = 1,
  glow?: string,
) {
  const { segments: a, meta } = data;
  const wanted = (i: number) => !isTravel(a, i) && pick(i);
  const offsets = [0];
  let count = 0;
  for (let l = 0; l < meta.layerZMm.length; l++) {
    for (let i = meta.layerSegmentOffsets[l] * 7; i < meta.layerSegmentOffsets[l + 1] * 7; i += 7)
      if (wanted(i)) count++;
    offsets.push(count);
  }
  const runs = new ArrayBuffer(count * RUN_BYTES),
    numbers = new Float32Array(runs),
    colors = new Uint8Array(runs);
  /** A print has a handful of colors and up to 180,000 moves, so each color is read once. */
  const known = new Map<string, readonly number[]>();
  const casts = new Box();
  let n = 0;
  meta.layerZMm.forEach((z, l) => {
    for (let i = meta.layerSegmentOffsets[l] * 7; i < meta.layerSegmentOffsets[l + 1] * 7; i += 7) {
      if (!wanted(i)) continue;
      const w = width(data, i) * swell,
        tint = color(i);
      let rgb = known.get(tint);
      if (!rgb) known.set(tint, (rgb = [...bytes(tint), 255]));
      numbers.set([a[i], a[i + 1], a[i + 2], a[i + 3], z, w], (n * RUN_BYTES) / 4);
      colors.set(rgb, n * RUN_BYTES + 24);
      casts.add(a[i], z, -a[i + 1]).add(a[i + 2], z, -a[i + 3]);
      n++;
    }
  });
  const range = { first: 0, count };
  const item: Item = {
    kind: 'bead',
    shape: { ...bead(count < 40000), runs },
    closed: true,
    casts,
    range,
    u: { uBase: [1, 1, 1], uSkin: [0.5, 0], uTall: 0.18 * swell, uGlow: glow ? light(glow, 0.4) : [0, 0, 0] },
  };
  return {
    item,
    range(layer: number, all: boolean) {
      range.first = all ? 0 : (offsets[layer - 1] ?? 0);
      range.count = (offsets[layer] ?? 0) - range.first;
    },
  };
}

/** Both batches of one print. Flagged moves are thicker and glow so they read at plate scale. */
export function printedBeads(data: PathData, mode: Coloring, dark: boolean) {
  const a = data.segments;
  const color = (i: number) => paint(a, i, mode, dark);
  return [
    beads(data, color, (i) => !isProblem(a, i)),
    beads(data, color, (i) => isProblem(a, i), 1.8, tones(dark).fault),
  ];
}

/** A red pin with a light edge and a soft halo. It always draws on top. */
export function faultPin(dark: boolean) {
  const { fault, edge } = tones(dark);
  /** Where the tip touches, and how large the pin is. Every part of it reads the same four numbers. */
  const at = [0, 0, 0, 1];
  const circle = (r: number, x: number, y: number, from: number, to: number) =>
    Array.from({ length: 17 }, (_, i) => {
      const a = from + ((to - from) * i) / 16;
      return [Math.max(0, x + r * Math.cos(a)), y + r * Math.sin(a)] as const;
    });
  const part = (tint: string, order: number, swell: number): Item => ({
    kind: 'flat',
    coat: 'over',
    order,
    u: { uAt: at, uBase: light(tint) },
    shape: new Solid()
      .lathe(circle(0.55 + swell, 6, 0.5, -Math.PI, Math.PI), 48)
      .lathe([[0.4 + swell, 1], [0.4 + swell, 17]], 12)
      .lathe(circle(2.4 + swell * 1.5, 0, 18, -Math.PI / 2, Math.PI / 2), 24)
      .shape(),
  });
  const items: Item[] = [
    {
      kind: 'flat',
      coat: 'over',
      order: 2,
      shape: sheet(-15, -15, 15, 15, 0.4),
      u: { uAt: at, uBase: light(fault), uAlpha: 0.6, uFade: 15 },
    },
    part(edge, 3, 0.4),
    part(fault, 4, 0),
  ];
  return { items, at };
}
