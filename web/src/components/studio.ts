import { BED_MM } from '../lib/basics';
import {
  along,
  Box,
  cross,
  dot,
  light,
  perspective,
  sheet,
  Solid,
  stage,
  type Camera,
  type Item,
  type Look,
  type Shape,
  type Vec,
} from './gl';

/** A spot on the plate, in the plate's own mm, as the drawing has it: up is y, and the back is -z. */
export const point = (x: number, y: number, z: number): Vec => [x, z, -y];

/** The plate as a drawing board: cool grey, so the only colors on it are the four filaments. */
export const BENCH = {
  light: { base: '#B3B6BA', line: '#12161B' },
  /** Deeper in the dark theme, so a charcoal model still stands off it. */
  chamber: { base: '#25282C', line: '#E6EAEE' },
};

/** Where the textured sheet grips reliably, in mm. */
export const GRIP = { minX: 22, minY: 24, maxX: 248, maxY: 248 } as const;

/** The tab at the front of the sheet that you lift it by, with its alignment notch. */
export const LIP = [
  [74, 0], [86, -12], [127, -12], [130, -7], [140, -7], [143, -12], [184, -12], [196, 0],
] as const;

/** Lines across the plate and back, both ways, at these distances from its front left corner. */
export const ruling = (marks: number[]): Shape => ({
  at: new Float32Array(marks.flatMap((mm) => [mm, 0, 0, mm, 0, -BED_MM, 0, 0, -mm, BED_MM, 0, -mm])),
  lines: true,
});

/** What the plate says along its front edge. The lines are worked out while drawing and stay sharp. */
function lettering(scale: boolean) {
  const canvas = document.createElement('canvas');
  canvas.width = 2048;
  canvas.height = 128;
  const c = canvas.getContext('2d')!,
    mm = 2048 / BED_MM;
  if (!scale) return canvas;
  for (const x of [3, 2045]) c.fillRect(x - 3, 128 - 9 * mm, 6, 9 * mm);
  c.font = `600 ${Math.round(10 * mm)}px 'Mona Sans', system-ui, sans-serif`;
  c.fillText('0', 5 * mm, 128 - 5 * mm);
  c.textAlign = 'right';
  c.fillText('270 mm', 2048 - 5 * mm, 128 - 5 * mm);
  return canvas;
}

/** The sheet itself: one flat square, and the lip in front of it with its thickness. */
function sheetAndLip() {
  const s = new Solid(),
    up: Vec = [0, 1, 0];
  s.quad([[0, 0, 0], [BED_MM, 0, 0], [BED_MM, 0, -BED_MM], [0, 0, -BED_MM]], [up]);
  const at = ([x, y]: readonly [number, number], deep = 0): Vec => [x, -deep, -y];
  const top = (...outline: (readonly [number, number])[]) => {
    for (let i = 2; i < outline.length; i++) s.triangle([at(outline[0]), at(outline[i - 1]), at(outline[i])], [up]);
  };
  top(LIP[0], LIP[1], LIP[2], LIP[3], [130, 0]);
  top([130, 0], LIP[3], LIP[4], [140, 0]);
  top([140, 0], LIP[4], LIP[5], LIP[6], LIP[7]);
  LIP.slice(1).forEach((b, i) => {
    const a = LIP[i];
    s.quad([at(a, 1.4), at(b, 1.4), at(b), at(a)], [[a[1] - b[1], 0, b[0] - a[0]]]);
  });
  return s.shape();
}

