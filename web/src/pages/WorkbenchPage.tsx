import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { U1Activity } from '../components/U1Activity';
import {
  fixRecipe,
  reviewCheck,
  useCheck,
  type Check,
  type CheckOptions,
} from '../components/CheckMode';
import { count, download, Handoff, SavedName } from '../components/Inspector';
import { watch, type Navigation, type Route } from '../components/Navigation';
import { binary, useProject } from '../components/ProjectMode';
import StudioWelcome from '../components/StudioWelcome';
import { FormatGuide } from '../components/studio/FormatGuide';
import { HeadRail } from '../components/studio/HeadRail';
import { plateNumber, PlatePicker } from '../components/studio/PlatePicker';
import { usePlateSplit } from '../components/studio/plateSplit';
import { EmptyPlate, PlateStage, showsScars } from '../components/studio/PlateStage';
import { PrimaryActionBar, type Actions, type Press } from '../components/studio/PrimaryActionBar';
import { goTo, reveal } from '../components/studio/reveal';
import { StudioShell } from '../components/studio/StudioShell';
import type { FixedCopy, UtilityPanel } from '../components/studio/TechnicalDrawer';
import { DEMO_COPY, TROUBLE, useTowerMove, type TowerWork } from '../components/studio/useTowerMove';
import { VerdictBanner } from '../components/studio/VerdictBanner';
import { checkState, headList } from '../components/studio/verdictState';
import {
  brokenArchive,
  canRepair,
  explainProblem,
  studioWorker,
  isEngineFailure,
  LARGE_FILE,
  readFailure,
  refuseLarge,
  unreadableReason,
  verdictBadge,
  wholeFileProblem,
  type SafeGcodePatchResult,
  type SlicedArchive,
  type SlicedPlate,
  type ReadProblem,
  type UploadKind,
  stoppingNote,
} from '../lib/drawplate';
import { advisoryText, nextPlate, plateBook, plateOutcome, plateSummary, reviewNotes, type PlateOutcome } from '../lib/plateChecks';
import { archiveSettings } from '../lib/archiveSettings';
import { shell } from '../lib/fileCalls';
import { later } from '../lib/later';
import { hasSetup, useMyU1, type MyU1Store } from '../lib/myU1';
import { setupAtOpen } from '../lib/printerLink';
import { useU1Link } from '../lib/useU1Link';
import {
  exampleSource,
  fileSource,
  isModelExample,
  noteChecked,
  stem,
  type Source,
} from '../lib/sources';
import { readU1ProjectNozzle } from '../lib/projectNozzle';
import { HEATED_CORE, placementOverflow } from '../lib/verdictScope';
import './studio.css';

// A sliced print never needs the model's answer, and the first answer needs none of these.
const ModelBanner = later(() => import('../components/studio/ModelBanner').then((m) => m.ModelBanner));
const ModelHandoff = later(() => import('../components/studio/ModelBanner').then((m) => m.ModelHandoff));
const ModelSetupBento = later(() => import('../components/studio/ModelSetupBento').then((m) => m.ModelSetupBento));
const PrintDetails = later(() => import('../components/studio/PrintDetails').then((m) => m.PrintDetails));

type Upload = {
  source: Source;
  attempt: number;
  kind: UploadKind;
  /** Loose G-code, for the checks. */
  bytes?: Uint8Array;
  /** Anything else, as one snapshot that goes to the worker by reference. */
  file?: Blob;
  /** Names exactly these bytes, whatever the file is called. */
  id?: string;
  problem?: ReadProblem;
  /** The nozzle a U1 project was saved with. */
  nozzleMm?: 0.4 | 0.6 | null;
};

/** The words and the command for a print this browser has no room for. */
const TOO_LARGE = { state: 'incomplete', title: 'This print is too large to check here' } as const;
const commandFor = (source: Source): Actions => ({
  kind: 'large',
  command: `./target/release/drawplate verify ${shell(source.name)}`,
});

/** Reads a dropped file once and looks inside it, whatever its name says. */
function useUpload(source: Source | undefined, attempt: number): Upload | undefined {
  const [upload, set] = useState<Upload>();
  useEffect(() => {
    const file = source?.file;
    if (!source || !file) return;
    let stale = false;
    Promise.resolve()
      .then(() => {
        refuseLarge(file.size);
        return file.arrayBuffer();
      })
      .then(async (buffer) => {
        if (stale) return;
        const bytes = new Uint8Array(buffer);
        const snapshot = new Blob([buffer]);
        const { kind, sha256 } = await studioWorker.identifyUpload(snapshot);
        const nozzleMm = kind === 'project_3mf' ? await readU1ProjectNozzle(bytes) : null;
        if (stale) return;
        const data = kind === 'gcode' ? { bytes } : { file: snapshot };
        // Without a hash this open counts as its own model, and never as the same one as another.
        set({ source, attempt, kind, ...data, id: sha256 ?? `open-${source.version}`, nozzleMm });
      })
      .catch((error) => {
        if (!stale) set({
          source, attempt, kind: 'unknown',
          problem: readFailure(error, file.size),
        });
      });
    return () => {
      stale = true;
    };
  }, [source, attempt]);
  return upload && upload.source === source && upload.attempt === attempt ? upload : undefined;
}

