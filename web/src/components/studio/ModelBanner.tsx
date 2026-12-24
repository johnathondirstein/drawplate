import { useLayoutEffect, useRef, useState } from 'react';
import { BED_MM, brokenArchive } from '../../lib/drawplate';
import type { MyU1Store } from '../../lib/myU1';
import { exportName } from '../../lib/setupStore';
import { stem, type Source } from '../../lib/sources';
import { useU1Link } from '../../lib/useU1Link';
import { heldSlice, recordSlice, sliceHold } from '../../lib/verdictScope';
import { download, Handoff, SavedName } from '../Inspector';
import { binary, plainNote, reviewProject, type Project, type ProjectReview } from '../ProjectMode';
import { U1Activity } from '../U1Activity';
import { bedClash, type PlateSplit } from './plateSplit';
import { PrimaryActionBar, type Actions } from './PrimaryActionBar';
import { supportOffer, unsupported } from './ScarReadout';
import { SliceRun, type SliceRunState } from './SliceRun';
import { VerdictBanner } from './VerdictBanner';
import { ModelSteps } from './WhatDrawplateDid';

/** The converted copy keeps the name of the model it came from. */
const savedName = (source: Source, nozzleMm: number, contentId: string) =>
  exportName(stem(source.name), nozzleMm, contentId);

/** What the conversion did to a project, in up to three lines. It only says what really happened. */
function conversionReceipt(project: Project, review: ProjectReview): string[] {
  if (project.stl || review.problems.length) return [];
  const { receipt, active, foreign } = review;
  const tokens = receipt.strippedGcodeTokens.length + (receipt.removedGcodeSettings?.length ?? 0);
  return [
    tokens
      ? 'Removed commands for the original printer'
      : foreign && 'Bambu Lab printer profile replaced with Snapmaker U1',
    !receipt.assumedObjectFilaments && active.map((a) => `Head\u00a0${a.head} ${a.material}`).join(', '),
    `${BED_MM} × ${BED_MM}\u00a0mm plate, ${receipt.reconciledBedTempC}\u00a0°C bed, ${project.choices.nozzleMm}\u00a0mm nozzle`,
  ].filter((line): line is string => !!line);
}

function decodeBase64Bytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) out[i] = bin.charCodeAt(i);
  return out;
}

