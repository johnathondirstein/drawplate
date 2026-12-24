import { U1Activity } from '../U1Activity';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { cameraDisplayMode } from '../../lib/preflight';
import { BED_MM, drawplateWorker, type GcodePreviewPayload } from '../../lib/drawplate';
import type { CameraStatusMeta, WatchStatusV2 } from '../../lib/watch';
import { Segments } from '../Inspector';
import { CameraGhostControls, CameraGhostOverlay, useCameraGhost } from './CameraGhostOverlay';

/**
 * Where the home server passes pictures on. All of them are read-only, and this page is one viewer
 * of the server's single stream, never a second connection to the printer.
 */
export const PICTURES = {
  stream: '/api/camera/stream',
  still: '/api/camera/snapshot',
  screen: '/api/camera/screen',
  recording: (run: string) => '/api/recorder/' + encodeURIComponent(run),
  recordingIndex: (run: string) => '/api/recorder/' + encodeURIComponent(run) + '/index.json',
};

const STILL_MS = 2000;
const RETRY_MS = 6000;
/** The strip of the touchscreen that shows the network address. */
const SCREEN_MASK = 0.12;

/* The example, drawn from its own G-code */

/** The engine sends seven numbers for each move, and a 1 in the last says nothing was printed. */
const isTravel = (a: Float32Array, i: number) => a[i + 6] === 1;

let sample: Promise<GcodePreviewPayload> | undefined;

/** The built-in four-head caddy, checked and unpacked by the engine once per visit. */
export function useSamplePrint(wanted: boolean) {
  const [state, set] = useState<{ data?: GcodePreviewPayload; failed?: boolean }>({});
  useEffect(() => {
    if (!wanted) return;
    let stale = false;
    sample ??= drawplateWorker
      .showcaseGcode('clean-four-head')
      .then(({ gcode }) =>
        drawplateWorker.previewGcode(new TextEncoder().encode(gcode), { preset: 'auto' }),
      );
    sample.then(
      (data) => {
        if (!stale) set({ data });
      },
      () => {
        sample = undefined;
        if (!stale) set({ failed: true });
      },
    );
    return () => {
      stale = true;
    };
  }, [wanted]);
  return state;
}

type Rgb = [number, number, number];
/** The example's four filaments, with charcoal lifted so it shows on a dark plate. */
const FILAMENTS: Rgb[] = [
  [140, 147, 158],
  [45, 212, 191],
  [232, 223, 206],
  [171, 146, 238],
];
const tint = ([r, g, b]: Rgb, by: number) => {
  const part = (v: number) => Math.round(Math.min(255, v * by));
  return `rgb(${part(r)} ${part(g)} ${part(b)})`;
};

const TURN = (28 * Math.PI) / 180,
  TILT = (40 * Math.PI) / 180;
/** The plate from the front, a little to one side and from above, with no perspective. */
function flatten(x: number, y: number, z: number): [number, number] {
  const back = y * Math.cos(TURN) - x * Math.sin(TURN);
  return [
    x * Math.cos(TURN) + y * Math.sin(TURN),
    -back * Math.sin(TILT) - z * Math.cos(TILT),
  ];
}