/** Opens a .gcode.3mf and unpacks one plate at a time. Pass no bytes for any other file. */
function useArchive(bytes: Blob | undefined, source: Source) {
  const [opened, setOpened] = useState<{ bytes: Blob; info?: SlicedArchive; problem?: Upload['problem'] }>();
  const [retry, setRetry] = useState(0);
  const book = plateBook(source);
  const [, updateChoice] = useState(0);
  const [unpacked, setUnpacked] = useState<{ plate: SlicedPlate; gcode?: Uint8Array; problem?: Upload['problem'] }>();
  useEffect(() => {
    if (!bytes) return;
    let stale = false;
    studioWorker
      .inspectSliced(bytes)
      .then((info) => {
        if (!stale) setOpened({ bytes, info });
      })
      .catch((err) => {
        if (!stale) setOpened({ bytes, problem: readFailure(err, bytes.size) });
      });
    return () => {
      stale = true;
    };
  }, [bytes]);

  const known = bytes && opened?.bytes === bytes ? opened : undefined;
  const info = known?.info;
  const plate = info?.plates.find((p) => p.entryName === book.selected) ?? info?.plates[0];
  const readable = info?.isU1Printer ? plate : undefined;
  useEffect(() => {
    if (!bytes || !readable) return;
    let stale = false;
    studioWorker
      .extractPlate(bytes, readable.entryName)
      .then((gcode) => {
        if (!stale) setUnpacked({ plate: readable, gcode });
      })
      .catch((err) => {
        if (!stale) setUnpacked({ plate: readable, problem: readFailure(err, readable.bytes) });
      });
    return () => {
      stale = true;
    };
  }, [bytes, readable, retry]);

  const current = readable && unpacked?.plate === readable ? unpacked : undefined;
  const gcode = current?.gcode;
  // The plate's own headers decide, and the archive fills only what they leave out.
  const options = useMemo<CheckOptions | undefined>(
    () => (info && gcode ? archiveSettings(info) : undefined),
    [info, gcode],
  );
  return {
    info,
    failed: !!known && (!info || !plate || !!current?.problem),
    problem: known?.problem ?? current?.problem,
    again: () => {
      setUnpacked(undefined);
      setRetry((n) => n + 1);
    },
    plate,
    choose: (next: SlicedPlate) => {
      book.selected = next.entryName;
      updateChoice((n) => n + 1);
    },
    selection: {
      upload: gcode,
      archive: options,
      plate: plate && info ? {
        number: plateNumber(plate), total: info.plates.length, entryName: plate.entryName,
      } : undefined,
    },
  };
}
type Archive = ReturnType<typeof useArchive>;

/** Never attach a single plate's receipt or a manual override to a whole archive. */
function usePlateMarks(source: Source, archive: Archive, check: Check) {
  const { plate, info } = archive;
  const { original, custom, error } = check;
  const saved = plateBook(source).outcomes;
  const outcome: PlateOutcome = plate && check.missingComparison && saved.get(plate.entryName) === 'failed'
    ? 'failed'
    : original
    ? plateOutcome(original.meta.report, custom, check.declared?.report)
    : error === 'file' || archive.problem === 'file' ? 'unreadable' : 'unchecked';
  const marks = new Map(saved);
  if (plate) marks.set(plate.entryName, outcome);
  useLayoutEffect(() => {
    if (!source.file) return;
    if (plate && info && info.plates.length > 1) {
      if (outcome !== 'unchecked' || error || archive.problem) saved.set(plate.entryName, outcome);
      noteChecked(source.file, { label: plateSummary(info.plates, saved) });
    } else if (original) {
      const label = custom && outcome === 'failed'
        ? 'Check file settings'
        : custom
        ? 'Checked with your settings'
        : placementOverflow(original.meta.report) ? 'Check placement' : verdictBadge(original.meta.report).label;
      noteChecked(source.file, { label, receiptId: original.receipt.receiptId });
    } else if (error || archive.problem) noteChecked(source.file, undefined);
  }, [source, original, custom, error, archive.problem, info, plate, saved, outcome]);
  return marks;
}

/** The fixed copy also says which plate it is, when the archive holds more than one. */
function fixedStem(source: Source, { info, plate }: Archive) {
  const several = info && plate && info.plates.length > 1;
  const name = source.file ? stem(source.name) : (source.sample ?? 'print');
  return name + (several ? '-plate-' + plateNumber(plate) : '') + '-fixed';
}

/**
 * Saves the fixed copy in the format the original came in. A plate from a .gcode.3mf goes back into
 * its own archive, here in the browser, with everything else in there left as it was. Pass no bytes
 * for any other file.
 */
