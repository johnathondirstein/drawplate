// Shared TypeScript contracts, Web Worker bridge, and plain-English guidance
// for Drawplate for Snapmaker U1. Runs 100% locally in WebAssembly.

// Types, and small rule files named in full, so node can still load this file in the tests.
import type { BedMesh, BedReport, Footprint } from './bedTopography';
import type { HeadContractReport, LiveHeadState, SlicedHeadRequirement } from './headSolver';
import { HEAD_COLORS, POLYMERS, safeHex, type Tone } from './basics.ts';
import { convertNozzle, type ConvertNozzle } from './projectNozzle.ts';
import { placementOverflow } from './verdictScope.ts';
import { EARLY_ID, engineKey, openWorker, sampleRequest, takeEarlyWorker } from './earlyWorker.ts';

export { HEAD_COLORS, onPublicSite, POLYMERS, REPO_PUBLIC, REPO_URL, safeHex, type Tone } from './basics.ts';

export const BED_MM = 270;

/** Overhang whose support starts on the bed, and overhang whose support lands on the model. */
export const SCAR_BED = '#DC2626';
export const SCAR_MODEL = '#D97706';
/** Head 2's teal, distinct from the action accent, for a release layer. */
export const SCAR_RELEASE = '#0D9488';

export type Heater = 'nozzle' | 'bed';

export interface ViolationMarker {
  /** Which heater a temperature finding is about, and the hottest it may be set to. */
  heater?: Heater;
  limitC?: number;
  line: number;
  layer: number;
  xMm: number;
  yMm: number;
  zMm: number;
  code: string;
  head: number;
  detail: string;
  snippet: string;
  candidateSafeFeedrateMmMin?: number | null;
}

export interface HeadVerifySummary {
  extrudingMoves: number;
  depositedMm3: number;
  movingDepositedMm3: number;
  peakFlowMm3S: number;
  peakMovingFlowMm3S: number;
  peakStationaryFlowMm3S: number;
  maxTempTargetC: number;
  estimatedGrams: number;
  firstModelDepositionLine?: number | null;
  firstModelDepositionLayer?: number | null;
  firstModelDepositionZMm?: number | null;
  used: boolean;
}

export interface GcodeViolation {
  line: number;
  code: string;
  detail: string;
  heater?: Heater;
  limitC?: number;
}

/** Volume one head laid down, by what it was printing. */
export interface HeadFeatureExtrusion {
  head: number;
  modelMm3: number;
  supportBodyMm3: number;
  supportInterfaceMm3: number;
  primeTowerMm3: number;
  otherMm3: number;
}

/** Which heads printed support contact layers, and whether any of them also printed the model. */
export interface SupportInterfaceProof {
  interfaceHeads: number[];
  isolatedReleaseHeads: number[];
  contaminatedReleaseHeads: number[];
  totalSupportInterfaceMm3: number;
  primeTowerMm3: number;
}

export interface FeatureExtrusionSummary {
  heads: HeadFeatureExtrusion[];
  supportInterfaceProof?: SupportInterfaceProof | null;
  supportLayers?: SupportLayerEvidence | null;
}

export interface SupportCrossing {
  supportHead: number;
  supportLayer: number;
  supportLine: number;
  supportZMm: number;
  modelHead: number;
  modelLayer: number;
  modelLine: number;
  modelZMm: number;
  supportPathMm: [[number, number], [number, number]];
  modelPathMm: [[number, number], [number, number]];
  xyMm: [number, number];
}

export interface SupportLayerEvidence {
  topLayers: number | null;
  bottomLayers: number | null;
  topSpacingMm: number | null;
  bottomSpacingMm: number | null;
  settingsConflict: boolean;
  interfaceByHead: [number, number][][];
  rangesIncomplete: boolean;
  underBridge: SupportCrossing | null;
  aboveSurface: SupportCrossing | null;
  bodyUnderBridge: SupportCrossing | null;
  bodyAboveSurface: SupportCrossing | null;
  searchLimited: boolean;
}

export interface BedThermalWindowSummary {
  layer1ModelHeads: number[];
  layer1Polymers: string[];
  requiredMinC: number;
  allowedMaxC: number;
  feasible: boolean;
  commandedLayer1BedC?: number | null;
}

export interface SplitPlateSummary {
  plateIndex: number;
  label: string;
  recommendedBedTempC: number;
  bedWindowC: [number, number];
  headsUsed: number[];
  polymersUsed: string[];
  objectCount: number;
  objectNames: string[];
  enablePrimeTower: boolean;
  primaryHead: number;
  arachneAndBrimApplied: boolean;
  /** One bed temperature holds and does not soften any model filament on this plate. */
  compatible: boolean;
  /** The bed window is inverted and splitting by object cannot fix it. */
  unresolved: boolean;
  /** Every print setting the split added or rewrote on this plate. */
  changedSettings?: SettingChange[];
}

/** One project setting before and after. No `from` means it was added. */
export interface SettingChange {
  key: string;
  from?: string;
  to?: string;
}

export interface PlateSplitReport {
  totalObjects: number;
  sourceWindowFeasible: boolean;
  sourceRequiredMinC: number;
  sourceAllowedMaxC: number;
  needsSplit: boolean;
  conflictSummary?: string | null;
  internallyConflictingObjects?: string[];
  warnings?: string[];
  plates: SplitPlateSummary[];
}

export interface SplitPlatesPayload {
  report: PlateSplitReport;
  plates: Uint8Array[];
  elapsedMs: number;
}

export interface ClosedLoopRunAudit {
  schema: string;
  verdict: 'VERIFIED' | 'INCOMPLETE' | 'FAILED' | string;
  passed: boolean;
  gcodeSha256: string;
  telemetrySha256: string;
  peelReceiptSha256?: string | null;
  chainSha256: string;
  gcode: {
    verdict: string;
    passed: boolean;
    layerCount: number;
    toolchangeCount: number;
    totalEstimatedGrams: number;
    effectiveMaxBedTempC: number;
  };
  telemetry: {
    rowCount: number;
    filename?: string | null;
    finalState: string;
    maxLayerReached: number;
    totalLayersReported: number;
    completionPct: number;
    printDurationS: number;
    totalDurationS: number;
    filamentUsedMm: number;
    maxBedTempC: number;
    minBedTempPrintingC?: number | null;
    errorCount: number;
    retryCount: number;
    exceptionRows: number;
  };
  swapCalibration: {
    measuredSwaps: number;
    minSwapS?: number | null;
    medianSwapS?: number | null;
    maxSwapS?: number | null;
    nominalSlicerSwapS: number;
    calibratedU1SwapS: number;
    predictedSlicerSwapOverheadS: number;
    calibratedSwapOverheadS: number;
    deltaSecondsPer100Swaps: number;
  };
  peelEvidence?: {
    verdict?: string | null;
    roughnessRatio?: number | null;
    orangeSpecks?: number | null;
    summary?: string | null;
  } | null;
  checks: Array<{ id: string; passed: boolean; detail: string }>;
  findings: string[];
}

export interface U1GcodeVerifyReport {
  verdict: 'PASS' | 'FAIL' | 'INCOMPLETE' | 'INVALID' | string;
  passed: boolean;
  incompleteCoverage: boolean;
  totalLines: number;
  layerCount: number;
  totalExtrudingMoves: number;
  toolchangeCount: number;
  maxZMm: number;
  totalEstimatedGrams: number;
  effectiveMaxBedTempC: number;
  detectedFromHeaders: boolean;
  headPolymers: [string, string, string, string];
  /** "detected", "default", "missing", "unknown" or "user-confirmed", one per head. */
  materialSources?: string[];
  headFlowCapsMm3S: [number, number, number, number];
  headNozzleMm: [number | null, number | null, number | null, number | null];
  heads: [HeadVerifySummary, HeadVerifySummary, HeadVerifySummary, HeadVerifySummary];
  paAuthorityConflict: boolean;
  totalViolationCount: number;
  violationCountsByCode: Record<string, number>;
  unknownMacrosSeen: string[];
  violations: GcodeViolation[];
  /** A sample of the notes. `advisoryCountsByCode` has the full totals, in engines from ruleset 3. */
  advisories: GcodeViolation[];
  advisoryCountsByCode?: Record<string, number>;
  featureExtrusion?: FeatureExtrusionSummary | null;
  bedThermalWindow?: BedThermalWindowSummary | null;
  /** Min X, min Y, max X, max Y of everything extruded on Layer 1. */
  layer1BoundsMm?: [number, number, number, number] | null;
  /** The rest are reported by newer engines only. */
  overrideActive?: boolean;
  fileDeclaredPolymers?: (string | null)[] | null;
  appliedPolymers?: (string | null)[] | null;
  fileDeclaredNozzleMm?: number | (number | null)[] | null;
  detailsTruncated?: boolean;
  detailsShown?: number;
  detailsTotal?: number;
}

export interface ToolpathPreviewMeta {
  report: U1GcodeVerifyReport;
  layerZMm: number[];
  layerSegmentOffsets: number[];
  totalSegmentsSeen: number;
  retainedSegments: number;
  decimated: boolean;
  markers: ViolationMarker[];
}

export interface ReceiptFinding {
  line: number;
  code: string;
}

export interface FlightCheckClaim {
  engine: string;
  ruleset: number;
  printer: string;
  input: {
    sha256: string;
    bytes: number;
  };
  policySha256: string;
  verdict: string;
  incompleteCoverage: boolean;
  findings: ReceiptFinding[];
  counts: {
    layers: number;
    toolchanges: number;
    extrudingMoves: number;
    totalViolations: number;
  };
}

export interface FlightCheckTelemetry {
  peakFlowsMm3S: [number, number, number, number];
  capsMm3S: [number, number, number, number];
  estimatedGrams: number;
  maxZMm: number;
}

export interface FlightCheckReceipt {
  schema: string;
  receiptId: string;
  claim: FlightCheckClaim;
  telemetry: FlightCheckTelemetry;
  attestation: string | null;
}

export interface GcodePreviewPayload {
  meta: ToolpathPreviewMeta;
  receipt: FlightCheckReceipt;
  segments: Float32Array;
  elapsedMs: number;
}

export interface TranspiledSlotMapping {
  sourceSlot: number;
  sourceMaterial: string;
  sourceHex: string;
  assignedToolhead: number;
  u1Material: string;
  u1Hex: string;
  deltaE00: number;
  zRangeMm: [number, number];
  dockedReloadAtZMm?: number | null;
}

export interface SupportStatus {
  /** The project has supports on and a compatible spool that no part needs. */
  eligible: boolean;
  /** The clean-release layer is in the converted file. */
  active: boolean;
  /** Head that prints the release layer, counted from 1. */
  interfaceExtruder?: number | null;
  reason: string;
}

/** What happened to a request for easy-peel supports. */
export interface ReleaseSupportStatus {
  requested: boolean;
  applied: boolean;
  /** Head that prints the release layer, counted from 1. */
  head: number | null;
  material: string | null;
  reason: string;
}

/** Overhang area that needs support, split by where that support would start. */
export interface ScarMapSummary {
  thresholdDeg: number;
  bedAreaCm2: number;
  modelAreaCm2: number;
  totalAreaCm2: number;
  bedTris: number;
  modelTris: number;
}

