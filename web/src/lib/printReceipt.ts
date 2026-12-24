import type { FlightCheckReceipt } from './drawplate';
import { CROP_PX_PER_MM, findResidue, measureSurface, RECESS_MM, type RgbaImage } from './peel.ts';
import { sha256Hex } from './sha256.ts';
import type { PeelAnalysisResult, PeelSurfaceMetrics, PrintReceiptV1, WatchStatusV2 } from './watch';

/**
 * One file that says what was checked, what the printer reported and how the part came out.
 *
 * `selfSha256` shows whether the file changed after it was saved. It is not a signature: anyone can
 * write a new receipt with a new hash. So each part also says how it can be trusted. Some parts can
 * be worked out again from what is inside, and the rest is only what one computer reported.
 */

export const PRINT_RECEIPT_SCHEMA = 'drawplate.print-receipt/v1';

/** JSON with sorted keys and no spaces, so equal contents always give equal bytes. */
export function canonicalJson(value: unknown): string {
  if (value === null || typeof value === 'boolean' || typeof value === 'string')
    return JSON.stringify(value);
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error('A receipt cannot hold ' + value);
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return '[' + value.map(canonicalJson).join(',') + ']';
  if (typeof value === 'object') {
    const fields = value as Record<string, unknown>;
    return (
      '{' +
      Object.keys(fields)
        .filter((key) => fields[key] !== undefined)
        .sort()
        .map((key) => JSON.stringify(key) + ':' + canonicalJson(fields[key]))
        .join(',') +
      '}'
    );
  }
  throw new Error('A receipt cannot hold a ' + typeof value);
}

/** The hash of everything in a receipt but the hash itself. */
export function receiptSha256(receipt: object): string {
  const { selfSha256: _, ...rest } = receipt as PrintReceiptV1;
  return sha256Hex(canonicalJson(rest));
}

export type ReceiptParts = Omit<PrintReceiptV1, 'schema' | 'selfSha256'>;

export function buildPrintReceipt(parts: ReceiptParts): PrintReceiptV1 {
  const body = { schema: PRINT_RECEIPT_SCHEMA, ...parts, selfSha256: '' } as PrintReceiptV1;
  return { ...body, selfSha256: receiptSha256(body) };
}

/* What goes in */

/** Sums up the readings this page saw. What the printer never said stays null. */
export function telemetryFrom(readings: readonly WatchStatusV2[]): PrintReceiptV1['telemetry'] {
  const last = readings[readings.length - 1];
  const heated = readings.filter((r) => !!r.bedTargetC && r.bedTempC != null);
  const beds = heated.map((r) => r.bedTempC as number);
  const nozzles = [1, 2, 3, 4].flatMap((head) => {
    const seen = readings.flatMap((r) => r.heads?.filter((h) => h.head === head) ?? []);
    const targets = seen.flatMap((h) => (h.targetC ? [h.targetC] : []));
    const temps = seen.flatMap((h) => (h.tempC == null ? [] : [h.tempC]));
    // A head that never had a target took no part in the print.
    return targets.length
      ? [{ head, targetC: Math.max(...targets), maxC: temps.length ? Math.max(...temps) : null }]
      : [];
  });
  const pauses = last?.pauses?.filter((p) => p.endS != null);
  return {
    source: last?.mode === 'LIVE' ? 'LIVE' : 'RECORDED_DEMO',
    startedAt: null,
    endedAt: (last?.state === 'complete' && last.observedAtIso) || null,
    totalS: last?.job?.totalS ?? null,
    pausedS: pauses ? pauses.reduce((sum, p) => sum + (p.endS as number) - p.startS, 0) : null,
    bedC: {
      target: heated.length ? Math.max(...heated.map((r) => r.bedTargetC as number)) : null,
      min: beds.length ? Math.min(...beds) : null,
      max: beds.length ? Math.max(...beds) : null,
    },
    nozzles,
    swaps: last?.swaps ?? null,
  };
}

