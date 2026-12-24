import type { U1GcodeVerifyReport } from './drawplate';
import { placementOverflow } from './verdictScope.ts';
import type { WatchStatusV2 } from './watch';

/**
 * A small card about one print that its owner can post in a forum.
 *
 * Every number says where it came from, and a number nobody took stays null and reads "Not
 * measured". Nothing here guesses: no default swap time, no nozzle size read out of a file name.
 */

export type Provenance = 'live-measured' | 'historical-receipt' | 'slicer-estimate';

export const SOURCE_LABELS: Record<Provenance, string> = {
  'live-measured': 'Read off my own printer. No cloud.',
  'historical-receipt': 'Past saved receipt',
  'slicer-estimate': 'Estimated before print',
};

const LEADS: Record<Provenance, string> = {
  'live-measured': 'My printer keeps a diary',
  'historical-receipt': 'From a printer’s diary',
  'slicer-estimate': 'Print plan',
};

const PROVENANCE_NOTES: Record<Provenance, string> = {
  'live-measured': 'Drawplate read these numbers from the printer. Nothing was uploaded.',
  'historical-receipt': 'These numbers come from a receipt file saved after an earlier print.',
  'slicer-estimate': 'These numbers come from the sliced file. Nothing was printed or timed.',
};

export const NOT_MEASURED = 'Not measured';

/**
 * `planned` is a sliced file with no problems, and `misplaced` one whose first layer leaves the
 * evenly heated part of the plate. Neither is ever a finished print.
 */
export type RunState =
  | 'finished'
  | 'running'
  | 'stopped'
  | 'incomplete'
  | 'failed'
  | 'unknown'
  | 'planned'
  | 'misplaced';

/** Ready-made words about what the head swaps cost. They are always shown as an estimate. */
export interface SwapBillSummary {
  headline: string;
  lines: string[];
}

export interface ReceiptCardData {
  provenance: Provenance;
  state: RunState;
  title: string;
  sourceLabel: string;
  /** The last layer the printer reached. Always null for a sliced file. */
  layersCompleted: number | null;
  totalLayers: number | null;
  /** Counted on the printer, or planned by the slicer when this is an estimate. */
  headSwaps: number | null;
  medianSwapSeconds: number | null;
  errors: number | null;
  chainSha256Short: string | null;
  /** Null when the heads carry different sizes, because one number would be wrong. */
  nozzleMm: number | null;
  filamentSummary: string | null;
  provenanceNote: string;
  caveats: string[];
  swapBillSummary?: SwapBillSummary;
}

/* Reading what came in */

type Fields = Record<string, unknown>;
const fieldsOf = (value: unknown): Fields =>
  value && typeof value === 'object' && !Array.isArray(value) ? (value as Fields) : {};
const whole = (value: unknown): number | null =>
  typeof value === 'number' && Number.isInteger(value) && value >= 0 ? value : null;
const positive = (value: unknown): number | null =>
  typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : null;

