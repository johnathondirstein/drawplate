import { U1Activity } from '../U1Activity';
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react';
import { publishedWords, REAL_PEEL_PROOF } from '../../data/peelProof';
import {
  analyzeSurface,
  CLEAR_RATIO,
  compareRelief,
  findResidue,
  heatColor,
  INSET_MM,
  magnify,
  MAX_CLIPPED_PCT,
  MAX_EDGE_MM,
  MIN_PHOTO_PX_PER_MM,
  RECESS_MM,
  RELIEF_FLOOR_PCT,
  RELIEF_SCALE_PCT,
  reliefMap,
  WALL_INSET_MM,
  type Corners,
  type Point,
  type ResidueResult,
  type RgbaImage,
  type SurfaceResult,
} from '../../lib/peel';
import { peelSample, SAMPLE_CORNERS, SAMPLE_LABEL, SAMPLE_RELEASE_HEX } from '../../lib/peelSample';
import {
  bindFile,
  buildPrintReceipt,
  telemetryFrom,
  type ReceiptParts,
} from '../../lib/printReceipt';
import { leftWords, NO_COLOR, releaseColor, type PeelPhotos } from '../../lib/releaseColor';
import type { PeelAnalysisResult } from '../../lib/watch';
import { Segments, StateIcon } from '../Inspector';
import { PICTURES } from './Monitor';
import { CloseView, LOUPE_MM, PhotoView, quarterTurns, toCanvas, type Paint } from './PeelPhoto';
import { peelVerdict, ProofCard, ReceiptVerifier, residueWords } from './ProofCard';

type Origin = PeelAnalysisResult['origin'];
/** `proof` marks a photo of the real print that comes with this page. */
type Slot = { image: RgbaImage; corners: Corners; origin: Origin; proof?: boolean };
type Side = 'a' | 'b';
type Slots = Partial<Record<Side, Slot>>;

const LOOKS = ['Photo', 'Close-up', 'Texture', 'Leftover filament', 'Corners'] as const;
type Look = (typeof LOOKS)[number];

/** A larger photo is scaled down to this first. It still leaves far more detail than is needed. */
const MAX_SIDE_PX = 3200;
/* Getting photos in */

const HEIC = "This browser can't open that photo. Save it as a JPG and try again.";
const isHeic = (file: File) => /hei[cf]/i.test(file.type) || /\.hei[cf]$/i.test(file.name);

/** Pixels of a photo, or an error whose message is written for the reader. */
async function readPhoto(blob: Blob, heic = false): Promise<RgbaImage> {
  let picture: ImageBitmap;
  try {
    picture = await createImageBitmap(blob);
  } catch {
    throw new Error(heic ? HEIC : "That photo can't be opened. Try a JPG or PNG.");
  }
  try {
    const share = Math.min(1, MAX_SIDE_PX / Math.max(picture.width, picture.height));
    const canvas = document.createElement('canvas');
    canvas.width = Math.round(picture.width * share);
    canvas.height = Math.round(picture.height * share);
    const c = canvas.getContext('2d', { willReadFrequently: true });
    if (!c) throw new Error('This browser cannot measure photos.');
    c.imageSmoothingQuality = 'high';
    c.drawImage(picture, 0, 0, canvas.width, canvas.height);
    return c.getImageData(0, 0, canvas.width, canvas.height);
  } finally {
    picture.close();
  }
}

/** Four markers in the middle of a new photo, in the shape of the recess. */
function firstCorners({ width, height }: RgbaImage): Corners {
  const w = Math.min(width * 0.6, (height * 0.6 * RECESS_MM.width) / RECESS_MM.height);
  const h = (w * RECESS_MM.height) / RECESS_MM.width;
  const left = (width - w) / 2,
    top = (height - h) / 2;
  return [
    { x: left, y: top },
    { x: left + w, y: top },
    { x: left + w, y: top + h },
    { x: left, y: top + h },
  ];
}

