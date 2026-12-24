import type { ReactNode } from 'react';
import type { ComparisonChartSpec } from '../../data/empiricalProof';

const X_LEFT = 48;
const X_RIGHT = 446;
const Y_TOP = 18;
const Y_BOTTOM = 88;
const BAR_WIDTH = 44;

function scaleY(value: number, yMin: number, yMax: number): number {
  return Number((Y_BOTTOM - ((value - yMin) / (yMax - yMin)) * (Y_BOTTOM - Y_TOP)).toFixed(1));
}

/**
 * Calibrated SVG empirical chart used across all four Overview proof tabs.
 * Pure declarative SVG with semantic CSS classes (strict CSP, zero inline styles).
 */
export function EmpiricalChart({
  chart,
  resVal,
  resSub,
  children,
}: {
  chart: ComparisonChartSpec;
  resVal: string;
  resSub: string;
  /** What the plot adds up to, and what it rests on, inside the same card. */
  children?: ReactNode;
}) {
  const yOf = (v: number) => scaleY(v, chart.yMin, chart.yMax);
  // The names under the plot are page text, so they stay readable however narrow the drawing gets.
  const names =
    chart.mode === 'split-trace'
      ? [chart.left.label, chart.right.label]
      : chart.mode === 'profile'
        ? [chart.xLeft, chart.xRight]
        : chart.pts.map((p) => p.label);

  return (
    <div className="echart-card">
      <div className="echart-head">
        <span className="echart-title">{chart.title}</span>
        <span className="echart-unit">{chart.unit}</span>
      </div>
      <svg
        className="echart-svg"
        viewBox="0 0 460 100"
        role="img"
        aria-label={`${chart.title}: ${resVal} ${resSub}`}
      >
        {chart.ticks.map(([tickVal, tickLabel]) => {
          const yy = yOf(tickVal);
          return (
            <g key={tickLabel}>
              <line className="echart-grid" x1={X_LEFT} y1={yy} x2={X_RIGHT} y2={yy} />
              <text className="echart-tick" x={X_LEFT - 8} y={yy + 4} textAnchor="end">
                {tickLabel}
              </text>
            </g>
          );
        })}

        <line className="echart-axis" x1={X_LEFT} y1={Y_TOP} x2={X_LEFT} y2={Y_BOTTOM} />

        {chart.mode === 'profile' && chart.thresh && (() => {
          const yt = yOf(chart.thresh.val);
          const align = chart.thresh.align ?? 'end';
          const tx = align === 'middle' ? (X_LEFT + X_RIGHT) / 2 : align === 'start' ? X_LEFT + 6 : X_RIGHT;
          const dy = chart.thresh.dy ?? -5;
          return (
            <g>
              <line className="echart-thresh" x1={X_LEFT} y1={yt} x2={X_RIGHT} y2={yt} />
              <text className="echart-thresh-label" x={tx} y={yt + dy} textAnchor={align}>
                {chart.thresh.text}
              </text>
            </g>
          );
        })()}

        {chart.mode === 'split-trace' && (() => {
          const mid = (X_LEFT + X_RIGHT) / 2;
          const halves = [
            { half: chart.left, a: X_LEFT + 10, b: mid - 12 },
            { half: chart.right, a: mid + 12, b: X_RIGHT - 10 },
          ];
          return (
            <g>
              <line className="echart-split" x1={mid} y1={Y_TOP} x2={mid} y2={Y_BOTTOM} />
              {halves.map(({ half, a, b }) => {
                const n = half.pts.length;
                const coords = half.pts.map((v, i) => ({
                  x: Number((a + (i / (n - 1)) * (b - a)).toFixed(1)),
                  y: yOf(v),
                }));
                const ym = yOf(half.mean);
                const points = coords.map((p) => `${p.x},${p.y}`).join(' ');
                return (
                  <g key={half.label}>
                    <line
                      className={half.alert ? 'echart-mean-alert' : 'echart-mean'}
                      x1={a}
                      y1={ym}
                      x2={b}
                      y2={ym}
                    />
                    <polyline
                      className={half.alert ? 'echart-line-alert' : 'echart-line'}
                      points={points}
                    />
                    {coords.map((p, idx) => (
                      <rect
                        key={idx}
                        className={half.alert ? 'echart-dot-alert' : 'echart-dot'}
                        x={p.x - 2.5}
                        y={p.y - 2.5}
                        width={5}
                        height={5}
                      />
                    ))}
                  </g>
                );
              })}
            </g>
          );
        })()}

        {chart.mode === 'profile' && (() => {
          const n = chart.pts.length;
          const coords = chart.pts.map((p, i) => ({
            ...p,
            px: Number((X_LEFT + 12 + (i / (n - 1)) * (X_RIGHT - X_LEFT - 24)).toFixed(1)),
            py: yOf(p.y),
          }));
          const points = coords.map((p) => `${p.px},${p.py}`).join(' ');
          return (
            <g>
              <polyline className="echart-line" points={points} />
              {coords.map((p, idx) => (
                <g key={idx}>
                  <rect
                    className={p.alert ? 'echart-dot-alert' : 'echart-dot'}
                    x={p.px - 3}
                    y={p.py - 3}
                    width={6}
                    height={6}
                  />
                  {p.callout && (
                    <text
                      className="echart-val-alert"
                      x={p.px + (p.dx ?? 0)}
                      y={p.py + (p.dy ?? 16)}
                      textAnchor="middle"
                    >
                      {p.callout}
                    </text>
                  )}
                </g>
              ))}
            </g>
          );
        })()}

        {/* Separate plates or readings. Nothing joins the bars, because a line would imply a trend. */}
        {chart.mode === 'bars-trace' && (() => {
          const slot = (X_RIGHT - X_LEFT) / chart.pts.length;
          return (
            <g>
              {chart.pts.map((p, i) => {
                const px = Number((X_LEFT + slot * (i + 0.5)).toFixed(1));
                const py = yOf(p.val);
                const tall = Y_BOTTOM - py;
                return (
                  <g key={p.label}>
                    <rect
                      className={p.alert ? 'echart-bar-alert' : 'echart-bar'}
                      x={px - BAR_WIDTH / 2}
                      y={py}
                      width={BAR_WIDTH}
                      height={tall}
                    />
                    <rect
                      className={p.alert ? 'echart-dot-alert' : 'echart-dot'}
                      x={px - BAR_WIDTH / 2}
                      y={py}
                      width={BAR_WIDTH}
                      height={Math.max(1, Math.min(3, tall))}
                    />
                    <text
                      className={p.alert ? 'echart-val-alert' : 'echart-val'}
                      x={px}
                      y={py + (p.dy ?? -10)}
                      textAnchor="middle"
                    >
                      {p.text}
                    </text>
                  </g>
                );
              })}
            </g>
          );
        })()}
      </svg>
      <p className="echart-names" data-mode={chart.mode}>
        {names.map((name) => (
          <span key={name}>{name}</span>
        ))}
      </p>
      {children}
    </div>
  );
}