function plate(dark: boolean, grip: boolean, scale: boolean): Item[] {
  const tone = dark ? BENCH.chamber : BENCH.light;
  const aluminum = light(dark ? '#7E858D' : '#C9CED4'),
    trim = light(dark ? '#474D54' : '#5B636C');
  const middle = BED_MM / 2;
  const slab = (w: number, h: number, y: number, r: number) => new Solid().slab([w, h, w], [middle, y, -middle], r).shape();
  return [
    { kind: 'lit', shape: slab(273, 7, -10, 3), closed: true, u: { uBase: trim, uSkin: [0.6, 0.2] } },
    { kind: 'lit', shape: slab(280, 8, -6, 3), closed: true, u: { uBase: aluminum, uSkin: [0.36, 0.5] } },
    { kind: 'lit', shape: slab(275, 2, -1.1, 0.9), closed: true, u: { uBase: trim, uSkin: [0.6, 0.2] } },
    {
      kind: 'bench',
      shape: sheetAndLip(),
      map: lettering(scale),
      u: {
        // Under this much light the full color would wash out to a pale yellow.
        uBase: light(tone.base, dark ? 1 : 0.74),
        uLine: light(tone.line),
        // How strong the 10 mm and the 50 mm lines are.
        uInk: dark ? [0.05, 0.13] : [0.24, 0.42],
        // Moved far off the sheet when it should not show.
        uGrip: [(GRIP.minX + GRIP.maxX) / 2 - (grip ? 0 : 9999), (GRIP.minY + GRIP.maxY) / 2, (GRIP.maxX - GRIP.minX) / 2, (GRIP.maxY - GRIP.minY) / 2],
        uSkin: [0.62, 0.1],
      },
    },
    {
      // It reaches zero before its own edge, so no rectangle ever shows.
      kind: 'flat',
      coat: 'glass',
      shape: sheet(-190, -190, 190, 190, 0),
      u: { uAt: [137, -16, -128, 1], uBase: light(dark ? '#000000' : '#1B222A'), uAlpha: dark ? 0.6 : 0.42, uFade: 190 },
    },
  ];
}

/** The lamps around the plate. From below, two more take the place of the light the plate would give. */
function lighting(dark: boolean, below: boolean): Look {
  const white = (n: number): Vec => [n, n, n];
  const lamps: Look['lamps'] = [
    { from: [-180, 310, 92], light: white(2.4) },
    { from: [120, 95, -110], light: white(dark ? 0.6 : 0.95) },
  ];
  if (dark)
    // One light along the back edges and one low from the front, so dark plastic keeps its shape.
    lamps.push(
      { from: [170, 95, -210], light: light('#E8EEF5', 1.7) },
      { from: [70, 45, 200], light: white(0.7) },
    );
  if (below)
    lamps.push(
      { from: [60, -150, 90], light: white(1.6) },
      // From the other side, so walls that face away from the first one never go black.
      { from: [-150, -80, -60], light: white(dark ? 1.2 : 0.9) },
    );
  const sky = dark ? 0.25 : 0.72;
  return {
    lamps,
    sky: light('#F6F9FF', sky),
    ground: light(dark ? '#2A2F36' : '#929AA3', sky),
    air: light(dark ? '#24282D' : '#5E646B'),
  };
}

export type CameraPreset = 'iso' | 'top' | 'focus' | 'underside';

/** Looking up from the front right. */
const UNDERSIDE = { az: 0.6, el: -0.62 };
/** Half the height of the picture at distance 1: a 28 degree lens. */
export const TAN = Math.tan((14 * Math.PI) / 180);
/** How much of the picture the plate may fill. The rest keeps it clear of the faded edges. */
const FILL = 0.9;
const clamp = (v: number, low: number, high: number) => Math.max(low, Math.min(high, v));

/**
 * The camera and the pointer. It draws on demand through `paint`, has no idle loop, and is the same
 * for the 3D plate and for the one drawn without 3D.
 */