function sampleSlots(): Slots {
  const { a, b } = peelSample();
  const slot = (image: RgbaImage): Slot => ({ image, corners: SAMPLE_CORNERS, origin: 'simulated' });
  return { a: slot(a), b: slot(b) };
}

const isSample = ({ a, b }: Slots) => a?.origin === 'simulated' || b?.origin === 'simulated';
const isProof = ({ a, b }: Slots) => !!(a?.proof || b?.proof);

/* Drawing pixels */

/** A whole photo, for placing its corners. */
function Pixels({ image, label }: { image: RgbaImage; label: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const el = canvas.current,
      c = el?.getContext('2d');
    if (!el || !c) return;
    el.width = image.width;
    el.height = image.height;
    c.drawImage(toCanvas(image), 0, 0);
  }, [image]);
  return <canvas ref={canvas} role="img" aria-label={label} />;
}

function heatImage({ crop, field }: Extract<SurfaceResult, { ok: true }>): RgbaImage {
  const { width, height } = crop;
  const data = new Uint8ClampedArray(width * height * 4);
  reliefMap(field, width, height).forEach((pct, i) => data.set([...heatColor(pct), 255], i * 4));
  return { width, height, data };
}

/* Placing the corners */

const CORNER_NAMES = ['Top left', 'Top right', 'Bottom right', 'Bottom left'];
const MOVES: Record<string, [number, number] | undefined> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

