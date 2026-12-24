import type { ReactNode } from 'react';
import {
  HEAD_COLORS,
  safeHex,
  type GcodePreviewPayload,
  type ViolationMarker,
} from '../../lib/drawplate';
import type { MyU1, MyU1State, MyU1Store } from '../../lib/myU1';
import { detectedSetupDiff } from '../../lib/setupStore';
import { FLOW_CODE, headFlowLimit, headOverFlow } from '../../lib/severity';
import { problemLayer, problemName, wholeFileProblem } from '../../lib/drawplate';
import { capText, reviewCheck, useLoadout, type Check, type Loadout } from '../CheckMode';
import { flowCapFor } from '../EngineRules';
import { HeadField, HeadSwatch, Segments, StateIcon, Swatch } from '../Inspector';
import { releaseText, reviewProject, type Project } from '../ProjectMode';
import { headList } from './verdictState';

const HEADS = [1, 2, 3, 4];
const SIZES = ['0.4 mm', '0.6 mm'] as const;

/** The two nozzles the U1 takes. */
export function NozzleSize({ value, set }: { value: number; set: (mm: 0.4 | 0.6) => void }) {
  return (
    <Segments
      label="Nozzle size"
      items={SIZES}
      value={value === 0.6 ? '0.6 mm' : '0.4 mm'}
      set={(v) => set(v === '0.6 mm' ? 0.6 : 0.4)}
    />
  );
}

/** The gantry seen from the front: four heads, side by side, in the order they sit on the U1. */
function Rail({
  bar,
  justSynced,
  children,
}: {
  bar?: ReactNode;
  justSynced?: boolean;
  children: ReactNode;
}) {
  return (
    <div className="rail">
      <div className="rail-grid" data-titled={!!bar || undefined}>
        {bar && <div className="rail-bar">{bar}</div>}
        <ul className="rail-heads" aria-label="Heads 1 to 4" data-just={justSynced ? '' : undefined}>
          {children}
        </ul>
      </div>
    </div>
  );
}

/** What the four heads beside it are about. */
function RailTitle({ id, title, note }: { id?: string; title: string; note: string }) {
  return (
    <>
      <h2 id={id}>{title}</h2>
      <p className="muted">{note}</p>
    </>
  );
}

function HeadName({ head, color, holds }: { head: number; color?: string; holds?: string }) {
  return (
    <span className="rail-name">
      {color ? <Swatch color={color} /> : <HeadSwatch index={head - 1} />}
      <strong>Head {head}</strong>
      {holds && <span className="muted">{holds}</span>}
    </span>
  );
}

/** The nozzle on this head and how fast its filament can safely melt through it. */
function HeadLimit({ nozzleMm, polymer }: { nozzleMm: number; polymer?: string }) {
  const cap = polymer ? flowCapFor(polymer, nozzleMm) : undefined;
  return (
    <span className="muted number">
      {cap !== undefined ? (
        <>
          {nozzleMm} mm, <span className="nowrap">max {capText(cap)} mm³/s</span>
        </>
      ) : (
        <>{nozzleMm} mm nozzle</>
      )}
    </span>
  );
}

function Waiting() {
  return (
    <Rail bar={<h2>Your four heads</h2>}>
      {HEADS.map((n) => (
        <li key={n}>
          <HeadName head={n} />
          <span className="ghost rail-ghost" />
        </li>
      ))}
    </Rail>
  );
}

const SAVED: Record<MyU1State, string> = {
  stock: 'Stock setup',
  edited: 'Saving',
  saved: 'Saved',
  blocked: 'Not saved in this browser',
  conflict: 'Changed in another tab',
};

/**
 * Changes waiting for your answer: what the printer reports, and what another tab saved. Nothing
 * here has been applied. Pass the nozzle a project is set up for, when it is not the one in My U1.
 */
