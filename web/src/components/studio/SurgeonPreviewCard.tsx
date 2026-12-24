import { useId, type ReactNode } from 'react';
import {
  cardFacts,
  cardHeadline,
  cardLead,
  HONESTY_NOTE,
  limits,
  moveWords,
  PROOF_WORD,
  proofRows,
} from '../../lib/surgeonCardModel';
import type { TowerMove } from '../../lib/towerSurgeon';
import type { Box } from '../../lib/u1Surgeon';
import './surgeon.css';

/** The plate is drawn 270 mm wide and deep, seen from above with its front at the bottom. */
const PLATE = 270;
const at = (value: number) => Number(value.toFixed(2));
const corners = (points: [number, number][]) => points.map(([x, y]) => `${at(x)},${at(PLATE - y)}`).join(' ');

/** Room around the plate. A tower can stand past its edge, and its outline must not be cut there. */
const MARGIN = 6;
function frame(boxes: (Box | null)[]) {
  const past = boxes.flatMap((b) => (b ? [-b[0], -b[1], b[2] - PLATE, b[3] - PLATE] : []));
  const pad = Math.ceil(Math.max(0, ...past)) + MARGIN;
  return `${-pad} ${-pad} ${PLATE + 2 * pad} ${PLATE + 2 * pad}`;
}

const Area = ({ box, className }: { box: Box; className: string }) => (
  <rect
    className={className}
    x={at(box[0])}
    y={at(PLATE - box[3])}
    width={at(box[2] - box[0])}
    height={at(box[3] - box[1])}
  />
);

/** From the middle of the old place to the middle of the new one. */
function Arrow({ from, to }: { from: Box; to: Box }) {
  const [x0, y0, x1, y1] = [from, to].flatMap((b) => [(b[0] + b[2]) / 2, PLATE - (b[1] + b[3]) / 2]);
  const length = Math.hypot(x1 - x0, y1 - y0);
  // Any shorter and the head is all there is to see.
  if (length < 10) return null;
  const [ux, uy] = [(x1 - x0) / length, (y1 - y0) / length];
  const [bx, by] = [x1 - ux * 7, y1 - uy * 7];
  const head = [[x1, y1], [bx - uy * 4, by + ux * 4], [bx + uy * 4, by - ux * 4]];
  return (
    <g className="surgeon-arrow">
      <line x1={at(x0)} y1={at(y0)} x2={at(bx)} y2={at(by)} />
      <polygon points={head.map((p) => p.map(at).join()).join(' ')} />
    </g>
  );
}

type Mark = 'old' | 'new' | 'now' | 'probed' | 'part' | 'group';

/**
 * A prime tower move, before anyone prints it: where the tower was, where it went, and what was
 * checked. When no move was made it says why, and shows the file as it is.
 */
export function SurgeonPreviewCard({ move, children }: { move: TowerMove; children?: ReactNode }) {
  const id = useId();
  const { repair, proof, parts, loops } = move;
  const { towerBoxBefore: before, towerBoxAfter: after } = repair;
  const moved = repair.status === 'repaired' && !!before && !!after;
  const probed = repair.trigger.adaptiveMesh ? repair.meshBox : null;
  const headline = cardHeadline(repair, proof);
  const rows = proofRows(proof);
  const passed = rows.filter((row) => row.state === 'passed').length;
  const facts = cardFacts(repair, proof);

  const key: [Mark, string][] = [];
  if (before) key.push(moved ? ['old', 'Where the tower was'] : ['now', 'Prime tower']);
  if (moved) key.push(['new', 'Where it is now']);
  if (probed) key.push(['probed', 'Area the U1 probes']);
  if (loops.length) key.push(['part', 'Your model on layer 1']);
  if (parts.length) key.push(['group', parts.length === 1 ? 'Outline of the whole object' : 'Outline of each object']);

  return (
    <div className="surgeon-card">
      <div className="surgeon-answer" role="status">
        <h3 data-tone={headline.tone}>{headline.word}</h3>
        {cardLead(repair, proof).map((text) => <p key={text}>{text}</p>)}
      </div>

      <div className="surgeon-body">
        <figure>
          <svg viewBox={frame([before, after, probed])} role="img" aria-labelledby={id}>
            <title id={id}>
              {`The U1 plate from above. ${
                moved ? `The prime tower moved ${moveWords(repair)}.` : 'The prime tower is where your file puts it.'
              }`}
            </title>
            <rect className="surgeon-bed" width={PLATE} height={PLATE} rx="4" />
            {!!loops.length && (
              <path className="surgeon-part" d={loops.map((loop) => `M${corners(loop)}Z`).join('')} />
            )}
            {parts.map((part, i) => (
              <polygon key={i} className="surgeon-group" points={corners(part.points)} />
            ))}
            {probed && <Area box={probed} className="surgeon-probed" />}
            {before && <Area box={before} className={moved ? 'surgeon-old' : 'surgeon-now'} />}
            {moved && <Area box={after} className="surgeon-new" />}
            {moved && <Arrow from={before} to={after} />}
          </svg>
          <figcaption>
            <span>Front of the plate</span>
            <ul>
              {key.map(([mark, name]) => (
                <li key={mark}>
                  <svg viewBox="0 0 24 16" width="24" height="16" aria-hidden="true">
                    <rect className={'surgeon-' + mark} x="2" y="2" width="20" height="12" />
                  </svg>
                  {name}
                </li>
              ))}
            </ul>
          </figcaption>
        </figure>

        <div className="surgeon-side">
          {!!facts.length && (
            <dl>
              {facts.map(({ name, value }) => (
                <div key={name}>
                  <dt>{name}</dt>
                  <dd>{value}</dd>
                </div>
              ))}
            </dl>
          )}
          {moved && (
            <details open={passed < rows.length || undefined}>
              <summary>
                <h4>
                  {passed} of {rows.length} checks passed
                </h4>
                <span className="page-link">See each check</span>
              </summary>
              <ul className="surgeon-checks">
                {rows.map(({ name, state, detail }) => (
                  <li key={name} data-state={state}>
                    <span>{PROOF_WORD[state]}</span>
                    <p>
                      <strong>{name}</strong>
                      {detail}
                    </p>
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
      </div>

      {moved && (
        <div className="surgeon-limits">
          <p>
            <strong>{HONESTY_NOTE}</strong>
          </p>
          {limits(repair).map((text) => <p key={text}>{text}</p>)}
        </div>
      )}
      {children}
    </div>
  );
}
