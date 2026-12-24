import type { CheckOptions, GcodePreviewPayload, SafeGcodePatchResult, SlicedPlate, U1GcodeVerifyReport } from './drawplate.ts';
import { placementOverflow } from './verdictScope.ts';

export type PlateOutcome = 'passed' | 'notes' | 'failed' | 'incomplete' | 'unreadable' | 'custom' | 'unchecked';

/** These are only the small per-plate decisions. Keep 3D data for the active plate only. */
type PlateBook = {
  selected?: string;
  choices: Map<string, CheckOptions>;
  outcomes: Map<string, PlateOutcome>;
};
const books = new WeakMap<object, PlateBook>();

/** An open file has its own identity even if another file has the same name. */
export function plateBook(source: object): PlateBook {
  let book = books.get(source);
  if (!book) {
    book = { choices: new Map(), outcomes: new Map() };
    books.set(source, book);
  }
  return book;
}

export const plateNumber = (plate: SlicedPlate) =>
  Number(/plate_(\d+)/i.exec(plate.entryName)?.[1] ?? plate.index);

export function plateOutcome(
  report: U1GcodeVerifyReport,
  custom: boolean,
  declared?: U1GcodeVerifyReport,
): PlateOutcome {
  if (report.verdict === 'INVALID') return 'unreadable';
  if (custom && declared && (declared.verdict === 'FAIL' || placementOverflow(declared))) return 'failed';
  if (report.verdict === 'FAIL' || placementOverflow(report)) return 'failed';
  if (report.verdict !== 'PASS') return 'incomplete';
  return custom ? 'custom' : report.advisories?.length ? 'notes' : 'passed';
}

const words: Record<PlateOutcome, string> = {
  passed: 'passed',
  notes: 'passed with notes',
  failed: 'needs attention',
  incomplete: 'not fully checked',
  unreadable: 'could not be read',
  custom: 'checked with your settings',
  unchecked: 'unchecked',
};

/** Group repeated findings about the same setting. The receipt retains all details and line numbers. */
const reviewSteps: Record<string, string> = {
  UNSUPPORTED_NOZZLE_DIAMETER: 'Drawplate checks 0.4 and 0.6 mm nozzles. This file is for another size, so it was not checked.',
  STRAY_SETTING_LINE: 'A line in the start G-code holds a setting with no command. The printer skips it. Look for a stray line break in Orca’s start G-code.',
  TOWER_CHECK_LIMITED: 'Drawplate couldn’t check every tower path. In Orca, look for overlaps with parts and supports.',
  PRIME_TOWER_MIXED_MATERIAL_RISK: 'The prime tower mixes filaments. Check its walls in Orca’s preview for thin spots.',
  BED_ADHESION_RISK: 'The bed may be too cool for the first layer. Check the bed temperature in Orca.',
  NO_BED_HEAT: 'The file never heats the bed. Set the bed temperature in Orca and slice again.',
  BED_TEMP_DROP: 'The bed cools a little after the first layer. That is normal for many filaments.',
  WEAK_PEI_SQUISH: 'Thin first-layer lines may lift. Check the first-layer line width in Orca.',
  ELEPHANT_FOOT_BRIM_DETACH: 'The brim may pull away. Check the gap between the brim and the part in Orca.',
  PRIME_TOWER_OUTSIDE_MESH: 'The prime tower starts outside the part of the bed the U1 probes. Move it inside the area your parts cover, or have the start G-code probe the full bed.',
  PRIME_TOWER_PAST_EDGE: 'The prime tower reaches just past the back of the plate. Move it 3 to 5 mm toward the front in Orca.',
  MANY_SMALL_PARTS_NO_BRIM: 'The first layer has 20 or more separate outlines and no brim. In Orca, choose Outer brim only and set Elephant foot compensation to 0.',
  PHANTOM_MULTI_EXTRUDER_VOLUME: 'A very small part has its own head, so the U1 changes heads for it. If you meant that, nothing needs changing. If not, correct its filament in Orca and slice again.',
  EXCESSIVE_SWAP_BUDGET: 'This print changes heads more than 60 times. Each change adds time. If that is what you want, nothing needs changing.',
  FIRMWARE_CRUISE_RATIO_INFO: 'Older U1 firmware may ignore a speed setting in this file.',
  REDUNDANT_M109_WAIT: 'The file waits for the nozzle to heat twice in a row.',
  PA_TOWER_RESET_RESTORED: 'The file resets flow calibration at the prime tower and restores it later.',
  HEAT_TIMED_NOT_WAITED: 'A head heats up ahead of time, and the file never waits for it. Watch the first lines after that head change.',
  SWAP_TRAVEL_NOT_LIFTED: 'At a head change, the nozzle travels without lifting first, so it can scratch the part. Check that travel in Orca’s preview.',
  PA_SENT_WHILE_OFF: 'The filament preset turns pressure advance off, but the file still sets it. Check the Flow Calibration switch before you print.',
  FLOW_AT_LIMIT: 'One head prints right at its flow limit. The small excess is slicer rounding, so it passes.',
  FLOW_LIMIT_NOT_IN_FILE: 'The file leaves out the flow limit for one filament, and that head prints fast. Check that filament’s max volumetric speed in Orca.',
  BED_HOT_FOR_LATER_MATERIAL: 'The bed is hotter than one filament likes. That filament only prints higher up, so this may be fine. Watch that it doesn’t stay soft.',
  TOOL_HEAD_NOT_KNOWN: 'This job uses a filament numbered above 4, and the file doesn’t say which head prints it. Check that the head you pick on the U1 holds that filament.',
  MATERIAL_OVERRIDE: 'Your filament choice differs from the file. Check the spool on your U1.',
  MATERIAL_HEADER_CONFLICT: 'The file lists conflicting filaments. Review them in Orca and slice again.',
  SUPPORT_SETTING_CONFLICT: 'The support settings disagree. Check Enable support in Orca and slice again.',
  MISSING_NOZZLE: 'The file leaves out a nozzle size. Confirm it before printing.',
  MISSING_MATERIAL: 'The file leaves out a filament. Check the spool on your U1.',
  UNKNOWN_POLYMER: 'Drawplate has no limits for one of these filaments. Check its settings in Orca.',
  UNCLASSIFIED_RELEASE_DEPOSITION: 'Check where the support filament prints in Orca’s preview.',
  COLD_CORE_INTRUSION: 'Move the first layer inside the heated area in Orca.',
};

