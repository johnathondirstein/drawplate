import type { U1GcodeVerifyReport } from '../../lib/drawplate';
import { reviewNotes } from '../../lib/plateChecks';
import type { PreflightResult } from '../../lib/watch';
import { checkState, type VerdictState } from '../studio/verdictState';

/** Why a file has no result, with the look of the same answer in Studio. */
export type FileTrouble = { state: 'incomplete' | 'unreadable' | 'fail'; title: string; text: string };

/**
 * Which answer Watch gives. What is wrong with the file comes first, because it is true whatever
 * printer it is set beside. Then the printer, then its heads.
 */
export function answerState(
  report: U1GcodeVerifyReport,
  result: PreflightResult,
  plates = 1,
): Exclude<VerdictState, 'checking'> {
  const heads = result.heads.filter((h) => h.used);
  const file = checkState(report, { siblingsPassed: plates < 2 });
  if (file !== 'pass' && file !== 'notes') return file as Exclude<VerdictState, 'checking'>;
  if (heads.some((h) => h.tone === 'hold') && !result.jobHoldReason) return 'heads';
  // A file that prints with no head has nothing to wait for.
  if (!result.go) return result.jobHoldReason && heads.length ? 'printer' : 'fail';
  return file === 'notes' || heads.some((h) => h.tone === 'note') ? 'notes' : 'pass';
}

/** What to read before a print that passed. The badge promises a note, so there is always one. */
export function answerNotes(
  report: U1GcodeVerifyReport,
  result: PreflightResult,
  plate?: { plate?: number; plates: number },
): string[] {
  return [
    ...(plate && plate.plates > 1
      ? [`Only Plate ${plate.plate} was compared. Choose another plate in Studio to check its spools.`]
      : []),
    ...reviewNotes(report),
    ...result.heads.filter((h) => h.tone === 'note').map((h) => `Head ${h.head}: ${h.headline}.`),
  ];
}