/** Draws every printed move up to `layer`, then says in the picture itself what it is. */
function drawPrint(
  c: CanvasRenderingContext2D,
  w: number,
  h: number,
  { segments: a, meta }: GcodePreviewPayload,
  layer: number,
  active: number,
  source: string,
) {
  const { layerZMm, layerSegmentOffsets: offsets } = meta;
  const top = Math.max(0, Math.min(layer, layerZMm.length));

  // The whole print sets the frame, so nothing moves while it grows.
  let minX = Infinity,
    maxX = -Infinity,
    minY = Infinity,
    maxY = -Infinity;
  for (let i = 0; i + 6 < a.length; i += 7) {
    if (isTravel(a, i)) continue;
    minX = Math.min(minX, a[i], a[i + 2]);
    maxX = Math.max(maxX, a[i], a[i + 2]);
    minY = Math.min(minY, a[i + 1], a[i + 3]);
    maxY = Math.max(maxY, a[i + 1], a[i + 3]);
  }
  if (minX > maxX) return;
  const height = layerZMm[layerZMm.length - 1] ?? 0;
  const corners = [minX, maxX].flatMap((x) =>
    [minY, maxY].flatMap((y) => [flatten(x, y, 0), flatten(x, y, height)]),
  );
  const left = Math.min(...corners.map((p) => p[0])),
    right = Math.max(...corners.map((p) => p[0])),
    high = Math.min(...corners.map((p) => p[1])),
    low = Math.max(...corners.map((p) => p[1]));
  const scale = Math.min((w * 0.84) / (right - left), (h * 0.72) / (low - high));
  const at = (x: number, y: number, z: number): [number, number] => {
    const [u, v] = flatten(x, y, z);
    return [w / 2 + (u - (left + right) / 2) * scale, h * 0.48 + (v - (high + low) / 2) * scale];
  };

  c.fillStyle = '#0d0f10';
  c.fillRect(0, 0, w, h);
  c.beginPath();
  for (const [x, y] of [
    [0, 0],
    [BED_MM, 0],
    [BED_MM, BED_MM],
    [0, BED_MM],
  ])
    c.lineTo(...at(x, y, 0));
  c.closePath();
  c.fillStyle = '#17191b';
  c.fill();
  c.strokeStyle = 'rgb(255 255 255 / 16%)';
  c.lineWidth = 1;
  c.stroke();
  c.beginPath();
  for (let mm = 10; mm < BED_MM; mm += 10) {
    c.moveTo(...at(mm, 0, 0));
    c.lineTo(...at(mm, BED_MM, 0));
    c.moveTo(...at(0, mm, 0));
    c.lineTo(...at(BED_MM, mm, 0));
  }
  c.strokeStyle = 'rgb(255 255 255 / 5%)';
  c.stroke();

  c.lineCap = 'round';
  c.lineJoin = 'round';
  let nozzle: { x: number; y: number; z: number } | undefined;
  for (let l = 0; l < top; l++) {
    const last = l === top - 1;
    const from = offsets[l] * 7,
      to = offsets[l + 1] * 7;
    for (let head = 0; head < 4; head++)
      for (const side of [0, 1]) {
        // Walls that run front to back sit in the shade, which is what makes the shape read.
        c.beginPath();
        let any = false;
        for (let i = from; i < to; i += 7) {
          if (isTravel(a, i) || a[i + 4] !== head) continue;
          const across = Math.abs(a[i + 2] - a[i]) >= Math.abs(a[i + 3] - a[i + 1]);
          if (across !== (side === 0)) continue;
          any = true;
          c.moveTo(...at(a[i], a[i + 1], layerZMm[l]));
          c.lineTo(...at(a[i + 2], a[i + 3], layerZMm[l]));
        }
        if (!any) continue;
        const shade = (side ? 0.62 : 0.84) * (0.7 + 0.3 * ((l + 1) / top));
        c.strokeStyle = tint(FILAMENTS[head], last ? (side ? 0.95 : 1.1) : shade);
        c.lineWidth = Math.max(1.2, 0.65 * scale);
        c.stroke();
      }
    if (!last) continue;
    for (let i = from; i < to; i += 7)
      if (!isTravel(a, i) && a[i + 4] === active - 1)
        nozzle = { x: a[i + 2], y: a[i + 3], z: layerZMm[l] };
  }

  const font = (weight: number, size: number) => `${weight} ${size}px 'Mona Sans', system-ui, sans-serif`;
  if (nozzle) {
    const [x, y] = at(nozzle.x, nozzle.y, nozzle.z);
    c.beginPath();
    c.moveTo(x, y - 1);
    c.lineTo(x - 6, y - 14);
    c.lineTo(x + 6, y - 14);
    c.closePath();
    c.fillStyle = tint(FILAMENTS[active - 1], 1.1);
    c.fill();
    c.fillStyle = '#f0f0ed';
    c.font = font(600, 14);
    c.textAlign = 'center';
    c.fillText('Head ' + active, x, y - 22);
  }

  c.textAlign = 'left';
  c.fillStyle = 'rgb(240 240 237 / 88%)';
  c.font = font(520, w < 480 ? 13 : 14);
  c.fillText(`Drawn from ${source}, not a camera`, 16, h - 16);
  if (w < 480) return;
  // A real 20 mm along the front of the plate, at the size it is drawn here.
  const bar = 20 * scale;
  c.fillStyle = 'rgb(240 240 237 / 72%)';
  c.fillRect(w - 16 - bar, h - 20, bar, 2);
  c.textAlign = 'right';
  c.fillText('20 mm', w - 24 - bar, h - 15);
}

