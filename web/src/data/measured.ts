/**
 * Two logged prints, one speed test and two failures of our own, as spec/facts.json records them.
 * web/test/webpages-pages.test.mjs compares every number here with that file.
 */

/** `physicalPrintStatus.closedLoopReceipt` and `physicalPrintStatus.print2FitAtlas` */
export const PRINT_RUNS = [
  {
    record: 'closedLoopReceipt',
    name: 'Print #1',
    part: 'Two PLA bridges, one on a PETG release layer',
    layersCompleted: 100,
    totalLayers: 100,
    measuredSwaps: 10,
    medianSwapSeconds: 11.3,
    telemetryRows: 3751,
    errors: 0,
    verdict: 'VERIFIED',
  },
  {
    record: 'print2FitAtlas',
    name: 'Print #2',
    part: 'Fit gauge in PLA and PETG',
    layersCompleted: 46,
    totalLayers: 46,
    measuredSwaps: 45,
    medianSwapSeconds: 8.1,
    telemetryRows: 3173,
    errors: 0,
    verdict: 'INCOMPLETE',
  },
] as const;

/** `physicalPrintStatus.print2FitAtlas`, the prediction that was wrong included */
export const PRINT_2 = {
  checksPassed: 10,
  checksTotal: 11,
  printMinutes: 96,
  slicerPredictedMinutes: 95.6,
  drawplatePredictedMinutes: 100.3,
} as const;

/** `performance` */
export const SPEED = {
  cliFileMb: 50.2,
  cliMbPerS: 316.3,
  cliPeakMemoryMb: 7.5,
  offlineCopyMb: 10.1,
} as const;

/** `towerSurgeon.ownFirstSlice` */
export const TOWER = { outsideProbedAreaMm: 14.8 } as const;

/** `physicalPrintStatus.miniU1SwapCatch` */
export const SWAPS = { beforeSwaps: 204, strayOrangePlateSwaps: 137, afterSwaps: 16, estimatedTimeSaved: '3h 08m' } as const;
