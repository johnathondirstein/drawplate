import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import demoTrace from '../../../cockpit/demo/recorded-four-head.json';
import {
  Copy,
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
import { BayRack, HeadFacts } from '../components/watch/BayRack';
import { answerNotes, answerState, type FileTrouble } from '../components/watch/answerState';
import { fileProblem } from '../components/watch/fileProblem';
import { AnswerHead } from '../components/studio/VerdictBadge';
import { U1Activity } from '../components/U1Activity';
import { plateNumber } from '../components/studio/PlatePicker';
import { HardwareTelemetryStack, ShiftAlert, useHealth } from '../components/watch/HardwareTelemetryStack';
import { SentinelBar } from '../components/link/SentinelBar';
import { HowMeasured } from '../components/watch/HowMeasured';
import { joins, momentsOf, type Moment } from '../components/watch/moments';
import { Monitor, PICTURES, useSamplePrint } from '../components/watch/Monitor';
import { PeelLab, type PeelJob } from '../components/watch/PeelLab';
import { ResumeShift, SwapTimes } from '../components/watch/RealPrints';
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
  detectPairSystem,
  isPrinterAddress,
  PAIR_COMMANDS,
  type PairSystem,
  watchCommand,
} from '../lib/basics';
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
import { reviewNotes } from '../lib/plateChecks';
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
/** The example rests at layer 28, with head 4 at work. */
const REST = { layer: 28, head: 4 };
/** Start on the example's line: the moment before Layer 1, so nothing has printed yet. */
const HELD_FRAME: WatchStatusV2 = {
  ...DEMO_FRAMES[0],
  state: 'standby',
  layer: 0,
  progressPct: 0,
  activeHead: undefined,
  event: 'Nothing has printed yet.',
};
/** How long Play holds each step, and how fast the print grows by itself when the page opens. */
const STEP_MS = 110;
const OPENING_MS = 55;
const NO_COLORS = [null, null, null, null];

/** What the example's printer would say at this moment. The layer and the head are the file's own. */
function demoStatus(moment: Moment | undefined, last: boolean): WatchStatusV2 {
  if (!moment?.layer) return HELD_FRAME;
  if (last) return DEMO_FRAMES[DEMO_FRAMES.length - 1];
  const frame = DEMO_FRAMES.filter((f) => f.state === 'printing' && (f.layer ?? 0) <= moment.layer).at(-1) ?? DEMO_FRAMES[0];
  return {
    ...frame,
    layer: moment.layer,
    progressPct: moment.at,
    activeHead: moment.head,
    event: undefined,
  };
}

/** The example's readings up to a moment. One that names a head the file does not print with there says nothing about heads. */
function demoReadings(moments: Moment[], { layer = 0, state }: WatchStatusV2): WatchStatusV2[] {
  const prints = (at?: number | null, head?: number | null) =>
    !head || moments.some((m) => m.layer === at && m.head === head);
  const seen = DEMO_FRAMES.filter((f) => (f.layer ?? 0) <= (layer ?? 0) && (f.state !== 'complete' || state === 'complete'));
  return (seen.length ? seen : [HELD_FRAME]).map((f) =>
    prints(f.layer, f.activeHead) ? f : { ...f, activeHead: undefined, event: undefined },
  );
}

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

/** The headline says it, so nobody has to look for it. */
function headline(trouble: Trouble | null, status: WatchStatusV2 | undefined): string {
  if (trouble)
    return {
      host_unreachable: 'Your computer is not answering',
      printer_unreachable: 'Your U1 is not answering',
      access_denied: 'No access to your U1',
      stale_reading: 'Waiting for your U1',
      user_disconnected: 'Disconnected from your U1',
    }[trouble];
  switch (status?.state) {
    case 'printing':
      return 'Your U1 is printing';
    case 'paused':
      return 'Your U1 is paused';
    case 'complete':
      return 'Your print is finished';
    case 'cancelled':
    case 'canceled':
      return 'Your print was canceled';
    case 'error':
      return 'Your U1 stopped with an error';
    default:
      return 'Your U1 is not printing';
  }
}

