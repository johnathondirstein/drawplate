import { safeHex } from '../../lib/drawplate';
import { displayedFeed } from '../../lib/preflight';
import type { BayFeedState, BayStatus, PreflightHeadVerdict, PreflightResult } from '../../lib/watch';
import { Segments, StateIcon } from '../Inspector';
import { VerdictIcon } from '../studio/VerdictBadge';

/** What the bay says on its own, before there is a file to compare it with. */
const FEED_WORDS: Record<BayFeedState, string> = {
  loaded: 'Loaded to the nozzle',
  preloaded: 'Only preloaded',
  moving: 'Loading',
  empty: 'Empty',
  error: 'Feeder error',
  unknown: 'Not reported',
};

/** How far down to the nozzle the filament is, as a share of the way. */
const REACH: Record<BayFeedState, number> = {
  loaded: 1,
  moving: 0.72,
  preloaded: 0.44,
  empty: 0,
  error: 0,
  unknown: 0,
};

/** Under this, pressure advance is ordinary. A soft filament sits well above it. */
const HIGH_PA_S = 0.1;

/** What the printer knows about this head: its nozzle, the spool tag, its pressure advance and its dock. */
function factsOf({ rfid, material, nozzleMm, pressureAdvance: pa, dock }: BayStatus): string[] {
  const facts: string[] = [];
  if (nozzleMm != null) facts.push(`${nozzleMm} mm nozzle`);
  if (rfid?.present && !(rfid.ghostRfid && !material) && rfid.hotendMinC != null && rfid.hotendMaxC != null)
    facts.push(`Spool tag says ${rfid.hotendMinC} to ${rfid.hotendMaxC} °C`);
  if (pa != null)
    facts.push(`Pressure advance ${Number(pa.toFixed(3))} s${pa >= HIGH_PA_S ? ', high, as for soft filament' : ''}`);
  if (dock?.healthy && dock.state === 'ACTIVATE') facts.push('Active');
  if (dock?.healthy && dock.state === 'PARKED') facts.push('Docked');
  return facts;
}

const TOP = 48,
  TIP = 152;

/** A spool, and its filament on the way down to the nozzle. A gap before the nozzle is the whole story. */
function FeedPath({ bay }: { bay?: BayStatus }) {
  const reach = REACH[displayedFeed(bay)];
  const color = safeHex(bay?.colorHex ?? undefined, 'var(--track)');
  const end = TOP + (TIP - TOP) * reach;
  return (
    <svg className="feed" width="112" height="192" viewBox="0 0 112 192" aria-hidden="true">
      <circle cx="44" cy={TOP} r="42" fill={color} stroke="var(--border-strong)" strokeWidth="1.5" />
      <circle cx="44" cy={TOP} r="14" fill="var(--paper)" stroke="var(--border-strong)" strokeWidth="1.5" />
      {reach < 1 && (
        <line x1="84" x2="84" y1={end + 6} y2={TIP} stroke="var(--border-strong)" strokeWidth="2" strokeDasharray="2 6" />
      )}
      {reach > 0 && (
        <>
          <line x1="84" x2="84" y1={TOP} y2={end} stroke="var(--border-strong)" strokeWidth="9" />
          <line x1="84" x2="84" y1={TOP} y2={end} stroke={color} strokeWidth="6" />
        </>
      )}
      <path d="M70 152H98V170L88 186H80L70 170Z" fill="var(--ink)" />
      {reach === 1 && <circle cx="84" cy="188" r="4" fill={color} stroke="var(--border-strong)" />}
    </svg>
  );
}

