import type { U1GcodeVerifyReport } from '../../lib/drawplate';
import { plateOutcome } from '../../lib/plateChecks.ts';

/** Every answer Studio and Watch can give about a print. Each one has its own look, word and icon. */
export type VerdictState =
  | 'checking'
  | 'pass'
  | 'notes'
  | 'incomplete'
  | 'fail'
  | 'unreadable'
  | 'fixed'
  /** The file is fine. A head, or the printer itself, is not ready for it. Only Watch can know. */
  | 'heads'
  | 'printer';

/** The word on the badge. While a check runs there is no answer yet, so there is no badge. */
export const BADGES: Record<Exclude<VerdictState, 'checking'>, string> = {
  pass: 'Passed',
  notes: 'Passed, read the note',
  incomplete: 'Check not finished',
  fail: 'Do not print yet',
  unreadable: 'Could not read',
  fixed: 'Fixed copy',
  heads: 'Check the heads',
  printer: 'Printer not ready',
};

/** The answer for one checked print. A pass that depends on settings chosen by hand is never plain. */
export function checkState(
  report: U1GcodeVerifyReport,
  {
    custom = false,
    declared,
    missingComparison = false,
    siblingsPassed = true,
  }: {
    custom?: boolean;
    declared?: U1GcodeVerifyReport;
    /** The file's own settings could not be checked beside the ones chosen by hand. */
    missingComparison?: boolean;
    /** Every other plate in the same file passed as well. */
    siblingsPassed?: boolean;
  } = {},
): VerdictState {
  const outcome = plateOutcome(report, custom, declared);
  if (outcome === 'unreadable') return 'unreadable';
  if (outcome === 'failed') return 'fail';
  if (outcome === 'incomplete' || missingComparison) return 'incomplete';
  return outcome === 'passed' && siblingsPassed ? 'pass' : 'notes';
}

/** "Head 2", "Heads 1, 2 and 3" or "all four heads". */
export function headList(heads: number[]): string {
  if (heads.length === 4) return 'all four heads';
  if (heads.length < 2) return `Head\u00a0${heads[0]}`;
  return `Heads ${heads.slice(0, -1).join(', ')} and ${heads.at(-1)}`;
}
