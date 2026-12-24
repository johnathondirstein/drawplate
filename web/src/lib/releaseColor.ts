import type { ResidueResult } from './peel';

/** Whose photos are on the bench: the made-up sample, our own real print, or yours. */
export type PeelPhotos = 'sample' | 'proof' | 'own';

/** Too gray to be looked for, so until you pick a color nothing is claimed about your photos. */
export const NO_COLOR = '#808080';

/** The release filament to look for. The built-in photos have a known one. Yours is picked by you. */
export const releaseColor = (
  photos: PeelPhotos,
  picked: Partial<Record<PeelPhotos, string>>,
  known: { sample: string; proof: string },
) => picked[photos] ?? (photos === 'own' ? NO_COLOR : known[photos]);

/** What was left on one surface, in words for the table. */
export function leftWords(found: ResidueResult | undefined, color: string): string {
  if (!found) return 'Not measured';
  if (color === NO_COLOR) return 'Pick its color first';
  if (found.reason === 'neutral') return 'Color too gray to find';
  if (found.reason === 'similar') return 'Too close to the part color';
  return found.metrics?.specks ? `${found.metrics.areaMm2.toFixed(2)} mm²` : 'None found';
}
