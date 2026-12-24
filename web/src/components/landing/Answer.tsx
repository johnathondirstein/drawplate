import { HERO_DEMO } from '../../data/heroDemo';
import { app } from '../Navigation';
import { VerdictBadge } from '../studio/VerdictBadge';

const { head, filament, layer, flow, limit, fixedFlow, changedLines } = HERO_DEMO;

/** One flow reading against the limit. Both bars share a scale, so the drop is seen before it is read. */
function Flow({ value }: { value: number }) {
  const at = (n: number) => (100 * n) / flow + '%';
  return (
    <div className="answer-flow">
      <strong className="hero-number">
        {value.toFixed(2)} <span>mm³/s</span>
      </strong>
      <svg width="100%" height="32" aria-hidden="true">
        <rect y="10" width="100%" height="12" rx="2" className="answer-track" />
        <rect y="10" width={at(value)} height="12" rx="2" className="answer-bar" />
        <line x1={at(limit)} x2={at(limit)} y1="0" y2="32" className="answer-limit" />
      </svg>
    </div>
  );
}

/** What you get back: the real answer to the demo file, and to the copy Drawplate fixed. */
export function Answer() {
  return (
    <section className="wrap answer" aria-labelledby="answer-title">
      <h2 id="answer-title">See the problem, then get a fixed copy</h2>
      <ol>
        <li data-answer="fail">
          <VerdictBadge state="fail" />
          <Flow value={flow} />
          <h3>
            Head {head} pushes {filament} past its {limit.toFixed(2)} limit on layer {layer}
          </h3>
        </li>
        <li data-answer="fixed">
          <VerdictBadge state="fixed" />
          <Flow value={fixedFlow} />
          <h3>{changedLines} lines slowed. It passes, with a note</h3>
        </li>
      </ol>
      <a className="page-link" href={app + '?sample=tpu-spike'}>
        Open this demo in Studio
      </a>
    </section>
  );
}
