import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from 'react';
import { Segments } from '../Inspector';
import {
  calibrationFrom,
  changedInAll,
  cornersAt,
  diffAgainstEmptyPlate,
  envelopeRings,
  FRAME_H,
  FRAME_W,
  headsUsed,
  layerPath,
  linePath,
  medianPicture,
  parseCalibration,
  PLATE_MM,
  platePolygon,
  projectBedPoint,
  toolheadZone,
  traceLayer,
  U1_CAMERA,
  type CameraCalibration,
  type Corners,
  type Point3,
  type Px,
  type Ring,
  type Sliced,
} from './cameraProjection';

/*
 * The sliced file drawn over the chamber camera, and a comparison with a picture of the empty plate.
 * It reads the picture that is already on the page and never asks the printer for another one.
 */

const MODES = ['Off', 'Current layer', 'Full 3D envelope'] as const;
type Mode = (typeof MODES)[number];

const KEY = 'drawplate-camera-corners';
const CORNER_NAMES = ['Front left', 'Front right', 'Back right', 'Back left'];
const HEAD_COLORS = ['#c9ced6', '#2dd4bf', '#ffb45c', '#b79cf2'];
const PLATE_COLOR = '#8fd0ff',
  BODY_COLOR = '#ff9ecb',
  /** Under every line, so that it can be seen in the glare of the lamp as well as on the dark plate. */
  EDGE_COLOR = 'rgb(13 15 16 / 80%)';
/** Heights at which the outline of the print is known, and how many are drawn in one picture. */
const RINGS = 48,
  RINGS_SHOWN = 9,
  RINGS_UNDER = 16,
  /** Page px between two of them. */
  RING_GAP = 12;
/** No screen needs more, and a canvas this size is already 38 MB. */
const MAX_WIDTH = 4096;

/** The comparison works on a quarter of the frame each way, which also takes the noise out. */
const W = FRAME_W / 4,
  H = FRAME_H / 4;
const EMPTY_PICTURES = 5,
  EMPTY_MS = 1200,
  COMPARE_MS = 4000,
  AGREE = 3;
/** The plate goes down with every layer. Further apart than this, the two pictures do not line up. */
const SAME_HEIGHT_MM = 0.3;
/** The camera sends several pictures a second. One older than this is behind the print. */
const OLD_MS = 10_000;

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

function savedCorners(): CameraCalibration {
  try {
    return parseCalibration(localStorage.getItem(KEY)) ?? U1_CAMERA;
  } catch {
    return U1_CAMERA;
  }
}

/** The camera picture that is on the page now, small. Null when there is none. */
function grab(svg: RefObject<SVGSVGElement | null>): Uint8ClampedArray | null {
  const img = svg.current?.closest('.monitor-frame')?.querySelector<HTMLImageElement>('img.monitor-picture');
  if (!img?.naturalWidth) return null;
  const canvas = document.createElement('canvas');
  canvas.width = W;
  canvas.height = H;
  const c = canvas.getContext('2d', { willReadFrequently: true });
  if (!c) return null;
  try {
    c.imageSmoothingQuality = 'high';
    c.drawImage(img, 0, 0, W, H);
    return c.getImageData(0, 0, W, H).data;
  } catch {
    return null;
  }
}

