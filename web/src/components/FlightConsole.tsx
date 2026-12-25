import { U1Activity } from './U1Activity';
import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  drawplateWorker,
  humanizeDetail,
  isPlaced,
  LARGE_FILE,
  problemHead,
  readFailure,
  verdictBadge,
  VIOLATION_LABELS,
  wholeFileProblem,
  type GcodePreviewPayload,
} from '../lib/drawplate';
import { HERO_DEMO } from '../data/heroDemo';
import { ORCA_PEEL_PROOF } from '../data/orcaProof';
import { inspectFile, waysFor, type FileAnswer } from '../lib/fileCalls';
import { later } from '../lib/later';
import { modelVerdict } from '../lib/modelVerdict';
import { plateOutcome, reviewNotes } from '../lib/plateChecks';
import { placementOverflow } from '../lib/verdictScope';
import { fileProblem } from './watch/fileProblem';
import {
  Copy,
  Disclosure,
  download,
  Failure,
  HeadSwatch,
  Segments,
  shortId,
  StateIcon,
} from './Inspector';
import { DevFold } from './DevFold';
import { app, base, RepoLink, watch } from './Navigation';
import { PhoneFold } from './PhoneFold';
import { binary } from './ProjectMode';
import type { Spot } from './studio/plateSpot';
import type { View } from './ToolpathViewport';
import { detectPairSystem, PAIR_COMMANDS, REPO_PUBLIC, type PairSystem } from '../lib/basics';

const Viewport = later(() => import('./ToolpathViewport').then((m) => m.default));

/** Only a page served from this computer can reach the local server, so only it gets those buttons. */
const LOCAL = location.hostname === '127.0.0.1' || location.hostname === 'localhost';

/** Runs once on load and again on request. `run` must keep its identity between renders. */
function useRun<T>(run: () => Promise<T>) {
  const [result, set] = useState<T>(),
    [error, fail] = useState(false),
    [attempt, retry] = useState(0);
  useEffect(() => {
    let stale = false;
    set(undefined);
    fail(false);
    run()
      .then((r) => {
        if (!stale) set(() => r);
      })
      .catch(() => {
        if (!stale) fail(true);
      });
    return () => {
      stale = true;
    };
  }, [run, attempt]);
  return { result, error, again: () => retry((n) => n + 1) };
}

/** The built-in example, checked, patched and checked again. Nothing here is written by hand. */
async function proveIt() {
  const { gcode } = await drawplateWorker.showcaseGcode('tpu-spike');
  const bytes = new TextEncoder().encode(gcode);
  const before = await drawplateWorker.previewGcode(bytes);
  const { patch } = await drawplateWorker.suggestSafePatch(bytes);
  const { report, markers } = before.meta;
  const marker = markers.find(isPlaced);
  if (!marker || !patch.changed || !patch.afterReport.passed) throw new Error('Example fix missing');
  const copy = await drawplateWorker.previewGcode(new TextEncoder().encode(patch.patchedGcode));
  const head = problemHead(marker, report);
  // The receipt of the failing file, which is the one the command line prints.
  const { receipt } = await drawplateWorker.verifyReceipt(bytes);
  return {
    /** Every move of both files, for the plate. */
    moves: { original: before, fixed: copy },
    at: [marker.xMm, marker.yMm, marker.zMm] as const,
    original: receipt.receiptId,
    head,
    filament: report.headPolymers[head - 1],
    layer: marker.layer,
    cap: Number(report.headFlowCapsMm3S[head - 1].toFixed(2)),
    peak: report.heads[head - 1].peakFlowMm3S,
    after: patch.afterReport.heads[head - 1].peakFlowMm3S,
    lines: patch.changes.length,
    /** What Studio tells the owner about the same fixed copy. */
    notes: reviewNotes(patch.afterReport),
    receipt: patch.afterReceipt.receiptId,
  };
}

// The page has one engine worker, so the built-in tests further down wait until this run is on screen.
let opening: Promise<unknown> = Promise.resolve();
const openingRun = () => {
  const run = proveIt();
  opening = run.catch(() => undefined);
  return run;
};

/** One flow reading against its limit. Both readings share a scale, so the drop is seen before it is read. */
function Flow({ value, limit, max }: { value: number; limit: number; max: number }) {
  const at = (n: number) => Math.min(100, (100 * n) / max) + '%';
  return (
    <>
      <strong className="hero-number">
        {value.toFixed(2)} <span>mm³/s</span>
      </strong>
      <svg className="dev-meter" width="100%" height="24" aria-hidden="true">
        <rect y="8" width="100%" height="8" rx="2" className="dev-meter-track" />
        <rect y="8" width={at(value)} height="8" rx="2" className="dev-meter-bar" />
        <line x1={at(limit)} x2={at(limit)} y1="0" y2="24" className="dev-meter-limit" />
      </svg>
    </>
  );
}

/** The receipt of one file. The whole of it is in the tooltip and in the receipt section below. */
function Receipt({ id }: { id: string }) {
  return (
    <p className="dev-receipt">
      Receipt <code title={id}>{shortId(id)}</code>
    </p>
  );
}

/** The fixed copy. A bare pass would hide its notes, so it always says how many there are. */
export function FixedCopy({ notes, lines }: { notes: string[]; lines: number }) {
  return (
    <p>{`${lines} ${lines === 1 ? 'line' : 'lines'} changed. Passes${
      notes.length > 0 ? `, ${notes.length} ${notes.length === 1 ? 'note' : 'notes'}` : ''
    }`}</p>
  );
}

