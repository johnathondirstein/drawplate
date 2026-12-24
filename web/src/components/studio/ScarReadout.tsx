import type { ReactNode } from 'react';
import { problemHead, SCAR_BED, SCAR_MODEL, SCAR_RELEASE, wholeFileProblem } from '../../lib/drawplate';
import { capText, flowSetting, reviewCheck, type Check } from '../CheckMode';
import { Copy, StateIcon, Swatch, Toggle } from '../Inspector';
import {
  areaText,
  releaseText,
  reviewProject,
  type Project,
  type ProjectReview,
} from '../ProjectMode';
import { DEMO_TPU } from './demo';

/**
 * The filaments that let go of each part filament. The engine picks from the same pairs, see
 * pick_release_head in crates/drawplate-3mf/src/project_settings.rs. Change them there first.
 */
const LETS_GO: Record<string, string[]> = {
  PLA: ['PETG', 'PETG-CF', 'PVA'],
  PETG: ['PLA', 'PVA'],
  'PETG-CF': ['PLA', 'PVA'],
  TPU: ['PVA'],
  PEBA: ['PVA'],
  PA: ['PVA'],
};
/** PETG and PETG-CF weld to each other just as each does to itself. */
const family = (material: string) => (material.startsWith('PETG') ? 'PETG' : material);

/** Whether a head that prints no part of the model could print the release layer, or why not. */
function spareHead({ stl, choices, polymers }: Project, review: ProjectReview) {
  const { slots, supports, status, partMaterial } = review;
  const model = slots.filter((s) => !supports.includes(s));
  const used = stl ? [choices.head] : model.map((s) => s.assignedToolhead + 1);
  const parts = stl
    ? [polymers?.[choices.head - 1] ?? partMaterial]
    : model.map((s) => s.u1Material);
  const primary = parts[0] ?? partMaterial;
  const wanted = (LETS_GO[primary] ?? []).filter((material) =>
    parts.every((part) => family(part) !== family(material)),
  );
  const free = [1, 2, 3, 4].filter((head) => !used.includes(head));
  const holds = (head: number) =>
    (stl ? undefined : slots.find((s) => s.assignedToolhead === head - 1)?.u1Material) ??
    polymers?.[head - 1] ??
    // With no loadout sent, unused heads keep the engine's own, see default_u1_toolheads in
    // crates/drawplate-contracts/src/u1_hardware.rs.
    (stl || polymers ? '' : ['PLA', 'PLA', 'TPU', 'PETG'][head - 1]);
  // The engine only calls a head eligible once supports are on, so the spools are read as well.
  const found = !!status?.eligible || free.some((head) => wanted.includes(holds(head)));
  const reason = !free.length
    ? 'Easy-peel needs a spare head. All 4 heads are printing colors.'
    : wanted.length
      ? `Easy-peel needs ${wanted.filter((m) => m !== 'PETG-CF').join(' or ')} on a spare head, to let go of ${primary}.`
      : `Easy-peel does not work for ${[...new Set(parts)].join(' with ')}.`;
  return { found, reason };
}

/** Easy-peel has something to say about this model. */
const concernsSupport = ({ scarMap, status, releaseSupport }: ProjectReview) =>
  (scarMap?.totalAreaCm2 ?? 0) > 0 || !!status || !!releaseSupport;

/** The easy-peel switch can do something for this model, or is already on. */
export const canPeel = (project: Project, review: ProjectReview) =>
  concernsSupport(review) &&
  (!!review.release || project.choices.support || spareHead(project, review).found);

/** An .stl with steep overhang and nothing planned to hold it up. */
export const unsupported = (
  { stl }: Project,
  { release, releaseSupport, scarMap }: ProjectReview,
) => stl && !release && !releaseSupport?.requested && (scarMap?.totalAreaCm2 ?? 0) > 0;

/**
 * Overhang is waiting for support, so turning it on is the main button. While that button is there,
 * the switch under the numbers is not, so there is never a second control for the same thing.
 */
