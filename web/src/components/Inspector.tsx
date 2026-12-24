import { useEffect, useRef, useState, type ReactNode } from 'react';
import {
  HEAD_COLORS,
  POLYMERS,
  type Tone,
} from '../lib/basics';

/** Shape and color both carry the meaning, so it still reads without color vision. */
export function StateIcon({ tone, size = 24 }: { tone: Tone; size?: number }) {
  return (
    <svg
      className={'state-icon ' + (tone === 'pass' ? 'safe' : tone === 'warn' ? 'warn' : 'fault')}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      stroke="currentColor"
      fill="none"
      aria-hidden="true"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {tone === 'pass' ? (
        <>
          <circle cx="8" cy="8" r="7" />
          <path d="m4.8 8.3 2.2 2.2 4.2-4.6" />
        </>
      ) : (
        <path
          d={
            tone === 'warn'
              ? 'M1 14 8 1.5 15 14Z M8 6v3.5m0 2.2v.1'
              : 'M5.1 1h5.8L15 5.1v5.8L10.9 15H5.1L1 10.9V5.1Z M8 4.5v4m0 2.7v.1'
          }
        />
      )}
    </svg>
  );
}

/** A live state in a word or two. The words carry it, so it still reads without color. */
export function StatusPill({ tone, children }: { tone: Tone; children: ReactNode }) {
  return (
    <span className="status-pill" data-tone={tone}>
      {children}
    </span>
  );
}

export function FileIcon({ size = 24 }: { size?: number }) {
  return (
    <svg
      className="state-icon"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinejoin="round"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M6 2.5h8L19.5 8v11.5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-15a2 2 0 0 1 2-2Z" />
      <path d="M14 2.5V8h5.5M8 13h7M8 17h5" />
    </svg>
  );
}

export function Chevron({ open = false }: { open?: boolean }) {
  return (
    <svg
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={open ? 'm3 10 5-5 5 5' : 'm3 6 5 5 5-5'} />
    </svg>
  );
}

export function Swatch({ color }: { color: string }) {
  return (
    <svg className="swatch" width="14" height="14" aria-hidden="true">
      <circle cx="7" cy="7" r="6.5" fill={color} stroke="var(--line-strong)" />
    </svg>
  );
}

export function HeadSwatch({ index }: { index: number }) {
  return <Swatch color={HEAD_COLORS[index] ?? 'none'} />;
}

/** One head and the filament on it. An empty value asks for a choice. */
export function HeadField({
  head,
  value,
  set,
}: {
  head: number;
  value: string;
  set: (polymer: string) => void;
}) {
  return (
    <label className="head-field">
      <HeadSwatch index={head - 1} />
      <span>Head {head}</span>
      <span className="select-wrap">
        <select required value={value} onChange={(e) => set(e.target.value)}>
          {!value && (
            <option value="" disabled>
              Choose
            </option>
          )}
          {POLYMERS.map((p) => (
            <option key={p}>{p}</option>
          ))}
        </select>
        <Chevron />
      </span>
    </label>
  );
}

/** What to do with a file that was just saved. It brings itself into view, so nobody misses it. */
export function Handoff({ children, dismiss }: { children: ReactNode; dismiss?: () => void }) {
  const card = useRef<HTMLElement>(null);
  useEffect(() => {
    card.current?.scrollIntoView({ block: 'nearest' });
  }, []);
  return (
    <section className="handoff stack tight" role="status" ref={card}>
      {dismiss && (
        <button
          type="button"
          className="btn btn-icon handoff-close"
          aria-label="Dismiss"
          onClick={dismiss}
        >
          <svg
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="m4 4 8 8m0-8-8 8" />
          </svg>
        </button>
      )}
      {children}
    </section>
  );
}

/** A saved file's name. It may wrap after the last hyphen, never inside its ending. */
export function SavedName({ name }: { name: string }) {
  const cut = name.lastIndexOf('-') + 1;
  return (
    <span className="mono">
      {name.slice(0, cut)}
      <span className="nowrap">{name.slice(cut)}</span>
    </span>
  );
}

export function Segments<T extends string>({
  label,
  visibleLabel,
  items,
  value,
  set,
  fill = false,
  disabled = false,
}: {
  label: string;
  visibleLabel?: string;
  items: readonly T[];
  value?: T;
  set: (v: T) => void;
  fill?: boolean;
  disabled?: boolean;
}) {
  const group = (
    <div role="group" aria-label={label} className={fill ? 'seg seg-fill' : 'seg'}>
      {items.map((item) => (
        <button
          type="button"
          key={item}
          aria-pressed={item === value}
          disabled={disabled}
          onClick={() => set(item)}
        >
          {item}
        </button>
      ))}
    </div>
  );
  if (!visibleLabel) return group;
  return (
    <div className="seg-labeled">
      <span className="seg-label small muted">{visibleLabel}</span>
      {group}
    </div>
  );
}

