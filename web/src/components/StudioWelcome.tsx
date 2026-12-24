import type { ReactNode } from 'react';
import type { MyU1Store } from '../lib/myU1';
import { safeHex } from '../lib/drawplate';
import { displayedFeed } from '../lib/preflight';
import { useU1Link } from '../lib/useU1Link';
import { EXAMPLE_NAMES } from '../lib/sources';
import { Disclosure, FileIcon, StateIcon, Swatch } from './Inspector';
import { U1Activity } from './U1Activity';
import { app } from './Navigation';
import { DRAWN_HEADS, HeadRail } from './studio/HeadRail';

/**
 * Three examples, each drawn as the one thing it shows. All on a 288 by 120 sheet. The print that
 * fails comes first, because catching one is what the studio is for.
 */
const SHOWCASES: {
  sample: keyof typeof EXAMPLE_NAMES;
  text: string;
  art: ReactNode;
}[] = [
  {
    sample: 'tpu-spike',
    text: 'Fails on layer 28. Open it, then press “Show the fix”.',
    art: (
      <>
        <path
          d="M24 92C60 90 84 84 112 86C136 87 142 80 149 40C152 22 156 18 160 18C164 18 168 22 171 40C178 80 186 88 208 86C228 84 246 88 264 87V108H24Z"
          fill="var(--safe)"
          fillOpacity="0.14"
          stroke="none"
        />
        <path
          d="M144.5 62H175.5L171 40C168 22 164 18 160 18C156 18 152 22 149 40Z"
          fill="var(--fault)"
          fillOpacity="0.4"
          stroke="none"
        />
        <path
          d="M24 92C60 90 84 84 112 86C136 87 142 80 149 40C152 22 156 18 160 18C164 18 168 22 171 40C178 80 186 88 208 86C228 84 246 88 264 87"
          stroke="var(--safe)"
          strokeWidth="2.5"
        />
        <path
          d="M144.5 62L149 40C152 22 156 18 160 18C164 18 168 22 171 40L175.5 62"
          stroke="var(--fault)"
          strokeWidth="3"
        />
        <path d="M24 62H264" strokeDasharray="6 5" />
        <path d="M24 108H264" strokeWidth="2.5" />
      </>
    ),
  },
  {
    sample: 'peel-test',
    text: 'Put a PETG layer between a PLA part and its supports.',
    art: (
      <>
        <path
          d="M52 108V22a6 6 0 0 1 6-6H230a6 6 0 0 1 6 6V108H208V42H80V108Z"
          fill="#ECE6DA"
          fillOpacity="0.2"
          stroke="#ECE6DA"
        />
        <rect x="88" y="48" width="112" height="9" rx="2" fill="var(--release)" stroke="none" />
        <path d="M92 64H196V108H92Z" stroke="#8A8D86" />
        <path
          d={Array.from({ length: 6 }, (_, i) => {
            const x = 92 + i * 17.33;
            return `M${x} 64l17.33 22l-17.33 22M${x + 17.33} 64l-17.33 22l17.33 22`;
          }).join('')}
          stroke="#8A8D86"
          strokeOpacity="0.7"
          strokeWidth="1"
        />
        <path d="M24 108H264" strokeWidth="2.5" />
      </>
    ),
  },
  {
    sample: 'nozzle-caddy',
    text: 'Match a Bambu project’s four colors to your U1 heads.',
    art: (
      <>
        {DRAWN_HEADS.map((color, i) => {
          const x = 48 + i * 52;
          return (
            <g key={color}>
              <path d={`M${x + 18} 8v16`} stroke={color} strokeWidth="3" />
              <path
                d={`M${x} 24h36v24l-12 14h-12L${x} 48Z`}
                fill={color}
                fillOpacity="0.24"
                stroke={color}
              />
              <path d={`M${x + 18} 68v12`} stroke={color} strokeDasharray="2 5" />
              <rect x={x - 4} y="86" width="44" height="18" rx="2" fill={color} stroke="none" />
            </g>
          );
        })}
        <path d="M24 108H264" strokeWidth="2.5" />
      </>
    ),
  },
];

