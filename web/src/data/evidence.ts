/**
 * How much stands behind a number or a photo. The classes are the `evidenceClass` values in
 * spec/facts.json, and each one reads the same everywhere it is shown.
 */
export type EvidenceClass =
  | 'reported-only-separate-print'
  | 'reported-slice-estimate'
  | 'reported-only'
  | 'recorded-motor-replay'
  | 'reported-only-drawing'
  | 'historic-receipt'
  | 'measured-on-author-machine'
  /** Not in spec/facts.json: a photo that shows what happened and nothing about why. */
  | 'photo-only';

export const EVIDENCE_WORDS: Record<EvidenceClass, string> = {
  'reported-only-separate-print':
    'Reported from a separate live print. Its sliced file is not in the project.',
  'reported-slice-estimate': 'Reported slicer estimate. The sliced files are not in the project.',
  'reported-only': 'Reported. The print files are not in the project.',
  'recorded-motor-replay': 'Recorded motor replay. The recording is not in the project.',
  'reported-only-drawing':
    'Numbers read from a drawing of the U1 bed mesh. The mesh behind it is not in the project.',
  'historic-receipt': 'From a saved record of an earlier print. It cannot be replayed here.',
  'measured-on-author-machine':
    'Measured on our own computer. The test files are not in the project.',
  'photo-only': 'Photo of a real print. The cause is not proven.',
};

export interface Evidence {
  class: EvidenceClass;
  /** The entry under `physicalPrintStatus` in spec/facts.json that gives the class. */
  record?: string;
  /** What this particular figure or photo does not show. */
  note?: string;
}

export function evidenceWords({ class: kind, note }: Evidence): string {
  return note ? `${EVIDENCE_WORDS[kind]} ${note}` : EVIDENCE_WORDS[kind];
}