/** One plain line about the print. It never covers the picture. */
function StatusLine({ status, example }: { status: WatchStatusV2; example: boolean }) {
  const { state, layer, totalLayers, activeHead } = status;
  const head = status.heads?.find((h) => h.head === activeHead);
  if (example)
    return (
      <p className="monitor-status number">
        <strong>Demo</strong>
        <span>
          {!layer
            ? `Nothing printed yet, ${totalLayers} layers to go`
            : state === 'complete'
              ? `Finished, ${totalLayers} layers`
              : `Layer ${layer} of ${totalLayers}, Head ${activeHead}`}
        </span>
      </p>
    );
  return (
    <p className="monitor-status number">
      {!!totalLayers && layer != null && (
        <strong>
          Layer {layer} of {totalLayers}
        </strong>
      )}
      {knownProgress(status) !== null && <span>{Math.round(progressOf(status))}%</span>}
      {state === 'printing' && layer == null && <span>Layer unknown</span>}
      {head && (
        <span>
          Head {head.head}
          {head.tempC != null && ` at ${Math.round(head.tempC)} °C`}
        </span>
      )}
      {status.jobName && <span className="monitor-job mono">{status.jobName}</span>}
    </p>
  );
}

/** A button for a sliced file, with the picker behind it. */
function ChooseFile({ look, label, choose }: { look: string; label: string; choose: (file: File) => void }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <button type="button" className={look} onClick={() => input.current?.click()}>
        {label}
      </button>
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
    </>
  );
}

const FORGOTTEN = 'The page was reloaded, so choose your file again.';

/* The answer */

export function Answer({
  answer,
  result,
  example,
  forgotten,
  choose,
  openInStudio,
}: {
  /** The visitor's own file, once there is one. */
  answer?: FileAnswer;
  result?: PreflightResult;
  example: boolean;
  forgotten: boolean;
  choose: (file: File) => void;
  openInStudio: (file: File) => void;
}) {
  const report = answer?.checked?.report;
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
  // Only a file that passed gets as far as waiting for the printer.
  const busy = state === 'printer' && !!result && /busy/.test(result.jobHoldReason ?? '');
  const silent = state === 'printer' && !!result && /^No reading/.test(result.jobHoldReason ?? '');
  const notes = !report || !result ? []
    : state === 'notes' ? answerNotes(report, result, checked)
    // The file passed, so what is worth reading about it is not held back until the printer is free.
    : busy || silent ? reviewNotes(report) : [];
  const title = problem
    ? problem.title
    : model
      ? 'This is a 3D model'
      : result
        ? made
          ? `Demo: ${result.headline}`
          : busy || silent
            ? `${several ? `Plate ${checked.plate}` : 'Your file'} passed its check`
            : result.headline
        : file
          ? 'Checking your file'
          : 'Compare your sliced file';
  const text = problem
    ? problem.text
    : model
      ? 'Slice it in Snapmaker Orca first, then bring the sliced file here.'
      : !result
        ? file
          ? 'Drawplate is reading every line of it.'
          : forgotten
            ? FORGOTTEN
            : 'Choose the file you are about to print. Drawplate compares it with what is really at each nozzle.'
        : fault
          ? fault
          : made
          ? 'Compared with a made-up printer, not your U1.'
          : result.go
          ? several
            ? `Each head used on Plate ${checked.plate} reports filament at the nozzle.`
            : 'Every head this file uses has filament at the nozzle.'
          : busy
            ? 'Drawplate compares the spools again when this print ends.'
          : silent
            ? 'Drawplate compares the spools once your U1 answers.'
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
        word={model ? 'Not sliced yet' : busy ? 'Printer busy' : undefined}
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
        <ChooseFile
          look={(fault || model) && file ? 'btn btn-raised' : 'btn btn-primary'}
          label={file ? 'Choose another file' : 'Choose sliced file'}
          choose={choose}
        />
        {!fault && !model && (several || (file && notes.length > 1)) && studio('btn btn-raised')}
      </div>
      {/* A good file already says that it was compared with a made-up printer. */}
      {example && file && !made && <p>This is about your file. The print on this page is still the demo.</p>}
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

function Temperatures({
  history,
  trace,
  swaps,
}: {
  history: Reading[];
  trace?: WatchStatusV2[];
  /** What the stopwatch says about the head changes of a real print. */
  swaps?: string;
}) {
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
    <div className="stack temp-stack">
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
      {swaps && <p className="number">{swaps}</p>}
    </div>
  );
}

