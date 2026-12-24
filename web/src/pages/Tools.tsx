import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import demoTrace from '../../../cockpit/demo/recorded-four-head.json';
import {
  Copy,
  Disclosure,
  HeadSwatch,
  Play,
  Segments,
} from '../components/Inspector';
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
import { BayRack } from '../components/watch/BayRack';
import { answerNotes, answerState, type FileTrouble } from '../components/watch/answerState';
import { fileProblem } from '../components/watch/fileProblem';
import { AnswerHead, VerdictBadge } from '../components/studio/VerdictBadge';
import { U1Activity } from '../components/U1Activity';
import { plateNumber } from '../components/studio/PlatePicker';
import { HardwareTelemetryStack } from '../components/watch/HardwareTelemetryStack';
import { SentinelBar } from '../components/link/SentinelBar';
import { Monitor, PICTURES, useSamplePrint } from '../components/watch/Monitor';
import { PeelLab, type PeelJob } from '../components/watch/PeelLab';
import { PrintReceiptCard } from '../components/studio/PrintReceiptCard';
import {
  swapWords,
  Timeline,
  type PauseSpan,
  type Stop,
  type SwapMark,
} from '../components/watch/Timeline';
import { CAPTURED_BAYS } from '../data/u1CapturedHardware';
import { archiveSettings } from '../lib/archiveSettings';
import {
  drawplateWorker,
  isEngineFailure,
  LARGE_FILE,
  onPublicSite,
  readFailure,
  refuseLarge,
  REPO_PUBLIC,
  type FlightCheckReceipt,
  type U1GcodeVerifyReport,
} from '../lib/drawplate';
import { canCaptureCamera, evaluatePreflight, fileColorsFrom, FRESH_MS, spoolKey, stillConfirmed } from '../lib/preflight';
import { useConnectionWake, useU1Link } from '../lib/useU1Link';
import {
  classifyHealth,
  FIRST_READING_POLL_MS,
  firstReadingWindow,
  lastReadWords,
  readingAgeMs,
  runOf,
  sameRun,
  TROUBLE_WORDS,
  troubleOf,
  type Trouble,
} from '../lib/printerLink';
import { bindFile, telemetryFrom } from '../lib/printReceipt';
import { cardFromLive } from '../lib/receiptCard';
import type {
  BayStatus,
  PreflightResult,
  RecorderRunManifest,
  RecorderStillEntry,
  SwapSummary,
  WatchStatusV2,
} from '../lib/watch';
import './hub.css';
import './watch.css';
import '../components/watch/peel.css';

const VIEWS = ['Printer', 'Undersides'] as const;
const PEEL = watch + '?view=peel';

/** `serverMs` is the home server's own clock, so a phone with the wrong time changes nothing. */
type Reading = { at: number; serverMs: number; status: WatchStatusV2 };

/* The example */

// A JSON import knows its words only as strings, so the shared contract is named here.
const DEMO_BAYS = demoTrace.bays as unknown as BayStatus[];
const DEMO_SWAPS = demoTrace.swaps as unknown as SwapSummary;
/** The same rack once Head 2 is loaded all the way. */
const LOADED_BAYS = DEMO_BAYS.map(
  (bay): BayStatus =>
    bay.feed === 'preloaded'
      ? { ...bay, feed: 'loaded', channelState: 'load_finish', filamentDetected: true }
      : bay,
);
/** The made-up print the local server replays in demo mode, and this page shows without one. */
const DEMO_FRAMES: WatchStatusV2[] = demoTrace.frames.map((frame) => ({
  ...frame,
  mode: demoTrace.mode,
  jobName: demoTrace.jobName,
  totalLayers: demoTrace.totalLayers,
  bays: DEMO_BAYS,
  swaps: DEMO_SWAPS,
}));
/** The example opens at layer 28: mid-print, with head 4 at work. */
const MID_PRINT = 2;
/** Start on the example's line: the moment before Layer 1, so nothing has printed yet. */
const HELD_FRAME: WatchStatusV2 = {
  ...DEMO_FRAMES[0],
  state: 'standby',
  layer: 0,
  progressPct: 0,
  activeHead: undefined,
  event: 'Nothing has printed yet.',
};
/** How long Play holds each step. */
const STEP_MS = 2000;
const NO_COLORS = [null, null, null, null];

/* The printer */

const POLL_MS = 2000;
const BOOT_RETRY_MS = 5000;
/** An hour of readings. The receipt sums up what this page saw. */
const KEEP = 1800;

/** `static` has no server to talk to. `example` is one the visitor asked for. */
type Link = 'loading' | 'connecting' | 'static' | 'example' | 'unreachable' | 'auth' | 'connected';

/** When the printer was last read, kept so a reload can still say. */
const LAST_READ = 'drawplate.u1.lastRead';

function lastRead(): number | null {
  try {
    return Number(localStorage.getItem(LAST_READ)) || null;
  } catch {
    return null;
  }
}

