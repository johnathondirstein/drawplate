import { useEffect, useRef, useState } from 'react';
import { CAPTURED_U1, COREXY_MICROSTEP_UM, RESUME_SHIFT } from '../../data/u1CapturedHardware';
import { errorBase, errorWords } from '../../lib/healthWords';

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
  moonrakerLatency?: {
    samples: number;
    lastMs: number | null;
    p50Ms: number;
    p95Ms: number;
  } | null;
};

const POLL_MS = 5000;

/** A failed refresh must not leave the previous reading labelled live. */
export function useHealth(connected: boolean) {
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

const isLive = (health?: Health) => !!health && !health.label && !health.stale && health.mode === 'LIVE';

/** A shift past the limit, from a real printer only. It stands right under the headline, never in a fold. */
export function ShiftAlert({ health }: { health?: Health }) {
  const drift = isLive(health) ? health?.corexy?.driftMm : null;
  if (drift == null || drift <= RESUME_SHIFT.limitMm) return null;
  return (
    <p className="shift-alert" role="alert">
      <strong className="fault">The print has shifted {mm(drift)}.</strong> The warning limit is{' '}
      {mm(RESUME_SHIFT.limitMm)}. Cancel it on your U1 screen. Do not resume.
    </p>
  );
}

/** What the printer itself has counted. */
export function HardwareTelemetryStack({ health, example }: { health?: Health; example: boolean }) {
  const first = useRef<(number | null)[]>([null, null, null, null]);
  const live = !example && isLive(health);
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

  return (
    <details className="watch-fold">
        <summary className="btn btn-raised">
          {live ? 'Motor and head counters' : 'Counters from one real U1'}
        </summary>
        <dl className="hw-facts">
          {heads.map((h) => (
            <div key={h.head}>
              <dt>Head {h.head}, lifetime changes</dt>
              <dd className="number">{h.switches ?? 'Not sent'}</dd>
            </div>
          ))}
          <div>
            <dt>Head errors</dt>
            <dd>
              {errors}
              {earlier.length > 0 &&
                ' On record: ' + earlier.map((h) => `${h.errors} on Head ${h.head}`).join(', ') + '.'}
            </dd>
          </div>
          <div>
            <dt>Motor origin (TMC2240)</dt>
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
          {drift != null && (
            <div>
              <dt>Shift on this print</dt>
              <dd className="number">
                {mm(drift)}, limit {mm(RESUME_SHIFT.limitMm)}
              </dd>
            </div>
          )}
          {live && read?.moonrakerLatency && read.moonrakerLatency.samples > 0 && (
            <div>
              <dt>Printer reply time</dt>
              <dd className="number">
                {read.moonrakerLatency.p50Ms} ms typical, {read.moonrakerLatency.p95Ms} ms slow (p95)
              </dd>
            </div>
          )}
        </dl>
      </details>
  );
}
