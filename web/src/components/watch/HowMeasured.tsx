import { PRINT_RUNS } from '../../data/measured';
import { CAPTURED_U1, RESUME_SHIFT } from '../../data/u1CapturedHardware';

const [, second] = PRINT_RUNS;

const NOTES = [
  [
    'The demo',
    'A made-up print of a nozzle caddy that uses four heads. The plate is drawn from its G-code and is not a camera picture. The temperatures, the spools and the events are made up too, and nothing here comes from your U1.',
  ],
  [
    'Head change times',
    `The ${CAPTURED_U1.swapsTimed} changes are from one print on one U1. On a second print, ${second.measuredSwaps} changes had a median of ${second.medianSwapSeconds} s, and we do not know why the two differ. Drawplate reads the printer every so often, so each time is only as exact as the gap between two readings. The raw logs are not in the project.`,
  ],
  [
    'The print that shifted',
    `The ${RESUME_SHIFT.detachMm} mm comes from replaying the recorded motor positions, not from a ruler on the part. The motors had jumped ${RESUME_SHIFT.motorCyclesA} cycles on belt A and ${RESUME_SHIFT.motorCyclesB} on belt B. A normal resume settled within ${RESUME_SHIFT.normalMm} mm. The recording is not in the project.`,
  ],
  [
    'What a warning can do',
    'Drawplate only reads your printer. It cannot pause, stop or change a print. Some U1s have motor drivers that do not report a position, and on those it cannot see a shift.',
  ],
  [
    'The real U1',
    'The four spools under “Real U1” and the readings above were captured once, from one printer. They are not live.',
  ],
];

/** Everything the claims on this page rest on, in one place and in full. */
export function HowMeasured({ fileNotes }: { fileNotes: string[] }) {
  const notes = fileNotes.length ? [...NOTES, ['The demo file', fileNotes.join(' ')]] : NOTES;
  return (
    <section className="wrap watch-idea" id="how-measured" aria-labelledby="how-title">
      <h2 id="how-title">How we measured this</h2>
      <details className="watch-fold">
        <summary className="btn btn-raised">Show every number and its limits</summary>
        <dl className="watch-notes">
          {notes.map(([name, text]) => (
            <div key={name}>
              <dt>{name}</dt>
              <dd>{text}</dd>
            </div>
          ))}
        </dl>
      </details>
    </section>
  );
}
