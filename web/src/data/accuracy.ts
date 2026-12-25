/**
 * The sealed exam of 24 December 2026, as `accuracy` in spec/facts.json records it. The truth gate
 * compares every number here with that block and with fixtures/accuracy/exam-results.csv.
 */
export const ACCURACY = {
  evidenceClass: 'measured-on-author-machine' as const,
  slicerVersion: 'Snapmaker Orca 2.4.3',
  files: 544,
  counted: 511,
  right: 501,
  pct: '98.04%',
  mustPass: 371,
  mustPassRight: 361,
  mustFail: 140,
  defectKinds: 14,
  missed: 10,
  missedOverFlowLimit: 1,
  unsure: 33,
  unsureFailed: 30,
  docPath: 'docs/accuracy.md',
} as const;
