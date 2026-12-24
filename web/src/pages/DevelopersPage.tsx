import { useEffect, useState } from 'react';
import { EngineRules } from '../components/EngineRules';
import {
  BreakItLab,
  BuiltInTests,
  CodeWindow,
  Hero,
  LiveProof,
  Receipts,
  RulesProof,
} from '../components/FlightConsole';
import { HeadSolverCard } from '../components/HeadSolverCard';
import { StateIcon } from '../components/Inspector';
import {
  app,
  DropZone,
  RepoLink,
  SiteFooter,
  SiteHeader,
  watch,
  type Navigation,
  type Route,
} from '../components/Navigation';
import { ACCURACY } from '../data/accuracy';
import { evidenceWords } from '../data/evidence';
import { PRINT_2, PRINT_RUNS, SPEED } from '../data/measured';
import { PRINTER_READS } from '../data/printerReads';
import { REPO_PUBLIC } from '../lib/basics';
import './hub.css';
import './developers.css';

/**
 * Goes to the section named in the address, such as #rules or #limits. Sections above it are
 * still loading at that point, so it holds the spot while they grow, until they settle or the
 * reader moves. The route is what changes when a link to the same page is clicked.
 */
function useSection(route: Route) {
  useEffect(() => {
    const target = document.getElementById(window.location.hash.slice(1));
    if (!target) return;
    const hold = () => target.scrollIntoView({ block: 'start' });
    hold();
    const grow = new ResizeObserver(hold);
    grow.observe(document.body);
    const stops = ['wheel', 'touchstart', 'keydown', 'pointerdown', 'drop'];
    const release = () => {
      grow.disconnect();
      clearTimeout(timer);
      for (const type of stops) window.removeEventListener(type, release);
    };
    const timer = setTimeout(release, 3000);
    for (const type of stops) window.addEventListener(type, release, { passive: true });
    return release;
  }, [route]);
}

/** The short version of docs/accuracy.md. */
export function Measured() {
  const { right, counted, files, mustPass, mustPassRight, mustFail, missed, missedOverFlowLimit, unsure, unsureFailed } = ACCURACY;
  return (
    <section className="stack measured" id="accuracy" aria-labelledby="accuracy-title">
      <h3 id="accuracy-title">
        {right} of {counted} counted test files right
      </h3>
      <p className="muted">
        We made {files} files with {ACCURACY.slicerVersion}, sealed them, then checked them once. All{' '}
        {mustFail} with a planted defect failed, and {mustPassRight} of {mustPass} healthy slices passed. The{' '}
        {missed} wrong answers are false alarms on plates with one material stacked on another: the nozzle
        travels past the back edge of the area Drawplate allows, without printing there. {missedOverFlowLimit}{' '}
        of them also go over a flow limit. The other {unsure} files were ruled unclear beforehand and left out.
        Drawplate failed {unsureFailed} of those. The set has one slicer, simple shapes, mostly stock presets and
        mostly large defects. A pass does not promise a good print, and nobody else has repeated this.{' '}
        {evidenceWords({ class: ACCURACY.evidenceClass })}
      </p>
      {REPO_PUBLIC ? (
        <div className="actions">
          <RepoLink className="btn btn-raised" path={`/blob/main/${ACCURACY.docPath}`}>
            Full method on GitHub
          </RepoLink>
        </div>
      ) : (
        <p className="small muted">
          The full method is in <code>{ACCURACY.docPath}</code> in the project files.
        </p>
      )}
    </section>
  );
}

const RUN_ROWS: [string, (run: (typeof PRINT_RUNS)[number]) => string][] = [
  ['Printed', (run) => run.part],
  ['Layers finished', (run) => `${run.layersCompleted} of ${run.totalLayers}`],
  ['Head swaps', (run) => `${run.measuredSwaps}, median ${run.medianSwapSeconds} s`],
  ['New head errors', (run) => String(run.errors)],
  ['Log rows', (run) => run.telemetryRows.toLocaleString('en-US')],
  ['Audit result', (run) => run.verdict],
];