/** Each note on the fixed copy, in the words Studio uses. */
export function FixedNotes({ notes }: { notes: string[] }) {
  return notes.map((note) => (
    <p key={note} className="dev-note">
      <strong>Note on the fixed copy.</strong> {note}
    </p>
  ));
}

/** How long the failing file stands on the plate before its fixed copy takes over, once. */
const HOLD_MS = 3200;

/**
 * The engine, run in front of you: the failing example on the plate, then its fixed copy. It changes by
 * itself once. After that the two buttons decide.
 */
export function LiveProof({ slate }: { slate: boolean }) {
  const { result: r, error, again } = useRun(openingRun);
  const [fixed, show] = useState(false);
  /** This browser has no 3D, or it was taken away. */
  const [flat, setFlat] = useState(false);
  const lose = useCallback(() => setFlat(true), []);
  const chosen = useRef(false);
  useEffect(() => {
    show(false);
    if (!r || chosen.current || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const timer = setTimeout(() => !chosen.current && show(true), HOLD_MS);
    return () => clearTimeout(timer);
  }, [r]);
  const view = useMemo<View | undefined>(
    () =>
      r && {
        data: fixed ? r.moves.fixed : r.moves.original,
        layer: r.layer,
        all: true,
        color: 'Filament',
        preset: 'iso',
        playing: false,
        playSpeed: 1,
        scrubbed: false,
      },
    [r, fixed],
  );
  const spot: Spot | undefined = r && {
    at: r.at,
    value: fixed ? r.after : r.peak,
    unit: 'mm³/s',
    digits: 2,
    note: `${fixed ? 'under' : 'over'} the ${r.cap.toFixed(2)} limit`,
    limit: r.cap,
    tone: fixed ? 'safe' : 'fault',
  };
  return (
    <>
      <section className="dev-live" aria-label="A live run of the TPU flow spike example" aria-busy={!r && !error}>
        {error ? (
          <Failure message="The live example could not run in this browser." retry={again} />
        ) : (
          <>
            <div className="dev-plate">
              {view ? (
                <Viewport
                  waiting={<U1Activity label="Drawing the plate" />}
                  view={view}
                  subject={r}
                  spot={spot}
                  flat={flat}
                  onLost={lose}
                  reset={0}
                  slate={slate}
                />
              ) : (
                <U1Activity label="Checking the example" />
              )}
            </div>
            <div className="dev-plate-bar">
              {r && (
                <>
                  <Segments
                    label="Compare the demo file and its fixed copy"
                    items={['Demo file', 'Fixed copy'] as const}
                    value={fixed ? 'Fixed copy' : 'Demo file'}
                    set={(v) => {
                      chosen.current = true;
                      show(v === 'Fixed copy');
                    }}
                  />
                  <div data-answer={fixed ? 'fixed' : 'fail'}>
                    {fixed ? (
                      <FixedCopy notes={r.notes} lines={r.lines} />
                    ) : (
                      <p>{`Do not print yet. Head ${r.head}, layer ${r.layer}`}</p>
                    )}
                    <Receipt id={fixed ? r.receipt : r.original} />
                  </div>
                </>
              )}
            </div>
          </>
        )}
        <p className="sr-only" role="status">
          {r
            ? `${fixed ? 'Fixed copy' : 'Demo file'}: ${r.filament} on Head ${r.head} is pushed at ${(fixed ? r.after : r.peak).toFixed(2)} mm³/s, ${fixed ? 'under' : 'over'} the ${r.cap.toFixed(2)} limit.`
            : !error && 'Running the engine in your browser'}
        </p>
      </section>
      <div className="dev-fine">
        {r && (
          <>
            <FixedNotes notes={r.notes} />
            <p className="muted dev-fine-more">
              The original stays as it was. The command prints FAIL with the first receipt.
            </p>
            <div className="actions">
              <Copy label="Copy receipt ID" value={r.original} />
              <button type="button" className="btn btn-raised" onClick={again}>
                Run it again
              </button>
            </div>
          </>
        )}
      </div>
    </>
  );
}

/** One titled block of code with its own copy button. */
function CodePane({
  title,
  copy,
  code,
  extra,
}: {
  title: string;
  copy: string;
  code: string;
  extra?: ReactNode;
}) {
  return (
    <>
      <div className="code-head">
        <span className="mono muted">{title}</span>
        <div className="actions">
          {extra}
          <Copy key={code} label={copy} value={code} />
        </div>
      </div>
      <pre tabIndex={0} role="group" aria-label={title}>
        <code>{code}</code>
      </pre>
    </>
  );
}

const names = ['AI assistant', 'Website', 'Command line', 'Local server', 'GitHub Actions'] as const;
type Surface = (typeof names)[number];

/** What this way in can do, and what it can't. */
const EVERYTHING = 'Checks .gcode and .gcode.3mf, patches a copy, converts .3mf and .stl, and draws X-ray views.';
const COMMAND_LINE = 'Checks .gcode and .gcode.3mf, converts .3mf and draws X-ray views. It cannot patch.';

const surfaces: Record<Surface, { can: string; title: string; code: string }> = {
  'AI assistant': {
    can: EVERYTHING,
    title: 'Claude Code, from the Drawplate folder',
    code: `# From a built clone (or ~/drawplate with drawplate-cockpit unpacked)
mkdir -p exports
cp fixtures/gcode/tpu-spike-06.gcode exports/
# The assistant can read and write only inside ./exports
claude mcp add drawplate -- node cockpit/mcp.mjs --workspace ./exports
# Then ask: "Check tpu-spike-06.gcode before I print it"`,
  },
  Website: {
    can: EVERYTHING,
    title: 'check.js',
    code: `import {
  extractSlicedPlate,
  patch,
  repackSlicedPlate,
  sample,
  verify,
} from '${base}sdk/drawplate.js';

const gcode = await sample('tpu-spike');
const { receipt, report } = await verify(gcode);
const { patchedGcode } = await patch(gcode);

// A sliced .gcode.3mf: "file" is a File from an input or a drop
const bytes = await file.arrayBuffer();
const entry = 'Metadata/plate_1.gcode';
const plate = await extractSlicedPlate(bytes, entry);
const fix = await patch(plate.gcode);
// Packs the patched plate back and updates plate_1.gcode.md5
const { archiveBytes } = await repackSlicedPlate(bytes, entry, fix.patchedGcode);`,
  },
  'Command line': {
    can: COMMAND_LINE,
    title: 'Terminal, from the Drawplate folder',
    code: `# Exit code 0 is PASS, 1 is FAIL, 2 is not checked
cargo run -p drawplate-cli -- \\
  verify fixtures/gcode/tpu-spike-06.gcode \\
  --receipt fail.json`,
  },
  'Local server': {
    can: EVERYTHING,
    title: 'Terminal, from the Drawplate folder',
    code: `node cockpit/server.mjs --demo

# In another terminal
curl -X POST http://127.0.0.1:7894/v1/verify \\
  -H 'Content-Type: application/octet-stream' \\
  --data-binary @fixtures/gcode/tpu-spike-06.gcode`,
  },
  'GitHub Actions': {
    can: COMMAND_LINE,
    title: 'Workflow steps (this sample fails the job on purpose)',
    code: `steps:
  - uses: actions/checkout@v4
  - name: Build Drawplate
    run: cargo build --locked --release -p drawplate-cli
  - name: Check the print before Layer 1
    run: >
      ./target/release/drawplate verify
      fixtures/gcode/tpu-spike-06.gcode
      --receipt receipt.json`,
  },
};

const ORCA_SCRIPTS = [
  ['macOS and Linux', '/your/folder/drawplate/scripts/orca-postprocess.sh'],
  ['Windows', 'C:\\your\\folder\\drawplate\\scripts\\orca-postprocess.cmd'],
] as const;

/** Pairing and post-processing setup for Snapmaker Orca. */
function OrcaHook() {
  const [pairOs, setPairOs] = useState<PairSystem>(() => detectPairSystem());
  const pair = PAIR_COMMANDS.find((item) => item.id === pairOs) ?? PAIR_COMMANDS[0];
  return (
    <div className="dev-orca" id="orca-hook">
      <div className="dev-orca-words">
        <h3>Check every export from Orca</h3>
        <p className="muted">A website cannot reach Orca, so this needs a small tool on your computer.</p>
        <p>Sending straight to the printer skips the check.</p>
        <p className="muted dev-orca-phone">Open this page on your computer to set it up.</p>
      </div>
      <div className="dev-orca-steps">
        <div className="seg" role="group" aria-label="Operating system">
          {PAIR_COMMANDS.map((item) => (
            <button
              key={item.id}
              type="button"
              aria-pressed={item.id === pair.id}
              onClick={() => setPairOs(item.id)}
            >
              {item.label}
            </button>
          ))}
        </div>
        <p>Close Orca, then paste this in {pair.shell}. {pair.note}</p>
        <div className="dev-command">
          {/* A long address may break after a slash, and nowhere else. */}
          <code>
            {pair.command.split(/(?<=\w\/)/).map((part, i) => (
              <Fragment key={i}>
                {part}
                <wbr />
              </Fragment>
            ))}
          </code>
          <Copy label="Copy command" value={pair.command} />
        </div>
        {REPO_PUBLIC && (
          <RepoLink path="/releases" className="page-link">
            All release downloads
          </RepoLink>
        )}
      <DevFold name="Set it up by hand, or check a file you send directly">
        <p className="muted">
          Pairing installs U1 Textured PEI first-layer presets and adds the check to Snapmaker Orca. To
          add the script yourself, use this path.
        </p>
        <ul className="dev-scripts">
          {ORCA_SCRIPTS.map(([system, path]) => (
            <li key={system}>
              <strong>{system}</strong>
              <code>{path}</code>
              <Copy label="Copy path" value={path} />
            </li>
          ))}
        </ul>
        <p className="muted">
          A pass is stamped into the G-code. A fail exits with an error that Orca reports. On Windows, the
          release zip works out of the box with <code>.\drawplate.exe pair-orca</code>; if you add the hook by
          hand, put <code>drawplate.exe</code> on PATH or set <code>DRAWPLATE_BIN</code>.
        </p>
        <p className="muted">
          Snapmaker Orca 2.4.3 skips post-processing scripts when you send straight to the printer. For
          that route, export the <code>.gcode.3mf</code> and <a href={app}>open it in the studio</a>,
          which checks it and can save a <code>*-fixed.gcode.3mf</code> on your computer.
        </p>
      </DevFold>
      </div>
    </div>
  );
}

export function CodeWindow() {
  const [name, select] = useState<Surface>(names[0]);
  const { can, title, code } = surfaces[name];
  return (
    <section className="wrap idea dev-ways" id="ways" aria-labelledby="ways-title">
      <div className="dev-ways-grid">
        <div className="dev-words">
          <h2 id="ways-title">Five ways to run it</h2>
          <p className="muted">Drawplate uploads nothing. Same file, same engine, same receipt.</p>
        </div>
        <div className="dev-code-side">
          <PhoneFold label="Show the code" section="ways">
            <div className="dev-tabs" id="cli">
              <Segments label="Choose a way in" items={names} value={name} set={select} />
            </div>
            <div className="dev-code code-window">
              <CodePane
                title={title}
                copy="Copy code"
                code={code}
                extra={
                  LOCAL &&
                  name === 'Local server' && (
                    <a className="btn btn-raised" href="/v1/openapi.json">
                      View server spec
                    </a>
                  )
                }
              />
            </div>
            <p className="muted">{can}</p>
            <DevFold name="Which files it takes">
              <p className="muted">
                It works locally on .stl and .3mf models from Claude 3D Builds, SolidCraft, Fusion, FreeCAD,
                OpenSCAD or MakerWorld, plus sliced U1 .gcode and .gcode.3mf files from Snapmaker Orca.
              </p>
            </DevFold>
          </PhoneFold>
        </div>
      </div>
      <OrcaHook />
    </section>
  );
}

/** The engine's own picture of the converted model, the same one an assistant gets over MCP. */
function XrayPicture({ png }: { png: Uint8Array }) {
  const [url, set] = useState<string>();
  useEffect(() => {
    const next = URL.createObjectURL(binary(png, 'image/png'));
    set(next);
    return () => URL.revokeObjectURL(next);
  }, [png]);
  return (
    url && (
      <figure className="xray">
        <img
          src={url}
          width="1200"
          height="800"
          alt="Six X-ray views of the converted model on the U1 plate"
        />
        <figcaption className="small muted">What your assistant gets back over MCP.</figcaption>
      </figure>
    )
  );
}

/** Long reports are cut on screen only. The download is always complete. */
const SHOWN = 12000;

function FileResult({ file, answer }: { file: File; answer: FileAnswer }) {
  const ways = waysFor(file.name, answer);
  const [picked, pick] = useState<string>(ways[0].name);
  const way = ways.find((w) => w.name === picked) ?? ways[0];
  const print = answer.kind === 'print' ? answer : undefined;
  const model = answer.kind === 'model' ? answer : undefined;
  const badge = print && verdictBadge(print.report);
  const outcome = print && plateOutcome(print.report, false);
  const primaryViolation = print && (wholeFileProblem(print.report.violations) ?? print.report.violations[0]);
  const printTone = outcome === 'failed' ? 'fail' : badge?.tone;
  const printTitle =
    print && badge
      ? outcome === 'failed' && print.report.verdict === 'PASS'
        ? `Do not print yet: ${badge.label}`
        : `${print.report.verdict}: ${
            print.report.verdict === 'FAIL'
              ? (primaryViolation && VIOLATION_LABELS[primaryViolation.code]) || badge.label
              : badge.label
          }`
      : undefined;
  const printProblem = print && print.report.verdict !== 'FAIL' ? fileProblem(print.report) : undefined;
  const alsoOutside =
    print && outcome === 'failed' && print.report.verdict !== 'PASS' ? placementOverflow(print.report) : undefined;
  const converted = model && modelVerdict(model.report, model.stl, model.nozzle);
  const json = JSON.stringify(
    print ? { receipt: print.receipt, report: print.report } : model?.report,
    null,
    2,
  );
  return (
    <>
      <div className={'verdict ' + (printTone ?? converted?.tone)} role="status">
        <h3 className="verdict-line">
          {printTitle ?? converted?.title}
        </h3>
        {printProblem && <p>{printProblem}</p>}
        {alsoOutside && <p>The first layer also reaches {alsoOutside}.</p>}
        {converted?.notes.map((note) => <p key={note}>{note}</p>)}
        {print && (
          <p>
            Receipt <code>{print.receipt.receiptId}</code>
          </p>
        )}
        <p>
          {print
            ? print.plates > 1
              ? `This is plate 1 of ${print.plates}. `
              : ''
            : `Set up for ${model?.nozzle.mm} mm nozzles with PLA, PETG, PLA and TPU loaded. Receipts are for sliced prints, so slice it and drop the result here to get one. `}
          Checked in this page. Nothing was uploaded.
        </p>
      </div>
      {model?.xray && <XrayPicture png={model.xray} />}
      <div className="stack tight">
        <h3 className="label">Get this same answer from your own tools</h3>
        <div className="dev-choice">
          <Segments
            label="Choose where to run it"
            items={ways.map((w) => w.name)}
            value={way.name}
            set={pick}
          />
        </div>
        <div className="dev-code code-window">
          <CodePane title={way.title} copy="Copy code" code={way.code} />
        </div>
        {way.note && <p className="small muted">{way.note}</p>}
      </div>
      <Disclosure label="Show raw data">
        <pre className="json obsidian" tabIndex={0} role="group" aria-label="JSON result">
          <code>{json.length > SHOWN ? json.slice(0, SHOWN) + '\n...' : json}</code>
        </pre>
        {json.length > SHOWN && <p>Shortened here. The download has all of it.</p>}
      </Disclosure>
      <div className="actions">
        <button
          type="button"
          className="btn btn-raised"
          onClick={() =>
            download(
              new Blob([json], { type: 'application/json' }),
              file.name + (print ? '.receipt.json' : '.report.json'),
            )
          }
        >
          Save {print ? 'receipt' : 'report'}
        </button>
      </div>
    </>
  );
}

/**
 * The command line check of the same file the live run fails, ready to paste in the Drawplate
 * folder. It is copied as one line for any shell.
 */
const HERO_COMMAND = 'cargo run -p drawplate-cli -- verify fixtures/gcode/tpu-spike-06.gcode';

/**
 * The words and the button on the left, the live run on the right. A file of your own goes through
 * the real engine and answers across the full width below, with the exact call that gives the same
 * answer.
 */
export function Hero({
  file,
  choose,
  openInStudio,
  intro,
  proof,
}: {
  file?: File;
  choose: (file: File) => void;
  openInStudio: (file: File) => void;
  intro: ReactNode;
  proof: ReactNode;
}) {
  const input = useRef<HTMLInputElement>(null),
    card = useRef<HTMLElement>(null);
  const [done, set] = useState<{ file: File; answer?: FileAnswer; problem?: string }>();
  useEffect(() => {
    if (!file) return;
    card.current?.scrollIntoView({ block: 'start' });
    let stale = false;
    inspectFile(file)
      .then((answer) => {
        if (!stale) set({ file, answer });
      })
      .catch((e: unknown) => {
        const reason = e instanceof Error ? e.message : String(e);
        const large = readFailure(e, file.size) === 'large';
        if (!stale) set({ file, problem: large ? 'Check not finished. ' + LARGE_FILE : humanizeDetail(reason) });
      });
    return () => {
      stale = true;
    };
  }, [file]);
  const current = done && done.file === file ? done : undefined;
  return (
    <div id="try">
      <div className="dev-hero">
        <div className="dev-pitch">
          {intro}
          <div>
            <div className="dev-command">
              <code tabIndex={0} role="group" aria-label="Terminal command, from the Drawplate folder">
                {/* The file's name moves to the next line whole. */}
                {HERO_COMMAND.split(/ (?=fixtures)/).map((part) => (
                  <Fragment key={part}>
                    <span>{part}</span>{' '}
                  </Fragment>
                ))}
              </code>
              <Copy label="Copy command" value={HERO_COMMAND} />
            </div>
            <p className="dev-caption muted">From the project folder.</p>
          </div>
          <div>
            <button type="button" className="btn btn-primary btn-large" onClick={() => input.current?.click()}>
              {file ? 'Choose another file' : 'Check a file'}
            </button>
            <input
              type="file"
              hidden
              ref={input}
              accept=".3mf,.stl,.gcode,.gco,.g"
              aria-label="Choose a file to check"
              onChange={(e) => {
                const next = e.target.files?.[0];
                if (next) choose(next);
                e.target.value = '';
              }}
            />
          </div>
        </div>
        {proof}
      </div>
      {file && (
        <section className="wrap stack dev-answer" ref={card} aria-label="Check your own file">
          <div className="dev-head">
            <code>{file.name}</code>
            <button type="button" className="btn btn-raised" onClick={() => openInStudio(file)}>
              Open in Studio
            </button>
          </div>
          {!current ? (
            <U1Activity label="Checking your file" />
          ) : current.answer ? (
            <FileResult key={file.name + file.lastModified} file={file} answer={current.answer} />
          ) : (
            <p className="notice warn-wash" role="alert">
              <StateIcon tone="warn" size={20} />
              <span>{current.problem}</span>
            </p>
          )}
        </section>
      )}
    </div>
  );
}

const offline = "The local server isn't running. Start it with: node cockpit/server.mjs --demo";
type Outcome = { matched: boolean; text: string };
async function compareLocal(gcode: string, id: string): Promise<Outcome> {
  const miss = (text: string) => ({ matched: false, text });
  const signal = AbortSignal.timeout(10000);
  try {
    const res = await fetch('/v1/health', { signal, cache: 'no-store' });
    if (!res.ok || (await res.json()).service !== 'drawplate-cockpit') return miss(offline);
  } catch {
    return miss(offline);
  }
  const response = await fetch('/v1/verify?expect=' + encodeURIComponent(id), {
    method: 'POST',
    body: gcode,
    headers: { 'Content-Type': 'text/plain' },
    signal,
  });
  if (response.status === 401)
    return miss('Enter your PIN on the Watch printer page first, then try again.');
  if (!response.ok) return miss('The server could not check the file (HTTP ' + response.status + ').');
  const result = await response.json();
  if (!result.receipt?.receiptId) return miss('The server answered without a receipt.');
  return result.matched === true && result.receipt.receiptId === id
    ? { matched: true, text: 'The receipts match. The server and this page agree.' }
    : miss('The receipts are different. The server returned ' + result.receipt.receiptId);
}

/** The failing example's receipt, and the receipt of its patched copy. */
async function sampleReceipts() {
  const { gcode } = await drawplateWorker.showcaseGcode('tpu-spike');
  const bytes = new TextEncoder().encode(gcode);
  const { receipt } = await drawplateWorker.verifyReceipt(bytes);
  const { patch } = await drawplateWorker.suggestSafePatch(bytes);
  return { gcode, receipt, patched: patch.afterReceipt.receiptId };
}

function ReceiptRow({ name, about, id }: { name: string; about: string; id: string }) {
  return (
    <div className="receipt-row">
      <div className="receipt-name">
        <h4 className="label">{name}</h4>
        <p className="small muted">{about}</p>
      </div>
      <Copy label="Copy receipt ID" value={id} />
      <code className="receipt">{id}</code>
    </div>
  );
}

export function Receipts() {
  const { result: sample, error, again } = useRun(sampleReceipts);
  const [outcome, report] = useState<Outcome>(),
    [busy, wait] = useState(false),
    [external, enter] = useState('');
  const receipt = sample?.receipt;
  const typed = external.trim().toLowerCase();
  const match =
    sample && typed === sample.receipt.receiptId
      ? 'Matches the original TPU jam file'
      : sample && typed === sample.patched
        ? 'Matches the patched passing copy'
        : '';
  return (
    <div className="stack">
      <p className="muted">
        A receipt is a SHA-256 of the file, the rules, the engine version and the result. The same
        four give the same receipt on any machine.
      </p>
      {error ? (
        <Failure message="The example could not be checked." retry={again} />
      ) : sample && receipt ? (
        <>
          <ReceiptRow
            name="Original file receipt"
            about="The TPU jam sample, which fails. The command at the top prints this one."
            id={receipt.receiptId}
          />
          <ReceiptRow name="Patched copy receipt" about="The passing copy from the run above." id={sample.patched} />
          <label className="field">
            Paste a receipt to verify
            <input
              type="text"
              placeholder="sha256:"
              spellCheck={false}
              value={external}
              onChange={(e) => enter(e.target.value)}
            />
          </label>
          {typed && (
            <p role="status" className={'notice ' + (match ? 'safe-wash' : 'warn-wash')}>
              <StateIcon tone={match ? 'pass' : 'warn'} size={20} />
              <span>{match || 'Matches neither receipt on this page.'}</span>
            </p>
          )}
          <div className="actions">
              {LOCAL && (
                <button
                  type="button"
                  className="btn btn-raised"
                  disabled={busy}
                  onClick={async () => {
                    wait(true);
                    report(undefined);
                    try {
                      report(await compareLocal(sample.gcode, receipt.receiptId));
                    } catch {
                      report({ matched: false, text: 'The server did not finish. Try again.' });
                    } finally {
                      wait(false);
                    }
                  }}
                >
                  {busy ? <U1Activity compact label="Testing local server" /> : 'Test local server'}
                </button>
              )}
              <button
                type="button"
                className="btn btn-raised"
                onClick={() =>
                  download(new Blob([sample.gcode], { type: 'text/plain' }), 'part.gcode')
                }
              >
                Save example file
              </button>
            </div>
          {outcome && (
            <p className={'notice ' + (outcome.matched ? 'safe-wash' : 'warn-wash')} role="status">
              <StateIcon tone={outcome.matched ? 'pass' : 'warn'} size={20} />
              <span>{outcome.text}</span>
            </p>
          )}
            <Disclosure label="Show receipt details">
              <dl className="facts">
                {Object.entries({
                  Format: receipt.schema,
                  Engine: receipt.claim.engine,
                  'File fingerprint': receipt.claim.input.sha256,
                  'Rules fingerprint': receipt.claim.policySha256,
                  Result: receipt.claim.verdict,
                }).map(([term, value]) => (
                  <div key={term}>
                    <dt>{term}</dt>
                    <dd>
                      <code>{value}</code>
                    </dd>
                  </div>
                ))}
              </dl>
            </Disclosure>
        </>
      ) : (
        <U1Activity compact label="Checking the example" />
      )}
    </div>
  );
}

const snippet = `; nozzle_diameter = 0.6,0.6,0.6,0.6
; filament_type = PLA;PETG;PLA;TPU
G28
M190 S65
G90
M83
T3
M104 S233 T3
M109 S233 T3
;LAYER_CHANGE
G0 X204 Y164 Z0.24 F6000
G1 X204 Y194 E1.7769 F1500
;TYPE:Prime tower
G1 X234 Y194 E1.7769 F5400`;
// The other two mistakes start from the safe speed, so only one thing is wrong at a time.
const slowed = snippet.replace('F5400', 'F1500');
const experiments: Record<string, string> = {
  'TPU too fast': snippet,
  'Cold nozzle': slowed.replace('M109 S233 T3\n', ''),
  'Bed too hot': slowed.replace('M190 S65', 'M190 S75'),
};

/** What the patch button did last. It is forgotten as soon as the text changes again. */
type Patched = { text: string; message: string };

export function BreakItLab() {
  const [text, edit] = useState(snippet),
    [data, show] = useState<GcodePreviewPayload>(),
    [error, fail] = useState(false);
  const [patched, setPatched] = useState<Patched>(),
    [patching, wait] = useState(false);
  useEffect(() => {
    let stale = false;
    fail(false);
    const timer = setTimeout(() => {
      drawplateWorker
        .previewGcode(new TextEncoder().encode(text), { preset: 'auto' })
        .then((r) => {
          if (!stale) show(r);
        })
        .catch(() => {
          if (!stale) fail(true);
        });
    }, 120);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [text]);
  const latest = useRef(text);
  latest.current = text;
  // A short screen shows only part of the file. It opens at the end, where the fast line is.
  const editor = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (editor.current) editor.current.scrollTop = editor.current.scrollHeight;
  }, []);
  async function patch() {
    wait(true);
    let next = text,
      message = 'Drawplate has no safe automatic fix for this one. Change the G-code by hand.';
    try {
      const { patch: fix } = await drawplateWorker.suggestSafePatch(new TextEncoder().encode(text), {
        preset: 'auto',
      });
      if (fix.changed) {
        next = fix.patchedGcode;
        const lines = fix.changes.length;
        message = `Patched ${lines} ${lines === 1 ? 'line' : 'lines'}: ${fix.changes[0]?.after ?? ''}`;
      }
    } catch {
      message = 'The patch could not be made. Try again.';
    }
    wait(false);
    // Typing while it worked wins over the patch.
    if (latest.current !== text) return;
    setPatched({ text: next, message });
    edit(next);
  }
  const r = data?.meta.report,
    badge = r && verdictBadge(r),
    outcome = r && plateOutcome(r, false),
    overflow = r && placementOverflow(r),
    issue = r && (wholeFileProblem(r.violations) ?? r.violations[0]),
    extraNote = r && !issue ? fileProblem(r) : undefined;
  const labTone = outcome === 'failed' ? 'fail' : badge?.tone;
  // The head nearest its own limit is the one that matters, not the one with the most plastic.
  const share = (i: number) => (r ? r.heads[i].peakFlowMm3S / r.headFlowCapsMm3S[i] || 0 : 0);
  const head = r ? r.heads.reduce((best, _, i) => (share(i) > share(best) ? i : best), 3) : 3;
  const lines = text.split('\n');
  const offending = issue && issue.line > 0 ? lines[issue.line - 1] : undefined;
  // A flow number only explains a flow failure or a clean pass inside the heated area.
  const showFlow = Boolean(r && (issue ? issue.code === 'VOLUMETRIC_OVERFLOW' : r.verdict === 'PASS' && !overflow));
  return (
    <section className="wrap idea dev-lab" id="lab" aria-labelledby="lab-title">
      <div className="page-head">
        <div className="dev-words">
          <h2 id="lab-title">Break it yourself</h2>
          <p className="muted">
            Pick a mistake or edit the G-code. <span className="dev-words-more">The answer changes as you type.</span>
          </p>
        </div>
        <a className="page-link" href={app + '?sample=tpu-spike'}>
          Open the full print in Studio
        </a>
      </div>
      <div className="dev-lab-bar">
        <div className="seg-scroll">
          <Segments
            label="Mistakes to try"
            items={Object.keys(experiments)}
            value={Object.keys(experiments).find((name) => experiments[name] === text)}
            set={(name) => edit(experiments[name])}
          />
        </div>
        <div className="actions">
          <button
            type="button"
            className="btn btn-raised"
            disabled={patching || error || r?.verdict !== 'FAIL'}
            onClick={() => void patch()}
          >
            {patching ? 'Patching' : 'Apply the fix'}
          </button>
          <button
            type="button"
            className="btn btn-raised"
            onClick={() => {
              setPatched(undefined);
              edit(snippet);
            }}
          >
            Restore example
          </button>
        </div>
      </div>
      <div className="dev-lab-grid">
        {/* The box grows with the text, so the numbers and their lines scroll as one. */}
        <div className="lab-editor" ref={editor}>
          <ol className="lab-gutter" aria-hidden="true">
            {lines.map((_, i) => (
              <li key={i} className={issue?.line === i + 1 ? 'fault' : undefined}>
                {i + 1}
              </li>
            ))}
          </ol>
          <textarea
            aria-label="G-code to check"
            spellCheck={false}
            autoCapitalize="off"
            wrap="off"
            rows={Math.max(14, lines.length)}
            value={text}
            onChange={(e) => edit(e.target.value)}
          />
        </div>
        <div className="lab-readout" aria-live="polite">
          {error ? (
            <p>This could not be checked. Change it and it will try again.</p>
          ) : data && r && badge ? (
            <>
              <h3 className={'dev-answer-word ' + (labTone === 'pass' ? 'safe' : labTone === 'warn' ? 'warn' : 'fault')}>
                <StateIcon tone={labTone ?? badge.tone} />
                {badge.label}
              </h3>
              {issue && (
                <p>
                  <strong>{issue.line > 0 ? `Line ${issue.line}.` : 'Whole file.'}</strong>{' '}
                  {VIOLATION_LABELS[issue.code] ?? humanizeDetail(issue.detail)}
                </p>
              )}
              {!issue && extraNote && <p>{extraNote}</p>}
              {overflow && outcome === 'failed' && r.verdict !== 'PASS' && (
                <p>The first layer also reaches {overflow}.</p>
              )}
              {offending && <code className="lab-line">{offending}</code>}
              {showFlow && (
                <div>
                  <Flow
                    value={r.heads[head].peakFlowMm3S}
                    limit={r.headFlowCapsMm3S[head]}
                    max={Math.max(r.heads[head].peakFlowMm3S, r.headFlowCapsMm3S[head], HERO_DEMO.flow)}
                  />
                  <p className="muted">
                    {`Head ${head + 1} ${r.headPolymers[head]}`}
                    {/* A phone has no room for the big number, so it stands here. */}
                    <span className="dev-phone-only">{` at ${r.heads[head].peakFlowMm3S.toFixed(2)} mm³/s`}</span>
                    {`. Limit ${r.headFlowCapsMm3S[head].toFixed(2)}`}
                  </p>
                </div>
              )}
            </>
          ) : (
            <>
              <div className="ghost ghost-title" />
              <div className="ghost ghost-line" />
              <div className="ghost ghost-block" />
            </>
          )}
          {patched?.text === text && (
            <p className="muted" role="status">
              {patched.message}
            </p>
          )}
        </div>
      </div>
    </section>
  );
}

