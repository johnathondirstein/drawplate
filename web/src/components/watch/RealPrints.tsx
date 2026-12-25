import { CAPTURED_U1, RESUME_SHIFT } from '../../data/u1CapturedHardware';
import { base } from '../Navigation';

const { swapNominalS: slicer, swapMedianS: real, swapsTimed: timed } = CAPTURED_U1;

/** Both bars share a scale, so the difference is seen before it is read. */
function Took({ seconds, words, quiet }: { seconds: number; words: string; quiet?: boolean }) {
  return (
    <li>
      <strong className="hero-number">
        {seconds.toFixed(1)} <span>s</span>
      </strong>
      <svg width="100%" height="12" aria-hidden="true">
        <rect width="100%" height="12" rx="2" className="took-track" />
        <rect
          width={(100 * seconds) / Math.max(slicer, real) + '%'}
          height="12"
          rx="2"
          className={quiet ? 'took-guess' : 'took-real'}
        />
      </svg>
      <h3>{words}</h3>
    </li>
  );
}

/** What the slicer counts for a head change, and what it took. */
export function SwapTimes() {
  return (
    <section className="wrap watch-idea" aria-labelledby="times-title">
      <h2 id="times-title">Head changes took longer than the slicer said</h2>
      <ol className="took">
        <Took seconds={slicer} words="The slicer’s guess for one change" quiet />
        <Took seconds={real} words={`The median of ${timed}, timed in one print on a real U1`} />
      </ol>
    </section>
  );
}

/** The print that carried on in the wrong place. */
export function ResumeShift() {
  return (
    <section className="wrap watch-idea shift" aria-labelledby="shift-title">
      <figure>
        <img
          src={base + 'media/fail-layer14-shift.webp'}
          alt="Charcoal parts on the plate. Their upper layers stand to one side of the lower ones."
          width={1200}
          height={1600}
          loading="lazy"
          decoding="async"
        />
      </figure>
      <div>
        <h2 id="shift-title">A head came off, and the print resumed in the wrong place</h2>
        <strong className="hero-number shift-number">
          {RESUME_SHIFT.detachMm} <span>mm to one side</span>
        </strong>
        <p>
          Read from that print’s motor positions. Drawplate warns past {RESUME_SHIFT.limitMm.toFixed(2)} mm. You
          stop the print on your U1.
        </p>
      </div>
    </section>
  );
}