export function advisoryText(code: string) {
  return reviewSteps[code] ?? 'Check the file details in the saved report before printing.';
}

/** A tower that stands off the probed bed can tear loose on layer 1, so it is read before anything else. */
const FIRST = ['PRIME_TOWER_OUTSIDE_MESH', 'PRIME_TOWER_PAST_EDGE'];
const rank = (code: string) => (FIRST.includes(code) ? 0 : 1);

export function reviewNotes(report: U1GcodeVerifyReport): string[] {
  const codes = report.advisories.map((a) => a.code).sort((a, b) => rank(a) - rank(b));
  return [...new Set(codes.map(advisoryText))];
}

/** Return to known problems first. A completed review never sends the owner round in circles. */
export function nextPlate(
  plates: SlicedPlate[],
  current: SlicedPlate,
  marks: ReadonlyMap<string, PlateOutcome>,
) {
  const others = plates.filter((p) => p.entryName !== current.entryName);
  for (const state of ['failed', 'unchecked', 'incomplete', 'unreadable']) {
    const next = others.find((p) => (marks.get(p.entryName) ?? 'unchecked') === state);
    if (next) return {
      plate: next,
      label: `${state === 'unchecked' ? 'Check' : 'Review'} Plate ${plateNumber(next)}`,
    };
  }
}

export function plateLabel(p: SlicedPlate, marks: ReadonlyMap<string, PlateOutcome>) {
  return `Plate ${plateNumber(p)} ${words[marks.get(p.entryName) ?? 'unchecked']}`;
}

/** A compact answer for the picker and the file list, including every unchecked sibling. */
export function plateSummary(plates: SlicedPlate[], marks: ReadonlyMap<string, PlateOutcome>): string {
  if (plates.length <= 3) return plates.map((p) => plateLabel(p, marks)).join(', ');
  const counts = new Map<PlateOutcome, number>();
  for (const plate of plates) {
    const outcome = marks.get(plate.entryName) ?? 'unchecked';
    counts.set(outcome, (counts.get(outcome) ?? 0) + 1);
  }
  return Array.from(counts, ([outcome, n]) =>
    outcome === 'failed' && n > 1 ? `${n} need attention` : `${n} ${words[outcome]}`,
  ).join(', ');
}

/** No download until the independent preview passed under the same policy for these exact bytes. */
export function verifiedRepair(patch?: SafeGcodePatchResult, preview?: GcodePreviewPayload): boolean {
  return !!patch?.changed && patch.afterReport.verdict === 'PASS' &&
    !placementOverflow(patch.afterReport) &&
    patch.afterReceipt.claim.verdict === 'PASS' && !!preview &&
    preview.meta.report.verdict === 'PASS' && preview.receipt.claim.verdict === 'PASS' &&
    !placementOverflow(preview.meta.report) &&
    !preview.receipt.claim.incompleteCoverage &&
    preview.receipt.receiptId === patch.afterReceipt.receiptId &&
    preview.receipt.claim.input.sha256 === patch.afterReceipt.claim.input.sha256 &&
    preview.receipt.claim.policySha256 === patch.afterReceipt.claim.policySha256;
}
