import type { ReactNode } from 'react';
import type { Tone, U1GcodeVerifyReport } from '../../lib/drawplate';
import { plateOutcome } from '../../lib/plateChecks';
import { reviewCheck, type Check } from '../CheckMode';
import { StateIcon } from '../Inspector';
import { reviewProject, type Project, type ProjectReview } from '../ProjectMode';
import { unsupported } from './ScarReadout';

/** From the saved project to a slice, in three steps. */
export function ModelSteps({
  project: { choices },
  review,
  saved = false,
}: {
  project: Project;
  review: ProjectReview;
  /** The file is already in Downloads. */
  saved?: boolean;
}) {
  const { active, release } = review;
  return (
    <ol className="steps">
      <li>
        <span>
          {saved ? 'Open it' : 'Save the U1 .3mf with the button above, then open it'} in{' '}
          <strong>Snapmaker Orca</strong>.
        </span>
      </li>
      <li>
        <span>
          Confirm your <strong>{choices.nozzleMm} mm</strong> nozzle and load{' '}
          {active.map(({ head, material }, i) => (
            <span key={head}>
              {i > 0 && (i === active.length - 1 ? ' and ' : ', ')}
              <strong className="nowrap">
                {material} on Head {head}
              </strong>
              {release?.head === head && ' for the release layer'}
            </span>
          ))}
          .
        </span>
      </li>
      <li>
        <span>
          Click <strong>Slice Plate</strong>. To check it before you print, export the{' '}
          <code className="nowrap">.gcode.3mf</code> and drop it back here.
        </span>
      </li>
    </ol>
  );
}

/** From a checked file to a print, in three steps. */
function PrintSteps({ report, custom }: { report: U1GcodeVerifyReport; custom: boolean }) {
  const used = report.heads.flatMap((head, i) =>
    head.used ? [`${report.headPolymers[i]} on Head\u00a0${i + 1}`] : [],
  );
  return (
    <ol className="steps">
      <li>
        <span>
          {custom && 'This file passed with the settings you chose, not with its own. '}
          This check covers the file you opened, not your Snapmaker Orca project. If you change
          anything, check the new file again.
        </span>
      </li>
      <li>
        <span>Clean the plate and confirm the spools: {used.join(', ')}.</span>
      </li>
      <li>
        <span>
          Print this exact file: copy it to a USB drive and start it from your U1 touchscreen, or
          upload it in Snapmaker Orca's <strong>Device</strong> tab &gt; <strong>Jobs</strong>. Do not
          slice it again.
        </span>
      </li>
    </ol>
  );
}

/** What the sliced moves show about the release filament. */
function releaseProof(report: U1GcodeVerifyReport): [tone: Tone, text: string][] {
  const feature = report.featureExtrusion;
  const proof = feature?.supportInterfaceProof;
  if (!feature || !proof) return [];
  const printed = (head: number) => feature.heads.find((h) => h.head === head);
  // A head kept off the model can still print supports, the tower and other paths.
  // No green check for a file that did not pass: its moves may never print as written.
  const clean = report.verdict === 'PASS' ? proof.isolatedReleaseHeads : [];
  const rows: [Tone, string][] = clean.map((head) => {
    const h = printed(head);
    const also = [
      h?.supportBodyMm3 && 'support body',
      h?.primeTowerMm3 && 'prime tower',
      h?.otherMm3 && 'other',
    ].filter(Boolean);
    const list = also.length > 1 ? `${also.slice(0, -1).join(', ')} and ${also.at(-1)}` : also[0];
    return [
      'pass',
      `Head\u00a0${head} printed support contact layers and no part of your model.` +
        (list ? ` It also printed ${list} paths.` : ''),
    ];
  });
  if (report.heads.filter((h) => h.used).length > 1)
    for (const head of proof.contaminatedReleaseHeads) {
      const what = printed(head)?.modelMm3 ? 'part of the model' : 'paths that may be part of the model';
      rows.push([
        'warn',
        `Head\u00a0${head} printed both support contact layers and ${what}, so it was not kept for release only.`,
      ]);
    }
  // Printing contact layers somewhere is not the same as reaching under a bridge.
  if (rows.length && report.verdict === 'PASS' && feature.supportLayers && !feature.supportLayers.underBridge)
    rows.push(['warn', 'No support contact layer was matched under a bridge in this file.']);
  return rows;
}

/** The shape of the three steps that are coming. */
function Waiting() {
  return (
    <div className="idea stack" aria-hidden="true">
      <div className="ghost ghost-title" />
      <div className="ghost ghost-line" />
      <div className="ghost ghost-short" />
    </div>
  );
}

/**
 * What to do next, after the answer and the heads. It is only there when the file is ready for that step. A
 * print with a problem gets its steps from OrcaFixSheet instead.
 */
export function NextInOrca({
  project,
  check,
  checkLoaded,
}: {
  project?: Project;
  check: Check;
  /** Takes the file to Watch, to compare it with the spools on the printer. */
  checkLoaded?: () => void;
}) {
  let steps: ReactNode,
    notes: [tone: Tone, text: string][] = [],
    releaseNotes = true;
  if (project) {
    const review = reviewProject(project);
    if (!review) return <Waiting />;
    // Once it is saved, the same steps are in the message about the saved file.
    if (review.problems.length || review.unsure || unsupported(project, review) || project.exported)
      return null;
    steps = <ModelSteps project={project} review={review} />;
  } else {
    const { report, unreadable } = reviewCheck(check);
    if (unreadable) return null;
    if (!report) return <Waiting />;
    const outcome = plateOutcome(report, check.custom, check.declared?.report);
    // Settings chosen by hand do not change the file. If it fails with its own, or nobody could tell,
    // then it is not a file to print, whatever passed here.
    const byHandOnly =
      check.custom && report.verdict === 'PASS' && (outcome === 'failed' || check.missingComparison);
    if (byHandOnly) {
      releaseNotes = false;
      notes = [
        [
          'warn',
          'It only passed with the settings you chose. Set them in Snapmaker Orca, slice again and check the new file.',
        ],
      ];
    } else {
      if (['passed', 'notes', 'custom'].includes(outcome))
        steps = <PrintSteps report={report} custom={check.custom} />;
      notes = releaseProof(report);
    }
  }
  if (!steps && !notes.length) return null;
  return (
    <section className="idea" aria-labelledby="next-title">
      <h2 id="next-title">
        {!steps && releaseNotes ? 'Release layer' : project || !steps ? 'Next in Snapmaker Orca' : 'Print this file'}
      </h2>
      {steps}
      {notes.map(([tone, text]) => (
        <p key={text} className="notice">
          <StateIcon tone={tone} size={20} />
          {text}
        </p>
      ))}
      {steps && !project && checkLoaded && (
        <button type="button" className="page-link" onClick={checkLoaded}>
          Check loaded spools
        </button>
      )}
    </section>
  );
}
