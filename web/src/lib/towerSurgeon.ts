/**
 * Moves the prime tower in a separate copy of a checked print, and proves the move before anyone can
 * save it. It is fetched only once someone asks for the move, so no page waits for it.
 *
 * Three readers have to agree. `relocateTower` makes the copy, `verifyRelocation` reads both files
 * again with code of its own, and the same engine that gave the first answer checks the copy.
 */
import { archiveSettings } from './archiveSettings.ts';
import type { CheckOptions, studioWorker, U1GcodeVerifyReport } from './drawplate';
import { releaseWorkMemory, relocateTower, type RelocateResult } from './u1Surgeon.ts';
import { verifyRelocation, type EngineView, type InvariantReport } from './u1SurgeonVerify.ts';
import { repackSlicedPlate } from './u1Zip.ts';
import { placementOverflow } from './verdictScope.ts';

export type TowerWorker = Pick<typeof studioWorker, 'previewGcode' | 'extractPlate' | 'inspectSliced'>;

/** One closed outline on the plate, in millimetres, as the file names it for skipping a part. */
export type PlateOutline = { name: string; points: [number, number][] };

/** One closed line on the plate, in millimetres. */
export type PlateLoop = [number, number][];

export type TowerMove = {
  repair: Omit<RelocateResult, 'bytes'>;
  /** The second reading. Null when nothing was moved, so there was nothing to prove. */
  proof: InvariantReport | null;
  parts: PlateOutline[];
  /** What the parts print on Layer 1. Empty when it could not be read, and then only the outlines are drawn. */
  loops: PlateLoop[];
  /** How far Layer 1 of the copy reaches past the heated middle, in words. */
  outside: string | null;
  /** Only when every check passed. */
  copy?: {
    bytes: Uint8Array;
    ending: '.gcode' | '.gcode.3mf';
    /** It came from an archive that could not be packed again. */
    plainOnly: boolean;
  };
};

function engineView(report: U1GcodeVerifyReport): EngineView {
  const { verdict, violationCountsByCode, advisoryCountsByCode } = report;
  return {
    verdict,
    violationCodes: Object.keys(violationCountsByCode ?? {}),
    advisoryCodes: Object.keys(advisoryCountsByCode ?? {}),
    violationCountsByCode,
    // An older engine leaves the totals out. The second reader then refuses the move.
    advisoryCountsByCode: advisoryCountsByCode as Record<string, number>,
  };
}

/** The part outlines a file carries. One that cannot be read is left out, never guessed. */
export function partOutlines(gcode: Uint8Array): PlateOutline[] {
  const parts: PlateOutline[] = [];
  const lines = new TextDecoder().decode(gcode).matchAll(/^EXCLUDE_OBJECT_DEFINE\b[^\r\n]*/gm);
  for (const [line] of lines) {
    try {
      const points: unknown = JSON.parse(/\bPOLYGON=(\[\[.*\]\])/.exec(line)?.[1] ?? '');
      const whole =
        Array.isArray(points) &&
        points.every((p) => Array.isArray(p) && Number.isFinite(p[0]) && Number.isFinite(p[1]));
      if (whole) parts.push({ name: /\bNAME=(\S+)/.exec(line)?.[1] ?? '', points });
    } catch {
      // Without an outline there is nothing to draw for this part.
    }
  }
  return parts;
}

/** Where Layer 1 has to end for the drawing to show it, and the most points a drawing gets. */
const FIRST_LAYER_BYTES = 16 * 1024 * 1024;
const MOST_POINTS = 60_000;

/**
 * The outer walls of the parts on Layer 1. The outline a file names for a part spans the gaps between its
 * pieces, so a tower standing in a gap looks like it stands on the part. This is for the drawing only: the
 * two readers measure the gap themselves. Anything unusual gives no loops, never a wrong drawing.
 */
