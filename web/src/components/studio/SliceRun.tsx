import { U1Activity } from '../U1Activity';
import { useEffect, useState } from 'react';
import type { SliceVerifyResponse } from '../../lib/useU1Link';
import { slicePassed, sliceReason } from '../../lib/verdictScope';
import { Copy, StateIcon } from '../Inspector';
import '../link/link.css';

export type SliceRunState =
  | { phase: 'running'; startedAt: number }
  | { phase: 'done'; result: SliceVerifyResponse }
  | { phase: 'error'; message: string };

/** In-place progress and receipt card for local headless Snapmaker Orca Slice & Verify. */
export function SliceRun({
  state,
  onCancel,
  onOpenVerified,
  onOpenProject,
  onSaveVerified,
  onReset,
}: {
  state: SliceRunState;
  onCancel: () => void;
  onOpenVerified: () => void;
  onOpenProject: () => void;
  onSaveVerified: () => void;
  onReset: () => void;
}) {
  const [elapsedS, setElapsedS] = useState(0);

  useEffect(() => {
    if (state.phase !== 'running') return;
    setElapsedS(0);
    const timer = window.setInterval(() => {
      setElapsedS(Math.max(0, Math.round((Date.now() - state.startedAt) / 1000)));
    }, 500);
    return () => clearInterval(timer);
  }, [state]);

  if (state.phase === 'error') {
    return (
      <div className="slice-run" role="alert">
        <div className="slice-run-error">
          <strong>The check stopped.</strong> {state.message}
        </div>
        <div className="slice-run-foot">
          <button type="button" className="btn btn-primary btn-large" onClick={onOpenProject}>
            Open in Orca
          </button>
          <button type="button" className="btn btn-quiet" onClick={onReset}>
            Dismiss
          </button>
        </div>
      </div>
    );
  }

  if (state.phase === 'running') {
    return (
      <div className="slice-run">
        <div className="slice-run-step" data-state="now">
          <U1Activity compact label="Slicing with Snapmaker Orca and checking the file" />
          <span className="mono small" role="timer">{elapsedS} s</span>
        </div>
        <div className="slice-run-foot">
          <button type="button" className="btn btn-quiet" onClick={onCancel}>
            Cancel
          </button>
        </div>
      </div>
    );
  }

  const { result } = state;
  // Only the answer that came back says whether the bed mesh was checked.
  const meshOk = result.bedMeshCheck?.ok;
  const passed = slicePassed(result);
  const shortId = result.receipt?.receiptId ? result.receipt.receiptId.slice(0, 18) : '';

  return (
    <div className="slice-run" role={passed ? 'status' : 'alert'}>
      <ol className="slice-run-list">
        <li className="slice-run-step" data-state="done">
          <span>Sliced in Snapmaker Orca</span>
          <StateIcon tone="pass" size={16} />
        </li>
        <li className="slice-run-step" data-state={passed ? 'done' : 'fail'}>
          <span>
            {passed
              ? meshOk === true
                ? 'File and bed mesh checks passed'
                : 'File checks passed. Bed mesh not checked.'
              : sliceReason(result)}
          </span>
          <StateIcon tone={passed ? 'pass' : 'fail'} size={16} />
        </li>
        {result.patched && (
          <li className="slice-run-step" data-state="done">
            <span>Checked the edited copy</span>
            <StateIcon tone="pass" size={16} />
          </li>
        )}
        {passed && (
          <li className="slice-run-step" data-state="done">
            <span>
              Receipt <code className="mono">{shortId}</code>
            </span>
            {result.receipt?.receiptId && (
              <Copy value={result.receipt.receiptId} label="Copy receipt ID" className="btn btn-quiet" />
            )}
          </li>
        )}
      </ol>
      <div className="slice-run-foot">
        {passed && result.output3mfBase64 ? (
          <>
            <button type="button" className="btn btn-primary btn-large" onClick={onOpenVerified}>
              Open checked file
            </button>
            <button type="button" className="btn btn-quiet" onClick={onSaveVerified}>
              Save checked file
            </button>
          </>
        ) : (
          <button type="button" className="btn btn-primary btn-large" onClick={onOpenProject}>
            Open in Orca
          </button>
        )}
        <button type="button" className="btn btn-quiet" onClick={onReset}>
          Done
        </button>
      </div>
    </div>
  );
}