export interface BambuTranspileReceipt {
  supportStatus?: SupportStatus;
  releaseSupport?: ReleaseSupportStatus | null;
  sourceSlicer: string;
  plateCount: number;
  objectCount: number;
  triangleCount: number;
  preservedPaintTriangles: number;
  preservedModifiers: number;
  strippedGcodeTokens: string[];
  /** The project's own G-code settings that are not in the converted file. */
  removedGcodeSettings?: string[];
  changedSettings?: SettingChange[];
  mappedSlots: TranspiledSlotMapping[];
  polymerWarnings: string[];
  assumedObjectFilaments?: boolean;
  reconciledBedTempC: number;
  summary: string;
}

export interface FidelityDiffReport {
  sourceObjects: number;
  outputObjects: number;
  sourceTriangles: number;
  outputTriangles: number;
  outputExtruders: number[];
  fitsU1Bed: boolean;
  warnings: string[];
  autoCentered?: boolean;
  suspectedUnit?: 'inch' | 'meter' | null;
}

export interface VisualCompilerReport {
  ok: boolean;
  elapsedMs: number;
  collidingPartPairs: number;
  outOfBoundsParts: number;
  blockingIssues: string[];
  advisoryIssues: string[];
  issues: string[];
  suggestedScaleBuddy: string;
}

export interface ConvertInspectReport {
  receipt: BambuTranspileReceipt;
  fidelityDiff: FidelityDiffReport;
  xrayReport: VisualCompilerReport | null;
  xrayError: string | null;
  scarMap?: ScarMapSummary | null;
  releaseSupport?: ReleaseSupportStatus | null;
}

/** Triangles of the converted project in plate millimeters. `heads` holds 0 to 3, one per triangle. */
export interface ProjectMesh {
  positions: Float32Array;
  heads: Uint8Array;
  /** The color each head carries in the converted file. */
  colors: string[];
  /** One per triangle: 0 clean, 1 support starts on the bed, 2 support lands on the model. */
  scarClasses?: Uint8Array;
}

type Binary = ArrayBuffer | ArrayBufferView | null | undefined;

