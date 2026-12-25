import { useEffect, useRef } from 'react';
import {
  BED_MM,
  SCAR_BED,
  SCAR_MODEL,
  type GcodePreviewPayload,
  type ProjectMesh,
  type ViolationMarker,
} from '../lib/drawplate';
import { HEAD_COLORS } from '../lib/basics';
import { onFirstPlate } from '../lib/bedTopography';
import { Box, bytes, creases, facets, light, sheet, Solid, type Camera, type Item, type Vec } from './gl';
import { sketch } from './sketch';
import { orbit, point, ruling, studio, type CameraPreset } from './studio';
import { isOutside, type Area, type Spot, type Tower } from './studio/plateSpot';
import {
  beads,
  faultPin,
  isProblem,
  isTravel,
  legible,
  nozzleSpot,
  paint,
  tones,
  type Coloring,
  type PathData,
} from './toolpath';
import './studio/spot.css';

export type { Coloring } from './toolpath';
export type View = {
  data?: GcodePreviewPayload;
  layer: number;
  all: boolean;
  color: Coloring;
  marker?: ViolationMarker;
  focus?: ViolationMarker;
  preset: CameraPreset;
  playing: boolean;
  playSpeed: number;
  scrubbed: boolean;
};

const IN_3D =
  ' in 3D on the U1 plate. Drag to turn it. Hold Ctrl and scroll, or pinch a trackpad, to zoom.';

/** Size of the pin when the whole print is in view. At size 1 its tip is about 21 mm up. */
const PIN = 1.5,
  PIN_TIP = 21;

/** Around everything that is printed. Travel moves do not count. */
function printedBounds({ segments: a, meta }: PathData) {
  const bounds = new Box();
  meta.layerZMm.forEach((z, l) => {
    for (let i = meta.layerSegmentOffsets[l] * 7; i < meta.layerSegmentOffsets[l + 1] * 7; i += 7)
      if (!isTravel(a, i)) bounds.add(a[i], z, -a[i + 1]).add(a[i + 2], z, -a[i + 3]);
  });
  return bounds;
}

/** How long a change takes to cross the plate, and how high a moved tower is lifted on its way. */
const CHANGE_MS = 1100,
  LIFT_MM = 16;
/** Pictures that take this long, three times in a row, mean the machine cannot keep up. */
const SLOW_MS = 140;
const ease = (t: number) => (t < 0.5 ? 4 * t ** 3 : 1 - (2 - 2 * t) ** 3 / 2);
const still = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;
const mix = (a: Vec, b: Vec, t: number): Vec => [0, 1, 2].map((i) => a[i] + (b[i] - a[i]) * t) as unknown as Vec;

/** The copy that was on the plate just before. Only one with the same moves in the same places can turn into this one. */
type Before = { data: PathData; tower?: Tower };
const sameMoves = (a: PathData, b: PathData) =>
  a !== b &&
  a.segments.length === b.segments.length &&
  a.meta.layerSegmentOffsets.length === b.meta.layerSegmentOffsets.length &&
  a.meta.layerSegmentOffsets.every((n, l) => n === b.meta.layerSegmentOffsets[l]);

/**
 * The printed moves, in batches that each change as one. What is wrong is red: a move the engine marked,
 * and the part of a prime tower that stands outside the probed box. With a copy from just before, the
 * moves that differ start where and how they were there.
 */
