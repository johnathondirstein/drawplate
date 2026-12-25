import type { Evidence } from './evidence.ts';

export type ChartTick = readonly [number, string];

export interface SplitHalf {
  label: string;
  mean: number;
  alert?: boolean;
  pts: readonly number[];
}

export interface ProfilePoint {
  x: string;
  y: number;
  alert?: boolean;
  callout?: string;
  dx?: number;
  dy?: number;
}

export interface BarTracePoint {
  label: string;
  val: number;
  text: string;
  alert?: boolean;
  dy?: number;
}

export interface ThresholdLine {
  val: number;
  text: string;
  align?: 'start' | 'middle' | 'end';
  dy?: number;
}

export type ComparisonTabId =
  | 'clean-undersides'
  | 'first-layer-grip'
  | 'stray-swap-catch'
  | 'resume-shift-halt';

export type ComparisonChartSpec =
  | {
      mode: 'split-trace';
      title: string;
      unit: string;
      yMin: number;
      yMax: number;
      ticks: readonly ChartTick[];
      left: SplitHalf;
      right: SplitHalf;
    }
  | {
      mode: 'profile';
      title: string;
      unit: string;
      yMin: number;
      yMax: number;
      ticks: readonly ChartTick[];
      thresh?: ThresholdLine;
      pts: readonly ProfilePoint[];
      xLeft: string;
      xRight: string;
    }
  | {
      mode: 'bars-trace';
      title: string;
      unit: string;
      yMin: number;
      yMax: number;
      ticks: readonly ChartTick[];
      pts: readonly BarTracePoint[];
    };

export interface ComparisonTab {
  id: ComparisonTabId;
  label: string;
  file: string;
  alt: string;
  /** What the figures and the photo rest on. */
  evidence: Evidence;
  cropClass: 'crop-whole' | 'crop-top' | 'crop-specks';
  showAbTags?: boolean;
  photoBadge?: string;
  alternateMesh?: {
    file: string;
    alt: string;
    buttonLabel: string;
    backLabel: string;
  };
  timelapse?: {
    videoFile: string;
    posterFile: string;
    alt: string;
    evidence: Evidence;
  };
  chart: ComparisonChartSpec;
  resVal: string;
  resSub: string;
}

/**
 * Real measurements collected from live Snapmaker U1 (0.6 mm hardened steel nozzle) prints:
 * - Clean undersides: 20-column optical pixel-contrast profile measured directly across the A/B
 *   macro photo (left PLA stock supports mean 5.79% vs right PETG release interface mean 3.22%,
 *   1.80x calmer optical texture; not stylus Ra/Rz).
 * - First-layer grip: the bottom probed row printed in bed-mesh-plate1a.webp, digit for digit, plus
 *   the -0.205 mm front-left PEI notch marked in the same picture.
 * - Stray swap catch: real Mini U1 multi-plate counts (204 baseline, 137 stray orange plate, 16 clean).
 * - Resume shift check: live Run 3 XY shift (0.08 mm normal settle, 8.41 mm after a toolhead detach).
 *   Drawplate only warns about it. It cannot stop the printer.
 */