/** Polls the home server. It only ever reads, and nothing here sends a command. */
function usePrinter(hasServer: boolean) {
  const [link, update] = useState<Link>('loading');
  const foundServer = useRef(hasServer);
  const [history, record] = useState<Reading[]>([]),
    [trouble, setTrouble] = useState<Trouble | null>(null),
    [gone, setGone] = useState<WatchStatusV2>(),
    [readAt, setReadAt] = useState(lastRead),
    [chosen, choose] = useState(false),
    [session, start] = useState(0);
  const cycle = useConnectionWake(useCallback(() => {
    if (link === 'connected') setTrouble('stale_reading');
  }, [link]));
  useEffect(() => {
    // An example you asked for talks to nothing, so no live reading can leak into it.
    if (chosen) {
      update('example');
      setTrouble(null);
      record([]);
      return;
    }
    let closed = false,
      timer = 0,
      expiry = 0;
    const controller = new AbortController();
    const firstRead = firstReadingWindow();
    const read = (path: string) =>
      fetch('/api/' + path, {
        cache: 'no-store',
        signal: AbortSignal.any([controller.signal, AbortSignal.timeout(3000)]),
      });
    async function poll() {
      try {
        const started = performance.now();
        const res = await read('status');
        if (closed) return;
        if (res.status === 401) {
          clearTimeout(expiry);
          setTrouble(null);
          update('auth');
          record([]);
          return;
        }
        if (!res.ok) throw new Error('No status');
        const status: WatchStatusV2 = await res.json();
        if (closed) return;
        if (!status || !['LIVE', 'RECORDED_DEMO', 'DISCONNECTED'].includes(status.mode))
          throw new Error('Unknown status');
        clearTimeout(expiry);
        if (firstRead(status.connecting)) {
          update('connecting');
          setTrouble(null);
          setGone(undefined);
          record([]);
          timer = window.setTimeout(poll, FIRST_READING_POLL_MS);
          return;
        }
        const reportedAge = readingAgeMs(status.observedAtIso, res.headers);
        const age = reportedAge === null ? null : reportedAge + Math.ceil(performance.now() - started);
        const at = Date.now() - (age ?? 0);
        const problem = status.connecting ? 'stale_reading' : troubleOf(status, true) ??
          (status.mode === 'LIVE' && (age === null || age > FRESH_MS) ? 'stale_reading' : null);
        setTrouble(problem);
        // A reply without a printer behind it is not a reading. It stays out of the history.
        if (problem) setGone(status);
        else {
          setGone(undefined);
          if (status.mode === 'LIVE' && age !== null) {
            // A slow or stalled request must not leave an old green answer on screen.
            expiry = window.setTimeout(() => setTrouble('stale_reading'), FRESH_MS - age + 1);
            setReadAt(at);
            try {
              localStorage.setItem(LAST_READ, String(at));
            } catch {
              // Storage may be unavailable in private browsing.
            }
          }
          record((old) => {
            const before = old.at(-1)?.status;
            if (before?.mode === 'LIVE' && status.mode === 'LIVE' &&
                before.observedAtIso === status.observedAtIso && before.eventTime === status.eventTime)
              return old;
            // Two prints of one file are two histories.
            const same =
              !!before && before.mode === status.mode && sameRun(runOf(before), runOf(status));
            return [
              ...(same ? old : []),
              { at, serverMs: Date.parse(status.observedAtIso ?? '') + (age ?? 0), status },
            ].slice(-KEEP);
          });
        }
      } catch {
        if (!closed) {
          clearTimeout(expiry);
          setTrouble('host_unreachable');
        }
      }
      if (!closed) {
        update('connected');
        timer = window.setTimeout(poll, POLL_MS);
      }
    }
    async function boot() {
      if (onPublicSite()) {
        update('static');
        return;
      }
      let response: { status: number; body?: unknown } | null = null;
      try {
        const res = await read('health');
        response = { status: res.status, body: await res.json().catch(() => null) };
      } catch {
        // Nothing answered.
      }
      if (closed) return;
      const health = classifyHealth(response);
      if (health === 'cockpit') {
        foundServer.current = true;
        await poll();
      } else if (health === 'absent' && !foundServer.current) update('static');
      else {
        update('unreachable');
        setTrouble('host_unreachable');
        timer = window.setTimeout(boot, BOOT_RETRY_MS);
      }
    }
    void boot();
    return () => {
      closed = true;
      controller.abort();
      clearTimeout(timer);
      clearTimeout(expiry);
    };
  }, [session, chosen, cycle]);
  const again = useCallback(() => {
    update('loading');
    choose(false);
    start((n) => n + 1);
  }, []);
  const showExample = useCallback(() => choose(true), []);
  useEffect(() => {
    // The link can answer just after a missing health route, or before Watch is opened.
    if (!hasServer) return;
    foundServer.current = true;
    if (link === 'static') again();
  }, [hasServer, link, again]);
  return { link, history, trouble, gone, readAt, again, showExample };
}

/** Pictures the home server saved of this print, when it keeps any. */
function useRecording(run: string | null | undefined, count: number) {
  const [found, set] = useState<{ run: string; stills: RecorderStillEntry[] }>();
  useEffect(() => {
    if (!run || !count) return;
    const controller = new AbortController();
    fetch(PICTURES.recordingIndex(run), {
      cache: 'no-store',
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(8000)]),
    })
      .then((res) => (res.ok ? (res.json() as Promise<RecorderRunManifest>) : undefined))
      .then((manifest) => {
        if (manifest && !controller.signal.aborted && Array.isArray(manifest.stills))
          set({ run, stills: manifest.stills });
      })
      // Without saved pictures the line still shows the print. There is nothing to say about it.
      .catch(() => undefined);
    return () => controller.abort();
  }, [run, count]);
  return run && found?.run === run ? found : undefined;
}

/* The sliced file */

type Checked = {
  report: U1GcodeVerifyReport;
  receipt: FlightCheckReceipt;
  colors: (string | null)[];
  archiveSha256: string | null;
  /** Studio can send one selected plate from a larger archive. */
  plates: number;
  plate?: number;
  /** The moves themselves, kept so the live view can draw them next to the camera. */
  gcode: Uint8Array;
};
type FileAnswer = { file: File; entry: string | null; checked?: Checked; problem?: FileTrouble; model?: boolean };

