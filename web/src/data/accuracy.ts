/**
 * The sealed exam of 25 December 2026, as `accuracy` in spec/facts.json records it. The truth gate
 * compares every number here with that block and with fixtures/accuracy/exam-results.csv.
 */
export const ACCURACY = {
  evidenceClass: 'measured-on-author-machine' as const,
  slicerVersion: 'Snapmaker Orca 2.4.3',
  files: 544,
  counted: 512,
  right: 495,
  pct: '96.68%',
  mustPass: 372,
  mustPassRight: 355,
  mustFail: 140,
  defectKinds: 14,
  missed: 17,
  missedStacked: 14,
  missedStackedOverFlowLimit: 4,
  missedSideBySideFlow: 3,
  missedOverFlowLimit: 7,
  unsure: 32,
  unsureFailed: 25,
  docPath: 'docs/accuracy.md',
} as const;
