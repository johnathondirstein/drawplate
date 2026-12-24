import type { CockpitStatus, FlightCheckReceipt } from './drawplate';

export type BayFeedState = 'loaded' | 'preloaded' | 'moving' | 'empty' | 'error' | 'unknown';
export type MaterialSource = 'rfid' | 'manual' | 'unknown';
/** `stale-cache` is a size kept from an earlier reply. It is shown, but confirms nothing. */
export type NozzleSource = 'printer-config' | 'extruder-object' | 'stale-cache' | 'unknown';
export type FilamentDetectedSource = 'head_sensor' | 'feeder_sensor' | 'unknown';
export type CameraHealthState = 'live' | 'idle' | 'retrying' | 'offline' | 'unsupported';
export type CameraSourceKind = 'stream' | 'stills' | 'none';
export type RecorderHealthState = 'idle' | 'recording' | 'disk-low' | 'error';

export interface BayStatus {
  head: number;
  side: 'left' | 'right';
  filamentDetected: boolean | null;
  /** Which sensor said so. Absent from servers that predate it. */
  filamentDetectedSource?: FilamentDetectedSource;
  channelState: string | null;
  disableAuto?: boolean;
  feed: BayFeedState;
  material: string | null;
  materialSource: MaterialSource;
  colorHex: string | null;
  nozzleMm: number | null;
  nozzleSource: NozzleSource;
  /* The home server sends these for a real printer. The recorded example has none of them. */
  rfid?: { present: boolean; hotendMinC: number | null; hotendMaxC: number | null; firstLayerTempC?: number | null; ghostRfid?: boolean; sku?: number | null };
  pressureAdvance?: number | null;
  /** The three Hall pins on the dock. `healthy` is null when they are not all reported. */
  dock?: { state: string | null; healthy: boolean | null; invalidPin?: boolean };
}

export interface SwapSample {
  from: number;
  to: number;
  layer: number;
  activeToActiveS: number | null;
  dockToDockS: number | null;
  clean: boolean;
  reason: string | null;
}

export interface SwapSummary {
  count: number;
  timed: number;
  medianS: number | null;
  minS: number | null;
  maxS: number | null;
  plusMinusS: number | null;
  last: SwapSample | null;
  events?: SwapSample[];
}

export interface JobProgressMeta {
  file: string;
  sizeBytes: number | null;
  positionBytes: number | null;
  printS: number | null;
  totalS: number | null;
}

export interface CameraStatusMeta {
  state: CameraHealthState;
  source: CameraSourceKind;
  viewers: number;
  frameAgeMs: number | null;
  calm: boolean;
  /** Another Drawplate on the same computer has the camera, and the U1 only ever gets one viewer from us. */
  busyElsewhere?: boolean;
}

export interface RecorderStatusMeta {
  state: RecorderHealthState;
  run: string | null;
  stills: number;
  missedLayers: number;
}

export interface WatchStatusV2 extends CockpitStatus {
  schema?: 'drawplate.status/v2';
  eventTime?: number | null;
  connecting?: boolean;
  connectionIssue?: 'access_denied' | 'stale_reading';
  exceptions?: { code: string | null; message: string | null }[];
  dockSummary?: { healthy: boolean | null; activeCount: number; anomalyHeads: number[] };
  job?: JobProgressMeta | null;
  bays?: BayStatus[];
  swaps?: SwapSummary | null;
  light?: { on: boolean | null } | null;
  objects?: { current: string | null; excluded: string[] } | null;
  camera?: CameraStatusMeta | null;
  recorder?: RecorderStatusMeta | null;
  pauses?: Array<{ startS: number; endS: number | null; layer: number; reason?: string | null }>;
}

export interface RecorderStillEntry {
  index: number;
  file: string;
  kind: 'start' | 'layer' | 'swap' | 'pause' | 'resume' | 'error' | 'end';
  layer: number;
  at: string;
  fromHead?: number | null;
  toHead?: number | null;
  sha256: string;
}

export interface RecorderRunManifest {
  schema: 'drawplate.recording/v1';
  run: string;
  jobFile: string;
  startedAt: string;
  endedAt: string | null;
  state: RecorderHealthState | 'complete';
  lightOffWarned: boolean;
  missedLayers: number[];
  stills: RecorderStillEntry[];
}

export type PreflightHeadTone = 'skip' | 'go' | 'note' | 'hold';

export interface PreflightHeadVerdict {
  head: number;
  used: boolean;
  tone: PreflightHeadTone;
  headline: string;
  needsUserConfirm: boolean;
  expectedMaterial: string | null;
  expectedNozzleMm: number | null;
  expectedColorHex: string | null;
  confirmedByUser: boolean;
}

export interface PreflightResult {
  go: boolean;
  headline: string;
  jobHoldReason: string | null;
  heads: [
    PreflightHeadVerdict,
    PreflightHeadVerdict,
    PreflightHeadVerdict,
    PreflightHeadVerdict,
  ];
}

export interface PeelSurfaceMetrics {
  cropPngBase64: string;
  pxPerMm: number;
  relief: number;
  edges: number;
  patchiness: number;
  clippedPct?: number;
  edgeWidthMm?: number;
}

export interface PeelResidueMetrics {
  releaseHex: string;
  specks: number;
  areaMm2: number;
  largestMm2: number;
}

export interface PeelAnalysisResult {
  method: 'drawplate.peel/v1';
  origin: 'photo' | 'u1-bed' | 'simulated';
  a: PeelSurfaceMetrics;
  b: PeelSurfaceMetrics;
  residue: PeelResidueMetrics | null;
}

export interface PrintReceiptV1 {
  schema: 'drawplate.print-receipt/v1';
  gcode: {
    receipt: FlightCheckReceipt | null;
    archiveSha256: string | null;
  };
  binding: {
    level: 'file-hash' | 'name-and-size' | 'none';
    printerFileSha256: string | null;
    fileName: string | null;
  };
  telemetry: {
    source: 'LIVE' | 'RECORDED_DEMO';
    startedAt: string | null;
    endedAt: string | null;
    totalS: number | null;
    pausedS: number | null;
    bedC: { target: number | null; min: number | null; max: number | null };
    nozzles: Array<{ head: number; targetC: number | null; maxC: number | null }>;
    swaps: SwapSummary | null;
  };
  stills: Array<{
    kind: string;
    layer: number;
    at: string;
    sha256: string;
    jpegBase64: string | null;
  }>;
  peel: PeelAnalysisResult | null;
  selfSha256: string;
}