export function SetupNotices({
  myU1,
  nozzleMm = myU1.setup.nozzleMm,
  pickNozzle,
}: {
  myU1: MyU1Store;
  nozzleMm?: number;
  /** Sets the open project's nozzle too. */
  pickNozzle?: (mm: 0.4 | 0.6) => void;
}) {
  const { conflict, reading, setup, take } = myU1;
  const inUse: MyU1 = { polymers: setup.polymers, nozzleMm: nozzleMm === 0.6 ? 0.6 : 0.4 };
  const detected = detectedSetupDiff(inUse, reading);
  return (
    <>
      {conflict && (
        <div className="notice" role="alert">
          <StateIcon tone="warn" size={20} />
          <div className="stack tight">
            <p>
              Another tab saved a different setup: {conflict.theirs.nozzleMm} mm,{' '}
              {conflict.theirs.polymers.join(', ')}. This tab has not changed.
            </p>
            <div className="actions">
              <button type="button" className="btn btn-quiet" onClick={conflict.useTheirs}>
                Use other setup
              </button>
              <button type="button" className="btn btn-quiet" onClick={conflict.keepMine}>
                Keep this setup
              </button>
            </div>
          </div>
        </div>
      )}
      {detected && (
        <div className="notice" role="status">
          <StateIcon tone="warn" size={20} />
          <div className="stack tight">
            {detected.lines.map((line) => (
              <p key={line}>{line}</p>
            ))}
            {detected.apply && (
              <div className="actions">
                <button
                  type="button"
                  className="btn btn-quiet"
                  onClick={() => {
                    const apply = detected.apply!;
                    take(apply);
                    if (apply.nozzleMm) pickNozzle?.(apply.nozzleMm);
                  }}
                >
                  Use U1 setup
                </button>
              </div>
            )}
          </div>
        </div>
      )}
    </>
  );
}

/** What is loaded on your own printer. Every check and every conversion starts from it. */
function Setup({ myU1, bare }: { myU1: MyU1Store; bare: boolean }) {
  const {
    setup,
    state,
    edit,
    synced,
    justSynced,
    bayColors,
    canResync,
    lastReading,
    pausedReason,
    resync,
    undoResync,
  } = myU1;
  return (
    <Rail
      justSynced={justSynced}
      bar={
        !bare && (
          <>
            <div className="rail-title">
              <h2>What is loaded</h2>
              <span className="chip" role="status">
                {state === 'conflict'
                  ? SAVED.conflict
                  : synced
                    ? 'Live from U1'
                    : lastReading
                      ? 'Last U1 reading'
                      : canResync
                        ? 'Sync paused'
                        : SAVED[state]}
              </span>
            </div>
            <p className="muted">
              {synced
                ? 'Read live from your U1. Edit any head to try another loadout.'
                : lastReading
                  ? 'The U1 is not answering. This is what it last reported, and it stays until you change it.'
                  : pausedReason
                    ? pausedReason
                    : 'Set this once to match your printer.'}
            </p>
            <SetupNotices myU1={myU1} />
            {(canResync || undoResync) && (
              <div className="actions">
                {canResync && (
                  <button type="button" className="btn btn-quiet" onClick={resync}>
                    Follow U1 again
                  </button>
                )}
                {undoResync && (
                  <button type="button" className="btn btn-quiet" onClick={undoResync}>
                    Undo
                  </button>
                )}
              </div>
            )}
            <NozzleSize value={setup.nozzleMm} set={(nozzleMm) => edit({ nozzleMm })} />
          </>
        )
      }
    >
      {setup.polymers.map((polymer, i) => (
        <li key={i}>
          {synced && (
            <svg className="rail-lock" viewBox="0 0 100 3" preserveAspectRatio="none" aria-hidden="true">
              <rect width="100" height="1" y="1" fill="var(--border-strong)" />
              <rect
                className="rail-lock-bar"
                width="100"
                height="3"
                fill={safeHex(bayColors[i] ?? HEAD_COLORS[i])}
              />
            </svg>
          )}
          <HeadField
            head={i + 1}
            value={polymer}
            set={(p) => edit({ polymers: setup.polymers.map((old, n) => (n === i ? p : old)) })}
          />
        </li>
      ))}
    </Rail>
  );
}

