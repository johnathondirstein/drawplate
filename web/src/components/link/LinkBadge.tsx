import { U1Activity } from '../U1Activity';
import { safeHex } from '../../lib/basics';
import { lastReadWords, TROUBLE_WORDS, type Trouble } from '../../lib/printerLink';
import { useU1Link, type LinkBadgeState } from '../../lib/useU1Link';
import { Copy, Popover, Toggle } from '../Inspector';
import { watch } from '../Navigation';
import './link.css';

const LABELS: Record<LinkBadgeState, string> = {
  connecting: 'Connecting to U1',
  live: 'U1 live',
  paused: 'Sync paused',
  off: 'U1 disconnected',
  demo: 'Demo printer',
  offline: 'U1 offline',
  none: 'Connect U1',
};

function SpoolBlocks({
  colors,
  mode,
}: {
  colors: (string | null)[];
  mode: LinkBadgeState;
}) {
  if ((mode !== 'live' && mode !== 'paused') || !colors.some(Boolean)) return null;
  const outlined = mode === 'paused';
  return (
    <svg
      className="link-spools"
      width="42"
      height="10"
      viewBox="0 0 42 10"
      aria-hidden="true"
    >
      {[0, 1, 2, 3].map((i) => {
        const color = colors[i];
        const fill = color ? safeHex(color) : 'var(--border-strong)';
        return (
          <circle
            key={i}
            cx={5 + i * 10.5}
            cy="5"
            r="3.5"
            fill={outlined || !color ? 'none' : fill}
            stroke={outlined ? fill : 'var(--border-strong)'}
            strokeWidth={outlined ? '1.5' : '0.85'}
          />
        );
      })}
    </svg>
  );
}

function Indicator({ mode }: { mode: LinkBadgeState }) {
  if (mode === 'none') return null;
  if (mode === 'live') return <span className="link-dot" aria-hidden="true" />;
  if (mode === 'off') return <span className="link-dot link-dot-off" aria-hidden="true" />;
  if (mode === 'paused') {
    return (
      <span className="link-indicator" aria-hidden="true">
        <svg width="10" height="10" viewBox="0 0 10 10" fill="currentColor">
          <rect x="1.5" y="1" width="2.5" height="8" rx="0.8" />
          <rect x="6" y="1" width="2.5" height="8" rx="0.8" />
        </svg>
      </span>
    );
  }
  if (mode === 'offline') {
    return (
      <span className="link-indicator link-indicator-warn" aria-hidden="true">
        <svg width="12" height="11" viewBox="0 0 12 11" fill="none" stroke="currentColor" strokeWidth="1.6">
          <path d="M6 1.5 11 10H1L6 1.5Z" strokeLinejoin="round" />
        </svg>
      </span>
    );
  }
  return null;
}

const labelOf = (state: LinkBadgeState, trouble: Trouble | null) => {
  if (trouble === 'host_unreachable') return 'Computer offline';
  if (trouble === 'access_denied') return 'Access denied';
  if (trouble === 'stale_reading') return 'Waiting for U1';
  return LABELS[state];
};

function ageLabel(lastReadAt: number | null): string {
  if (!lastReadAt) return 'Waiting for first reading';
  const secs = Math.max(0, Math.round((Date.now() - lastReadAt) / 1000));
  return secs <= 1 ? 'Read just now' : `Read ${secs} s ago`;
}