export function orbit(canvas: HTMLCanvasElement, ratio: number, paint: (camera: Camera, below: boolean) => void) {
  let aspect = canvas.clientWidth / (canvas.clientHeight || 1) || 1;
  let center: Vec = point(BED_MM / 2, BED_MM / 2, 4),
    extent: Vec = [BED_MM / 2 + 6, 8, BED_MM / 2 + 6],
    /** The model alone, without the plate around it. */
    alone = extent;
  const pose = { az: 0.34, el: 0.7, zoom: 1, target: center };
  let preset: CameraPreset = 'iso',
    /** The visitor picked this angle, so a resize leaves it alone. */
    turned = false;

  /** The camera, as near as it can be with every corner in the picture and the whole of it centered. */
  function camera(): Camera {
    const { az, el, zoom, target } = pose;
    const back: Vec = [Math.sin(az) * Math.cos(el), Math.sin(el), Math.cos(az) * Math.cos(el)];
    const right: Vec = [Math.cos(az), 0, -Math.sin(az)];
    const up = cross(back, right);
    let far = 150,
      shift: [number, number] = [0, 0];
    if (preset !== 'focus') {
      // With no plate around it to read, the underside can be framed on the model.
      const reach = preset === 'underside' ? alone : extent;
      const corners = [0, 1, 2, 3, 4, 5, 6, 7].map((i): Vec => {
        const p: Vec = [i & 1 ? reach[0] : -reach[0], i & 2 ? reach[1] : -reach[1], i & 4 ? reach[2] : -reach[2]];
        return [dot(p, right) / (TAN * aspect), dot(p, up) / TAN, dot(p, back)];
      });
      const spread = (d: number, axis: 0 | 1) => {
        const at = corners.map((c) => c[axis] / (d - c[2]));
        return [Math.min(...at), Math.max(...at)];
      };
      let near = Math.max(...corners.map((c) => c[2])) + 1;
      far = near + 4000;
      for (let i = 0; i < 24; i++) {
        const d = (near + far) / 2;
        const fits = ([0, 1] as const).every((axis) => {
          const [low, high] = spread(d, axis);
          return (high - low) / 2 <= FILL;
        });
        if (fits) far = d;
        else near = d;
      }
      // Up close the visitor is looking at the middle of it, so the picture settles there.
      const hold = 1 / Math.max(1, zoom);
      shift = ([0, 1] as const).map((axis) => -hold * (spread(far, axis)[0] + spread(far, axis)[1]) / 2) as [number, number];
    }
    const distance = far / zoom;
    const eye = along(target, back, distance);
    return perspective(eye, right, up, back, TAN, aspect, Math.max(1, distance - 520), distance + 900, shift);
  }
  const isoElevation = () => clamp(1.14 / aspect, 0.5, 0.82);
  function setCameraPreset(next: CameraPreset, target?: Vec) {
    preset = next;
    pose.target = target ?? center;
    const below = next === 'underside';
    pose.az = next === 'top' ? 0 : below ? UNDERSIDE.az : 0.34;
    pose.el = below
      ? UNDERSIDE.el
      : next === 'top'
        ? Math.PI / 2 - 0.001
        : next === 'focus'
          ? 0.68
          : isoElevation();
    // With no plate around it, the part needs air of its own.
    pose.zoom = below ? 0.8 : 1;
    turned = false;
    invalidate(true);
  }

  let drag: PointerEvent | null = null,
    frame = 0,
    visible = true;
  const api = {
    /** Moves things along before each picture. It returns true while there is more to come. */
    animate: undefined as (() => boolean) | undefined,
    /** Hears about every picture, so words can stay beside the thing they name. */
    seen: undefined as ((camera: Camera) => void) | undefined,
    /** The whole plate, tall enough for the finished print. */
    framePlate(height: number) {
      center = point(BED_MM / 2, BED_MM / 2, height / 2);
      alone = extent = [BED_MM / 2 + 6, Math.max(8, height / 2), BED_MM / 2 + 6];
    },
    /** One model with some plate around it. Never wider than the plate itself. */
    frameModel(bounds: Box) {
      const room = BED_MM / 2 + 6;
      center = bounds.center();
      const [x, y, z] = bounds.size().map((v) => v / 2);
      alone = [x, y, z];
      extent = [Math.min(room, x + 34), Math.max(8, y), Math.min(room, z + 34)];
    },
    /** A model seen from above. One that takes most of the plate is shown with all of it. */
    frameOnPlate(bounds: Box) {
      api.frameModel(bounds);
      if (Math.max(extent[0], extent[2]) > BED_MM * 0.2) api.framePlate(bounds.max.y);
    },
    setCameraPreset,
    invalidate,
    stop,
  };
  function invalidate(force = false) {
    if ((visible || force) && !frame) frame = requestAnimationFrame(render);
  }
  function render() {
    frame = 0;
    const playing = api.animate?.();
    paint(camera(), preset === 'underside');
    if (playing && visible) invalidate();
  }
  const resize = new ResizeObserver(() => {
    const w = canvas.clientWidth,
      h = canvas.clientHeight;
    if (!w || !h) return;
    aspect = w / h;
    if (preset === 'iso' && !turned) pose.el = isoElevation();
    const sharp = Math.min(devicePixelRatio, ratio);
    canvas.width = Math.round(w * sharp);
    canvas.height = Math.round(h * sharp);
    invalidate();
  });
  resize.observe(canvas);
  const observer = new IntersectionObserver(([e]) => {
    visible = e.isIntersecting;
    invalidate();
  });
  observer.observe(canvas);
  function down(e: PointerEvent) {
    if (e.button) return;
    drag = e;
    canvas.setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (!drag) return;
    turned = true;
    pose.az -= (e.clientX - drag.clientX) * 0.008;
    // The underside view stays below the bed, so a drag never flips it back on top.
    const [low, high] = preset === 'underside' ? [-1.45, -0.12] : [0.2, 1.53];
    pose.el = clamp(pose.el + (e.clientY - drag.clientY) * 0.007, low, high);
    drag = e;
    invalidate();
  }
  function up() {
    drag = null;
  }
  function wheel(e: WheelEvent) {
    // A plain scroll belongs to the page. A trackpad pinch arrives here as Ctrl and a scroll.
    if (!e.ctrlKey && !e.metaKey) return;
    e.preventDefault();
    pose.zoom = clamp(pose.zoom * Math.exp(-clamp(e.deltaY, -40, 40) * 0.006), 0.55, 24);
    invalidate();
  }
  const listening = new AbortController(),
    { signal } = listening;
  canvas.addEventListener('pointerdown', down, { signal });
  canvas.addEventListener('pointermove', move, { signal });
  canvas.addEventListener('pointerup', up, { signal });
  canvas.addEventListener('pointercancel', up, { signal });
  canvas.addEventListener('wheel', wheel, { passive: false, signal });
  function stop() {
    visible = false;
    api.animate = api.seen = undefined;
    cancelAnimationFrame(frame);
    resize.disconnect();
    observer.disconnect();
    listening.abort();
  }
  return api;
}