/** The nozzle this file is made for. It sits by the heads, because it sets the limit of all four. */
function ProjectNozzle({ project }: { project: Project }) {
  return (
    <>
      <NozzleSize
        value={project.choices.nozzleMm}
        set={(nozzleMm) => project.pick({ nozzleMm })}
      />
      {project.nozzleFromFile && <p className="small muted">Size saved in this file.</p>}
    </>
  );
}

/** Where each color in the file went. */
function Mapped({ project }: { project: Project }) {
  const review = reviewProject(project);
  const bar = (
    <>
      <RailTitle
        title="Where each color prints"
        note="The colors in the file, on the heads of your U1."
      />
      <ProjectNozzle project={project} />
    </>
  );
  // While a setting is applied the nozzle switch stays put, so it keeps the focus.
  if (!review)
    return project.pending ? (
      <Rail bar={bar}>
        {HEADS.map((n) => (
          <li key={n}>
            <HeadName head={n} />
            <span className="ghost rail-ghost" />
          </li>
        ))}
      </Rail>
    ) : (
      <Waiting />
    );
  const { slots, supports, release } = review;
  return (
    <Rail bar={bar}>
      {HEADS.map((n) => {
        const mine = slots.filter((s) => s.assignedToolhead === n - 1);
        const swap = mine.find((s) => s.dockedReloadAtZMm != null);
        const releases = release?.head === n;
        const holds = releases ? release.material : mine[0]?.u1Material;
        return (
          <li key={n} data-idle={(!mine.length && !releases) || undefined}>
            <HeadName
              head={n}
              color={mine[0] ? safeHex(mine[0].u1Hex) : releases ? undefined : 'none'}
              holds={holds ?? project.polymers?.[n - 1]}
            />
            {/* The file may give the release spool a color, but no part of the model prints with it. */}
            {releases || (mine.length && mine.every((s) => supports.includes(s))) ? (
              <span className="muted">Supports only</span>
            ) : mine.length ? (
              mine.map((s) => (
                <span className="rail-map" key={s.sourceSlot}>
                  <Swatch color={safeHex(s.sourceHex)} />
                  <span>Color {s.sourceSlot}</span>
                  {/* One color on a head needs no arrow. Several that share it do. */}
                  {mine.length > 1 && (
                    <>
                      <svg
                        width="20"
                        height="12"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.5"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        role="img"
                        aria-label="goes to"
                      >
                        <path d="M1 6h17M13 1l5 5-5 5" />
                      </svg>
                      <span>Head {n}</span>
                    </>
                  )}
                </span>
              ))
            ) : (
              <span className="muted">Not used by this model</span>
            )}
            {(releases || !!mine.length) && (
              <HeadLimit nozzleMm={project.choices.nozzleMm} polymer={holds} />
            )}
            {swap?.dockedReloadAtZMm != null ? (
              <span className="rail-state warn">
                <StateIcon tone="warn" size={18} />
                Spool swap at {Number(swap.dockedReloadAtZMm.toFixed(2))} mm
              </span>
            ) : releases ? (
              <span className="rail-state safe">
                <StateIcon tone="pass" size={18} />
                <span>{releaseText(release.material)}</span>
              </span>
            ) : (
              <span className="rail-state muted">{mine.length ? 'Ready' : 'Idle'}</span>
            )}
          </li>
        );
      })}
    </Rail>
  );
}

/** An .stl has one color, so the only question is which head prints it. */
function HeadPicker({ project }: { project: Project }) {
  const { choices, pick, polymers } = project;
  const release = reviewProject(project)?.release;
  return (
    <Rail
      bar={
        <>
          <RailTitle
            title="Which head prints it?"
            note="An .stl has one color, so one head prints the whole model."
          />
          <ProjectNozzle project={project} />
        </>
      }
    >
      {HEADS.map((n) => {
        const mine = choices.head === n;
        const releases = !mine && release?.head === n;
        return (
          <li key={n} className="rail-choice">
            <button type="button" aria-pressed={mine} onClick={() => pick({ head: n })}>
              <HeadName head={n} holds={polymers?.[n - 1]} />
              <HeadLimit nozzleMm={choices.nozzleMm} polymer={polymers?.[n - 1]} />
              <span
                className={'rail-state ' + (mine ? 'rail-on' : releases ? 'safe' : 'rail-pick')}
              >
                {(mine || releases) && <StateIcon tone="pass" size={18} />}
                <span>
                  {mine
                    ? 'Prints this model'
                    : releases
                      ? releaseText(release.material)
                      : 'Use this head'}
                </span>
              </span>
            </button>
          </li>
        );
      })}
    </Rail>
  );
}