/** Name and size are the most this page can compare with the job on the printer. */
export function bindFile(
  file: { name: string; size: number } | undefined,
  status: WatchStatusV2 | undefined,
): PrintReceiptV1['binding'] {
  const job = status?.job;
  const same = !!file && !!job && job.file.split('/').pop() === file.name && job.sizeBytes === file.size;
  return {
    level: same ? 'name-and-size' : 'none',
    printerFileSha256: null,
    fileName: file?.name ?? null,
  };
}

/* Checking one */

export type SectionState = 'recomputed' | 'hash' | 'reported' | 'mismatch' | 'empty';
export const SECTION_WORDS: Record<SectionState, string> = {
  recomputed: 'Recomputed',
  hash: 'Hash matches',
  reported: 'Reported by this computer',
  mismatch: 'Does not match',
  empty: 'Not included',
};

export interface ReceiptSection {
  name: string;
  state: SectionState;
  detail: string;
}

export interface ReceiptCheck {
  /** The hash matches and nothing inside contradicts itself. */
  ok: boolean;
  /** Why the file could not be read as a receipt at all. */
  problem: string | null;
  sections: ReceiptSection[];
  receipt: PrintReceiptV1 | null;
}

/** Turns a saved crop back into pixels. The page uses a canvas for this, and the tests a stand-in. */
export type DecodeCrop = (pngBase64: string) => Promise<RgbaImage | null>;

const bytesOf = (base64: string) => Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));

/** The engine hashes its claim with the fields in this order, so the ID can be worked out here too. */
export function flightCheckId({ claim }: FlightCheckReceipt): string {
  const { engine, ruleset, printer, input, policySha256, verdict, incompleteCoverage, counts } = claim;
  return (
    'sha256:' +
    sha256Hex(
      JSON.stringify({
        engine,
        ruleset,
        printer,
        input: { sha256: input.sha256, bytes: input.bytes },
        policySha256,
        verdict,
        incompleteCoverage,
        findings: claim.findings.map(({ line, code }) => ({ line, code })),
        counts: {
          layers: counts.layers,
          toolchanges: counts.toolchanges,
          extrudingMoves: counts.extrudingMoves,
          totalViolations: counts.totalViolations,
        },
      }),
    )
  );
}

function gcodeSection({ gcode, binding }: PrintReceiptV1): ReceiptSection {
  const name = 'File check';
  const check = gcode.receipt;
  if (!check) return { name, state: 'empty', detail: 'No sliced file was checked with this print.' };
  if (flightCheckId(check) !== check.receiptId)
    return { name, state: 'mismatch', detail: 'The check result does not match its own ID.' };
  if (binding.level === 'file-hash') {
    const hash = binding.printerFileSha256;
    if (!hash || (hash !== check.claim.input.sha256 && hash !== gcode.archiveSha256)) {
      return {
        name,
        state: 'mismatch',
        detail: 'The printer file hash does not match the checked file.',
      };
    }
  }
  const tied =
    binding.level === 'file-hash'
      ? 'The printer ran the same file.'
      : binding.level === 'name-and-size'
        ? 'The job on the printer had the same name and size.'
        : 'Nothing ties this file to the job on the printer.';
  return { name, state: 'hash', detail: `${check.claim.verdict}. ${tied}` };
}

function telemetrySection({ telemetry }: PrintReceiptV1): ReceiptSection {
  const name = 'Printer readings';
  if (!telemetry.nozzles.length && telemetry.totalS === null && telemetry.bedC.max === null)
    return { name, state: 'empty', detail: 'No printer was connected.' };
  return {
    name,
    state: 'reported',
    detail:
      telemetry.source === 'LIVE'
        ? 'Temperatures and head changes cannot be checked again later.'
        : 'These come from the built-in example, not a real print.',
  };
}