/** Everything the overlay and its controls share. Call it once in Monitor. */
export function useCameraGhost() {
  const svg = useRef<SVGSVGElement>(null);
  const [mode, setMode] = useState<Mode>('Off');
  const [cal, setCal] = useState(savedCorners);
  const [calibrating, calibrate] = useState(false);
  const [empty, setEmpty] = useState<{ picture: Uint8ClampedArray; drop: number }>();
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState('');
  /** How far the plate is down now, for work that goes on over several layers. */
  const height = useRef<number>(undefined);
  const [unsaved, setUnsaved] = useState(false);
  /** A layer the visitor picked, from 1, in one file. Without it the drawing follows the printer. */
  const [picked, pick] = useState<{ of: Sliced; layer: number }>();

  // The same page can be open twice. Corners set in one are the corners in the other.
  useEffect(() => {
    const change = (e: StorageEvent) => {
      if (e.key === KEY || e.key === null) setCal(savedCorners());
    };
    window.addEventListener('storage', change);
    return () => window.removeEventListener('storage', change);
  }, []);

  const keep = (next: CameraCalibration) => {
    setCal(next);
    try {
      if (next === U1_CAMERA) localStorage.removeItem(KEY);
      else localStorage.setItem(KEY, JSON.stringify(next.corners));
      setUnsaved(false);
    } catch {
      // Private windows and full storage refuse.
      setUnsaved(true);
    }
  };

  async function saveEmpty(drop: number) {
    setSaving(true);
    setNote('');
    const pictures: Uint8ClampedArray[] = [];
    for (let i = 0; i < EMPTY_PICTURES; i++) {
      if (i) await wait(EMPTY_MS);
      if (height.current !== drop) {
        setSaving(false);
        return setNote('The plate moved down while the pictures were taken, so they were not kept. Start again early in a layer.');
      }
      const picture = grab(svg);
      if (picture) pictures.push(picture);
    }
    setSaving(false);
    if (pictures.length < EMPTY_PICTURES) setNote('There was no steady camera picture to save.');
    else setEmpty({ picture: medianPicture(pictures), drop });
  }

  return {
    svg, mode, setMode, cal, keep, calibrating, calibrate, empty, saving, saveEmpty, note, setNote, height, unsaved, picked, pick,
    forgetEmpty: () => {
      setEmpty(undefined);
      setNote('');
    },
    /** Monitor only has to unpack the sliced file when this is true. */
    wanted: mode !== 'Off' || calibrating || !!empty,
  };
}
type Ghost = ReturnType<typeof useCameraGhost>;

export interface GhostPrint {
  /** The unpacked sliced file, once there is one. */
  data?: Sliced;
  /** The layer the printer reports, from 1. */
  layer?: number | null;
  /** The head the printer reports at work, from 1. */
  activeHead?: number | null;
  /** False while paused, preparing or done, when the plate is not at the height of the layer. */
  printing: boolean;
  /** False while there is no camera picture on the page. */
  picture: boolean;
  /** Only while the server is sending pictures. Before that it is the age of one nobody sees. */
  pictureAgeMs?: number | null;
}

/** The layer to draw, or null when the plate is not where the file says. */
function place({ data, layer, printing }: GhostPrint) {
  const index = (layer ?? 0) - 1;
  const drop = data?.meta.layerZMm[index];
  return data && printing && drop !== undefined ? { data, index, drop } : null;
}

/** Px of the camera frame in one px of the page, so that a pin is as large on a phone as on a desk. */
function useFramePx(svg: RefObject<SVGSVGElement | null>) {
  const [size, set] = useState(1);
  // Before the first paint, or the pins would jump to their size.
  useLayoutEffect(() => {
    const el = svg.current;
    if (!el) return;
    const measure = () => {
      const width = Math.min(el.clientWidth, (el.clientHeight * FRAME_W) / FRAME_H);
      if (width) set(FRAME_W / width);
    };
    measure();
    const size = new ResizeObserver(measure);
    size.observe(el);
    return () => size.disconnect();
  }, [svg]);
  return size;
}