function useFixedCopy(
  source: Source,
  bytes: Blob | undefined,
  archive: Archive,
  check: Check,
): FixedCopy {
  const patch = reviewCheck(check).repaired;
  type Saving = { patch: SafeGcodePatchResult; packing?: boolean; failed?: boolean; name?: string };
  const [saving, set] = useState<Saving>();
  // Another plate or file may open while this one is still being packed.
  const latest = useRef(patch);
  useLayoutEffect(() => {
    latest.current = patch;
    return () => { latest.current = undefined; };
  }, [patch]);
  const own = patch && saving?.patch === patch ? saving : undefined;
  const entry = bytes && archive.plate?.entryName;
  const packs = !!entry && !own?.failed;

  function hand(from: SafeGcodePatchResult, blob: Blob, ending: string, failed = false) {
    const name = fixedStem(source, archive) + ending;
    download(blob, name);
    set({ patch: from, name, failed });
    check.setSaved(true);
  }
  function savePlain() {
    if (patch)
      hand(patch, new Blob([patch.patchedGcode], { type: 'text/plain' }), '.gcode', own?.failed);
  }
  async function pack() {
    if (!patch || !bytes || !entry || own?.packing) return;
    set({ patch, packing: true });
    try {
      const packed = await studioWorker.repackPlate(bytes, entry, patch.patchedGcode);
      if (latest.current !== patch) return;
      // Read it back before handing it over, so a bad archive never reaches a printer.
      const inside = await studioWorker.extractPlate(packed, entry);
      if (latest.current !== patch) return;
      if (new TextDecoder('utf-8', { ignoreBOM: true }).decode(inside) !== patch.patchedGcode)
        throw new Error('The packed plate is different');
      hand(patch, binary(packed, 'model/3mf'), '.gcode.3mf');
    } catch {
      if (latest.current === patch) set({ patch, failed: true });
    }
  }
  return {
    ending: packs ? '.gcode.3mf' : '.gcode',
    packing: !!own?.packing,
    plainOnly: !!own?.failed,
    name: own?.name,
    stem: fixedStem(source, archive),
    save: () => (packs ? void pack() : savePlain()),
    savePlain: packs ? savePlain : undefined,
  };
}

export default function WorkbenchPage({ nav, route }: { nav: Navigation; route: Route }) {
  const sample = route.query.get('sample');
  const source = (route.file && fileSource(route.file)) || exampleSource(sample);
  // Wait only at open. Freezing settings sooner could convert against defaults while the
  // first poll is still on its way. A later reconnect must never change an existing model.
  const link = useU1Link();
  const [locked, lock] = useState<Source>();
  const phase = setupAtOpen(source, source && hasSetup(source) ? source : locked, link);
  const myU1 = useMyU1({ source, projectOpen: phase === 'locked' });
  useEffect(() => {
    if (phase === 'take' || phase === 'closed') lock(source);
  }, [source, phase]);
  return (
    <StudioShell nav={nav} source={source}>
      {(open) =>
        source ? (
          <InspectionSheet
            source={source}
            open={open}
            myU1={myU1}
            waitingForSetup={phase !== 'locked'}
            slate={nav.slate}
            checkLoaded={(file, entry) => nav.go(entry ? watch + '?plate=' + encodeURIComponent(entry) : watch, file)}
          />
        ) : (
          <StudioWelcome myU1={myU1} open={open} forgotten={route.forgotten} lost={!!sample} slate={nav.slate} />
        )
      }
    </StudioShell>
  );
}