/** The TPU numbers spelled out, under the table of filament limits. */
export function TpuLimits() {
  return (
    <div className="stack" id="tpu-limits">
      <h4>TPU limits, by what your file says</h4>
        <dl className="facts">
          <div>
            <dt>Filament type TPU or TPU 95A, no preset named</dt>
            <dd className="number">3.5 mm³/s at 0.4 mm, 4.2 mm³/s at 0.6 mm</dd>
          </div>
          <div>
            <dt>TPU 90A, and most Generic TPU presets</dt>
            <dd className="number">3.2 mm³/s on either nozzle</dd>
          </div>
          <div>
            <dt>Hottest bed, any filament</dt>
            <dd className="number">100 °C (U1 max)</dd>
          </div>
        </dl>
        <p className="muted">
          Plain TPU uses cautious caps. High-flow presets have their own: Generic TPU 95A HF gets
          10.5 mm³/s, and Snapmaker TPU 95A HF gets 9.0 at 0.4 mm and 12.0 at 0.6 mm. Pick that
          name for the head, or check a slice that carries it. A limit written in the file can lower any cap.
          It can raise one only for plain rigid filaments, up to Snapmaker’s published maximum.
        </p>
    </div>
  );
}

/** The check of real slicer output, under the rules. */
export function RulesProof() {
  const slice = ORCA_PEEL_PROOF.partB;
  return (
      <DevFold name="Checked on real Snapmaker Orca slices" id="orca-slices" opensWith="rules">
        <dl className="facts">
          <div>
            <dt>Slicer</dt>
            <dd>{ORCA_PEEL_PROOF.slicer}, 0.6 mm nozzles</dd>
          </div>
          <div>
            <dt className="state-line">
              <HeadSwatch index={1} />
              Head 2 PETG support interface
            </dt>
            <dd className="number">{slice.head2SupportInterfaceMm3} mm³</dd>
          </div>
          <div>
            <dt>PETG inside the model</dt>
            <dd className="number">{slice.head2ModelMm3.toFixed(1)} mm³</dd>
          </div>
          <div>
            <dt>Result for {slice.file}</dt>
            <dd>
              {slice.verdict}, older check rules (ruleset {ORCA_PEEL_PROOF.receiptRuleset})
            </dd>
          </div>
        </dl>
        <p className="muted">
          Archived receipt <code title={slice.receiptId}>{shortId(slice.receiptId)}</code>{' '}
          covers the sliced toolpaths only.
        </p>
        <p>
          Reported from a separate live 0.6 mm U1 print, whose sliced file is not in the
          project: 1.80x less measured image-texture variation on the photographed underside pair
          (5.79% vs 3.22%), 0 orange specks, and a 3,751-row closed-loop SHA-256 run audit.
        </p>
        <div className="actions">
          <Copy label="Copy receipt ID" value={slice.receiptId} />
          <a className="page-link" href={watch + '?view=peel'}>
            Compare undersides
          </a>
          <RepoLink className="page-link" path="/blob/main/JUDGE_60S_PROOF.md">
            Proof on GitHub
          </RepoLink>
        </div>
      </DevFold>
  );
}

