import type { ReactNode } from 'react';
import type { Tone } from '../../lib/drawplate';
import { StateIcon } from '../Inspector';
import type { Note } from '../ProjectMode';
import { AnswerHead } from './VerdictBadge';
import type { VerdictState } from './verdictState';

/** Advice about a model is no verdict, so it has words of its own. */
const ADVICE: Record<Tone, string> = { pass: 'Ready for Orca', warn: 'Read this first', fail: 'Not ready yet' };

/**
 * The answer, before anything else on the page. Its button comes last. A print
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
  show?: (view: number) => void;
  plates?: ReactNode;
  actions: ReactNode;
}) {
  const calm = state ? ['checking', 'pass', 'notes', 'fixed'].includes(state) : tone === 'pass';
  return (
    <section
      className="studio-answer"
      aria-label="Result"
      aria-busy={state === 'checking'}
      data-state={state}
    >
      <AnswerHead
        state={state}
        icon={
          tone && (
            <p className="answer-badge">
              <StateIcon tone={tone} size={24} />
              {ADVICE[tone]}
            </p>
          )
        }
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
      {actions}
      {plates && <div className="answer-plates">{plates}</div>}
    </section>
  );
}
