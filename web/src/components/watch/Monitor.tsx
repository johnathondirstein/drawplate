import { U1Activity } from '../U1Activity';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { cameraDisplayMode } from '../../lib/preflight';
import { drawplateWorker, type GcodePreviewPayload } from '../../lib/drawplate';
import type { CameraStatusMeta, WatchStatusV2 } from '../../lib/watch';
import { later } from '../../lib/later';
import { Segments } from '../Inspector';
import { CameraGhostControls, CameraGhostOverlay, useCameraGhost } from './CameraGhostOverlay';
import { momentAt, type Moment } from './moments';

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

/** The 3D plate is fetched on its own, so the words and the buttons never wait for it. */
const PrintPlate = later(() => import('./PrintPlate').then((m) => m.PrintPlate));

/** What a print is made of, by head, when the file says so. */
const materialOf = (data: GcodePreviewPayload, { head }: Moment) =>
  data.meta.report.headPolymers[head - 1] ?? undefined;

/** The visitor's own file, as far as the printer says it has come. */
function OwnPrint({ data, status, slate }: { data: GcodePreviewPayload; status: WatchStatusV2; slate: boolean }) {
  const layer = status.layer ?? 0,
    head = status.activeHead ?? 0;
  const moment = useMemo(() => momentAt(data, layer, head), [data, layer, head]);
  return (
    <PrintPlate
      data={data}
      moment={moment}
      slate={slate}
      material={materialOf(data, moment)}
      label={`Your print up to layer ${layer}, drawn from its G-code. This is not a camera picture.`}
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
  const visible = useTabVisible();
  const canvas = useRef<HTMLCanvasElement>(null);
  const [state, set] = useState<'waiting' | 'shown' | 'failed'>('waiting');
  useEffect(() => {
    if (!visible) return;
    const controller = new AbortController();
    let timer = 0;
    async function next() {
      let picture: ImageBitmap | undefined;
      try {
        const res = await fetch(PICTURES.screen, { cache: 'no-store', signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]) });
        if (!res.ok) throw new Error('No screen');
        picture = await createImageBitmap(await res.blob());
        const el = canvas.current,
          c = el?.getContext('2d');
        if (controller.signal.aborted || !el || !c) return;
        // The server masks the address strip itself, or asks for it to be cut off here.
        const cut =
          res.headers.get('X-Drawplate-Mask') === 'client'
            ? Math.ceil(picture.height * SCREEN_MASK)
            : 0;
        el.width = picture.width;
        el.height = picture.height - cut;
        c.drawImage(picture, 0, -cut);
        set('shown');
        timer = window.setTimeout(next, STILL_MS);
      } catch {
        if (!controller.signal.aborted) {
          set('failed');
          timer = window.setTimeout(next, RETRY_MS);
        }
      } finally {
        picture?.close();
      }
    }
    void next();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [visible]);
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
  slate,
  status,
  sample: { data, failed },
  moment,
  ready,
  print,
  still,
  stopped,
}: {
  example: boolean;
  slate: boolean;
  status?: WatchStatusV2;
  sample: { data?: GcodePreviewPayload; failed?: boolean };
  /** How far the demo print has come. */
  moment?: Moment;
  /** Called once the demo print is on the page. */
  ready?: () => void;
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
  const [toolsOpen, setToolsOpen] = useState(() => ghost.wanted);
  const [picture, shows] = useState(false);
  const ghosting = chamber && ghost.wanted;
  const mine = useFilePrint(twin || ghosting ? print?.gcode : undefined);
  const ghostPrint = { data: mine.data, layer: status?.layer, activeHead: status?.activeHead, printing: status?.state === 'printing', picture, pictureAgeMs: status?.camera?.viewers ? status.camera.frameAgeMs : null };
  const drawn = example ? !failed : twin && !!mine.data && status?.layer != null;
  return (
    <figure className="monitor">
      {/* Its row is kept without it, because the switch to Undersides stands at the other end. */}
      {!example && (
        <div className="monitor-head">
          {live && <Segments label="Viewer" items={VIEWERS} value={view} set={pick} />}
        </div>
      )}
      {/* A drawing stands on the open page. Only a camera picture has a frame. */}
      <div className="monitor-frame" data-plate={(drawn && !stopped && !still) || undefined}>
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
          data && moment ? (
            <PrintPlate
              data={data}
              moment={moment}
              slate={slate}
              material={materialOf(data, moment)}
              label={`The demo print up to layer ${moment.layer}, drawn from its G-code. This is not a camera picture.`}
              ready={ready}
            />
          ) : (
            failed && <Words>The demo drawing could not load.</Words>
          )
        ) : !twin ? (
          <Camera camera={status?.camera} shows={shows} />
        ) : !print ? (
          <Words>Choose the sliced file you are printing to see it drawn layer by layer.</Words>
        ) : mine.data && status && status.layer == null ? (
          <Words>The printer does not say which layer it is on, so the print is not drawn.</Words>
        ) : mine.data && status ? (
          <OwnPrint data={mine.data} status={status} slate={slate} />
        ) : (
          mine.failed ? <Words>This file could not be drawn.</Words> : <U1Activity label="Drawing your print" />
        )}
        {chamber && picture && <CameraGhostOverlay ghost={ghost} print={ghostPrint} />}
        {live && screen && <Touchscreen />}
      </div>
      {twin && drawn && print?.matches && <p className="small muted">Drawn from your sliced file, not a camera picture.</p>}
      {(twin || ghosting) && print && !print.matches && (
        <p className="small muted">
          Drawn from {print.name}, not a camera picture. The printer does not report that name and size for this job, so
          check that it is the same print.
        </p>
      )}
      {live && (
        // It stays mounted while it is closed, because the drawing over the camera needs it.
        <details
          className="watch-fold"
          open={toolsOpen}
          onToggle={(e) => setToolsOpen((e.currentTarget as HTMLDetailsElement).open)}
        >
          <summary className="btn btn-raised">Picture tools</summary>
          <div className="stack">
            {chamber && <CameraGhostControls ghost={ghost} print={ghostPrint} hasFile={!!print} failed={mine.failed} />}
            <div className="monitor-tools">
              <button type="button" className="btn btn-quiet" onClick={() => showScreen(!screen)}>
                {screen ? 'Hide touchscreen' : 'Show touchscreen'}
              </button>
              {screen && (
                <p className="small muted">
                  The top strip with the network address is hidden. Some settings pages also show the
                  address in the middle of the screen, so look before you share a screenshot.
                </p>
              )}
            </div>
          </div>
        </details>
      )}
    </figure>
  );
}