/** One open file: the answer beside its plate, then one idea at a time about it. */
function InspectionSheet({
  source,
  open,
  myU1,
  waitingForSetup,
  slate,
  checkLoaded,
}: {
  source: Source;
  open: () => void;
  myU1: MyU1Store;
  waitingForSetup: boolean;
  slate: boolean;
  /** Takes this file to /watch, to compare it with what is on the four heads. */
  checkLoaded: (file?: File, entry?: string) => void;
}) {
  const [attempt, retry] = useState(0);
  const upload = useUpload(source, attempt);
  const [insist, openAsProject] = useState<Source>();
  const found: UploadKind | 'reading' = source.file
    ? (upload?.kind ?? 'reading')
    : isModelExample(source)
      ? // The peel test is a plain shape, so it goes down the .stl path like a dropped one.
        source.sample === 'peel-test'
        ? 'stl_binary'
        : 'project_3mf'
      : 'gcode';
  const kind = found === 'sliced_3mf' && insist === source ? 'project_3mf' : found;
  const stl = kind === 'stl_binary' || kind === 'stl_ascii';
  const isProject = kind === 'project_3mf' || stl;

  const archive = useArchive(kind === 'sliced_3mf' ? upload?.file : undefined, source);
  const { info } = archive;
  const isPrint =
    kind === 'gcode' || (kind === 'sliced_3mf' && !!info?.isU1Printer && !!archive.plate);
  const reading = kind === 'reading' || (kind === 'sliced_3mf' && !info && !archive.failed);

  // The rest of the page is fetched while the engine works, so it is there when the answer is.
  useEffect(() => {
    if (isProject) for (const part of [ModelBanner, ModelSetupBento]) void part.load();
    else if (isPrint) void PrintDetails.load();
  }, [isProject, isPrint]);

  const [lost, setLost] = useState(false);
  const lose = useCallback(() => setLost(true), []);
  const check = useCheck(
    isPrint ? source : undefined,
    kind === 'sliced_3mf' ? archive.selection : { upload: upload?.bytes },
  );
  // The active sheet is the sole owner of this worker. Cancel before starting a new selection,
  // never when a single step within the current one finishes. Watch uses a separate worker.
  useLayoutEffect(() => () => studioWorker.cancelPending(), [source, attempt, check.ticket]);
  const marks = usePlateMarks(source, archive, check);
  const copy = useFixedCopy(
    source,
    kind === 'sliced_3mf' ? upload?.file : undefined,
    archive,
    check,
  );
  const project = useProject(
    isProject && !waitingForSetup ? source : undefined,
    upload?.file,
    stl,
    lost,
    myU1,
    upload?.nozzleMm,
  );
  const readProblem = upload?.problem ?? (!info ? archive.problem : undefined)
    ?? (isEngineFailure(project.failure) ? readFailure(project.failure) : undefined);

  // The same model under another filename must keep a failed slice check.
  const modelId = upload?.id ?? source.sample ?? '';

  // The side chosen for one file does not carry over to the next. A model with overhangs opens
  // from below, except the 4-color example, which is about its colors.
  const [side, turn] = useState<{ source: Source; underside: boolean }>();
  const scars = isProject && showsScars(project);
  const underside =
    scars && (side?.source === source ? side.underside : source.sample !== 'nozzle-caddy');

  const split = usePlateSplit(project, myU1);
  const tower = useTowerMove(check);
  // The main button above can lead to a section with a button of its own. Only one of the two is
  // orange at a time: this holds the check or the conversion the person has already gone on with.
  const [led, lead] = useState<object>();
  const step = (isProject ? project.data : check.original) ?? undefined;
  const ledOn = !!step && led === step;
  const leadTo = (titleId: string) => {
    lead(step);
    goTo(titleId);
  };
  const [panel, setPanel] = useState<UtilityPanel>();
  useLayoutEffect(() => setPanel(undefined), [source, check.ticket]);

  const plate = useRef<HTMLElement>(null);
  const showPlate = () => reveal(plate.current, 'start');

  const waiting = isProject && waitingForSetup
    ? myU1.connecting ? 'Checking nozzles and filaments' : 'Reading your U1 setup'
    : reading ? (kind === 'sliced_3mf' ? 'Reading the plates' : 'Opening your file') : undefined;
  if (waiting && !readProblem)
    return (
      <div className="studio-hero" key="waiting">
        <VerdictBanner title="Opening your file" actions={null} />
        <section className="studio-stage">
          <div className="chamber">
            <div className="chamber-view">
              <U1Activity label={waiting} />
            </div>
          </div>
        </section>
      </div>
    );

  // A file that could not be read has nothing to put on the plate.
  const readable = isProject
    ? project.error === undefined
    : isPrint
      ? !archive.problem && !reviewCheck(check).unreadable
      : false;
  const broken = isProject && project.error !== undefined && brokenArchive(project.error);
  const { report } = reviewCheck(check);
  // A plan for a print that is not cleared to start would only get in the way.
  const cleared =
    !!report && !check.custom && ['pass', 'notes'].includes(checkState(report));
  // Two opened files can share a name, so the open itself is part of the key.
  const id = source.sample ?? `${source.name}#${source.version}`;
  return (
    <>
      <div className="studio-hero">
          {readProblem === 'large' ? (
            <VerdictBanner {...TOO_LARGE} actions={<PrimaryActionBar open={open} actions={commandFor(source)} />}>
              {LARGE_FILE}
            </VerdictBanner>
          ) : readProblem ? (
            <VerdictBanner
              state={readProblem === 'file' ? 'unreadable' : 'incomplete'}
              title={readProblem === 'update' ? 'Reload Drawplate to check this file'
                : readProblem === 'engine' ? 'The file checker stopped' : 'This file could not be opened'}
              actions={
                <PrimaryActionBar open={open} actions={readProblem === 'update'
                  ? { kind: 'reload' }
                  : { kind: 'unreadable', again: isProject ? project.again : () => retry((n) => n + 1) }} />
              }
            >
              {readProblem === 'update'
                ? 'The checker changed. After reloading, choose the file again.'
                : readProblem === 'engine'
                ? 'No check finished. Try again to restart the checker.'
                : 'If you changed the file on disk, choose it again.'}
            </VerdictBanner>
          ) : isProject ? (
            <ModelBanner
              key={id}
              waiting={<SettingUp open={open} />}
              source={source}
              modelId={modelId}
              myU1={myU1}
              project={project}
              split={split}
              ledOn={ledOn}
              showSplit={() => leadTo('split-title')}
              open={open}
            />
          ) : isPrint ? (
            <PrintBanner
              key={id}
              source={source}
              check={check}
              archive={archive}
              marks={marks}
              copy={copy}
              tower={tower}
              open={open}
              ledOn={ledOn}
              leadTo={leadTo}
              openFilaments={() => {
                lead(step);
                setPanel('filaments');
                // The panel is drawn first, so there is something to go to.
                requestAnimationFrame(() => goTo('filaments-title'));
              }}
              checkLoaded={() => checkLoaded(source.file, archive.plate?.entryName)}
            />
          ) : (
            <FileBanner
              key={id}
              open={open}
              archive={kind === 'sliced_3mf' ? info : undefined}
              sliced={kind === 'sliced_3mf'}
              name={source.name}
              convert={() => openAsProject(source)}
            />
          )}
          <section
            className="studio-stage"
            ref={plate}
            aria-label={!readable ? 'The empty U1 plate' : isProject ? 'The model on the U1 plate' : 'The print on the U1 plate'}
          >
            {readable ? (
              <PlateStage
                check={check}
                tower={tower}
                project={isProject ? project : undefined}
                lost={lost}
                lose={lose}
                retry={() => setLost(false)}
                slate={slate}
                underside={underside}
                look={(below) => turn({ source, underside: below })}
                loaded={myU1.setup.polymers}
              />
            ) : (
              // Nothing from a file that could not be read may look like a print.
              <EmptyPlate slate={slate} />
            )}
          </section>
      </div>
      <div className="wrap studio-more">
        {isProject && project.exported && <ModelHandoff source={source} project={project} />}
        {isPrint && <PrintHandoff check={check} archive={archive} copy={copy} />}
        {isPrint && readable && (
          <HeadRail mode="check" check={check} myU1={myU1.setup} lead={ledOn} />
        )}
        {isPrint && (
          <PrintDetails
            key={id}
            check={check}
            copy={copy}
            tower={tower}
            myU1={myU1.setup}
            showPlate={showPlate}
            lead={ledOn}
            open={panel}
            set={setPanel}
            cardFor={source.origin === 'user' && cleared ? source.name : undefined}
            checkLoaded={() => checkLoaded(source.file, archive.plate?.entryName)}
          />
        )}
        {isProject && !readProblem && !broken && (project.data || project.pending || project.error !== undefined) && (
          <ModelSetupBento
            project={project}
            myU1={myU1}
            split={split}
            lead={ledOn}
            readable={readable}
            check={check}
            fromAbove={scars && !underside}
            turn={scars ? () => turn({ source, underside: !underside }) : undefined}
          />
        )}
        {!readable && (!isProject || broken) && (
          <section className="idea" aria-labelledby="formats-title">
            <h2 id="formats-title">Files that work</h2>
            <FormatGuide />
          </section>
        )}
      </div>
    </>
  );
}

