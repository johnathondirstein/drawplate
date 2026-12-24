import type { Corners } from '../lib/peel';

/**
 * Real photograph of both undersides printed side-by-side on a live Snapmaker U1
 * (0.6 mm hardened steel nozzle, 0.24 mm layers, 100 layers, Ivory White PLA with
 * Signal Orange PETG HF easy-peel interface on B). Corners are exact 1600x1200 photo pixels
 * mapping the 40 mm bridge span (`tl -> tr`) and 30 mm bridge width (`tl -> bl`).
 */
export interface RealPeelProof {
  /** What was printed and how, in one line. */
  caption: string;
  releaseHex: string;
  a: { src: string; corners: Corners };
  b: { src: string; corners: Corners };
}

export const REAL_PEEL_PROOF: RealPeelProof = {
  caption:
    'Printed side-by-side on a Snapmaker U1 (0.6 mm nozzle, 0.24 mm layers, Ivory White PLA; A stock PLA supports vs B Signal Orange PETG HF easy-peel).',
  releaseHex: '#FB7E1B',
  a: {
    src: 'media/peel-real-ab-underside.jpg',
    corners: [
      { x: 176, y: 868 },
      { x: 213, y: 330 },
      { x: 715, y: 330 },
      { x: 715, y: 868 },
    ],
  },
  b: {
    src: 'media/peel-real-ab-underside.jpg',
    corners: [
      { x: 733, y: 868 },
      { x: 733, y: 330 },
      { x: 1236, y: 330 },
      { x: 1276, y: 868 },
    ],
  },
};

/** The figures the documents quote for this photo. `spec/facts.json` holds the same ones. */
export const PUBLISHED_PEEL = {
  reliefPct: { a: 5.79, b: 3.22 },
  edgesPct: { a: 65.94, b: 7.16 },
} as const;

export function publishedWords(): string {
  const { reliefPct, edgesPct } = PUBLISHED_PEEL;
  return `The table is measured again in your browser, so a last digit can differ from the published figures: relief ${reliefPct.a}% for A and ${reliefPct.b}% for B, edges ${edgesPct.a}% and ${edgesPct.b}%. The two bridges were printed with lines 90 degrees apart, which also changes the edge figure.`;
}
