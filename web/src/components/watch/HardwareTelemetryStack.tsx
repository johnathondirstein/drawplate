import { useEffect, useRef, useState } from 'react';
import { CAPTURED_U1, COREXY_MICROSTEP_UM, RESUME_SHIFT } from '../../data/u1CapturedHardware';
import { errorBase, errorWords } from '../../lib/healthWords';
import type { SwapSummary } from '../../lib/watch';

/** The parts of GET /api/u1/hardware-health this column reads. */
type Counters = { switchCount: number | null; errorCount: number | null };
type Health = {
  ok: boolean;
  mode: string;
  stale?: boolean;
  /** Only the home server's demo mode sends this. */
  label?: string;
  corexy?: {
    origin: { x: number; y: number } | null;
    homing: {
      ok: boolean;
      dxHomeMm: number;
      dyHomeMm: number;
      radialMm: number;
      limitMm: number;
    } | null;
    driftMm: number | null;
    /** `unavailable` means the motor drivers do not report a position, as on mclib hardware. */
    driftStatus?: 'waiting' | 'measured' | 'unavailable';
  } | null;
  bays?: { head: number; counters?: Counters }[];
};

const POLL_MS = 5000;

/** A failed refresh must not leave the previous reading labelled live. */
function useHealth(connected: boolean) {
  const [health, set] = useState<Health>();
  useEffect(() => {
    if (!connected) return;
    const controller = new AbortController();
    let timer = 0;
    async function poll() {
      try {
        const res = await fetch('/api/u1/hardware-health', {
          cache: 'no-store',
          signal: AbortSignal.any([controller.signal, AbortSignal.timeout(3000)]),
        });
        if (!res.ok) throw new Error('No readings');
        const next: Health = await res.json();
        if (!controller.signal.aborted) set(next?.ok ? next : undefined);
      } catch {
        if (!controller.signal.aborted) set(undefined);
      }
      if (!controller.signal.aborted) timer = window.setTimeout(poll, POLL_MS);
    }
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [connected]);
  return connected ? health : undefined;
}

const mm = (value: number) => value.toFixed(2) + ' mm';

/** A straight line to the value with a square at its end, to one shared scale. */
function Bar({
  label,
  text,
  share,
  tone,
}: {
  label: string;
  text: string;
  /** From 0 to 1. */
  share: number;
  tone?: 'alert' | 'quiet';
}) {
  const at = Math.max(3, Math.min(100, 100 * share)) + '%';
  return (
    <li className="hw-bar" data-tone={tone}>
      <span>{label}</span>
      <strong className="number">{text}</strong>
      <svg width="100%" height="8" aria-hidden="true">
        <line className="hw-rail" x1="0" x2="100%" y1="4" y2="4" />
        <line className="hw-run" x1="0" x2={at} y1="4" y2="4" />
        <svg x={at} overflow="visible">
          <rect className="hw-mark" x="-8" y="0" width="8" height="8" />
        </svg>
      </svg>
    </li>
  );
}

export function HardwareTelemetryStack({
  connected,
  example,
  swaps,
}: {
  connected: boolean;
  example: boolean;
  /** This print's timed head changes, when a real print is being watched. */
  swaps?: SwapSummary | null;
}) {
  const health = useHealth(connected);
  const first = useRef<(number | null)[]>([null, null, null, null]);
  const live = !example && !!health && !health.label && !health.stale && health.mode === 'LIVE';
  if (!live && !example) return null;
  const read = live || health?.label ? health : undefined;
  const heads: readonly { head: number; switches: number | null; errors: number | null }[] = read
    ? [1, 2, 3, 4].map((head) => {
        const counters = read.bays?.find((bay) => bay.head === head)?.counters;
        return {
          head,
          switches: counters?.switchCount ?? null,
          errors: counters?.errorCount ?? null,
        };
      })
    : CAPTURED_U1.heads;
  const origin = read ? (read.corexy?.origin ?? null) : CAPTURED_U1.origin;
  const homing = read ? (read.corexy?.homing ?? null) : CAPTURED_U1.homing;
  const drift = live ? (read?.corexy?.driftMm ?? null) : null;

  // The error counters run for the life of the printer, so only the change since now is this run's.
  const counts = heads.map((h) => h.errors);
  if (live) first.current = errorBase(first.current, counts);
  const errors = errorWords(live, counts, first.current);
  const earlier = heads.filter((h) => !!h.errors);

  const longest = Math.max(CAPTURED_U1.swapMedianS, CAPTURED_U1.swapNominalS);
  const source = live ? 'Live from your U1' : 'Captured from a real U1';

  return (
    <div className="hw-stack">
      <section aria-labelledby="hw-swaps">
        <div className="hw-head">
          <h2 className="label" id="hw-swaps">
            Head changes
          </h2>
          <p className="small muted">{source}</p>
        </div>
        {example ? (
          <ul className="hw-bars">
            <Bar
              label="Slicer estimate"
              text={CAPTURED_U1.swapNominalS.toFixed(1) + ' s'}
              share={CAPTURED_U1.swapNominalS / longest}
              tone="quiet"
            />
            <Bar
              label={`Median of ${CAPTURED_U1.swapsTimed} real changes`}
              text={CAPTURED_U1.swapMedianS.toFixed(1) + ' s'}
              share={CAPTURED_U1.swapMedianS / longest}
            />
          </ul>
        ) : (
          <p className="small">
            {swaps?.medianS != null && swaps.timed > 0
              ? `Median on this print is ${swaps.medianS.toFixed(1)} s across ${swaps.timed} timed ${swaps.timed === 1 ? 'change' : 'changes'}.`
              : 'No head changes timed on this print yet.'}
          </p>
        )}
        <dl className="hw-counts">
          {heads.map((h) => (
            <div key={h.head}>
              <dt>Head {h.head}</dt>
              <dd className="number">{h.switches ?? 'Not sent'}</dd>
            </div>
          ))}
        </dl>
        <p className="small">
          Lifetime changes on each head. {errors}
          {earlier.length > 0 &&
            ' On record: ' +
              earlier.map((h) => `${h.errors} on Head ${h.head}`).join(', ') +
              '.'}
        </p>
      </section>

      <section aria-labelledby="hw-origin">
        <div className="hw-head">
          <h2 className="label" id="hw-origin">
            Motion origin
          </h2>
          <p className="small muted">{source}</p>
        </div>
        <dl className="hw-facts">
          <div>
            <dt>TMC2240 origin lock</dt>
            <dd className="number">
              {origin
                ? `${origin.x.toFixed(1)}, ${origin.y.toFixed(1)} mm`
                : read?.corexy?.driftStatus === 'unavailable'
                  ? 'Not available on this hardware'
                  : 'Not reported'}
            </dd>
          </div>
          {origin && (
            <div>
              <dt>One microstep</dt>
              <dd className="number">{COREXY_MICROSTEP_UM} µm</dd>
            </div>
          )}
          <div>
            <dt>Homing before Layer 1</dt>
            <dd className="number">
              {homing
                ? `${mm(homing.dxHomeMm)} in X, ${homing.ok ? 'OK' : 'past the limit'}`
                : 'Not reported'}
            </dd>
          </div>
        </dl>
        {drift != null && (
          <p className="small" data-fault={drift > RESUME_SHIFT.limitMm || undefined}>
            XY shift on this print is {mm(drift)}. The warning limit is {mm(RESUME_SHIFT.limitMm)}.
          </p>
        )}
        {example && (
          <>
            <p className="hw-caption small">
              <strong>XY shift after a resume</strong>
            </p>
            <ul className="hw-bars">
              <Bar
                label="Normal settle"
                text={mm(RESUME_SHIFT.normalMm)}
                share={RESUME_SHIFT.normalMm / RESUME_SHIFT.detachMm}
              />
              <Bar
                label="Warning limit"
                text={mm(RESUME_SHIFT.limitMm)}
                share={RESUME_SHIFT.limitMm / RESUME_SHIFT.detachMm}
                tone="quiet"
              />
              <Bar label="Run 3 replay" text={mm(RESUME_SHIFT.detachMm)} share={1} tone="alert" />
            </ul>
            <p className="small muted">
              In the recorded run, the CoreXY motors jumped {RESUME_SHIFT.motorCyclesA} cycles on
              belt A and {RESUME_SHIFT.motorCyclesB} on belt B. Drawplate warns you. You control
              the print on your U1.
            </p>
          </>
        )}
      </section>
    </div>
  );
}
