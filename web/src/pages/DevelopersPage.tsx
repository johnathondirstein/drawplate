import { useEffect, useState, type ReactNode } from 'react';
import { EngineRules } from '../components/EngineRules';
import {
  BreakItLab,
  BuiltInTests,
  CodeWindow,
  Hero,
  LiveProof,
  Receipts,
  RulesProof,
  TpuLimits,
} from '../components/FlightConsole';
import { DevFold, openSection } from '../components/DevFold';
import { HeadSolverCard } from '../components/HeadSolverCard';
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
 * Goes to the section named in the address, such as #rules or #prints, and opens it if it is folded.
 * Parts above it are still loading at that point, so it holds the spot while they grow, until they
 * settle or the reader moves. The route is what changes when a link to the same page is clicked.
 */
function useSection(route: Route) {
  useEffect(() => {
    let done = () => {};
    const go = () => {
      done();
      const target = openSection(window.location.hash.slice(1));
      if (!target) return;
      const hold = () => target.scrollIntoView({ block: 'start' });
      hold();
      const grow = new ResizeObserver(hold);
      grow.observe(document.body);
      const stops = ['wheel', 'touchstart', 'keydown', 'pointerdown', 'drop'];
      done = () => {
        grow.disconnect();
        clearTimeout(timer);
        for (const type of stops) window.removeEventListener(type, done);
      };
      const timer = setTimeout(done, 3000);
      for (const type of stops) window.addEventListener(type, done, { passive: true });
    };
    go();
    // A link typed or edited in the address bar changes only the part after the #.
    window.addEventListener('hashchange', go);
    return () => {
      window.removeEventListener('hashchange', go);
      done();
    };
  }, [route]);
}

/**
 * The score, what it does not show, and, closed under it, every record this page rests on.
 * The short version of docs/accuracy.md.
 */
export function Measured({ limits, children }: { limits?: ReactNode; children?: ReactNode }) {
  const {
    right,
    counted,
    files,
    mustPass,
    mustPassRight,
    mustFail,
    missed,
    missedStacked,
    missedStackedOverFlowLimit,
    missedSideBySideFlow,
    missedOverFlowLimit,
    unsure,
    unsureFailed,
  } = ACCURACY;
  const wrongDetail =
    Number(missedSideBySideFlow) > 0
      ? `The ${missed} wrong answers are false alarms on plates that mix two materials: ${missedStacked} with one material stacked on another, where the nozzle travels past the back edge of the area Drawplate allows without printing there (${missedStackedOverFlowLimit} of those also ${Number(missedStackedOverFlowLimit) === 1 ? 'goes' : 'go'} over a flow limit), and ${missedSideBySideFlow} with PLA beside TPU, where stock prime-tower ramming goes over Drawplate’s TPU flow limit.`
      : `The ${missed} wrong answers are false alarms on plates with one material stacked on another: the nozzle travels past the back edge of the area Drawplate allows, without printing there. ${missedOverFlowLimit} of them also ${Number(missedOverFlowLimit) === 1 ? 'goes' : 'go'} over a flow limit.`;
  return (
    <section className="wrap dev-score" id="accuracy" aria-labelledby="accuracy-title">
      <div className="dev-words">
        <h2 id="accuracy-title">
          {right} of {counted} counted test files right
        </h2>
        <p className="muted">
          The {missed} it got wrong were good files that it failed. The test files are our own, from one
          slicer. A pass does not promise a good print.
        </p>
      </div>
      {limits}
      <details className="dev-how" id="measured" data-with="accuracy">
        <summary className="btn btn-raised">How we measured this</summary>
        <div className="dev-how-body">
          <div className="stack">
            <p className="muted">
              We made {files} files with {ACCURACY.slicerVersion}, sealed them, then checked them once. All{' '}
              {mustFail} with a planted defect failed, and {mustPassRight} of {mustPass} healthy slices passed.{' '}
              {wrongDetail} The other {unsure} files were ruled unclear beforehand and left out.
              Drawplate failed {unsureFailed} of those. The set has one slicer, simple shapes, mostly stock presets and
              mostly large defects. A pass does not promise a good print, and nobody else has repeated this.{' '}
              {evidenceWords({ class: ACCURACY.evidenceClass })}
            </p>
            {REPO_PUBLIC ? (
              <RepoLink className="page-link" path={`/blob/main/${ACCURACY.docPath}`}>
                Full method on GitHub
              </RepoLink>
            ) : (
              <p className="muted">
                The full method is in <code>{ACCURACY.docPath}</code> in the project files.
              </p>
            )}
          </div>
          {children}
        </div>
      </details>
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
    <div className="contract runs">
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
    </div>
  );
}