export const COMPARISON_TABS: readonly ComparisonTab[] = [
  {
    id: 'clean-undersides',
    label: 'Clean undersides',
    file: 'media/peel-real-ab-underside.jpg',
    alt: 'Photo of two printed undersides on a wood table: PLA supports on the left, a PETG release layer on the right',
    evidence: {
      class: 'reported-only-separate-print',
      record: 'liveShowdownPrint',
      note: 'Both figures are image contrast measured from this photo, not roughness or peel force. The two bridges were printed with lines 90 degrees apart, which changes how light falls on them.',
    },
    cropClass: 'crop-whole',
    showAbTags: true,
    timelapse: {
      videoFile: 'media/peel-u1-timelapse.mp4',
      posterFile: 'media/peel-u1-timelapse-poster.webp',
      alt: 'Snapmaker U1 timelapse of the A/B peel bridge print',
      evidence: {
        class: 'historic-receipt',
        record: 'closedLoopReceipt',
        note: 'It lists 100 layers and 10 head swaps at 11.3 s median.',
      },
    },
    chart: {
      mode: 'split-trace',
      title: 'Measured image-texture variation',
      unit: 'Pixel contrast, lower is calmer',
      yMin: 0,
      yMax: 7,
      ticks: [
        [0, '0%'],
        [3.5, '3.5%'],
        [7, '7%'],
      ],
      left: {
        label: 'Without Drawplate (5.79%)',
        mean: 5.79,
        alert: true,
        pts: [5.09, 5.58, 5.66, 5.41, 5.76, 5.86, 6.3, 6.63, 6.22, 5.39],
      },
      right: {
        label: 'With Drawplate (3.22%)',
        mean: 3.22,
        alert: false,
        pts: [3.82, 3.11, 3.01, 3.09, 3.13, 3.16, 3.19, 3.22, 3.2, 3.28],
      },
    },
    resVal: '1.80x',
    resSub: 'calmer: about 44% less image texture across the photographed underside pair',
  },
  {
    id: 'first-layer-grip',
    label: 'First-layer grip',
    file: 'media/fail-cold-edge.webp',
    alt: 'Corner lift and detached brim at the front edge of the Snapmaker U1 plate',
    evidence: {
      class: 'reported-only-drawing',
      record: 'firstLayerGrip',
      note: 'The photo shows a corner lift from a real print. Its cause is not proven.',
    },
    cropClass: 'crop-top',
    photoBadge: 'Lifted corner',
    alternateMesh: {
      file: 'media/bed-mesh-plate1a.webp',
      alt: 'Plate 1A bed mesh picture with the low spots marked',
      buttonLabel: 'Bed height',
      backLabel: 'Photo',
    },
    chart: {
      mode: 'profile',
      title: 'U1 bed height, front row of the picture (mm)',
      unit: 'Orange marks a low spot',
      yMin: -0.24,
      yMax: 0.08,
      ticks: [
        [-0.2, '-0.20'],
        [-0.1, '-0.10'],
        [0, '0.00'],
      ],
      thresh: {
        val: -0.15,
        text: 'Grip may be weak',
        align: 'middle',
        dy: 14,
      },
      pts: [
        { x: 'Notch', y: -0.205, alert: true },
        { x: '37', y: -0.09 },
        { x: '62', y: -0.12 },
        { x: '86', y: -0.1 },
        { x: '110', y: -0.1 },
        { x: '135', y: -0.09 },
        { x: '160', y: -0.11 },
        { x: '184', y: -0.12 },
        { x: '208', y: -0.15, alert: true },
        { x: '233', y: -0.11 },
      ],
      xLeft: 'Front-left notch (-0.21 mm)',
      xRight: 'Front-right dip (-0.15 mm)',
    },
    resVal: '-0.21 mm',
    resSub: 'lowest spot marked on the bed-mesh picture',
  },
  {
    id: 'stray-swap-catch',
    label: 'Stray swaps',
    file: 'media/fail-phantom-orange.webp',
    alt: 'Stray orange PETG specks printed on charcoal parts',
    evidence: { class: 'reported-slice-estimate', record: 'miniU1SwapCatch' },
    cropClass: 'crop-specks',
    chart: {
      mode: 'bars-trace',
      title: 'Wasted nozzle swaps removed',
      unit: 'Mini U1 project, Orca 2.4.3',
      yMin: 0,
      yMax: 240,
      ticks: [
        [0, '0'],
        [120, '120'],
        [240, '240'],
      ],
      pts: [
        { label: 'Before Drawplate', val: 204, text: '204 (7h 53m)', alert: true, dy: -9 },
        { label: 'Color-leak plate', val: 137, text: '137 stray', alert: true, dy: -10 },
        { label: 'With Drawplate', val: 16, text: '16 (4h 45m)', alert: false, dy: -11 },
      ],
    },
    resVal: '3h 08m',
    resSub: 'less estimated print time, with 204 swaps down to 16 across split plates',
  },
  {
    id: 'resume-shift-halt',
    label: 'Resume shift',
    file: 'media/fail-layer14-shift.webp',
    alt: 'Parts with a sideways layer shift after Head 2 came off and the print resumed',
    evidence: { class: 'recorded-motor-replay', record: 'resumeShiftReplay' },
    cropClass: 'crop-top',
    chart: {
      mode: 'bars-trace',
      title: 'XY shift after toolhead detach (mm)',
      unit: 'Drawplate only warns',
      yMin: 0,
      yMax: 10,
      ticks: [
        [0, '0 mm'],
        [5, '5 mm'],
        [10, '10 mm'],
      ],
      pts: [
        { label: 'Normal settle', val: 0.08, text: '0.08 mm', alert: false, dy: -10 },
        { label: 'Warning limit', val: 0.5, text: '0.50 mm', alert: false, dy: -10 },
        { label: 'After detach', val: 8.41, text: '8.41 mm', alert: true, dy: -10 },
      ],
    },
    resVal: '8.41 mm',
    resSub: 'sideways shift. Drawplate warns past 0.50 mm and cannot stop the printer',
  },
] as const;

