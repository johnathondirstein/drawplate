/* The pictures on the Undersides page. A view is painted onto the photo itself, so the same two
   photos stay in the same place while what they show changes. Nothing here measures anything. */
import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from 'react';
import {
  INSET_MM,
  RECESS_MM,
  WALL_INSET_MM,
  type Corners,
  type Point,
  type RgbaImage,
} from '../../lib/peel';

export function toCanvas({ width, height, data }: RgbaImage) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const c = canvas.getContext('2d');
  if (c) {
    const picture = c.createImageData(width, height);
    picture.data.set(data);
    c.putImageData(picture, 0, 0);
  }
  return canvas;
}

/** A canvas as sharp as the screen, and drawn again when its box changes size. */
function useBox() {
  const ref = useRef<HTMLCanvasElement>(null);
  const [size, set] = useState<{ width: number; height: number }>();
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const watcher = new ResizeObserver(() => {
      const share = Math.min(2, window.devicePixelRatio || 1);
      const width = Math.round(el.clientWidth * share),
        height = Math.round(el.clientHeight * share);
      if (width && height)
        set((old) => (old?.width === width && old.height === height ? old : { width, height }));
    });
    watcher.observe(el);
    return () => watcher.disconnect();
  }, []);
  return [ref, size] as const;
}

/* Which part of the photo is shown */

type Region = { x: number; y: number; w: number; h: number };

/**
 * The part of a photo around its four corners, in the shape of the box it is shown in. It may cut a
 * little off the top and bottom of the recess, never out of the part that is measured.
 * `edge` keeps one half of a photo of two parts from showing the other half. `tight` stays inside
 * the recess, because the simulated sample has its own label written around it.
 */
function frame(
  { width, height }: RgbaImage,
  corners: Corners,
  shape: number,
  edge: { left?: number; right?: number } = {},
  tight = false,
): Region {
  const xs = corners.map((p) => p.x),
    ys = corners.map((p) => p.y);
  const left = Math.min(...xs),
    right = Math.max(...xs),
    top = Math.min(...ys),
    bottom = Math.max(...ys);
  let w = tight
      ? Math.min(right - left, (bottom - top) * shape)
      : Math.max(right - left, (bottom - top) * 0.9 * shape),
    h = w / shape;
  const shrink = Math.min(1, width / w, height / h);
  w *= shrink;
  h *= shrink;
  const hold = (start: number, size: number, low: number, high: number) =>
    Math.max(low, Math.min(high - size, start));
  let x = hold((left + right - w) / 2, w, 0, width);
  if (edge.right !== undefined) x = Math.max(0, Math.min(x, edge.right - w));
  if (edge.left !== undefined) x = Math.min(width - w, Math.max(x, edge.left));
  return { x, y: hold((top + bottom - h) / 2, h, 0, height), w, h };
}

/**
 * From a point in the photo back to millimeters in the recess. The four corners are the images of
 * a 40 by 30 mm rectangle, so this is the same perspective the measurement straightens, reversed.
 */
function photoToRecess([p0, p1, p2, p3]: Corners) {
  const dx1 = p1.x - p2.x,
    dx2 = p3.x - p2.x,
    dy1 = p1.y - p2.y,
    dy2 = p3.y - p2.y,
    sx = p0.x - p1.x + p2.x - p3.x,
    sy = p0.y - p1.y + p2.y - p3.y;
  const den = dx1 * dy2 - dx2 * dy1;
  const g = (sx * dy2 - dx2 * sy) / den,
    h = (dx1 * sy - sx * dy1) / den;
  const a = p1.x - p0.x + g * p1.x,
    b = p3.x - p0.x + h * p3.x,
    c = p0.x,
    d = p1.y - p0.y + g * p1.y,
    e = p3.y - p0.y + h * p3.y,
    f = p0.y;
  return (x: number, y: number): [number, number] => {
    const depth = (d * h - e * g) * x + (b * g - a * h) * y + (a * e - b * d);
    return [
      (((e - f * h) * x + (c * h - b) * y + (b * f - c * e)) / depth) * RECESS_MM.width,
      (((f * g - d) * x + (a - c * g) * y + (c * d - a * f)) / depth) * RECESS_MM.height,
    ];
  };
}

/* One photo */

export type Paint =
  /** The texture map, over the measured part of the recess. */
  | { kind: 'heat'; map: RgbaImage }
  /** Everything in gray but the release filament that was found. */
  | { kind: 'left'; mask: Uint8Array; width: number; height: number };

function paintOver(
  out: ImageData,
  region: Region,
  corners: Corners,
  paint: Paint,
) {
  const back = photoToRecess(corners);
  const { data, width, height } = out;
  for (let j = 0; j < height; j++)
    for (let i = 0; i < width; i++) {
      const at = (j * width + i) * 4;
      const [u, v] = back(
        region.x + ((i + 0.5) * region.w) / width,
        region.y + ((j + 0.5) * region.h) / height,
      );
      if (paint.kind === 'heat') {
        const { map } = paint;
        if (
          !(u >= WALL_INSET_MM && u < RECESS_MM.width - WALL_INSET_MM) ||
          !(v >= INSET_MM && v < RECESS_MM.height - INSET_MM)
        )
          continue;
        const from =
          (Math.floor((v / RECESS_MM.height) * map.height) * map.width +
            Math.floor((u / RECESS_MM.width) * map.width)) *
          4;
        data[at] = map.data[from];
        data[at + 1] = map.data[from + 1];
        data[at + 2] = map.data[from + 2];
      } else {
        const found =
          u >= 0 &&
          u < RECESS_MM.width &&
          v >= 0 &&
          v < RECESS_MM.height &&
          paint.mask[
            Math.floor((v / RECESS_MM.height) * paint.height) * paint.width +
              Math.floor((u / RECESS_MM.width) * paint.width)
          ];
        if (found) continue;
        const gray = 0.3 * data[at] + 0.59 * data[at + 1] + 0.11 * data[at + 2];
        data[at] = data[at + 1] = data[at + 2] = 40 + gray * 0.6;
      }
    }
}