function Pins({ ghost, drop, px }: { ghost: Ghost; drop: number; px: number }) {
  const { cal, keep, svg } = ghost;
  const corners = cornersAt(cal, drop);
  const reach = Math.max(44, 22.5 * px),
    ring = Math.max(16, 9 * px);
  const held = useRef<{ corner: number; dx: number; dy: number }>(undefined);
  if (!corners) return null;

  const move = (corner: number, to: Px) => {
    // A pin stays in the picture. One that is already outside, because the plate is far down, is not pulled in.
    const clamp = (v: number, was: number, max: number) => Math.min(Math.max(max, was), Math.max(Math.min(0, was), v));
    const next = corners.map((c, i) => (i === corner ? [clamp(to[0], c[0], FRAME_W), clamp(to[1], c[1], FRAME_H)] : c));
    const made = calibrationFrom(next as unknown as Corners, cal.lens, drop);
    // Corners that cross or fold are no plate, so the pin stays where it was.
    if (made) keep(made);
  };
  const pointer = (e: PointerEvent): Px | null => {
    const m = svg.current?.getScreenCTM();
    if (!m) return null;
    const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(m.inverse());
    return [p.x, p.y];
  };
  const key = (e: KeyboardEvent, corner: number) => {
    const by = e.shiftKey ? 10 : 1;
    const step = { ArrowLeft: [-by, 0], ArrowRight: [by, 0], ArrowUp: [0, -by], ArrowDown: [0, by] }[e.key];
    if (!step) return;
    e.preventDefault();
    move(corner, [corners[corner][0] + step[0], corners[corner][1] + step[1]]);
  };
  return corners.map(([u, v], i) => (
    <g
      key={CORNER_NAMES[i]}
      role="button"
      tabIndex={0}
      aria-label={`${CORNER_NAMES[i]} corner of the plate. Drag it, or use the arrow keys.`}
      cursor="grab"
      // A finger moves the pin and not the page. React listens passively, so this is done by hand.
      ref={(el) => {
        const hold = (e: Event) => e.preventDefault();
        el?.addEventListener('touchstart', hold, { passive: false });
        return () => el?.removeEventListener('touchstart', hold);
      }}
      onKeyDown={(e) => key(e, i)}
      onPointerDown={(e) => {
        const p = pointer(e);
        if (!p) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        held.current = { corner: i, dx: u - p[0], dy: v - p[1] };
      }}
      onPointerMove={(e) => {
        const p = held.current?.corner === i && pointer(e);
        if (p && held.current) move(i, [p[0] + held.current.dx, p[1] + held.current.dy]);
      }}
      onPointerUp={() => (held.current = undefined)}
      onPointerCancel={() => (held.current = undefined)}
    >
      {/* All of the part that can be touched is inside the picture, also for a corner at its edge. */}
      <rect
        x={inFrame(u, reach, FRAME_W)}
        y={inFrame(v, reach, FRAME_H)}
        width={2 * reach}
        height={2 * reach}
        fill="transparent"
      />
      <circle cx={u} cy={v} r={ring} fill="none" stroke="#0d0f10" strokeWidth={ring * 0.44} />
      <circle cx={u} cy={v} r={ring} fill="none" stroke="#ffffff" strokeWidth={ring * 0.19} />
      <circle cx={u} cy={v} r={ring * 0.16} fill="#ffffff" />
    </g>
  ));
}

/** Where a box of `reach` each way starts. Around `at`, but pushed inside when that is close to an edge. */
const inFrame = (at: number, reach: number, max: number) =>
  at < 0 || at > max ? at - reach : Math.min(max - 2 * reach, Math.max(0, at - reach));

const SQUARE: Point3[] = [[0, 0, 0], [PLATE_MM, 0, 0], [PLATE_MM, PLATE_MM, 0], [0, PLATE_MM, 0]];

/** What is worked out once for a file: its heads, and its outline at many heights. */
const prepared = new WeakMap<Sliced, { heads: boolean[]; rings: Ring[] }>();
function prepare(data: Sliced) {
  let made = prepared.get(data);
  if (!made) prepared.set(data, (made = { heads: headsUsed(data), rings: envelopeRings(data, RINGS) }));
  return made;
}

/** At most `count` of them, spread out evenly, with the first and the last. */
function spread<T>(all: readonly T[], count: number): T[] {
  if (all.length <= count) return [...all];
  return Array.from({ length: count }, (_, i) => all[Math.round((i * (all.length - 1)) / (count - 1))]);
}

interface Scene {
  data: Sliced;
  mode: Mode;
  /** The layer to draw, from 0. */
  index: number;
  /** How far the plate is down, which is the layer being printed and not always the one drawn. */
  drop: number;
  cal: CameraCalibration;
  calibrating: boolean;
  /** From 0, or -1 when no head stands out. */
  head: number;
}