/** AirPods-style live connection badge + instant Pause / Disconnect / Override popover. */
export function LinkBadge({ hideWhenNone = false, watchOpen = false }: { hideWhenNone?: boolean; watchOpen?: boolean }) {
  const link = useU1Link();
  if (hideWhenNone && link.badgeState === 'none') return null;

  const spoolColors = [0, 1, 2, 3].map((i) => link.bays[i]?.colorHex ?? null);
  const orcaLinked = link.orca.available && link.orca.paired && link.orca.enabled && !link.demoMode;
  const canControlServer = link.hasServer && link.isLoopback && !link.demoMode;
  const connecting = link.badgeState === 'connecting' || link.initializing;

  return (
    <Popover
      className="link-pop"
      label={`Printer and slicer link: ${labelOf(link.badgeState, link.trouble)}${orcaLinked ? ' + Orca' : ''}`}
      buttonClass="link-badge"
      button={
        <span
          className="link-badge-inner"
          data-link={link.badgeState}
          data-just={link.justConnected ? '' : undefined}
          onAnimationEnd={link.clearJustConnected}
        >
          {link.busy || (connecting && !watchOpen) ? (
            <U1Activity compact label={link.initializing ? 'Checking link' : connecting ? LABELS.connecting : 'Updating link'} />
          ) : (
            <>
              <Indicator mode={link.badgeState} />
              <SpoolBlocks colors={spoolColors} mode={link.badgeState} />
              <span className="link-label">
                {labelOf(link.badgeState, link.trouble)}
                {orcaLinked && <span className="link-orca-tag"> + Orca</span>}
              </span>
            </>
          )}
        </span>
      }
    >
      {(close) => (
        <div className="link-sheet">
          {link.trouble && !link.demoMode && (
            <p className="link-remote-note" role="status">
              {TROUBLE_WORDS[link.trouble]} {lastReadWords(link.lastReadAt)}
            </p>
          )}
          {!link.hasServer ? (
            <div className="link-row">
              <div className="link-row-copy">
                <strong>Browser-only mode</strong>
                <span>Run the local Drawplate cockpit to read your U1 and pair Snapmaker Orca.</span>
              </div>
              <div className="link-row-actions">
                <a className="btn btn-raised" href={watch} onClick={close}>
                  Connect my U1
                </a>
              </div>
            </div>
          ) : (
            <>
              <div className="link-row">
                <div className="link-row-copy">
                  <strong>Your U1</strong>
                  <span>
                    {link.demoMode
                      ? 'Showing a demo. Connect your printer from the Watch page.'
                      : connecting ? 'Waiting for the first reading'
                      : link.u1Connected
                        ? ageLabel(link.lastReadAt)
                        : 'Drawplate is not reading your printer'}
                  </span>
                </div>
                {!link.demoMode && (
                  <div className="link-row-actions">
                    <button
                      type="button"
                      className={link.u1Connected ? 'btn btn-quiet' : 'btn btn-raised'}
                      disabled={!canControlServer || link.busy}
                      onClick={() => void link.setU1Connected(!link.u1Connected)}
                    >
                      {link.u1Connected ? 'Disconnect' : 'Reconnect'}
                    </button>
                  </div>
                )}
              </div>

              {!link.demoMode && (
                <div className="link-row">
                  <Toggle
                    label="Use loaded spools"
                    hint={
                      link.autoSync
                        ? 'New files use the loaded spools. Open files keep their settings.'
                        : 'New files use your own setup.'
                    }
                    on={link.autoSync}
                    set={(next) => link.setAutoSync(next)}
                  />
                </div>
              )}

              <div className="link-row">
                {!link.demoMode && link.sentinel.disabledBy !== 'cli' ? (
                  <Toggle
                    label="Check new prints"
                    hint={
                      link.sentinel.enabled
                        ? 'Checks the file when the U1 reports a new job. Printing can start before the check finishes.'
                        : 'Paused. New jobs are not checked.'
                    }
                    on={link.sentinel.enabled}
                    disabled={!canControlServer || !link.u1Connected || link.busy}
                    set={(next) => void link.setSentinelEnabled(next)}
                  />
                ) : (
                  <div className="link-row-copy">
                    <strong>Check new prints</strong>
                    <span>
                      {link.sentinel.disabledBy === 'demo'
                        ? 'Available with a live U1'
                        : 'Disabled at startup (--no-sentinel)'}
                    </span>
                  </div>
                )}
              </div>

              <div className="link-row">
                {!link.demoMode && link.orca.disabledBy !== 'cli' && link.orca.available ? (
                  <Toggle
                    label="Connect Snapmaker Orca"
                    hint={
                      link.orca.paired && link.orca.enabled
                        ? 'Paired and ready'
                        : link.orca.enabled
                          ? 'Found on this computer. Pair it to use your U1 presets.'
                          : 'Bridge paused'
                    }
                    on={link.orca.enabled}
                    disabled={!canControlServer || link.busy}
                    set={(next) => void link.setOrcaEnabled(next)}
                  />
                ) : (
                  <div className="link-row-copy">
                    <strong>Connect Snapmaker Orca</strong>
                    <span>
                      {link.orca.disabledBy === 'demo'
                        ? 'Available with a live local server'
                        : link.orca.disabledBy === 'cli'
                          ? 'Disabled at startup (--no-orca)'
                          : 'Not found on this computer'}
                    </span>
                  </div>
                )}
                {!link.demoMode && link.orca.available && link.orca.enabled && !link.orca.paired && (
                  <div className="link-row-actions">
                    <Copy value="drawplate pair-orca" label="Copy pairing command" className="btn btn-quiet" />
                  </div>
                )}
              </div>

              {!link.isLoopback && !link.demoMode && (
                <p className="link-remote-note">
                  Change this on the computer that runs Drawplate.
                </p>
              )}
              {link.error && (
                <p className="link-error" role="alert">
                  {link.error}
                </p>
              )}
            </>
          )}
        </div>
      )}
    </Popover>
  );
}