function printed(data: PathData, mode: Coloring, dark: boolean, tower?: Tower, before?: Before) {
  const a = data.segments;
  const old = before?.data.segments;
  const color = (i: number) => paint(a, i, mode, dark);
  const hot = (s: Float32Array, i: number, t?: Tower) => isProblem(s, i) || (!!t && isOutside(s, i, t));
  let shift: readonly [number, number] = [0, 0];
  const NONE = 255;
  /** One number a move: its head, whether it moved, and whether it was red and is red. Most have none. */
  const kinds = new Uint8Array(a.length / 7).fill(NONE);
  const seen = new Set<number>();
  for (let i = 0; i < a.length; i += 7) {
    if (isTravel(a, i)) continue;
    const [dx, dy] = old ? [old[i] - a[i], old[i + 1] - a[i + 1]] : [0, 0];
    const moved = Math.abs(dx) + Math.abs(dy) > 0.05;
    if (moved && !shift[0] && !shift[1]) shift = [dx, dy];
    const now = hot(a, i, tower),
      was = old ? hot(old, i, before.tower) : now;
    if (!moved && !now && !was) continue;
    const kind = a[i + 4] * 16 + (isProblem(a, i) ? 8 : 0) + (moved ? 4 : 0) + (was ? 2 : 0) + (now ? 1 : 0);
    kinds[i / 7] = kind;
    seen.add(kind);
  }
  const { fault } = tones(dark);
  const [danger, glow, off]: Vec[] = [light(fault), light(fault, 0.4), [0, 0, 0]];
  const batches = [beads(data, color, (i) => kinds[i / 7] === NONE)];
  const changes: ((t: number) => void)[] = [];
  for (const kind of [...seen].sort((x, y) => x - y)) {
    const [moved, was, now] = [kind & 4, kind & 2, kind & 1];
    const batch = beads(data, () => '#FFFFFF', (i) => kinds[i / 7] === kind, kind & 8 ? 1.8 : 1);
    batches.push(batch);
    const u = batch.item.u;
    const own = light(legible(HEAD_COLORS[kind >> 4] ?? tones(dark).quiet, dark));
    const put = (t: number) => {
      const s = ease(t);
      u.uBase = mix(was ? danger : own, now ? danger : own, s);
      u.uGlow = mix(was ? glow : off, now ? glow : off, s);
      if (moved) u.uAt = [shift[0] * (1 - s), LIFT_MM * Math.sin(Math.PI * t), -shift[1] * (1 - s), 1];
    };
    put(old ? 0 : 1);
    if (old) changes.push(put);
  }
  let start = 0,
    last = 0,
    slow = 0;
  return {
    batches,
    /** Takes the change one picture further. False once it is over. */
    change() {
      if (!changes.length) return false;
      const time = performance.now();
      start ||= time;
      slow = last && time - last > SLOW_MS ? slow + 1 : 0;
      last = time;
      const t = slow > 2 ? 1 : Math.min(1, (time - start) / CHANGE_MS);
      for (const put of changes) put(t);
      if (t === 1) changes.length = 0;
      return true;
    },
  };
}