export function supportOffer(project: Project, review: ProjectReview) {
  if (
    !unsupported(project, review) ||
    project.choices.support ||
    review.unsure ||
    !review.diff.fitsU1Bed
  )
    return undefined;
  const peels = spareHead(project, review).found;
  return {
    /** A spare head can print the release layer. Without one these are normal supports. */
    peels,
    label: peels ? 'Turn on easy-peel' : 'Turn on supports',
    act: () => project.pick({ support: true }),
  };
}

/** The release layer in 3D, the same teal as --release in each theme, whatever the spool is. */
export const releaseTint = (slate: boolean) => (slate ? '#2DD4BF' : SCAR_RELEASE);

/** One measured value. The unit stays beside it in the text font, where it is easy to read. */
function Reading({ value, unit, tone }: { value: string; unit: string; tone?: string }) {
  return (
    <strong className={tone ? 'reading ' + tone : 'reading'}>
      {value}
      <span className="reading-unit">{'\u00a0' + unit}</span>
    </strong>
  );
}

function Area({ cm2, color, children }: { cm2: number; color: string; children: ReactNode }) {
  return (
    <li>
      <Reading value={cm2.toFixed(1)} unit="cm²" />{' '}
      <span className="reading-name">
        <Swatch color={color} />
        <span>{children}</span>
      </span>
    </li>
  );
}

/** What the colors on the model mean, in one line under it. */
export function ScarKey({ review: { scarMap, release } }: { review: ProjectReview }) {
  return (
    <ul className="scar-key">
      {(scarMap?.bedAreaCm2 ?? 0) > 0 && (
        <li>
          <Swatch color={release ? 'var(--release)' : SCAR_BED} />
          {release ? `Teal: ${release.material} layer` : 'Red: over the bed'}
        </li>
      )}
      {(scarMap?.modelAreaCm2 ?? 0) > 0 && (
        <li>
          <Swatch color={SCAR_MODEL} />
          Amber: on the part
        </li>
      )}
    </ul>
  );
}

/**
 * The measured overhang, beside the part it is painted on. It reads the engine's own numbers, so it
 * says the same thing when there is no 3D. The easy-peel switch lives here, except while the main
 * button above offers the same thing.
 */
export function ScarReadout({
  project,
  fromAbove,
  turn,
}: {
  project: Project;
  /** The 3D view shows the top of the model, so the painted overhang is out of sight. */
  fromAbove: boolean;
  /** Turns the model over. Left out when there is no 3D to turn. */
  turn?: () => void;
}) {
  const review = reviewProject(project);
  const { choices } = project;
  // While a changed setting is applied, the switch stays in place (and keeps the focus) and claims
  // nothing: it is only on when an answer in hand has a release layer.
  if (!review)
    return project.pending ? (
      <section className="bench-readout" aria-label="Overhang areas" aria-busy="true">
        {null}
        <Toggle
          label="Easy-peel supports"
          hint="Updating the saved copy"
          on={false}
          busy
          set={() => undefined}
        />
      </section>
    ) : null;
  if (!concernsSupport(review)) return null;
  const { scarMap, release, releaseBlocked, releaseSupport, partMaterial } = review;
  const offer = supportOffer(project, review);
  const bed = scarMap?.bedAreaCm2 ?? 0,
    model = scarMap?.modelAreaCm2 ?? 0;
  return (
    <section className="bench-readout" aria-label="Overhang areas">
      {!bed && model > 0 && turn ? (
        // The one thing to look at on this model, so the words themselves take you there.
        <button type="button" className="btn btn-raised scar-jump" onClick={turn}>
          <Swatch color={SCAR_MODEL} />
          <span>
            {areaText(model)} lands on printed plastic
            <span className="muted">
              {fromAbove ? 'Show it from below' : 'Shown in amber. Back to the top view'}
            </span>
          </span>
        </button>
      ) : bed + model > 0 ? (
        <ul className="readings" role="status">
          {bed > 0 && (
            <Area cm2={bed} color={release ? 'var(--release)' : SCAR_BED}>
              {release
                ? releaseText(release.material)
                : 'needs support over the bed'}
            </Area>
          )}
          {model > 0 && (
            <Area cm2={model} color={SCAR_MODEL}>
              {release ? 'on the part, check it in Orca' : 'needs support on the part'}
            </Area>
          )}
        </ul>
      ) : (
        scarMap && (
          <p className="small muted">No overhang on this model is steep enough to need support.</p>
        )
      )}
      {offer?.peels ? (
        <p className="readout-note">
          Easy-peel is off. A spare head holds a filament that generally separates more easily from{' '}
          {partMaterial}, so it can print the support contact layer.
        </p>
      ) : releaseBlocked ? (
        // The switch below is for plain supports. It never reads as easy-peel.
        <Toggle
          label="Normal supports"
          hint="On. Zero-gap release is off"
          on={choices.support}
          set={(support) => project.pick({ support })}
        />
      ) : canPeel(project, review) ? (
        <Toggle
          label={release || spareHead(project, review).found ? 'Easy-peel supports' : 'Supports'}
          hint={
            release
              ? choices.support
                ? `In the part area, Head ${release.head} prints only the support contact layer. Orca also primes it on the tower`
                : 'Already set in this file'
              : 'In the part area, a spare head prints only the support contact layer'
          }
          // As easy-peel, on means the saved copy really has a release layer, not that one was
          // asked for. As plain supports, it is the supports switch.
          on={release || spareHead(project, review).found ? !!release : choices.support}
          disabled={!!release && !choices.support}
          set={(support) => project.pick({ support })}
        />
      ) : (
        <p className="readout-note">{spareHead(project, review).reason}</p>
      )}
      {releaseBlocked && (
        <p className="readout-note release-off" role="alert">
          <StateIcon tone="warn" size={18} />
          <span>
            <strong>Zero-gap release is turned off.</strong>{' '}
            {spareHead(project, review).found
              ? releaseSupport?.reason
              : spareHead(project, review).reason}
          </span>
        </p>
      )}
    </section>
  );
}

