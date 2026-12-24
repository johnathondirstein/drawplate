import { U1Activity } from '../U1Activity';
import { useEffect, useMemo, useRef, useState } from 'react';
import { footprintOfMoves, footprintOfTriangles } from '../../lib/bedTopography';
import { isPlaced, SCAR_BED } from '../../lib/drawplate';
import { hasFlowLimit } from '../../lib/severity';
import { supportReview } from '../../lib/support';
import { later } from '../../lib/later';
import { capText, reviewCheck, type Check } from '../CheckMode';
import { Play, Segments, StateIcon, StatusPill } from '../Inspector';
import { reviewProject, sizeText, type Project } from '../ProjectMode';
import type { PlateOverlay } from '../ToolpathViewport';
import { InspectionViews } from './InspectionGallery';
import { LayerStrip } from './LayerStrip';
import { releaseTint, ScarKey } from './ScarReadout';
import { shareCard } from './shareCard';

const Viewport = later(() => import('../ToolpathViewport').then((m) => m.default));
// Each of these is behind a button, so it comes after the plate.
const SupportDetail = later(() => import('./SupportDetail').then((m) => m.SupportDetail));
const BedMeshPanel = later(() => import('./BedMeshPanel').then((m) => m.BedMeshPanel));
const ShareCardButton = later(() => import('./ShareCardButton').then((m) => m.ShareCardButton));

/** The bed panel before its script is here. It opens with these same words. */
const bedWaiting = (
  <section className="bed-panel">
    <div className="bed-head">
      <h3 className="label">Bed height</h3>
    </div>
    <U1Activity compact label="Checking bed height" />
  </section>
);

/** True from two frames after `ready` on: by then the answer beside the plate has been drawn. */
function useAfterPaint(ready: boolean) {
  const [painted, setPainted] = useState(false);
  useEffect(() => {
    if (!ready || painted) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => setPainted(true));
    });
    return () => cancelAnimationFrame(frame);
  }, [ready, painted]);
  return painted;
}

/** One line: how big the model is and where it sits, or what the moves are. */
function caption(project: Project | undefined, drawn: boolean) {
  if (!project)
    return 'Toolpath preview. Drag to turn.';
  const centered = reviewProject(project)?.diff.autoCentered;
  const place = [project.size && sizeText(project.size), centered && 'auto-centered']
    .filter(Boolean)
    .join(', ');
  return [
    place && place[0].toUpperCase() + place.slice(1) + '.',
    drawn ? 'Six views of the model on the plate.' : 'Drag to turn.',
  ]
    .filter(Boolean)
    .join(' ');
}

/** There is overhang painted on the 3D model, so it can be looked at from both sides. */
export const showsScars = (project: Project) =>
  !!project.mesh?.scarClasses && (reviewProject(project)?.scarMap?.totalAreaCm2 ?? 0) > 0;