/** The banner a model starts with, for as long as the script that writes its answer is on the way. */
const SettingUp = ({ open }: { open: () => void }) => (
  <VerdictBanner
    title="Setting up your model"
    actions={<PrimaryActionBar open={open} actions={{ kind: 'waiting' }} />}
  />
);

export function PrintBanner({
  source,
  check,
  archive,
  marks,
  copy,
  tower,
  open,
  ledOn,
  leadTo,
  openFilaments,
  checkLoaded,
}: {
  source: Source;
  check: Check;
  archive: Archive;
  marks: ReadonlyMap<string, PlateOutcome>;
  copy: FixedCopy;
  /** The move of a prime tower that stands off the probed bed. */
  tower?: TowerWork;
  open: () => void;
  /** The main button already led to a section with a button of its own. */
  ledOn: boolean;
  leadTo: (titleId: string) => void;
  openFilaments: () => void;
  checkLoaded: () => void;
}) {
  const { info, plate, choose } = archive;
  const several = info && plate && info.plates.length > 1;
  const example = source.origin === 'example';
  const review = reviewCheck(check);
  const { report, repaired } = review;
  const plates = several && <PlatePicker plates={info.plates} plate={plate} choose={choose} marks={marks} />;
  const subject = several ? `Plate ${plateNumber(plate)}` : 'This file';
  const issue = archive.problem ?? check.error;

  if (issue === 'large')
    return (
      <VerdictBanner
        {...TOO_LARGE}
        plates={plates}
        actions={<PrimaryActionBar open={open} actions={commandFor(source)} />}
      >
        {LARGE_FILE}
      </VerdictBanner>
    );
  if (issue || review.unreadable)
    return (
      <VerdictBanner
        state={issue && issue !== 'file' ? 'incomplete' : 'unreadable'}
        title={issue === 'update' ? 'Reload Drawplate to check this file'
          : issue === 'engine' ? 'The file checker stopped'
          : issue === 'settings' ? 'Check the nozzle and filament settings'
          : `${subject} could not be read`}
        plates={plates}
        actions={
          <PrimaryActionBar
            open={open}
            actions={issue === 'update' ? { kind: 'reload' } : {
              kind: 'unreadable',
              again: archive.problem ? archive.again : issue ? check.again : undefined,
              reset: issue === 'settings' && check.custom ? () => check.configure() : undefined,
            }}
          />
        }
      >
        {issue === 'update'
          ? 'The checker changed. After reloading, choose the file again.'
          : issue === 'engine'
          ? 'No check finished. Try again to restart the checker.'
          : issue === 'settings'
            ? check.custom
              ? 'Drawplate could not check this combination. Try the settings in the file.'
              : 'Drawplate could not check this combination. Review the settings in Snapmaker Orca and slice again.'
            : several ? 'Choose another plate, or export this one again in Snapmaker Orca.'
              : unreadableReason(report)}
      </VerdictBanner>
    );
  if (!report)
    return (
      <VerdictBanner
        title={several ? `Checking ${subject}` : 'Checking your print'}
        plates={plates}
        actions={<PrimaryActionBar open={open} actions={{ kind: 'waiting' }} />}
      >
        Drawplate is reading every move. There is no answer yet.
      </VerdictBanner>
    );

  // A choice made by hand stays next to every verdict it shaped.
  const notes = check.override ? [{ text: check.override }] : [];
  if (check.missingComparison)
    notes.push({ text: 'Drawplate could not compare your choices with the file. Only your settings were checked.' });
  if (check.custom && check.declared?.report.verdict === 'FAIL')
    notes.push({ text: 'The original settings still fail. Changing them here does not change your file.' });
  const outside = placementOverflow(report);
  if (!review.failed) {
    const clean = report.verdict === 'PASS';
    const passed = clean && !outside;
    if (outside && !clean) notes.push({ text: `The first layer also reaches ${outside}.` });
    const { unconfirmed } = review;
    const unknown = report.unknownMacrosSeen.length;
    const advice = reviewNotes(report);
    const stop = stoppingNote(report);
    const state = checkState(report, {
      custom: check.custom,
      declared: check.declared?.report,
      missingComparison: check.missingComparison,
      siblingsPassed: !several || info.plates.every((p) => marks.get(p.entryName) === 'passed'),
    });
    const next = several && passed && !check.custom ? nextPlate(info.plates, plate, marks) : undefined;
    if (passed && tower?.offered)
      return (
        <TowerBanner
          tower={tower}
          pastEdge={!report.advisories.some((a) => a.code === 'PRIME_TOWER_OUTSIDE_MESH')}
          alone={!several}
          subject={subject}
          example={example}
          plates={plates}
          copy={copy}
          open={open}
          spools={{ label: 'Check loaded spools', act: checkLoaded }}
        />
      );
    // It passed here, but the file still holds the settings that did not.
    const byHandOnly = passed && check.custom && state !== 'notes';
    const resliced: Press = { label: 'Open re-sliced file', act: open };
    const spools: Press = { label: 'Check loaded spools', act: checkLoaded };
    const actions = ((): Actions => {
      if (byHandOnly)
        return { kind: 'next', second: { label: 'Use file settings', act: () => check.configure() } };
      if (passed && check.custom)
        return { kind: 'next', main: { label: 'See how to print it', act: () => leadTo('next-title') } };
      if (passed && next)
        return { kind: 'next', main: { label: next.label, act: () => choose(next.plate) }, second: spools };
      if (passed) return example ? { kind: 'example', also: spools } : { kind: 'next', main: spools };
      if (unconfirmed.length)
        return {
          kind: 'next',
          main: { label: `Confirm ${count(unconfirmed.length, 'filament')}`, act: () => leadTo('confirm-title') },
          quiet: ledOn,
        };
      if (report.advisories.some((a) => a.code === 'MISSING_NOZZLE'))
        return { kind: 'next', main: { label: 'Confirm nozzle size', act: openFilaments }, quiet: ledOn, second: resliced };
      if (unknown)
        return {
          kind: 'next',
          main: { label: unknown === 1 ? 'See the command' : 'See the commands', act: () => leadTo('commands-title') },
          second: resliced,
        };
      return { kind: 'next' };
    })();
    // What this pass does not cover. It is the note itself when the file gave no other.
    const reminder = check.custom
      ? 'Match the nozzle and filaments you chose to your U1. The original file is unchanged.'
      : several ? `This check covers only ${subject}.` : undefined;
    if (passed && several && !check.custom && advice.length && reminder) notes.push({ text: reminder });
    const selected = several ? subject : 'File check';
    return (
      <VerdictBanner
        state={state}
        title={
          byHandOnly
            ? `${subject} passes ${check.missingComparison ? '' : 'only '}with your settings`
          : passed
            ? check.custom ? `${subject} passes with your settings`
              : advice.length ? `${selected} passed with notes` : `${selected} passed`
            : clean ? 'Move it before you print' : `${subject} is not fully checked`
        }
        aside={clean && !passed ? 'The file check passed, but the first layer extends beyond the heated area.' : undefined}
        note={state === 'notes' ? (advice[0] ?? reminder) : undefined}
        notes={notes}
        plates={plates}
        actions={<PrimaryActionBar open={open} actions={actions} />}
      >
        {byHandOnly
          ? 'Set them in Snapmaker Orca, slice again and check the new file.'
        : passed
          ? (check.custom
            ? advice.length ? reminder : 'Drawplate used the nozzle and filaments you chose, not the ones in the file.'
            : state === 'notes'
              ? several ? undefined : 'Nothing here stops the print. Check this first.'
            : several
              ? reminder
              : example ? 'This is an example file for exploring Drawplate.'
                : 'Your Orca project is unchanged.')
          : clean
            ? `The first layer reaches ${outside}. The evenly heated middle of the plate is X ${HEATED_CORE[0]} to ${HEATED_CORE[2]} and Y ${HEATED_CORE[1]} to ${HEATED_CORE[3]} mm. Move it there in Snapmaker Orca and slice again.`
          : report.advisories.some((a) => a.code === 'MATERIAL_HEADER_CONFLICT')
            ? `This file lists two different filaments for ${headList(unconfirmed)}. Confirm what you loaded to finish the check.`
          : unconfirmed.length
            ? `This file doesn't say which filament is on ${headList(unconfirmed)}. Confirm ${unconfirmed.length === 1 ? 'it' : 'them'} to finish the check.`
            : unknown
              ? `It uses ${count(unknown, 'command')} Drawplate doesn't know. ${unknown === 1 ? 'It is' : 'They are'} listed below.`
              : stop ? advisoryText(stop) : 'Review the sliced file in Snapmaker Orca before printing.'}
      </VerdictBanner>
    );
  }

  // A file that is cut off or for another printer has nothing else worth fixing in it yet.
  const whole = wholeFileProblem(review.markers);
  const problem = whole ? explainProblem(whole, report) : review.problem;
  const headline = whole ? problem?.headline : review.headline;
  const fixable = canRepair(report);
  const preparing = check.fix === 'working';
  const value = check.selected && fixRecipe(check.selected, report).copyValue;
  const actions: Actions = check.missingComparison
    ? { kind: 'unreadable', reset: () => check.configure() }
    : example
    ? {
        kind: 'example',
        showFix: check.fixed ? () => check.showFixed(true) : review.patch || !fixable ? undefined : () => check.repair(true),
        preparing,
        fixing: check.previewing,
        setting: value
          ? {
              label: 'Copy Orca setting',
              copy: value,
            }
          : undefined,
      }
    : {
        kind: 'fail',
        copy: repaired ? 'ready' : preparing ? 'working' : check.fix === 'failed' ? 'failed'
          : review.patch || !fixable ? 'none' : 'available',
        ending: copy.ending,
        packing: copy.packing,
        saved: check.saved,
        download: copy.save,
        again: () => check.repair(true),
        steps: () => leadTo('orca-title'),
      };
  const showingFix = check.previewing && !!repaired;
  const stillOutside = review.patch && placementOverflow(review.patch.afterReport);
  const remaining = repaired ? reviewNotes(repaired.afterReport) : [];
  if (repaired && several)
    notes.push({ text: `Only ${subject} changes in this download. Every other plate stays as it was.` });
  if (check.fix === 'failed')
    notes.push({ text: 'The copy could not be verified. Try again or fix the original in Snapmaker Orca.' });
  if (review.patch && !repaired && !stillOutside)
    notes.push({ text: 'Drawplate could not make a safe copy of this file. The steps for Snapmaker Orca are below.' });
  if (stillOutside)
    notes.push({ text: `Layer 1 still reaches ${stillOutside} of the heated area. Move the model in Snapmaker Orca and slice it again.` });
  return (
    <VerdictBanner
      state={showingFix ? 'fixed' : 'fail'}
      title={
        showingFix
          ? `${several ? `Fixed copy of ${subject}` : 'Fixed copy'} passed${remaining.length ? ' with notes' : ''}`
          : (several ? `${subject} needs attention` : (headline ?? 'Drawplate found a problem'))
      }
      aside={
        copy.plainOnly
          ? 'The .gcode.3mf could not be packed again, so the fixed copy is plain .gcode with the same moves.'
          : showingFix
            ? example
              ? undefined
              : 'Save this copy, or change the setting in Orca and slice again.'
            : [
                !whole && review.kinds > 1 && `There are ${review.kinds} kinds of problem in this file, listed below.`,
                !fixable && 'Drawplate has no automatic fix for this.',
              ].filter(Boolean).join(' ')
      }
      note={showingFix ? remaining[0] : undefined}
      notes={notes}
      plates={plates}
      actions={<PrimaryActionBar open={open} actions={actions} />}
    >
      {showingFix
        ? `Only ${count(repaired.changes.length, 'line')} changed. Your original still has the problem.`
        : problem
          ? (several ? headline + '. ' : '') + problem.cause
          : 'Fix it in Snapmaker Orca before you print.'}
    </VerdictBanner>
  );
}

