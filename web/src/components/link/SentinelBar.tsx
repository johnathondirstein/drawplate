import { U1Activity } from '../U1Activity';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { problemName } from '../../lib/drawplate';
import {
  COLD_ATTACH_NOTE,
  fetchSealedReceipt,
  mustCancel,
  outcomeNote,
  sentinelBarState,
  SPOOL_LABELS,
} from '../../lib/sentinelState';
import { useU1Link } from '../../lib/useU1Link';
import { Copy, download } from '../Inspector';
import { VerdictBadge } from '../studio/VerdictBadge';
import './link.css';

function shortHash(value: string | null | undefined): string {
  if (!value) return '';
  return value.length > 18 ? value.slice(0, 18) : value;
}

/** The words for the problem the Sentinel put first. A code never reaches the page. */
export const sentinelProblem = (code: string): string => SPOOL_LABELS[code] ?? problemName(code);

/** The same answers as everywhere else. An audit that found problems is as red as a file that has them. */
export const BAR_VERDICT = {
  pass: 'pass',
  sealed: 'pass',
  stop: 'fail',
  partial: 'incomplete',
  failed: 'unreadable',
} as const;

/** Direct-Send Auto-Sentinel live pre-flight & Proof-of-Print seal banner. */
export function SentinelBar({ compact = false }: { compact?: boolean }) {
  const { sentinel, hasServer, demoMode, isLoopback, retrySentinel } = useU1Link();
  const [retrying, setRetrying] = useState(false);
  const [retryNote, setRetryNote] = useState<string | null>(null);
  const [dismissedKey, setDismissedKey] = useState<string | null>(null);
  const [foldedPassKey, setFoldedPassKey] = useState<string | null>(null);
  const [downloading, setDownloading] = useState(false);
  const saving = useRef<AbortController | null>(null);
  const [downloadError, setDownloadError] = useState<{ key: string; message: string } | null>(null);

  // The alert is part of the key, so dismissing an earlier STOP can never hide a later detach.
  const eventKey = `${sentinel.filename ?? ''}:${sentinel.state}:${sentinel.checkedAt ?? ''}:${sentinel.registrationAlert?.reason ?? ''}:${sentinel.bedMeshOk}:${sentinel.sealedReceipt?.chainSha256 ?? ''}`;
  const barState = sentinelBarState(sentinel);
  const cancel = mustCancel(sentinel);
  const showingReceipt = hasServer && !demoMode && dismissedKey !== eventKey && !!sentinel.sealedReceipt;
  useLayoutEffect(() => {
    setDownloading(false);
    return () => {
      saving.current?.abort();
      saving.current = null;
    };
  }, [eventKey, showingReceipt]);

  // In /app compact mode, PASS folds away cleanly after 6 seconds. STOP never auto-hides.
  useEffect(() => {
    if (!compact || barState !== 'pass') return;
    const timer = window.setTimeout(() => setFoldedPassKey(eventKey), 6000);
    return () => clearTimeout(timer);
  }, [compact, barState, eventKey]);

  if (!hasServer || demoMode) return null;
  if (dismissedKey === eventKey) return null;
  if (compact && foldedPassKey === eventKey && barState === 'pass') return null;
  if (!barState) return null;

  async function retry() {
    setRetrying(true);
    setRetryNote(null);
    const done = await retrySentinel();
    setRetryNote(done.ok ? 'Read and checked again just now.' : (done.error ?? 'Could not check again.'));
    setRetrying(false);
  }

  async function downloadSealedReceipt() {
    if (!sentinel.sealedReceipt || saving.current) return;
    const request = new AbortController();
    saving.current = request;
    setDownloading(true);
    setDownloadError(null);
    const got = await fetchSealedReceipt(fetch, sentinel.sealedReceipt, request.signal);
    if (request.signal.aborted) return;
    saving.current = null;
    setDownloading(false);
    if (got.ok) {
      const stem = (sentinel.filename || 'u1-print').replace(/\.(gcode|g|gco)(\.3mf)?$/i, '');
      download(new Blob([got.text], { type: 'application/json' }), `${stem}-proof-of-print.json`);
    } else {
      setDownloadError({ key: eventKey, message: got.error });
    }
  }

  const isAlert = barState === 'stop';
  const verdict = barState === 'checking' ? undefined : BAR_VERDICT[barState];
  // The print is already running or over, so "Do not print yet" would come too late.
  const word = !isAlert ? undefined
    : cancel ? 'Cancel this print' : sentinel.sealedReceipt ? 'Problem found' : 'Pause this print';
  const saveFailed = downloadError?.key === eventKey;
  const top = sentinel.topViolation;
  const detached = sentinel.registrationAlert?.action === 'CANCEL_DO_NOT_RESUME';

  return (
    <div
      className={'sentinel-bar' + (compact ? ' sentinel-bar-compact' : '')}
      data-state={barState === 'sealed' && saveFailed ? 'failed' : barState}
      data-verdict={verdict}
      role={isAlert ? 'alert' : 'status'}
    >
      {verdict && <VerdictBadge state={verdict} word={word} />}
      <div className="sentinel-copy">
        {barState === 'checking' && (
          <span>
            <U1Activity compact label="Checking the live print file" />
            {sentinel.filename ? ` (${sentinel.filename})` : ''}
          </span>
        )}
        {barState === 'pass' && (
          <span>
            <strong>File check passed.</strong>
            {sentinel.timing === 'before-layer-1' ? ' Verified before Layer 1.' : ''}
            {sentinel.timing === 'late' ? ' Layer 1 started before the check finished.' : ''}
          </span>
        )}
        {cancel && (
          <span>
            <strong>Cancel print on your U1 screen. Do not resume.</strong>{' '}
            {detached
              ? 'Toolhead detach or shift detected.'
              : 'The first layer falls outside the probed bed mesh or the safe plate area.'}{' '}
            Drawplate is read-only and cannot stop the printer.
          </span>
        )}
        {barState === 'stop' && !sentinel.sealedReceipt && !cancel && (
          <span>
            <strong>
              Pre-flight STOP
              {top
                ? `: ${sentinelProblem(top.code)}${top.line > 0 ? ` at line ${top.line}` : ''}`
                : ''}.
            </strong>{' '}
            Tap Pause on your U1's screen. Drawplate can't pause it for you.
          </span>
        )}
        {barState === 'stop' && sentinel.sealedReceipt && !cancel && (
          <span>
            <strong>Run audit found issues ({sentinel.sealedReceipt.verdict})</strong>{' '}
            {shortHash(sentinel.sealedReceipt.chainSha256)}
          </span>
        )}
        {barState === 'partial' && (
          <span>
            <strong>
              {sentinel.sealedReceipt ? 'Print finished, not verified' : 'Not fully checked'}
            </strong>{' '}
            {outcomeNote(sentinel) ??
              (sentinel.coldAttached
                ? null
                : sentinel.bedMeshOk === null
                  ? 'Probed bed mesh was not available.'
                  : sentinel.headContractOk === null
                    ? 'The loaded spools could not be compared with this file.'
                    : sentinel.sealedReceipt
                      ? 'The receipt lists what is missing.'
                      : 'Review unknown macros or unconfirmed spools.')}
          </span>
        )}
        {sentinel.coldAttached && <span> {COLD_ATTACH_NOTE}</span>}
        {/* A check made after printing began cannot stop what already printed. */}
        {sentinel.timing === 'late' && (barState === 'stop' || barState === 'partial') && (
          <span> Layer 1 had already started when this check finished.</span>
        )}
        {retryNote && <span role="status"> {retryNote}</span>}
        {barState === 'failed' && (
          <span>
            <strong>This job was not checked</strong>{' '}
            {sentinel.error || 'Could not read the active job file.'}
          </span>
        )}
        {barState === 'sealed' && sentinel.sealedReceipt && (
          <span>
            <strong>Proof-of-Print sealed</strong>{' '}
            <code className="mono">{shortHash(sentinel.sealedReceipt.chainSha256)}</code>
          </span>
        )}
        {saveFailed && <span role="alert"> {downloadError.message}</span>}
      </div>

      <div className="sentinel-actions">
        {barState === 'pass' && sentinel.receiptId && (
          <Copy value={sentinel.receiptId} label="Copy receipt ID" className="btn btn-quiet" />
        )}
        {/* A failed run needs its receipt most: it says why. */}
        {sentinel.sealedReceipt && (
          <button
            type="button"
            className="btn btn-raised"
            disabled={downloading}
            aria-busy={downloading}
            onClick={() => void downloadSealedReceipt()}
          >
            {downloading ? <U1Activity compact label="Saving receipt" /> : 'Save receipt'}
          </button>
        )}
        {barState === 'failed' && (
          <button
            type="button"
            className="btn btn-quiet"
            disabled={retrying || !isLoopback}
            aria-busy={retrying}
            title={isLoopback ? undefined : 'Do this on the computer that runs Drawplate.'}
            onClick={() => void retry()}
          >
            {retrying ? <U1Activity compact label="Checking again" /> : 'Try again'}
          </button>
        )}
        {isAlert && (
          <button
            type="button"
            className="btn btn-quiet"
            onClick={() => setDismissedKey(eventKey)}
          >
            Dismiss
          </button>
        )}
      </div>
    </div>
  );
}
