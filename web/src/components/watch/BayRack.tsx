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

/** How far along the feed path the filament is. */
const REACH: Record<BayFeedState, string | undefined> = {
  loaded: '100%',
  moving: '72%',
  preloaded: '44%',
  empty: undefined,
  error: undefined,
  unknown: undefined,
};

/** Under this, pressure advance is ordinary. A soft filament sits well above it. */
const HIGH_PA_S = 0.1;

/** What the printer knows about this head: the spool tag, its pressure advance and its dock. */
function BayFacts({ bay }: { bay: BayStatus }) {
  const { rfid, pressureAdvance: pa, dock } = bay;
  const tag =
    rfid?.present && !(rfid.ghostRfid && !bay.material) && rfid.hotendMinC != null && rfid.hotendMaxC != null
      ? `${rfid.hotendMinC} to ${rfid.hotendMaxC} °C`
      : null;
  const docked =
    dock?.healthy === false
      ? 'Dock sensors disagree'
      : dock?.healthy && dock.state === 'ACTIVATE'
        ? 'Active'
        : dock?.healthy && dock.state === 'PARKED'
          ? 'Docked'
          : null;
  if (!tag && pa == null && !docked) return null;
  return (
    <ul className="bay-facts number">
      {tag && <li>Tag {tag}</li>}
      {pa != null && (
        <li className="bay-pa" data-high={pa >= HIGH_PA_S || undefined}>
          PA {Number(pa.toFixed(3))} s
        </li>
      )}
      {docked && <li data-fault={dock?.healthy === false || undefined}>{docked}</li>}
    </ul>
  );
}

/** The way from the spool to the nozzle. A gap before the nozzle is the whole story. */
function FeedPath({ bay }: { bay?: BayStatus }) {
  const reach = REACH[displayedFeed(bay)];
  const color = safeHex(bay?.colorHex ?? undefined, 'var(--track)');
  return (
    <svg className="feed" width="100%" height="28" aria-hidden="true">
      <line x1="12" x2="100%" y1="14" y2="14" stroke="var(--line-strong)" strokeDasharray="2 4" />
      {reach && (
        <>
          <line x1="12" x2={reach} y1="14" y2="14" stroke="var(--line-strong)" strokeWidth="6" />
          <line x1="12" x2={reach} y1="14" y2="14" stroke={color} strokeWidth="4" />
        </>
      )}
      <circle cx="12" cy="14" r="10" fill={color} stroke="var(--line-strong)" />
      <circle cx="12" cy="14" r="3" fill="var(--paper)" stroke="var(--line-strong)" />
      <svg x="100%" y="4" overflow="visible">
        <path d="M-16 0H0V10L-5 20H-11L-16 10Z" fill="var(--ink)" />
      </svg>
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
      <p className="bay-name">
        <strong>Head {head}</strong>
        {!stale && <span>{named ?? 'Filament not named'}</span>}
        {bay?.nozzleMm != null && <span className="muted number">{bay.nozzleMm} mm nozzle</span>}
      </p>
      <p className={'bay-state' + (verdict?.tone === 'skip' ? ' muted' : '')}>
        {held ? (
          <span className="bay-hold">
            <VerdictIcon state="heads" size={18} />
          </span>
        ) : (
          verdict && verdict.tone !== 'skip' && <StateIcon tone="pass" size={18} />
        )}
        <span>
          {verdict?.headline ?? (stale ? 'Not known right now' : FEED_WORDS[displayedFeed(bay)])}
        </span>
      </p>
      {bay && <BayFacts bay={bay} />}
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
  const side = (label: string, heads: number[]) => (
    <ul className="rack-side" aria-label={label}>
      {heads.map((head) => (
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
  );
  return (
    <section className="rack" aria-labelledby="rack-title">
      <div className="rack-head">
        <h2 className="label" id="rack-title">
          {preview?.view === 'Real U1'
            ? 'On a real U1, as captured'
            : stale
              ? 'Your four heads: no current reading'
              : 'On your four heads'}
        </h2>
        {preview && (
          <div className="rack-views">
            <Segments
              label="Demo rack view"
              visibleLabel="Rack:"
              items={RACK_VIEWS}
              value={preview.view}
              set={preview.setView}
            />
          </div>
        )}
      </div>
      <div className="rack-bays">
        {side('Left bays', [1, 2])}
        {side('Right bays', [3, 4])}
      </div>
    </section>
  );
}