/** A message it throws is written for the reader. */
async function readSliced(file: File, entry: string | null): Promise<Checked | 'model'> {
  // One snapshot, so the file cannot change between the steps. It goes to the worker by reference.
  refuseLarge(file.size);
  const buffer = await file.arrayBuffer();
  const archive = new Blob([buffer]);
  const { kind, sha256 } = await drawplateWorker.identifyUpload(archive);
  if (kind === 'project_3mf' || kind === 'stl_binary' || kind === 'stl_ascii') return 'model';
  if (kind !== 'gcode' && kind !== 'sliced_3mf')
    throw new Error('This is not a sliced print. Choose a .gcode.3mf or .gcode from Snapmaker Orca.');
  let gcode = new Uint8Array(buffer),
    plates = 1,
    selected: number | undefined,
    settings: import('../lib/drawplate').CheckOptions = {};
  if (kind === 'sliced_3mf') {
    const info = await drawplateWorker.inspectSliced(archive);
    if (!info.isU1Printer)
      throw new Error(
        `This file was sliced for ${info.printerModel ?? 'another printer'}, not the Snapmaker U1.`,
      );
    const plate = entry ? info.plates.find((p) => p.entryName === entry) : info.plates[0];
    if (!plate) throw new Error('This sliced file has no plate that can be read.');
    selected = plateNumber(plate);
    plates = info.plates.length;
    gcode = new Uint8Array(await drawplateWorker.extractPlate(archive, plate.entryName));
    settings = archiveSettings(info) ?? {};
  }
  const { report, receipt } = await drawplateWorker.verifyReceipt(gcode, settings);
  // Slicers write their settings at the start or the end, never between the moves.
  const text = new TextDecoder();
  const ends = text.decode(gcode.subarray(0, 262144)) + '\n' + text.decode(gcode.subarray(-524288));
  return {
    report,
    receipt,
    colors: fileColorsFrom(ends),
    archiveSha256: kind === 'sliced_3mf' ? (sha256 ?? null) : null,
    plates,
    plate: selected,
    gcode,
  };
}

/** The same answers Studio gives, with the same look. */
function troubleWith(error: unknown, bytes: number): FileTrouble {
  if (readFailure(error, bytes) === 'large')
    return { state: 'incomplete', title: 'This print is too large to check here', text: LARGE_FILE };
  if (isEngineFailure(error))
    return { state: 'incomplete', title: 'The file checker stopped', text: 'Reload this page and try again.' };
  const said = error instanceof Error && /^This /.test(error.message) ? error.message : undefined;
  if (said?.startsWith('This file was sliced for'))
    return { state: 'fail', title: 'Made for another printer', text: said };
  return {
    state: 'unreadable',
    title: "We can't check this file",
    text: said ?? 'Check the nozzle and filament settings in Snapmaker Orca, then export the sliced file again.',
  };
}

function useSliced(file: File | undefined, entry: string | null): FileAnswer | undefined {
  const [answer, set] = useState<FileAnswer>();
  useEffect(() => {
    if (!file) return;
    let stale = false;
    readSliced(file, entry).then(
      (found) => {
        if (!stale) set(found === 'model' ? { file, entry, model: true } : { file, entry, checked: found });
      },
      (error: unknown) => {
        const problem = troubleWith(error, file.size);
        if (!stale) set({ file, entry, problem });
      },
    );
    return () => {
      stale = true;
    };
  }, [file, entry]);
  if (!file) return undefined;
  return answer?.file === file && answer.entry === entry ? answer : { file, entry };
}

/** The heads somebody has looked at. A new file or a new spool makes them look again. */
function useConfirmed(answer: FileAnswer | undefined, bays: BayStatus[] | undefined, offline: boolean) {
  // The file is held by identity. Two files can share a name, a size and a date.
  const [looked, set] = useState<{ answer?: FileAnswer; keys: Record<number, string> }>({ keys: {} });
  const keys = !offline && looked.answer === answer ? stillConfirmed(looked.keys, bays) : {};
  // Forget a changed reading permanently. A later, identical reading could be a new spool.
  useEffect(() => {
    if (Object.keys(keys).length !== Object.keys(looked.keys).length)
      set({ answer, keys });
  }, [answer, bays, offline, looked]);
  return {
    confirmed: Object.keys(keys).map(Number),
    confirm: (head: number, on: boolean) => {
      const key = on && !offline && spoolKey(bays?.find((b) => b.head === head));
      const next = { ...keys };
      if (key) next[head] = key;
      else delete next[head];
      set({ answer, keys: next });
    },
  };
}

/* Words */

const JOB_WORDS: Record<string, string> = {
  printing: 'Printing',
  paused: 'Paused',
  complete: 'Finished',
  standby: 'Not printing',
  // The printer reports this one with the British spelling.
  cancelled: 'Canceled',
  canceled: 'Canceled',
  error: 'Stopped with an error',
};
const jobState = (state: string) =>
  JOB_WORDS[state] ?? state.charAt(0).toUpperCase() + state.slice(1);

/** How far along a reading says it is, from 0 to 100, or null when it does not say. */
function knownProgress({ progressPct, layer, totalLayers }: WatchStatusV2): number | null {
  return progressPct ?? (totalLayers && layer != null ? (100 * layer) / totalLayers : null);
}

/** Where to draw it on the timeline. */
const progressOf = (status: WatchStatusV2): number => knownProgress(status) ?? 0;

function swapMarks(readings: WatchStatusV2[]): SwapMark[] {
  const last = readings[readings.length - 1];
  const events = last?.swaps?.events;
  const words = (head: number, layer?: number) =>
    (layer ? `Layer ${layer}: ` : '') + `Head ${head} takes over`;
  if (events?.length && last.totalLayers) {
    const total = last.totalLayers;
    return events.map(({ to, layer }) => ({
      at: (100 * layer) / total,
      head: to,
      text: words(to, layer),
    }));
  }
  return readings.flatMap((status, i) => {
    const head = status.activeHead;
    return i && head && head !== readings[i - 1].activeHead
      ? [{ at: progressOf(status), head, text: words(head, status.layer) }]
      : [];
  });
}

function pauseSpans(status: WatchStatusV2 | undefined): PauseSpan[] {
  const total = status?.totalLayers,
    elapsed = status?.job?.totalS;
  if (!status || !total) return [];
  return (status.pauses ?? []).map(({ startS, endS, layer, reason }) => {
    const from = (100 * layer) / total;
    const long = Math.max(0, (endS ?? elapsed ?? startS) - startS);
    const minutes = Math.round(long / 60);
    return {
      from,
      to: from + (elapsed ? (progressOf(status) * long) / elapsed : 0),
      text:
        `Paused at layer ${layer}` +
        (endS == null ? '' : minutes ? ` for ${minutes} min` : ' for less than a minute') +
        (reason ? `, ${reason}` : ''),
    };
  });
}

