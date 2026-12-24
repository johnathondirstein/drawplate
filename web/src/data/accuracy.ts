/**
 * The second sealed exam of 24 December 2026, as `accuracy` in spec/facts.json records it. The truth gate
 * compares every number here with that block and with fixtures/accuracy/exam-results.csv.
 */
export const ACCURACY = {
  evidenceClass: 'measured-on-author-machine' as const,
  slicerVersion: 'Snapmaker Orca 2.4.3',
  files: 544,
  counted: 520,
  right: 504,
  pct: '96.92%',
  mustPass: 380,
  mustPassRight: 364,
  mustFail: 140,
  defectKinds: 14,
  missed: 16,
  missedOverFlowLimit: 5,
  unsure: 24,
  unsureFailed: 23,
  docPath: 'docs/accuracy.md',
} as const;