/** The build plate with one line of words over it and one row of controls under it. */
export function PlateStage({
  check,
  project,
  lost,
  lose,
  retry,
  slate,
  underside,
  look,
  loaded,
}: {
  check: Check;
  /** Set when the open file is a model rather than a sliced print. */
  project?: Project;
  /** This browser has no 3D, or it was taken away. */
  lost: boolean;
  lose: () => void;
  retry: () => void;
  /** The dark theme is on. */
  slate: boolean;
  /** The model is seen from below. */
  underside: boolean;
  look: (underside: boolean) => void;
  /** The filaments in My U1, for the picture to save. */
  loaded: string[];
}) {
  // A model without triangles still has its six drawn views, so the plate is never an empty box.
  const drawn = !!project?.data && !project.mesh;
  const review = project && reviewProject(project);
  const scars = !!project && showsScars(project);
  const heat = !project && check.view.color === 'Workload';
  /** Nothing until the first time it is asked for. */
  const [mesh, showMesh] = useState<boolean>();
  const [overlay, lay] = useState<PlateOverlay>();
  const checking = project ? !project.data : !check.view.data;
  // The answer comes first. The 3D view waits until that is drawn, and the parts behind buttons follow it.
  const answered = useAfterPaint(!checking);
  useEffect(() => {
    if (answered) for (const part of [BedMeshPanel, project ? ShareCardButton : SupportDetail]) void part.load();
  }, [answered, !!project]);
  // What the 3D view last drew. While that same file is read again with another setting, the view is
  // hidden instead of taken down, so it comes back at the angle the visitor left it.
  const drawing = project ? project.source : check.source;
  const shown = useRef<object>(undefined);
  if (!checking) shown.current = drawn ? undefined : drawing;
  const held = checking && !!drawing && shown.current === drawing;
  const waitLabel = project ? 'Preparing your model' : 'Your plate will appear here';
  // Only the bed panel asks for it, and it takes a walk over every move of the print.
  const measured = mesh !== undefined;
  const footprint = useMemo(
    () =>
      !measured
        ? undefined
        : project
          ? project.mesh && footprintOfTriangles(project.mesh.positions)
          : check.view.data && footprintOfMoves(check.view.data.segments),
    [measured, project?.mesh, check.view.data, !!project],
  );
  const supports = useSupportView(check, !project);
  return (
    <div className="chamber" data-support={supports.open || undefined}>
      {supports.open && check.data && (
        <SupportDetail data={check.data} review={supports.review!} plate={supports.close} />
      )}
      {/* The plate stays mounted underneath, so going back finds it as it was left. */}
      <div className="stage-bar" hidden={supports.open}>
        <div className="stage-notes">
          {!project && check.previewing && (
            <p className="stage-copy" role="status">
              <StateIcon tone="pass" size={18} />
              Showing the fixed copy{' '}
              <StatusPill tone="pass">Layer {check.view.layer}</StatusPill>
            </p>
          )}
          {/* The key to the heatmap colors is news, so small screens keep it. */}
          <p role={heat ? 'status' : undefined}>
            {checking ? 'Working in this tab.' : heat
              ? check.data && !hasFlowLimit(check.data.meta.report)
                ? 'No flow limit is known for this file, so the colors are not a check.'
                : `${slate ? 'Brighter' : 'Darker'} teal is closer to the flow limit. Orange marks a problem.`
              : caption(project, drawn)}
          </p>
          {lost && (
            <p role="status">
              3D is not available in this browser.{' '}
              <button type="button" className="text-link" onClick={retry}>
                Try 3D again
              </button>
            </p>
          )}
        </div>
        <div className="stage-tools">
          {!project && <Pills check={check} />}
          {supports.review && (
            <button ref={supports.toggle} type="button" className="btn btn-quiet" onClick={supports.show}>
              Show support contact
            </button>
          )}
          {scars && (
            <Segments
              label="Side of the model"
              items={['From below', 'From above'] as const}
              value={underside ? 'From below' : 'From above'}
              set={(side) => look(side === 'From below')}
            />
          )}
          {!drawn && (
            <button
              type="button"
              className="btn btn-quiet"
              aria-pressed={!!mesh}
              onClick={() => {
                // The heights lie on the plate, which is only seen from above.
                if (!mesh && scars && underside) look(false);
                showMesh(!mesh);
              }}
            >
              Show bed height
            </button>
          )}
        </div>
      </div>
      <div className="chamber-body" data-mesh={(mesh && !drawn) || undefined} hidden={supports.open}>
        <div className="chamber-view" data-drawn={drawn || undefined}>
          {(checking || (!drawn && !answered)) && (
            <U1Activity label={checking ? waitLabel : 'Drawing the plate'} />
          )}
          {drawn && project && <InspectionViews project={project} />}
          {(checking ? held : !drawn && answered) && (
            <Viewport
              waiting={!checking && <U1Activity label="Drawing the plate" />}
              view={check.view}
              away={checking}
              mesh={project?.mesh}
              subject={drawing}
              plate={check.plate?.entryName}
              cut={project?.cut}
              flat={lost}
              onLost={lose}
              reset={check.reset}
              slate={slate}
              projectPreset={underside ? 'underside' : 'iso'}
              scarColor={scars ? (review?.release ? releaseTint(slate) : SCAR_BED) : undefined}
              overlay={overlay}
            />
          )}
        </div>
        {mesh !== undefined && (
          <BedMeshPanel
            waiting={mesh && bedWaiting}
            open={mesh && !drawn}
            footprint={footprint}
            project={project}
            lay={lay}
          />
        )}
      </div>
      {/* From above no overhang is in sight, so there are no colors to explain. */}
      {scars && underside && review && <ScarKey review={review} />}
      {project ? (
        !drawn && (
          <SliceDock project={project} card={review && shareCard(project, review, loaded)} />
        )
      ) : (
        !supports.open && <LayerDock check={check} />
      )}
    </div>
  );
}

/** The support close-up of a checked print. A new file, plate or camera move goes back to the plate. */
function useSupportView(check: Check, printed: boolean) {
  const data = printed && !check.previewing ? check.data : undefined;
  const review = useMemo(() => data && supportReview(data.meta.report), [data]);
  const [opened, setOpened] = useState<{ ticket: object; aim: number }>();
  const open = !!review && opened?.ticket === check.ticket && opened.aim === check.reset;
  const toggle = useRef<HTMLButtonElement>(null);
  const back = useRef(false);
  useEffect(() => {
    // The button is only there to take focus once the plate is showing again.
    if (open || !back.current) return;
    back.current = false;
    toggle.current?.focus();
  }, [open]);
  return {
    review,
    open,
    toggle,
    async show() {
      if (check.view.playing) check.togglePlayback();
      // The plate stays until there is something to show in its place.
      await SupportDetail.load();
      setOpened({ ticket: check.ticket, aim: check.reset });
    },
    close(layer?: number) {
      back.current = true;
      setOpened(undefined);
      if (layer !== undefined) check.step(layer);
    },
  };
}