export function Toggle({
  label,
  hint,
  on,
  set,
  disabled = false,
  busy = false,
}: {
  label: string;
  hint: string;
  on: boolean;
  set: (on: boolean) => void;
  disabled?: boolean;
  /** Ignores clicks without giving up the focus, unlike `disabled`. */
  busy?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-disabled={busy || undefined}
      disabled={disabled}
      className="toggle"
      onClick={() => {
        if (!busy) set(!on);
      }}
    >
      <span className="toggle-text">
        <span>{label}</span>
        <span className="muted small">{hint}</span>
      </span>
      <svg className="toggle-switch" width="46" height="28" aria-hidden="true">
        <rect width="46" height="28" rx="6" fill={on ? 'var(--accent)' : 'var(--line-strong)'} />
        <rect
          x={on ? 23 : 3}
          y="3"
          width="20"
          height="22"
          rx="4"
          fill="#FFFFFF"
        />
      </svg>
    </button>
  );
}

export function Disclosure({
  label,
  closeLabel,
  children,
  start = false,
}: {
  label: string;
  closeLabel?: string;
  children: ReactNode;
  start?: boolean;
}) {
  const [open, set] = useState(start);
  const shown = open ? (closeLabel ?? label.replace(/^Show\b/, 'Hide')) : label;
  return (
    <div className="disclosure">
      <button
        type="button"
        className="disclosure-button"
        aria-expanded={open}
        onClick={() => set(!open)}
      >
        <span>{shown}</span>
        <Chevron open={open} />
      </button>
      {open && <div className="disclosure-body stack">{children}</div>}
    </div>
  );
}

/** A button with a small floating card. Escape, a click outside or a choice closes it. */
export function Popover({
  label,
  button,
  className = '',
  buttonClass = 'btn btn-raised',
  children,
}: {
  label: string;
  button: ReactNode;
  className?: string;
  buttonClass?: string;
  children: (close: () => void) => ReactNode;
}) {
  const [open, set] = useState(false);
  const root = useRef<HTMLDivElement>(null),
    trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    function away(e: Event) {
      if (!root.current?.contains(e.target as Node)) set(false);
    }
    function key(e: KeyboardEvent) {
      if (e.key !== 'Escape') return;
      set(false);
      trigger.current?.focus();
    }
    document.addEventListener('pointerdown', away);
    document.addEventListener('focusin', away);
    document.addEventListener('keydown', key);
    return () => {
      document.removeEventListener('pointerdown', away);
      document.removeEventListener('focusin', away);
      document.removeEventListener('keydown', key);
    };
  }, [open]);
  return (
    <div className={'popover ' + className} ref={root}>
      <button
        type="button"
        ref={trigger}
        className={buttonClass}
        aria-expanded={open}
        aria-label={label}
        onClick={() => set(!open)}
      >
        {button}
      </button>
      {open && (
        <div className="popover-card" role="group" aria-label={label}>
          {children(() => {
            set(false);
            trigger.current?.focus();
          })}
        </div>
      )}
    </div>
  );
}

export function Copy({
  value,
  label,
  className = 'btn btn-raised',
}: {
  value: string;
  label: string;
  className?: string;
}) {
  const [result, set] = useState('');
  useEffect(() => {
    if (!result) return;
    const timeout = setTimeout(() => set(''), 2000);
    return () => clearTimeout(timeout);
  }, [result]);
  return (
    <button
      type="button"
      className={className}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(value);
          set('Copied');
        } catch {
          set('Select the text to copy it');
        }
      }}
    >
      <span aria-live="polite">{result || label}</span>
    </button>
  );
}

export function Play({ playing, toggle }: { playing: boolean; toggle: () => void }) {
  return (
    <button
      type="button"
      className="btn btn-raised btn-icon"
      aria-label={playing ? 'Pause' : 'Play'}
      onClick={toggle}
    >
      <svg width="16" height="16" aria-hidden="true" fill="currentColor">
        <path d={playing ? 'M3 2h4v12H3zM9 2h4v12H9z' : 'M4 1.5l10.5 6.5-10.5 6.5z'} />
      </svg>
    </button>
  );
}

export function Failure({ message, retry }: { message: string; retry: () => void }) {
  return (
    <div role="alert" className="stack">
      <p>{message}</p>
      <div className="actions">
        <button type="button" className="btn btn-raised" onClick={retry}>
          Try again
        </button>
      </div>
    </div>
  );
}

export const shortId = (id: string) => id.slice(0, 19) + '...';

export function download(blob: Blob, name: string) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 30000);
}

/** "1 line", "1,204 lines" */
export const count = (n: number, word: string) =>
  n.toLocaleString('en') + ' ' + word + (n === 1 ? '' : 's');

export const elapsed = (ms: number) => (ms < 2 ? 'under 2 ms' : Math.round(ms) + ' ms');
