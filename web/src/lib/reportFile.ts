/**
 * The saved report of one exact file. The original and the fixed copy have their own receipts, so a
 * report is always built from the file it is named after.
 */
import type { FlightCheckReceipt, U1GcodeVerifyReport } from './drawplate.ts';

export type Artifact = {
  role: 'original' | 'fixed';
  /** The file the receipt is about. */
  file: string;
  /** The receipt covers the extracted G-code, not the outer archive. */
  plate?: { number: number; total: number; entryName: string };
  customSettings?: boolean;
  receipt: FlightCheckReceipt;
  report: U1GcodeVerifyReport;
};

export function reportFile({ role, file, receipt, report, plate, customSettings }: Artifact) {
  const stem = file.replace(/\.(gcode\.3mf|gcode|g|gco|3mf)$/i, '');
  const scope = role === 'original' && plate ? `-plate-${plate.number}` : '';
  return {
    name: role === 'original' ? `${stem}${scope}.original.receipt.json` : `${stem}.receipt.json`,
    text: JSON.stringify({ ...receipt, report, artifact: { role, file, plate, customSettings } }, null, 2),
  };
}

/** Says so when a list, or the report behind it, does not detail every finding. */
export function detailsNote(report: U1GcodeVerifyReport, listed: number): string | null {
  const total = report.detailsTotal ?? report.totalViolationCount;
  if (total <= listed) return null;
  const detailed = report.detailsShown ?? report.violations.length;
  // The engine keeps at most 8 findings of each kind and 48 in all.
  const cap = detailed < total ? ' (at most 8 of each kind, 48 in all)' : '';
  return `Showing ${listed} of ${total.toLocaleString('en')} findings. The saved report counts all of them and details ${Math.min(detailed, total)}${cap}.`;
}
