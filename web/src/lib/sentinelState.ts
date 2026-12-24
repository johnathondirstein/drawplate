// What the Sentinel banner says, in order of urgency. Kept pure so the order can be tested.

export type SentinelBarState =
  | 'checking'
  | 'pass'
  | 'stop'
  | 'partial'
  | 'failed'
  | 'sealed'
  | null;

export type SentinelFacts = {
  state: string;
  bedMeshOk: boolean | null;
  registrationAlert?: { action: string } | null;
  sealedReceipt: { passed: boolean; verdict?: string } | null;
  /* The rest come from newer servers. */
  finalOutcome?: string | null;
  coverageTruncated?: boolean;
  omittedRows?: number | null;
  continuityConfirmed?: boolean | null;
  connectionGap?: boolean;
  coldAttached?: boolean;
};

export const COLD_ATTACH_NOTE =
  'Drawplate connected after this print started, so the checks before Layer 1 were skipped.';

/**
 * Reads the sealed receipt. Every way it can fail comes back as words to show, so a download never
 * ends in silence.
 */
export async function fetchSealedReceipt(
  fetchImpl: typeof fetch,
  expected?: { chainSha256: string; verdict: string; passed: boolean },
  cancel?: AbortSignal,
): Promise<{ ok: true; text: string } | { ok: false; error: string }> {
  const failed = (why: string) => ({ ok: false as const, error: `The receipt was not saved. ${why}` });
  const deadline = AbortSignal.timeout(10_000);
  const signal = cancel ? AbortSignal.any([deadline, cancel]) : deadline;
  try {
    const res = await fetchImpl('/v1/sentinel/receipt', { cache: 'no-store', signal });
    const text = await res.text();
    signal.throwIfAborted();
    if (res.ok) {
      // This endpoint serves the latest print. A new one may have finished since the click.
      if (expected) {
        let receipt;
        try {
          receipt = JSON.parse(text);
        } catch {
          return failed('The receipt could not be read. Try again.');
        }
        if (
          !expected.chainSha256 || receipt?.chainSha256 !== expected.chainSha256 ||
          receipt.verdict !== expected.verdict || receipt.passed !== expected.passed
        ) return failed('This receipt does not match the print shown. Refresh the page and try again.');
      }
      return { ok: true, text };
    }
    let reason: unknown;
    try {
      reason = JSON.parse(text)?.error;
    } catch {
      // Not every error page is JSON.
    }
    return failed(typeof reason === 'string' && reason ? reason : `The server answered ${res.status}.`);
  } catch {
    if (deadline.aborted) return failed('The download took too long. Try again.');
    return failed('Drawplate on this computer could not be reached.');
  }
}

/**
 * What the check of the loaded spools and the run itself found. These codes never come from the file
 * check. web/test/verdict-states.test.mjs reads them from head_contract.rs and cockpit/sentinel.mjs.
 */
export const SPOOL_LABELS: Record<string, string> = {
  FILAMENT_NOT_LOADED: 'A head this file needs has no filament confirmed',
  RFID_FIRST_LAYER_TEMP_UNDERSHOOT: 'First layer is cooler than a loaded spool asks for',
  STALE_TPU_PA_CLOG_RISK: 'Pressure advance looks too high for this filament',
  EXTRUDER_OFFSET_SPREAD_HIGH: 'The saved head offsets are far apart',
  HYGROSCOPIC_DRYING_REMINDER: 'A loaded filament should be dry before you print',
  MISSING_FILE_NOZZLE: 'The file does not name a nozzle size for every head',
  PREPRINT_COREXY_HOMING_PHASE_SHIFT: 'The printer homed to a different place than before',
  STATIC_CHECK_FAILED: 'The file did not pass its own check',
  PRINTER_EXCEPTION: 'The printer reported an error during the print',
  TELEMETRY_COVERAGE_TRUNCATED: 'The record of this print is not complete',
  UNCONFIRMED_CONTINUITY_AFTER_GAP: 'The connection dropped, so this may not be the same print',
  EVIDENCE_INCOMPLETE: 'Some readings from this print are missing',
  VIOLATION: 'The file has a problem',
  RFID_TEMP_EXCEEDS_SPOOL_TAG: 'Hotter than a loaded spool allows',
  RFID_TEMP_BELOW_SPOOL_TAG: 'Colder than a loaded spool allows',
  HEAD_CONTRACT_MISMATCH: 'The loaded spools do not match this file',
  MATERIAL_MISMATCH: 'A loaded spool does not match the material this file needs',
  UNLOADED_GHOST_RFID: 'A head has a spool tag but no filament',
  HALL_DOCK_PIN_ANOMALY: 'A toolhead is not seated in its dock',
  MISSING_LIVE_NOZZLE: 'A head has not reported its nozzle size',
  NOZZLE_DIAMETER_MISMATCH: 'A nozzle does not match the size this file needs',
};

/**
 * A detached or shifted toolhead, or a first layer off the bed mesh. Nothing outranks either, not
 * even a sealed receipt that passed.
 */
export const mustCancel = (status: SentinelFacts): boolean =>
  status.registrationAlert?.action === 'CANCEL_DO_NOT_RESUME' || status.bedMeshOk === false;

/**
 * Why a finished or running print cannot be called verified, in words. The end of the run outranks
 * the check made before it started.
 */
export function outcomeNote(status: SentinelFacts): string | null {
  if (status.coverageTruncated)
    return `The print was too long to record in full: ${(status.omittedRows ?? 0).toLocaleString('en')} readings were left out.`;
  if (status.finalOutcome === 'CANCELLED') return 'The print was canceled before it finished.';
  if (status.finalOutcome === 'ERROR') return 'The print stopped with an error.';
  if (status.connectionGap)
    return 'The connection to the U1 dropped. What is shown here is from before it did.';
  if (status.continuityConfirmed === false)
    return 'The connection dropped during this print, so it cannot be confirmed as the same job.';
  return null;
}

export function sentinelBarState(status: SentinelFacts): SentinelBarState {
  if (mustCancel(status) || status.finalOutcome === 'FAILED') return 'stop';
  const unfinished = !!status.finalOutcome && status.finalOutcome !== 'VERIFIED';
  // An earlier pass says nothing once the run itself could not be followed to its end.
  const tracked = !!status.sealedReceipt || !['idle', 'paused'].includes(status.state);
  if (unfinished || (tracked && outcomeNote(status)))
    return status.state === 'fail' && !status.sealedReceipt ? 'stop' : 'partial';
  if (status.sealedReceipt?.passed) return 'sealed';
  // Missing evidence is not a problem found, but it is never a seal either.
  if (status.sealedReceipt)
    return status.sealedReceipt.verdict === 'INCOMPLETE' ? 'partial' : 'stop';
  switch (status.state) {
    case 'checking':
      return 'checking';
    case 'pass':
      return 'pass';
    case 'fail':
      return 'stop';
    case 'warn':
      return 'partial';
    case 'error':
      return 'failed';
    default:
      // A print joined midway has no verdict, and saying nothing would read as all clear.
      return status.coldAttached ? 'partial' : null;
  }
}
