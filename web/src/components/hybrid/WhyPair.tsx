import { HERO_DEMO } from '../../data/heroDemo';
import { ACCURACY } from '../../data/accuracy';
import { PRINT_RUNS, SPEED, SWAPS, TOWER } from '../../data/measured';
import { app } from '../Navigation';

const { filament, flow, limit, changedLines } = HERO_DEMO;
const total = (key: 'telemetryRows' | 'layersCompleted' | 'errors') =>
  PRINT_RUNS.reduce((sum, run) => sum + run[key], 0);

/** What can still be wrong in a finished slice, and what Drawplate does about it. */
const CATCHES = [
  [`${filament} at ${Math.round(flow / limit)}× its flow limit`, 'Slows only those lines, in a copy'],
  [
    `A prime tower ${TOWER.outsideProbedAreaMm} mm off the probed bed`,
    'Moves it in a copy, not print-tested yet',
  ],
  ['Two plastics that share no bed temperature', 'Splits the project into plates that work'],
  [
    `${SWAPS.beforeSwaps} head swaps where ${SWAPS.afterSwaps} do the job`,
    `Points out the stray head. Orca’s estimate fell by ${SWAPS.estimatedTimeSaved.replace(' ', '\u00a0')}`,
  ],
  ['A spool or nozzle your U1 does not have', 'Compares the file with your printer, read-only'],
];

/** The two tools side by side, above the fold. No links here: the two buttons above it are the way in. */
export function WhyPair() {
  return (
    <section className="whypair" aria-labelledby="whypair-title">
      <h2 id="whypair-title">Why pair it with Snapmaker Orca?</h2>
      <dl>
        {CATCHES.map(([catches, does]) => (
          <div key={catches}>
            <dt>{catches}</dt>
            <dd>{does}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

const FIGURES = [
  {
    figure: `${ACCURACY.right} of ${ACCURACY.counted}`,
    name: `right in a sealed ${ACCURACY.slicerVersion} test`,
    text: `${ACCURACY.pct}. It caught all ${ACCURACY.mustFail} planted faults, of ${ACCURACY.defectKinds} kinds. The ${ACCURACY.missed} misses were false alarms, and we list every one.`,
  },
  {
    figure: `${PRINT_RUNS.length} prints`,
    name: 'logged from start to finish on a real U1',
    text: `${total('layersCompleted')} layers, ${total('telemetryRows').toLocaleString('en-US')} log rows, ${total('errors')} new head errors. The second stays incomplete, because a log cannot see if layers line up.`,
  },
  {
    figure: `${Math.round(SPEED.cliMbPerS)} MB/s`,
    name: 'on the command line',
    text: `A ${Math.round(SPEED.cliFileMb)} MB file took ${(SPEED.cliFileMb / SPEED.cliMbPerS).toFixed(2)} s and ${SPEED.cliPeakMemoryMb} MB of memory on our Mac. In a browser tab, the demo answers in about 0.1 s.`,
  },
  {
    figure: '0 uploads',
    name: 'and nothing sent to control your U1',
    text: `The check runs in your tab. It also packs into one ${SPEED.offlineCopyMb} MB file that runs from a USB stick with no internet.`,
  },
];

export function ProofStrip() {
  return (
    <section className="proofstrip" aria-labelledby="proofstrip-title">
      <h2 id="proofstrip-title" className="sr-only">
        Measured so far
      </h2>
      <dl>
        {FIGURES.map(({ figure, name, text }) => (
          <div key={figure}>
            <dt>
              <strong>{figure}</strong> {name}
            </dt>
            <dd>{text}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

const FIXES = [
  {
    title: 'Slow a flow spike',
    text: `Press “Show the fix”. In our demo, ${changedLines} lines change and every other move stays the same.`,
    link: 'Fix the demo file',
    href: app + '?sample=tpu-spike',
    // Flow over time: the spike crosses the limit, the fixed line stays under it.
    art: (
      <>
        <path className="fix-guide" d="M16 52H304" />
        <path className="fix-old" d="M16 88H136V20H184V88H304" />
        <path className="fix-new" d="M16 88H136V60H184V88H304" />
      </>
    ),
  },
  {
    title: 'Move a prime tower',
    text: 'Drop your own U1 slice. If its tower stands off the probed bed, press “Move prime tower”. Nobody has printed a moved copy yet, so look at it in Orca first.',
    link: 'Open your slice',
    href: app,
    // The plate from above: the old place past the probed area, the new one inside it.
    art: (
      <>
        <rect className="fix-plate" x="92" y="8" width="136" height="112" rx="4" />
        <rect className="fix-guide" x="108" y="44" width="104" height="64" />
        <rect className="fix-part" x="116" y="74" width="50" height="26" />
        <rect className="fix-old" x="172" y="20" width="26" height="26" />
        <rect className="fix-solid" x="176" y="66" width="26" height="26" />
        <path className="fix-arrow" d="M187 38V58m-5-6 5 6 5-6" />
      </>
    ),
  },
  {
    title: 'Plan supports that let go',
    text: 'Open an STL or 3MF. Drawplate puts a thin PETG layer under PLA, or PLA under PETG, and writes a project for Orca.',
    link: 'Try the support demo',
    href: app + '?sample=peel-test',
    // A bridge from the side: the part, the thin release layer under it, the support below.
    art: (
      <>
        <path className="fix-part" d="M88 112V28H232V112H204V52H116V112Z" />
        <path className="fix-solid" d="M120 56H200V64H120Z" />
        <path className="fix-old-quiet" d="M128 68V112M144 68V112M160 68V112M176 68V112M192 68V112" />
        <path className="fix-plate-line" d="M64 113H256" />
      </>
    ),
  },
];

/** The three repairs a visitor can start from here. */
export function RepairRow() {
  return (
    <section className="fixes" aria-labelledby="fixes-title">
      <h2 id="fixes-title">Fix it before you print it</h2>
      <ul>
        {FIXES.map(({ title, text, link, href, art }) => (
          <li key={title}>
            <svg viewBox="0 0 320 128" aria-hidden="true">
              {art}
            </svg>
            <h3>{title}</h3>
            <p>{text}</p>
            <a className="hybrid-link" href={href}>
              {link}
            </a>
          </li>
        ))}
      </ul>
    </section>
  );
}