/* Under the monitor */

/** One plain line about the print. It never covers the picture. */
function StatusLine({ status, waiting }: { status: WatchStatusV2; waiting?: boolean }) {
  const { state, layer, totalLayers, activeHead } = status;
  const head = status.heads?.find((h) => h.head === activeHead);
  // The example's Start is the moment before the print, so it has no layer and no progress yet.
  if (waiting)
    return (
      <div className="monitor-status">
        <strong>Ready to start</strong>
        {!!totalLayers && <span className="number">{totalLayers} layers</span>}
        {status.jobName && <span className="monitor-job mono muted">{status.jobName}</span>}
      </div>
    );
  return (
    <div className="monitor-status">
      {state && <strong>{jobState(state)}</strong>}
      {!!totalLayers && layer != null && (
        <span className="number">
          Layer {layer} of {totalLayers}
        </span>
      )}
      {knownProgress(status) !== null && (
        <span className="number">{Math.round(progressOf(status))}%</span>
      )}
      {state === 'printing' && layer == null && <span className="muted">Layer unknown</span>}
      {head && (
        <span className="number">
          Head {head.head}
          {head.tempC != null && ` at ${Math.round(head.tempC)} °C`}
        </span>
      )}
      {status.jobName && <span className="monitor-job mono muted">{status.jobName}</span>}
    </div>
  );
}

/* The answer */