/** Peak melt flow against what this filament can melt. */
function Gauge({ value, cap, color, over }: { value: number; cap: number; color: string; over: boolean }) {
  const scale = Math.max(value, cap) * 1.04;
  const at = (n: number) => (100 * n) / scale + '%';
  // Near the limit a tenth is too coarse to tell a pass from a fail.
  const digits = value > cap * 0.9 ? 2 : 1;
  return (
    <span className="rail-gauge">
      <svg width="100%" height="12" aria-hidden="true">
        <rect y="3" width="100%" height="6" rx="1" fill="var(--track)" />
        <rect y="3" width={at(value)} height="6" rx="1" fill={over ? 'var(--fault)' : color} />
        <line x1={at(cap)} x2={at(cap)} y1="0" y2="12" stroke="var(--ink)" strokeWidth="2" />
      </svg>
      <span className="rail-numbers">
        <span>
          {value.toFixed(digits)} <span className="rail-unit">mm³/s</span>
        </span>
        <span className="muted">{capText(cap)} max</span>
      </span>
    </span>
  );
}

const SHORT: Record<string, string> = {
  COLD_EXTRUSION: 'Starts cold',
  EXCESSIVE_TEMPERATURE: 'Set too hot',
  TRAVEL_THROUGH_DEPOSITED_PART: 'Possible collision',
  PRIME_TOWER_CROSSES_PART: 'Prime tower overlap',
  PRIME_TOWER_PAST_EDGE: 'Tower past the edge',
  PRIME_TOWER_OUTSIDE_MESH: 'Tower not probed',
  MANY_SMALL_PARTS_NO_BRIM: 'Small parts, no brim',
  RFID_FIRST_LAYER_TEMP_UNDERSHOOT: 'First layer too cool',
  OUT_OF_ENVELOPE: 'Leaves the plate',
};

function Reading({
  n,
  data,
  loadout,
}: {
  n: number;
  data: GcodePreviewPayload;
  /** Set when the file does not say what this head holds. */
  loadout?: Loadout;
}) {
  const { report, markers } = data.meta;
  const { used, peakFlowMm3S: peak, maxTempTargetC: temp } = report.heads[n - 1];
  // A nozzle size Drawplate has no limits for leaves nothing to measure the flow against.
  const unsized = report.advisories.some((a) => a.code === 'UNSUPPORTED_NOZZLE_DIAMETER');
  const cap = headFlowLimit(report, n);
  const holds = report.headPolymers[n - 1];
  if (loadout)
    return (
      <li>
        <HeadField head={n} value={loadout.polymers[n - 1]} set={(p) => loadout.setHead(n, p)} />
        <span className="rail-state warn">
          <StateIcon tone="warn" size={18} />
          Is this what you loaded?
        </span>
      </li>
    );
  const over = used && headOverFlow(report, markers, n);
  const mine = markers.filter((m) => m.head === n);
  const found: ViolationMarker | undefined = over
    ? mine.find((m) => m.code === FLOW_CODE)
    : mine[0];
  const layer = found && problemLayer(found);
  const where = layer ? ` at Layer ${layer}` : '';
  return (
    <li data-idle={(!used && !found) || undefined} data-fault={!!found || over || undefined}>
      {/* The engine's word for a head the file says nothing about. */}
      <HeadName head={n} holds={holds === 'Missing' ? undefined : holds} />
      {!used ? (
        <span className="muted">Not used by this print</span>
      ) : cap > 0 ? (
        <Gauge value={peak} cap={cap} color="var(--safe)" over={over} />
      ) : (
        <span className="muted">No limit known</span>
      )}
      {over ? (
        <span className="rail-state fault">
          <StateIcon tone="fail" size={18} />
          Flow above limit{where}
        </span>
      ) : found ? (
        <span className="rail-state fault">
          <StateIcon tone="fail" size={18} />
          {(SHORT[found.code] ?? problemName(found.code)) + where}
        </span>
      ) : used && cap > 0 ? (
        <span className="rail-state safe">
          <StateIcon tone="pass" size={18} />
          Flow within limit
          {temp > 0 && <span className="muted number">{Math.round(temp)}&nbsp;°C</span>}
        </span>
      ) : used ? (
        <span className="rail-state warn">
          <StateIcon tone="warn" size={18} />
          {unsized ? 'Not checked' : 'Check filament'}
        </span>
      ) : (
        <span className="rail-state muted">Idle</span>
      )}
    </li>
  );
}