/* Connecting */

const EXAMPLE_IP = '192.168.1.50';
const REACH = ['This computer', 'Home Wi-Fi'] as const;

function hasLeadingZeroOctet(value: string): boolean {
  return /^(\d{1,3}\.){3}\d{1,3}$/.test(value) && value.split('.').some((p) => p.length > 1 && p.startsWith('0'));
}

function Connect() {
  const [ip, setIp] = useState(''),
    [settledIp, setSettledIp] = useState(''),
    [reach, setReach] = useState<(typeof REACH)[number]>(REACH[0]),
    [watchOs, setWatchOs] = useState<PairSystem>(() => detectPairSystem());
  useEffect(() => {
    const trimmed = ip.trim();
    if (!trimmed || isPrinterAddress(trimmed)) {
      setSettledIp(trimmed);
      return;
    }
    const timer = window.setTimeout(() => setSettledIp(trimmed), 320);
    return () => window.clearTimeout(timer);
  }, [ip]);
  const shared = reach === REACH[1];
  const system = PAIR_COMMANDS.find((item) => item.id === watchOs) ?? PAIR_COMMANDS[0];
  const shellLabel = system.id === 'linux' ? 'Terminal (bash or zsh)' : system.shell;
  const folder = system.id === 'windows' ? '$HOME\\drawplate' : '~/drawplate';
  const address = ip.trim();
  const settled = settledIp.trim();
  const ipReady = isPrinterAddress(address);
  const hasInvalidInput = Boolean(address && !ipReady && settled && !isPrinterAddress(settled));
  // Why the command cannot be copied yet. Empty once it can.
  const blocker = ipReady
    ? ''
    : hasInvalidInput
      ? hasLeadingZeroOctet(address)
        ? 'Remove extra leading zeros, like ' + EXAMPLE_IP + ', to enable copy.'
        : 'Enter the whole IP address (like ' + EXAMPLE_IP + ') or .local name to enable copy.'
      : "Enter your printer's IP address to enable copy.";
  const commandTarget = ipReady ? address : hasInvalidInput ? '<printer-address>' : EXAMPLE_IP;
  const command = watchCommand(system.id, commandTarget, shared);
  return (
    <section className="wrap watch-idea connect" id="connect" aria-labelledby="connect-title">
      <h2 id="connect-title" tabIndex={-1}>
        Connect your own U1
      </h2>
      <p className="lead">
        A website cannot reach a printer, but a small app on your computer can. It reads your U1 and never
        controls it.
      </p>
      <ol>
        <li>
          <h3>Find your printer’s address</h3>
          <label className="field">
            Printer IP address
            <input
              type="text"
              placeholder={EXAMPLE_IP}
              spellCheck={false}
              autoComplete="off"
              aria-invalid={hasInvalidInput || undefined}
              aria-describedby="copy-blocker"
              value={ip}
              onChange={(e) => setIp(e.target.value)}
              onBlur={() => setSettledIp(ip.trim())}
            />
          </label>
          <p id="copy-blocker" role={hasInvalidInput ? 'alert' : undefined}>
            {hasInvalidInput ? blocker : "It is on your printer's screen under network settings (an IP address or .local name)."}
          </p>
          <Segments label="Who can watch" visibleLabel="Who can watch" items={REACH} value={reach} set={setReach} />
        </li>
        <li>
          <h3>Run this in {shellLabel} on a computer that stays on</h3>
          <div className="seg" role="group" aria-label="Operating system">
            {PAIR_COMMANDS.map((item) => (
              <button
                key={item.id}
                type="button"
                aria-pressed={item.id === system.id}
                onClick={() => setWatchOs(item.id)}
              >
                {item.label}
              </button>
            ))}
          </div>
          <div className="copy-line">
            <code>{command}</code>
            {!blocker ? (
              <Copy key={command} className="btn btn-raised" value={command} label="Copy command" />
            ) : (
              <button type="button" className="btn btn-raised" disabled>
                {address ? 'Copy command' : 'Type the address first'}
              </button>
            )}
          </div>
          <p>
            Needs Node.js 20 or newer (nodejs.org). The first run downloads Drawplate into <code>{folder}</code>;
            later runs start right away.
          </p>
          {shared && (
            <p>
              The command asks for a PIN when it runs. Use at least 8 characters and keep it private.
            </p>
          )}
          {REPO_PUBLIC && (
            <RepoLink className="page-link" path="#3-lan-cockpit-optional">
              Steps on GitHub
            </RepoLink>
          )}
        </li>
        <li>
          <h3>Open the address it prints</h3>
          <p>
            {shared
              ? 'Open the "On your phone" address it prints (allow Node.js on private networks if your firewall asks). It uses plain HTTP, so only do this on Wi-Fi you trust.'
              : 'This page then shows your own printer.'}
          </p>
        </li>
      </ol>
    </section>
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
      <p className="lead">Use the PIN you chose when you started Drawplate on your home computer.</p>
      <label className="field">
        PIN
        <input type="password" name="pin" required disabled={checking} autoComplete="current-password" />
      </label>
      <div className="actions">
        {checking ? <U1Activity compact label="Checking your PIN" /> : (
          <button className="btn btn-primary btn-large" type="submit">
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
      {/* Undersides has the page shell to itself. Everything new here is under .watch-live. */}
      <main className={peel ? 'wrap hub watch' : 'hub watch watch-live'}>
        {/* Nothing about a real print appears on the example. */}
        {!peel && !example && <SentinelBar />}
        {peel ? (
          <PeelLab
            views={views}
            job={job}
            canCapture={canCaptureCamera(camera)}
            dropped={dropped}
            setExample={setPeelExample}
          />
        ) : link === 'loading' || connecting ? (
          <section className="watch-hero" data-alone="">
            <div className="watch-words">
              <h1>Watch your U1 print</h1>
              <U1Activity compact label={connecting ? 'Waiting for the first reading' : 'Looking for your printer'} />
            </div>
          </section>
        ) : link === 'auth' ? (
          <section className="watch-hero" data-alone="">
            <div className="watch-words">
              <h1>Enter your PIN to watch</h1>
              <PinForm done={printer.again} />
            </div>
          </section>
        ) : (
          <WatchView
            nav={nav}
            views={views}
            toConnect={route.hash === 'connect'}
            connected={link === 'connected'}
            chosen={link === 'example'}
            forgotten={route.forgotten}
            example={example}
            trouble={trouble}
            gone={gone}
            history={history}
            readAt={readAt}
            again={printer.again}
            showExample={link === 'unreachable' ? printer.showExample : undefined}
            answer={answer}
          />
        )}
      </main>
      <SiteFooter />
    </div>
  );
}

/** Brings the steps into view, and tells a screen reader that they are there. */
function showConnect() {
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
  document.getElementById('connect')?.scrollIntoView({ behavior: calm ? 'auto' : 'smooth' });
  document.getElementById('connect-title')?.focus({ preventScroll: true });
}

/** The demo print, moment by moment. It grows by itself once, and then the visitor decides. */
function useDemo(moments: Moment[] | undefined, wanted: boolean) {
  const end = moments ? moments.length - 1 : 0;
  const rest = moments ? Math.max(0, moments.findIndex((m) => m.layer === REST.layer && m.head === REST.head)) : 0;
  const [index, setIndex] = useState(0),
    [playing, play] = useState<'opening' | 'all' | null>(null);
  const begun = useRef(false);
  useLayoutEffect(() => {
    if (moments) setIndex(matchMedia('(prefers-reduced-motion: reduce)').matches ? rest : 1);
  }, [moments]);
  const target = playing === 'opening' ? rest : end;
  useEffect(() => {
    if (!playing || !wanted) return;
    if (index >= target) {
      play(null);
      return;
    }
    const timer = setTimeout(() => setIndex(index + 1), playing === 'opening' ? OPENING_MS : STEP_MS);
    return () => clearTimeout(timer);
  }, [playing, index, target, wanted]);
  /** The plate is on the page. Only now is there something to watch growing. */
  const ready = useCallback(() => {
    if (begun.current || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    begun.current = true;
    setIndex(1);
    play('opening');
  }, []);
  return {
    index,
    end,
    ready,
    playing: playing !== null,
    seek(i: number) {
      begun.current = true;
      play(null);
      setIndex(i);
    },
    toggle() {
      begun.current = true;
      if (!playing && index >= end) setIndex(0);
      play(playing ? null : 'all');
    },
  };
}

export function WatchView({
  nav,
  views,
  toConnect,
  connected,
  chosen,
  forgotten,
  example,
  trouble,
  gone,
  history,
  readAt,
  again,
  showExample,
  answer,
}: {
  nav: Navigation;
  /** The switch to Undersides. */
  views: ReactNode;
  /** The address asks for the steps to connect a printer. */
  toConnect: boolean;
  /** The home server is answering this page. */
  connected: boolean;
  /** An owner asked for the demo while their own printer could not be reached. */
  chosen: boolean;
  forgotten: boolean;
  example: boolean;
  /** Which part of the way to the printer is down, when one is. */
  trouble: Trouble | null;
  /** The last reply that had no printer behind it. */
  gone?: WatchStatusV2;
  history: Reading[];
  readAt: number | null;
  again: () => void;
  /** Only there while nothing on the home computer answers. */
  showExample?: () => void;
  answer?: FileAnswer;
}) {
  const offline = trouble !== null;
  // Read for as long as there is a printer behind the page, open fold or not, so "since this page opened" is true.
  const health = useHealth(connected && !offline);
  const sample = useSamplePrint(example);
  const moments = useMemo(() => sample.data && momentsOf(sample.data), [sample.data]);
  const demo = useDemo(moments, example);
  const moment = moments?.[demo.index];
  const [loaded, setLoaded] = useState<boolean | undefined>(undefined),
    [captured, showCaptured] = useState(false),
    [picked, pickStill] = useState<string>();
  useEffect(() => {
    if (toConnect) showConnect();
  }, [toConnect]);

  const latest = history.at(-1);
  const status = example ? demoStatus(moment, demo.index === demo.end) : latest?.status;
  const readings: Reading[] = example
    ? demoReadings(moments ?? [], demoStatus(moment, demo.index === demo.end)).map((s, i) => ({ at: i, serverMs: i, status: s }))
    : history;

  /* What is loaded, compared with the file. The demo shows the catch first. Beside your own file its heads are full. */
  const exampleLoaded = loaded ?? !!answer;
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
    ? (moments ?? []).map(({ at, layer, head }, i) => ({
        at,
        words: !i ? 'Nothing printed yet' : head ? `Layer ${layer} of ${total}, Head ${head}` : 'Finished',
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
    () =>
      example
        ? joins(moments ?? []).map(({ at, head, layer }) => ({ at, head, text: `Layer ${layer}: Head ${head} joins` }))
        : swapMarks(history.map((r) => r.status)),
    [example, history, moments],
  );

  // When the two columns stack, a file's answer and its confirmations stay together, ahead of the
  // camera. The DOM and tab order agree, and the monitor itself never moves.
  const [narrow, setNarrow] = useState(() => window.matchMedia('(max-width: 1023px)').matches);
  useEffect(() => {
    const screen = window.matchMedia('(max-width: 1023px)');
    const update = () => setNarrow(screen.matches);
    screen.addEventListener('change', update);
    return () => screen.removeEventListener('change', update);
  }, []);
  const card = ['complete', 'cancelled', 'error'].includes(status?.state ?? '') ? cardFromLive(status) : null;
  const fileFirst = narrow && !!answer && !example;
  const choose = (file: File) => nav.go(watch, file);
  const connect = (look: string) => (
    <button type="button" className={look} onClick={showConnect}>
      Connect my U1
    </button>
  );
  const rackBays = example && captured ? CAPTURED_BAYS : bays;
  const rack = (
    <BayRack
      bays={rackBays}
      // The file was checked against the rack above, not against the captured one.
      result={example && captured ? undefined : result}
      stale={offline && !example}
      confirm={confirm}
      preview={
        example
          ? {
              view: captured ? 'Real U1' : exampleLoaded ? 'Loaded' : 'Before loading',
              setView: (view) => {
                showCaptured(view === 'Real U1');
                if (view !== 'Real U1') setLoaded(view === 'Loaded');
              },
            }
          : undefined
      }
    />
  );

  return (
    <>
      <section className="watch-hero" data-live={!example || undefined}>
        <div className="watch-words">
          <h1>{example ? 'Watch your U1 print' : headline(trouble, status)}</h1>
          {!example && <ShiftAlert health={health} />}
          {trouble && !example && (
            <div className="watch-trouble" role="alert">
              {trouble === 'stale_reading' ? (
                <U1Activity compact label={`Waiting for your U1. ${lastReadWords(readAt)}`} />
              ) : (
                <p className="lead">
                  {TROUBLE_WORDS[trouble]} {lastReadWords(readAt)}
                </p>
              )}
              {showExample && (
                <div className="watch-actions">
                  <button type="button" className={(answer ? 'btn btn-raised' : 'btn btn-primary') + ' btn-large'} onClick={again}>
                    Try again
                  </button>
                  <button type="button" className="btn btn-raised btn-large" onClick={showExample}>
                    Show the demo
                  </button>
                </div>
              )}
            </div>
          )}
          {example && !answer ? (
            <>
              <p className="lead">
                {chosen
                  ? 'This is the built-in demo. It is not your U1 and nothing here comes from it.'
                  : 'See each layer, the camera and all four spools in one place. This one is a demo.'}
              </p>
              {forgotten && <p role="status">{FORGOTTEN}</p>}
              <div className="watch-actions">
                {chosen ? (
                  <button type="button" className="btn btn-primary btn-large" onClick={again}>
                    Back to my U1
                  </button>
                ) : (
                  connect('btn btn-primary btn-large')
                )}
                <ChooseFile look="btn btn-raised btn-large" label="Choose sliced file" choose={choose} />
              </div>
            </>
          ) : trouble && !answer ? (
            // With no printer to compare it with, a file is the lesser thing to do here.
            <div>
              {forgotten && <p role="status">{FORGOTTEN}</p>}
              <ChooseFile look="page-link" label="Check a sliced file without the printer" choose={choose} />
            </div>
          ) : (
            <Answer
              answer={answer}
              result={result}
              example={example}
              forgotten={forgotten}
              choose={choose}
              openInStudio={(file) => nav.go(app, file)}
            />
          )}
          {example && answer && connect('page-link')}
        </div>
        {fileFirst && rack}
        <div className="watch-screen">
          <Monitor
            example={example}
            slate={nav.slate}
            status={status}
            sample={sample}
            moment={moment}
            ready={demo.ready}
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
          {status && !offline && (example || total > 0 || stops.length > 0 || status.state === 'printing') && (
            <div className="watch-bar">
              <Timeline
                position={now}
                marks={marks}
                pauses={pauseSpans(status)}
                stops={stops}
                index={example ? demo.index : shown >= 0 ? shown : stops.length - 1}
                pick={(i) => (example ? demo.seek(i) : pickStill(stills[i]?.file))}
                play={example && <Play playing={demo.playing} toggle={demo.toggle} />}
              >
                <StatusLine status={status} example={example} />
                {still ? (
                  <p>
                    Saved picture from layer {still.layer}.{' '}
                    <button type="button" className="text-link" onClick={() => pickStill(undefined)}>
                      Back to now
                    </button>
                  </p>
                ) : (
                  !example && status.event && <p>{status.event}</p>
                )}
              </Timeline>
            </div>
          )}
        </div>
        <div className="watch-views">{views}</div>
      </section>
      {card && (
        <div className="wrap watch-idea">
          <PrintReceiptCard key={status?.job?.file ?? status?.jobName} data={card} />
        </div>
      )}
      {!fileFirst && rack}
      {example && (
        <>
          <SwapTimes />
          <ResumeShift />
          <Connect />
        </>
      )}
      {!offline && (
        <section className="wrap watch-idea finer" aria-labelledby="finer-title">
          <h2 id="finer-title">The finer readings</h2>
          {readings.length > 0 && (
            <details className="watch-fold">
              <summary className="btn btn-raised">
                {example ? 'Demo temperatures and events' : 'Temperatures and events'}
              </summary>
              <Temperatures
                swaps={example ? undefined : swapWords(status?.swaps)}
                history={
                  hush
                    ? readings.map((r) => ({ ...r, status: { ...r.status, event: undefined } }))
                    : readings
                }
                trace={example ? DEMO_FRAMES : undefined}
              />
            </details>
          )}
          <HeadFacts bays={rackBays} demo={example && !captured} captured={example && captured} />
          <HardwareTelemetryStack health={health} example={example} />
        </section>
      )}
      {example && (
        <HowMeasured fileNotes={!answer && report && result ? answerNotes(report, result) : []} />
      )}
    </>
  );
}