function SampleView({
  data,
  status,
  own = false,
}: {
  data: GcodePreviewPayload;
  status: WatchStatusV2;
  /** The visitor's file, not the built-in example. */
  own?: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const layer = status.layer ?? 0,
    active = status.activeHead ?? 0;
  useEffect(() => {
    const el = canvas.current,
      c = el?.getContext('2d');
    if (!el || !c) return;
    const paint = () => {
      const w = el.clientWidth,
        h = el.clientHeight;
      if (!w || !h) return;
      const dense = Math.min(window.devicePixelRatio || 1, 2);
      el.width = Math.round(w * dense);
      el.height = Math.round(h * dense);
      c.setTransform(dense, 0, 0, dense, 0, 0);
      drawPrint(c, w, h, data, layer, active, own ? 'your sliced file' : 'demo G-code');
    };
    paint();
    const size = new ResizeObserver(paint);
    size.observe(el);
    return () => size.disconnect();
  }, [data, layer, active, own]);
  return (
    <canvas
      ref={canvas}
      className="monitor-picture"
      role="img"
      aria-label={`${own ? 'Your' : 'The demo'} print up to layer ${layer}, drawn from its G-code. This is not a camera picture.`}
    />
  );
}

const unpacked = new WeakMap<Uint8Array, Promise<GcodePreviewPayload>>();
/** A large file takes a while, so it is unpacked once, however often the drawing goes on and off. */
function unpack(gcode: Uint8Array) {
  let job = unpacked.get(gcode);
  if (!job) {
    job = drawplateWorker.previewGcode(gcode, { preset: 'auto' });
    unpacked.set(gcode, job);
    job.catch(() => unpacked.delete(gcode));
  }
  return job;
}

type FilePrint = { of?: Uint8Array; data?: GcodePreviewPayload; failed?: boolean };

/** The visitor's own sliced file, unpacked by the engine once they ask to see it. */
function useFilePrint(gcode: Uint8Array | undefined): FilePrint {
  const [state, set] = useState<FilePrint>({});
  useEffect(() => {
    if (!gcode) return;
    let stale = false;
    unpack(gcode).then(
      (data) => {
        if (!stale) set({ of: gcode, data });
      },
      () => {
        if (!stale) set({ of: gcode, failed: true });
      },
    );
    return () => {
      stale = true;
    };
  }, [gcode]);
  return gcode && state.of === gcode ? state : {};
}

/* The real printer */

const TWIN = 'Layer drawing',
  CHAMBER = 'Camera';
const VIEWERS = [TWIN, CHAMBER] as const;

function useTabVisible() {
  const [visible, set] = useState(() => !document.hidden);
  useEffect(() => {
    const change = () => set(!document.hidden);
    document.addEventListener('visibilitychange', change);
    return () => document.removeEventListener('visibilitychange', change);
  }, []);
  return visible;
}

interface Viewer {
  fail: () => void;
  /** Says when there is a picture on the page, and when it is gone again. */
  shows: (picture: boolean) => void;
}

/** A live stream keeps its connection until the address is gone, so leaving takes it away. */
function Stream({ fail, shows }: Viewer) {
  const img = useRef<HTMLImageElement>(null);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    const el = img.current;
    if (!el) return;
    el.src = PICTURES.stream + '?t=' + Date.now();
    // A multipart stream can deliver real frames without a final load event.
    const start = performance.now();
    const timer = window.setInterval(() => {
      if (el.naturalWidth > 0) {
        window.clearInterval(timer);
        setReady(true);
        shows(true);
      } else if (performance.now() - start > 10000) {
        window.clearInterval(timer);
        fail();
      }
    }, 100);
    return () => {
      window.clearInterval(timer);
      el.removeAttribute('src');
      shows(false);
    };
  }, []);
  return (
    <>
      <img ref={img} className="monitor-picture" hidden={!ready} alt="Live U1 camera" onError={fail} />
      {!ready && <U1Activity label="Connecting to the U1 camera" />}
    </>
  );
}

