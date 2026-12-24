import type { ReactNode } from 'react';
import type { SplitPlatesPayload } from '../../lib/drawplate';
import type { MyU1Store } from '../../lib/myU1';
import type { Check } from '../CheckMode';
import { Disclosure, Segments, StateIcon, Toggle } from '../Inspector';
import {
  areaText,
  releaseText,
  reviewProject,
  sizeText,
  VIEW,
  type Project,
  type ProjectReview,
} from '../ProjectMode';
import { PROVENANCE } from './demo';
import { HeadRail, SetupNotices } from './HeadRail';
import { conversionReceipt } from './ModelBanner';
import { OrcaProof } from './OrcaProof';
import { plateReady, type PlateSplit } from './plateSplit';
import { canPeel, concernsSupport, ScarReadout } from './ScarReadout';
import { shareCard } from './shareCard';
import { PhotoCardLink } from './ShareCardButton';
import { NextInOrca } from './WhatDrawplateDid';

const UNITS = {
  inch: { scale: 25.4, label: 'Drawn in inches', hint: 'Multiplies size by 25.4 (inches to mm)' },
  meter: { scale: 1000, label: 'Drawn in meters', hint: 'Multiplies size by 1000 (meters to mm)' },
};

/** An .stl carries no unit. A tiny one was often drawn in inches or meters. */
function UnitNotice({ project, unit }: { project: Project; unit?: 'inch' | 'meter' | null }) {
  const { choices, pick, inspect, png, mesh, size } = project;
  const scaled = choices.scale !== 1;
  const guess = scaled ? (choices.scale === UNITS.meter.scale ? 'meter' : 'inch') : unit;
  if (!guess) return null;
  return (
    <div className="notice">
      <StateIcon tone="warn" size={20} />
      <div className="stack tight">
        <p>
          {scaled
            ? 'Scaled up. Check the new size before you save.'
            : guess === 'inch'
              ? 'This model is very small (under 10\u00a0mm). If it was exported in inches, scale it up.'
              : 'This model is very small. If it was exported in meters, scale it up.'}
        </p>
        <Toggle
          label={UNITS[guess].label}
          hint={`${UNITS[guess].hint}. ${scaled ? 'On' : 'Off'}`}
          on={scaled}
          set={(on) => pick({ scale: on ? UNITS[guess].scale : 1 })}
        />
        {size && (
          <p role="status">
            Current size: <strong>{sizeText(size)}</strong>
          </p>
        )}
        {/* In 3D the ruled plate already shows the size. */}
        {scaled && png && !mesh && (
          <div className="actions">
            <button type="button" className="btn btn-quiet" onClick={() => inspect(VIEW.size)}>
              Show real size
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * The part and what holds it up in the saved copy, cut through the middle: a release layer on
 * support, plain support, or nothing at all. It only draws what the file has, so with supports off
 * there is open air under the overhang. Heights are in pixels and widths in percent, so it stays
 * crisp at any size.
 */
function PeelSection({ review }: { review: ProjectReview }) {
  const { release, partMaterial, supportsOff } = review;
  // Where the support body starts: under the release layer, or a hair below the part.
  const top = release ? 80 : 60;
  return (
    <div className="peel" data-open={supportsOff || undefined}>
      <svg width="100%" height="168" aria-hidden="true">
        <defs>
          <pattern id="peel-rows" width="8" height="8" patternUnits="userSpaceOnUse">
            <path d="M0 7.5H8" stroke="#161716" strokeOpacity="0.18" />
          </pattern>
          <pattern id="peel-weave" width="16" height="16" patternUnits="userSpaceOnUse">
            <path d="M0 0L16 16M16 0L0 16" stroke="var(--line-strong)" strokeWidth="1.5" />
          </pattern>
        </defs>
        {/* The two legs of the part stand on the plate, and the overhang spans the space between. */}
        {['#E8DFCE', 'url(#peel-rows)'].map((fill) => (
          <g key={fill} fill={fill}>
            <rect width="100%" height="56" rx="4" />
            <rect y="52" width="6%" height="108" />
            <rect x="94%" y="52" width="6%" height="108" />
          </g>
        ))}
        {/* It touches the part, because the gap above it is zero. */}
        {release && <rect x="8%" y="56" width="84%" height="24" fill="var(--release)" />}
        {!supportsOff && (
          <>
            <rect x="8%" y={top} width="84%" height={160 - top} fill="url(#peel-weave)" />
            <rect
              x="8%"
              y={top}
              width="84%"
              height={160 - top}
              fill="none"
              stroke="var(--line-strong)"
              strokeWidth="1.5"
            />
          </>
        )}
        <rect y="160" width="100%" height="8" rx="2" fill="var(--line-strong)" />
      </svg>
      <ul>
        <li>
          <strong>{partMaterial} part</strong>
        </li>
        {supportsOff ? (
          <li>
            <strong>Open air</strong>
            <span className="muted">Supports are off, so nothing holds the overhang up</span>
          </li>
        ) : (
          <>
            <li>
              <strong>{release ? releaseText(release.material) : 'No release layer'}</strong>
            </li>
            <li>
              <strong>Support structure</strong>
              <span className="muted">generated in Orca</span>
            </li>
          </>
        )}
      </ul>
    </div>
  );
}

/** Support that has to start on the part itself is the one thing to look at again in Orca. */
function ModelLanding({ review: { scarMap, release } }: { review: ProjectReview }) {
  const area = scarMap?.modelAreaCm2 ?? 0;
  if (!release || !(area > 0)) return null;
  return (
    <div className="notice">
      <StateIcon tone="warn" size={20} />
      <p>
        {areaText(area)} of overhang sits above another part of the model. {release.material} release
        layers can misbehave where supports start on printed plastic, so check those spots in Orca's
        preview.
      </p>
    </div>
  );
}

/** What the easy-peel switch did, or why it could not. */
function SupportEffect({ project, review }: { project: Project; review: ProjectReview }) {
  const { choices, stl, busy } = project;
  const { status, release, releaseSupport } = review;
  // The first frame after a switch still holds the previous answer.
  if (busy || !!releaseSupport !== choices.support) return <p>Updating preview...</p>;
  if (release && !choices.support)
    return (
      <p>
        <strong>Already set in this file.</strong> Head {release.head} ({release.material}) prints
        the easy-peel layer where supports touch the part.
      </p>
    );
  if (release)
    return (
      <p>
        <strong>On.</strong> Head {release.head} prints solid {release.material} layers right under the
        part, with a <strong>0&nbsp;mm</strong> top gap.{' '}
        {release.material === 'PVA'
          ? 'PVA dissolves in water.'
          : `${release.material} and ${review.partMaterial} do not bond, so the support is made to separate cleanly.`}
      </p>
    );
  if (choices.support)
    return (
      <p>
        <strong>No release layer.</strong> {releaseSupport?.reason ?? status?.reason} The saved copy
        uses normal supports.
      </p>
    );
  return (
    <p>
      <strong>Off.</strong>{' '}
      {stl
        ? 'The saved copy has supports turned off.'
        : review.supportsOff
          ? 'Supports are off in this file, and the saved copy keeps them off.'
          : "Keeps the file's own support settings, so plain supports touch the part."}
    </p>
  );
}

function SupportReleaseRow({
  project,
  review,
  myU1,
  readout,
}: {
  project: Project;
  review: ProjectReview;
  myU1: MyU1Store;
  /** The measured areas, and the switch that turns easy-peel on and off. */
  readout: ReactNode;
}) {
  const { source } = project;
  const card = shareCard(project, review, myU1.setup.polymers);
  return (
    <section className="idea" aria-labelledby="release-title">
      <div className="idea-head">
        <h2 id="release-title">Easy-peel supports</h2>
        <p>The part and what holds it up in the saved copy, cut through the middle.</p>
      </div>
      <div className="stack">
        {readout}
        <PeelSection review={review} />
        <div role="status">
          <SupportEffect project={project} review={review} />
        </div>
        <ModelLanding review={review} />
        {source?.sample === 'peel-test' && project.choices.support && review.releaseSupport?.applied && (
          <OrcaProof title="A real Snapmaker Orca 2.4.2 slice (0.6 mm test)" />
        )}
        {/* A photo belongs to one model. */}
        {card && <PhotoCardLink key={source?.sample ?? source?.name} card={card} />}
      </div>
    </section>
  );
}

/** The holder uses each filament for what it is good at. These are the ones its file asks for. */
const HOLDER = [
  ['Body', 'Charcoal PLA, stiff and easy to print'],
  ['Side latch rails', 'Blue PETG, because a clip has to flex and PLA can crack'],
  ['Size bar', 'Ivory PLA, with 2 ribs for 0.4 mm nozzles and 3 for 0.6 mm'],
  ['Grip feet', 'TPU, soft enough to hold the bench'],
];

function WhyFour() {
  return (
    <section className="idea" aria-labelledby="why-title">
      <div className="idea-head">
        <h2 id="why-title">Why four filaments</h2>
        <p>What each one does in this holder.</p>
      </div>
      <ul className="looks">
        {HOLDER.map(([part, why]) => (
          <li key={part}>
            <h3>{part}</h3>
            <p>{why}</p>
          </li>
        ))}
      </ul>
    </section>
  );
}

const label = (name: string) => name.trim().toUpperCase().replaceAll('_', '-');

/** What the filament choice did, in one line. */
function loadoutNote({ choices }: Project, { slots, active, receipt }: ProjectReview, loaded: string[]) {
  if (receipt.assumedObjectFilaments)
    return 'Check which filament each part uses in Snapmaker Orca.';
  if (choices.match) {
    const moved = slots.filter((s) => label(s.sourceMaterial) !== label(s.u1Material));
    return moved.length
      ? `${moved
          .map((s) => `Color ${s.sourceSlot} (${s.sourceMaterial}) now prints in ${s.u1Material}`)
          .join(', ')}.`
      : 'Each color keeps the filament listed in the file.';
  }
  // Two PLA heads need two PLA spools, so each spool is only counted once.
  const spare = [...loaded];
  const missing = active.filter(({ material }) => {
    const at = spare.indexOf(material);
    if (at >= 0) spare.splice(at, 1);
    return at < 0;
  });
  return missing.length
    ? `The file needs ${missing.map((m) => m.material).join(' and ')} in addition to the spools in your setup.`
    : 'The filaments in this file match your setup. Check each head before printing.';
}

function triggerDownload(bytes: Uint8Array, filename: string) {
  const url = URL.createObjectURL(new Blob([bytes.slice()], { type: 'application/octet-stream' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Split plates when there are two or more to offer, and the unsolved conflict when there are not. */
export function SplitResult({
  split,
  stem,
  lead,
}: {
  split: SplitPlatesPayload;
  stem: string;
  lead?: boolean;
}) {
  const { report } = split;
  if (report.needsSplit && split.plates.length >= 2)
    return <SplitPlates split={split} stem={stem} lead={lead} />;
  const stuck = report.plates.find((p) => !plateReady(p) || p.bedWindowC?.[0] > p.bedWindowC?.[1]);
  if (!stuck) return null;
  const [floor, limit] = stuck.bedWindowC ?? [];
  return (
    <section className="idea" aria-labelledby="split-title">
      <div className="idea-head">
        <h2 id="split-title">These filaments cannot share a bed temperature</h2>
        <p>Splitting the parts onto more plates cannot solve this one.</p>
      </div>
      <div className="notice" role="alert">
        <StateIcon tone="warn" size={20} />
        <p>
          No single bed temperature suits {stuck.polymersUsed.join(' and ')}
          {floor > limit && ` (at least ${floor} °C is needed and at most ${limit} °C is allowed)`}.
          {' '}Change those filaments or separate their parts before you slice.
        </p>
      </div>
    </section>
  );
}

function readySummary(ready: number, total: number) {
  if (ready === total) return `Download ${total} ready-to-slice U1 plates instead.`;
  if (ready === 0) return `None of the ${total} split plates is ready to slice yet.`;
  return `Only ${ready} of ${total} split plates ${ready === 1 ? 'is' : 'are'} ready to slice.`;
}

/** The split plates, each with its own answer on whether it can be sliced. */
export function SplitPlates({
  split,
  stem,
  lead = true,
}: {
  split: SplitPlatesPayload;
  stem: string;
  /** One of these downloads is the main button. Off while the button at the top still is. */
  lead?: boolean;
}) {
  const { report } = split;
  const ready = report.plates.filter(plateReady).length;
  const firstReady = report.plates.findIndex(plateReady);
  // The engine lists every setting it changed on a plate in one long line, so those fold away.
  const isChange = (warning: string) => /^Plate \d+: split changed /.test(warning);
  const changes = report.warnings?.filter(isChange) ?? [];
  const warnings = report.warnings?.filter((warning) => !isChange(warning)) ?? [];
  return (
    <section className="idea" aria-labelledby="split-title">
      <div className="idea-head">
        <h2 id="split-title">Your model on {report.plates.length} plates</h2>
        <p>
          One bed temperature cannot suit every filament on layer 1. {readySummary(ready, report.plates.length)}{' '}
          {ready > 0 && 'Open each one in Snapmaker Orca and slice it on its own.'}
        </p>
      </div>
      <div className="stack">
        {warnings.map((warning, i) => (
          <div key={i} className="notice">
            <StateIcon tone="warn" size={20} />
            <p>{warning}</p>
          </div>
        ))}
        <ul className="split-plates">
        {report.plates.map((p, idx) => {
          const ok = plateReady(p);
          const slug = p.polymersUsed.join('_').replace(/[^A-Za-z0-9_-]/g, '-') || 'plate';
          // A plate that is not ready never gets a bed temperature in its name.
          const suffix = ok ? `${p.recommendedBedTempC}C` : 'no-shared-bed-temperature';
          const fname = `${stem}_Plate${p.plateIndex}_${slug}_${suffix}.3mf`;
          const [floor, limit] = p.bedWindowC;
          return (
            <li key={p.plateIndex}>
              <p className={'rail-state ' + (ok ? 'safe' : 'warn')}>
                <StateIcon tone={ok ? 'pass' : 'warn'} size={18} />
                {ok ? 'Ready to slice' : 'Not ready to slice'}
              </p>
              <h3>
                Plate {p.plateIndex}, {p.polymersUsed.join(' and ')}
              </h3>
              <p className="muted">
                {p.objectCount} {p.objectCount === 1 ? 'part' : 'parts'}
                {ok && `, ${p.recommendedBedTempC}\u00a0°C bed`}
              </p>
              {!ok && (
                <p className="small muted">
                  No single bed temperature suits this plate
                  {floor > limit && ` (it needs at least ${floor} °C and allows at most ${limit} °C)`}.
                  Change those filaments or separate their parts before you slice it.
                </p>
              )}
              <div className="actions">
                <button
                  type="button"
                  className={
                    !ok ? 'btn btn-quiet' : idx === firstReady && lead ? 'btn btn-primary' : 'btn btn-raised'
                  }
                  onClick={() => triggerDownload(split.plates[idx], fname)}
                >
                  {ok ? `Save Plate ${p.plateIndex}` : `Save Plate ${p.plateIndex} (not ready)`}
                </button>
              </div>
            </li>
          );
        })}
        </ul>
        {changes.length > 0 && (
          <Disclosure label="Show the print settings this changed">
            {changes.map((change) => (
              <p key={change} className="small muted">
                {change}
              </p>
            ))}
          </Disclosure>
        )}
      </div>
    </section>
  );
}

/**
 * The choices that change the saved file and are not on the bench already. The nozzle, the heads and
 * their limits are all in the rail, so they are not repeated here.
 */
export function ModelSetupBento({
  project,
  myU1,
  split,
  lead,
  readable,
  check,
  fromAbove,
  turn,
}: {
  project: Project;
  myU1: MyU1Store;
  split: PlateSplit;
  /** The button at the top already led to the split plates. */
  lead: boolean;
  /** There is a model on the plate. */
  readable: boolean;
  check: Check;
  fromAbove: boolean;
  turn?: () => void;
}) {
  const { stl, choices, pick, busy } = project;
  const review = reviewProject(project);
  const unit = review?.diff.suspectedUnit;
  const readout = readable && <ScarReadout project={project} fromAbove={fromAbove} turn={turn} />;
  const peels = review && !review.receipt.assumedObjectFilaments && canPeel(project, review);
  return (
    <>
      {/* It stays while a size is scaled up, even if that made the model too big, so it can be undone. */}
      {stl && (unit || choices.scale !== 1) && (
        <section className="idea" aria-labelledby="size-title">
          <div className="idea-head">
            <h2 id="size-title">Model size</h2>
          </div>
          <UnitNotice project={project} unit={unit} />
        </section>
      )}
      {split.payload && (
        <SplitResult
          split={split.payload}
          stem={(project.source?.name ?? 'plate').replace(/\.3mf$/i, '')}
          lead={lead}
        />
      )}
      {peels && <SupportReleaseRow project={project} review={review} myU1={myU1} readout={readout} />}
      {readable && <HeadRail mode={stl ? 'project-stl' : 'project-3mf'} project={project} />}
      {!peels && readout && (!review || concernsSupport(review)) && (
        <section className="idea" aria-labelledby="overhang-title">
          <h2 id="overhang-title">Overhang on this model</h2>
          {readout}
        </section>
      )}
      {project.source?.sample === 'nozzle-caddy' && <WhyFour />}
      <section className="idea" aria-labelledby="setup-title">
        <div className="idea-head">
          <h2 id="setup-title">Filaments</h2>
          <p>
            {stl
              ? 'Choose the material for each head in your setup.'
              : 'Use the filaments in your setup or keep the ones in the file.'}
          </p>
        </div>
        <div className="stack">
          <SetupNotices
            myU1={myU1}
            nozzleMm={choices.nozzleMm}
            pickNozzle={(nozzleMm) => pick({ nozzleMm })}
          />
          {!stl && (
            <div className="stack tight">
              <Segments
                label="Which filaments to use"
                items={['My filaments', 'File filaments'] as const}
                value={choices.match ? 'My filaments' : 'File filaments'}
                set={(v) => pick({ match: v === 'My filaments' })}
              />
              {review && (
                <p className="small muted" role="status">
                  {busy ? 'Updating preview...' : loadoutNote(project, review, myU1.setup.polymers)}
                </p>
              )}
            </div>
          )}
          {/* When the file's own filaments are kept, My U1 changes nothing here. */}
          {(stl || choices.match) && (
            <Disclosure label="Edit my setup">
              <HeadRail mode="setup" myU1={myU1} bare />
            </Disclosure>
          )}
        </div>
      </section>
      {/* The steps are for one plate, so they are not shown for a project that needs several. */}
      {readable && !split.found && <NextInOrca project={project} check={check} />}
      {review && <HowSet project={project} review={review} />}
    </>
  );
}

/** Where the numbers come from and what the saved copy was set to, closed until someone wants it. */
function HowSet({ project, review }: { project: Project; review: ProjectReview }) {
  const { source, size } = project;
  const lines = [
    source?.sample && PROVENANCE[source.sample],
    size && `${sizeText(size)}${review.diff.autoCentered ? ', auto-centered' : ''}`,
    ...conversionReceipt(project, review),
  ].filter(Boolean);
  if (!lines.length) return null;
  return (
    <section className="idea" aria-labelledby="measured-title">
      <h2 id="measured-title">How we measured this</h2>
      <details className="studio-more-detail">
        <summary className="btn btn-raised">Show the size and project settings</summary>
        <ul className="note-list">
          {lines.map((text) => <li key={text}>{text}</li>)}
        </ul>
      </details>
    </section>
  );
}