/**
 * A print that passed, with its prime tower off the probed bed. That is what tears on layer 1, so it is
 * the headline, and moving the tower is the main button. Afterwards the answer is about the moved copy.
 */
export function TowerBanner({
  tower,
  pastEdge,
  alone,
  subject,
  example,
  plates,
  copy,
  open,
  spools,
}: {
  tower: TowerWork;
  /** It hangs over the back of the plate, and that is the only thing said about its place. */
  pastEdge: boolean;
  /** The file holds one plate, so the file and the plate are the same thing. */
  alone: boolean;
  subject: string;
  example: boolean;
  plates?: ReactNode;
  copy: FixedCopy;
  open: () => void;
  spools: Press;
}) {
  const { state, done, showing } = tower;
  const file: Press = { label: 'Open my file', act: open };
  const trouble = state.at === 'changed' || state.at === 'update' || state.at === 'failed' ? state.at : undefined;
  const move: Press = { label: trouble === 'failed' ? 'Try again' : 'Move prime tower', act: () => void tower.run() };
  const resliced: Press = { label: 'Open re-sliced file', act: open };
  const actions: Actions =
    state.at === 'working'
      ? { kind: 'next', busy: 'Moving and checking' }
      : trouble === 'update'
        ? { kind: 'reload' }
        : trouble === 'changed'
          ? { kind: 'next', main: { label: 'Open the file again', act: open } }
          : showing
            ? example
              ? { kind: 'next', main: file }
              : { kind: 'next', main: { label: done?.saved ? 'Save again' : 'Save moved copy', act: () => tower.save(copy) }, second: spools }
            : done?.data
              ? { kind: 'next', main: { label: 'Show the moved copy', act: () => tower.show(true) }, second: example ? file : spools }
              : done
                ? { kind: 'next', main: example ? file : resliced, second: spools }
                : { kind: 'next', main: move, second: example ? file : spools };
  if (showing && done)
    return (
      <VerdictBanner
        state="fixed"
        title={done.word === 'Repaired' ? 'The tower is on probed bed now' : done.word}
        note={example ? DEMO_COPY : 'Nobody has printed a moved tower yet. Check it in Orca’s preview first.'}
        plates={plates}
        actions={<PrimaryActionBar open={open} actions={actions} />}
      >
        {/* The move as it went is short. One that left something undone is told in full. */}
        {done.word === 'Repaired' ? `It moved ${done.way}.` : done.lead.join(' ')}
      </VerdictBanner>
    );
  return (
    <VerdictBanner
      tone="warn"
      title={done && !done.data ? 'The tower could not be moved' : pastEdge ? 'The prime tower hangs over the edge' : 'The prime tower can tear loose'}
      note={trouble ? TROUBLE[trouble] : done && !done.data ? done.lead.join(' ')
        : pastEdge ? 'It reaches just past the back of the plate.' : 'It stands partly outside the area the U1 probes.'}
      aside={'The file check itself passed. ' + (example && !done ? GAUGE_TORE : alone ? '' : `This check covers only ${subject}.`)}
      plates={plates}
      actions={<PrimaryActionBar open={open} actions={actions} />}
    />
  );
}

