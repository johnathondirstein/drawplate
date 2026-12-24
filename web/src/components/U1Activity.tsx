import { useEffect, useRef } from 'react';
import { DrawplateMark } from './DrawplateMark';
import './u1-activity.css';

/** Most checks are over sooner than this. Until then the still mark does, and takes nothing from the check. */
const MOVE_AFTER_MS = 300;

/** Always show the operation, even during a cold module load or reduced motion. */
export function U1Activity({ label, compact = false }: { label: string; compact?: boolean }) {
  const surface = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = surface.current;
    if (!canvas) return;
    const media = window.matchMedia('(prefers-reduced-motion: reduce)');
    let active = true;
    let stop: (() => void) | undefined;
    let timer = 0;
    function sync() {
      stop?.();
      stop = undefined;
      clearTimeout(timer);
      if (!canvas || media.matches || document.hidden) return;
      timer = window.setTimeout(() => {
        void import('./activityScene').then(({ animateLayers }) => {
          if (active && !media.matches && !document.hidden && !stop)
            stop = animateLayers(canvas, compact);
        }).catch(() => { /* The local mark and live text remain available. */ });
      }, MOVE_AFTER_MS);
    }
    sync();
    media.addEventListener('change', sync);
    document.addEventListener('visibilitychange', sync);
    return () => {
      active = false;
      clearTimeout(timer);
      stop?.();
      media.removeEventListener('change', sync);
      document.removeEventListener('visibilitychange', sync);
    };
  }, [compact]);
  return (
    <span className={'u1-activity' + (compact ? ' is-compact' : '')} role="status" aria-atomic="true">
      <span className="u1-motion" aria-hidden="true">
        <DrawplateMark className="u1-motion-mark" />
        <canvas ref={surface} width={compact ? 120 : 600} height={compact ? 88 : 440} />
      </span>
      <span>{label}</span>
    </span>
  );
}