/** One buffer to read from, whichever way the worker chose to send the bytes. */
function asBuffer(data: Binary): ArrayBuffer | undefined {
  if (!data?.byteLength) return undefined;
  if (data instanceof ArrayBuffer) return data;
  const copy = new Uint8Array(data.byteLength);
  copy.set(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
  return copy.buffer;
}

/** The engine sends no mesh for very large projects, so null is a normal answer. */
function readMesh(
  positions: ArrayBuffer | undefined,
  extruders: ArrayBuffer | undefined,
  slots: TranspiledSlotMapping[],
  scars: ArrayBuffer | undefined,
): ProjectMesh | null {
  if (!positions || !extruders) return null;
  const mesh = {
    positions: new Float32Array(positions),
    heads: new Uint8Array(extruders).map((e) => Math.max(1, Math.min(4, e)) - 1),
    colors: HEAD_COLORS.map((color, head) =>
      safeHex(slots.find((s) => s.assignedToolhead === head)?.u1Hex, color),
    ),
  };
  if (mesh.positions.length !== mesh.heads.length * 9) return null;
  const scarClasses = scars && new Uint8Array(scars);
  return scarClasses?.length === mesh.heads.length ? { ...mesh, scarClasses } : mesh;
}

export interface Convert3mfPayload {
  report: ConvertInspectReport;
  mesh: ProjectMesh | null;
  output3mfBytes: Uint8Array;
  xrayPngBytes: Uint8Array | null;
  /** A short ID for exactly the output bytes, worked out in the worker. */
  contentId: string;
  /** The nozzle size it was made for, and where that size came from. */
  nozzle: ConvertNozzle;
  elapsedMs: number;
}

export interface SlicedPlate {
  index: number;
  entryName: string;
  bytes: number;
}

/** What a sliced archive says about itself, before any plate is checked. */
export interface SlicedArchive {
  plates: SlicedPlate[];
  printerModel: string | null;
  isU1Printer: boolean;
  has3dModel: boolean;
  archiveNozzleMm: number | null;
  archiveNozzlesMm: number[];
  archivePolymers: string[];
  /** Each head's own flow limit from the archive, for a G-code that leaves it out. */
  archiveFlowLimitsMm3S: (number | null)[];
}

export interface ProofCaseResult {
  id: string;
  category: string;
  title?: string;
  summary?: string;
  passed: boolean;
  expected: string;
  observed: string;
}

export interface SafePatchLineDiff {
  line: number;
  code: string;
  reason: string;
  before: string;
  after: string;
}

export interface SafeGcodePatchResult {
  changed: boolean;
  changes: SafePatchLineDiff[];
  patchedGcode: string;
  afterReport: U1GcodeVerifyReport;
  afterReceipt: FlightCheckReceipt;
  note: string;
}

export interface ProofSuiteReport {
  passed: boolean;
  totalCases: number;
  passedCases: number;
  failedCases: number;
  cases: ProofCaseResult[];
}

export interface CockpitHeadStatus {
  head: number;
  material: string;
  colorHex: string | null;
  tempC: number | null;
  targetC: number | null;
  status: string;
  usedGrams?: number | null;
  spoolRemainingGrams?: number | null;
}

export interface CockpitStatus {
  mode: 'RECORDED_DEMO' | 'LIVE' | 'DISCONNECTED' | string;
  observedAtIso?: string;
  stale?: boolean;
  printerModel?: string;
  nozzleConfig?: string;
  jobName?: string;
  state?: string;
  layer?: number;
  totalLayers?: number;
  progressPct?: number;
  bedTempC?: number | null;
  bedTargetC?: number | null;
  activeHead?: number;
  event?: string;
  disclaimer?: string;
  note?: string;
  heads?: CockpitHeadStatus[];
}

export type SampleId = 'tpu-spike' | 'cold-heat' | 'clean-four-head';

export interface OrcaRecipe {
  /** Where to click first, so the breadcrumb makes sense. */
  start?: string;
  breadcrumb: string;
  setting: string;
  action: string;
  copyValue: string;
}

/**
 * The number to type into Max volumetric speed for one head. The setting is a
 * volume per second, so it comes from the head's own cap with 5% headroom and is
 * never a travel speed.
 */
export function safeFlowCap(report: U1GcodeVerifyReport, head: number): number | null {
  const cap = report.headFlowCapsMm3S[head - 1];
  if (!(cap > 0)) return null;
  const safeCap = Math.floor(cap * 0.95 * 10) / 10;
  return safeCap;
}

/** The head the finding's own message names, as "Head 3" or the tool number "T2". */
function namedHead(detail: string): number | null {
  const head = /\bHead ([1-4])\b/.exec(detail);
  if (head) return Number(head[1]);
  const tool = /\bT([0-3])\b/.exec(detail);
  return tool ? Number(tool[1]) + 1 : null;
}

/** The head this finding is about, or null when neither its message nor its marker says. */
export function diagnosticHead(marker: ViolationMarker): number | null {
  const marked = marker.head >= 1 && marker.head <= 4 ? marker.head : null;
  // A cold head is named in the message. The marker only says which head was last drawn.
  if (marker.code === 'COLD_EXTRUSION') return namedHead(marker.detail) ?? marked;
  return marked ?? namedHead(marker.detail);
}

/** The head a problem belongs to. Whole-file problems fall back to the hardest-working head. */
export function problemHead(marker: ViolationMarker, report: U1GcodeVerifyReport): number {
  const named = diagnosticHead(marker);
  if (named !== null) return named;
  const load = report.heads.map((h, i) => h.peakFlowMm3S / (report.headFlowCapsMm3S[i] || 1));
  return load.indexOf(Math.max(...load)) + 1;
}

/** Older engines do not name the heater, but their message always names the bed. */
export const heaterOf = (marker: ViolationMarker): Heater =>
  marker.heater ?? (/\bbed\b/i.test(marker.detail) ? 'bed' : 'nozzle');

/** Everyday nozzle temperatures, the same ones the engine writes into converted projects. */
const NOZZLE_C: Record<string, number> = {
  PVA: 205,
  PLA: 215,
  TPU: 228,
  PEBA: 235,
  PETG: 245,
  'PETG-CF': 255,
  ABS: 260,
  ASA: 260,
  PA: 275,
  PC: 285,
};

/** The hottest any U1 head may be asked to go. */
export const U1_MAX_NOZZLE_C = 300;

/** Lowest and highest nozzle temperature each filament may be told to print at. */
export const NOZZLE_WINDOW_C: Record<string, readonly [number, number]> = {
  PVA: [180, 240],
  PLA: [185, 245],
  TPU: [200, 255],
  PEBA: [210, 265],
  PETG: [220, 270],
  'PETG-CF': [230, 280],
  ABS: [230, 280],
  ASA: [235, 285],
  PA: [240, 300],
  PC: [255, 300],
};

/**
 * A nozzle temperature that is safe to put in front of someone as G-code, or null when there is
 * none. `asked` is kept when it is already inside the window. A missing or out of range value
 * becomes the everyday temperature for the filament. `limit` and `floor` come from the finding, and
 * when they leave no room nothing is suggested.
 */
export function safeNozzleTarget(
  filament: string,
  asked?: number,
  limit?: number,
  floor?: number,
): number | null {
  const window = NOZZLE_WINDOW_C[filament];
  if (!window) return null;
  const low = Math.ceil(Math.max(window[0], floor || 0));
  const high = Math.floor(Math.min(window[1], U1_MAX_NOZZLE_C, limit || U1_MAX_NOZZLE_C));
  if (low > high) return null;
  const wanted = Math.round(asked ?? 0);
  if (wanted >= low && wanted <= high) return wanted;
  return Math.max(low, Math.min(high, NOZZLE_C[filament]));
}

const editFilament = (which: string) =>
  `On the Prepare tab, click the edit icon next to ${which}.`;

/** Findings where one Orca setting is the better fix, because Print Plate then works as usual. */
export const isOrcaFirst = (code: string) =>
  code === 'VOLUMETRIC_OVERFLOW' || code === 'EXCESSIVE_TEMPERATURE' ||
  code === 'PRIME_TOWER_CROSSES_PART';

/** One recipe for each setting to change, however many moves share the same cause. */
export function orcaFixes(markers: ViolationMarker[], report: U1GcodeVerifyReport): OrcaRecipe[] {
  const fixes = new Map<string, OrcaRecipe>();
  for (const marker of markers) {
    const recipe = orcaFixRecipe(marker, report);
    const key = [recipe.start, recipe.breadcrumb, recipe.setting].join('|');
    if (!fixes.has(key)) fixes.set(key, recipe);
  }
  return [...fixes.values()];
}

function temperatureRecipe(marker: ViolationMarker, report: U1GcodeVerifyReport): OrcaRecipe {
  if (heaterOf(marker) === 'bed') {
    const limit = Math.floor(marker.limitC || report.effectiveMaxBedTempC || 65);
    return {
      start: editFilament('each filament this print uses'),
      breadcrumb: 'Filament > Bed temperature > Textured PEI Plate',
      setting: `Set First layer and Other layers to ${limit} or lower`,
      action: 'Lower the plate temperature so the softest filament in this print keeps its shape.',
      copyValue: String(limit),
    };
  }
  const head = problemHead(marker, report);
  const filament = report.headPolymers[head - 1];
  const limit = marker.limitC ? Math.floor(marker.limitC) : undefined;
  const target = safeNozzleTarget(filament, NOZZLE_C[filament], limit);
  return {
    start: editFilament(`the filament on Head ${head}`),
    breadcrumb: 'Filament > Print temperature > Nozzle',
    setting: target
      ? `Set First layer and Other layers to ${target}` +
        (limit && limit > target ? `, and never above ${limit}` : '')
      : 'Use the temperature printed on your spool' + (limit ? `, and never above ${limit}` : ''),
    action: `Lower the nozzle temperature for the ${known(filament) ? filament : 'filament'} on Head ${head}.`,
    copyValue: target ? String(target) : '',
  };
}

/**
 * Z-hop only lifts the travel after a retraction. A head change, homing and custom G-code move the
 * head by themselves, so the finding's own words decide which setting can help.
 */
function travelRecipe({ detail, snippet = '' }: ViolationMarker): OrcaRecipe {
  if (/tool switch|pickup|to dock/i.test(detail) || /^\s*T[0-3]\b/.test(snippet))
    return {
      breadcrumb: 'Printer Settings > Machine G-code > Change filament G-code',
      setting:
        'Lift Z above the print before the head change. When printing By object, leave more room between parts or re-orient them',
      action: 'The head change moves too low. Z-hop when retracting does not lift this move.',
      copyValue: '',
    };
  if (/\bG28\b/.test(detail) || /^\s*G28\b/.test(snippet))
    return {
      breadcrumb: 'Printer Settings > Machine G-code',
      setting: 'Remove the G28 that runs in the middle of the print, or lift Z above the print first',
      action: 'Homing moves through printed plastic. Z-hop when retracting does not lift this move.',
      copyValue: '',
    };
  if (/SET_GCODE_OFFSET|RESTORE_GCODE_STATE|unreferenced origin|unretraction prefix/i.test(detail))
    return {
      breadcrumb: 'Printer Settings > Machine G-code',
      setting: 'Lift Z above the print before the custom command moves the head',
      action: 'This move is too low. Z-hop when retracting does not lift it.',
      copyValue: '',
    };
  return {
    breadcrumb: 'Printer Settings > Extruder > Z-hop when retracting',
    setting: 'Set it to 0.6 or higher',
    action: 'Lift the nozzle higher when it moves between parts.',
    copyValue: '0.6',
  };
}

/** The thinnest first layer line finish.rs accepts, 119% of the nozzle, rounded up to 0.01 mm. */
function minFirstLayerLineMm(report: U1GcodeVerifyReport): number {
  const used = report.headNozzleMm.find((mm, i) => mm && report.heads[i].used);
  // Whole hundredths first: 0.4 * 119 is 47.6 plus a rounding error, never a reason to go up a step.
  return Math.ceil(Math.round((used || report.headNozzleMm[0] || 0.6) * 119 * 1000) / 1000) / 100;
}

export function orcaFixRecipe(marker: ViolationMarker, report: U1GcodeVerifyReport): OrcaRecipe {
  const head = problemHead(marker, report);
  if (marker.code === 'VOLUMETRIC_OVERFLOW') {
    const safeCap = safeFlowCap(report, head);
    return {
      start: editFilament(`the filament on Head ${head}`),
      breadcrumb: 'Filament > Volumetric speed limitation > Max volumetric speed',
      setting: safeCap === null ? 'Lower the number' : `Set it to ${safeCap}`,
      action: `Tell Snapmaker Orca how fast the filament on Head ${head} can melt.`,
      copyValue: safeCap === null ? '' : String(safeCap),
    };
  }
  if (marker.code === 'EXCESSIVE_TEMPERATURE') return temperatureRecipe(marker, report);
  switch (marker.code) {
    case 'COLD_EXTRUSION': {
      const affected = diagnosticHead(marker);
      // The target in force at the offending line, when the finding reports one.
      const atLine = Number(/\btarget=([\d.]+)/.exec(marker.detail)?.[1]) || 0;
      const floor = Number(/\bmin=([\d.]+)/.exec(marker.detail)?.[1]) || undefined;
      const target =
        affected === null
          ? null
          : safeNozzleTarget(
              report.headPolymers[affected - 1],
              atLine || report.heads[affected - 1]?.maxTempTargetC,
              undefined,
              floor,
            );
      const on = affected === null ? 'the head that starts cold' : `Head ${affected}`;
      if (target === null)
        // No line to paste. A wrong temperature in start G-code is worse than none.
        return {
          start: editFilament(affected === null ? 'that filament' : `the filament on ${on}`),
          breadcrumb: 'Filament > Print temperature > Nozzle',
          setting: 'Set it to the temperature printed on your spool, then slice again',
          action: `Make sure ${on} is hot before it prints.`,
          copyValue: '',
        };
      return {
        breadcrumb: 'Printer Settings > Machine G-code > Machine start G-code',
        setting: `Add a line that waits for ${on} to heat up`,
        action: `Make the printer wait until ${on} is hot before it prints.`,
        copyValue: `M109 S${target} T${affected! - 1}`,
      };
    }
    case 'BED_TEMP_DROP':
      return {
        start: editFilament('each filament this print uses'),
        breadcrumb: 'Filament > Bed temperature > Textured PEI Plate',
        setting: 'Set Other layers to the same number as First layer',
        action: 'Keep the bed at one temperature so the print stays stuck down.',
        copyValue: '',
      };
    case 'IMPOSSIBLE_BED_WINDOW':
      return {
        breadcrumb: 'Drawplate Studio > Split incompatible bed temperatures',
        setting: 'Split into separate plates by bed temperature (or run drawplate split)',
        action: 'Layer 1 mixes filaments that cannot share one Textured PEI bed temperature. Print them on separate plates.',
        copyValue: '',
      };
    case 'COLD_CORE_INTRUSION':
      return {
        breadcrumb: 'Prepare > Move',
        setting:
          'Keep everything on the first layer, brim included, between 22 and 248 mm in X and 24 and 248 mm in Y',
        action: 'Move the print onto the flat, evenly heated middle of the plate.',
        copyValue: '',
      };
    case 'WEAK_PEI_SQUISH': {
      const width = minFirstLayerLineMm(report).toFixed(2);
      return {
        breadcrumb: 'Process > Quality > Line width > First layer',
        setting: `Set it to ${width} mm or wider`,
        action: 'Print wider first layer lines so they press into the textured plate.',
        copyValue: width,
      };
    }
    case 'ELEPHANT_FOOT_BRIM_DETACH':
      return {
        breadcrumb: 'Process > Quality > Precision > Elephant foot compensation',
        setting: 'Set it to 0, then set the brim-object gap to 0.08 mm or less',
        action: 'Keep the brim attached to the part.',
        copyValue: '0',
      };
    case 'PHANTOM_MULTI_EXTRUDER_VOLUME':
      return {
        breadcrumb: 'Prepare > Objects',
        setting: `Find the small part set to Head ${head}. If it is meant to use that head, nothing needs changing. If not, correct its filament and slice again`,
        action: `Check the filament on the small part for Head ${head}.`,
        copyValue: '',
      };
    case 'EXCESSIVE_SWAP_BUDGET':
      return {
        breadcrumb: 'Prepare > Plates',
        setting:
          'If you want fewer head changes, move single-color parts to their own plate. If not, nothing needs changing',
        action: 'Check that this many head changes is what you want.',
        copyValue: '',
      };
    case 'UNSUPPORTED_OVERHANG_NO_SUPPORT':
      return {
        breadcrumb: 'Process > Support > Enable support',
        setting: 'Turn it on, or flatten the angled bottom edge of the model',
        action: 'Give the overhang something to print on.',
        copyValue: '',
      };
    case 'PRIME_TOWER_CROSSES_PART':
      return {
        breadcrumb: 'Prepare > Prime tower',
        setting: 'Drag the tower to an empty spot on the plate',
        action: 'Slice again. Check that the tower clears the parts and supports in Preview.',
        copyValue: '',
      };
    case 'PRIME_TOWER_PAST_EDGE':
      return {
        breadcrumb: 'Prepare > Prime tower',
        setting: 'Move the tower 3 to 5 mm toward the front of the plate',
        action: 'Slice again. The whole tower should sit on the plate in Preview.',
        copyValue: '',
      };
    case 'PRIME_TOWER_OUTSIDE_MESH':
      return {
        breadcrumb: 'Prepare > Prime tower',
        setting: 'Drag the tower beside your parts, inside the area they cover. Or set up the start G-code to probe the full bed',
        action: 'The U1 only probes the bed around your parts, so it does not know the height under the tower.',
        copyValue: '',
      };
    case 'MANY_SMALL_PARTS_NO_BRIM':
      return {
        breadcrumb: 'Process > Others > Brim type',
        setting:
          'Choose Outer brim only, or add anchor tabs to the small parts. Then set Elephant foot compensation to 0 under Quality',
        action: 'Give each small part more to hold on to.',
        copyValue: '',
      };
    case 'FILAMENT_AMOUNT_MISMATCH':
      return {
        breadcrumb: 'Printer Settings > Extruder > Extra length on restart',
        setting: 'Set it to 0, and remove any M221 line from your custom G-code',
        action: 'To print with more or less filament, change the flow ratio of the filament instead.',
        copyValue: '0',
      };
    case 'NOZZLE_ON_BED':
      return {
        breadcrumb: 'Printer Settings > Machine G-code',
        setting: 'Remove any Z offset from your custom G-code',
        action: 'The nozzle would scrape the plate. Slice again without the offset.',
        copyValue: '',
      };
    case 'PRINTS_IN_AIR':
      return {
        breadcrumb: 'Printer Settings > Machine G-code',
        setting: 'Remove any X, Y or Z offset from your custom G-code',
        action: 'Slice again, then look in Preview for a gap or a sideways step between layers.',
        copyValue: '',
      };
    case 'BLOB_ON_PART':
      return {
        breadcrumb: 'Printer Settings > Machine G-code > Change filament G-code',
        setting: 'Move any purge in your custom G-code onto the prime tower',
        action: 'Keep the purge off the part.',
        copyValue: '',
      };
    case 'PRINTS_AFTER_JOB_END':
      return {
        breadcrumb: 'Printer Settings > Machine G-code',
        setting: 'Remove the command that ends the job early from your custom G-code',
        action: 'The end command has to come after the last printed line.',
        copyValue: '',
      };
    case 'LAYER_FLOW_EXCESS':
      return {
        start: editFilament(`the filament on Head ${head}`),
        breadcrumb: 'Filament > Flow ratio and Pressure Advance > Flow ratio',
        setting: 'Set it back to the value the filament preset came with',
        action: 'If the flow ratio is right, look for a height range or custom G-code at that layer.',
        copyValue: '',
      };
    case 'TRAVEL_THROUGH_DEPOSITED_PART':
      return travelRecipe(marker);
    case 'DECLARED_NOZZLE_MISMATCH':
    case 'MIXED_DIAMETER_FIRMWARE_BLOCKED':
      return {
        breadcrumb: 'Prepare > Printer preset > Snapmaker U1 nozzle size',
        setting: 'Choose the nozzle size fitted to all four heads',
        action: 'Stock U1 firmware stops at the start if the nozzle size in the file is wrong.',
        copyValue: '',
      };
    case 'PA_AUTHORITY_CONFLICT':
      return {
        start: editFilament('each filament this print uses'),
        breadcrumb: 'Filament > Flow ratio and Pressure Advance > Enable pressure advance',
        setting: 'Turn it off and let the U1 calibrate itself',
        action: 'Use one flow calibration, not two.',
        copyValue: '',
      };
    case 'OUT_OF_ENVELOPE':
      return {
        breadcrumb: 'Prepare > Arrange',
        setting: 'Move the model and the prime tower fully onto the plate',
        action: 'Part of the print sits outside the U1 plate.',
        copyValue: '',
      };
    case 'TARGET_PRINTER_MISMATCH':
      return {
        breadcrumb: 'Prepare > Printer',
        setting: 'Choose Snapmaker U1 with the nozzle size you have fitted',
        action: 'Slice the model again for the U1.',
        copyValue: '',
      };
    case 'PROGRAM_TRUNCATED':
    case 'LAYER_SEQUENCE_GAP':
    case 'LAYER_COUNT_MISMATCH':
      return {
        breadcrumb: 'Prepare',
        setting: 'Open the project this file was sliced from',
        action: 'Slice the plate again and export a new file. Let the save finish before you copy it.',
        copyValue: '',
      };
    default:
      return {
        breadcrumb: 'Preview',
        setting: isPlaced(marker) ? 'Look at the marked spot before you print' : 'Look through the layers before you print',
        action: problemTodo(marker.code),
        copyValue: '',
      };
  }
}

/** A filament name the engine has limits for. */
export const known = (name: string) => (POLYMERS as readonly string[]).includes(name);

/**
 * Every problem the checker can report: what to call it, and one thing to do about it. A name never
 * falls back to an engine code. web/test/verdict-states.test.mjs reads the codes from the Rust source
 * and fails when one of them is missing here.
 */
export const CODE_HELP: Record<string, { name: string; todo: string }> = {
  TARGET_PRINTER_MISMATCH: {
    name: 'Made for another printer',
    todo: 'Choose Snapmaker U1 as the printer in Snapmaker Orca, then slice again.',
  },
  PROGRAM_TRUNCATED: {
    name: 'The end of the file is missing',
    todo: 'Export it again from Snapmaker Orca, and let the save finish before you copy it.',
  },
  LAYER_COUNT_MISMATCH: {
    name: 'The layer count does not add up',
    todo: 'Slice again in Snapmaker Orca and export a new file.',
  },
  LAYER_SEQUENCE_GAP: {
    name: 'Layers are missing',
    todo: 'Slice again in Snapmaker Orca and export a new file.',
  },
  MISSING_HEAD_DEPOSITION: {
    name: 'A head you need never prints',
    todo: 'Slice again, then check in Preview that every filament prints.',
  },
  UNEXPECTED_HEAD_USED: {
    name: 'Uses a head you did not plan for',
    todo: 'Check which filament each part uses in Snapmaker Orca, then slice again.',
  },
  WAIT_WITHOUT_HEAT: {
    name: 'Waits for heat that was never turned on',
    todo: 'Set the nozzle and bed temperatures in the filament settings, then slice again.',
  },
  PA_TOWER_RESET: {
    name: 'Flow calibration resets on the prime tower',
    todo: 'Check the pressure advance setting of each filament in Snapmaker Orca, then slice again.',
  },
  VOLUMETRIC_OVERFLOW: {
    name: 'Pushing filament faster than it can melt',
    todo: 'Lower Max volumetric speed for that filament, then slice again.',
  },
  COLD_EXTRUSION: {
    name: 'Nozzle starts before reaching temperature',
    todo: 'Make the printer wait for that head to heat up before it prints.',
  },
  EXCESSIVE_TEMPERATURE: {
    name: 'Temperature exceeds active filament limit',
    todo: 'Lower the temperature in the filament settings, then slice again.',
  },
  BED_TEMP_DROP: {
    name: 'Bed cools down mid-print',
    todo: 'Set the bed temperature for Other layers to the same number as First layer.',
  },
  IMPOSSIBLE_BED_WINDOW: {
    name: 'Layer 1 mixes incompatible bed temperatures',
    todo: 'Print those filaments on separate plates.',
  },
  COLD_CORE_INTRUSION: {
    name: 'First layer reaches the cold edge of the bed',
    todo: 'Move the print toward the middle of the plate.',
  },
  WEAK_PEI_SQUISH: {
    name: 'First layer lines are too thin to grip the plate',
    todo: 'Set a wider first layer line, then slice again.',
  },
  ELEPHANT_FOOT_BRIM_DETACH: {
    name: 'Elephant foot setting pulls the brim off the part',
    todo: 'Set Elephant foot compensation to 0, then slice again.',
  },
  PHANTOM_MULTI_EXTRUDER_VOLUME: {
    name: 'A very small part on its own head adds swaps',
    todo: 'If the small part is meant to use that head, nothing needs changing. If not, correct its filament, then slice again.',
  },
  EXCESSIVE_SWAP_BUDGET: {
    name: 'More than 60 head swaps in one print',
    todo: 'If that is what you want, nothing needs changing. For fewer, move single-color parts to their own plate.',
  },
  UNSUPPORTED_OVERHANG_NO_SUPPORT: {
    name: 'Overhang printed with supports turned off',
    todo: 'Turn on Enable support, then slice again.',
  },
  TRAVEL_THROUGH_DEPOSITED_PART: {
    name: 'Low travel crosses printed plastic',
    todo: 'Raise Z-hop when retracting, then slice again.',
  },
  CARRIAGE_CLEARANCE: {
    name: 'The moving carriage could hit a finished part',
    todo: 'Leave more room between the parts, or print by layer instead of by object.',
  },
  FILAMENT_AMOUNT_MISMATCH: {
    name: 'Uses more or less filament than the slicer planned',
    todo: 'Look for an M221 line in the file, and set "Extra length on restart" back to 0 in Orca. To change the flow, set the flow ratio of the filament in Orca, then slice again.',
  },
  NOZZLE_ON_BED: {
    name: 'The nozzle prints too close to the plate',
    todo: 'Remove any Z offset from your custom G-code, then slice again.',
  },
  PRINTS_IN_AIR: {
    name: 'Prints in the air with nothing underneath',
    todo: 'Look for a gap or a sideways step between layers in Preview, remove any X, Y or Z offset from your custom G-code, then slice again.',
  },
  BLOB_ON_PART: {
    name: 'Leaves a blob of filament on the part',
    todo: 'If your custom G-code purges there, move that purge to the prime tower. Then slice again.',
  },
  PRINTS_AFTER_JOB_END: {
    name: 'Keeps printing after the job has ended',
    todo: 'Remove the command that ends the job early from your custom G-code, then slice again.',
  },
  NON_MONOTONIC_Z_DESCENT: {
    name: 'The nozzle prints below plastic that is already there',
    todo: 'Check that spot in Preview. If you added custom G-code, remove it and slice again.',
  },
  PRIME_TOWER_CROSSES_PART: {
    name: 'Prime tower overlaps the print',
    todo: 'Drag the prime tower to an empty spot, then slice again.',
  },
  PRIME_TOWER_PAST_EDGE: {
    name: 'Prime tower reaches just past the back of the plate',
    todo: 'Move the prime tower 3 to 5 mm toward the front of the plate, then slice again.',
  },
  PRIME_TOWER_OUTSIDE_MESH: {
    name: 'Prime tower starts outside the probed part of the bed',
    todo: 'Move the prime tower inside the area your parts cover, or have the start G-code probe the full bed. Then slice again.',
  },
  MANY_SMALL_PARTS_NO_BRIM: {
    name: 'Many small parts with no brim',
    todo: 'Choose Outer brim only and set Elephant foot compensation to 0, then slice again.',
  },
  OUT_OF_ENVELOPE: {
    name: 'Move leaves the 270 by 270 mm plate',
    todo: 'Move the model and the prime tower fully onto the plate, then slice again.',
  },
  UNKNOWN_ORIGIN_MOTION: {
    name: 'Prints before it knows where the nozzle is',
    todo: 'Use the start G-code that comes with the Snapmaker U1 preset, then slice again.',
  },
  EXTRUDER_PARKED: {
    name: 'Pushes filament through a parked head',
    todo: 'Use the filament change G-code that comes with the Snapmaker U1 preset, then slice again.',
  },
  INVALID_TOOL_INDEX: {
    name: 'Asks for a head the U1 does not have',
    todo: 'Use only four filaments in Snapmaker Orca, then slice again.',
  },
  DECLARED_NOZZLE_MISMATCH: {
    name: 'Nozzle diameter does not match your U1',
    todo: 'Choose the nozzle size fitted to your heads, then slice again.',
  },
  MIXED_DIAMETER_FIRMWARE_BLOCKED: {
    name: 'Mixed nozzle sizes blocked by stock U1 firmware',
    todo: 'Use one nozzle size on all four heads, then slice again.',
  },
  MISSING_DECLARED_NOZZLE: {
    name: 'The file does not name a nozzle size',
    todo: 'Export it again from Snapmaker Orca with a Snapmaker U1 preset.',
  },
  UNVERIFIED_HEAD_NOZZLE: {
    name: 'One head has no known nozzle size',
    todo: 'Choose the nozzle size fitted to that head, then slice again.',
  },
  UNSUPPORTED_NOZZLE_DIAMETER: {
    name: 'Drawplate has no limits for this nozzle size',
    todo: 'Choose a 0.4 mm or 0.6 mm nozzle in Snapmaker Orca, then slice again.',
  },
  PA_AUTHORITY_CONFLICT: {
    name: 'Two flow calibrations fighting each other',
    todo: 'Turn off Enable pressure advance and let the U1 calibrate itself.',
  },
  UNSAFE_MIDPRINT_CALIBRATION: {
    name: 'Probes the plate after printing has started',
    todo: 'Remove that command from your custom G-code, then slice again.',
  },
  LAYER_FLOW_EXCESS: {
    name: 'Far too much plastic',
    todo: 'Check the flow ratio of that filament, and any height range or custom G-code at that layer, then slice again.',
  },
  EXCESSIVE_EXTRUDE_CROSS_SECTION: {
    name: 'One line is too thick for the nozzle',
    todo: 'Check the line width and flow ratio in Snapmaker Orca, then slice again.',
  },
  EXCESSIVE_EXTRUDE_ONLY_DISTANCE: {
    name: 'Feeds too much filament in one move',
    todo: 'Lower the retraction or purge length, then slice again.',
  },
  UNSUPPORTED_MOTION_COMMAND: {
    name: 'A command moves the printer in a way Drawplate cannot check',
    todo: 'Remove that command from your custom G-code, then slice again.',
  },
  UNSUPPORTED_EXTRUSION_OVERRIDE: {
    name: 'A command changes how much filament is fed',
    todo: 'Remove that command from your custom G-code, then slice again.',
  },
  UNSUPPORTED_UNITS: {
    name: 'The file is written in inches',
    todo: 'Switch the slicer to millimeters, then export it again.',
  },
  INVALID_ARC: {
    name: 'Unsafe arc command',
    todo: 'Turn off Arc fitting in Snapmaker Orca, then slice again.',
  },
  INVALID_FEEDRATE: {
    name: 'A move has no usable speed',
    todo: 'Export the file again. If you added custom G-code, check its F values.',
  },
  INVALID_SPEED_FACTOR: {
    name: 'The print speed is set to zero or less',
    todo: 'Check M220 in your custom G-code, then slice again.',
  },
  INVALID_EXTRUDE_FACTOR: {
    name: 'The filament flow is set to zero or less',
    todo: 'Check M221 in your custom G-code, then slice again.',
  },
  INVALID_MOTION_PARAM: {
    name: 'A command has a number the U1 cannot use',
    todo: 'Check your custom G-code, then slice again.',
  },
  INVALID_RESTORE_PARAM: {
    name: 'A return move has a number the U1 cannot use',
    todo: 'Check RESTORE_GCODE_STATE in your custom G-code, then slice again.',
  },
  UNKNOWN_GCODE_STATE: {
    name: 'Goes back to a position that was never saved',
    todo: 'Check RESTORE_GCODE_STATE in your custom G-code, then slice again.',
  },
  MALFORMED_GCODE_PARAM: {
    name: 'A line in the file is damaged',
    todo: 'Export the file again from Snapmaker Orca.',
  },
  ZERO_DEPOSITION: {
    name: 'No print extrusion found in this file',
    todo: 'Slice your model again, then export the sliced file.',
  },
  BINARY_OR_ARCHIVE_INPUT: {
    name: 'Archive or binary file, not G-code',
    todo: 'In Snapmaker Orca, slice the plate and export the sliced file.',
  },
  UNSUPPORTED_LINE_ENDINGS: {
    name: 'Old-style line endings the check cannot read',
    todo: 'Export the file again from Snapmaker Orca.',
  },
  LOCALE_COMMA_DECIMAL: {
    name: 'Comma decimal coordinate',
    todo: 'Switch your slicer to decimal points, then export the file again.',
  },
  LAYER1_OUTSIDE_PEI: {
    name: 'First layer extends outside the heated PEI bed',
    todo: 'Move the print toward the middle of the plate.',
  },
  LAYER1_OUTSIDE_BED_MESH: {
    name: 'First layer extends outside the probed bed mesh',
    todo: 'Move the print toward the middle of the plate.',
  },
  SENTINEL_RECOVERY_REGISTRATION_DRIFT: {
    name: 'Toolhead detach or XY shift detected',
    todo: 'Check that every head is seated before you print again.',
  },
};

export const VIOLATION_LABELS: Record<string, string> = Object.fromEntries(
  Object.entries(CODE_HELP).map(([code, { name }]) => [code, name]),
);

/** The name of one problem. A code from a newer checker still gets words, never the code itself. */
export const problemName = (code: string) => CODE_HELP[code]?.name ?? 'A problem Drawplate has no name for yet';

/** What to do about it. */
export const problemTodo = (code: string) =>
  CODE_HELP[code]?.todo ?? 'Slice again in Snapmaker Orca, then check the new file here.';

/**
 * These say the file is the wrong one or not all there. Until that is put right nothing else in it is
 * worth fixing, so they speak first, in this order.
 */
const WHOLE_FILE_CODES = ['TARGET_PRINTER_MISMATCH', 'PROGRAM_TRUNCATED', 'LAYER_SEQUENCE_GAP', 'LAYER_COUNT_MISMATCH'];

/** The finding that makes the whole file unusable, if there is one. */
export const wholeFileProblem = <T extends { code: string }>(markers: T[]): T | undefined =>
  WHOLE_FILE_CODES.map((code) => markers.find((m) => m.code === code)).find(Boolean);

/** The only two problems the automatic fix can edit. See suggest_safe_gcode_patch in showcase.rs. */
const REPAIRABLE = ['VOLUMETRIC_OVERFLOW', 'COLD_EXTRUSION'];

/** A fixed copy has to pass as a whole, so one problem outside that list rules it out. */
export function canRepair(report: U1GcodeVerifyReport): boolean {
  const codes = Object.keys(report.violationCountsByCode);
  return codes.length > 0 && codes.every((code) => REPAIRABLE.includes(code));
}

export function humanizeDetail(detail: string): string {
  return String(detail || '')
    .replace(/,?\s*known=(true|false)/gi, '')
    .replace(/\bT([0-3])\b/g, (_, idx) => `Head ${Number(idx) + 1}`)
    .replace(/\bHead ([1-4])\s*\(Head \1\)/g, 'Head $1')
    .replace(/mm\^3\/s/g, 'mm\u00b3/s')
    // Older engine wording. A small part can need its own filament, so never say to remove it.
    .replace('Merge or strip this stray child-part extruder.', 'Check that this part is meant to use that filament.');
}

export function verdictBadge(report: U1GcodeVerifyReport): { label: string; tone: Tone } {
  switch (report.verdict) {
    case 'PASS':
      return placementOverflow(report)
        ? { label: 'Outside the heated area', tone: 'warn' }
        : report.advisories?.length
          ? { label: 'Review before printing', tone: 'warn' }
          : { label: 'File check passed', tone: 'pass' };
    case 'INCOMPLETE':
      return { label: 'Not fully checked yet', tone: 'warn' };
    case 'INVALID':
      return { label: "We can't read this file", tone: 'warn' };
    default:
      return { label: 'Fix before printing', tone: 'fail' };
  }
}

/** Peak speed of one head as a multiple of what its filament can melt. */
export function flowRatio(report: U1GcodeVerifyReport, head: number): number {
  const cap = report.headFlowCapsMm3S[head - 1];
  return cap > 0 ? (report.heads[head - 1]?.peakFlowMm3S ?? 0) / cap : 0;
}

/** 3.05 reads as "3", 1.62 reads as "1.6". */
const times = (ratio: number) => String(ratio >= 3 ? Math.round(ratio) : Number(ratio.toFixed(1)));

/** A reading that rounds to the limit is at the limit, not over it. */
export const overLimit = (value: number, cap: number) => value > cap + 0.005;

/**
 * A finding about the whole file has no move of its own, so the engine parks its marker in the middle
 * of the plate on layer 1. See the backfill in toolpath.rs. That spot is not where anything is wrong.
 */
const isParked = (m: ViolationMarker) =>
  WHOLE_FILE_CODES.includes(m.code) || (m.xMm === 135 && m.yMm === 135 && m.layer === 1 && m.zMm === 0.2);

/** The layer a finding is on, or 0 when it is about the whole file. */
export const problemLayer = (m: ViolationMarker) => (isParked(m) ? 0 : m.layer);

/** A problem with a spot on the plate can be shown in 3D. */
export const isPlaced = (m?: ViolationMarker) => !!m && !isParked(m) && !!(m.xMm || m.yMm);

/** Heads whose filament the file does not name, or names in a way the engine does not know. */
export function unconfirmedHeads(report: U1GcodeVerifyReport): number[] {
  const flagged = report.advisories
    .filter((a) => a.code === 'MISSING_MATERIAL' || a.code === 'UNKNOWN_POLYMER' || a.code === 'MATERIAL_HEADER_CONFLICT')
    .map((a) => Number(/Head ([1-4])/.exec(a.detail)?.[1]));
  return [...new Set(flagged)].filter((n) => n >= 1 && n <= 4);
}

/** Notes that leave a file not fully checked, the ones an owner can act on first. */
const STOPPING_NOTES = [
  'UNSUPPORTED_NOZZLE_DIAMETER', 'SUPPORT_SETTING_CONFLICT', 'MISSING_NOZZLE', 'MISSING_MATERIAL', 'UNKNOWN_POLYMER', 'TOOL_HEAD_NOT_KNOWN',
  'FLOW_LIMIT_NOT_IN_FILE', 'TOWER_CHECK_LIMITED',
];

/** Why the check stopped short. Every other note is a hint and must not stand in as the reason. */
export function stoppingNote(report: U1GcodeVerifyReport): string | undefined {
  return STOPPING_NOTES.find((code) => report.advisories.some((a) => a.code === code));
}

export interface Problem {
  headline: string;
  cause: string;
  before: string;
  after: string;
}

/** One problem in words a first-time owner can act on. */
export function explainProblem(marker: ViolationMarker, report: U1GcodeVerifyReport): Problem {
  const head = problemHead(marker, report);
  const layer = problemLayer(marker);
  const where = layer > 0 ? ' on layer ' + layer : '';
  const filament = report.headPolymers[head - 1];
  const flexible = filament === 'TPU' || filament === 'PEBA';
  const inTower = (report.featureExtrusion?.heads.find((h) => h.head === head)?.primeTowerMm3 ?? 0) > 0;
  switch (marker.code) {
    case 'TARGET_PRINTER_MISMATCH':
      return {
        headline: 'Made for another printer',
        cause: 'This file names a different printer, so its moves and start commands are not for the Snapmaker U1.',
        before: 'Sliced for a different printer.',
        after: 'Sliced for the Snapmaker U1.',
      };
    case 'PROGRAM_TRUNCATED': {
      const [, declared, counted] = /declares (\d+) layers but contains (\d+)/.exec(marker.detail) ?? [];
      return {
        headline: 'This file is cut off',
        cause: declared
          ? `It should have ${declared} layers, but only ${counted} ${counted === '1' ? 'is' : 'are'} here. The print would stop partway.`
          : 'The end of the file is missing. The print would stop partway.',
        before: 'The end of the print is missing.',
        after: 'Every layer is in the file.',
      };
    }
    case 'LAYER_SEQUENCE_GAP':
      return {
        headline: 'Layers are missing from this file',
        cause: 'The height jumps over layers that should be there. The print would go on in the air.',
        before: 'Skips layers.',
        after: 'Every layer is in the file.',
      };
    case 'VOLUMETRIC_OVERFLOW': {
      const ratio = flowRatio(report, head);
      const name = known(filament) ? filament : 'this filament';
      const subject = flexible ? 'flexible ' + name : name;
      const amount = ratio < 1.5 ? 'a little over' : 'at ' + times(ratio) + '\u00d7';
      return {
        // A no-break space, so a narrow card never splits "Head 4".
        headline: `Head\u00a0${head} is over its flow limit`,
        cause: `${subject[0].toUpperCase() + subject.slice(1)} is pushed ${amount} Drawplate's safe limit.`,
        before: 'Pushes filament faster than the safe limit.',
        after: `Drawplate slows just those lines down so ${subject} stays under the limit.`,
      };
    }
    case 'COLD_EXTRUSION':
      return {
        headline: `Head ${head} starts before it's hot`,
        cause: 'Cold filament will not flow. The nozzle could jam or grind the filament.',
        before: 'Starts printing while cold.',
        after: 'Waits until the nozzle is hot.',
      };
    case 'EXCESSIVE_TEMPERATURE': {
      const bed = heaterOf(marker) === 'bed';
      return {
        headline: bed ? 'The plate is too hot for this print' : `Head ${head} is set too hot`,
        cause: bed
          ? 'One of the filaments goes soft on a plate this hot. The print could warp or come loose.'
          : `${known(filament) ? filament : 'This filament'} can't take a nozzle this hot. It could string, burn or clog.`,
        before: 'Hotter than the filament can take.',
        after: 'Kept inside the safe range.',
      };
    }
    case 'BED_TEMP_DROP':
      return {
        headline: 'The plate cools down mid-print',
        cause: 'Prints can pop loose when the plate cools suddenly.',
        before: 'The plate cools too much.',
        after: 'The plate stays warm.',
      };
    case 'IMPOSSIBLE_BED_WINDOW':
      return {
        headline: 'Layer 1 mixes incompatible bed temperatures',
        cause: 'One filament needs a hotter PEI plate to stick while another softens or warps at that temperature.',
        before: 'Two incompatible filaments share Layer 1 on one plate.',
        after: 'Split onto thermally compatible plates before slicing.',
      };
    // These six are about the whole file, so the layer on the marker is only a placeholder.
    case 'COLD_CORE_INTRUSION':
      return {
        headline: 'The first layer reaches the cold edge of the bed',
        cause:
          'The U1 plate runs cooler near its edges and dips by up to 0.21 mm there. Corners could lift or the brim could come loose.',
        before: 'First layer goes outside the flat, heated middle.',
        after: 'First layer stays inside the flat, heated middle.',
      };
    case 'WEAK_PEI_SQUISH':
      return {
        headline: 'The first layer lines are too thin',
        cause: `Lines under ${minFirstLayerLineMm(report).toFixed(2)} mm do not press into the textured plate enough to hold. The print could come loose.`,
        before: 'First layer lines are too thin to grip.',
        after: 'Wider lines lock into the plate.',
      };
    case 'ELEPHANT_FOOT_BRIM_DETACH':
      return {
        headline: 'The brim is not attached to the part',
        cause:
          'Elephant foot compensation shrinks the first layer away from the brim, so the brim cannot hold the corners down.',
        before: 'A gap separates the brim from the part.',
        after: 'The brim touches the part and holds it down.',
      };
    case 'PHANTOM_MULTI_EXTRUDER_VOLUME':
      return {
        headline: `Head\u00a0${head} prints a very small part`,
        cause:
          `It lays down under 2% of the model, yet the U1 still swaps heads ${inTower ? 'and feeds the prime tower ' : ''}for it. That is not a fault in the file either way. It is expected when the part needs its own filament, such as a grip or a logo. It is a mistake only when a part was set to the wrong head.`,
        before: 'Head swaps for a very small volume.',
        after: 'Every part uses the filament you meant it to.',
      };
    case 'EXCESSIVE_SWAP_BUDGET':
      return {
        headline: `This print swaps heads ${report.toolchangeCount} times`,
        cause:
          'Drawplate treats up to 60 as usual. Each change adds time. If that is what you want, nothing needs changing.',
        before: 'More than 60 head swaps.',
        after: 'Only the head swaps you want.',
      };
    case 'UNSUPPORTED_OVERHANG_NO_SUPPORT':
      return {
        headline: 'An overhang has nothing under it',
        cause: 'Supports are turned off, so part of a wall prints in the air. It could sag or curl up.',
        before: 'The wall prints in the air.',
        after: 'The wall has support, or no longer needs it.',
      };
    case 'PRIME_TOWER_CROSSES_PART':
      return {
        headline: `The prime tower crosses the print${where}`,
        cause: 'The tower and a part or support put plastic in the same place. They could fuse.',
        before: 'The tower overlaps the print.',
        after: 'The tower has its own space on the plate.',
      };
    case 'PRIME_TOWER_PAST_EDGE':
      return {
        headline: 'The prime tower reaches past the back edge',
        cause: 'It goes no more than 2.5 mm past the plate the printer declares. Its back edge may not stick.',
        before: 'The tower hangs over the back edge.',
        after: 'The whole tower is on the plate.',
      };
    case 'PRIME_TOWER_OUTSIDE_MESH':
      return {
        headline: 'The prime tower sits where the bed is not probed',
        cause:
          'The U1 measures the bed only around your parts. The first layer of the tower is outside that area, so it may print too high or too low.',
        before: 'The tower starts outside the probed area.',
        after: 'The tower starts inside the probed area.',
      };
    case 'MANY_SMALL_PARTS_NO_BRIM':
      return {
        headline: 'Many small parts have no brim',
        cause:
          'The first layer has at least 20 separate outlines, and the brim is off. If one small part comes loose, it can knock over the others.',
        before: 'Each small part holds on by itself.',
        after: 'A brim helps each part hold on.',
      };
    case 'TRAVEL_THROUGH_DEPOSITED_PART':
      return {
        headline: `The nozzle hits the print${where}`,
        cause: 'It moves too low over plastic that is already there. It could knock the print loose.',
        before: 'Moves through the print.',
        after: 'Lifts over the print.',
      };
    case 'OUT_OF_ENVELOPE':
      return {
        headline: 'Part of the print is off the plate',
        cause: 'The U1 cannot reach that spot, so the print would stop or come out wrong.',
        before: 'Goes past the edge of the plate.',
        after: 'Stays on the plate.',
      };
    case 'DECLARED_NOZZLE_MISMATCH':
    case 'MIXED_DIAMETER_FIRMWARE_BLOCKED':
      return {
        headline: 'The nozzle size is wrong',
        cause: 'This file was made for a different nozzle. Stock U1 firmware will refuse to start it.',
        before: 'Made for a different nozzle.',
        after: 'Matches your nozzles.',
      };
    case 'PA_AUTHORITY_CONFLICT':
      return {
        headline: 'Two calibrations are fighting',
        cause: 'The file loads the calibration saved on your U1, then replaces it with its own value. Corners could come out rough.',
        before: 'The file sets flow calibration twice.',
        after: 'The file sets flow calibration once.',
      };
    default:
      return {
        headline: problemName(marker.code) + where,
        cause: problemTodo(marker.code),
        before: 'Not safe to print.',
        after: 'Safe to print.',
      };
  }
}

/**
 * A .3mf that cannot be unpacked, or has no model in it. No setting on the page can change that. Any
 * other conversion error can come from a choice, so its controls have to stay.
 */
export const brokenArchive = (error: string) =>
  /3dmodel\.model|PKZIP|DEFLATE|Huffman|HLIT|CRC32|code-length|end-of-block|central directory|gives the wrong size|\.3mf archive/i.test(error);

/** Why a file could not be read, and what to try. */
export function unreadableReason(report?: U1GcodeVerifyReport): string {
  const codes = report ? Object.keys(report.violationCountsByCode) : [];
  if (codes.includes('BINARY_OR_ARCHIVE_INPUT'))
    return 'It is not a sliced print. In Snapmaker Orca, click Slice Plate, then choose File > Export > Export plate sliced file.';
  if (codes.includes('UNSUPPORTED_LINE_ENDINGS'))
    return 'Its lines end with CR only, an old Mac style. Export it again from Snapmaker Orca, or save it with LF or CRLF line endings.';
  if (codes.includes('ZERO_DEPOSITION'))
    return 'There is no printing in it. Slice your model again, then export the sliced file.';
  if (codes.includes('LOCALE_COMMA_DECIMAL'))
    return 'Its numbers use commas instead of points. Switch the number format in your slicer, then export it again.';
  return 'Choose a sliced print from Snapmaker Orca (.gcode.3mf or .gcode), or a 3D model (.3mf or .stl).';
}

export function humanVerdictHeadline(
  report: U1GcodeVerifyReport,
  markers: ViolationMarker[]
): string {
  if (report.verdict !== 'FAIL') return verdictBadge(report).label;
  const lead = wholeFileProblem(markers) ?? markers[0];
  if (lead) return explainProblem(lead, report).headline;
  return `Drawplate found ${report.totalViolationCount} problem${report.totalViolationCount === 1 ? '' : 's'}`;
}

const UPLOAD_KINDS = [
  'gcode',
  'project_3mf',
  'sliced_3mf',
  'stl_binary',
  'stl_ascii',
  'unknown',
] as const;
export type UploadKind = (typeof UPLOAD_KINDS)[number];

/** File names listed in the central directory of a zip archive. */
function zipNames(bytes: Uint8Array): string[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const names: string[] = [];
  // The end record is the last 22 bytes, plus an archive comment of up to 65535.
  let end = bytes.length - 22;
  const stop = Math.max(0, end - 65535);
  while (end >= stop && view.getUint32(end, true) !== 0x06054b50) end--;
  if (end < stop) return names;
  const decoder = new TextDecoder();
  let at = view.getUint32(end + 16, true);
  for (let left = view.getUint16(end + 10, true); left > 0; left--) {
    if (at + 46 > bytes.length || view.getUint32(at, true) !== 0x02014b50) break;
    const length = view.getUint16(at + 28, true);
    names.push(decoder.decode(bytes.subarray(at + 46, at + 46 + length)));
    at += 46 + length + view.getUint16(at + 30, true) + view.getUint16(at + 32, true);
  }
  return names;
}

/** The same answer without the engine, in case the worker is older than this page. */
function sniffUpload(bytes: Uint8Array): UploadKind {
  if (bytes[0] === 0x50 && bytes[1] === 0x4b && bytes[2] === 3 && bytes[3] === 4) {
    const names = zipNames(bytes);
    if (names.some((n) => /^metadata\/plate_[^/]+\.gcode$/i.test(n))) return 'sliced_3mf';
    return names.some((n) => /^3d\/3dmodel\.model$/i.test(n)) ? 'project_3mf' : 'unknown';
  }
  // A binary STL is an 80 byte title, a triangle count, then 50 bytes for each triangle.
  if (bytes.length > 84) {
    const triangles = new DataView(bytes.buffer, bytes.byteOffset).getUint32(80, true);
    if (triangles && 84 + 50 * triangles <= bytes.length) return 'stl_binary';
  }
  const head = new TextDecoder().decode(bytes.subarray(0, 262144));
  if (/^\s*solid\b/i.test(head) && /\bfacet\s+normal\b/i.test(head)) return 'stl_ascii';
  return !head.includes('\0') && /^\s*(?:N\d+\s*)?[GMT]\d/im.test(head) ? 'gcode' : 'unknown';
}

/**
 * Bytes on their way to the worker. A Blob is sent by reference, and the worker reads it there. Bytes
 * still belong to the caller, so a copy of them is handed over.
 */
function handOver(bytes: Uint8Array | Blob): { bytes: Uint8Array | Blob; transfer: Transferable[] } {
  if (bytes instanceof Blob) return { bytes, transfer: [] };
  const copy = bytes.slice();
  return { bytes: copy, transfer: [copy.buffer] };
}

interface PendingCall {
  resolve: (value: { ok: boolean; elapsedMs: number; result: unknown }) => void;
  reject: (err: Error) => void;
}

/** What a check may be told about the printer, and what a person may wave through. */
export type CheckOptions = {
  plate?: number;
  preset?: string;
  nozzleMm?: number;
  polymers?: string[];
  inferredMaterials?: 'archive' | 'live';
  sourceArchive?: { nozzlesMm: number[]; polymers: string[]; flowLimitsMm3S?: (number | null)[] };
  /** Accept Layer 1 outside the flat heated core. */
  allowFullBed?: boolean;
  /** Accept more than 60 head swaps. */
  allowHighSwaps?: boolean;
};

/** What a run audit takes besides the file check options. */
export type RunAuditOptions = Pick<CheckOptions, 'inferredMaterials' | 'sourceArchive'> & {
  /** The recorder's count of kept and dropped telemetry rows. */
  coverage?: {
    capturedRows?: number;
    omittedRows?: number;
    firstTs?: number | null;
    lastTs?: number | null;
    firstOmittedTs?: number | null;
    criticalAlerts?: unknown[];
  };
  /** Size of the archive sent to the printer, when only its extracted plate is audited. */
  containerBytes?: number;
};

export class EngineFailure extends Error {}
class UpdateRequired extends EngineFailure {}
export const isEngineFailure = (error: unknown) => error instanceof EngineFailure;
export const isUpdateRequired = (error: unknown) => error instanceof UpdateRequired;
/** The engine ran and broke off, as it does when the browser has no memory left for it. */
export class EngineStopped extends EngineFailure {}

/** Packed or not, the most this page takes. The engine has the same limit, in drawplate-3mf/src/zip.rs. */
export const MOST_FILE_BYTES = 256 * 1024 * 1024;
/** A checker that stops on a file this large most likely ran out of memory. */
const HEAVY_FILE_BYTES = 64 * 1024 * 1024;
export const LARGE_FILE =
  'This print is too large for this page to hold, so check it with the command line instead.';

/** Call this before reading a file, because reading alone can take more memory than a tab has. */
export function refuseLarge(bytes: number) {
  if (bytes > MOST_FILE_BYTES) throw new Error(LARGE_FILE);
}

export type ReadProblem = 'update' | 'large' | 'engine' | 'file';
/** Why there is no answer for a file of this size. */
export function readFailure(error: unknown, bytes = 0): ReadProblem {
  if (isUpdateRequired(error)) return 'update';
  // The page copies the file too, and a copy that does not fit is a RangeError.
  if ((error instanceof EngineStopped || error instanceof RangeError) && bytes > HEAVY_FILE_BYTES) return 'large';
  if (isEngineFailure(error)) return 'engine';
  const text = error instanceof Error ? error.message : '';
  return /^This \w+ is too large |^Not enough memory/.test(text) ? 'large' : 'file';
}

type WorkerAnswer = { ok: boolean; elapsedMs: number; result: unknown };

class DrawplateWorkerClient {
  private worker: Worker | null = null;
  private nextId = 1;
  private pending = new Map<number, PendingCall>();
  private starting?: ReturnType<typeof setTimeout>;
  /** The check the entry script asked for before this code had loaded. Used once. */
  private early?: { sample: string; answer: Promise<WorkerAnswer> };

  /** Takes over the worker the entry script started, if there is one. */
  private adopt: boolean;

  constructor(adopt = false) {
    this.adopt = adopt;
  }

  private stop(worker: Worker, error: Error) {
    if (worker !== this.worker) return;
    clearTimeout(this.starting);
    this.worker = null;
    this.early = undefined;
    worker.terminate();
    for (const entry of this.pending.values()) entry.reject(error);
    this.pending.clear();
  }

  /** Abandon CPU work from a superseded Studio selection. Leave idle workers warm. */
  cancelPending() {
    if (this.worker && this.pending.size)
      this.stop(this.worker, new DOMException('File selection changed', 'AbortError'));
  }

  private ensureWorker(): Worker {
    if (!this.worker) {
      const early = this.adopt ? takeEarlyWorker() : undefined;
      try {
        this.worker = early?.worker ?? openWorker();
      } catch {
        throw new EngineFailure('The file checker could not start.');
      }
      const worker = this.worker;
      let ready = false;
      // Limit network startup only. A long calculation has no artificial cutoff.
      this.starting = setTimeout(() => {
        this.stop(worker, new EngineFailure('The file checker took too long to start.'));
      }, 30_000);
      worker.onmessage = (event: MessageEvent) => {
        if (this.worker !== worker) return;
        const msg = event.data as {
          type?: string;
          engine?: string;
          engineFailure?: boolean;
          id?: number;
          ok?: boolean;
          elapsedMs?: number;
          result?: unknown;
          error?: string;
        };
        if (!ready || msg?.type === 'READY') {
          clearTimeout(this.starting);
          ready = msg?.type === 'READY' && msg.engine === engineKey;
          if (!ready) this.stop(worker, new UpdateRequired('The checker changed. Reload Drawplate to use the latest version.'));
          return;
        }
        if (msg?.engineFailure) {
          this.stop(worker, new EngineStopped('The file checker stopped. Try again.'));
          return;
        }
        if (typeof msg?.id !== 'number') return;
        const entry = this.pending.get(msg.id);
        if (!entry) return;
        this.pending.delete(msg.id);
        if (msg.ok) {
          entry.resolve({ ok: true, elapsedMs: msg.elapsedMs ?? 0, result: msg.result });
        } else {
          entry.reject(new Error(msg.error || 'Drawplate worker error'));
        }
      };
      worker.onerror = worker.onmessageerror = () =>
        this.stop(worker, new EngineStopped('The file checker stopped. Try again.'));
      if (early?.sample) {
        const answer = new Promise<WorkerAnswer>((resolve, reject) => {
          this.pending.set(EARLY_ID, { resolve, reject });
        });
        // Nobody may ever ask for it, and then its failure is nobody's either.
        answer.catch(() => {});
        this.early = { sample: early.sample, answer };
      }
      // Once the caller has its own request in place, so a worker that is refused refuses that too.
      if (early) queueMicrotask(() => early.heard.forEach((event) => worker.onmessage?.(event)));
    }
    return this.worker;
  }

  private call(action: string, payload: Record<string, unknown>, transfer: Transferable[] = []) {
    const worker = this.ensureWorker();
    const id = this.nextId++;
    return new Promise<WorkerAnswer>((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      try {
        worker.postMessage({ id, action, payload }, transfer);
      } catch {
        this.stop(worker, new EngineFailure('The file checker could not read the data.'));
      }
    });
  }

  /** Looks at the bytes, not the file name, to tell what was dropped. */
  async inspectUpload(bytes: Uint8Array | Blob): Promise<UploadKind> {
    return (await this.identifyUpload(bytes)).kind;
  }

  /** The same, with the SHA-256 of a model or an archive, which the worker reads anyway. */
  async identifyUpload(input: Uint8Array | Blob): Promise<{ kind: UploadKind; sha256?: string }> {
    const sniff = async () => ({
      kind: sniffUpload(input instanceof Blob ? new Uint8Array(await input.arrayBuffer()) : input),
    });
    try {
      const { bytes, transfer } = handOver(input);
      const res = await this.call('inspect_upload', { bytes }, transfer);
      const { kind, sha256 } = res.result as { kind: UploadKind; sha256?: string };
      return UPLOAD_KINDS.includes(kind) ? { kind, sha256 } : sniff();
    } catch (error) {
      if (isEngineFailure(error) || (error instanceof DOMException && error.name === 'AbortError')) throw error;
      return sniff();
    }
  }

  async previewGcode(bytes: Uint8Array, options: CheckOptions = {}): Promise<GcodePreviewPayload> {
    const copy = bytes.slice();
    const res = await this.call(
      'preview_gcode',
      {
        bytes: copy,
        plate: options.plate,
        preset: options.preset,
        nozzleMm: options.nozzleMm,
        inferredMaterials: options.inferredMaterials,
        sourceArchive: options.sourceArchive,
        polymers: options.polymers,
        allowFullBed: options.allowFullBed,
        allowHighSwaps: options.allowHighSwaps,
      },
      [copy.buffer]
    );
    const raw = res.result as {
      meta: ToolpathPreviewMeta;
      receipt: FlightCheckReceipt;
      segmentsBuffer: ArrayBuffer;
    };
    return {
      meta: raw.meta,
      receipt: raw.receipt,
      segments: new Float32Array(raw.segmentsBuffer),
      elapsedMs: res.elapsedMs,
    };
  }

  async verifyReceipt(
    bytes: Uint8Array,
    options: CheckOptions = {}
  ): Promise<{ receipt: FlightCheckReceipt; report: U1GcodeVerifyReport; elapsedMs: number }> {
    const copy = bytes.slice();
    const res = await this.call(
      'verify_receipt',
      {
        bytes: copy,
        plate: options.plate,
        preset: options.preset,
        nozzleMm: options.nozzleMm,
        inferredMaterials: options.inferredMaterials,
        sourceArchive: options.sourceArchive,
        polymers: options.polymers,
        allowFullBed: options.allowFullBed,
        allowHighSwaps: options.allowHighSwaps,
      },
      [copy.buffer]
    );
    const raw = res.result as { receipt: FlightCheckReceipt; report: U1GcodeVerifyReport };
    return {
      receipt: raw.receipt,
      report: raw.report,
      elapsedMs: res.elapsedMs,
    };
  }

  /** Lists the plates in a sliced archive and the printer it was made for. */
  async inspectSliced(archive: Uint8Array | Blob): Promise<SlicedArchive> {
    const { bytes, transfer } = handOver(archive);
    const res = await this.call('inspect_sliced_3mf', { bytes }, transfer);
    return res.result as SlicedArchive;
  }

  async extractPlate(archive: Uint8Array | Blob, entryName: string): Promise<Uint8Array> {
    const { bytes, transfer } = handOver(archive);
    const res = await this.call('extract_sliced_plate', { bytes, entryName }, transfer);
    return (res.result as { plateBytes: Uint8Array }).plateBytes;
  }

  async repackPlate(
    archive: Uint8Array | Blob,
    entryName: string,
    patchedGcode: string | Uint8Array,
  ): Promise<Uint8Array> {
    const { bytes, transfer } = handOver(archive);
    const patched =
      typeof patchedGcode === 'string' ? new TextEncoder().encode(patchedGcode) : patchedGcode.slice();
    const res = await this.call(
      'repack_sliced_plate',
      { bytes, entryName, patchedGcode: patched },
      [...transfer, patched.buffer],
    );
    return (res.result as { archiveBytes: Uint8Array }).archiveBytes;
  }

  /**
   * The three calls below are newer than some builds of the engine. Each answers null when this
   * build does not have it, so the page can fall back or say so.
   */
  private async newer<R>(
    action: string,
    payload: Record<string, unknown>,
    transfer: Transferable[] = [],
  ): Promise<R | null> {
    const res = await this.call(action, payload, transfer);
    return (res.result as { missing?: boolean }).missing ? null : (res.result as R);
  }

  analyzeBedTopography(mesh: BedMesh, footprint: Footprint): Promise<BedReport | null> {
    return this.newer<BedReport>('analyze_bed_topography', {
      mesh: JSON.stringify(mesh),
      footprint: JSON.stringify(footprint),
    });
  }

  /** A copy of a project with every part shifted on the plate. Slice it again afterwards. */
  async translate3mfXy(bytes: Uint8Array, dxMm: number, dyMm: number): Promise<Uint8Array | null> {
    const copy = bytes.slice();
    const moved = await this.newer<{ archiveBytes: Uint8Array }>(
      'translate_3mf_xy',
      { bytes: copy, dxMm, dyMm },
      [copy.buffer],
    );
    return moved?.archiveBytes ?? null;
  }

  evaluateHeadContract(
    requirements: SlicedHeadRequirement[],
    liveHeads: LiveHeadState[],
  ): Promise<HeadContractReport | null> {
    return this.newer<HeadContractReport>('evaluate_head_contract', {
      requirements: JSON.stringify(requirements),
      liveHeads: JSON.stringify(liveHeads),
    });
  }

  /** Without a nozzle size, a project keeps the one it was saved for. */
  async convert3mf(options: {
    bytes?: Uint8Array | Blob;
    useReference?: boolean;
    useShowcase?: boolean;
    useSupportShowcase?: boolean;
    nozzleMm?: number;
    polymers?: string[];
    preserveSourceLoadout?: boolean;
    promoteZeroScarSupport?: boolean;
    enableSupports?: boolean;
    buddy?: string;
    renderXray?: boolean;
  }): Promise<Convert3mfPayload> {
    const builtIn = options.useReference || options.useShowcase || options.useSupportShowcase;
    // Everything is taken before the first wait, so a later change by the caller cannot reach it.
    const input = !builtIn && options.bytes ? handOver(options.bytes) : undefined;
    const settings = {
      useShowcase: Boolean(options.useShowcase),
      useSupportShowcase: Boolean(options.useSupportShowcase),
      useReference: Boolean(options.useReference),
      polymers: options.polymers && [...options.polymers],
      preserveSourceLoadout: Boolean(options.preserveSourceLoadout),
      promoteZeroScarSupport: Boolean(options.promoteZeroScarSupport),
      enableSupports: Boolean(options.enableSupports),
      buddy: options.buddy ?? 'auto',
      renderXray: options.renderXray !== false,
    };
    // A page that names the size is not made to read a large file just to compare it.
    const named = options.nozzleMm != null && input?.bytes instanceof Blob;
    const nozzle = await convertNozzle(named ? undefined : input?.bytes, options.nozzleMm);
    return this.convert('convert_3mf', { ...settings, nozzleMm: nozzle.mm }, nozzle, input);
  }

  /** A single-color model file, placed on one head. */
  async convertStl(options: {
    bytes: Uint8Array | Blob;
    nozzleMm: number;
    targetHead: number;
    polymers: string[];
    unitScale: number;
    enableSupports?: boolean;
    promoteZeroScarSupport?: boolean;
  }): Promise<Convert3mfPayload> {
    const { bytes, ...rest } = options;
    return this.convert('convert_stl', { ...rest, renderXray: true }, { mm: rest.nozzleMm, source: 'requested' }, handOver(bytes));
  }

  /** The built-in overhang bridge part, as binary .stl bytes. */
  async samplePeelTestStl(): Promise<Uint8Array> {
    const res = await this.call('samplePeelTestStl', {});
    return res.result as Uint8Array;
  }

  private async convert(
    action: string,
    payload: Record<string, unknown>,
    nozzle: ConvertNozzle,
    input?: ReturnType<typeof handOver>,
  ): Promise<Convert3mfPayload> {
    const res = await this.call(action, { ...payload, bytes: input?.bytes }, input?.transfer);
    const raw = res.result as Record<string, Binary>;
    const { diff, ...sent } = (
      res.result as { report: ConvertInspectReport & { diff?: Partial<FidelityDiffReport> } }
    ).report;
    // The engine may call this part `diff` or `fidelityDiff`, and the buffers have two names too.
    const report: ConvertInspectReport = {
      ...sent,
      // The engine reports it inside the receipt.
      releaseSupport: sent.releaseSupport ?? sent.receipt.releaseSupport ?? null,
      fidelityDiff: { ...diff, ...sent.fidelityDiff },
    };
    const output = asBuffer(raw.output3mfBuffer ?? raw.output3mf);
    if (!output) throw new Error('The engine returned no project.');
    const png = asBuffer(raw.xrayPngBuffer ?? raw.xrayPng);
    return {
      report,
      mesh: readMesh(
        asBuffer(raw.meshPositionsBuffer ?? raw.meshPositions),
        asBuffer(raw.meshExtrudersBuffer ?? raw.meshExtruders),
        report.receipt.mappedSlots,
        asBuffer(raw.scarClasses),
      ),
      output3mfBytes: new Uint8Array(output),
      xrayPngBytes: png ? new Uint8Array(png) : null,
      contentId: (res.result as { contentId: string }).contentId,
      nozzle,
      elapsedMs: res.elapsedMs,
    };
  }

  /** A built-in print and its check in one trip. The bytes are the ones that were checked. */
  async checkSample(sample: SampleId): Promise<{ bytes: Uint8Array; data: GcodePreviewPayload }> {
    this.ensureWorker();
    const early = this.early;
    this.early = undefined;
    const res = await (early?.sample === sample
      ? early.answer
      : this.call('check_sample', sampleRequest(sample)));
    const { bytes, meta, receipt, segmentsBuffer } = res.result as {
      bytes: Uint8Array;
      meta: ToolpathPreviewMeta;
      receipt: FlightCheckReceipt;
      segmentsBuffer: ArrayBuffer;
    };
    return { bytes, data: { meta, receipt, segments: new Float32Array(segmentsBuffer), elapsedMs: res.elapsedMs } };
  }

  async showcaseGcode(variant: SampleId): Promise<{ gcode: string; elapsedMs: number }> {
    const res = await this.call('showcase_gcode', { variant });
    const raw = res.result as { gcode: string };
    return { gcode: raw.gcode, elapsedMs: res.elapsedMs };
  }

  async suggestSafePatch(
    bytes: Uint8Array,
    options: CheckOptions & { plate?: number } = {}
  ): Promise<{ patch: SafeGcodePatchResult; elapsedMs: number }> {
    const copy = bytes.slice();
    const res = await this.call(
      'suggest_safe_patch',
      {
        bytes: copy,
        preset: options.preset,
        nozzleMm: options.nozzleMm,
        inferredMaterials: options.inferredMaterials,
        sourceArchive: options.sourceArchive,
        polymers: options.polymers,
        plate: options.plate,
        allowFullBed: options.allowFullBed,
        allowHighSwaps: options.allowHighSwaps,
      },
      [copy.buffer]
    );
    return {
      patch: res.result as SafeGcodePatchResult,
      elapsedMs: res.elapsedMs,
    };
  }

  async splitPlates3mf(options: {
    bytes: Uint8Array;
    nozzleMm?: number;
    polymers?: string[];
  }): Promise<SplitPlatesPayload> {
    const copy = options.bytes.slice();
    const res = await this.call(
      'split_plates',
      {
        bytes: copy,
        // Left out, the engine reads the nozzle the project was saved with.
        nozzleMm: options.nozzleMm ?? undefined,
        polymers: options.polymers,
      },
      [copy.buffer]
    );
    const raw = res.result as { report: PlateSplitReport; plateBuffers: ArrayBuffer[] };
    return {
      report: raw.report,
      plates: raw.plateBuffers.map((buf) => new Uint8Array(buf)),
      elapsedMs: res.elapsedMs,
    };
  }

  async auditPrintRun(options: RunAuditOptions & {
    gcodeBytes: Uint8Array;
    telemetryBytes: Uint8Array;
    peelReceiptBytes?: Uint8Array;
    preset?: string;
    nozzleMm?: number;
    polymers?: string[];
    /** Plate of a sliced archive, from 1. */
    plate?: number;
    /** The job filename the telemetry should name. */
    expectedFilename?: string;
    allowFullBed?: boolean;
    allowHighSwaps?: boolean;
  }): Promise<{ audit: ClosedLoopRunAudit; elapsedMs: number }> {
    const gCopy = options.gcodeBytes.slice();
    const tCopy = options.telemetryBytes.slice();
    const transfer: Transferable[] = [gCopy.buffer, tCopy.buffer];
    let pCopy: Uint8Array | undefined;
    if (options.peelReceiptBytes) {
      pCopy = options.peelReceiptBytes.slice();
      transfer.push(pCopy.buffer);
    }
    const res = await this.call(
      'audit_print_run',
      {
        gcodeBytes: gCopy,
        telemetryBytes: tCopy,
        peelReceiptBytes: pCopy,
        preset: options.preset,
        nozzleMm: options.nozzleMm,
        polymers: options.polymers,
        plate: options.plate,
        expectedFilename: options.expectedFilename,
        allowFullBed: options.allowFullBed,
        allowHighSwaps: options.allowHighSwaps,
        inferredMaterials: options.inferredMaterials,
        sourceArchive: options.sourceArchive,
        coverage: options.coverage,
        containerBytes: options.containerBytes,
      },
      transfer
    );
    return {
      audit: res.result as ClosedLoopRunAudit,
      elapsedMs: res.elapsedMs,
    };
  }

  async runProofs(): Promise<{ report: ProofSuiteReport; elapsedMs: number }> {
    const res = await this.call('run_proofs', {});
    return {
      report: res.result as ProofSuiteReport,
      elapsedMs: res.elapsedMs,
    };
  }
}

export const drawplateWorker = new DrawplateWorkerClient();
// Replacing a Studio file must not interrupt a Watch receipt or an SDK call.
export const studioWorker = new DrawplateWorkerClient(true);

/** What `window.Drawplate` offers on every page. */
export interface PageApi {
  verify: (
    gcodeOrBytes: string | Uint8Array,
    options?: CheckOptions
  ) => Promise<{ receipt: FlightCheckReceipt; report: U1GcodeVerifyReport; elapsedMs: number }>;
  patch: (
    gcodeOrBytes: string | Uint8Array,
    options?: CheckOptions & { plate?: number }
  ) => Promise<{ patch: SafeGcodePatchResult; elapsedMs: number }>;
  convert: (options?: {
    bytes?: Uint8Array;
    useShowcase?: boolean;
    useSupportShowcase?: boolean;
    polymers?: string[];
    nozzleMm?: number;
    preserveSourceLoadout?: boolean;
    promoteZeroScarSupport?: boolean;
    enableSupports?: boolean;
  }) => Promise<Convert3mfPayload>;
  sample: (variant?: SampleId) => Promise<{ gcode: string; elapsedMs: number }>;
  splitPlates: (options: {
    bytes: Uint8Array;
    nozzleMm?: number;
    polymers?: string[];
  }) => Promise<SplitPlatesPayload>;
  auditRun: (options: RunAuditOptions & {
    gcodeBytes: string | Uint8Array;
    telemetryBytes: string | Uint8Array;
    peelReceiptBytes?: string | Uint8Array;
    preset?: string;
    nozzleMm?: number;
    polymers?: string[];
    plate?: number;
    expectedFilename?: string;
    allowFullBed?: boolean;
    allowHighSwaps?: boolean;
  }) => Promise<{ audit: ClosedLoopRunAudit; elapsedMs: number }>;
  proofs: () => Promise<{ report: ProofSuiteReport; elapsedMs: number }>;
}

const toBytes = (input: string | Uint8Array) => {
  // Asked first, because a copy of a huge file can take all the memory a tab has.
  refuseLarge(typeof input === 'string' ? input.length : (input?.byteLength ?? 0));
  return input instanceof Uint8Array ? input : new TextEncoder().encode(String(input ?? ''));
};

export const pageApi: PageApi = {
  verify: async (input, opts) => drawplateWorker.verifyReceipt(toBytes(input), opts),
  patch: async (input, opts) => drawplateWorker.suggestSafePatch(toBytes(input), opts),
  convert: async (opts) => {
    refuseLarge(opts?.bytes?.byteLength ?? 0);
    // A file that went missing on the way must not come back as the built-in model.
    if (!opts?.useShowcase && !opts?.useSupportShowcase && !opts?.bytes?.byteLength)
      throw new Error('There is no model to convert. Pass { bytes }, or { useShowcase: true } for the built-in sample.');
    return drawplateWorker.convert3mf(opts);
  },
  sample: (variant = 'tpu-spike') => drawplateWorker.showcaseGcode(variant),
  splitPlates: async (opts) => {
    refuseLarge(opts?.bytes?.byteLength ?? 0);
    return drawplateWorker.splitPlates3mf(opts);
  },
  auditRun: async (opts) =>
    drawplateWorker.auditPrintRun({
      gcodeBytes: toBytes(opts.gcodeBytes),
      telemetryBytes: toBytes(opts.telemetryBytes),
      peelReceiptBytes: opts.peelReceiptBytes ? toBytes(opts.peelReceiptBytes) : undefined,
      preset: opts.preset,
      nozzleMm: opts.nozzleMm,
      polymers: opts.polymers,
      plate: opts.plate,
      expectedFilename: opts.expectedFilename,
      allowFullBed: opts.allowFullBed,
      allowHighSwaps: opts.allowHighSwaps,
      inferredMaterials: opts.inferredMaterials,
      sourceArchive: opts.sourceArchive,
      coverage: opts.coverage,
      containerBytes: opts.containerBytes,
    }),
  proofs: () => drawplateWorker.runProofs(),
};

if (typeof window !== 'undefined') window.Drawplate = pageApi;