function buildModel(data: PathData, mode: Coloring, dark: boolean, tower?: Tower, before?: Before) {
  const { segments: a, meta } = data;
  const { batches, change } = printed(data, mode, dark, tower, mode === 'Filament' ? before : undefined);

  const travel: number[] = [],
    offsets = [0];
  meta.layerZMm.forEach((z, l) => {
    for (let i = meta.layerSegmentOffsets[l] * 7; i < meta.layerSegmentOffsets[l + 1] * 7; i += 7)
      if (isTravel(a, i)) travel.push(a[i], z, -a[i + 1], a[i + 2], z, -a[i + 3]);
    offsets.push(travel.length / 3);
  });
  const guides: Item = {
    kind: 'flat',
    coat: 'glass',
    shape: { at: new Float32Array(travel), lines: true },
    range: { first: 0, count: 0 },
    u: { uBase: light(tones(dark).ink), uAlpha: 0 },
  };

  const spot = [0, 0, 0, 1];
  const nozzle: Item = {
    kind: 'lit',
    coat: 'glass',
    order: 1.5,
    closed: true,
    shape: new Solid()
      .lathe([[0, 0.2], [0.35, 0.2], [2.6, 4.2]], 24)
      .lathe([[2.6, 4.2], [3.3, 4.2], [3.3, 6.2], [2, 6.2]], 6)
      .lathe([[2, 6.2], [2, 8.2], [0, 8.2]], 24)
      .shape(),
    u: { uAt: spot, uBase: light('#98A4B8'), uSkin: [0.32, 0.5], uAlpha: 0.88 },
  };
  const pin = faultPin(dark);

  return {
    items: [...batches.map((b) => b.item), guides, nozzle, ...pin.items],
    update(v: View, since: number, shade: () => void) {
      const { layer, all, marker: m } = v;
      for (const batch of batches) batch.range(layer, all);
      // Travel moves of a whole print stack up into a gray smudge, so they only show for a single layer.
      const first = offsets[layer - 1] ?? 0;
      guides.range = { first, count: all ? 0 : (offsets[layer] ?? 0) - first };
      guides.u.uAlpha = 0.2;
      for (const item of pin.items) item.hidden = !m;
      // A pin sized for the whole plate would swallow the view up close.
      if (m) pin.at.splice(0, 4, ...point(m.xMm, m.yMm, m.zMm), v.focus ? 0.7 : PIN);
      return () => {
        const now = nozzleSpot(v, since);
        nozzle.hidden = !now;
        if (now) spot.splice(0, 3, ...now);
        const changing = change();
        if (changing) shade();
        return changing || v.playing;
      };
    },
  };
}

/** The plate from below, in the grey it has from above. */
const BRONZE = '#7A8591';

/**
 * The bronze plate as if it were glass, for looking up through it at a model. It is mixed in before
 * anything else is drawn, so the part and its painted overhangs stand in front at full color.
 */
function bronzeGlass(dark: boolean): Item[] {
  const glass = (order: number, shape: Item['shape'], uAlpha: number): Item => ({
    kind: 'flat', coat: 'glass', order, shape, u: { uBase: light(BRONZE), uAlpha },
  });
  const marks = Array.from({ length: BED_MM / 10 + 1 }, (_, i) => i * 10);
  return [
    glass(-2, sheet(0, -BED_MM, BED_MM, 0, 0), dark ? 0.32 : 0.4),
    glass(-1, ruling(marks), 0.56),
  ];
}

/** Lifts the model off the plate a hair, so its underside never flickers against the bench. */
const LIFT = 0.2;

/**
 * How to color the overhangs: the class 1 color, and whether class 2 shows through the part. With
 * `over` set, the class 1 color is laid down across that older color, from left to right.
 */
export type ScarPaint = { bed: string; through: boolean; over?: string };

/** How long the release layer takes to cross the part, in milliseconds. */
const SWEEP = 600;

/**
 * One overhang class, painted flat on top of the model so it reads the same in any light. From
 * below, the model-landing class is often hidden behind a lower deck, so it can show through.
 */
const scarLayer = (xyz: number[], color: string, through: boolean): Item => ({
  kind: 'flat',
  coat: through ? 'over' : 'solid',
  order: through ? 2 : 0.5,
  lift: 2,
  shape: { at: new Float32Array(xyz) },
  u: { uAt: [0, LIFT, 0, 1], uBase: light(color), uAlpha: through ? 0.82 : 1 },
});

/** Nothing is cut away. */
const WHOLE = [0, 0, 0, 1];

/**
 * The converted project as real triangles, one color per head. Only triangles on the first
 * plate are drawn. When cut, the inside is filled and hatched at the height of the cut, the way a
 * drawing shows a section, so it looks solid instead of hollow.
 */