/** The answer about a model: what was set up, what to look at, and the button that saves it. */
export function ModelBanner({
  source,
  modelId,
  myU1,
  project,
  split,
  ledOn,
  showSplit,
  open,
}: {
  source: Source;
  modelId: string;
  myU1: MyU1Store;
  project: Project;
  split: PlateSplit;
  /** The person already went on to the split plates. */
  ledOn: boolean;
  showSplit: () => void;
  open: () => void;
}) {
  const link = useU1Link();
  // The source of these choices stays the same even if a later poll reports different spools.
  const keepMaterials = !project.stl && !project.choices.match;
  const inferredMaterials = keepMaterials || myU1.origin === 'stock' || myU1.origin === 'partial'
    ? 'archive'
    : myU1.usingPrinter ? 'live' : undefined;
  // A slice result and an Orca message belong to the settings they were made with. Change one and
  // both are gone in the same frame.
  const settings = JSON.stringify([modelId, project.key, inferredMaterials]);
  const [run, setRun] = useState<{ settings: string; state: SliceRunState } | null>(null);
  const [notice, setNotice] = useState<{ settings: string; text: string } | null>(null);
  const sliceRun = run?.settings === settings ? run.state : null;
  const orcaNotice = notice?.settings === settings ? notice.text : null;
  const setSliceRun = (state: SliceRunState | null) => setRun(state && { settings, state });
  const setOrcaNotice = (text: string | null) => setNotice(text ? { settings, text } : null);
  const sliceAbortRef = useRef<AbortController | null>(null);
  const openAbortRef = useRef<AbortController | null>(null);
  const [opening, setOpening] = useState(false);
  // A slice check that did not pass holds until the settings change or a newer check replaces it.
  const holdKey = JSON.stringify([modelId, project.choices, keepMaterials ? null : project.polymers]);
  const held = heldSlice(holdKey);

  // A slice still running for old settings is stopped.
  useLayoutEffect(() => {
    setOpening(false);
    setRun(null);
    setNotice(null);
    return () => {
      sliceAbortRef.current?.abort();
      sliceAbortRef.current = null;
      openAbortRef.current?.abort();
      openAbortRef.current = null;
    };
  }, [settings]);

  const { stl, data, error, busy } = project;
  const broken = error !== undefined && brokenArchive(error);
  if (error !== undefined)
    return (
      <VerdictBanner
        state="unreadable"
        title={stl || broken ? "We can't read this model" : "We can't set up this model"}
        aside={broken ? undefined : plainNote(error)}
        actions={
          <PrimaryActionBar
            open={open}
            // The same bytes would only fail again.
            actions={{ kind: 'unreadable', again: broken ? undefined : project.again }}
          />
        }
      >
        {stl
          ? 'The .stl file looks damaged or empty. Download it again, or export it again from the program that made it.'
          : broken
          ? 'This .3mf is damaged, or there is no model in it. Download it again, or save the project again in the program that made it.'
          : 'It needs to be a .3mf with at least one model in it, and no more than four filaments printing at the same height.'}
      </VerdictBanner>
    );
  const review = reviewProject(project);
  const example = source.origin === 'example';
  const setupNote = example || (myU1.synced && myU1.setup.nozzleMm === project.choices.nozzleMm)
    ? undefined
    : myU1.detected || (myU1.synced && myU1.setup.nozzleMm !== project.choices.nozzleMm)
      ? 'Check the filaments and nozzle sizes below. Your U1 reports different or incomplete settings.'
      : myU1.usingPrinter
        ? 'Using the last U1 setup. Check the spools and nozzle sizes before printing.'
        : !project.choices.match && !project.stl
          ? 'Using the file’s filaments. Check the spools and nozzle sizes before printing.'
          : myU1.state === 'stock'
            ? 'Using default filaments. Check the spools and nozzle sizes on your U1.'
            : 'Using your saved settings. Check the spools and nozzle sizes on your U1.';
  // Wait for the split too, so "Save for Orca" never turns into another button under the pointer.
  const clash = !!review?.warnings.some((w) => bedClash(w.text));
  if (!data || !review || (clash && split.pending))
    return (
      <VerdictBanner
        title={project.pending ? 'Updating your model' : 'Setting up your model'}
        // No button yet, not even on an example, so none changes its job under the pointer.
        actions={<PrimaryActionBar open={open} actions={{ kind: 'waiting' }} />}
      />
    );

  const fileName = savedName(source, project.choices.nozzleMm, data.contentId);
  const saveFile = () => {
    download(binary(data.output3mfBytes, 'model/3mf'), fileName);
    project.setExported(true);
  };
  const bridgeActive =
    link.hasServer &&
    link.isLoopback &&
    !link.demoMode &&
    link.orca.available &&
    link.orca.enabled;

  const openProjectInOrca = async (verified?: string, ref?: string | null) => {
    if (openAbortRef.current) return;
    const ctrl = new AbortController();
    openAbortRef.current = ctrl;
    setOpening(true);
    setOrcaNotice(null);
    try {
      const bytes = verified ? decodeBase64Bytes(verified) : data.output3mfBytes;
      const name = verified ? `${stem(source.name)}-verified.gcode.3mf` : fileName;
      const res = await link.openInOrca(bytes, name, ref, ctrl.signal);
      if (!ctrl.signal.aborted)
        setOrcaNotice(res.ok ? `Sent ${res.filename ?? name} to Snapmaker Orca.`
          : (res.error ?? 'Save the file and open it in Snapmaker Orca.'));
    } catch {
      if (!ctrl.signal.aborted) setOrcaNotice('Could not open the file. Try slicing it again.');
    } finally {
      if (openAbortRef.current === ctrl) {
        openAbortRef.current = null;
        setOpening(false);
      }
    }
  };

  const runSliceVerify = async () => {
    if (sliceAbortRef.current) return;
    const ctrl = new AbortController();
    sliceAbortRef.current = ctrl;
    setOrcaNotice(null);
    setSliceRun({ phase: 'running', startedAt: Date.now() });
    try {
      const res = await link.sliceAndVerify(
        data.output3mfBytes,
        {
          inferredMaterials: project.polymers && !keepMaterials ? inferredMaterials : undefined,
          nozzleMm: project.choices.nozzleMm,
          polymers: keepMaterials ? undefined : project.polymers,
        },
        ctrl.signal,
      );
      if (!ctrl.signal.aborted) {
        const done = { phase: 'done', result: res } as const;
        recordSlice(holdKey, sliceHold(done));
        setSliceRun(done);
      }
    } catch (err) {
      if (ctrl.signal.aborted) return;
      const failed = {
        phase: 'error',
        message: err instanceof Error ? err.message : 'Slice request failed.',
      } as const;
      recordSlice(holdKey, sliceHold(failed));
      setSliceRun(failed);
    } finally {
      if (sliceAbortRef.current === ctrl) sliceAbortRef.current = null;
    }
  };

  const offer = review.receipt.assumedObjectFilaments ? undefined : supportOffer(project, review);
  // Two or more plates that suit their filaments. The split says all that the bed notes say.
  const apart = review.problems.length ? undefined : split.found;
  const warnings = apart ? review.warnings.filter((w) => !bedClash(w.text)) : review.warnings;
  const splitOffer = apart && { label: apart.label, act: showSplit };
  const actions: Actions = example
    ? {
        kind: 'example',
        busy,
        download: review.problems.length ? undefined : saveFile,
        support: offer,
        split: splitOffer,
        led: ledOn,
      }
    : {
        kind: 'model',
        busy,
        blocked: !!review.problems.length,
        save: saveFile,
        openOrca: bridgeActive ? () => void openProjectInOrca() : undefined,
        sliceVerify: bridgeActive && link.orca.paired && !review.receipt.assumedObjectFilaments
          ? () => void runSliceVerify() : undefined,
        support: offer,
        split: splitOffer,
        led: ledOn,
      };
  // The two areas are measured right below, so the answer says what they mean instead.
  const bare =
    unsupported(project, review) &&
    !review.receipt.assumedObjectFilaments &&
    !review.problems.length &&
    !review.warnings.length &&
    !review.unsure;

  const actionNode = opening ? (
    <U1Activity compact label="Opening in Snapmaker Orca" />
  ) : sliceRun ? (
    <SliceRun
      state={sliceRun}
      onCancel={() => {
        sliceAbortRef.current?.abort();
        sliceAbortRef.current = null;
        setSliceRun(null);
      }}
      onOpenProject={() => void openProjectInOrca()}
      onOpenVerified={() => {
        if (sliceRun.phase !== 'done' || !sliceRun.result.output3mfBase64) return;
        void openProjectInOrca(sliceRun.result.output3mfBase64, sliceRun.result.checkedRefId);
      }}
      onSaveVerified={() => {
        if (sliceRun.phase !== 'done' || !sliceRun.result.output3mfBase64) return;
        const verifiedBytes = decodeBase64Bytes(sliceRun.result.output3mfBase64);
        download(binary(verifiedBytes, 'model/3mf'), `${stem(source.name)}-verified.gcode.3mf`);
      }}
      onReset={() => setSliceRun(null)}
    />
  ) : (
    <PrimaryActionBar open={open} actions={actions} />
  );

  return (
    <VerdictBanner
      tone={held ? 'warn' : review.tone}
      title={held ? 'The last slice check did not pass' : apart ? apart.title : review.title}
      aside={orcaNotice ?? setupNote ?? (example ? undefined : 'Your original file is unchanged.')}
      done={conversionReceipt(project, review)}
      notes={[...(held ? [{ text: held }] : []), ...review.problems, ...warnings]}
      // The drawn views are on the page only when there is no 3D model to turn around.
      show={project.mesh ? undefined : project.inspect}
      actions={actionNode}
    >
      {apart
        ? apart.sentence
        : bare
        ? offer && !offer.peels
          ? 'The marked areas hang in the air. Turn on supports before you slice.'
          : 'The marked areas need support. Easy-peel uses a different filament where supports touch the part to help them come off.'
        : review.sentence}
    </VerdictBanner>
  );
}

/** The way from the saved project to a print. */
export function ModelHandoff({ source, project }: { source: Source; project: Project }) {
  const review = reviewProject(project);
  if (!project.exported || !review || !project.data) return null;
  const name = savedName(source, project.choices.nozzleMm, project.data.contentId);
  return (
    <div className="bench-handoff">
      <Handoff dismiss={() => project.setExported(false)}>
        <h2 className="label">
          Download requested: <SavedName name={name} />.
        </h2>
        <ModelSteps project={project} review={review} saved />
      </Handoff>
    </div>
  );
}
