import type { ReactNode } from 'react';
import type { Tone } from '../../lib/drawplate';
import { EXAMPLE_NAMES, type Source } from '../../lib/sources';
import { StateIcon } from '../Inspector';
import { app } from '../Navigation';
import type { Note } from '../ProjectMode';
import { PROVENANCE } from './demo';
import { AnswerHead } from './VerdictBadge';
import type { VerdictState } from './verdictState';

/** The print that fails comes first, then one that passes, then the two models. */
const TOUR = ['fit-gauge', 'tpu-spike', 'clean-four-head', 'peel-test', 'nozzle-caddy'] as const;

/** Says once that this is not your file, and moves between the showcases. */
export function ExampleTourBar({ sample }: { sample: Source['sample'] }) {
  return (
    <nav className="tour" aria-label="Examples">
      <span className="tour-name">Examples</span>
      {TOUR.map((id) => (
        <a
          key={id}
          href={app + '?sample=' + id}
          aria-current={id === sample ? 'page' : undefined}
        >
          {EXAMPLE_NAMES[id]}
        </a>
      ))}
      {sample && PROVENANCE[sample] && <span className="tour-source">{PROVENANCE[sample]}</span>}
    </nav>
  );
}

/**
 * The answer, before anything else on the page. Its button comes last, next to the plate. A print
 * gets a `state`. Advice about a model is not a verdict, so it only has a `tone`.
 */
export function VerdictBanner({
  tone,
  state = tone ? undefined : 'checking',
  title,
  children,
  note,
  aside,
  notes = [],
  done = [],
  show,
  plates,
  actions,
}: {
  tone?: Tone;
  /** Leave both out while the answer is on its way. */
  state?: VerdictState;
  title: string;
  /** One sentence on what it means. */
  children?: ReactNode;
  /** The one thing to read before a print that passed. */
  note?: ReactNode;
  /** A quieter line under it. */
  aside?: ReactNode;
  /** Things to read before going on, each with the drawn view that shows it. */
  notes?: Note[];
  /** What was done and checked, one short line each. */
  done?: string[];
  show?: (view: number) => void;
  plates?: ReactNode;
  actions: ReactNode;
}) {
  const calm = state ? ['checking', 'pass', 'notes', 'fixed'].includes(state) : tone === 'pass';
  return (
    <section
      className="bench-answer"
      aria-label="Result"
      aria-busy={state === 'checking'}
      data-state={state}
    >
      <AnswerHead
        state={state}
        icon={tone && <StateIcon tone={tone} size={28} />}
        role={calm ? 'status' : 'alert'}
      >
        <h1>{title}</h1>
        {children && <p>{children}</p>}
        {note && <p className="answer-note">{note}</p>}
        {aside && <p className="small muted">{aside}</p>}
      </AnswerHead>
      {!!notes.length && (
        <ul className="answer-notes">
          {notes.map(({ text, view }) => (
            <li key={text}>
              <span>{text}</span>
              {view !== undefined && show && (
                <button
                  type="button"
                  className="btn btn-quiet"
                  aria-label={`Show picture for ${text}`}
                  onClick={() => show(view)}
                >
                  Show picture
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {plates && <div className="answer-plates">{plates}</div>}
      {actions}
      {!!done.length && (
        <div className="answer-done">
          <strong>Project settings</strong>
          {done.map((text) => <p key={text}>{text}</p>)}
        </div>
      )}
    </section>
  );
}