function buildProject(
  { positions: p, heads, colors, scarClasses }: ProjectMesh,
  dark: boolean,
  scar?: ScarPaint,
  /** Seen from below, where a true charcoal would sink into its own shade in either theme. */
  below = false,
) {
  const kept: number[] = [];
  for (let t = 0; t < heads.length; t++) {
    if (onFirstPlate(p, t * 9)) kept.push(t);
  }
  const xyz = new Float32Array(kept.length * 9),
    tint = new Uint8Array(kept.length * 12);
  const skin = colors.map((c) => [...bytes(legible(c, dark || below)), 255]);
  const bounds = new Box();
  kept.forEach((t, n) => {
    for (let v = 0; v < 3; v++) {
      const from = t * 9 + v * 3,
        to = n * 9 + v * 3;
      xyz[to] = p[from];
      xyz[to + 1] = p[from + 2];
      xyz[to + 2] = -p[from + 1];
      bounds.add(xyz[to], xyz[to + 1], xyz[to + 2]);
      tint.set(skin[heads[t]], n * 12 + v * 4);
    }
  });
  const place = [0, LIFT, 0, 1];
  const body: Item = {
    kind: 'lit',
    shape: { at: xyz, turn: facets(xyz), tint },
    casts: bounds,
    u: { uAt: place, uBase: [1, 1, 1], uSkin: [0.55, 0], uCore: light(dark ? '#B4B7B0' : '#9A9C96') },
  };
  const items = [body];
  // One edge crosses the part along X. The new color shows behind it and the old one ahead of it.
  let sweep: { fresh: Item; old: Item; start: number } | undefined;
  /** Leaves only the new color, whole. */
  function settle() {
    if (!sweep) return;
    sweep.fresh.u.uCut = WHOLE;
    sweep.old.hidden = true;
    sweep = undefined;
  }
  function wipe(x: number) {
    if (!sweep) return;
    sweep.fresh.u.uCut = [-1, 0, 0, x];
    sweep.old.u.uCut = [1, 0, 0, -x];
  }
  if (scar && scarClasses) {
    const classes: number[][] = [[], []];
    kept.forEach((t, n) => {
      // Classes are listed per triangle of the whole mesh, so they are read by `t`.
      const list = classes[scarClasses[t] - 1];
      if (list) for (let i = 0; i < 9; i++) list.push(xyz[n * 9 + i]);
    });
    classes.forEach((list, i) => {
      if (!list.length) return;
      const layer = scarLayer(list, i ? SCAR_MODEL : scar.bed, !!i && scar.through);
      items.push(layer);
      if (i || !scar.over) return;
      const old = scarLayer(list, scar.over, false);
      items.push(old);
      sweep = { fresh: layer, old, start: 0 };
      wipe(bounds.min.x);
    });
  }
  // Fine edges make shapes legible. Very dense meshes read as solid ink, so they skip them.
  if (kept.length < 30000)
    items.push({
      kind: 'flat',
      coat: 'glass',
      onSkin: true,
      shape: { at: creases(xyz), lines: true },
      // A third of a millimeter nearer than the surface they run along, so they are never broken up.
      u: { uAt: place, uNear: 3e-4, uBase: light(tones(dark).ink), uAlpha: dark ? 0.44 : 0.26 },
    });
  return {
    items,
    bounds,
    /** Moves the edge of the release layer. False once it has crossed the part. */
    animate() {
      if (!sweep) return false;
      const now = performance.now();
      sweep.start ||= now;
      const t = Math.min(1, (now - sweep.start) / SWEEP);
      if (t === 1) {
        settle();
        return false;
      }
      wipe(bounds.min.x + (bounds.max.x - bounds.min.x) * (1 - (1 - t) ** 3));
      return true;
    },
    cut(height?: number) {
      const cutting = height != null;
      // A cut part shows its answer at once.
      if (cutting) settle();
      body.kind = cutting ? 'cut' : 'lit';
      for (const item of items)
        if (item !== sweep?.fresh && item !== sweep?.old)
          item.u.uCut = cutting ? [0, -1, 0, height + LIFT] : WHOLE;
    },
  };
}

