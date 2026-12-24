import {
  explainProblem,
  stoppingNote,
  unconfirmedHeads,
  unreadableReason,
  VIOLATION_LABELS,
  wholeFileProblem,
  type U1GcodeVerifyReport,
} from '../../lib/drawplate';
import { advisoryText } from '../../lib/plateChecks';
import { placementOverflow } from '../../lib/verdictScope';

/**
 * What is wrong with the file itself, whatever printer it is compared with, or null when nothing is.
 * The words, and which finding speaks first, come from the same place Studio takes them.
 */
export function fileProblem(report: U1GcodeVerifyReport): string | null {
  if (report.verdict === 'PASS')
    return placementOverflow(report) ? 'Part of the first layer is outside the heated area.' : null;
  if (report.verdict === 'INVALID') return unreadableReason(report);
  const first =
    report.verdict === 'FAIL' ? (wholeFileProblem(report.violations) ?? report.violations[0]) : undefined;
  if (first) {
    // A finding with no words of its own must not borrow another one's cause.
    if (!VIOLATION_LABELS[first.code]) return 'Open it in Studio to see what is wrong.';
    // The quick check names no spot on the plate, so the words carry no layer.
    const spot = { layer: 0, head: 0, xMm: 0, yMm: 0, zMm: 0, snippet: '' };
    const { headline, cause } = explainProblem({ ...spot, ...first }, report);
    return `${headline}. ${cause}`;
  }
  const [head] = unconfirmedHeads(report);
  if (head) return `The filament on Head ${head} is not clear from the file. Open it in Studio to finish the check.`;
  const unknown = report.unknownMacrosSeen?.length;
  if (unknown)
    return `It uses ${unknown === 1 ? 'a command' : `${unknown} commands`} Drawplate doesn't know. Open it in Studio to see ${unknown === 1 ? 'it' : 'them'}.`;
  const stop = stoppingNote(report);
  return stop ? advisoryText(stop) : 'Open it in Studio to see what could not be checked.';
}
