import type { ReactNode } from 'react';
import type { SwapSummary } from '../../lib/watch';

/** Everything on the line sits at a share of the print, from 0 to 100. */
export type SwapMark = { at: number; head: number; text: string };
export type PauseSpan = { from: number; to: number; text: string };
/** A moment you can go to: a step of the example, or a saved picture. */
export type Stop = { at: number; words: string };

const seconds = (s: number) => s.toFixed(1) + ' s';

/** The stopwatch in one sentence. A head change nobody timed is never given a time. */
export function swapWords(swaps: SwapSummary | null | undefined, example: boolean): string {
  if (swaps?.medianS != null) {
    const range =
      swaps.minS != null && swaps.maxS != null
        ? `, from ${seconds(swaps.minS)} to ${seconds(swaps.maxS)}`
        : '';
    const last = swaps.last?.activeToActiveS;
    return (
      `A head change takes ${seconds(swaps.medianS)}${range}. Timed ${swaps.timed} of ${swaps.count}.` +
      (last != null ? ` The last one took ${seconds(last)}.` : '')
    );
  }
  if (example)
    return 'On a real print, this line shows head changes and times the ones recorded without gaps.';
  return swaps?.count ? `${swaps.count} head changes so far, none timed yet.` : 'No head changes yet.';
}

export function Timeline({
  position,
  marks,
  pauses,
  stops,
  index,
  pick,
  ends,
  play,
  summary,
  children,
}: {
  position: number;
  marks: SwapMark[];
  pauses: PauseSpan[];
  stops: Stop[];
  index: number;
  pick: (index: number) => void;
  /** What the two ends of the line stand for. */
  ends: [string, string];
  play?: ReactNode;
  summary: string;
  /** What happened at this moment. */
  children?: ReactNode;
}) {
  const percent = (at: number) => Math.max(0, Math.min(100, at)) + '%';
  const nearest = (at: number) =>
    stops.reduce(
      (best, stop, i) => (Math.abs(stop.at - at) < Math.abs(stops[best].at - at) ? i : best),
      0,
    );
  const said = [...marks.map((m) => m.text), ...pauses.map((p) => p.text)].join('. ');
  return (
    <div className="timeline">
      {play}
      <div className="timeline-line">
        <svg
          className="timeline-track"
          width="100%"
          height="36"
          role="img"
          aria-label={said || 'No head changes or pauses yet'}
        >
          <defs>
            <pattern id="timeline-hatch" width="6" height="6" patternUnits="userSpaceOnUse">
              <path d="M-1 7 7 -1M-1 1 1 -1M5 7 7 5" stroke="var(--warn)" strokeWidth="1.5" />
            </pattern>
          </defs>
          <line x1="0" x2="100%" y1="18" y2="18" stroke="var(--line-strong)" />
          <line x1="0" x2={percent(position)} y1="18" y2="18" stroke="var(--ink)" strokeWidth="2" />
          {pauses.map((p, i) => (
            <rect
              key={i}
              x={percent(p.from)}
              y="10"
              width={percent(Math.max(1.2, p.to - p.from))}
              height="16"
              fill="url(#timeline-hatch)"
            >
              <title>{p.text}</title>
            </rect>
          ))}
          {marks.map((m, i) => (
            <line
              key={i}
              className={'timeline-mark temp-line-' + m.head}
              x1={percent(m.at)}
              x2={percent(m.at)}
              y1="6"
              y2="30"
              strokeWidth="3"
            >
              <title>{m.text}</title>
            </line>
          ))}
          {stops.length < 2 && <circle cx={percent(position)} cy="18" r="6" fill="var(--ink)" />}
        </svg>
        {stops.length > 1 && (
          <input
            type="range"
            min="0"
            max="100"
            step="any"
            value={stops[index]?.at ?? position}
            aria-label="Moment in the print"
            aria-valuetext={stops[index]?.words}
            onChange={(e) => pick(nearest(Number(e.target.value)))}
            onKeyDown={(e) => {
              const last = stops.length - 1;
              const keys: Record<string, number | undefined> = {
                ArrowLeft: index - 1,
                ArrowDown: index - 1,
                ArrowRight: index + 1,
                ArrowUp: index + 1,
                Home: 0,
                End: last,
              };
              const to = keys[e.key];
              if (to === undefined) return;
              e.preventDefault();
              pick(Math.max(0, Math.min(last, to)));
            }}
          />
        )}
      </div>
      <p className="timeline-ends small muted number" aria-hidden="true">
        <span>{ends[0]}</span>
        <span>{ends[1]}</span>
      </p>
      <div className="timeline-notes small">
        {children}
        <p className="muted number">{summary}</p>
      </div>
    </div>
  );
}