/** Draws the ghost. `px` is the size of a page pixel in the camera frame, so lines are as thick on a phone. */
function paint(c: CanvasRenderingContext2D, { data, mode, index, drop, cal, calibrating, head }: Scene, px: number) {
  const stroke = (path: Path2D, color: string, width: number, alpha = 1, edge = 1.5) => {
    c.globalAlpha = alpha;
    if (edge) {
      c.lineWidth = (width + 2 * edge) * px;
      c.strokeStyle = EDGE_COLOR;
      c.stroke(path);
    }
    c.lineWidth = width * px;
    c.strokeStyle = color;
    c.stroke(path);
  };
  const lines = (d: string) => new Path2D(d);
  const ring = ({ z, points }: Ring) => linePath(points.map(([x, y]) => [x, y, z] as const), cal, drop, true);
  const grid = [50, 100, 150, 200, 250]
    .map((mm) => linePath([[mm, 0, 0], [mm, PLATE_MM, 0]], cal, drop) + linePath([[0, mm, 0], [PLATE_MM, mm, 0]], cal, drop))
    .join('');
  stroke(lines(grid), PLATE_COLOR, 1, 0.4, 0);
  stroke(lines(linePath(SQUARE, cal, drop, true)), PLATE_COLOR, 2);
  if (calibrating) return;

  const { rings } = prepare(data);
  if (mode === 'Full 3D envelope') {
    const shown = spread(rings, RINGS_SHOWN);
    stroke(lines(shown.filter((r) => r.z <= drop).map(ring).join('')), BODY_COLOR, 1.5);
    // What is not printed yet is dashed.
    c.setLineDash([5 * px, 5 * px]);
    stroke(lines(shown.filter((r) => r.z > drop).map(ring).join('')), BODY_COLOR, 1.25, 0.7, 0);
    c.setLineDash([]);
    return;
  }
  const z = data.meta.layerZMm[index];
  // As many outlines below the layer as leave room to see between them, which on a phone is only a few.
  const [low, high] = [0, z].map((at) => projectBedPoint(PLATE_MM / 2, PLATE_MM / 2, at, cal, drop)?.[1] ?? 0);
  const room = Math.max(2, Math.min(RINGS_UNDER, Math.floor((low - high) / (RING_GAP * px))));
  stroke(lines(spread(rings.filter((r) => r.z < z), room).map(ring).join('')), BODY_COLOR, 1, 0.35, 0);
  const paths = HEAD_COLORS.map(() => new Path2D());
  traceLayer(data, index, cal, drop, paths, 0.75 * px);
  paths.forEach((path, i) => {
    if (i !== head) stroke(path, HEAD_COLORS[i], 1.25, head < 0 ? 0.85 : 0.5, 0.75);
  });
  // The head at work goes on top.
  if (paths[head]) stroke(paths[head], HEAD_COLORS[head], 1.5, 0.85, 0.75);
}

