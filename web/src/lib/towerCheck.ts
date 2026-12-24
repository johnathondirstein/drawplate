import type { U1GcodeVerifyReport } from './drawplate';

/**
 * Whether a print that passed has a note about where its prime tower stands, which a move may clear.
 * These two are notes, never problems, so they stay out of the list that `canRepair` goes by. That
 * list promises a copy that passes as a whole, and a moved tower can still leave one of them behind.
 */
export function canRelocateTower(
  report: Pick<U1GcodeVerifyReport, 'verdict' | 'advisoryCountsByCode'>,
): boolean {
  const notes = report.advisoryCountsByCode ?? {};
  return (
    report.verdict === 'PASS' &&
    (notes.PRIME_TOWER_OUTSIDE_MESH > 0 || notes.PRIME_TOWER_PAST_EDGE > 0)
  );
}