/** What happened to the slice this demo is, as spec/facts.json reports it. It does not say the tower was the cause. */
const GAUGE_TORE = 'When we printed this, layer 1 tore.';

/** The way from a downloaded fixed copy to a print. Only a failing print has one. */
function PrintHandoff({
  check,
  archive: { info, plate },
  copy,
}: {
  check: Check;
  archive: Archive;
  copy: FixedCopy;
}) {
  const { failed, unreadable } = reviewCheck(check);
  if (!check.saved || !copy.name || !failed || unreadable) return null;
  if (check.source?.origin === 'example')
    return (
      <div className="studio-handoff">
        <Handoff dismiss={() => check.setSaved(false)}>
          <h2 className="label">
            Download requested: <SavedName name={copy.name} />.
          </h2>
          <p>
            This is a small demo file to read or check, not a part to print. Drop your own sliced{' '}
            <code className="nowrap">.gcode.3mf</code> here and it comes back in the same format.
          </p>
        </Handoff>
      </div>
    );
  const others = info && plate && copy.name.endsWith('.3mf') && info.plates.length > 1;
  return (
    <div className="studio-handoff">
      <Handoff dismiss={() => check.setSaved(false)}>
        <h2 className="label">
          Download requested: <SavedName name={copy.name} />.
        </h2>
        {others && (
          <p>
            Only Plate {plateNumber(plate)} is fixed in it. The other plates are as they were, so check
            them too.
          </p>
        )}
        <p>
          This is a separate sliced file. Your Snapmaker Orca project has not changed, so clicking
          Print Plate in Orca would still print the old version.
        </p>
        <p>
          <strong>To print this fixed copy:</strong> copy it to a USB drive and start it from your U1
          touchscreen, or upload it in Snapmaker Orca's <strong>Device</strong> tab &gt;{' '}
          <strong>Jobs</strong>. Do not slice it again.
        </p>
      </Handoff>
    </div>
  );
}