/** A box on the plate, as flat dashes that keep their size in mm. */
function dashedBox([left, front, right, back]: Area, dark: boolean): Item {
  const s = new Solid(),
    w = 0.6;
  const dash = (x0: number, y0: number, x1: number, y1: number) =>
    s.quad([point(x0, y0, 0.12), point(x1, y0, 0.12), point(x1, y1, 0.12), point(x0, y1, 0.12)], [[0, 1, 0]]);
  for (let x = left; x < right; x += 6)
    for (const y of [front, back]) dash(x, y - w, Math.min(right, x + 3.6), y + w);
  for (let y = front; y < back; y += 6)
    for (const x of [left, right]) dash(x - w, y, x + w, Math.min(back, y + 3.6));
  return { kind: 'flat', shape: s.shape(), order: 0.4, lift: 1, u: { uBase: light(dark ? '#F1F4F7' : '#12161B') } };
}

/** The least height of the words over the spot they name, and over the edge of the plate behind it, in pixels. */
const STEM = 60,
  CLEAR = 16;

/** A picture laid flat on the plate, such as the bed mesh heights, and the mm it covers. */
export type PlateOverlay = {
  image: HTMLCanvasElement;
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
};

/** The overlay just above the plate and under the first layer. */
const buildOverlay = ({ image, minX, minY, maxX, maxY }: PlateOverlay): Item => ({
  kind: 'flat',
  coat: 'glass',
  order: 0.6,
  map: image,
  shape: sheet(minX, -maxY, maxX, -minY, 0.15),
  u: { uBase: [1, 1, 1], uMapBox: [minX, -maxY, maxX - minX, maxY - minY] },
});

/** What the drawing without 3D has to show. It has no stage that would remember it. */
type Shown = Parameters<typeof sketch>[2];

/** The plate without 3D. It takes the same calls, and there is no stage to put things on. */
function flatStudio(canvas: HTMLCanvasElement, shown: { current: Shown }) {
  const view = orbit(canvas, 3, (camera) => sketch(canvas, camera, shown.current));
  return Object.assign(view, {
    add: (_: Item[]) => () => {},
    updateShadows: () => view.invalidate(true),
  });
}

/**
 * One U1 plate for the whole studio. It stays mounted while files change: G-code arrives
 * through `view`, a converted project arrives through `mesh`.
 */
