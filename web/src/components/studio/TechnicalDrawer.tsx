import { useState } from 'react';
import {
  humanizeDetail,
  isPlaced,
  problemLayer,
  problemName,
  problemTodo,
  type GcodePreviewPayload,
  type SafeGcodePatchResult,
  type SafePatchLineDiff,
  type U1GcodeVerifyReport,
  type ViolationMarker,
} from '../../lib/drawplate';
import type { MyU1 } from '../../lib/myU1';
import { advisoryText } from '../../lib/plateChecks';
import { detailsNote, reportFile, type Artifact } from '../../lib/reportFile';
import { placementOverflow } from '../../lib/verdictScope';
import { capText, reviewCheck, useLoadout, type Check } from '../CheckMode';
import { Copy, count, Disclosure, download, HeadField, shortId, StatusPill } from '../Inspector';
import { PROVENANCE } from './demo';
import { NozzleSize } from './HeadRail';

/**
 * Only for a file that needs a decision: it has several kinds of problem, or commands Drawplate
 * can't vouch for. A missing filament is asked for on the head rail, so it is not asked twice.
 */
export function AttentionCard({ check, showPlate }: { check: Check; showPlate: () => void }) {
  const { report, markers, unreadable } = reviewCheck(check);
  if (!report || unreadable) return null;
  // Lost layers also throw the count off. That is one problem, so it is listed once.
  const counts = Object.entries(report.violationCountsByCode).filter(
    ([code]) => code !== 'LAYER_COUNT_MISMATCH' || !report.violationCountsByCode.PROGRAM_TRUNCATED,
  );
  const kinds = counts.length;
  const unknown = report.unknownMacrosSeen;
  if (kinds < 2 && !unknown.length) return null;
  return (
    <section className="idea stack-ideas" aria-label="Before you print">
      {kinds > 1 && (
        <div>
          <h2>{kinds} kinds of problem to fix</h2>
          <ul className="rows">
            {counts.map(([code, times]) => {
              const first = markers.find((m) => m.code === code && isPlaced(m));
              return (
                <li key={code} className={first ? 'head-row' : undefined}>
                  <span>
                    <strong>{problemName(code)}</strong>{' '}
                    {times > 1 && <span className="muted">{count(times, 'time')}</span>}
                    <span className="small muted kind-todo">{problemTodo(code)}</span>
                  </span>
                  {first && (
                    <button
                      type="button"
                      className="btn btn-quiet"
                      aria-label={`Show ${problemName(code)} on plate`}
                      onClick={() => {
                        check.jump(first);
                        showPlate();
                      }}
                    >
                      Show on plate
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      )}
      {!!unknown.length && (
        <div>
          <h2 id="commands-title">{count(unknown.length, 'command')} to look at</h2>
          <p className="lead">
            Drawplate doesn't know what {unknown.length === 1 ? 'this does' : 'these do'}, so it can't
            call the file safe. Print it only if you know where {unknown.length === 1 ? 'it' : 'they'}{' '}
            came from. To finish the check, remove {unknown.length === 1 ? 'it' : 'them'} from the custom
            G-code in Snapmaker Orca and slice again.
          </p>
          <code className="command-list">{unknown.join(', ')}</code>
        </div>
      )}
    </section>
  );
}

/** The fixed copy as a file, in the format the original came in. */
export type FixedCopy = {
  /** What it is saved as: ".gcode.3mf" or ".gcode". */
  ending: string;
  /** It is going back into its archive now. */
  packing: boolean;
  /** The archive could not be packed, so it is offered as plain G-code instead. */
  plainOnly: boolean;
  /** The last name it was saved under. */
  name?: string;
  /** Its name without the ending. */
  stem: string;
  save: () => void;
  /** Only for an archive: the same moves without the .3mf around them. */
  savePlain?: () => void;
};

const feedOf = (line: string) => Number(/\bF(\d+(?:\.\d+)?)/i.exec(line)?.[1]) || undefined;

/** "F5400 to F1680", when every changed line makes the same change of speed. */
function sharedFeed({ changes }: SafeGcodePatchResult) {
  const pairs = changes.map((c) => [feedOf(c.before), feedOf(c.after)]);
  const [from, to] = pairs[0] ?? [];
  if (!from || !to || !pairs.every(([a, b]) => a === from && b === to)) return undefined;
  const perSecond = (feed: number) => Number((feed / 60).toFixed(1));
  return { from: 'F' + from, to: 'F' + to, slow: perSecond(to), fast: perSecond(from) };
}

function ReceiptLine({ passed, name, id }: { passed: boolean; name: string; id: string }) {
  return (
    <li>
      <p>
        <StatusPill tone={passed ? 'pass' : 'fail'}>{passed ? 'PASS' : 'FAIL'}</StatusPill>
        {name}
      </p>
      <code>{id}</code>
      <Copy key={id} value={id} label="Copy receipt ID" className="btn btn-quiet" />
    </li>
  );
}

/** Every line that differs, the receipt of each copy, and the fixed copy to take away. */
export function PatchProof({ check, copy }: { check: Check; copy: FixedCopy }) {
  const { original } = check;
  const { report, repaired, flow } = reviewCheck(check);
  if (!original || !report || !repaired) return null;
  const layer = check.selected?.layer;
  const { changes, afterReceipt } = repaired;
  const outside = placementOverflow(repaired.afterReport);
  const feed = sharedFeed(repaired);
  return (
    <section className="idea" aria-labelledby="patch-title">
      <h2 id="patch-title">What the fixed copy changes</h2>
      <p className="lead">
        {count(changes.length, 'line')} out of {report.totalLines.toLocaleString('en')}.{' '}
        {flow?.after != null &&
          `${layer ? 'Layer\u00a0' + layer : 'The peak'} drops from ${flow.before.toFixed(2)} to ${flow.after.toFixed(2)}\u00a0mm³/s, under the ${capText(flow.cap)} cap.`}
      </p>
      <div className="stack">
        {feed && (
          <p>
            <code className="fault">{feed.from}</code> to <code className="safe">{feed.to}</code>, so
            the head slows from {feed.fast} to {feed.slow} mm/s on{' '}
            {changes.length === 1 ? 'this line' : 'these lines'}.
          </p>
        )}
        <Changes patch={repaired} />
        <p className="muted">The same check ran on both copies, and each has its own SHA-256 receipt.</p>
        <ul className="receipts" aria-label="Receipts">
          <ReceiptLine
            passed={original.receipt.claim.verdict === 'PASS'}
            name="Original"
            id={original.receipt.receiptId}
          />
          <ReceiptLine
            passed={afterReceipt.claim.verdict === 'PASS'}
            name="Fixed copy"
            id={afterReceipt.receiptId}
          />
        </ul>
        {check.plateNumber && (
          <p>Only Plate {check.plateNumber} is fixed. The other plates keep their original G-code.</p>
        )}
        {outside && (
          <p role="alert">
            The first layer still reaches {outside}. Move the model in Snapmaker Orca and slice again before printing.
          </p>
        )}
        <div className="actions">
          <button
            type="button"
            className="btn btn-raised"
            disabled={copy.packing}
            onClick={copy.save}
          >
            {copy.packing ? 'Packing the fixed copy' : 'Save fixed file'}
          </button>
          {copy.savePlain && (
            <button type="button" className="btn btn-quiet" onClick={copy.savePlain}>
              Save plain G-code
            </button>
          )}
        </div>
        {copy.savePlain && !copy.plainOnly && (
          <p className="small muted">Use plain G-code only if you send files without a .3mf archive.</p>
        )}
        {copy.plainOnly && (
          <p>The .gcode.3mf could not be packed again. The plain .gcode has the same fixed moves.</p>
        )}
      </div>
    </section>
  );
}

export type UtilityPanel = 'filaments' | 'findings';

/** The one closed section at the end of a checked print: the receipt, the settings, and what to know about the numbers. */
export function StudioUtility({
  check,
  copy,
  myU1,
  showPlate,
  lead = false,
  open,
  set,
}: {
  check: Check;
  copy: FixedCopy;
  myU1: MyU1;
  /** Brings the plate back into view after a finding is chosen. */
  showPlate: () => void;
  /** The button at the top led to the filaments, so their button is the main one now. */
  lead?: boolean;
  /** The panel that is unfolded. The main button of an unfinished check can open one too. */
  open?: UtilityPanel;
  set: (next?: UtilityPanel) => void;
}) {
  const { original, selected, previewing } = check;
  const { report, repaired, unreadable } = reviewCheck(check);
  const [unfolded, unfold] = useState(false);
  if (!original || !report || unreadable) return null;
  const originalFile: Artifact = {
    role: 'original',
    file: check.source?.name ?? 'print.gcode',
    plate: check.plate,
    customSettings: check.custom || undefined,
    receipt: original.receipt,
    report,
  };
  const fixedFile: Artifact | undefined = repaired && {
    role: 'fixed',
    file: copy.stem + copy.ending,
    plate: copy.ending === '.gcode.3mf' ? check.plate : undefined,
    customSettings: check.custom || undefined,
    receipt: repaired.afterReceipt,
    report: repaired.afterReport,
  };
  // The receipt shown is the one of the copy on the plate.
  const shown = previewing && fixedFile ? fixedFile : originalFile;
  const id = shown.receipt.receiptId;
  const saveReport = (of: Artifact) => {
    const { name, text } = reportFile(of);
    download(new Blob([text], { type: 'application/json' }), name);
  };
  const hasFindings =
    !!original.meta.markers.length || !!report.advisories.length || original.meta.decimated;
  const link = (name: 'filaments' | 'findings', label: string) => (
    <button
      type="button"
      className="btn btn-quiet"
      aria-expanded={open === name}
      onClick={() => set(open === name ? undefined : name)}
    >
      {label}
    </button>
  );
  // The main button of an unfinished check can open the filaments, wherever this was left.
  const shownAll = unfolded || !!open;
  const provenance = check.source?.origin === 'example' && check.source.sample && PROVENANCE[check.source.sample];
  const soft = report.headPolymers.some((p, i) => p === 'TPU' && report.heads[i].used);
  return (
    <section className="idea measured-studio" aria-labelledby="measured-title">
      <h2 id="measured-title">How we measured this</h2>
      <p className="lead">Drawplate read every move in the file. The receipt names the exact file and settings.</p>
      <button
        type="button"
        className="btn btn-raised"
        aria-expanded={shownAll}
        onClick={() => {
          unfold(!shownAll);
          set(undefined);
        }}
      >
        {shownAll ? 'Hide the receipt and settings' : 'Show the receipt and settings'}
      </button>
      {shownAll && (
        <div className="measured-body">
          {provenance && <p>{provenance}</p>}
          <div className="utility-row">
            <span>
              {check.plateNumber && `Plate ${check.plateNumber}. `}
              {fixedFile ? (shown === fixedFile ? 'Fixed copy receipt ' : 'Original receipt ') : 'Receipt '}
              <code title={id}>{shortId(id)}</code>
            </span>
            <Copy key={id} label="Copy receipt ID" value={id} className="btn btn-quiet" />
            {fixedFile ? (
              [originalFile, fixedFile].map((of) => (
                <button
                  key={of.role}
                  type="button"
                  className="btn btn-quiet"
                  onClick={() => saveReport(of)}
                >
                  Save {of.role} report
                </button>
              ))
            ) : (
              <button type="button" className="btn btn-quiet" onClick={() => saveReport(originalFile)}>
                Save report
              </button>
            )}
            {link('filaments', 'Change filaments')}
            {hasFindings && link('findings', 'Show findings')}
          </div>
          {open === 'filaments' && (
            <Override key={id + check.custom} check={check} report={report} myU1={myU1} lead={lead} />
          )}
          {open === 'findings' && hasFindings && (
            <div className="utility-body stack">
              <Findings
                data={original}
                selected={previewing ? undefined : selected}
                choose={(m) => {
                  check.jump(m);
                  showPlate();
                }}
              />
              <Advisories data={original} />
            </div>
          )}
          {soft && (
            <p className="muted">
              Flow caps for TPU: TPU 95A is 4.20 mm³/s on a 0.6&nbsp;mm nozzle and 3.50 on
              0.4&nbsp;mm. TPU 90A and most Generic TPU presets are held to 3.20. High-flow presets such
              as Generic TPU 95A HF have their own higher limits.
            </p>
          )}
        </div>
      )}
    </section>
  );
}

/** How many rows a list shows at most, and how many of the changed lines show before the rest. */
const SHOWN = 20,
  FIRST = 3;

function Findings({
  data,
  selected,
  choose,
}: {
  data: GcodePreviewPayload;
  selected?: ViolationMarker;
  choose: (m: ViolationMarker) => void;
}) {
  const { markers, report } = data.meta;
  if (!markers.length) return null;
  const note = detailsNote(report, Math.min(SHOWN, markers.length));
  return (
    <section className="stack tight">
      <h2 className="label">Findings ({report.totalViolationCount.toLocaleString('en')})</h2>
      <div className="findings">
        {markers.slice(0, SHOWN).map((m, i) => (
          <button
            type="button"
            className="finding"
            key={i}
            aria-pressed={m === selected}
            onClick={() => choose(m)}
          >
            {problemName(m.code)}
            <span className="small muted">
              {[
                problemLayer(m) > 0 && 'Layer ' + m.layer,
                m.head > 0 && 'Head ' + m.head,
                m.line > 0 && 'Line ' + m.line,
              ]
                .filter(Boolean)
                .join(', ') || 'Whole file'}
            </span>
          </button>
        ))}
      </div>
      {note && <p>{note}</p>}
      {selected?.detail && <p>{humanizeDetail(selected.detail)}</p>}
    </section>
  );
}

function Advisories({ data }: { data: GcodePreviewPayload }) {
  const { report, decimated } = data.meta;
  if (!report.advisories.length && !decimated) return null;
  return (
    <section className="stack tight">
      <h2 className="label">Worth a look</h2>
      {report.advisories.map((a, i) => (
        <p key={i}>{a.line > 0 ? `Line ${a.line}. ` : ''}{advisoryText(a.code)}</p>
      ))}
      {decimated && (
        <p>The picture is simplified because this file is large. The check read every move.</p>
      )}
    </section>
  );
}

/** Before and after, line by line. The words carry the meaning, so it reads without color. */
function Changes({ patch: { changes } }: { patch: SafeGcodePatchResult }) {
  const line = (c: SafePatchLineDiff, i: number) => (
    <li key={i}>
      <strong>Line {c.line.toLocaleString('en')}</strong>
      <span className="muted">Before</span>
      <code className="fault">{c.before || 'no line'}</code>
      <span className="muted">After</span>
      <code className="safe">{c.after}</code>
    </li>
  );
  const rest = changes.slice(FIRST, SHOWN);
  return (
    <>
      <ul className="changes" aria-label="Changed lines">
        {changes.slice(0, FIRST).map(line)}
      </ul>
      {!!rest.length && (
        <Disclosure label={`Show ${rest.length} more changed ${rest.length === 1 ? 'line' : 'lines'}`}>
          <ul className="changes">{rest.map(line)}</ul>
          {changes.length > SHOWN && (
            <p>These are the first {SHOWN}. The fixed copy has them all.</p>
          )}
        </Disclosure>
      )}
    </>
  );
}

/** For the rare file that states the wrong nozzle or filament about itself. */
export function Override({
  check,
  report,
  myU1,
  lead = false,
}: {
  check: Check;
  report: U1GcodeVerifyReport;
  myU1: MyU1;
  lead?: boolean;
}) {
  const noNozzle = report.advisories.some((a) => a.code === 'MISSING_NOZZLE');
  const loadout = useLoadout(check, report, myU1);
  return (
    <form
      className="utility-body stack"
      onSubmit={(e) => {
        e.preventDefault();
        loadout.submit();
      }}
    >
      <h2 id="filaments-title" className="label">Nozzle and filaments</h2>
      <p>
        {check.custom
          ? 'You set these yourself.'
          : noNozzle
            ? 'The file leaves out the nozzle size. Choose the one on your U1, then check again.'
          : check.fromArchive
            ? 'Read from your Orca archive. Change them only if they look wrong.'
            : 'Drawplate read these from the file. Change them only if they look wrong.'}
      </p>
      {loadout.polymers.map((polymer, i) => (
        <HeadField
          key={i}
          head={i + 1}
          value={polymer}
          set={(p) => loadout.setHead(i + 1, p)}
        />
      ))}
      <NozzleSize value={loadout.nozzleMm} set={loadout.setNozzle} />
      <div className="actions">
        <button type="submit" className={'btn ' + (lead ? 'btn-primary' : 'btn-raised')}>
          Check again
        </button>
        {check.custom && (
          <button type="button" className="btn" onClick={() => check.configure()}>
            Use file settings
          </button>
        )}
      </div>
    </form>
  );
}