/** Files for another printer, or files that are not prints at all. */
function FileBanner({
  open,
  sliced,
  name,
  archive,
  convert,
}: {
  open: () => void;
  sliced: boolean;
  name: string;
  archive?: SlicedArchive;
  convert: () => void;
}) {
  if (archive && !archive.isU1Printer)
    return (
      <VerdictBanner
        state="fail"
        title="Made for another printer"
        aside={
          archive.has3dModel
            ? 'The 3D model is still inside it. Drawplate can set that up for your four heads, ready to slice again.'
            : 'Find the 3D model it came from (.3mf or .stl) and drop that here instead.'
        }
        actions={
          <PrimaryActionBar
            open={open}
            actions={{ kind: 'foreign', convert: archive.has3dModel ? convert : undefined }}
          />
        }
      >
        {archive.printerModel
          ? `This sliced file was made for another printer (${archive.printerModel}), not the Snapmaker U1.`
          : "This sliced file doesn't say it was made for the Snapmaker U1, so it is not safe to print on one."}
      </VerdictBanner>
    );
  return (
    <VerdictBanner
      state="unreadable"
      title={sliced ? "We can't open this sliced file" : "We can't read this file"}
      actions={<PrimaryActionBar open={open} actions={{ kind: 'unreadable' }} />}
    >
      {sliced
        ? 'Export it again from Snapmaker Orca and drop the new file here.'
        : /\.3mf$/i.test(name)
        ? 'This .3mf is damaged, or there is no model in it. Download it again, or save it again in the program that made it.'
        : 'It is not a 3D model or a sliced print that Drawplate knows.'}
    </VerdictBanner>
  );
}