/** Control characters, text-direction tricks and broken surrogates, none of which belong in XML. */
const UNSAFE =
  /[\u0000-\u001f\u007f-\u009f\u200b\u200e\u200f\u2028-\u202e\u2066-\u2069\ufeff\ufffe\uffff]|[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g;
/** A full path says whose computer it was. Only the last part is kept. */
const PATHS = /(^|[\s"'(=])(?:file:\/\/)?(?:[A-Za-z]:|~)?[\\/](?:[^\\/\n"']+[\\/])+/g;

const clean = (text: unknown): string =>
  typeof text === 'string'
    ? text.replace(UNSAFE, ' ').replace(PATHS, '$1').replace(/\s+/g, ' ').trim()
    : '';

/** "gcodes/part.gcode.3mf" is "part", the same as everywhere else in the studio. */
function titleOf(name: unknown): string {
  const file = typeof name === 'string' ? (name.split(/[\\/]/).pop() ?? '') : '';
  return clean(file).replace(/(\.gcode)?\.(3mf|stl|gcode|gco|g)$/i, '') || 'Untitled print';
}

function shortHash(hash: unknown): string | null {
  const hex = typeof hash === 'string' && /^(?:sha256:)?([0-9a-f]{64})$/i.exec(hash)?.[1];
  return hex ? hex.slice(0, 12).toLowerCase() + '…' : null;
}

const plural = (n: number, word: string) => `${n.toLocaleString('en')} ${word}${n === 1 ? '' : 's'}`;

function build(
  provenance: Provenance,
  values: Omit<ReceiptCardData, 'provenance' | 'sourceLabel' | 'provenanceNote'>,
): ReceiptCardData {
  return {
    provenance,
    sourceLabel: SOURCE_LABELS[provenance],
    provenanceNote: PROVENANCE_NOTES[provenance],
    ...values,
  };
}

/* Three places a card can come from */

/**
 * A receipt file from `drawplate audit-run`. It is opened from a disk, so nothing shows whose
 * printer it was, and it always counts as a saved receipt.
 */
export function cardFromAudit(input: unknown): ReceiptCardData | null {
  const audit = fieldsOf(input);
  if (audit.schema !== 'drawplate.run-audit/v1') return null;
  const telemetry = fieldsOf(audit.telemetry),
    swaps = fieldsOf(audit.swapCalibration),
    gcode = fieldsOf(audit.gcode);
  const checks = Array.isArray(audit.checks) ? audit.checks.map(fieldsOf) : [];
  const caveats: string[] = [];

  let state: RunState = 'unknown';
  if (audit.verdict === 'INCOMPLETE') state = 'incomplete';
  else if (audit.verdict === 'FAILED') state = 'failed';
  else if (
    audit.verdict === 'VERIFIED' &&
    audit.passed === true &&
    telemetry.finalState === 'complete' &&
    checks.length > 0 &&
    checks.every((check) => check.passed === true)
  )
    state = 'finished';

  // Older receipts have no flag for this, but they do have the check that used the counters.
  const counted =
    telemetry.hardwareCountersObserved ??
    checks.some((check) => check.id === 'zero_hardware_errors');
  const errors = counted === true ? whole(telemetry.errorCount) : null;
  const retries = counted === true ? whole(telemetry.retryCount) : null;
  if (retries) caveats.push(`Retries reported by the printer: ${retries.toLocaleString('en')}.`);

  const planned = whole(gcode.toolchangeCount);
  let headSwaps = whole(swaps.measuredSwaps);
  if (headSwaps === 0 && planned !== 0) headSwaps = null;
  if (headSwaps !== null && planned !== null && headSwaps < planned)
    caveats.push(`The printer readings show ${headSwaps} of ${planned} planned head swaps.`);

  const usedMm = positive(telemetry.filamentUsedMm);
  const chain = shortHash(audit.chainSha256);
  if (chain) caveats.push('The receipt code was copied from the file. It was not checked again here.');
  return build('historical-receipt', {
    state,
    title: titleOf(telemetry.filename),
    layersCompleted: whole(telemetry.maxLayerReached),
    totalLayers: whole(telemetry.totalLayersReported) || null,
    headSwaps,
    // Never `calibratedU1SwapS`, which falls back to a nominal time when nothing was timed.
    medianSwapSeconds: headSwaps ? positive(swaps.medianSwapS) : null,
    errors,
    chainSha256Short: chain,
    nozzleMm: null,
    filamentSummary: usedMm === null ? null : `${(usedMm / 1000).toFixed(1)} m used`,
    caveats,
  });
}

const LIVE_STATES: Record<string, RunState> = {
  complete: 'finished',
  printing: 'running',
  paused: 'running',
  cancelled: 'stopped',
  error: 'stopped',
};

/** The printer's own readings. The built-in example is not a printer, so it never gets a card. */
export function cardFromLive(status: WatchStatusV2 | null | undefined): ReceiptCardData | null {
  if (status?.mode !== 'LIVE') return null;
  const file = status.job?.file || status.jobName;
  if (!file) return null;
  const caveats: string[] = [];

  let state = LIVE_STATES[status.state ?? ''] ?? 'unknown';
  if (status.stale || status.connecting || status.connectionIssue) {
    state = 'unknown';
    caveats.push('The last reading from the printer is old.');
  }

  // The list holds the messages showing now. An empty one does not mean the print had none.
  const errors = status.exceptions?.length || null;
  if (errors) caveats.push('Errors counts only the messages the printer is showing now.');

  // The stopwatch starts when Drawplate starts watching, so none seen may only mean it was late.
  const seen = whole(status.swaps?.count) || null;
  const timed = whole(status.swaps?.timed) ?? 0;
  const median = seen && timed ? positive(status.swaps?.medianS) : null;
  if (seen) caveats.push('Head swaps from before Drawplate started watching are not counted.');
  if (seen && median !== null && timed < seen)
    caveats.push(`The typical swap time covers ${timed} of ${seen} swaps.`);
  const slack = positive(status.swaps?.plusMinusS);
  if (median !== null && slack !== null)
    caveats.push(`Each swap may read up to ${slack.toFixed(1)} s long.`);

  const bays = status.bays ?? [];
  // `stale-cache` is a size kept from an earlier reply, so it confirms nothing.
  const sizes = bays.map((bay) =>
    bay.nozzleSource === 'printer-config' || bay.nozzleSource === 'extruder-object'
      ? positive(bay.nozzleMm)
      : null,
  );
  const known = new Set(sizes.filter((mm) => mm !== null));
  if (known.size > 1) caveats.push('The heads have different nozzle sizes.');
  const spools = bays.flatMap((bay) => {
    const material = clean(bay.material);
    // A preloaded spool waits at the feeder, where the sensor in the head cannot see it.
    const there = bay.filamentDetected || ['loaded', 'preloaded', 'moving'].includes(bay.feed);
    return material && there && bay.materialSource !== 'unknown'
      ? [`${material} on Head ${bay.head}`]
      : [];
  });

  return build('live-measured', {
    state,
    title: titleOf(file),
    layersCompleted: whole(status.layer),
    totalLayers: whole(status.totalLayers) || null,
    headSwaps: seen,
    medianSwapSeconds: median,
    errors,
    chainSha256Short: null,
    nozzleMm: known.size === 1 && !sizes.includes(null) ? sizes[0] : null,
    // What is in the printer, because it does not say which spools a print used.
    filamentSummary: spools.length ? 'Spools: ' + spools.join(', ') : null,
    caveats,
  });
}

/** A sliced file that was checked and not printed yet. */
export function cardFromSlice(
  report: U1GcodeVerifyReport | null | undefined,
  fileName: string,
): ReceiptCardData | null {
  if (!report) return null;
  const caveats: string[] = [];
  const outside = placementOverflow(report);
  if (outside) caveats.push(`The first layer reaches ${outside}.`);
  let state: RunState = 'unknown';
  if (report.verdict === 'FAIL') {
    state = 'failed';
    const found = whole(report.totalViolationCount);
    if (found) caveats.push(`Drawplate found ${plural(found, 'problem')} in this file.`);
  } else if (report.verdict === 'INCOMPLETE' || report.verdict === 'INVALID' || report.incompleteCoverage)
    state = 'incomplete';
  else if (report.verdict === 'PASS' && report.passed) state = outside ? 'misplaced' : 'planned';

  const used = report.heads.flatMap((head, i) => (head.used ? [i] : []));
  // Not `headNozzleMm`: the engine assumes a size there when the file names none.
  const declared = report.fileDeclaredNozzleMm;
  const sizes = new Set(used.map((i) => positive(Array.isArray(declared) ? declared[i] : declared)));
  const [size = null] = sizes;
  if (sizes.size > 1 && !sizes.has(null)) caveats.push('The heads use different nozzle sizes.');
  const named = used.flatMap((i) => {
    const material = clean(report.headPolymers[i]);
    // A material the engine filled in by itself is not something the file said.
    return material &&
      !/^unknown/i.test(material) &&
      ['detected', 'archive', 'user-confirmed'].includes(report.materialSources?.[i] ?? '')
      ? [`${material} on Head ${i + 1}`]
      : [];
  });
  if (used.length > named.length) caveats.push('The file does not name the filament for every head.');
  const grams = positive(report.totalEstimatedGrams);

  return build('slicer-estimate', {
    state,
    title: titleOf(fileName),
    layersCompleted: null,
    totalLayers: whole(report.layerCount) || null,
    headSwaps: whole(report.toolchangeCount),
    medianSwapSeconds: null,
    errors: null,
    chainSha256Short: null,
    nozzleMm: sizes.size === 1 ? size : null,
    filamentSummary:
      [...named, ...(grams === null ? [] : [`about ${Math.max(1, Math.round(grams))} g in all`])].join(', ') ||
      null,
    caveats,
  });
}

/* What the card says */

export type CardTone = 'pass' | 'neutral' | 'warn' | 'fail';
export interface CardStatus {
  tone: CardTone;
  label: string;
  /** Shown above the numbers, and copied along with them. */
  warning: string | null;
}

/**
 * Works the answer out again from the numbers, so a card is only ever green when the print
 * finished, reached its last layer, and has every reading with no errors.
 */
export function cardStatus(data: ReceiptCardData): CardStatus {
  const { state, layersCompleted, totalLayers, headSwaps, medianSwapSeconds, errors } = data;
  if (data.provenance === 'slicer-estimate') {
    if (state === 'planned') return { tone: 'neutral', label: 'Not printed yet', warning: null };
    if (state === 'failed')
      return {
        tone: 'fail',
        label: 'Problems found',
        warning: 'This file has problems. Fix them before you print it.',
      };
    if (state === 'misplaced')
      return {
        tone: 'warn',
        label: 'Check placement',
        warning: 'The first layer leaves the evenly heated part of the plate. Check where the part sits.',
      };
    return {
      tone: 'warn',
      label: 'Not fully checked',
      warning: 'Drawplate could not check this whole file, so treat these numbers with care.',
    };
  }
  if (state === 'failed')
    return {
      tone: 'fail',
      label: 'Did not pass',
      warning: 'This print did not pass its check. This is not a clean result.',
    };
  if (state === 'stopped')
    return {
      tone: 'fail',
      label: 'Stopped early',
      warning: 'The printer stopped before the print was done.',
    };
  if (state === 'running')
    return {
      tone: 'warn',
      label: 'Not finished',
      warning: 'This print was still going when the card was made.',
    };
  if (state === 'incomplete')
    return {
      tone: 'warn',
      label: 'Incomplete',
      warning: 'Some printer readings are missing, so this does not show a finished print.',
    };
  if (state !== 'finished')
    return {
      tone: 'warn',
      label: 'Unknown',
      warning: 'The readings do not show whether this print finished.',
    };
  if (!layersCompleted || layersCompleted !== totalLayers)
    return {
      tone: 'warn',
      label: 'Incomplete',
      warning: 'The readings do not show that every layer was printed.',
    };
  if (errors)
    return {
      tone: 'warn',
      label: 'Finished with errors',
      warning: `The printer reported ${plural(errors, 'error')}.`,
    };
  const gaps = [
    headSwaps === null && 'head swaps',
    headSwaps !== 0 && medianSwapSeconds === null && 'swap time',
    errors === null && 'errors',
  ].filter(Boolean);
  return gaps.length
    ? {
        tone: 'neutral',
        label: 'Finished, partly measured',
        warning: `Not measured for this print: ${gaps.join(', ')}.`,
      }
    : { tone: 'pass', label: 'Finished', warning: null };
}

export const cardLead = (data: ReceiptCardData): string => LEADS[data.provenance];

export interface CardFact {
  label: string;
  value: string;
  missing: boolean;
}

const fact = (label: string, value: string | null, none = NOT_MEASURED): CardFact => ({
  label,
  value: value ?? none,
  missing: value === null,
});

/** The four large numbers. */
export function cardStats(data: ReceiptCardData): CardFact[] {
  const { layersCompleted: reached, totalLayers: total, headSwaps, medianSwapSeconds, errors } = data;
  const n = (value: number) => value.toLocaleString('en');
  const planned = data.provenance === 'slicer-estimate';
  const layers = planned
    ? total && n(total)
    : reached !== null && (reached === total ? n(reached) : total ? `${n(reached)} of ${n(total)}` : n(reached));
  return [
    fact(planned ? 'Layers planned' : reached === total ? 'Layers' : 'Layers reached', layers || null),
    fact(planned ? 'Head swaps planned' : 'Head swaps', headSwaps === null ? null : n(headSwaps)),
    fact('Typical swap', medianSwapSeconds === null ? null : `${medianSwapSeconds.toFixed(1)} s`),
    fact('Errors', errors === null ? null : n(errors)),
  ];
}

/** The quieter lines under them. */
export function cardDetails(data: ReceiptCardData): CardFact[] {
  return [
    fact('Nozzle', data.nozzleMm === null ? null : `${data.nozzleMm} mm`),
    fact('Filament', data.filamentSummary && clean(data.filamentSummary)),
    fact('Receipt code', data.chainSha256Short, 'Not included'),
  ];
}

/** "100 layers · 10 head swaps · 11.3 s typical · 0 errors" */
export function cardLine(data: ReceiptCardData): string {
  const { layersCompleted: reached, totalLayers: total, headSwaps, medianSwapSeconds, errors } = data;
  const planned = data.provenance === 'slicer-estimate';
  const layers = planned
    ? total && `${plural(total, 'layer')} planned`
    : reached !== null &&
      (reached === total || !total
        ? plural(reached, 'layer') + (total ? '' : ' reached')
        : `${reached.toLocaleString('en')} of ${plural(total, 'layer')}`);
  return [
    layers || 'Layers not measured',
    headSwaps === null
      ? 'Head swaps not measured'
      : plural(headSwaps, 'head swap') + (planned ? ' planned' : ''),
    medianSwapSeconds !== null
      ? `${medianSwapSeconds.toFixed(1)} s typical`
      : headSwaps !== 0 && 'Swap time not measured',
    errors === null ? 'Errors not measured' : plural(errors, 'error'),
  ]
    .filter(Boolean)
    .join(', ');
}

/** Cleans words from outside this module, and leaves the slot out when it has nothing to say. */
export function cardSwapBill(data: ReceiptCardData): SwapBillSummary | null {
  const headline = clean(data.swapBillSummary?.headline);
  const lines = data.swapBillSummary?.lines.map(clean).filter(Boolean) ?? [];
  return headline || lines.length ? { headline, lines } : null;
}

export const SWAP_BILL_TITLE = 'Swap Bill, estimated';

export const cardTitle = (data: ReceiptCardData) => clean(data.title) || 'Untitled print';

export const cardCaveats = (data: ReceiptCardData) => data.caveats.map(clean).filter(Boolean);

/* Saving and sharing */

export function cardFileName(data: ReceiptCardData): string {
  const safe = cardTitle(data).replace(/[^\p{L}\p{N}._-]+/gu, '-').replace(/^[-.]+|-+$/g, '');
  return `${Array.from(safe).slice(0, 80).join('') || 'print'}-receipt-card.svg`;
}

function write(
  data: ReceiptCardData,
  strong: (text: string) => string,
  safe: (text: string) => string,
): string {
  const { warning, label } = cardStatus(data);
  const bill = cardSwapBill(data);
  const caveats = cardCaveats(data);
  const lines = [
    strong(safe(cardTitle(data))),
    `${safe(cardLine(data))} — ${safe(data.sourceLabel)}`,
    ...(warning ? [`${strong(safe(label) + ':')} ${safe(warning)}`] : []),
    cardDetails(data)
      .map(({ label: name, value }) => `- ${safe(name)}: ${safe(value)}`)
      .join('\n'),
  ];
  if (bill)
    lines.push(
      [
        strong(SWAP_BILL_TITLE) + (bill.headline && ': ' + safe(bill.headline)),
        ...bill.lines.map((line) => '- ' + safe(line)),
      ].join('\n'),
    );
  if (caveats.length) lines.push(['Notes:', ...caveats.map((line) => '- ' + safe(line))].join('\n'));
  lines.push(safe(data.provenanceNote));
  return lines.join('\n\n') + '\n';
}

/** Plain words for a chat or a forum without formatting. */
export const cardText = (data: ReceiptCardData): string =>
  write(
    data,
    (text) => text,
    (text) => text,
  );

const markdownSafe = (text: string) =>
  text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/[\\`*_[\]|~#]/g, '\\$&')
    // A web address in a file name stays words instead of turning into a link.
    .replace(/:\/\//g, '\\:\\/\\/')
    .replace(/\bwww\./gi, '$&\u2060');

/** The same words with bold and lists, for Reddit, GitHub or a forum. */
export const cardMarkdown = (data: ReceiptCardData): string =>
  write(data, (text) => `**${text}**`, markdownSafe);

const xml = (text: string) =>
  text
    .replace(UNSAFE, ' ')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');

/** Rough width in letters. Chinese, Japanese, Korean and emoji take about two. */
const span = (text: string) =>
  Array.from(text).reduce((sum, char) => sum + ((char.codePointAt(0) ?? 0) >= 0x1100 ? 2 : 1), 0);

/** SVG text does not wrap by itself. Past `most` lines the rest is cut with "…". */
function wrap(text: string, width: number, most = Infinity): string[] {
  const lines: string[] = [];
  let line = '';
  const flush = () => {
    if (line) lines.push(line);
    line = '';
  };
  for (const word of text.split(' ')) {
    if (span(line ? line + ' ' + word : word) <= width) {
      line = line ? line + ' ' + word : word;
      continue;
    }
    flush();
    // A file name with no spaces is split after a "_" or "-" when it can be, or else anywhere.
    for (const part of word.split(/(?<=[_-])/)) {
      if (span(line + part) > width) flush();
      for (const char of part) {
        if (span(line + char) > width) flush();
        line += char;
      }
    }
  }
  flush();
  if (lines.length <= most) return lines;
  const kept = lines.slice(0, most);
  let last = kept[most - 1];
  while (span(last) > width - 1) last = Array.from(last).slice(0, -1).join('');
  kept[most - 1] = last.trimEnd() + '…';
  return kept;
}

/** The studio's own light and dark colors, see index.css. A saved file cannot read variables. */
const PALETTE = {
  paper: ['#ffffff', '#15181c'],
  ink: ['#12161b', '#f1f4f7'],
  muted: ['#525d69', '#9ba6b2'],
  line: ['#d8dee5', '#272c32'],
  pass: ['#115c39', '#4fce8f'],
  'pass-wash': ['#dff2e8', '#10251b'],
  neutral: ['#12161b', '#f1f4f7'],
  'neutral-wash': ['#e6eaef', '#1e2227'],
  warn: ['#3a434d', '#cdd5dd'],
  'warn-wash': ['#e6eaef', '#1e2227'],
  fail: ['#a51c26', '#ff7d76'],
  'fail-wash': ['#fbe5e7', '#2d1517'],
} as const;
type Color = keyof typeof PALETTE;

/** The light color is on the element, so a viewer that ignores the style block still works. */
const paint = (color: Color) => `class="${color}" fill="${PALETTE[color][0]}"`;

/** One picture file. The same card always gives the same bytes, and it loads nothing. */
export function cardSvg(data: ReceiptCardData, { site }: { site?: string | null } = {}): string {
  const WIDTH = 800,
    LEFT = 48,
    RIGHT = WIDTH - LEFT;
  const out: string[] = [];
  let y = 64;
  const text = (
    value: string,
    at: { x?: number; y?: number; size: number; weight?: number; color?: Color; anchor?: string },
  ) =>
    out.push(
      `<text x="${at.x ?? LEFT}" y="${at.y ?? y}" ${paint(at.color ?? 'ink')} font-size="${at.size}" font-weight="${at.weight ?? 400}"${at.anchor ? ` text-anchor="${at.anchor}"` : ''}>${xml(value)}</text>`,
    );
  const rule = () =>
    out.push(`<rect x="${LEFT}" y="${y}" width="${RIGHT - LEFT}" height="1" ${paint('line')}/>`);

  const { tone, label, warning } = cardStatus(data);
  const title = cardTitle(data);

  text(cardLead(data), { size: 18, color: 'muted' });
  const pill = span(label) * 9 + 32;
  out.push(
    `<rect x="${RIGHT - pill}" y="${y - 24}" width="${pill}" height="36" rx="18" ${paint(`${tone}-wash`)}/>`,
  );
  text(label, { x: RIGHT - pill / 2, size: 16, weight: 600, color: tone, anchor: 'middle' });
  y += 56;
  for (const line of wrap(title, 36, 2)) {
    text(line, { size: 32, weight: 700 });
    y += 40;
  }
  text(data.sourceLabel, { y: y - 4, size: 20, weight: 600 });
  y += 28;

  if (warning) {
    const lines = wrap(warning, 72);
    const height = lines.length * 24 + 24;
    out.push(
      `<rect x="${LEFT}" y="${y}" width="${RIGHT - LEFT}" height="${height}" rx="8" ${paint(`${tone}-wash`)}/>`,
    );
    lines.forEach((line, i) => text(line, { x: LEFT + 16, y: y + 30 + i * 24, size: 17, color: tone }));
    y += height + 8;
  }

  y += 48;
  cardStats(data).forEach(({ label: name, value, missing }, i) => {
    const x = LEFT + i * 180;
    text(value, {
      x,
      size: missing || span(value) > 9 ? 20 : 32,
      weight: 600,
      color: missing ? 'muted' : 'ink',
    });
    text(name, { x, y: y + 28, size: 16, color: 'muted' });
  });
  y += 56;
  rule();
  y += 36;

  for (const { label: name, value } of cardDetails(data)) {
    text(name, { size: 17, color: 'muted' });
    for (const line of wrap(value, 56)) {
      text(line, { x: LEFT + 152, size: 17 });
      y += 28;
    }
  }

  const bill = cardSwapBill(data);
  if (bill) {
    y += 20;
    text(SWAP_BILL_TITLE, { size: 17, weight: 600 });
    y += 28;
    for (const line of [bill.headline, ...bill.lines].filter(Boolean).flatMap((words) => wrap(words, 76))) {
      text(line, { size: 17 });
      y += 26;
    }
  }

  const caveats = cardCaveats(data);
  if (caveats.length) {
    y += 20;
    for (const line of caveats.flatMap((words) => wrap(words, 84))) {
      text(line, { size: 16, color: 'muted' });
      y += 24;
    }
  }

  y += 8;
  rule();
  y += 32;
  for (const line of wrap(data.provenanceNote, 84)) {
    text(line, { size: 16, color: 'muted' });
    y += 24;
  }
  for (const line of wrap(`Made with Drawplate for Snapmaker U1${site ? ` at ${clean(site)}` : ''}`, 84)) {
    text(line, { size: 16, color: 'muted' });
    y += 24;
  }
  const height = y + 16;

  const dark = Object.entries(PALETTE)
    .map(([name, [, color]]) => `.${name}{fill:${color}}`)
    .join('');
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${WIDTH}" height="${height}" viewBox="0 0 ${WIDTH} ${height}" role="img" aria-labelledby="t d" font-family="system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif">` +
    `<title id="t">${xml(title)}</title>` +
    `<desc id="d">${xml(`${label}. ${cardLine(data)}. ${data.sourceLabel}`)}</desc>` +
    `<style>@media (prefers-color-scheme:dark){${dark}}</style>` +
    `<rect width="${WIDTH}" height="${height}" ${paint('paper')}/>` +
    out.join('') +
    '</svg>\n'
  );
}