export function partLoops(gcode: Uint8Array): PlateLoop[] {
  const text = new TextDecoder().decode(gcode.subarray(0, FIRST_LAYER_BYTES));
  const start = text.indexOf('\n;LAYER_CHANGE');
  const end = text.indexOf('\n;LAYER_CHANGE', start + 1);
  if (start < 0 || end < 0) return [];
  const layer = text.slice(start, end);
  // A moved origin is left to the outlines.
  if (/^G92\b[^;\n]*[XY]/m.test(layer)) return [];

  const loops: PlateLoop[] = [];
  let loop: PlateLoop = [];
  let points = 0;
  let wall = false;
  let wiping = false;
  let relative = false;
  let x = NaN;
  let y = NaN;
  const close = () => {
    if (loop.length > 3) loops.push(loop);
    loop = [];
  };
  for (const line of layer.split(/\r?\n/)) {
    if (line.startsWith(';TYPE:')) wall = line === ';TYPE:Outer wall';
    else if (line === ';WIPE_START') wiping = true;
    else if (line === ';WIPE_END') wiping = false;
    if (/^G9[01]\b/.test(line)) relative = line.startsWith('G91');
    if (!/^G[0-3]\s/.test(line)) continue;
    const [code] = line.split(';');
    const word = (letter: string) => {
      const found = new RegExp(letter + '(-?\\d*\\.?\\d+)').exec(code);
      return found ? Number(found[1]) : undefined;
    };
    const [toX, toY] = [word('X') ?? x, word('Y') ?? y];
    // A lift between heads goes straight up, or up in a full circle. Neither moves to another spot.
    if ((toX === x && toY === y) || !/[XY]/.test(code)) continue;
    if (relative || /^G[23]/.test(line)) return [];
    if (wall && !wiping && (word('E') ?? 0) > 0 && Number.isFinite(x + y)) {
      if (!loop.length) loop.push([x, y]);
      loop.push([toX, toY]);
      if (++points > MOST_POINTS) return [];
    } else close();
    [x, y] = [toX, toY];
  }
  close();
  return loops;
}

const same = (a: Uint8Array, b: Uint8Array) =>
  a.length === b.length && a.every((byte, i) => byte === b[i]);

/** The archive with one plate replaced, or nothing when the engine does not read that plate back. */
async function packed(archive: Uint8Array, entryName: string, gcode: Uint8Array, worker: TowerWorker) {
  const plate = Number(/^Metadata\/plate_(\d+)\.gcode$/.exec(entryName)?.[1]);
  if (!plate) return undefined;
  const made = repackSlicedPlate(archive, plate, gcode);
  if (!made.ok) return undefined;
  const inside = await worker.extractPlate(made.value, entryName).catch(() => undefined);
  return inside && same(inside, gcode) ? made.value : undefined;
}

/**
 * Answers `changed` when the bytes on disk are no longer the ones the page checked. The receipt covers
 * the bytes and the settings, so a matching one means this is exactly the print on screen.
 */
export async function moveTower({
  file,
  entryName,
  receiptId,
  worker,
  options: callerOptions,
}: {
  file: Blob;
  /** The plate inside a .gcode.3mf. Leave it out for loose G-code. */
  entryName?: string;
  /** The receipt of the answer on screen. */
  receiptId: string;
  worker: TowerWorker;
  /** Policy allowances active on screen, such as allowFullBed or allowHighSwaps. */
  options?: CheckOptions;
}): Promise<TowerMove | 'changed'> {
  // The same settings as the check on screen.
  const baseOptions: CheckOptions = entryName
    ? archiveSettings(await worker.inspectSliced(file))
    : { preset: 'auto' };
  const options: CheckOptions = callerOptions ? { ...baseOptions, ...callerOptions } : baseOptions;
  const whole = new Uint8Array(await file.arrayBuffer());
  const gcode = entryName ? await worker.extractPlate(file, entryName) : whole;
  const before = await worker.previewGcode(gcode, options);
  if (before.receipt.receiptId !== receiptId) return 'changed';

  try {
    const { bytes, ...repair } = relocateTower(gcode);
    const parts = partOutlines(gcode);
    const loops = partLoops(gcode);
    if (repair.status !== 'repaired' || !repair.region)
      return { repair, proof: null, parts, loops, outside: null };

    // The surgeon hands back a window on a larger buffer. From here on there is one exact copy.
    const moved = bytes.slice();
    const after = await worker.previewGcode(moved, options);
    const { report } = after.meta;
    const views = new Map([
      [gcode, engineView(before.meta.report)],
      [moved, engineView(report)],
    ]);
    const proof = verifyRelocation(gcode, moved, { region: repair.region }, (of) => views.get(of)!);
    const outside = placementOverflow(report);
    const move: TowerMove = { repair, proof, parts, loops, outside };
    const claim = after.receipt.claim;
    const cleared =
      proof.ok &&
      !outside &&
      report.verdict === 'PASS' &&
      claim.verdict === 'PASS' &&
      !claim.incompleteCoverage &&
      claim.policySha256 === before.receipt.claim.policySha256;
    if (!cleared) return move;

    const archive = entryName ? await packed(whole, entryName, moved, worker) : undefined;
    return {
      ...move,
      copy: {
        bytes: archive ?? moved,
        ending: archive ? '.gcode.3mf' : '.gcode',
        plainOnly: !!entryName && !archive,
      },
    };
  } finally {
    releaseWorkMemory();
  }
}