/** What to look at. */
function Pills({ check }: { check: Check }) {
  const { view, selected, previewing, fixed, total } = check;
  if (!total) return null;
  const heat = view.color === 'Workload';
  // Modeled flow is not a jam anyone has seen.
  const word = selected?.code === 'VOLUMETRIC_OVERFLOW' ? 'spot' : 'problem';
  // In the fixed copy the spot is still worth a look, but it is no longer a problem.
  const spot = previewing ? 'fix' : word;
  // Stays after a switch back to the original, so the two can be compared as often as you like.
  const showCompare = !!fixed;
  return (
    <div className="stage-keys">
      {selected && isPlaced(selected) && (
        <button type="button" className="btn btn-quiet" onClick={check.zoom}>
          {view.focus ? 'Show whole print' : `Zoom to ${spot}`}
        </button>
      )}
      {showCompare && (
        <Segments
          label="Compare original and fixed copy"
          visibleLabel="Showing:"
          items={['Original', 'Fixed copy'] as const}
          value={previewing ? 'Fixed copy' : 'Original'}
          set={(v) => check.showFixed(v === 'Fixed copy')}
        />
      )}
      <Segments
        label="Plate colors"
        visibleLabel="Color by:"
        items={['Filament', 'Flow'] as const}
        value={heat ? 'Flow' : 'Filament'}
        set={(v) => check.setColor(v === 'Flow' ? 'Workload' : 'Filament')}
      />
    </div>
  );
}

/** Slides a cut down through the model. All the way right shows the whole thing. */
function SliceDock({
  project,
  card,
}: {
  project: Project;
  /** Only there once a release layer is planned, because before that there is no "after". */
  card?: ReturnType<typeof shareCard>;
}) {
  const { mesh, share, height, cutAt } = project;
  const slider = useRef<HTMLInputElement>(null);
  const full = share >= 100;
  return (
    <div className="dock dock-slice">
      <label className="slice">
        <span>Slice height</span>
        <input
          ref={slider}
          type="range"
          min="2"
          max="100"
          value={share}
          disabled={!mesh}
          aria-valuetext={full ? 'Full' : height.toFixed(1) + ' mm'}
          onChange={(e) => cutAt(+e.target.value)}
        />
        <span className="slice-reading number">{full ? 'Full' : height.toFixed(1) + ' mm'}</span>
      </label>
      {/* Both keep their place while hidden, so the slider never moves under your finger. */}
      <div className="slice-end" data-share={!!card || undefined}>
        <div className="slice-full" data-off={full || undefined}>
          <button
            type="button"
            className="btn btn-quiet"
            onClick={() => {
              cutAt(100);
              slider.current?.focus();
            }}
          >
            Show full height
          </button>
        </div>
        {card && (
          <div className="slice-share" data-off={!full || undefined}>
            <ShareCardButton
              key={card.name}
              card={card}
              waiting={
                <button type="button" className="btn btn-quiet" disabled>
                  Save comparison image
                </button>
              }
            />
          </div>
        )}
      </div>
    </div>
  );
}

/** Playback and the layer strip for a sliced print. */
export function LayerDock({ check }: { check: Check }) {
  const { view, total, data, original } = check;
  if (!total || !data) return <div className="dock dock-wait" />;
  const { layer, all, playing, playSpeed } = view;
  const { flow } = reviewCheck(check);
  return (
    <div className="dock dock-layers">
      <Play playing={playing} toggle={check.togglePlayback} />
      <button
        type="button"
        className="btn btn-quiet btn-icon"
        aria-label="Previous layer"
        onClick={() => check.step(layer - 1)}
        disabled={layer <= 1}
      >
        <Arrow d="M10 3 5 8l5 5" />
      </button>
      <LayerStrip
        data={data}
        original={original}
        layer={layer}
        step={check.step}
      />
      <button
        type="button"
        className="btn btn-quiet btn-icon"
        aria-label="Next layer"
        onClick={() => check.step(layer + 1)}
        disabled={layer >= total}
      >
        <Arrow d="m6 3 5 5-5 5" />
      </button>
      {/* The key to the dashed line sits beside the strip, so it never covers a bar. */}
      <span className="number layer-count">
        <span>
          Layer {layer} of {total}
        </span>
        {hasFlowLimit(data.meta.report) && (
          <span className="layer-key">
            <svg width="16" height="2" aria-hidden="true">
              <line x2="16" y1="1" y2="1" stroke="var(--ink)" strokeWidth="2" strokeDasharray="4 2" />
            </svg>
            {flow ? `${capText(flow.cap)} mm³/s limit` : 'Flow limit'}
          </span>
        )}
      </span>
      <button
        type="button"
        className="btn btn-quiet number dock-speed"
        title="Change playback speed"
        aria-label={`Speed ${playSpeed}×. Change playback speed`}
        onClick={check.cycleSpeed}
      >
        <span className="wide-only">Speed</span>
        <span>{playSpeed}×</span>
      </button>
      <button
        type="button"
        className="btn btn-quiet"
        aria-pressed={!all}
        onClick={() => check.setAll(!all)}
      >
        Single layer
      </button>
    </div>
  );
}

function Arrow({ d }: { d: string }) {
  return (
    <svg
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={d} />
    </svg>
  );
}