export default function ToolpathViewport({
  view: v,
  mesh,
  subject,
  plate,
  cut,
  flat,
  onLost,
  reset,
  slate,
  projectPreset,
  scarColor,
  bronze = false,
  overlay,
  away = false,
  box,
  tower,
  spot,
}: {
  view: View;
  /** The same file is being read again. The canvas is out of sight but keeps its 3D and its camera. */
  away?: boolean;
  /** Dashed on the plate: the area the U1 probes, or the one a print has to stay inside. */
  box?: Area;
  /** The prime tower as it stands in this copy, when part of it is not on probed ground. */
  tower?: Tower;
  /** The one reading that is pinned to the plate. It takes the place of the red pin. */
  spot?: Spot;
  /** Shown flat on the plate. It is left out when the plate is seen from below. */
  overlay?: PlateOverlay;
  mesh?: ProjectMesh;
  /** The file being shown. Every setting makes a new mesh or new moves, but it is still the same file. */
  subject?: unknown;
  /** Which plate of that file, when it holds several. */
  plate?: string;
  /** Camera for a project. Sliced prints use the one in `view`. */
  projectPreset?: CameraPreset;
  /** Set to paint the overhangs, in this color where support starts on the bed. */
  scarColor?: string;
  /** Tints the plate under a model that is seen from below. */
  bronze?: boolean;
  /** Height in mm to cut the project at. Leave it out to show the project whole. */
  cut?: number;
  /** Drawn on a 2D canvas, for a browser without 3D. */
  flat: boolean;
  onLost: () => void;
  reset: number;
  slate: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null),
    rig = useRef<ReturnType<typeof studio> | null>(null),
    path = useRef<{ bounds: Box; model?: ReturnType<typeof buildModel> } | null>(null),
    project = useRef<ReturnType<typeof buildProject> | null>(null);
  const shown = useRef<Shown>({ view: v, dark: slate, overlay, since: 0 });
  useEffect(() => {
    const el = canvas.current!;
    try {
      rig.current = flat ? flatStudio(el, shown) : studio(el, onLost, slate, { grip: false, scale: false });
    } catch {
      onLost();
    }
    return () => {
      rig.current?.stop();
      rig.current = null;
    };
  }, [flat, slate, onLost]);
  /** Puts things on the plate, and returns what takes them off again. */
  function put(items: Item[]) {
    const r = rig.current;
    if (!r) return undefined;
    const off = r.add(items);
    r.updateShadows();
    return () => {
      // A plate that was taken down took everything with it.
      if (rig.current !== r) return;
      off();
      r.updateShadows();
    };
  }
  useEffect(() => (bronze ? put(bronzeGlass(slate)) : undefined), [bronze, flat, slate, onLost]);
  const below = projectPreset === 'underside';
  const hidden = below && !!mesh;
  useEffect(
    () => (overlay && !hidden ? put([buildOverlay(overlay)]) : undefined),
    [overlay, hidden, flat, slate, onLost],
  );
  const line = box?.join();
  useEffect(
    () => (box && !hidden && !flat ? put([dashedBox(box, slate)]) : undefined),
    [line, hidden, flat, slate, onLost],
  );
  /** The copy that was on the plate last, with the file it belongs to. */
  const showed = useRef<Before & { subject: unknown }>(undefined);
  useEffect(() => {
    const r = rig.current;
    if (!r || !v.data?.meta.layerZMm.length) return;
    const last = showed.current;
    showed.current = { data: v.data, tower, subject };
    const before = last && last.subject === subject && sameMoves(last.data, v.data) && !still() ? last : undefined;
    const model = flat ? undefined : buildModel(v.data, v.color, slate, tower, before);
    path.current = { bounds: printedBounds(v.data), model };
    const off = put(model?.items ?? []);
    return () => {
      path.current = null;
      r.animate = undefined;
      off?.();
    };
  }, [v.data, v.color, slate, flat, tower]);
  /** What was last painted on the overhangs, so a release layer can be laid over the red. */
  const painted = useRef<{ subject: unknown; color?: string }>(undefined);
  useEffect(() => {
    const r = rig.current;
    if (!r || !mesh) return;
    const last = painted.current;
    painted.current = { subject, color: scarColor };
    const lays =
      last?.subject === subject &&
      last?.color === SCAR_BED &&
      scarColor !== SCAR_BED &&
      cut == null &&
      !window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const model = buildProject(
      mesh,
      slate,
      scarColor ? { bed: scarColor, through: below, over: lays ? SCAR_BED : undefined } : undefined,
      below,
    );
    project.current = model;
    const off = put(model.items);
    r.animate = model.animate;
    return () => {
      project.current = null;
      r.animate = undefined;
      off?.();
    };
  }, [mesh, slate, flat, scarColor, below]);
  useEffect(() => {
    project.current?.cut(cut);
    rig.current?.updateShadows();
  }, [mesh, cut, slate, flat, scarColor, below]);
  useEffect(() => {
    const r = rig.current;
    if (!r) return;
    const since = performance.now();
    shown.current = { view: v, dark: slate, overlay, since };
    r.animate = flat
      ? () => v.playing
      : (path.current?.model?.update(v, since, r.updateShadows) ?? project.current?.animate);
    r.updateShadows();
  }, [v, overlay, flat, slate, tower]);
  /** What the camera was last set up for, and how large that model was. */
  const framed = useRef<{ key: unknown[]; size: number }>(undefined);
  useEffect(() => {
    const r = rig.current,
      m = v.focus;
    if (!r) return;
    // The same model is being converted again. The camera waits for it rather than leaving.
    if (!mesh && !v.data && subject && framed.current?.key[1] === subject) return;
    // A new setting draws the same file again, and the angle the visitor chose holds. Only a real
    // change of size, such as inches to millimeters, needs a new picture.
    const drawn = project.current?.bounds ?? path.current?.bounds,
      key = [r, subject, plate, !!mesh, projectPreset, reset, v.preset, m],
      size = !drawn || drawn.isEmpty() ? 0 : Math.hypot(...drawn.size()),
      last = framed.current;
    if (last && key.every((k, i) => k === last.key[i]) && Math.abs(size - last.size) <= size * 0.05)
      return;
    framed.current = { key, size };
    const printed = path.current?.bounds;
    if (project.current)
      r[projectPreset === 'underside' ? 'frameModel' : 'frameOnPlate'](project.current.bounds);
    else if (printed && !printed.isEmpty()) {
      const box = printed.clone();
      // The pin stands taller than a flat print, so it gets its own room.
      if (v.marker) box.add(...point(v.marker.xMm, v.marker.yMm, v.marker.zMm + PIN * PIN_TIP));
      // Always the whole plate. Cropped to a small print, its cut edges look like a drawing fault.
      r.framePlate(box.max.y);
    } else r.framePlate(0);
    r.setCameraPreset(
      (mesh && projectPreset) || v.preset,
      m ? point(m.xMm, m.yMm, m.zMm) : undefined,
    );
    r.updateShadows();
  }, [v.data, v.preset, v.focus, mesh, subject, plate, projectPreset, flat, reset, slate]);
  const tag = useRef<SVGGElement>(null),
    words = useRef<SVGGElement>(null),
    stem = useRef<SVGPathElement>(null),
    reading = useRef<SVGTextElement>(null),
    note = useRef<SVGTextElement>(null);
  /** Where the tag and its number are now. Both ease from the last copy to this one. */
  const told = useRef<{ spot: Spot; subject: unknown }>(undefined);
  const spotKey = JSON.stringify(spot);
  useEffect(() => {
    const r = rig.current,
      el = canvas.current;
    if (!r || !el || flat) return;
    if (!spot) {
      told.current = undefined;
      r.seen = undefined;
      return;
    }
    const last = told.current?.subject === subject ? told.current?.spot : undefined;
    told.current = { spot, subject };
    const from = last && last.unit === spot.unit && !still() ? last : spot;
    const start = performance.now();
    let written = '';
    let settled: boolean | undefined;
    let rafId = 0;
    r.seen = ({ view: m }: Camera) => {
      const s = from === spot ? 1 : ease(Math.min(1, (performance.now() - start) / CHANGE_MS));
      const lift = LIFT_MM * Math.sin(Math.PI * s) * (Math.hypot(from.at[0] - spot.at[0], from.at[1] - spot.at[1]) > 1 ? 1 : 0);
      const at = [0, 1, 2].map((i) => from.at[i] + (spot.at[i] - from.at[i]) * s);
      const onScreen = (mmX: number, mmY: number, up: number): [number, number] | null => {
        const [x, y, z] = point(mmX, mmY, up);
        const w = m[3] * x + m[7] * y + m[11] * z + m[15];
        if (w <= 1e-3) return null;
        return [
          ((m[0] * x + m[4] * y + m[8] * z + m[12]) / w + 1) * (el.clientWidth / 2),
          (1 - (m[1] * x + m[5] * y + m[9] * z + m[13]) / w) * (el.clientHeight / 2),
        ];
      };
      const targetScreen = onScreen(at[0], at[1], at[2] + lift);
      if (!targetScreen) {
        tag.current?.setAttribute('visibility', 'hidden');
        if (s < 1) rafId = requestAnimationFrame(() => r.invalidate());
        return;
      }
      tag.current?.setAttribute('visibility', 'visible');
      const [px, py] = targetScreen;
      let there = s === 1;
      if (spot.value !== undefined && reading.current) {
        const value = (from.value ?? spot.value) + (spot.value - (from.value ?? spot.value)) * s;
        if (spot.limit !== undefined) there ||= value <= spot.limit === spot.value <= spot.limit;
        const text = `${value ? value.toFixed(spot.digits ?? 1) : '0'} ${spot.unit ?? ''}`;
        if (text !== written) reading.current.textContent = written = text;
      }
      // The old words hold until the number has arrived, or is on the new side of its limit. So it is never
      // called safe while it is over, nor over once it is not.
      if (settled !== there) {
        settled = there;
        const said = settled ? spot : from;
        if (note.current) note.current.textContent = said.note;
        tag.current?.setAttribute('data-tone', said.tone);
      }
      /** Where the plate, or a model seen without it, is highest behind the words. They stand on the page above that. */
      const around = below && project.current?.bounds;
      const corners = around
        ? [0, 1, 2, 3, 4, 5, 6, 7].map((i) =>
            onScreen(i & 1 ? around.max.x : around.min.x, -(i & 2 ? around.max.z : around.min.z), i & 4 ? around.max.y : around.min.y))
        : [[0, 0], [BED_MM, 0], [BED_MM, BED_MM], [0, BED_MM]].map(([a, b]) => onScreen(a, b, 0));
      const visibleCorners = corners.filter((c): c is [number, number] => c !== null);
      const edge = around
        ? Math.min(py, ...visibleCorners.map(([, y]) => y))
        : Math.min(py, ...corners.map((a, i) => {
            const b = corners[(i + 1) % 4];
            if (!a || !b) return py;
            const [ax, ay] = a;
            const [bx, by] = b;
            return (ax - px) * (bx - px) < 0 ? ay + ((by - ay) * (px - ax)) / (bx - ax) : py;
          }));
      tag.current?.setAttribute('transform', `translate(${px.toFixed(1)} ${py.toFixed(1)})`);
      const tall = spot.value === undefined ? 32 : 72;
      // The words never leave the top of the picture, nor its sides. Close up they go there, clear of the part.
      const up = Math.min(v.focus ? py - tall - CLEAR : Math.max(STEM, py - edge + CLEAR), Math.max(16, py - tall));
      stem.current?.setAttribute('d', `M0 0V${-up.toFixed(1)}`);
      let boxWidth = 0;
      try {
        boxWidth = words.current?.getBBox().width ?? 0;
      } catch {
        boxWidth = 0;
      }
      const half = boxWidth / 2 + 16;
      const inside = Math.max(half, Math.min(el.clientWidth - half, px)) - px;
      words.current?.setAttribute('transform', `translate(${inside.toFixed(1)} ${-up.toFixed(1)})`);
      if (s < 1) rafId = requestAnimationFrame(() => r.invalidate());
    };
    r.invalidate(true);
    return () => {
      cancelAnimationFrame(rafId);
      r.seen = undefined;
    };
  }, [spotKey, subject, flat, slate, onLost, below, !!v.focus]);
  const picture = (
    <canvas
      key={String(flat) + String(slate)}
      className={flat ? undefined : 'deep'}
      data-fades={hidden || !!v.focus || undefined}
      role="img"
      aria-label={
        flat
          ? 'The print from above'
          : mesh
            ? 'The model' + IN_3D
            : 'The print' + IN_3D
      }
      ref={canvas}
      hidden={away}
    />
  );
  return (
    <>
      {picture}
      {spot && !flat && !away && (
        <svg className="spot-tag" aria-hidden="true">
          <g ref={tag}>
            <circle r="4" />
            <path ref={stem} />
            <g ref={words}>
              {spot.value !== undefined && <text y="-32" ref={reading} />}
              <text y="-10" className="spot-note" ref={note} />
            </g>
          </g>
        </svg>
      )}
    </>
  );
}