function Bay({
  head,
  bay,
  verdict,
  confirm,
  stale,
}: {
  head: number;
  bay?: BayStatus;
  verdict?: PreflightHeadVerdict;
  stale?: boolean;
  confirm: (head: number, on: boolean) => void;
}) {
  const named = bay?.material && !/^unknown/i.test(bay.material) ? bay.material : undefined;
  const held = verdict?.tone === 'hold';
  return (
    <li className="bay" data-tone={verdict?.tone}>
      <FeedPath bay={bay} />
      <h3>
        Head {head}
        {!stale && <span>{named ?? 'Filament not named'}</span>}
      </h3>
      <p className="bay-state">
        {held ? (
          <VerdictIcon state="heads" size={20} />
        ) : (
          verdict && verdict.tone !== 'skip' && <StateIcon tone="pass" size={20} />
        )}
        <span>
          {verdict?.headline ?? (stale ? 'Not known right now' : FEED_WORDS[displayedFeed(bay)])}
        </span>
      </p>
      {bay?.dock?.healthy === false && <p className="bay-fault">Dock sensors disagree</p>}
      {verdict?.needsUserConfirm && (
        <label className="bay-confirm">
          <input
            type="checkbox"
            checked={verdict.confirmedByUser}
            onChange={(e) => confirm(head, e.target.checked)}
          />
          <span>
            I looked. Head {head} has {verdict.expectedMaterial ?? 'the right filament'}
            {verdict.expectedNozzleMm != null && ` and a ${verdict.expectedNozzleMm} mm nozzle`}.
          </span>
        </label>
      )}
    </li>
  );
}

const RACK_VIEWS = ['Before loading', 'Loaded', 'Real U1'] as const;
type RackView = (typeof RACK_VIEWS)[number];

/** The four heads as they sit on the U1: two bays on the left, two on the right. */
export function BayRack({
  bays,
  result,
  confirm,
  preview,
  stale,
}: {
  bays: BayStatus[] | undefined;
  /** Missing until there is a file to compare with. */
  result?: PreflightResult;
  confirm: (head: number, on: boolean) => void;
  /** There is no current reading, so nothing an earlier one said is shown as loaded. */
  stale?: boolean;
  /**
   * Only the example has this: what the rack looks like before loading, once Head 2 is loaded for
   * real, and what one real U1 reported.
   */
  preview?: {
    view: RackView;
    setView: (view: RackView) => void;
  };
}) {
  const real = preview?.view === 'Real U1';
  /** The one trouble a look at the spool does not show. */
  const short = result?.heads.some((h) => h.tone === 'hold' && /only preloaded/.test(h.headline));
  return (
    <section className="wrap watch-idea rack" aria-labelledby="rack-title">
      <h2 id="rack-title">
        {preview
          ? 'Is every head loaded for this file?'
          : stale
            ? 'Your four heads: no current reading'
            : 'On your four heads'}
      </h2>
      <ul className="rack-bays">
        {[1, 2, 3, 4].map((head) => (
          <Bay
            key={head}
            head={head}
            bay={stale ? undefined : bays?.find((b) => b.head === head)}
            verdict={result?.heads[head - 1]}
            stale={stale}
            confirm={confirm}
          />
        ))}
      </ul>
      {preview && (
        <div className="rack-bar">
          <Segments label="Demo spools" items={RACK_VIEWS} value={preview.view} set={preview.setView} />
          <p role="status">
            {real ? (
              'One real U1, as it reported itself. Not compared with a file.'
            ) : (
              result && (
                <>
                  <strong>Demo: {result.headline}.</strong>
                  {short && ' A print started now can pause for runout.'}
                </>
              )
            )}
          </p>
        </div>
      )}
    </section>
  );
}

/** The parts of a head that match nearly always, so they are looked up and not shown. */
export function HeadFacts({
  bays,
  demo = false,
  captured = false,
}: {
  bays: BayStatus[] | undefined;
  demo?: boolean;
  captured?: boolean;
}) {
  const facts = (bays ?? []).map((bay) => ({ head: bay.head, words: factsOf(bay) }));
  if (!facts.some((f) => f.words.length)) return null;
  const title = captured
    ? 'Nozzle sizes and spool tags from one real U1'
    : demo
      ? 'Demo nozzle sizes and spool tags'
      : 'Nozzle sizes and spool tags';
  return (
    <details className="watch-fold">
      <summary className="btn btn-raised">{title}</summary>
      <dl className="hw-facts">
        {facts.map(({ head, words }) => (
          <div key={head}>
            <dt>Head {head}</dt>
            <dd>{words.join('. ') || 'Not reported'}</dd>
          </div>
        ))}
      </dl>
    </details>
  );
}