/** The canvas is as sharp as the screen, and is drawn at most once in a frame, whatever changed. */
function Drawing({ label, ...scene }: Scene & { label?: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const draw = useRef<() => void>(undefined);
  const { data, mode, index, drop, cal, calibrating, head } = scene;
  useEffect(() => {
    const el = canvas.current,
      c = el?.getContext('2d');
    if (!el || !c) return;
    let frame = 0;
    const now = () => {
      frame = 0;
      const wide = Math.min(el.clientWidth, (el.clientHeight * FRAME_W) / FRAME_H);
      if (!wide) return;
      const width = Math.min(MAX_WIDTH, Math.round(wide * (window.devicePixelRatio || 1))),
        height = Math.round((width * FRAME_H) / FRAME_W);
      if (el.width !== width || el.height !== height) {
        el.width = width;
        el.height = height;
      }
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.clearRect(0, 0, width, height);
      c.setTransform(width / FRAME_W, 0, 0, height / FRAME_H, 0, 0);
      c.lineCap = c.lineJoin = 'round';
      paint(c, latest.current, FRAME_W / wide);
    };
    draw.current = () => {
      frame ||= requestAnimationFrame(now);
    };
    const size = new ResizeObserver(() => draw.current?.());
    try {
      // This one also tells when the window goes to a screen with other pixels.
      size.observe(el, { box: 'device-pixel-content-box' });
    } catch {
      size.observe(el);
    }
    return () => {
      size.disconnect();
      cancelAnimationFrame(frame);
    };
  }, []);
  const latest = useRef<Scene>(scene);
  latest.current = scene;
  useEffect(() => draw.current?.(), [data, mode, index, drop, cal, calibrating, head]);
  return <canvas ref={canvas} className="monitor-picture" role={label ? 'img' : undefined} aria-label={label} aria-hidden={label ? undefined : true} />;
}

/** Marks what stays changed in several pictures in a row. */
function Difference({ ghost, at }: { ghost: Ghost; at: { data: Sliced; index: number; drop: number } }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const { svg, cal, empty, setNote } = ghost;
  const { data, index, drop } = at;
  useEffect(() => {
    const c = canvas.current?.getContext('2d', { willReadFrequently: true });
    if (!c || !empty) return;
    c.clearRect(0, 0, W, H);
    if (Math.abs(drop - empty.drop) > SAME_HEIGHT_MM) {
      setNote('The plate has moved down since the empty picture, so the two no longer line up. This works in the first layers only.');
      return;
    }
    // The print is meant to be there. It is drawn wide, read back as a mask, and wiped.
    c.save();
    c.scale(W / FRAME_W, H / FRAME_H);
    c.lineWidth = 18;
    c.lineCap = c.lineJoin = 'round';
    for (let l = 0; l <= index; l++)
      for (let head = 0; head < 4; head++) c.stroke(new Path2D(layerPath(data, l, head, cal, drop)));
    c.restore();
    const drawn = c.getImageData(0, 0, W, H).data;
    const skip = Uint8Array.from({ length: W * H }, (_, i) => drawn[i * 4 + 3]);
    c.clearRect(0, 0, W, H);

    const within = platePolygon(cal, drop),
      zone = toolheadZone(data, index, cal);
    const base = { width: W, height: H, within, skip };
    let masks: Uint8Array[] = [];
    const look = () => {
      const live = grab(svg);
      if (!live) return;
      let found = diffAgainstEmptyPlate(empty.picture, live, { ...base, ignore: [zone] });
      // A layer that is spread out lets the toolhead reach the whole plate. Then only what stays put counts.
      const wide = found.problem === 'too-little-visible';
      if (wide) found = diffAgainstEmptyPlate(empty.picture, live, base);
      if (found.problem) {
        masks = [];
        c.clearRect(0, 0, W, H);
        return setNote(
          found.problem === 'scene-differs'
            ? 'The two pictures differ too much to compare. The light or the toolhead changed the scene.'
            : 'Too little of the plate can be seen to compare.',
        );
      }
      masks = [...masks, found.mask].slice(-AGREE);
      if (masks.length < AGREE) return setNote('Comparing a few pictures.');
      const all = changedInAll(masks),
        out = c.createImageData(W, H);
      let count = 0;
      for (let i = 0; i < all.length; i++)
        if (all[i]) {
          count++;
          out.data.set([255, 92, 92, 170], i * 4);
        }
      c.putImageData(out, 0, 0);
      setNote(
        (count ? `Something changed in ${AGREE} pictures in a row. Look at the marked places.` : `No lasting change in the part that can be compared.`) +
          (wide ? ' The toolhead can reach the whole plate in this layer, so a mark can also be the toolhead standing still.' : ''),
      );
    };
    look();
    const timer = window.setInterval(look, COMPARE_MS);
    return () => window.clearInterval(timer);
    // `setNote` and the svg ref never change.
  }, [empty, data, index, drop, cal]);
  return <canvas ref={canvas} width={W} height={H} className="monitor-picture" aria-hidden="true" />;
}

/** Why nothing is drawn, in words, or nothing when something is. */
function reason({ data, layer, printing, picture }: GhostPrint, hasFile: boolean, failed?: boolean) {
  const total = data?.meta.layerZMm.length;
  if (!hasFile) return 'Choose the sliced file you are printing to draw it over the camera.';
  if (failed) return 'This file could not be drawn.';
  if (total === undefined) return 'Unpacking the sliced file.';
  if (!total) return 'This file has no printed layers, so there is nothing to draw.';
  if (!picture) return 'There is no camera picture to draw over. The drawing comes back with it.';
  if (!printing) return 'The plate is at the height of the print only while a layer is printing. The drawing appears then.';
  if (!layer) return 'The printer does not say which layer it is on, so nothing is drawn.';
  if (layer > total) return `The printer is on layer ${layer}, and this file has ${total}. Check that it is the file you are printing.`;
  return '';
}

/** The layer that is drawn, from 0: the picked one, or else the one being printed. */
const shownIndex = ({ picked }: Ghost, at: { data: Sliced; index: number }) => (picked?.of === at.data ? picked.layer - 1 : at.index);

/** Goes inside `.monitor-frame`, after the camera picture. */
export function CameraGhostOverlay({ ghost, print }: { ghost: Ghost; print: GhostPrint }) {
  const at = place(print);
  const { mode, cal, calibrating, empty, svg } = ghost;
  const px = useFramePx(svg);
  const index = at ? shownIndex(ghost, at) : 0;
  const what = mode === 'Current layer' && at ? `Layer ${index + 1} of ${at.data.meta.layerZMm.length}` : mode;
  return (
    <>
      {at && empty && !calibrating && <Difference ghost={ghost} at={at} />}
      {at && (calibrating || mode !== 'Off') && (
        <Drawing
          data={at.data}
          mode={mode}
          index={index}
          drop={at.drop}
          cal={cal}
          calibrating={calibrating}
          head={index === at.index ? (print.activeHead ?? 0) - 1 : -1}
          label={calibrating ? undefined : `${what}, drawn from the sliced file`}
        />
      )}
      <svg
        ref={svg}
        className="monitor-picture"
        viewBox={`0 0 ${FRAME_W} ${FRAME_H}`}
        pointerEvents={calibrating ? undefined : 'none'}
        role={calibrating ? 'group' : undefined}
        aria-label={calibrating ? 'Corners of the plate' : undefined}
        aria-hidden={calibrating ? undefined : true}
      >
        {at && calibrating && <Pins ghost={ghost} drop={at.drop} px={px} />}
      </svg>
    </>
  );
}

/** Picks a layer to look at. Until it is moved it follows the printer. */
function LayerPicker({ ghost, at }: { ghost: Ghost; at: { data: Sliced; index: number } }) {
  const total = at.data.meta.layerZMm.length,
    layer = shownIndex(ghost, at) + 1,
    away = layer - at.index - 1;
  const where = !away ? 'being printed' : away < 0 ? 'already printed' : 'not printed yet';
  return (
    <div className="ghost-layer">
      <label>
        <span className="small number">
          Layer {layer} of {total}, {where}
        </span>
        <input
          type="range"
          min={1}
          max={total}
          value={layer}
          aria-label="Layer to draw"
          aria-valuetext={`Layer ${layer} of ${total}, ${where}`}
          onChange={(e) => ghost.pick({ of: at.data, layer: Number(e.target.value) })}
        />
      </label>
      {ghost.picked?.of === at.data && (
        <button type="button" className="btn btn-quiet" onClick={() => ghost.pick(undefined)}>
          Follow the printer
        </button>
      )}
    </div>
  );
}

/** What the colors mean. The file says which head prints a line, and not whether it is tower, part or support. */
function ColorKey({ data, mode, head }: { data: Sliced; mode: Mode; head: number }) {
  const { heads } = prepare(data);
  const layer = mode === 'Current layer';
  const entries = [
    ...(layer ? HEAD_COLORS.flatMap((color, i) => (heads[i] ? [[color, `Head ${i + 1}${i === head ? ', at work' : ''}`]] : [])) : []),
    [BODY_COLOR, layer ? 'Outline of the layers below' : 'Outline of the print, dashed where it is not printed yet'],
    [PLATE_COLOR, 'Plate'],
  ];
  return (
    <ul className="ghost-key small" aria-label="Colors of the drawing">
      {entries.map(([color, words]) => (
        <li key={color} data-ghost-key={color}>
          <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
            <rect width="16" height="16" rx="4" fill="#0d0f10" />
            <path d="M3 8h10" stroke={color} strokeWidth="4" strokeLinecap="round" />
          </svg>
          {words}
        </li>
      ))}
    </ul>
  );
}

/** Goes under the picture, beside the other tools of the monitor. */
export function CameraGhostControls({ ghost, print, hasFile, failed }: { ghost: Ghost; print: GhostPrint; hasFile: boolean; failed?: boolean }) {
  const { mode, setMode, cal, keep, calibrating, calibrate, empty, saving, saveEmpty, forgetEmpty, note, wanted, height, unsaved } = ghost;
  const why = reason(print, hasFile, failed);
  const at = why ? null : place(print);
  const age = Math.round((print.pictureAgeMs ?? 0) / 1000);
  useEffect(() => {
    height.current = at?.drop;
  });
  return (
    <div className="monitor-tools">
      <Segments label="Ghost toolpath" visibleLabel="Ghost toolpath" items={MODES} value={mode} set={setMode} />
      <button type="button" className="btn btn-quiet" aria-pressed={calibrating} onClick={() => calibrate(!calibrating)}>
        {calibrating ? 'Done' : 'Calibrate 4 corners'}
      </button>
      {calibrating && (
        <button type="button" className="btn btn-quiet" disabled={cal === U1_CAMERA} onClick={() => keep(U1_CAMERA)}>
          Reset to U1 default
        </button>
      )}
      {empty ? (
        <button type="button" className="btn btn-quiet" onClick={forgetEmpty}>
          Stop comparing
        </button>
      ) : (
        wanted && (
          <button type="button" className="btn btn-quiet" disabled={!at || saving} onClick={() => at && void saveEmpty(at.drop)}>
            {saving ? 'Saving the empty plate' : 'Compare with empty bed'}
          </button>
        )
      )}
      {at && !calibrating && mode === 'Current layer' && <LayerPicker ghost={ghost} at={at} />}
      {at && !calibrating && mode !== 'Off' && <ColorKey data={at.data} mode={mode} head={(print.activeHead ?? 0) - 1} />}
      {wanted && why && <p className="small muted">{why}</p>}
      {wanted && at && age * 1000 > OLD_MS && (
        <p className="small">The camera picture is {age} s old, so the drawing can be ahead of it.</p>
      )}
      {at && note && (
        <p className="small" role="status">
          {note}
        </p>
      )}
      {calibrating && unsaved && (
        <p className="small" role="status">
          The corners could not be saved in this browser. They last until this page closes.
        </p>
      )}
      {at && calibrating && (
        <p className="small muted">
          Put the pins on the corners of the steel sheet, without its front tab. The back right corner is hidden
          behind the edge of the chamber, so set that one by the two edges that lead to it.
        </p>
      )}
      {at?.data.meta.decimated && mode === 'Current layer' && !calibrating && (
        <p className="small">The drawing is simplified because this file is large. A line that is missing here can still be in the print.</p>
      )}
      {at && !calibrating && wanted && (
        <p className="small muted">
          Drawn from the file, not seen by the camera. The camera looks almost flat across the plate, so the back is
          squeezed into a few rows, the toolhead hides what is behind it, and the lamp washes out the front right.
          Single lines cannot be judged here. {empty ? '' : 'Compare with the empty bed before anything is on it. '}
          Nothing here stops a print.
        </p>
      )}
    </div>
  );
}
