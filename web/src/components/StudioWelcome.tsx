import type { MyU1Store } from '../lib/myU1';
import { safeHex } from '../lib/drawplate';
import { displayedFeed } from '../lib/preflight';
import { useU1Link } from '../lib/useU1Link';
import { EXAMPLE_NAMES } from '../lib/sources';
import { Disclosure, StateIcon, Swatch } from './Inspector';
import { U1Activity } from './U1Activity';
import { app } from './Navigation';
import { HeadRail } from './studio/HeadRail';
import { EmptyPlate } from './studio/PlateStage';

/** The demos, in the order they are worth opening: one that fails, one that tore, then the rest. */
const DEMOS = ['tpu-spike', 'fit-gauge', 'peel-test', 'nozzle-caddy', 'clean-four-head'] as const;

/** What Drawplate looks for in a sliced file, each with the one thing it saves you from. */
const LOOKS_FOR = [
  ['Flow spikes', 'A head asked to melt filament faster than it can.'],
  ['A prime tower off the probed bed', 'It can tear loose on layer 1.'],
  ['Plastics that need different bed temperatures', 'One bed cannot hold both.'],
  ['Spools that do not match', 'The file asks for something you did not load.'],
];

/** The first screen of the studio. Nothing is open yet, and nothing pretends to be. */
export default function StudioWelcome({
  myU1,
  open,
  forgotten,
  lost,
  slate,
}: {
  myU1: MyU1Store;
  open: () => void;
  forgotten: boolean;
  /** The address asked for an example that does not exist. */
  lost: boolean;
  slate: boolean;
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
    <>
      <div className="studio-hero">
        <section className="studio-answer" aria-labelledby="start-title">
          <h1 id="start-title">Check your next print</h1>
          {forgotten || lost ? (
            <p className="notice" role="status">
              <StateIcon tone="warn" size={20} />
              {lost
                ? "That example link wasn't found. Open a demo or your own file."
                : 'Reloading clears files from memory for privacy. Choose your file again to continue.'}
            </p>
          ) : (
            <p className="lead">
              Slice in Snapmaker Orca, then drop the file on the plate.
            </p>
          )}
          <div className="action-bar">
            <button type="button" className="btn btn-primary btn-large" onClick={open}>
              Open a file
            </button>
          </div>
          <nav className="demos" aria-labelledby="demos-title">
            <h2 id="demos-title" className="label">Or open a demo</h2>
            <ul>
              {DEMOS.map((sample) => (
                <li key={sample}>
                  <a className="page-link" href={app + '?sample=' + sample}>
                    {EXAMPLE_NAMES[sample]}
                  </a>
                </li>
              ))}
            </ul>
          </nav>
        </section>
        <section className="studio-stage" aria-label="The empty U1 plate">
          <EmptyPlate slate={slate}>
            <button type="button" className="drop-spot" onClick={open}>
              <span>
                <strong>Drop a sliced file here</strong>
                .gcode.3mf or .gcode
              </span>
            </button>
          </EmptyPlate>
        </section>
      </div>
      <div className="wrap studio-more">
        <section className="idea" aria-labelledby="looks-title">
          <h2 id="looks-title">What Drawplate looks for</h2>
          <ul className="looks">
            {LOOKS_FOR.map(([name, why]) => (
              <li key={name}>
                <h3>{name}</h3>
                <p>{why}</p>
              </li>
            ))}
          </ul>
        </section>
        <section className="idea" aria-labelledby="unsliced-title">
          <h2 id="unsliced-title">Not sliced yet?</h2>
          <p className="lead">Open an STL or 3MF to add a support layer that lets go.</p>
          <a className="page-link" href={app + '?sample=peel-test'}>
            Try the support demo
          </a>
        </section>
        <section className="idea" aria-labelledby="loaded-title">
          <h2 id="loaded-title">{live ? 'What your U1 has loaded' : 'What is on your U1'}</h2>
          {myU1.connecting ? (
            link.badgeState === 'none'
              ? <U1Activity compact label="Checking the printer connection" />
              : <p role="status">Reading nozzles and filaments…</p>
          ) : (
            <>
              <p className="lead">{title}, {nozzles}</p>
              <ul className="loaded" aria-label={live ? 'Filaments reported by your U1' : 'Filaments for this setup'}>
                {polymers.map((polymer, i) => {
                  const feed = displayedFeed(link.bays[i]);
                  const spool = live ? reading?.polymers[i] : polymer;
                  const color = live && spool ? myU1.bayColors[i] : null;
                  const unknown = feed === 'empty' ? 'Empty' : feed === 'moving' ? 'Feeding' : 'Check';
                  return (
                    <li key={i}>
                      <span className="muted">
                        {color && <Swatch color={safeHex(color, 'none')} />}
                        Head {i + 1}
                      </span>
                      <strong>{spool ?? unknown}</strong>
                    </li>
                  );
                })}
              </ul>
              <Disclosure label={live || myU1.detected ? 'Review setup' : 'Change setup'} closeLabel="Done">
                <HeadRail mode="setup" myU1={myU1} />
              </Disclosure>
            </>
          )}
        </section>
      </div>
    </>
  );
}