/** Both logged prints with their open questions, then the speed test. */
export function PrintRuns() {
  return (
    <section className="stack contract runs" id="prints" aria-labelledby="prints-title">
      <h3 id="prints-title">Two real U1 prints, logged from start to finish</h3>
      <table>
        <thead>
          <tr>
            <td />
            {PRINT_RUNS.map((run) => (
              <th key={run.name} scope="col">
                {run.name}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {RUN_ROWS.map(([name, value]) => (
            <tr key={name}>
              <th scope="row">{name}</th>
              {PRINT_RUNS.map((run) => (
                <td key={run.name}>{value(run)}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      <p className="muted">
        Print #2 passed {PRINT_2.checksPassed} of {PRINT_2.checksTotal} checks and stays INCOMPLETE, because
        the log holds no measurement of how layers line up. Its parts have not been inspected. It took{' '}
        {PRINT_2.printMinutes} minutes: Orca predicted {PRINT_2.slicerPredictedMinutes}, and Drawplate’s own
        guess of {PRINT_2.drawplatePredictedMinutes} was further off. These are saved records, so they cannot
        be replayed from the project.
      </p>
      <h3>{Math.round(SPEED.cliMbPerS)} MB/s on the command line</h3>
      <p className="muted">
        A {SPEED.cliFileMb} MB file made for this test was checked in{' '}
        {(SPEED.cliFileMb / SPEED.cliMbPerS).toFixed(2)} s with {SPEED.cliPeakMemoryMb} MB of memory. That is
        the middle of seven runs on our own Mac, and your computer will differ.
      </p>
    </section>
  );
}

/** The short version of docs/limitations.md. */
const LIMITS = [
  [
    'Physical peel proof',
    'PLA with PETG easy-peel is reported from one live 0.6 mm U1 print, with a photo. Other filament pairings and 0.4 mm nozzles still need their own prints.',
  ],
  [
    'The physical world',
    'Drawplate checks first layer settings, but a dirty plate, warping, wet filament, clogged nozzles and drafts are invisible in a file.',
  ],
  [
    'The spools you loaded',
    'Drawplate trusts what the file says, or what you confirm. Check that each head holds that filament.',
  ],
  [
    'Macros and head parking',
    'An unknown macro makes the result "Not fully checked yet", never a pass. Head parking uses clearance estimates, not a full carriage model.',
  ],
];

function KnownLimits() {
  return (
    <section className="stack" id="limits">
      <h3>Known limits</h3>
      <dl className="limits">
        {LIMITS.map(([term, text]) => (
          <div key={term}>
            <dt>{term}</dt>
            <dd className="muted">{text}</dd>
          </div>
        ))}
      </dl>
      <div className="actions">
        <RepoLink className="btn btn-raised" path="/blob/main/docs/limitations.md">
          Limits on GitHub
        </RepoLink>
        <a className="btn btn-raised" href={watch}>
          Watch my U1
        </a>
      </div>
    </section>
  );
}

/** What the home server has no way to do, set beside everything it reads. */
const BLOCKED = [
  'Start a print',
  'Pause or cancel',
  'G-code commands',
  'File uploads',
  'Temperature writes',
  'POST or WebSocket control',
];

function PrinterContract() {
  return (
    <section className="sheet contract" aria-labelledby="contract-title">
      <div className="dev-title">
        <h2 id="contract-title">Read-only printer contract</h2>
        <p className="muted">
          Zero POST or WebSocket routes control the printer. Every request sent to it is a GET.
        </p>
      </div>
      <table>
        <thead>
          <tr>
            <th scope="col">Allowed</th>
            <th scope="col">Blocked</th>
          </tr>
        </thead>
        <tbody>
          {PRINTER_READS.map(({ words: allowed }, i) => (
            <tr key={allowed}>
              <td>
                <span>
                  <StateIcon tone="pass" size={18} />
                  {allowed}
                </span>
              </td>
              <td>
                <span>
                  <StateIcon tone="fail" size={18} />
                  {BLOCKED[i]}
                </span>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

const DELIVERABLES = [
  [
    'A wider printed peel library',
    'Extends the live PLA and PETG print proof to ABS, ASA, PA and TPU on 0.4 mm and 0.6 mm nozzles, with open test files.',
  ],
  [
    'Automated Orca verification loop',
    'Headless Snapmaker Orca slicing and batch pre-flight checks for community prints and multi-plate projects.',
  ],
  [
    'Full 4-head carriage clearance',
    'Complete toolhead-dock collision checking and one-click pre-flight badges for community model libraries.',
  ],
];

function BuildsNext() {
  return (
    <section className="sheet stack" id="roadmap">
      <div className="dev-title">
        <h2>What the Innovation Fund would build next</h2>
        <p className="muted">
          Three milestones, in this order. Everything above already works without it.
        </p>
      </div>
      <ol className="next">
        {DELIVERABLES.map(([title, text]) => (
          <li key={title}>
            <h3>{title}</h3>
            <p className="muted">{text}</p>
          </li>
        ))}
      </ol>
    </section>
  );
}

export default function DevelopersPage({ nav, route }: { nav: Navigation; route: Route }) {
  const [file, choose] = useState<File>();
  useSection(route);
  return (
    <div>
      <DropZone open={choose} />
      <SiteHeader nav={nav} page="developers" />
      <main className="wrap hub dev">
        <Hero
          file={file}
          choose={choose}
          openInStudio={(f) => nav.go(app, f)}
          intro={
            <>
              <h1>Developers</h1>
              <p>
                One local Rust/WASM engine for Snapmaker Orca, your terminal, or CI.{' '}
                <span className="muted">
                  Zero cloud uploads, identical SHA-256 receipts everywhere.
                </span>
              </p>
            </>
          }
          proof={<LiveProof />}
        >
          <RepoLink className="btn btn-raised btn-large">Source on GitHub</RepoLink>
        </Hero>
        <div id="cli">
          <CodeWindow />
        </div>
        <PrinterContract />
        <HeadSolverCard />
        <BreakItLab />
        <div className="rules-block">
          <EngineRules />
          <RulesProof />
        </div>
        <section className="sheet stack" aria-labelledby="trust-title">
          <div className="trust-head">
            <div className="stack tight">
              <h2 id="trust-title">Why trust it</h2>
              <p className="small muted">The tests run here.</p>
            </div>
            <BuiltInTests />
          </div>
          <Measured />
          <PrintRuns />
          <div className="trust-grid">
            <Receipts />
            <KnownLimits />
          </div>
        </section>
        <BuildsNext />
      </main>
      <SiteFooter />
    </div>
  );
}