/** The short version of docs/limitations.md. */
const LIMITS = [
  [
    'Peel',
    'PLA with PETG easy-peel is reported from one live 0.6 mm U1 print, with a photo. Other pairings and 0.4 mm nozzles are untested.',
  ],
  ['The physical world', 'A file cannot show a dirty plate, warping, wet filament, a clog or a draft.'],
  ['Your spools', 'It trusts the file, or what you confirm. Check each head.'],
  ['Macros and parking', 'An unknown macro is never a pass. Head parking clearance is estimated.'],
];

function KnownLimits() {
  return (
    <div className="dev-limits" id="limits">
      <h3>Known limits</h3>
      <dl>
        {LIMITS.map(([term, text]) => (
          <div key={term}>
            <dt>{term}</dt>
            <dd className="muted">{text}</dd>
          </div>
        ))}
      </dl>
      <RepoLink className="page-link" path="/blob/main/docs/limitations.md">
        Every known limit
      </RepoLink>
    </div>
  );
}

function PrinterContract() {
  return (
    <section className="wrap idea dev-split" id="printer" aria-labelledby="contract-title">
      <div className="dev-words">
        <h2 id="contract-title">It only reads your printer</h2>
        <p className="muted">
          Every request is a GET. It cannot start, pause or cancel a print, send G-code, upload files or
          set temperatures.
        </p>
      </div>
      <div className="stack">
        <ul className="dev-reads" aria-label="What it reads">
          {PRINTER_READS.map(({ words }) => (
            <li key={words}>{words}</li>
          ))}
        </ul>
        <a className="page-link" href={watch}>
          Watch my U1
        </a>
      </div>
    </section>
  );
}

const DELIVERABLES = [
  'Print-test peel on ABS, ASA, PA and TPU, with open test files.',
  'Slice community prints in Snapmaker Orca and check them automatically.',
  'Check four-head carriage collisions, and badge community models.',
];

function BuildsNext() {
  return (
    <section className="wrap idea dev-split" id="roadmap" aria-labelledby="roadmap-title">
      <div className="dev-words">
        <h2 id="roadmap-title">What the Innovation Fund would build next</h2>
      </div>
      <ol className="dev-next">
        {DELIVERABLES.map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ol>
    </section>
  );
}

export default function DevelopersPage({ nav, route }: { nav: Navigation; route: Route }) {
  const [file, choose] = useState<File>();
  useSection(route);
  return (
    <div className="dev-page">
      <DropZone open={choose} />
      <SiteHeader nav={nav} page="developers" />
      <main className="hub dev">
        <Hero
          file={file}
          choose={choose}
          openInStudio={(f) => nav.go(app, f)}
          intro={
            <div className="dev-words">
              <h1>One print checker. Run it anywhere.</h1>
              <p className="lead">Terminal, browser, AI assistant or CI.</p>
            </div>
          }
          proof={<LiveProof slate={nav.slate} />}
        />
        <BreakItLab />
        <CodeWindow />
        <PrinterContract />
        <EngineRules tpu={<TpuLimits />}>
          <DevFold name="Which head gets which tool" id="solver" lazy>
            <HeadSolverCard />
          </DevFold>
          <RulesProof />
        </EngineRules>
        <BuildsNext />
        <Measured limits={<KnownLimits />}>
          <DevFold name="Two real prints, logged from start to finish" id="prints">
            <PrintRuns />
          </DevFold>
          <DevFold name="Compare receipts" id="receipts" lazy>
            <Receipts />
          </DevFold>
          <DevFold name="Built-in tests" id="tests" lazy>
            <BuiltInTests />
          </DevFold>
        </Measured>
      </main>
      <SiteFooter />
    </div>
  );
}