function stillsSection({ stills }: PrintReceiptV1): ReceiptSection {
  const name = 'Pictures of the print';
  if (!stills.length) return { name, state: 'empty', detail: 'No pictures were saved.' };
  const inside = stills.filter((still) => still.jpegBase64);
  if (inside.some((still) => sha256Hex(bytesOf(still.jpegBase64 as string)) !== still.sha256))
    return { name, state: 'mismatch', detail: 'A picture changed after it was taken.' };
  return inside.length === stills.length
    ? { name, state: 'hash', detail: `All ${stills.length} pictures match their hashes.` }
    : {
        name,
        state: 'reported',
        detail: `${inside.length} of ${stills.length} pictures are in the file. The others are only listed.`,
      };
}

/** Rounding in one browser and the next can differ in the last digit, and no more than that. */
const close = (a: number, b: number) => Math.abs(a - b) <= 0.05;

async function peelSection(peel: PeelAnalysisResult | null, decode?: DecodeCrop): Promise<ReceiptSection> {
  const name = 'Underside';
  if (!peel) return { name, state: 'empty', detail: 'No underside was measured.' };
  const origin =
    peel.origin === 'simulated'
      ? 'This is a simulated surface, not a photo.'
      : 'The numbers were measured again from the pictures inside.';
  const again = async (side: PeelSurfaceMetrics) => {
    const crop = decode ? await decode(side.cropPngBase64) : null;
    if (
      !crop ||
      crop.width !== RECESS_MM.width * CROP_PX_PER_MM ||
      crop.height !== RECESS_MM.height * CROP_PX_PER_MM
    )
      return null;
    const { relief, edges, patchiness } = measureSurface(crop);
    return {
      crop,
      same: close(relief, side.relief) && close(edges, side.edges) && close(patchiness, side.patchiness),
    };
  };
  const a = await again(peel.a),
    b = await again(peel.b);
  if (!a || !b)
    return { name, state: 'reported', detail: 'The pictures inside could not be opened to measure again.' };
  const found = peel.residue && findResidue(b.crop, peel.residue.releaseHex).metrics;
  const residue =
    !peel.residue ||
    (!!found && found.specks === peel.residue.specks && close(found.areaMm2, peel.residue.areaMm2));
  return a.same && b.same && residue
    ? { name, state: 'recomputed', detail: origin }
    : { name, state: 'mismatch', detail: 'Measuring the pictures again gives different numbers.' };
}

/** Drawplate's other two receipts. Each is checked against files this page is not given. */
export function otherReceipt(schema: unknown): string | null {
  if (schema === 'drawplate.receipt/v1')
    return 'This is a file check receipt, not a Peel Lab receipt. Check it against its sliced file with: drawplate receipt verify print.gcode receipt.json';
  if (schema === 'drawplate.run-audit/v1')
    return 'This is a run audit receipt, not a Peel Lab receipt. It binds a sliced file to its print readings, so make it again with: drawplate audit-run print.gcode --telemetry telemetry.jsonl';
  return null;
}

/** Checks a receipt from any source. It takes unknown data and never throws. */
export async function verifyPrintReceipt(input: unknown, decode?: DecodeCrop): Promise<ReceiptCheck> {
  const fail = (problem: string): ReceiptCheck => ({ ok: false, problem, sections: [], receipt: null });
  const receipt = input as PrintReceiptV1 | null;
  if (!receipt || typeof receipt !== 'object' || receipt.schema !== PRINT_RECEIPT_SCHEMA)
    return fail(
      otherReceipt((receipt as { schema?: unknown } | null)?.schema) ??
        'This is not a Drawplate print receipt.',
    );
  try {
    const whole = receiptSha256(receipt) === receipt.selfSha256;
    const sections: ReceiptSection[] = [
      {
        name: 'Whole receipt',
        state: whole ? 'hash' : 'mismatch',
        detail: whole
          ? 'Nothing changed since it was saved. This does not prove who saved it.'
          : 'Something changed after it was saved.',
      },
      gcodeSection(receipt),
      telemetrySection(receipt),
      stillsSection(receipt),
      await peelSection(receipt.peel, decode),
    ];
    return {
      ok: sections.every((section) => section.state !== 'mismatch'),
      problem: null,
      sections,
      receipt,
    };
  } catch {
    return fail('This receipt is damaged, so it cannot be checked.');
  }
}