const runTests = () => opening.then(() => drawplateWorker.runProofs());

export function BuiltInTests() {
  const { result, error, again } = useRun(runTests);
  return (
    <div className="tests" role="group" aria-label="Built-in tests">
      {error ? (
        <p role="alert">The tests could not run.</p>
      ) : result ? (
        <p
          className={'state-line label ' + (result.report.passed ? 'safe' : 'fault')}
          role="status"
        >
          <StateIcon tone={result.report.passed ? 'pass' : 'fail'} />
          <span>
            {result.report.passedCases} of {result.report.totalCases} built-in tests passed
          </span>
        </p>
      ) : (
        <U1Activity compact label="Running the built-in tests" />
      )}
      <button
        type="button"
        className="btn btn-raised"
        disabled={!result && !error}
        onClick={again}
      >
        Run tests again
      </button>
      <RepoLink className="btn btn-raised" path="/tree/main/crates">
        Tests on GitHub
      </RepoLink>
      {result && (
        <Disclosure label={`Show all ${result.report.totalCases} tests`}>
          <ul className="rows">
            {result.report.cases.map((c) => (
              <li key={c.id} className="proof">
                <h4 className="state-line label">
                  <StateIcon tone={c.passed ? 'pass' : 'fail'} size={20} />
                  <span>{c.title || c.id}</span>
                </h4>
                {c.summary && <p>{c.summary}</p>}
                <code className="muted">Expected: {c.expected}</code>
                <code className="muted">Got: {c.observed}</code>
              </li>
            ))}
          </ul>
        </Disclosure>
      )}
    </div>
  );
}