function CornerMarkers({
  name,
  slot: { image, corners },
  move,
}: {
  name: string;
  slot: Slot;
  move: (corners: Corners) => void;
}) {
  const { width, height } = image;
  const place = (index: number, x: number, y: number) => {
    const next = corners.slice() as Corners;
    next[index] = {
      x: Math.max(0, Math.min(width, x)),
      y: Math.max(0, Math.min(height, y)),
    };
    move(next);
  };
  const drag = (index: number) => (e: ReactPointerEvent<SVGGElement>) => {
    const box = e.currentTarget.ownerSVGElement?.getBoundingClientRect();
    if (!box || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
    place(
      index,
      ((e.clientX - box.left) / box.width) * width,
      ((e.clientY - box.top) / box.height) * height,
    );
  };
  const nudge = (index: number) => (e: KeyboardEvent) => {
    const way = MOVES[e.key];
    if (!way) return;
    e.preventDefault();
    const step = e.shiftKey ? 10 : 1;
    place(index, corners[index].x + way[0] * step, corners[index].y + way[1] * step);
  };
  // Sized from the photo, so a marker is as easy to grab on a large one.
  const size = width / 40;
  return (
    <svg className="peel-over" viewBox={`0 0 ${width} ${height}`}>
      <polygon
        className="corner-frame"
        points={corners.map((p) => p.x + ',' + p.y).join(' ')}
        vectorEffect="non-scaling-stroke"
      />
      {corners.map(({ x, y }, i) => (
        <g
          key={i}
          className="corner"
          transform={`translate(${x} ${y})`}
          tabIndex={0}
          role="button"
          aria-label={`${CORNER_NAMES[i]} corner of ${name}, at ${Math.round(x)}, ${Math.round(y)}. Arrow keys move it 1 pixel, with Shift 10.`}
          onKeyDown={nudge(i)}
          onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
          onPointerMove={drag(i)}
        >
          {/* 44 px across on a 375 px phone, where the photo takes the full width. */}
          <circle r={size * 2.7} fill="transparent" />
          <circle className="corner-ring" r={size} vectorEffect="non-scaling-stroke" />
          <path
            className="corner-cross"
            d={`M${-size / 2} 0H${size / 2}M0 ${-size / 2}V${size / 2}`}
            vectorEffect="non-scaling-stroke"
          />
        </g>
      ))}
    </svg>
  );
}

/* One surface */

/** Measures a photo again a moment after its corners stop moving. */
function useSurface(slot: Slot | undefined): SurfaceResult | undefined {
  const [done, set] = useState<{ image: RgbaImage; result: SurfaceResult }>();
  useEffect(() => {
    if (!slot) return;
    const timer = setTimeout(
      () => set({ image: slot.image, result: analyzeSurface(slot.image, slot.corners) }),
      120,
    );
    return () => clearTimeout(timer);
  }, [slot]);
  return slot && done?.image === slot.image ? done.result : undefined;
}

function Shot({
  side,
  slot,
  loading,
  result,
  residue,
  look,
  loupe,
  moveLoupe,
  moveCorners,
  add,
  edge,
  most,
}: {
  side: Side;
  slot?: Slot;
  /** The real print photos are on their way. */
  loading: boolean;
  result?: SurfaceResult;
  residue?: ResidueResult;
  look: Look;
  loupe: Point;
  moveLoupe: (to: Point) => void;
  moveCorners: (corners: Corners) => void;
  add: () => void;
  /** Where the other half of a shared photo starts. */
  edge?: { left?: number; right?: number };
  /** The larger of the two numbers, so both bars share one scale. Unset hides the number. */
  most?: number;
}) {
  const name = side === 'a' ? 'A' : 'B';
  const madeUp = slot?.origin === 'simulated';
  const measured = result?.ok ? result : undefined;
  const paint = useMemo<Paint | undefined>(() => {
    if (!measured) return undefined;
    if (look === 'Texture') return { kind: 'heat', map: heatImage(measured) };
    if (look !== 'Leftover filament' || !residue) return undefined;
    const { width, height } = measured.crop;
    return { kind: 'left', mask: residue.mask, width, height };
  }, [measured, residue, look]);
  const turns = slot ? quarterTurns(slot.corners) : 0;
  // Turned on its side, the close up needs more along the recess to show as much across the screen.
  const span = turns % 2 ? (LOUPE_MM * RECESS_MM.width) / RECESS_MM.height : LOUPE_MM;
  const close = useMemo(
    () =>
      look === 'Close-up' && slot && measured
        ? magnify(slot.image, slot.corners, loupe, span, 640)
        : undefined,
    [look, slot, measured, loupe, span],
  );
  const caption = !slot
    ? loading
      ? 'Loading'
      : 'Nothing here yet'
    : madeUp
      ? side === 'a'
        ? 'Same material'
        : 'Release layer'
      : slot.proof
        ? side === 'a'
          ? 'PLA supports'
          : 'PETG release layer'
        : slot.origin === 'u1-bed'
          ? 'From the U1 camera'
          : 'Your photo';
  // A photo that cannot be measured always shows its corners, because that is where the fix is.
  const placing = !!slot && (look === 'Corners' || (!!result && !result.ok));
  const wait = (label: string) => <div className="peel-view ghost" role="status" aria-label={label} />;
  return (
    <div className="peel-shot" role="group" aria-label={`${name}, ${caption}`}>
      <div className={'peel-frame' + (placing ? ' placing' : '')}>
        {!slot ? (
          loading ? (
            wait(`Loading ${name}`)
          ) : (
            <button type="button" className="peel-view peel-empty" onClick={add}>
              Add photo {name}
            </button>
          )
        ) : placing ? (
          <div className="peel-whole">
            <Pixels image={slot.image} label={`Photo ${name}`} />
            <CornerMarkers name={name} slot={slot} move={moveCorners} />
          </div>
        ) : !measured ? (
          wait(`Measuring ${name}`)
        ) : look === 'Close-up' ? (
          <div className="peel-view">
            {close && (
              <CloseView image={close} span={span} turns={turns} at={loupe} move={moveLoupe} label={name} />
            )}
          </div>
        ) : (
          <div className="peel-view">
            <PhotoView
              image={slot.image}
              corners={slot.corners}
              edge={edge}
              tight={madeUp}
              paint={paint}
              label={
                look === 'Texture'
                  ? `Texture map of ${name}, on its photo. Brighter shows more contrast.`
                  : look === 'Leftover filament'
                    ? `Leftover release filament found on ${name}. The rest of the photo is gray.`
                    : `Underside ${name}: ${caption}`
              }
            />
          </div>
        )}
        {madeUp && <p className="peel-made-up">{SAMPLE_LABEL}</p>}
        {(slot || loading) && (
          <p className="peel-name">
            <strong>{name}</strong> {caption}
          </p>
        )}
      </div>
      {most !== undefined && measured && (
        <div className="peel-number">
          <p className="hero-number">
            {measured.metrics.relief.toFixed(1)}% <span>image texture</span>
          </p>
          <svg viewBox="0 0 100 8" preserveAspectRatio="none" aria-hidden="true">
            <rect className="peel-track" width="100" height="8" />
            <rect className="peel-fill" width={(100 * measured.metrics.relief) / most} height="8" />
          </svg>
        </div>
      )}
    </div>
  );
}

/** The fixed scale of the relief map, drawn from the same colors. */
function HeatKey() {
  const steps = 30;
  return (
    <div className="heat-key small muted number">
      <span>0%</span>
      <svg width="160" height="10" aria-hidden="true">
        {Array.from({ length: steps }, (_, i) => (
          <rect
            key={i}
            x={(i * 160) / steps}
            width={160 / steps + 0.5}
            height="10"
            fill={`rgb(${heatColor((i / (steps - 1)) * RELIEF_SCALE_PCT).join(' ')})`}
          />
        ))}
      </svg>
      <span>{RELIEF_SCALE_PCT}% relief</span>
    </div>
  );
}

/* The numbers */

function Numbers({
  results,
  residues,
  releaseHex,
}: {
  results: Partial<Record<Side, SurfaceResult>>;
  residues: Partial<Record<Side, ResidueResult>>;
  releaseHex: string;
}) {
  const cell = (side: Side, read: (m: Extract<SurfaceResult, { ok: true }>['metrics']) => string) => {
    const result = results[side];
    return result?.ok ? read(result.metrics) : 'Not measured';
  };
  const left = (side: Side) => leftWords(residues[side], releaseHex);
  const rows: [string, string, string][] = [
    ['Texture (relief)', ...pair((m) => m.relief.toFixed(1) + '%')],
    ['Edges', ...pair((m) => m.edges.toFixed(1) + '%')],
    ['Patchiness', ...pair((m) => m.patchiness.toFixed(1) + '%')],
    ['Release filament', left('a'), left('b')],
    ['Photo detail', ...pair((m) => m.pxPerMm.toFixed(0) + ' px per mm')],
    [
      'Sharpest edge',
      ...pair((m) =>
        m.edgeWidthMm === undefined ? 'No edge to judge focus' : m.edgeWidthMm.toFixed(2) + ' mm',
      ),
    ],
  ];
  function pair(read: Parameters<typeof cell>[1]): [string, string] {
    return [cell('a', read), cell('b', read)];
  }
  return (
    <div className="table-frame">
      <table className="data">
        <thead>
          <tr>
            <th scope="col">Measured</th>
            <th scope="col">A</th>
            <th scope="col">B</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(([name, a, b]) => (
            <tr key={name}>
              <th scope="row">{name}</th>
              <td>{a}</td>
              <td>{b}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** Every number and limit on this page, closed until someone asks. */
function Method({ numbers, print }: { numbers: ReactNode; print?: ReactNode }) {
  return (
    <section className="peel-method" aria-labelledby="peel-method-title">
      <h2 id="peel-method-title">How we measured this</h2>
      <details>
        <summary className="btn btn-raised">Show every number and its limits</summary>
        {numbers}
      <div className="formula stack">
        <p>
          This measures image texture: how uneven a surface looks in a photo under one light. It is
          not roughness, not a depth in millimeters and not a peel force. Use the same light, angle and filament for both photos.
        </p>
        {print}
        <p>
          The four corners straighten the photo to {RECESS_MM.width} × {RECESS_MM.height} mm at 8
          pixels per mm. Pixels become linear light Y, then the average and any even slope of the
          light are divided out. That is why a darker photo of the same part gives the same number.
        </p>
        <pre className="mono">
          {'ratio  = blur(Y, 0.125 mm) / blur(Y, 1 mm) - 1\n' +
            'relief = 100 × standard deviation of ratio\n' +
            'edges  = share of the surface where ratio changes by 0.1 in 0.5 mm\n' +
            'patchiness = the same as relief, with 1.5 mm and 6 mm'}
        </pre>
        <p>
          The outer {WALL_INSET_MM} mm beside each 12 mm bridge leg and {INSET_MM} mm along the open
          sides are left out of the surface averages, because the legs throw a shadow there under
          indoor light. Release filament checks inside the recess with a 0.5 mm perimeter margin.
          Two surfaces need a relief ratio of {CLEAR_RATIO} or more before Drawplate calls a
          difference, and relief under {RELIEF_FLOOR_PCT}% counts as {RELIEF_FLOOR_PCT}%.
        </p>
        <p>
          Release filament is any spot of at least 0.05 mm² within 30 degrees of the hue you picked,
          with enough color and a CIEDE2000 difference of 10 or more from the part.
        </p>
        <p>
          A photo is refused under {MIN_PHOTO_PX_PER_MM} pixels per mm, when its sharpest edge is
          wider than {MAX_EDGE_MM} mm, or when more than {MAX_CLIPPED_PCT}% of it is pure white or
          black.
        </p>
      </div>
      </details>
    </section>
  );
}

/* The page */

export type PeelJob = Omit<ReceiptParts, 'peel' | 'stills'>;

/** The photos that come with this page show our own print, so they never carry your file or U1. */
const UNBOUND_JOB: PeelJob = {
  gcode: { receipt: null, archiveSha256: null },
  binding: bindFile(undefined, undefined),
  telemetry: telemetryFrom([]),
};

export function PeelLab({
  views,
  job,
  canCapture,
  dropped,
  setExample,
}: {
  /** The switch between the printer and the undersides. */
  views: ReactNode;
  /** What the rest of the page knows about the print. It goes into the receipt. */
  job: PeelJob;
  /** The U1 has a camera this page can take one picture from. */
  canCapture: boolean;
  /** Files dropped anywhere on the page. A new list each time. */
  dropped?: File[];
  setExample: (example: boolean) => void;
}) {
  const real = REAL_PEEL_PROOF;
  const [slots, setSlots] = useState<Slots>(() => (real ? {} : sampleSlots()));
  const [loadingReal, setLoadingReal] = useState(!!real);
  const [look, setLook] = useState<Look>('Photo');
  const [loupe, moveLoupe] = useState<Point>({ x: 14, y: 12 });
  const [picked, pick] = useState<Partial<Record<PeelPhotos, string>>>({});
  const [problem, setProblem] = useState('');
  const [receiptFile, checkReceipt] = useState<File>();
  const input = useRef<HTMLInputElement>(null);
  const kept = useRef<HTMLElement>(null);
  const [capturing, setCapturing] = useState(false);
  const captureRequest = useRef<AbortController | null>(null);
  const realRequest = useRef<AbortController | null>(null);

  const example = isSample(slots);
  const showingReal = isProof(slots);
  const photos: PeelPhotos = example ? 'sample' : showingReal ? 'proof' : 'own';
  const releaseHex = releaseColor(photos, picked, {
    sample: SAMPLE_RELEASE_HEX,
    proof: real?.releaseHex ?? SAMPLE_RELEASE_HEX,
  });
  useEffect(() => setExample(example), [example, setExample]);

  function dropReal() {
    realRequest.current?.abort();
    realRequest.current = null;
    setLoadingReal(false);
  }

  function cancelCapture() {
    captureRequest.current?.abort();
    captureRequest.current = null;
    setCapturing(false);
  }
  useEffect(() => {
    if (!canCapture) cancelCapture();
    return () => captureRequest.current?.abort();
  }, [canCapture]);

  /** Photos fill A, then B. The sample and the real print make room, so neither is mixed with yours. */
  function add(photos: { image: RgbaImage; origin: Origin }[]) {
    if (!photos.length) return;
    dropReal();
    setSlots((old) => {
      const next: Slots = isSample(old) || isProof(old) ? {} : old;
      const [first, second] = photos.map(
        ({ image, origin }): Slot => ({ image, origin, corners: firstCorners(image) }),
      );
      if (second) return { a: first, b: second };
      return next.a ? { ...next, b: first } : { ...next, a: first };
    });
    setLook('Corners');
  }

  const choiceSeq = useRef(0);

  async function open(files: File[]) {
    const seq = ++choiceSeq.current;
    setProblem('');
    const isReceipt = (f: File) => /\.json$/i.test(f.name) || f.type === 'application/json';
    const [receipt, ...spare] = files.filter(isReceipt);
    if (receipt) checkReceipt(receipt);
    const photos = files.filter((f) => !isReceipt(f));
    const ignored = [...spare, ...photos.slice(2)];
    if (ignored.length)
      setProblem(
        `${ignored.length} ${ignored.length === 1 ? 'file was' : 'files were'} ignored: ${ignored.map((f) => f.name).join(', ')}. Use one receipt and up to two photos.`,
      );
    if (!photos.length) return;
    cancelCapture();
    try {
      const read = await Promise.all(photos.slice(0, 2).map((file) => readPhoto(file, isHeic(file))));
      if (choiceSeq.current !== seq) return;
      add(read.map((image) => ({ image, origin: 'photo' })));
    } catch (error) {
      if (choiceSeq.current === seq) setProblem((error as Error).message);
    }
  }
  const latest = useRef(open);
  latest.current = open;
  useEffect(() => {
    if (dropped?.length) void latest.current(dropped);
  }, [dropped]);

  async function capture() {
    if (!canCapture || captureRequest.current) return;
    choiceSeq.current += 1;
    const request = new AbortController();
    captureRequest.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(10_000)]);
    setCapturing(true);
    setProblem('');
    try {
      const res = await fetch(PICTURES.still, { cache: 'no-store', signal });
      if (!res.ok) throw new Error();
      const image = await readPhoto(await res.blob());
      signal.throwIfAborted();
      add([{ image, origin: 'u1-bed' }]);
    } catch {
      if (!request.signal.aborted)
        setProblem('The U1 did not send a picture. Check that its camera is on, then try again.');
    } finally {
      if (captureRequest.current === request) {
        captureRequest.current = null;
        setCapturing(false);
      }
    }
  }

  function showSample() {
    cancelCapture();
    setSlots(sampleSlots());
    pick(({ sample: _, ...rest }) => rest);
    setLook('Photo');
  }

  /** On opening there is nothing else to show, so a failure there falls back to the sample. */
  async function openReal(opening = false) {
    if (!real) return;
    cancelCapture();
    realRequest.current?.abort();
    const request = new AbortController();
    realRequest.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(10_000)]);
    setLoadingReal(true);
    setProblem('');
    try {
      const [a, b] = await Promise.all(
        [real.a, real.b].map(async ({ src, corners }): Promise<Slot> => {
          const res = await fetch(import.meta.env.BASE_URL + src, { signal });
          if (!res.ok) throw new Error();
          const image = await readPhoto(await res.blob());
          return { image, corners, origin: 'photo', proof: true };
        }),
      );
      signal.throwIfAborted();
      setSlots({ a, b });
      pick(({ proof: _, ...rest }) => rest);
      setLook('Photo');
    } catch {
      if (request.signal.aborted) return;
      request.abort(); // Stop the other photo too.
      if (opening) showSample();
      setProblem(
        opening
          ? 'The real print photos could not load, so this is the simulated sample. Check your connection, then try again.'
          : 'The print photos could not load. Check your connection, then try again.',
      );
    }
    realRequest.current = null;
    setLoadingReal(false);
  }
  // The cleanup makes a load that is still running count for nothing, also in StrictMode.
  useEffect(() => {
    void openReal(true);
    return () => realRequest.current?.abort();
  }, []);

  const a = useSurface(slots.a),
    b = useSurface(slots.b);
  const residueA = useMemo(() => (a?.ok ? findResidue(a.crop, releaseHex) : undefined), [a, releaseHex]),
    residueB = useMemo(() => (b?.ok ? findResidue(b.crop, releaseHex) : undefined), [b, releaseHex]);

  const origin: Origin = example
    ? 'simulated'
    : [slots.a, slots.b].some((s) => s?.origin === 'u1-bed')
      ? 'u1-bed'
      : 'photo';
  const crops = useMemo(() => {
    const png = (result?: SurfaceResult) =>
      result?.ok ? toCanvas(result.crop).toDataURL('image/png').split(',')[1] : undefined;
    return { a: png(a), b: png(b) };
  }, [a, b]);
  const peel = useMemo<PeelAnalysisResult | null>(
    () =>
      a?.ok && b?.ok && crops.a && crops.b
        ? {
            method: 'drawplate.peel/v1',
            origin,
            a: { ...a.metrics, cropPngBase64: crops.a },
            b: { ...b.metrics, cropPngBase64: crops.b },
            residue: residueB?.metrics ?? null,
          }
        : null,
    [a, b, crops, origin, residueB],
  );
  const receipt = useMemo(
    () =>
      peel
        ? buildPrintReceipt({ ...(showingReal ? UNBOUND_JOB : job), stills: [], peel })
        : undefined,
    [job, peel, showingReal],
  );

  // A receipt can be dropped anywhere, so bring its answer into view.
  useEffect(() => {
    if (receiptFile) kept.current?.scrollIntoView();
  }, [receiptFile]);

  const refused = (a && !a.ok) || (b && !b.ok);
  const pair = !!slots.a && !!slots.b;
  /* Your own photos, with the markers still to be put where they belong. A new photo starts with
     them in its middle, so a refusal there is not yet the answer about the photo. */
  const aiming = photos === 'own' && look === 'Corners';
  const finding = (result: PeelAnalysisResult) => {
    const { ratio, rougher } = compareRelief(result.a.relief, result.b.relief);
    // The real print's two sides have names. Anyone else's photos are A and B.
    return showingReal && rougher === 'a'
      ? `Normal supports left ${ratio.toFixed(1)}\u00a0times the texture`
      : peelVerdict(result);
  };
  const headline = loadingReal
    ? 'Loading real U1 print photos'
    : aiming
      ? `Put the four markers on ${pair ? 'each' : 'the'} recess`
      : refused
        ? 'A photo needs another try'
        : !pair
          ? 'Add the other photo to compare'
          : peel
            ? finding(peel)
            : 'Measuring';
  const lead =
    loadingReal || showingReal
      ? 'Measured in one photo of two bridges from my own U1.'
      : example
        ? 'A made-up demo, not photos of a print.'
        : pair && !aiming && !refused
          ? 'Use the same light, angle and filament for both.'
          : 'Photograph the recess under the bridge, straight on and in soft light.';
  const most = Math.max(a?.ok ? a.metrics.relief : 0, b?.ok ? b.metrics.relief : 0, 0.1);
  /** Halfway between the two recesses of the one real photo. */
  const seam =
    slots.a?.proof && slots.b?.proof
      ? (Math.max(...slots.a.corners.map((p) => p.x)) + Math.min(...slots.b.corners.map((p) => p.x))) / 2
      : undefined;
  const shot = (side: Side, result?: SurfaceResult, residue?: ResidueResult) => (
    <Shot
      side={side}
      slot={slots[side]}
      loading={loadingReal}
      result={result}
      residue={residue}
      look={look}
      loupe={loupe}
      moveLoupe={moveLoupe}
      moveCorners={(corners) =>
        setSlots((old) => {
          const slot = old[side];
          return slot ? { ...old, [side]: { ...slot, corners } } : old;
        })
      }
      add={() => input.current?.click()}
      edge={seam === undefined ? undefined : side === 'a' ? { right: seam } : { left: seam }}
      // Your own numbers wait until the markers are where you want them.
      most={photos === 'own' && look === 'Corners' ? undefined : most}
    />
  );
  return (
    <div className="peel-lab">
      <div className="peel-hero idea">
        <div className="peel-title">
          <h1 aria-live="polite">
            {loadingReal || headline === 'Measuring' ? <U1Activity compact label={headline} /> : headline}
          </h1>
          {example && (
            <span className="pill" role="status">
              Demo
            </span>
          )}
        </div>
        <div className="peel-views">{views}</div>
        <p className="lead">{lead}</p>
        <div className="peel-actions">
          {real && !showingReal && !loadingReal && (
            <button
              type="button"
              className="page-link"
              onClick={() => {
                choiceSeq.current += 1;
                void openReal();
              }}
            >
              Show real prints
            </button>
          )}
          {!example && (
            <button
              type="button"
              className="page-link"
              onClick={() => {
                choiceSeq.current += 1;
                dropReal();
                showSample();
                setProblem('');
              }}
            >
              Show simulated sample
            </button>
          )}
          {canCapture && (
            <button
              type="button"
              className="btn btn-raised btn-large"
              disabled={capturing}
              aria-busy={capturing}
              onClick={() => void capture()}
            >
              {capturing ? <U1Activity compact label="Taking a picture" /> : 'Take U1 photo'}
            </button>
          )}
          <button
            type="button"
            className={'btn btn-large ' + (aiming && peel ? 'btn-raised' : 'btn-primary')}
            onClick={() => input.current?.click()}
          >
            Choose photos
          </button>
          {aiming && peel && (
            <button type="button" className="btn btn-primary btn-large" onClick={() => setLook('Photo')}>
              Show the result
            </button>
          )}
          <input
            type="file"
            hidden
            multiple
            ref={input}
            accept="image/*,.heic,.heif"
            aria-label="Choose one or two photos"
            onChange={(e) => {
              void open([...(e.target.files ?? [])]);
              e.target.value = '';
            }}
          />
        </div>
        {problem && (
          <p className="surface-refusal" role="alert">
            <StateIcon tone="warn" size={18} />
            <span>{problem}</span>
          </p>
        )}

        <section className="peel-pair" aria-label="The two surfaces" data-look={look}>
          {shot('a', a, residueA)}
          {shot('b', b, residueB)}
        </section>

        {([['A', a], ['B', b]] as const).map(
          ([name, result]) =>
            result &&
            !result.ok && (
              <p key={name} className="surface-refusal" role="alert">
                <StateIcon tone="warn" size={18} />
                <span>
                  <strong>{name}.</strong> {result.message}
                </span>
              </p>
            ),
        )}

        <div className="peel-tools">
          <Segments label="What to show" items={LOOKS} value={look} set={setLook} />
          {look === 'Close-up' && <p className="muted">One mark is 1 mm. Drag to look around.</p>}
          {look === 'Texture' && <HeatKey />}
          {look === 'Leftover filament' && (
            <div className="release-found">
              <label className="release-pick">
                <input type="color" value={releaseHex} onChange={(e) => pick((old) => ({ ...old, [photos]: e.target.value }))} />
                {releaseHex === NO_COLOR ? 'Pick the color of your release filament' : 'Color of the release filament'}
              </label>
              {peel && releaseHex !== NO_COLOR && <p className="muted">{residueWords(peel.residue)}</p>}
            </div>
          )}
          {look === 'Corners' && <p className="muted">Drag each marker onto a corner of the recess.</p>}
        </div>
      </div>

      <section className="proof idea" aria-labelledby="proof-title" ref={kept}>
        <h2 id="proof-title">Keep or check the result</h2>
        {receipt && <ProofCard receipt={receipt} />}
        <ReceiptVerifier file={receiptFile} choose={checkReceipt} />
      </section>

      <Method
        numbers={<Numbers results={{ a, b }} residues={{ a: residueA, b: residueB }} releaseHex={releaseHex} />}
        print={
          showingReal &&
          real && (
            <>
              <p>{real.caption}</p>
              <p>{publishedWords()}</p>
            </>
          )
        }
      />
    </div>
  );
}