export function Answer({
  answer,
  result,
  report = answer?.checked?.report,
  example,
  held: atStart,
  forgotten,
  choose,
  openInStudio,
}: {
  /** The visitor's own file, once there is one. */
  answer?: FileAnswer;
  result?: PreflightResult;
  /** The check behind `result`. The demo has one of its own before there is a file. */
  report?: U1GcodeVerifyReport;
  example: boolean;
  /** The example is stepped back to the moment before Layer 1. */
  held: boolean;
  forgotten: boolean;
  choose: (file: File) => void;
  openInStudio: (file: File) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  const held = result?.heads.filter((h) => h.tone === 'hold') ?? [];
  const short = held.some((h) => /only preloaded/.test(h.headline));
  const { file, checked, problem, model } = answer ?? {};
  // A problem in your own file is true whatever printer it is set beside.
  const fault = checked && result ? fileProblem(checked.report) : null;
  // A made-up printer says nothing about a real one, so its answer says that it is a demo.
  const made = example && !!result && !problem && !model && !fault;
  const several = !!checked && checked.plates > 1;
  const state = problem
    ? problem.state
    : model
      ? 'incomplete'
      : result && report
        ? answerState(report, result, checked?.plates)
        : file
          ? 'checking'
          : undefined;
  const notes = state === 'notes' && report && result ? answerNotes(report, result, checked) : [];
  const title = problem
    ? problem.title
    : model
      ? 'This is a 3D model'
      : result
        ? made
          ? `Demo: ${result.headline}`
          : result.headline
        : file
          ? 'Checking your file'
          : 'Loaded for this file?';
  const text = problem
    ? problem.text
    : model
      ? 'Slice it in Snapmaker Orca first, then bring the sliced file here.'
      : !result
        ? file
          ? 'Drawplate is reading every line of it.'
          : forgotten
            ? 'The page was reloaded, so choose your file again.'
            : 'Choose the file you are about to print. Drawplate compares it with what is really at each nozzle.'
        : fault
          ? fault
          : made
          ? 'Compared with a made-up printer, not your U1.'
          : result.go
          ? several
            ? `Each head used on Plate ${checked.plate} reports filament at the nozzle.`
            : 'Every head this file uses has filament at the nozzle.'
          : result.jobHoldReason
            ? 'Drawplate will check again when that changes.'
            : short
              ? 'Filament stopped short of the nozzle, so a print started now can pause for runout. Finish loading it on the touchscreen.'
              : 'Look at the marked heads before you print.';
  const studio = (look: string) => file && (
    <button type="button" className={look} onClick={() => openInStudio(file)}>
      {several ? 'Review plates' : 'Open in Studio'}
    </button>
  );
  return (
    <section className="load-answer" aria-labelledby="load-title" aria-busy={state === 'checking'} data-state={state}>
      <AnswerHead
        state={state}
        word={model ? 'Not sliced yet' : state === 'printer' && /busy/.test(title) ? 'Printer busy' : undefined}
      >
        <h2 id="load-title" aria-live="polite">
          {title.replace(/(Head|Plate) (?=\d)/g, '$1\u00a0')}
        </h2>
        <p>{text}</p>
        {notes.length > 0 && <p className="answer-note">{notes[0]}</p>}
        {several && state !== 'notes' && (
          <p className="small">
            <strong>Only Plate {checked.plate} was compared.</strong> Choose another plate in Studio
            to check its spools.
          </p>
        )}
        {notes.length > 1 && (
          <p className="small">
            Studio shows {notes.length === 2 ? '1 more note' : `${notes.length - 1} more notes`}.
          </p>
        )}
        {file && <p className="mono small muted">{file.name}</p>}
      </AnswerHead>
      <div className="load-actions">
        {/* A file that cannot be printed yet is dealt with in Studio, so that leads. */}
        {(fault || model) && file && studio('btn btn-primary')}
        <button
          type="button"
          className={(fault || model) && file ? 'btn btn-raised' : 'btn btn-primary'}
          onClick={() => input.current?.click()}
        >
          {file ? 'Choose another file' : 'Choose sliced file'}
        </button>
        {!fault && !model && (several || (file && notes.length > 1)) && studio('btn btn-raised')}
        <input
          type="file"
          hidden
          ref={input}
          accept=".3mf,.gcode,.gco,.g"
          aria-label="Choose a sliced file"
          onChange={(e) => {
            const next = e.target.files?.[0];
            if (next) choose(next);
            e.target.value = '';
          }}
        />
      </div>
      {example && (
        <p className="small muted">
          {file && (fault || !result)
            ? 'This is about your file. The printer view on this page is still the demo.'
            : file
            ? 'Compared with the demo printer below, not with yours.'
            : result?.go && !atStart
              ? 'Demo 4-head run in progress (0.6 mm nozzle profile). Drag to Start to see the check before printing.'
              : 'Pre-print check right before Layer 1 of the demo print.'}
        </p>
      )}
    </section>
  );
}

/* Temperatures and events */

const tempOf = (status: WatchStatusV2, id: number) =>
  status.heads?.find((head) => head.head === id)?.tempC;

// Smooth only the drawn curve of the example. The readings themselves are not changed.
function recordedCurve(temps: number[], frameCount: number) {
  const step = 300 / (frameCount - 1);
  const samples = [{ x: 0, temp: temps[0] }];
  // One reading still has to be seen, so it gets a short dash.
  if (temps.length === 1) samples.push({ x: 4, temp: temps[0] });
  for (let i = 0; i < temps.length - 1; i++) {
    for (let j = 1; j <= 4; j++) {
      const t = j / 4;
      samples.push({
        x: step * (i + t),
        temp: temps[i] + (temps[i + 1] - temps[i]) * t * t * (3 - 2 * t),
      });
    }
  }
  return samples;
}

function TempChart({
  id,
  history,
  trace,
}: {
  id: number;
  history: Reading[];
  /** The whole example, when this is one. It keeps the scale still while you move through it. */
  trace?: WatchStatusV2[];
}) {
  const end = history.at(-1)?.at ?? 0;
  const readings = history.flatMap(({ at, status }) => {
    const temp = tempOf(status, id);
    return temp == null || (!trace && end - at > 90000) ? [] : [{ at, temp }];
  });
  if (!readings.length) return null;
  const temps = readings.map((r) => r.temp);
  const whole = trace?.flatMap((frame) => tempOf(frame, id) ?? []) ?? temps;
  const min = Math.min(...whole) - 1,
    max = Math.max(...whole) + 1;
  const y = (temp: number) => 60 - (56 * (temp - min)) / (max - min);
  const samples = trace
    ? recordedCurve(temps, trace.length)
    : readings.map(({ at, temp }) => ({ x: 300 - (end - at) / 300, temp }));
  const material = history.at(-1)?.status.heads?.find((head) => head.head === id)?.material;
  // What the left and right edges of the drawing stand for.
  const edges = trace
    ? ['Layer ' + trace[0].layer, 'Layer ' + trace[trace.length - 1].layer]
    : ['90 s ago', 'Now'];
  return (
    <figure className="temp-chart">
      <figcaption className="temp-name">
        <HeadSwatch index={id - 1} />
        <strong>Head {id}</strong>
        {material && !material.startsWith('Unknown') && <span className="muted">{material}</span>}
        <span className="temp-now number">{Math.round(temps[temps.length - 1])} °C</span>
      </figcaption>
      <svg
        width="100%"
        height="64"
        viewBox="0 0 300 64"
        preserveAspectRatio="none"
        role="img"
        aria-label={
          trace
            ? `Head ${id} temperature in the demo print so far`
            : `Head ${id} temperature over the last 90 seconds`
        }
      >
        <path d="M0 63.5H300" stroke="var(--line)" />
        <polyline
          className={'temp-line-' + id}
          fill="none"
          strokeWidth="2.5"
          vectorEffect="non-scaling-stroke"
          points={samples.map((s) => s.x + ',' + y(s.temp)).join(' ')}
        />
      </svg>
      <p className="temp-axis" aria-hidden="true">
        <span>{edges[0]}</span>
        <span>{edges[1]}</span>
      </p>
    </figure>
  );
}

function Temperatures({ history, trace }: { history: Reading[]; trace?: WatchStatusV2[] }) {
  const status = history.at(-1)?.status;
  const events = history
    .filter(({ status: s }, i) => {
      const prev = history[i - 1]?.status;
      return (
        (s.event && s.event !== prev?.event) || (s.activeHead && s.activeHead !== prev?.activeHead)
      );
    })
    .slice(-5)
    .reverse();
  return (
    <>
      {status?.bedTempC != null && (
        <p className="number">
          <strong>Bed {Math.round(status.bedTempC)} °C</strong>
          {!!status.bedTargetC && (
            <span className="muted">, set to {Math.round(status.bedTargetC)} °C</span>
          )}
        </p>
      )}
      <div className="temp-charts">
        {[1, 2, 3, 4].map((id) => (
          <TempChart key={id} id={id} history={history} trace={trace} />
        ))}
      </div>
      {events.length ? (
        <ul className="rows" aria-label="What happened">
          {events.map(({ at, status: s }, i) => (
            <li key={at + '-' + i} className="event-row">
              {s.layer != null && <strong className="number">Layer {s.layer}</strong>}
              {/* The layer has its own column, so it is not said twice. */}
              <span>
                {s.event?.replace(/^Layer \d+: /, '') || 'Head ' + s.activeHead + ' took over'}
              </span>
            </li>
          ))}
        </ul>
      ) : (
        <p>Nothing yet. Head changes will show up here.</p>
      )}
    </>
  );
}

/* Connecting */

const EXAMPLE_IP = '192.168.1.50';
const REACH = ['This computer', 'Home Wi-Fi'] as const;

/** A full IPv4 address, or a .local name. Nothing else goes into a command someone will paste. */
function isPrinterAddress(value: string) {
  return /^(\d{1,3}\.){3}\d{1,3}$/.test(value)
    ? value.split('.').every((part) => Number(part) <= 255)
    : /^[a-z0-9-]+(\.[a-z0-9-]+)*\.local$/i.test(value);
}

function Connect() {
  const [ip, setIp] = useState(''),
    [reach, setReach] = useState<(typeof REACH)[number]>(REACH[0]);
  const shared = reach === REACH[1];
  const address = ip.trim();
  const ipReady = isPrinterAddress(address);
  // Why the command cannot be copied yet. Empty once it can.
  const blocker = ipReady
    ? ''
    : address
      ? 'Enter the whole IP address, like ' + EXAMPLE_IP + ', to enable copy.'
      : "Enter your printer's IP address to enable copy.";
  const run = `node cockpit/server.mjs --printer ${ipReady ? address : EXAMPLE_IP}`;
  // The command asks for the PIN, so none is ever written into it or into the shell history.
  const command = shared
    ? `printf 'PIN, 8 or more characters: '; read -rs DRAWPLATE_PIN; echo; export DRAWPLATE_PIN; ${run} --host 0.0.0.0`
    : run;
  return (
    <div className="connect-grid">
      <div className="stack">
        <label className="field">
          Printer IP address
          <input
            type="text"
            placeholder={EXAMPLE_IP}
            spellCheck={false}
            autoComplete="off"
            value={ip}
            onChange={(e) => setIp(e.target.value)}
          />
        </label>
        <p className="small muted">
          {address && !ipReady
            ? 'Type the whole address, like ' + EXAMPLE_IP + '.'
            : "On your printer's screen, under network settings."}
        </p>
        <div className="reach">
          <Segments label="Who can watch" items={REACH} value={reach} set={setReach} />
        </div>
        {shared && (
          <p className="small muted">
            The command asks for a PIN when it runs. Use at least 8 characters and keep it private. It
            is written for macOS and Linux. On Windows, set DRAWPLATE_PIN first.
          </p>
        )}
      </div>
      <div className="stack">
        <p>
          On a computer at home that stays on, with Node.js 20, build Drawplate once and run this in
          its folder. It can read your printer and never control it.
        </p>
        <div className="copy-line">
          <code>{command}</code>
          {!blocker ? (
            <Copy key={command} className="btn btn-raised" value={command} label="Copy command" />
          ) : (
            <button
              type="button"
              className="btn btn-raised"
              disabled
              aria-describedby="copy-blocker"
            >
              Copy command
            </button>
          )}
        </div>
        {blocker && (
          <p className="small" id="copy-blocker">
            <strong>{blocker}</strong>
          </p>
        )}
        <p className="small muted">
          {shared
            ? "On your phone, open port 7894 at that computer's own address and add /watch. It uses plain HTTP, so only do this on a network you trust."
            : 'Then open the address it prints. This page will show your own printer.'}
        </p>
        {REPO_PUBLIC && (
          <div className="actions">
            <RepoLink className="btn btn-raised" path="#readme">
              Steps on GitHub
            </RepoLink>
          </div>
        )}
      </div>
    </div>
  );
}

function PinForm({ done }: { done: () => void }) {
  const [error, fail] = useState('');
  const [checking, setChecking] = useState(false);
  return (
    <form
      className="stack pin"
      onSubmit={async (e) => {
        e.preventDefault();
        if (checking) return;
        const pin = String(new FormData(e.currentTarget).get('pin') ?? '');
        setChecking(true);
        fail('');
        try {
          const res = await fetch('/auth', {
            method: 'POST',
            body: new URLSearchParams({ pin }),
            signal: AbortSignal.timeout(8000),
          });
          if (res.ok) return done();
          fail(
            res.status === 429
              ? 'Too many tries. Wait a few minutes, then try again.'
              : res.status === 401 || res.status === 403
                ? "That PIN didn't work. Check it and try again."
                : 'Drawplate could not check the PIN. Try again.',
          );
        } catch {
          fail('No reply from Drawplate. Check the connection and try again.');
        } finally {
          setChecking(false);
        }
      }}
    >
      <h2 className="card-title">Enter your PIN to watch</h2>
      <p className="muted">
        Use the PIN you chose when you started Drawplate on your home computer.
      </p>
      <label className="field">
        PIN
        <input type="password" name="pin" required disabled={checking} autoComplete="current-password" />
      </label>
      <div className="actions">
        {checking ? <U1Activity compact label="Checking your PIN" /> : (
          <button className="btn btn-primary" type="submit">
            Watch my printer
          </button>
        )}
      </div>
      {error && (
        <p role="alert" className="fault">
          {error}
        </p>
      )}
    </form>
  );
}

/* The page */

export default function WatchPage({ nav, route }: { nav: Navigation; route: Route }) {
  const peel = route.query.get('view') === 'peel';
  const controls = useU1Link();
  const printer = usePrinter(controls.hasServer);
  const { link, history, gone, readAt } = printer;
  const watching = link === 'connected' || link === 'connecting';
  const turnedOff = watching && controls.badgeState === 'off';
  const connecting = watching && !turnedOff &&
    (link === 'connecting' || controls.badgeState === 'connecting');
  const linkTrouble = watching && controls.hasServer && controls.badgeState === 'offline'
    ? controls.trouble : null;
  const trouble = turnedOff ? 'user_disconnected' : connecting ? null : printer.trouble ?? linkTrouble;
  const offline = trouble !== null;
  const latest = history.at(-1);
  // The example is stepped through here, not at the server's pace, so it opens mid-print.
  const example =
    link === 'static' ||
    link === 'example' ||
    (!offline && latest?.status.mode === 'RECORDED_DEMO');
  const entry = route.query.get('plate');
  const answer = useSliced(route.file, entry);
  const [dropped, drop] = useState<File[]>();
  const [peelExample, setPeelExample] = useState(false);

  const pill =
    trouble === 'access_denied'
      ? 'Access denied'
      : trouble === 'stale_reading'
        ? 'Waiting for U1'
        : trouble === 'user_disconnected'
          ? 'Disconnected'
          : offline
            ? 'Offline'
            : example && 'Demo';

  const live = example || offline || connecting ? undefined : latest?.status;
  const job = useMemo<PeelJob>(
    () => ({
      gcode: {
        receipt: answer?.checked?.receipt ?? null,
        archiveSha256: answer?.checked?.archiveSha256 ?? null,
      },
      binding: bindFile(answer?.checked && answer.file, live),
      // The example's readings only ever go with the example's surfaces.
      telemetry: telemetryFrom(
        !example ? history.map((r) => r.status) : peelExample ? DEMO_FRAMES : [],
      ),
    }),
    [answer?.checked, answer?.file, live, example, history, peelExample],
  );
  const camera = live?.mode === 'LIVE' && !offline ? live.camera : undefined;

  /** Undersides draws its own headline, so it gets the switch to put beside it. */
  const views = (
    <Segments
      label="View"
      visibleLabel="View:"
      items={VIEWS}
      value={peel ? 'Undersides' : 'Printer'}
      set={(view) => {
        const next = view === 'Undersides' ? PEEL : watch;
        const query = entry ? (view === 'Undersides' ? '&' : '?') + 'plate=' + encodeURIComponent(entry) : '';
        nav.go(next + query, route.file);
      }}
    />
  );

  return (
    <div className="watch-page">
      {peel ? (
        <DropZone
          many
          open={(_, all) => drop(all)}
          title="Drop one or two photos, or a receipt"
          note="Everything is measured on this computer and goes nowhere else."
        />
      ) : (
        <DropZone
          open={(file) => nav.go(watch, file)}
          title="Drop the sliced file you want to print"
        />
      )}
      <SiteHeader nav={nav} page="watch" example={example && !peel} />
      <main className="wrap hub watch">
        {!peel && (
          <div className="page-head">
            <div className="watch-title">
              <h1>Watch your U1</h1>
              {pill && (
                <span className={'pill' + (offline ? ' pill-warn' : '')} role="status">
                  {pill}
                </span>
              )}
            </div>
            {views}
          </div>
        )}
        {/* Nothing about a real print appears on the example. */}
        {!peel && !example && <SentinelBar />}
        {!peel && (link === 'unreachable' || (watching && offline)) && (
          <div className="notice" role="alert" data-verdict="printer">
            <VerdictBadge state="printer" word="No live reading" />
            <div className="stack tight">
              {trouble === 'stale_reading' ? (
                <U1Activity compact label={`Waiting for your U1. ${lastReadWords(readAt)}`} />
              ) : (
                <p>{TROUBLE_WORDS[trouble ?? 'host_unreachable']} {lastReadWords(readAt)}</p>
              )}
              {link === 'unreachable' && (
                <div className="actions">
                  <button type="button" className="btn btn-raised" onClick={printer.again}>
                    Try again
                  </button>
                  <button type="button" className="btn btn-quiet" onClick={printer.showExample}>
                    Show the demo
                  </button>
                </div>
              )}
            </div>
          </div>
        )}
        {!peel && link === 'example' && (
          <div className="notice" role="status">
            <p>This is the built-in demo. It is not your U1 and nothing here comes from it.</p>
            <button type="button" className="btn btn-raised" onClick={printer.again}>
              Back to my U1
            </button>
          </div>
        )}
        {peel ? (
          <PeelLab
            views={views}
            job={job}
            canCapture={canCaptureCamera(camera)}
            dropped={dropped}
            setExample={setPeelExample}
          />
        ) : link === 'loading' ? (
          <U1Activity compact label="Looking for your printer" />
        ) : connecting ? (
          <U1Activity compact label="Waiting for the first reading" />
        ) : link === 'auth' ? (
          <PinForm done={printer.again} />
        ) : (
          <WatchView
            nav={nav}
            connected={link === 'connected'}
            forgotten={route.forgotten}
            example={example}
            trouble={trouble}
            gone={gone}
            history={history}
            answer={answer}
          />
        )}
      </main>
      <SiteFooter />
    </div>
  );
}

function WatchView({
  nav,
  connected,
  forgotten,
  example,
  trouble,
  gone,
  history,
  answer,
}: {
  nav: Navigation;
  /** The home server is answering this page. */
  connected: boolean;
  forgotten: boolean;
  example: boolean;
  /** Which part of the way to the printer is down, when one is. */
  trouble: Trouble | null;
  /** The last reply that had no printer behind it. */
  gone?: WatchStatusV2;
  history: Reading[];
  answer?: FileAnswer;
}) {
  const offline = trouble !== null;
  const sample = useSamplePrint(example);
  const [position, seek] = useState(MID_PRINT),
    [playing, play] = useState(false),
    [loaded, setLoaded] = useState<boolean | undefined>(undefined),
    [captured, showCaptured] = useState(false),
    [picked, pickStill] = useState<string>();
  const end = DEMO_FRAMES.length - 1;
  useEffect(() => {
    if (!playing || !example) return;
    if (position >= end) {
      play(false);
      return;
    }
    const timer = setTimeout(() => seek(position + 1), STEP_MS);
    return () => clearTimeout(timer);
  }, [playing, position, end, example]);

  const latest = history.at(-1);
  const waiting = example && position === 0;
  const status = !example ? latest?.status : waiting ? HELD_FRAME : DEMO_FRAMES[position];
  const readings: Reading[] = example
    ? (waiting ? [HELD_FRAME] : DEMO_FRAMES.slice(0, position + 1)).map((s, i) => ({
        at: i * STEP_MS,
        serverMs: i * STEP_MS,
        status: s,
      }))
    : history;

  /* What is loaded, compared with the file. Mid-print frames default to loaded unless toggled. */
  const exampleLoaded = loaded ?? position > 0;
  const bays = example
    ? exampleLoaded
      ? LOADED_BAYS
      : DEMO_BAYS
    : (gone?.bays ?? latest?.status.bays);
  const { confirmed, confirm } = useConfirmed(answer, bays, offline);
  const own = answer?.checked;
  const report = own?.report ?? (example && !answer ? sample.data?.meta.report : undefined);
  // The example's own remarks must not call a print safe beside a fault in the visitor's file.
  const hush = example && !!own && !!fileProblem(own.report);
  const result =
    report &&
    (example
      ? evaluatePreflight(
          report,
          own?.colors ?? NO_COLORS,
          // The moment before the example print started.
          { mode: demoTrace.mode, observedAtIso: new Date(0).toISOString(), state: 'standby', bays },
          confirmed,
          0,
          own,
        )
      : evaluatePreflight(
          report,
          own?.colors ?? NO_COLORS,
          offline ? null : latest?.status,
          confirmed,
          latest?.serverMs ?? 0,
          own,
        ));

  /* The line under the picture */
  const recorder = example ? undefined : latest?.status.recorder;
  const recording = useRecording(recorder?.run, recorder?.stills ?? 0);
  const total = status?.totalLayers ?? 0;
  const now = status ? progressOf(status) : 0;
  const stills = total ? (recording?.stills ?? []) : [];
  const stops: Stop[] = example
    ? DEMO_FRAMES.map((frame, i) => ({
        at: i ? progressOf(frame) : 0,
        words:
          (i ? `Layer ${frame.layer} of ${frame.totalLayers}` : 'Ready to start') +
          `, step ${i + 1} of ${DEMO_FRAMES.length}`,
      }))
    : stills.length
      ? [
          ...stills.map((s) => ({ at: (100 * s.layer) / total, words: `Picture from layer ${s.layer}` })),
          { at: now, words: 'Now' },
        ]
      : [];
  const shown = stills.findIndex((s) => s.file === picked);
  const still = recording && shown >= 0 ? stills[shown] : undefined;
  const marks = useMemo(
    () => swapMarks(example ? DEMO_FRAMES : history.map((r) => r.status)),
    [example, history],
  );

  // When the two columns stack, keep a file's answer and confirmations together, ahead
  // of the camera. The DOM and tab order agree, and the monitor itself never moves.
  // The demo has no print to watch, so there the answer and its button come first as well.
  const [narrow, setNarrow] = useState(() => window.matchMedia('(max-width: 1023px)').matches);
  useEffect(() => {
    const screen = window.matchMedia('(max-width: 1023px)');
    const update = () => setNarrow(screen.matches);
    screen.addEventListener('change', update);
    return () => screen.removeEventListener('change', update);
  }, []);
  const fileFirst = narrow && !!answer;
  const answerFirst = fileFirst || (narrow && example);
  const comparison = (
    <Answer
      answer={answer}
      result={result}
      report={report}
      example={example}
      held={waiting}
      forgotten={forgotten}
      choose={(file) => nav.go(watch, file)}
      openInStudio={(file) => nav.go(app, file)}
    />
  );
  const rack = (
    <BayRack
      bays={example && captured ? CAPTURED_BAYS : bays}
      // The file was checked against the rack above, not against the captured one.
      result={example && captured ? undefined : result}
      stale={offline && !example}
      confirm={confirm}
      preview={
        example
          ? {
              view: captured ? 'Real U1' : exampleLoaded ? 'Loaded' : 'Before loading',
              setView: (view) => {
                if (view === 'Real U1') {
                  showCaptured(true);
                } else {
                  showCaptured(false);
                  setLoaded(view === 'Loaded');
                }
              },
            }
          : undefined
      }
    />
  );

  return (
    <>
      {answerFirst && comparison}
      {fileFirst && rack}
      <div className="watch-stage">
        <div className="watch-screen">
          <Monitor
            example={example}
            status={status}
            sample={sample}
            print={
              !example && own && answer
                ? {
                    gcode: own.gcode,
                    name: answer.file.name,
                    matches: bindFile(answer.file, latest?.status).level !== 'none',
                  }
                : undefined
            }
            stopped={trouble ? 'No live picture' : undefined}
            still={
              still && recording
                ? {
                    url: PICTURES.recording(recording.run) + '/' + encodeURIComponent(still.file),
                    layer: still.layer,
                  }
                : undefined
            }
          />
          {status && !offline && (
            <>
              <StatusLine status={status} waiting={waiting} />
              <Timeline
                position={now}
                marks={marks}
                pauses={pauseSpans(status)}
                stops={stops}
                index={example ? position : shown >= 0 ? shown : stops.length - 1}
                pick={(i) => {
                  if (example) {
                    play(false);
                    seek(i);
                  } else pickStill(stills[i]?.file);
                }}
                ends={['Start', total ? `Layer ${total}` : 'End']}
                summary={swapWords(status.swaps, example)}
                play={
                  example && (
                    <Play
                      playing={playing}
                      toggle={() => {
                        if (!playing && position >= end) seek(0);
                        play(!playing);
                      }}
                    />
                  )
                }
              >
                {still ? (
                  <p>
                    Saved picture from layer {still.layer}.{' '}
                    <button type="button" className="text-link" onClick={() => pickStill(undefined)}>
                      Back to now
                    </button>
                  </p>
                ) : (
                  !hush && status.event && <p>{status.event}</p>
                )}
              </Timeline>
            </>
          )}
        </div>
        <div className="watch-aside">
          {!answerFirst && comparison}
          {!offline && (
            <HardwareTelemetryStack
              connected={connected}
              example={example}
              swaps={example ? undefined : status?.swaps}
            />
          )}
        </div>
      </div>
      {!fileFirst && rack}
      {['complete', 'cancelled', 'error'].includes(status?.state ?? '') && (
        <PrintReceiptCard key={status?.job?.file ?? status?.jobName} data={cardFromLive(status)} />
      )}
      <div className="watch-more">
        {!offline && readings.length > 0 && (
          <Disclosure label="Temperatures and events">
            <Temperatures
              history={
                hush
                  ? readings.map((r) => ({ ...r, status: { ...r.status, event: undefined } }))
                  : readings
              }
              trace={example ? DEMO_FRAMES : undefined}
            />
          </Disclosure>
        )}
        {example && (
          <Disclosure label="Connect my U1">
            <Connect />
          </Disclosure>
        )}
      </div>
    </>
  );
}