/** One picture every two seconds, for a camera that only gives stills. */
function Stills({ fail, shows }: Viewer) {
  const [url, set] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    let timer = 0,
      shown = '';
    async function next() {
      try {
        const res = await fetch(PICTURES.still, { cache: 'no-store', signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]) });
        const blob = await res.blob();
        if (controller.signal.aborted) return;
        if (!res.ok || !blob.type.startsWith('image/')) throw new Error('No picture');
        const old = shown;
        shown = URL.createObjectURL(blob);
        set(shown);
        // The old picture is still on the page until the new one is painted.
        if (old) window.setTimeout(() => URL.revokeObjectURL(old), 1000);
        timer = window.setTimeout(next, STILL_MS);
      } catch {
        if (!controller.signal.aborted) fail();
      }
    }
    void next();
    return () => {
      controller.abort();
      clearTimeout(timer);
      if (shown) URL.revokeObjectURL(shown);
      shows(false);
    };
    // `fail` only sets state, so a new copy of it does not restart the camera.
  }, []);
  return url ? (
    <img className="monitor-picture" src={url} alt="Your U1 a moment ago" onLoad={() => shows(true)} onError={fail} />
  ) : (
    <U1Activity label="Loading the first U1 picture" />
  );
}

const Words = ({ children }: { children: ReactNode }) => <p className="monitor-words">{children}</p>;

/** The live camera, or plain words about why there is no picture. Never a broken image. */
function Camera({ camera, shows }: { camera: CameraStatusMeta | null | undefined; shows: Viewer['shows'] }) {
  const visible = useTabVisible();
  const [failed, fail] = useState(false);
  useEffect(() => {
    if (!failed) return;
    const timer = setTimeout(() => fail(false), RETRY_MS);
    return () => clearTimeout(timer);
  }, [failed]);
  const mode = cameraDisplayMode(camera);
  if (mode === 'unsupported')
    return <Words>No camera picture from this printer. The readings below are live.</Words>;
  if (mode === 'offline')
    return <Words>The camera is offline. Drawplate keeps trying.</Words>;
  if (!visible) return <Words>Paused while this tab is in the background</Words>;
  if (failed && camera?.busyElsewhere)
    return <Words>Another Drawplate on this computer is showing the camera. Close it there to see it here.</Words>;
  if (failed) return <Words>The camera picture stopped. Trying again in a few seconds.</Words>;
  return mode === 'stream' ? (
    <Stream fail={() => fail(true)} shows={shows} />
  ) : (
    <Stills fail={() => fail(true)} shows={shows} />
  );
}

/** The printer's own touchscreen in a corner of the picture. */
function Touchscreen() {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [state, set] = useState<'waiting' | 'shown' | 'failed'>('waiting');
  useEffect(() => {
    const controller = new AbortController();
    let timer = 0;
    async function next() {
      try {
        const res = await fetch(PICTURES.screen, { cache: 'no-store', signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]) });
        if (!res.ok) throw new Error('No screen');
        const picture = await createImageBitmap(await res.blob());
        const el = canvas.current,
          c = el?.getContext('2d');
        if (controller.signal.aborted || !el || !c) return picture.close();
        // The server masks the address strip itself, or asks for it to be cut off here.
        const cut =
          res.headers.get('X-Drawplate-Mask') === 'client'
            ? Math.ceil(picture.height * SCREEN_MASK)
            : 0;
        el.width = picture.width;
        el.height = picture.height - cut;
        c.drawImage(picture, 0, -cut);
        picture.close();
        set('shown');
        timer = window.setTimeout(next, STILL_MS);
      } catch {
        if (!controller.signal.aborted) set('failed');
      }
    }
    void next();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, []);
  return (
    <div className="monitor-screen" data-state={state}>
      {state === 'waiting' && <U1Activity compact label="Reading the U1 screen" />}
      {state === 'failed' && <p>The touchscreen picture is not available.</p>}
      <canvas
        ref={canvas}
        hidden={state !== 'shown'}
        role="img"
        aria-label="The touchscreen of your U1"
      />
    </div>
  );
}