/** The first screen of the studio. Nothing is open yet, and nothing pretends to be. */
export default function StudioWelcome({
  myU1,
  open,
  forgotten,
  lost,
}: {
  myU1: MyU1Store;
  open: () => void;
  forgotten: boolean;
  /** The address asked for an example that does not exist. */
  lost: boolean;
}) {
  const { nozzleMm, polymers } = myU1.setup;
  const link = useU1Link();
  const live = link.autoSync && link.badgeState === 'live';
  const reading = live ? myU1.reading : null;
  const title = live ? (myU1.synced ? 'From your U1' : 'Check your U1') : myU1.setupLabel;
  const nozzles = !live ? nozzleMm + ' mm'
    : reading?.nozzleMm ? reading.nozzleMm + ' mm'
    : reading?.mixedNozzles ? 'Mixed nozzle sizes' : 'Check nozzle sizes';
  return (
    <div className="start">
      {(forgotten || lost) && (
        <p className="notice start-notice" role="status">
          <StateIcon tone="warn" size={20} />
          {lost
            ? "That example link wasn't found. Pick an example below or open your own file."
            : 'Reloading clears files from memory for privacy. Choose your file again to continue.'}
        </p>
      )}
      <section className="composer" aria-labelledby="start-title">
        <div className="composer-ask">
          <div>
            <h1 id="start-title">Check your next print</h1>
            <p>
              Slice in Snapmaker Orca, then drop the <span className="nowrap">.gcode.3mf</span> or{' '}
              .gcode here. Drawplate looks for flow spikes, a prime tower off the probed bed, plastics
              that need different bed temperatures, and spools that do not match.
            </p>
            <p>Not sliced yet? Open an STL or 3MF to add a support layer that lets go.</p>
          </div>
          <div className="composer-open">
            <button type="button" className="btn btn-primary btn-large" onClick={open}>
              <FileIcon size={20} />
              Open a file
            </button>
            <p>Or drop an STL, 3MF or G-code file here.</p>
          </div>
        </div>
        <div className="composer-bar">
          {myU1.connecting ? (
            <div className="composer-reading">
              {link.badgeState === 'none'
                ? <U1Activity compact label="Checking the printer connection" />
                : <span role="status">Reading nozzles and filaments…</span>}
            </div>
          ) : (
            <>
              <div className="composer-setup">
                <p><strong>{title}</strong> <span className="muted">{nozzles}</span></p>
                <ul aria-label={live ? 'Filaments reported by your U1' : 'Filaments for this setup'}>
                  {polymers.map((polymer, i) => {
                    const feed = displayedFeed(link.bays[i]);
                    const spool = live ? reading?.polymers[i] : polymer;
                    const color = live && spool ? myU1.bayColors[i] : null;
                    const unknown = feed === 'empty' ? 'Empty' : feed === 'moving' ? 'Feeding' : 'Check';
                    return (
                      <li key={i}>
                        <Swatch color={color ? safeHex(color, 'none') : 'none'} />
                        <span className="muted">Head {i + 1}</span>
                        <strong>{spool ?? unknown}</strong>
                      </li>
                    );
                  })}
                </ul>
              </div>
              <Disclosure label={live || myU1.detected ? 'Review setup' : 'Change setup'} closeLabel="Done">
                <HeadRail mode="setup" myU1={myU1} />
              </Disclosure>
            </>
          )}
        </div>
      </section>
      <section className="examples" aria-labelledby="tour-title">
        <h2 id="tour-title">Built-in examples</h2>
        <div className="showcases">
          {SHOWCASES.map(({ sample, text, art }) => (
            <a key={sample} className="showcase-card" href={app + '?sample=' + sample}>
              <span className="obsidian showcase-art">
                <svg
                  viewBox="0 0 288 120"
                  fill="none"
                  stroke="#E4E5E1"
                  strokeWidth="1.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  {art}
                </svg>
              </span>
              <strong>{EXAMPLE_NAMES[sample]}</strong>
              <span className="muted">{text}</span>
            </a>
          ))}
        </div>
      </section>
    </div>
  );
}
