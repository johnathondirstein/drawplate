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
import { Disclosure, Segments, StateIcon } from '../Inspector';
import { PICTURES } from './Monitor';
import { peelVerdict, ProofCard, ReceiptVerifier, residueWords } from './ProofCard';

type Origin = PeelAnalysisResult['origin'];
/** `proof` marks a photo of the real print that comes with this page. */
type Slot = { image: RgbaImage; corners: Corners; origin: Origin; proof?: boolean };
type Side = 'a' | 'b';
type Slots = Partial<Record<Side, Slot>>;

const LOOKS = ['Texture', 'Leftover filament', 'Corners'] as const;
type Look = (typeof LOOKS)[number];

/** A larger photo is scaled down to this first. It still leaves far more detail than is needed. */
const MAX_SIDE_PX = 3200;
/** A quarter of the recess fills the width of the loupe, which makes it 4 times larger. */
const LOUPE_MM = RECESS_MM.width / 4;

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
  const share = Math.min(1, MAX_SIDE_PX / Math.max(picture.width, picture.height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(picture.width * share);
  canvas.height = Math.round(picture.height * share);
  const c = canvas.getContext('2d', { willReadFrequently: true });
  if (!c) throw new Error('This browser cannot measure photos.');
  c.imageSmoothingQuality = 'high';
  c.drawImage(picture, 0, 0, canvas.width, canvas.height);
  picture.close();
  return c.getImageData(0, 0, canvas.width, canvas.height);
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

function toCanvas({ width, height, data }: RgbaImage) {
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

/** A picture made of pixels. A made-up surface keeps its label inside every view of it. */
function Pixels({
  image,
  label,
  madeUp = false,
  ruler = false,
}: {
  image: RgbaImage;
  label: string;
  madeUp?: boolean;
  /** Marks every millimeter along the edge of the loupe. */
  ruler?: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const el = canvas.current,
      c = el?.getContext('2d');
    if (!el || !c) return;
    // Small pictures are drawn at twice their size, so the words on them stay sharp.
    const scale = image.width < 640 ? 2 : 1;
    el.width = image.width * scale;
    el.height = image.height * scale;
    c.imageSmoothingQuality = 'high';
    c.drawImage(toCanvas(image), 0, 0, el.width, el.height);
    if (ruler) {
      const mm = el.width / LOUPE_MM;
      for (let i = 1; i < LOUPE_MM; i++) {
        c.fillStyle = '#ffffff';
        c.fillRect(i * mm - 1.5, el.height - 16, 3, 16);
        c.fillStyle = '#161716';
        c.fillRect(i * mm - 0.5, el.height - 16, 1, 16);
      }
    }
    if (madeUp) {
      const size = el.width / 24;
      c.font = `620 ${size}px 'Mona Sans', system-ui, sans-serif`;
      const wide = c.measureText(SAMPLE_LABEL).width + size;
      c.fillStyle = 'rgb(17 18 17 / 84%)';
      c.fillRect(0, 0, wide, size * 1.7);
      c.fillStyle = '#ffffff';
      c.fillText(SAMPLE_LABEL, size / 2, size * 1.2);
    }
  }, [image, madeUp, ruler]);
  return <canvas ref={canvas} role="img" aria-label={label} />;
}

function heatImage({ crop, field }: Extract<SurfaceResult, { ok: true }>): RgbaImage {
  const { width, height } = crop;
  const data = new Uint8ClampedArray(width * height * 4);
  reliefMap(field, width, height).forEach((pct, i) => data.set([...heatColor(pct), 255], i * 4));
  return { width, height, data };
}

/** The part in gray, with release filament left in full color. */
function residueImage(crop: RgbaImage, { mask }: ResidueResult): RgbaImage {
  const data = new Uint8ClampedArray(crop.data);
  for (let i = 0; i < mask.length; i++) {
    if (mask[i]) continue;
    const gray = 0.3 * data[i * 4] + 0.59 * data[i * 4 + 1] + 0.11 * data[i * 4 + 2];
    data[i * 4] = data[i * 4 + 1] = data[i * 4 + 2] = 40 + gray * 0.6;
  }
  return { width: crop.width, height: crop.height, data };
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
          <circle r={size * 2.2} fill="transparent" />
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

/** The frame that says where the loupe is. It is in the same place on both surfaces. */
function LoupeFrame({ at, move }: { at: Point; move: (to: Point) => void }) {
  const w = LOUPE_MM,
    h = (LOUPE_MM * RECESS_MM.height) / RECESS_MM.width;
  const go = (x: number, y: number) =>
    move({
      x: Math.max(w / 2, Math.min(RECESS_MM.width - w / 2, x)),
      y: Math.max(h / 2, Math.min(RECESS_MM.height - h / 2, y)),
    });
  const point = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (e.type === 'pointermove' && !e.buttons) return;
    const box = e.currentTarget.getBoundingClientRect();
    go(
      ((e.clientX - box.left) / box.width) * RECESS_MM.width,
      ((e.clientY - box.top) / box.height) * RECESS_MM.height,
    );
  };
  return (
    <svg
      className="peel-over loupe-frame"
      viewBox={`0 0 ${RECESS_MM.width} ${RECESS_MM.height}`}
      tabIndex={0}
      role="group"
      aria-label={`Loupe at ${at.x.toFixed(0)} mm across and ${at.y.toFixed(0)} mm down. Arrow keys move it 1 mm.`}
      onPointerDown={point}
      onPointerMove={point}
      onKeyDown={(e) => {
        const way = MOVES[e.key];
        if (!way) return;
        e.preventDefault();
        go(at.x + way[0], at.y + way[1]);
      }}
    >
      <rect
        x={at.x - w / 2}
        y={at.y - h / 2}
        width={w}
        height={h}
        vectorEffect="non-scaling-stroke"
      />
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

function Surface({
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
}) {
  const name = side === 'a' ? 'A' : 'B';
  const madeUp = slot?.origin === 'simulated';
  const measured = result?.ok ? result : undefined;
  const picture = useMemo(() => {
    if (!measured) return undefined;
    if (look === 'Texture') return heatImage(measured);
    return residue && look === 'Leftover filament' ? residueImage(measured.crop, residue) : undefined;
  }, [measured, residue, look]);
  const close = useMemo(
    () => slot && measured && magnify(slot.image, slot.corners, loupe, LOUPE_MM, 640),
    [slot, measured, loupe],
  );
  const caption = !slot
    ? loading
      ? 'Loading'
      : 'Nothing here yet'
    : madeUp
      ? side === 'a'
        ? 'Supports in the same material'
        : 'Supports with a release layer'
      : slot.proof
        ? side === 'a'
          ? 'Real U1 print (stock PLA supports)'
          : 'Real U1 print (PETG easy-peel)'
        : slot.origin === 'u1-bed'
          ? 'From the U1 camera'
          : 'Your photo';
  // A photo that cannot be measured always shows its corners, because that is where the fix is.
  const placing = !!slot && (look === 'Corners' || (!!result && !result.ok));
  return (
    <figure className="surface">
      <figcaption>
        <strong>{name}</strong>
        <span className="muted">{caption}</span>
      </figcaption>
      {!slot ? (
        loading ? (
          <div className="surface-view surface-wait ghost" role="status" aria-label={`Loading ${name}`} />
        ) : (
          <button type="button" className="surface-empty" onClick={add}>
            Add photo {name}
          </button>
        )
      ) : placing ? (
        <div className="surface-view">
          <Pixels image={slot.image} label={`Photo ${name}`} />
          <CornerMarkers name={name} slot={slot} move={moveCorners} />
        </div>
      ) : picture ? (
        <>
          <div className="surface-view">
            <Pixels
              image={picture}
              madeUp={madeUp}
              label={
                look === 'Texture'
                  ? `Texture map of ${name}. Brighter shows more contrast.`
                  : `Leftover release filament found on ${name}`
              }
            />
            <LoupeFrame at={loupe} move={moveLoupe} />
          </div>
          {close && (
            <div className="surface-loupe">
              <Pixels
                image={close}
                madeUp={madeUp}
                ruler
                label={`${name}, 4 times larger. One mark is one millimeter.`}
              />
            </div>
          )}
        </>
      ) : (
        <div className="surface-view surface-wait ghost" role="status" aria-label={`Measuring ${name}`} />
      )}
      {result && !result.ok && (
        <p className="surface-refusal" role="alert">
          <StateIcon tone="warn" size={18} />
          <span>{result.message}</span>
        </p>
      )}
    </figure>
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

function Formula() {
  return (
    <Disclosure label="How this is measured">
      <div className="formula stack">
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
        <p className="muted">
          This measures image texture: how uneven a surface looks in a photo under one light. It is
          not roughness, not a depth in millimeters and not a peel force. Use the same light, angle and filament for both photos.
        </p>
      </div>
    </Disclosure>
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
  const [look, setLook] = useState<Look>('Texture');
  const [loupe, moveLoupe] = useState<Point>({ x: 14, y: 12 });
  const [picked, pick] = useState<Partial<Record<PeelPhotos, string>>>({});
  const [problem, setProblem] = useState('');
  const [receiptFile, checkReceipt] = useState<File>();
  const input = useRef<HTMLInputElement>(null);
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

  async function open(files: File[]) {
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
      add(read.map((image) => ({ image, origin: 'photo' })));
    } catch (error) {
      setProblem((error as Error).message);
    }
  }
  const latest = useRef(open);
  latest.current = open;
  useEffect(() => {
    if (dropped?.length) void latest.current(dropped);
  }, [dropped]);

  async function capture() {
    if (!canCapture || captureRequest.current) return;
    const request = new AbortController();
    captureRequest.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(10_000)]);
    dropReal();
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
    setLook('Texture');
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
      setLook('Texture');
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

  const refused = (a && !a.ok) || (b && !b.ok);
  const headline = loadingReal
    ? 'Loading real U1 print photos'
    : peel
      ? peelVerdict(peel)
      : refused
        ? 'A photo needs another try'
        : !slots.a || !slots.b
          ? 'Add the other photo to compare'
          : 'Measuring';
  const surface = (side: Side, result?: SurfaceResult, residue?: ResidueResult) => (
    <Surface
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
    />
  );
  return (
    <div className="peel-lab">
      <div className="page-head">
        <div className="peel-title">
          <h1>Compare two undersides</h1>
          {example && (
            <span className="pill" role="status">
              Demo
            </span>
          )}
        </div>
        {views}
      </div>
      <section className="peel-answer" aria-labelledby="peel-title">
        <div className="stack tight">
          <h2 id="peel-title" aria-live="polite">
            {loadingReal || headline === 'Measuring' ? <U1Activity compact label={headline} /> : headline}
          </h2>
          <p className="muted">
            {peel
              ? `${releaseHex === NO_COLOR ? 'To look for leftover filament, open Leftover filament and pick yours' : residueWords(peel.residue)}${showingReal && real ? `. ${real.caption}` : ''}`
              : 'Photograph the recess under the bridge, straight on and in soft light.'}
          </p>
        </div>
        <div className="actions">
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => input.current?.click()}
          >
            Choose photos
          </button>
          {canCapture && (
            <button
              type="button"
              className="btn btn-raised"
              disabled={capturing}
              aria-busy={capturing}
              onClick={() => void capture()}
            >
              {capturing ? <U1Activity compact label="Taking a picture" /> : 'Take U1 photo'}
            </button>
          )}
          {real && !showingReal && !loadingReal && (
            <button type="button" className="btn btn-raised" onClick={() => void openReal()}>
              Show real prints
            </button>
          )}
          {!example && (
            <button
              type="button"
              className="btn btn-raised"
              onClick={() => {
                dropReal();
                showSample();
                setProblem('');
              }}
            >
              Show simulated sample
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
      </section>

      <section className="peel-stage" aria-label="The two surfaces">
        <div className="peel-tools">
          <Segments label="What to show" visibleLabel="Show:" items={LOOKS} value={look} set={setLook} />
          {look === 'Texture' && <HeatKey />}
          {look === 'Leftover filament' && (
            <label className="release-pick small">
              <input type="color" value={releaseHex} onChange={(e) => pick((old) => ({ ...old, [photos]: e.target.value }))} />
              {releaseHex === NO_COLOR ? 'Pick the color of your release filament' : 'Color of the release filament'}
            </label>
          )}
          {look === 'Corners' && (
            <p className="small muted">Drag each marker onto a corner of the recess.</p>
          )}
        </div>
        <div className="surfaces">
          {surface('a', a, residueA)}
          {surface('b', b, residueB)}
        </div>
      </section>

      <section className="stack" aria-label="Measurements">
        <Numbers results={{ a, b }} residues={{ a: residueA, b: residueB }} releaseHex={releaseHex} />
        {showingReal && peel && <p className="small muted">{publishedWords()}</p>}
        <Formula />
      </section>

      <section className="proof" aria-labelledby="proof-title">
        <h2 className="label" id="proof-title">
          Save or check the result
        </h2>
        {receipt && <ProofCard receipt={receipt} />}
        <ReceiptVerifier file={receiptFile} choose={checkReceipt} />
      </section>
    </div>
  );
}