export interface HardwareCatchRow {
  id: string;
  title: string;
  summary: string;
  thumb?: string;
  thumbClass?: 'thumb-specks' | 'thumb-top';
  /** Drawn on the tile. Under a photo it shows until the photo has arrived, so no tile is ever blank. */
  iconKind?: 'orca' | 'temp' | 'brim' | 'swaps' | 'shift';
  code?: string;
  /** Left out for the one row that is a setup step and not a failure. */
  evidence?: Evidence;
  /** The photo of this failure, on the home page. A row with one goes there and nowhere else. */
  tab?: ComparisonTabId;
  /** Where a row without a photo goes. */
  href?: 'studio' | 'watch' | 'developers';
  queryOrHash?: string;
}

export const HARDWARE_CATCH_ROWS: readonly HardwareCatchRow[] = [
  {
    id: 'brim',
    title: 'Corner lift and detached brim',
    summary: 'The brim came away from the part. Drawplate adds a note about the elephant-foot setting, and the file can still pass.',
    evidence: { class: 'photo-only' },
    thumb: 'media/fail-cold-edge.webp',
    iconKind: 'brim',
    tab: 'first-layer-grip',
  },
  {
    id: 'swaps',
    title: 'Stray head swaps',
    summary: '137 stray orange swaps on a charcoal plate. Splitting the plates took 204 swaps down to 16. Drawplate adds a note about a head used for a very small part, and the file can still pass.',
    evidence: { class: 'reported-slice-estimate', record: 'miniU1SwapCatch' },
    thumb: 'media/fail-phantom-orange.webp',
    thumbClass: 'thumb-specks',
    iconKind: 'swaps',
    tab: 'stray-swap-catch',
  },
  {
    id: 'temperature',
    title: 'Bed temperature conflict',
    summary: 'PETG-CF needs 70 to 85 °C and TPU needs 40 to 65 °C, so the two went onto separate plates.',
    evidence: { class: 'reported-only', record: 'livePreflightCatch' },
    iconKind: 'temp',
    href: 'developers',
    queryOrHash: '#rules',
  },
  {
    id: 'shift',
    title: 'Resume shift',
    summary: 'An 8.41 mm sideways shift after Head 2 came off. Drawplate warns past 0.50 mm.',
    evidence: { class: 'recorded-motor-replay', record: 'resumeShiftReplay' },
    thumb: 'media/fail-layer14-shift.webp',
    // The photo is tall and its middle is bare plate, so the thumbnail is taken from the top.
    thumbClass: 'thumb-top',
    iconKind: 'shift',
    tab: 'resume-shift-halt',
  },
  {
    id: 'pair-orca',
    title: 'Pair with Snapmaker Orca',
    summary: 'Install U1 Textured PEI first-layer presets and wire the Orca check hook locally.',
    iconKind: 'orca',
    code: 'drawplate pair-orca',
    href: 'developers',
    queryOrHash: '#orca-hook',
  },
] as const;
