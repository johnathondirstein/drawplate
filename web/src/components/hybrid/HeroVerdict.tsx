import { HERO_DEMO } from '../../data/heroDemo';
import { app } from '../Navigation';
import { VerdictBadge } from '../studio/VerdictBadge';

const { head, filament, layer, flow, limit, fixedFlow, changedLines } = HERO_DEMO;
const reading = (n: number) => n.toFixed(2);

/** One flow reading against the limit. Both bars share a scale, so the drop is seen before it is read. */
function Flow({ value }: { value: number }) {
  const at = (n: number) => (100 * n) / flow + '%';
  return (
    <div className="hverdict-flow">
      <svg width="100%" height="20" aria-hidden="true">
        <rect y="6" width="100%" height="8" rx="2" className="hverdict-track" />
        <rect y="6" width={at(value)} height="8" rx="2" className="hverdict-bar" />
        <line x1={at(limit)} x2={at(limit)} y1="0" y2="20" className="hverdict-limit" />
      </svg>
      <p>
        <strong>{reading(value)} mm³/s</strong>
        <span>limit {reading(limit)}</span>
      </p>
    </div>
  );
}

/** The answer itself, on the built-in demo file: what is wrong, then the fixed copy with the note Studio gives it. */
export function HeroVerdict() {
  return (
    <section className="hverdict" aria-labelledby="hverdict-title">
      <div className="hverdict-head">
        <h2 id="hverdict-title">Our demo file</h2>
        <a href={app + '?sample=tpu-spike'}>Open it in Studio</a>
      </div>
      <ol>
        <li data-answer="fail">
          <VerdictBadge state="fail" />
          <h3>Head {head} is over its flow limit</h3>
          <p>
            On layer {layer} it pushes {filament} at {Math.round(flow / limit)}× the limit.
          </p>
          <Flow value={flow} />
        </li>
        <li data-answer="fixed">
          <VerdictBadge state="fixed" />
          <h3>The fixed copy passed with notes</h3>
          <p>Before printing, look at the prime tower in Orca’s preview.</p>
          <p>{changedLines} lines slowed in a separate copy. Your own file is unchanged.</p>
          <Flow value={fixedFlow} />
        </li>
        <li data-answer="incomplete">
          <VerdictBadge state="incomplete" />
          <p>What Drawplate cannot check, it never calls a pass.</p>
        </li>
      </ol>
    </section>
  );
}