/** The interactive 3D plate. Throws when WebGL 2 is missing. */
export function studio(canvas: HTMLCanvasElement, onLost: () => void, dark: boolean, { grip = true, scale = true } = {}) {
  const gl = stage(canvas);
  const bed = plate(dark, grip, scale);
  /** All that is left of the plate when it is seen from below: its ruling, faint, at bed height. */
  const ghost: Item = {
    kind: 'flat',
    coat: 'glass',
    hidden: true,
    shape: ruling(Array.from({ length: BED_MM / 30 + 1 }, (_, i) => i * 30)),
    u: { uBase: light(dark ? BENCH.chamber.line : BENCH.light.line), uAlpha: dark ? 0.22 : 0.14 },
  };
  gl.add([...bed, ghost]);
  const above = lighting(dark, false),
    under = lighting(dark, true);
  const view = orbit(canvas, 2, (camera, below) => {
    // From below, the solid plate would hide the whole model.
    for (const item of bed) item.hidden = below;
    ghost.hidden = !below;
    gl.draw(camera, below ? under : above);
    view.seen?.(camera);
  });
  canvas.addEventListener('webglcontextlost', onLost);
  return Object.assign(view, {
    add: gl.add,
    updateShadows() {
      gl.updateShadows();
      view.invalidate(true);
    },
    stop: ((halt) => () => {
      halt();
      canvas.removeEventListener('webglcontextlost', onLost);
      gl.stop();
    })(view.stop),
  });
}
