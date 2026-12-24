import type { ReactNode } from 'react';
import { BADGES, type VerdictState } from './verdictState';

type Answered = keyof typeof BADGES;

/** One drawing for each answer. The shape alone tells them apart, so it never rests on color. */
const ICONS: Record<Answered, ReactNode> = {
  pass: (
    <>
      <circle cx="12" cy="12" r="10" />
      <path d="m7.2 12.4 3.3 3.3 6.3-7" />
    </>
  ),
  notes: (
    <>
      <path d="M3 3h18v14h-9l-5 4.5V17H3Z" />
      <path d="m8 10 2.8 2.8L16 7.2" />
    </>
  ),
  incomplete: (
    <>
      <path d="M12 2a10 10 0 0 1 10 10" />
      <circle cx="12" cy="12" r="10" strokeDasharray="1 4.23" />
      <path d="M12 7v5l3.5 2" />
    </>
  ),
  fail: (
    <>
      <path d="M7.8 2h8.4L22 7.8v8.4L16.2 22H7.8L2 16.2V7.8Z" />
      <path d="M12 7v6m0 4v.1" />
    </>
  ),
  unreadable: (
    <>
      <path d="M5 2h9l5 5v15H5Z" />
      <path d="m9 11.5 6 6m0-6-6 6" />
    </>
  ),
  fixed: (
    <path d="M14.6 2.4a6 6 0 0 0-5.4 8.1L2.6 17.1a2.3 2.3 0 0 0 0 3.3l1 1a2.3 2.3 0 0 0 3.3 0l6.6-6.6a6 6 0 0 0 7.9-7.4l-3.7 3.7-3.3-.9-.9-3.3 3.7-3.7a6 6 0 0 0-2.6-.8Z" />
  ),
  /* A print head, with a drop of filament under its nozzle. */
  heads: (
    <>
      <path d="M5 2h14v8H5Z" />
      <path d="m7 10 3 6h4l3-6M12 20.5v1" />
    </>
  ),
  /* The frame of the printer, with its plate and one head. */
  printer: (
    <>
      <path d="M3 3h18v18H3Z" />
      <path d="M3 8h18M12 8v4M8 17h8" />
    </>
  ),
};

export function VerdictIcon({ state, size = 24 }: { state: Answered; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {ICONS[state]}
    </svg>
  );
}

/**
 * The answer in one word, with its own drawing. The same badge wherever an answer is shown. A print
 * that is already running needs its own `word`: "Do not print yet" would come too late.
 */
export function VerdictBadge({ state, word = BADGES[state] }: { state: Answered; word?: string }) {
  return (
    <p className="answer-badge">
      <VerdictIcon state={state} />
      {word}
    </p>
  );
}

/**
 * The block an answer stands in, for Studio and Watch alike: the badge, then the words, on the tint of
 * that answer. While a check runs there is no answer, so there is only the clock beside the words.
 */
export function AnswerHead({
  state,
  word,
  icon,
  role,
  children,
}: {
  state?: VerdictState;
  word?: string;
  /** Beside words that are advice and not an answer. */
  icon?: ReactNode;
  role?: 'status' | 'alert';
  children: ReactNode;
}) {
  const answered = state && state !== 'checking' ? state : undefined;
  return (
    <div className="answer-head" data-verdict={answered}>
      {icon}
      {state === 'checking' && (
        <span className="answer-checking">
          <VerdictIcon state="incomplete" size={28} />
        </span>
      )}
      <div className="answer-copy" role={role}>
        {answered && <VerdictBadge state={answered} word={word} />}
        {children}
      </div>
    </div>
  );
}