/* The frame */

export function Monitor({
  example,
  status,
  sample: { data, failed },
  print,
  still,
  stopped,
}: {
  example: boolean;
  status?: WatchStatusV2;
  sample: { data?: GcodePreviewPayload; failed?: boolean };
  /** The sliced file the visitor chose, for a live printer. */
  print?: { gcode: Uint8Array; name: string; matches: boolean };
  /** A saved picture picked on the timeline. */
  still?: { url: string; layer: number };
  /** Why there is nothing to watch, when there is not. */
  stopped?: string;
}) {
  const [screen, showScreen] = useState(false);
  const [lost, lose] = useState('');
  const live = !example && !stopped && !!status;
  const [picked, pick] = useState<(typeof VIEWERS)[number]>();
  const hasCamera = cameraDisplayMode(status?.camera) !== 'unsupported';
  const view = picked ?? (!hasCamera && print ? TWIN : CHAMBER);
  const twin = live && !still && view === TWIN;
  const chamber = live && !still && hasCamera && view === CHAMBER;
  const ghost = useCameraGhost();
  const [picture, shows] = useState(false);
  const ghosting = chamber && ghost.wanted;
  const mine = useFilePrint(twin || ghosting ? print?.gcode : undefined);
  const ghostPrint = { data: mine.data, layer: status?.layer, activeHead: status?.activeHead, printing: status?.state === 'printing', picture, pictureAgeMs: status?.camera?.viewers ? status.camera.frameAgeMs : null };
  return (
    <figure className="monitor">
      {live && (
        <div className="monitor-head">
          <Segments label="Viewer" items={VIEWERS} value={view} set={pick} />
        </div>
      )}
      <div className="monitor-frame">
        {stopped ? (
          <Words>{stopped}</Words>
        ) : still ? (
          lost === still.url ? (
            <Words>This saved picture could not be opened.</Words>
          ) : (
            <img
              className="monitor-picture"
              src={still.url}
              alt={`Saved picture from layer ${still.layer}`}
              onError={() => lose(still.url)}
            />
          )
        ) : example ? (
          data && status ? (
            <SampleView data={data} status={status} />
          ) : (
            failed ? <Words>The demo drawing could not load.</Words> : <U1Activity label="Drawing the demo print" />
          )
        ) : !twin ? (
          <Camera camera={status?.camera} shows={shows} />
        ) : !print ? (
          <Words>Choose the sliced file you are printing to see it drawn layer by layer.</Words>
        ) : mine.data && status && status.layer == null ? (
          <Words>The printer does not say which layer it is on, so the print is not drawn.</Words>
        ) : mine.data && status ? (
          <SampleView data={mine.data} status={status} own />
        ) : (
          mine.failed ? <Words>This file could not be drawn.</Words> : <U1Activity label="Drawing your print" />
        )}
        {chamber && picture && <CameraGhostOverlay ghost={ghost} print={ghostPrint} />}
        {live && screen && <Touchscreen />}
      </div>
      {(twin || ghosting) && print && !print.matches && (
        <p className="small muted">
          Drawn from {print.name}. The printer does not report that name and size for this job, so
          check that it is the same print.
        </p>
      )}
      {chamber && <CameraGhostControls ghost={ghost} print={ghostPrint} hasFile={!!print} failed={mine.failed} />}
      {live && (
        <div className="monitor-tools">
          <button
            type="button"
            className="btn btn-quiet"
            onClick={() => showScreen(!screen)}
          >
            {screen ? 'Hide touchscreen' : 'Show touchscreen'}
          </button>
          {screen && (
            <p className="small muted">
              The top strip with the network address is hidden. Some settings pages also show the
              address in the middle of the screen, so look before you share a screenshot.
            </p>
          )}
        </div>
      )}
    </figure>
  );
}
