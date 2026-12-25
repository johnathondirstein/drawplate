import { useMemo, type PointerEvent } from 'react';
import type { GcodePreviewPayload } from '../../lib/drawplate';
import { hasFlowLimit, layerFlow } from '../../lib/severity';

const SIZE = 48,
  TOP = 2;

/**
 * One bar per layer, and the layer picker of the studio. Click, drag or use the arrow keys. The
 * scale always comes from the original file, so a bar that drops in the fixed copy can be compared
 * with the one it replaces.
 */
export function LayerStrip({
  data,
  original = data,
  layer,
  step,
}: {
  data: GcodePreviewPayload;
  /** The file as it was opened. */
  original?: GcodePreviewPayload;
  layer: number;
  step: (n: number) => void;
}) {
  const peaks = useMemo(() => layerFlow(data), [data]);
  const scale = useMemo(() => Math.max(1.25, ...layerFlow(original).map((l) => l.peak)) * 1.02, [original]);
  const rise = (n: number) => ((SIZE - TOP) * Math.min(n, scale)) / scale;
  const line = SIZE - rise(1);
  const width = 100 / peaks.length;
  const calm = data.meta.report.passed ? 'var(--safe)' : 'var(--bar)';
  const over = peaks[layer - 1]?.over ?? false;
  const limited = hasFlowLimit(data.meta.report);
  const clamp = (n: number) => Math.max(1, Math.min(peaks.length, n));

  function pick(e: PointerEvent<SVGSVGElement>) {
    const rect = e.currentTarget.getBoundingClientRect();
    const next = clamp(Math.floor(((e.clientX - rect.left) * peaks.length) / rect.width) + 1);
    if (next !== layer || e.type === 'pointerdown') step(next);
  }
  return (
    <svg
      className="layer-picker"
      width="100%"
      height={SIZE}
      aria-label="How hard each layer works"
      role="slider"
      tabIndex={0}
      aria-valuemin={1}
      aria-valuemax={peaks.length}
      aria-valuenow={layer}
      aria-valuetext={`Layer ${layer}, ${limited ? `flow ${over ? 'above' : 'within'} limit` : 'no flow limit known'}`}
      onKeyDown={(e) => {
        const shortcuts: Record<string, number> = {
          ArrowUp: layer + 1,
          ArrowRight: layer + 1,
          ArrowDown: layer - 1,
          ArrowLeft: layer - 1,
          PageUp: layer + 10,
          PageDown: layer - 10,
          Home: 1,
          End: peaks.length,
        };
        if (Object.hasOwn(shortcuts, e.key)) {
          e.preventDefault();
          step(clamp(shortcuts[e.key]));
        }
      }}
      onPointerDown={(e) => {
        if (e.button) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        pick(e);
      }}
      onPointerMove={(e) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) pick(e);
      }}
    >
      <rect
        x={width * (layer - 1) + '%'}
        width={width + '%'}
        height={SIZE}
        rx="3"
        fill="var(--thumb)"
      />
      {peaks.map((l, i) => {
        const height = Math.max(3, rise(l.peak));
        return (
          <rect
            key={i}
            className="layer-bar"
            x={width * (i + 0.14) + '%'}
            y={SIZE - height}
            width={width * 0.72 + '%'}
            height={height}
            rx="2"
            fill={l.over ? 'var(--fault)' : calm}
          />
        );
      })}
      {limited && (
        <line
          x2="100%"
          y1={line}
          y2={line}
          stroke="var(--ink)"
          strokeWidth="1.5"
          strokeDasharray="6 4"
        />
      )}
    </svg>
  );
}