/** The check stops short when a file does not name a filament. The question sits on the head. */
function Confirm({
  check,
  data,
  heads,
  myU1,
  lead,
}: {
  check: Check;
  data: GcodePreviewPayload;
  heads: number[];
  myU1: MyU1;
  /** The button above led here, so this form has the main button now. */
  lead: boolean;
}) {
  const { report } = data.meta;
  const loadout = useLoadout(check, report, myU1);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        loadout.submit();
      }}
    >
      <Rail
        bar={
          <>
            <RailTitle
              id="confirm-title"
              title={`What is loaded on ${headList(heads)}?`}
              note="Filled in from My U1. Change anything that is different."
            />
            <div className="actions">
              <NozzleSize value={loadout.nozzleMm} set={loadout.setNozzle} />
              <button
                type="submit"
                className={'btn ' + (lead && report.verdict !== 'FAIL' ? 'btn-primary' : 'btn-raised')}
              >
                Check these filaments
              </button>
            </div>
          </>
        }
      >
        {HEADS.map((n) => (
          <Reading key={n} n={n} data={data} loadout={heads.includes(n) ? loadout : undefined} />
        ))}
      </Rail>
    </form>
  );
}

function Checked({ check, myU1, lead }: { check: Check; myU1: MyU1; lead: boolean }) {
  const { data, previewing } = check;
  if (!data) return <Waiting />;
  const { unconfirmed } = reviewCheck(check);
  // Naming the filaments cannot help a file that is the wrong one, or not all there.
  if (unconfirmed.length && !previewing && !wholeFileProblem(data.meta.markers))
    return (
      <Confirm
        key={data.receipt.receiptId}
        check={check}
        data={data}
        heads={unconfirmed}
        myU1={myU1}
        lead={lead}
      />
    );
  // The limits only hold for the nozzles this file was sliced for.
  const { headNozzleMm, heads } = data.meta.report;
  const sizes = [...new Set(headNozzleMm.filter((mm, i) => mm && heads[i].used))];
  return (
    <Rail
      bar={
        <RailTitle
          title={
            'How hard each head works' +
            (sizes.length ? ` (${sizes.join(' and ')}\u00a0mm nozzles)` : '')
          }
          note="Peak flow in the file compared with each filament’s limit."
        />
      }
    >
      {HEADS.map((n) => (
        <Reading key={n} n={n} data={data} />
      ))}
    </Rail>
  );
}

type RailProps =
  /** `bare` leaves only the four heads, for a card that already has its own title and nozzle. */
  | { mode: 'setup'; myU1: MyU1Store; bare?: boolean }
  | { mode: 'project-3mf' | 'project-stl'; project: Project }
  | { mode: 'check'; check: Check; myU1: MyU1; lead?: boolean };

export function HeadRail(props: RailProps) {
  switch (props.mode) {
    case 'setup':
      return <Setup myU1={props.myU1} bare={!!props.bare} />;
    case 'project-3mf':
      return <Mapped project={props.project} />;
    case 'project-stl':
      return <HeadPicker project={props.project} />;
    case 'check':
      return <Checked check={props.check} myU1={props.myU1} lead={!!props.lead} />;
  }
}

/** The four heads as small colored blocks, for drawings on dark. Charcoal is shown as steel. */
export const DRAWN_HEADS = ['#A3A5A0', ...HEAD_COLORS.slice(1)];