/**
 * For a melt jam: how hard the head is pushed, over the most its filament can melt, then the one
 * number that ends it.
 */
export function FlowReadout({ check }: { check: Check }) {
  const { flow, report, markers } = reviewCheck(check);
  const { selected, previewing, source } = check;
  // A file that needs a new export gets that answer alone, not a setting to tune.
  if (wholeFileProblem(markers)) return null;
  if (!flow || !report || !selected) return null;
  const head = problemHead(selected, report);
  const filament = report.headPolymers[head - 1] || 'filament';
  const fixed = previewing && flow.after != null;
  const cap = capText(flow.cap);
  const setting = flowSetting(report, head);
  // The limit belongs to one filament on one nozzle size, so both are named.
  const nozzleMm = report.headNozzleMm[head - 1] ?? check.nozzleMm;
  const demo = source?.sample === 'tpu-spike' && !check.custom;
  return (
    <section className="bench-readout" aria-label="Melt flow">
      <ul className="readings" role="status">
        <li>
          <Reading
            value={(fixed ? flow.after! : flow.before).toFixed(2)}
            unit="mm³/s"
            tone={fixed ? 'safe' : 'fault'}
          />{' '}
          <span className="reading-name">
            {fixed ? `peak on Head\u00a0${head} in the fixed copy` : `peak melt flow on Head\u00a0${head}`}
          </span>
        </li>
        <li>
          <Reading value={cap} unit="mm³/s" />{' '}
          <span className="reading-name">
            {demo
              ? `safe cap for ${DEMO_TPU}`
              : `safe cap for ${filament}` + (nozzleMm ? ` on a ${nozzleMm}\u00a0mm nozzle` : '')}
          </span>
        </li>
      </ul>
      {setting && (
        <div className="orca-set">
          <h2 className="label">
            Set Head&nbsp;{head} {filament} max volumetric speed to{' '}
            <span className="nowrap">{setting} mm³/s</span> in Orca
          </h2>
          {/* On an example this is the main button once the fix is on the plate. */}
          {source?.origin === 'user' && (
            <Copy key={setting} value={setting} label="Copy Orca setting" />
          )}
        </div>
      )}
    </section>
  );
}