export function PhotoView({
  image,
  corners,
  edge,
  tight,
  paint,
  label,
}: {
  image: RgbaImage;
  corners: Corners;
  edge?: { left?: number; right?: number };
  tight?: boolean;
  paint?: Paint;
  label: string;
}) {
  const [ref, box] = useBox();
  const source = useRef<{ image: RgbaImage; canvas: HTMLCanvasElement }>(null);
  useEffect(() => {
    const el = ref.current,
      c = el?.getContext('2d', { willReadFrequently: true });
    if (!el || !c || !box) return;
    if (source.current?.image !== image) source.current = { image, canvas: toCanvas(image) };
    el.width = box.width;
    el.height = box.height;
    c.imageSmoothingQuality = 'high';
    const region = frame(image, corners, box.width / box.height, edge, tight);
    c.drawImage(source.current.canvas, region.x, region.y, region.w, region.h, 0, 0, box.width, box.height);
    if (!paint) return;
    const out = c.getImageData(0, 0, box.width, box.height);
    paintOver(out, region, corners, paint);
    c.putImageData(out, 0, 0);
  }, [ref, box, image, corners, edge?.left, edge?.right, tight, paint]);
  return <canvas ref={ref} role="img" aria-label={label} />;
}

/* The same spot on both, closer */

/** A quarter of the recess fills the width of the close up. */
export const LOUPE_MM = RECESS_MM.width / 4;
const WAYS: Record<string, [number, number] | undefined> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

const inside = (x: number, y: number): Point => ({
  x: Math.max(LOUPE_MM / 2, Math.min(RECESS_MM.width - LOUPE_MM / 2, x)),
  y: Math.max(
    (LOUPE_MM * RECESS_MM.height) / RECESS_MM.width / 2,
    Math.min(RECESS_MM.height - (LOUPE_MM * RECESS_MM.height) / RECESS_MM.width / 2, y),
  ),
});

/**
 * How many quarter turns bring the straightened recess the same way up as it is in the photo, so
 * the printed lines run the same way in both views.
 */
export function quarterTurns([tl, tr]: Corners) {
  return Math.round(Math.atan2(tr.y - tl.y, tr.x - tl.x) / (Math.PI / 2));
}

/**
 * `image` is the straightened close up, `span` millimeters wide. Drag it, or use the arrow keys.
 */
export function CloseView({
  image,
  span,
  turns,
  at,
  move,
  label,
}: {
  image: RgbaImage;
  span: number;
  turns: number;
  at: Point;
  move: (to: Point) => void;
  label: string;
}) {
  const [ref, box] = useBox();
  const held = useRef<{ x: number; y: number; from: Point }>(null);
  const angle = (turns * Math.PI) / 2,
    sideways = Math.abs(turns % 2) === 1;
  /** The part of the close up that fills a box of this size, and how much larger it is drawn. */
  const cut = (width: number, height: number) => {
    const across = sideways ? height : width,
      down = sideways ? width : height;
    const w = Math.min(image.width, (image.height * across) / down);
    return { w, h: (w * down) / across, across, down, scale: across / w };
  };
  /** A move on the screen, as a move along the recess. */
  const along = (x: number, y: number) => ({
    x: x * Math.cos(angle) + y * Math.sin(angle),
    y: y * Math.cos(angle) - x * Math.sin(angle),
  });
  useEffect(() => {
    const el = ref.current,
      c = el?.getContext('2d');
    if (!el || !c || !box) return;
    el.width = box.width;
    el.height = box.height;
    c.imageSmoothingQuality = 'high';
    const { w, h, across, down, scale } = cut(box.width, box.height);
    c.save();
    c.translate(box.width / 2, box.height / 2);
    c.rotate(angle);
    c.drawImage(toCanvas(image), (image.width - w) / 2, (image.height - h) / 2, w, h, -across / 2, -down / 2, across, down);
    c.restore();
    // One mark for every millimeter along the lower edge.
    const mm = (image.width / span) * scale;
    const tall = box.height / 24;
    for (let x = mm; x < box.width - 1; x += mm) {
      c.fillStyle = '#ffffff';
      c.fillRect(x - 2, box.height - tall, 4, tall);
      c.fillStyle = '#161716';
      c.fillRect(x - 1, box.height - tall, 2, tall);
    }
  }, [ref, box, image, span, turns]);
  const down = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    held.current = { x: e.clientX, y: e.clientY, from: at };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const drag = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const start = held.current,
      el = e.currentTarget;
    if (!start || !el.hasPointerCapture(e.pointerId)) return;
    const mm = span / image.width / cut(el.clientWidth, el.clientHeight).scale;
    const by = along((e.clientX - start.x) * mm, (e.clientY - start.y) * mm);
    move(inside(start.from.x - by.x, start.from.y - by.y));
  };
  const key = (e: KeyboardEvent) => {
    const way = WAYS[e.key];
    if (!way) return;
    e.preventDefault();
    const by = along(...way);
    move(inside(at.x + by.x, at.y + by.y));
  };
  return (
    <canvas
      ref={ref}
      className="peel-close"
      tabIndex={0}
      role="group"
      aria-label={`${label}, close up at ${at.x.toFixed(0)} mm along and ${at.y.toFixed(0)} mm across the recess. One mark is one millimeter. Arrow keys move it 1 mm.`}
      onPointerDown={down}
      onPointerMove={drag}
      onPointerUp={() => (held.current = null)}
      onKeyDown={key}
    />
  );
}
