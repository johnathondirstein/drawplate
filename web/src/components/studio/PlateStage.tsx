import { U1Activity } from '../U1Activity';
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { footprintOfMoves, footprintOfTriangles, onFirstPlate } from '../../lib/bedTopography';
import { isPlaced, SCAR_BED } from '../../lib/drawplate';
import { hasFlowLimit } from '../../lib/severity';
import { supportReview } from '../../lib/support';
import { later } from '../../lib/later';
import { HEATED_CORE, placementOverflow } from '../../lib/verdictScope';
import { capText, reviewCheck, type Check } from '../CheckMode';
import { Chevron, Play, Popover, Segments } from '../Inspector';
import { reviewProject, type Project, type ProjectReview } from '../ProjectMode';
import type { PlateOverlay, View } from '../ToolpathViewport';
import { InspectionViews } from './InspectionGallery';
import { LayerStrip } from './LayerStrip';
import type { Spot } from './plateSpot';
import { releaseTint } from './ScarReadout';
import { shareCard } from './shareCard';
import type { TowerWork } from './useTowerMove';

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

/** There is overhang painted on the 3D model, so it can be looked at from both sides. */
export const showsScars = (project: Project) =>
  !!project.mesh?.scarClasses && (reviewProject(project)?.scarMap?.totalAreaCm2 ?? 0) > 0;

/** The spot a problem print is about, as one reading pinned to the plate. */
function flowSpot(check: Check): Spot | undefined {
  const { selected, previewing } = check;
  const { flow } = reviewCheck(check);
  if (!flow || !selected || !isPlaced(selected)) return undefined;
  const fixed = previewing && flow.after != null;
  return {
    at: [selected.xMm, selected.yMm, selected.zMm],
    value: fixed ? flow.after! : flow.before,
    unit: 'mm³/s',
    digits: 2,
    note: `${fixed ? 'under' : 'over'} the ${capText(flow.cap)} limit`,
    limit: flow.cap,
    tone: fixed ? 'safe' : 'fault',
  };
}

/** The middle of the overhang that hangs over the bed, with its measured area. */
function scarSpot({ mesh }: Project, review?: ProjectReview): Spot | undefined {
  const area = review?.scarMap?.bedAreaCm2 ?? 0;
  if (!mesh?.scarClasses || !area) return undefined;
  const sum = [0, 0, 0];
  let n = 0;
  mesh.scarClasses.forEach((kind, t) => {
    if (kind !== 1 || !onFirstPlate(mesh.positions, t * 9)) return;
    for (let i = 0; i < 9; i++) sum[i % 3] += mesh.positions[t * 9 + i];
    n += 3;
  });
  if (!n) return undefined;
  const release = review?.release;
  return {
    at: [sum[0] / n, sum[1] / n, sum[2] / n],
    value: area,
    unit: 'cm²',
    digits: 1,
    note: release ? `${release.material} release layer` : 'needs support',
    // The red is already on the part, so the words are the part that has to stand off it.
    tone: 'plain',
  };
}

/** The build plate, standing on the page itself, with one row of controls under it. */
export function PlateStage({
  check: own,
  tower,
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
  /** The prime tower, when it stands off the probed bed. */
  tower?: TowerWork;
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
  // With the tower moved, the plate and its layers show that copy as the engine read it back.
  const moved = tower?.showing ? tower.data : undefined;
  const check = useMemo(
    () => (moved ? { ...own, data: moved, view: { ...own.view, data: moved } } : own),
    [own, moved],
  );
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
  const copy = moved ? tower?.drawn?.after : tower?.drawn?.before;
  const over = !project && check.data && placementOverflow(check.data.meta.report);
  const marked = useMemo(
    () => (project ? undefined : flowSpot(own)),
    [own.selected, own.previewing, own.fixed, own.original, own.fix, !!project],
  );
  const scarred = useMemo(
    () => (project && scars && underside && project.share >= 100 ? scarSpot(project, review) : undefined),
    [project?.mesh, project?.share, project?.data, scars, underside],
  );
  // The pinned reading says what the red pin would, so there is only ever one of the two.
  const spot = checking ? undefined : (marked ?? copy?.spot ?? scarred);
  const view = useMemo(
    () => (spot && check.view.marker ? { ...check.view, marker: undefined } : check.view),
    [!!spot, check.view],
  );
  const compare = !project && !supports.open && (check.fixed || tower?.data);
  const trigger = useRef<HTMLDivElement>(null);
  supports.toggle.current = trigger.current?.querySelector('button') ?? null;
  const dock = project ? !drawn : !supports.open;
  return (
    <div className="chamber" data-support={supports.open || undefined}>
      {supports.open && check.data && (
        <SupportDetail data={check.data} review={supports.review!} plate={supports.close} />
      )}
      {/* The plate stays mounted underneath, so going back finds it as it was left. */}
      <div className="chamber-view" data-drawn={drawn || undefined} hidden={supports.open}>
        {(checking || (!drawn && !answered)) && (
          <U1Activity label={checking ? waitLabel : 'Drawing the plate'} />
        )}
        {drawn && project && <InspectionViews project={project} />}
        {(checking ? held : !drawn && answered) && (
          <Viewport
            waiting={!checking && <U1Activity label="Drawing the plate" />}
            view={view}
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
            box={copy?.tower.probed ?? (over ? HEATED_CORE : undefined)}
            tower={copy?.tower}
            spot={spot}
          />
        )}
      </div>
      {dock && (
        <div className="under-plate">
          {project ? (
            <SliceDock project={project} />
          ) : (
            <LayerDock check={check} />
          )}
          {!checking && (
            <div ref={trigger}>
              <Popover className="view-tools" label="View options" buttonClass="btn btn-quiet" button={<>View <Chevron /></>}>
                {(close) => (
                  <ViewTools
                    check={project ? undefined : check}
                    close={close}
                    support={supports.review ? supports.show : undefined}
                    bed={!!mesh}
                    toggleBed={() => {
                      // The heights lie on the plate, which is only seen from above.
                      if (!mesh && scars && underside) look(false);
                      showMesh(!mesh);
                    }}
                    full={project && project.share < 100 ? () => project.cutAt(100) : undefined}
                    card={review && project && shareCard(project, review, loaded)}
                  />
                )}
              </Popover>
            </div>
          )}
        </div>
      )}
      {compare && (
        <Segments
          label={check.fixed ? 'Compare original and fixed copy' : 'Prime tower'}
          items={check.fixed ? (['Original', 'Fixed copy'] as const) : (['As sliced', 'Moved by Drawplate'] as const)}
          value={check.fixed ? (check.previewing ? 'Fixed copy' : 'Original') : moved ? 'Moved by Drawplate' : 'As sliced'}
          set={(v) => {
            if (check.fixed) check.showFixed(v === 'Fixed copy');
            else tower?.show(v === 'Moved by Drawplate');
          }}
        />
      )}
      {scars && !checking && (
        <Segments
          label="Side of the model"
          items={['From below', 'From above'] as const}
          value={underside ? 'From below' : 'From above'}
          set={(side) => look(side === 'From below')}
        />
      )}
      {!project && check.previewing && (
        <p className="sr-only" role="status">
          Showing the fixed copy, layer {check.view.layer}.
        </p>
      )}
      {copy && (
        <p className="sr-only" role="status">
          {moved
            ? 'The moved copy: the prime tower stands inside the area the printer probes.'
            : 'As sliced: the prime tower stands partly outside the area the printer probes.'}
        </p>
      )}
      {heat && (
        <p className="plate-note" role="status">
          {check.data && !hasFlowLimit(check.data.meta.report)
            ? 'No flow limit is known for this file, so the colors are not a check.'
            : `${slate ? 'Brighter' : 'Darker'} teal is closer to the flow limit. Red marks a problem.`}
        </p>
      )}
      {lost && (
        <p className="plate-note" role="status">
          3D is not available in this browser.{' '}
          <button type="button" className="text-link" onClick={retry}>
            Try 3D again
          </button>
        </p>
      )}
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
  );
}

/** The support close-up of a checked print. A new file, plate or camera move goes back to the plate. */
function useSupportView(check: Check, printed: boolean) {
  const data = printed && !check.previewing ? check.data : undefined;
  const review = useMemo(() => data && supportReview(data.meta.report), [data]);
  const [opened, setOpened] = useState<{ ticket: object; aim: number }>();
  const open = !!review && opened?.ticket === check.ticket && opened.aim === check.reset;
  const toggle = useRef<HTMLButtonElement>(null) as { current: HTMLButtonElement | null };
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

/** The ways to look at the plate. They are only useful to someone who asks, so they wait behind one button. */
function ViewTools({
  check,
  close,
  support,
  bed,
  toggleBed,
  full,
  card,
}: {
  /** Set for a sliced print. */
  check?: Check;
  close: () => void;
  support?: () => void;
  bed: boolean;
  toggleBed: () => void;
  /** Puts a cut model back together. */
  full?: () => void;
  /** Only there once a release layer is planned, because before that there is no "after". */
  card?: ReturnType<typeof shareCard>;
}) {
  const view = check?.view;
  const { selected, previewing } = check ?? {};
  // Modeled flow is not a jam anyone has seen, and in the fixed copy the spot is no longer a problem.
  const spot = previewing ? 'fix' : selected?.code === 'VOLUMETRIC_OVERFLOW' ? 'spot' : 'problem';
  const go = (act: () => void) => () => {
    close();
    act();
  };
  return (
    <div className="view-list">
      {check && view && (
        <>
          {selected && isPlaced(selected) && (
            <button type="button" className="btn" onClick={go(check.zoom)}>
              {view.focus ? 'Show whole print' : `Zoom to ${spot}`}
            </button>
          )}
          <Segments
            label="Plate colors"
            visibleLabel="Color by"
            items={['Filament', 'Flow'] as const}
            value={view.color === 'Workload' ? 'Flow' : 'Filament'}
            set={(v) => check.setColor(v === 'Flow' ? 'Workload' : 'Filament')}
          />
          <Segments
            label="Layers to show"
            visibleLabel="Show"
            items={['All layers', 'Single layer'] as const}
            value={view.all ? 'All layers' : 'Single layer'}
            set={(v) => check.setAll(v === 'All layers')}
          />
          <div className="view-steps">
            <button type="button" className="btn btn-quiet" disabled={view.layer <= 1} onClick={() => check.step(view.layer - 1)}>
              Previous layer
            </button>
            <button type="button" className="btn btn-quiet" disabled={view.layer >= check.total} onClick={() => check.step(view.layer + 1)}>
              Next layer
            </button>
          </div>
          <button
            type="button"
            className="btn number"
            aria-label={`Speed ${view.playSpeed}×. Change playback speed`}
            onClick={check.cycleSpeed}
          >
            Playback speed {view.playSpeed}×
          </button>
        </>
      )}
      {full && (
        <button type="button" className="btn" onClick={go(full)}>
          Show full height
        </button>
      )}
      <button type="button" className="btn" aria-pressed={bed} onClick={go(toggleBed)}>
        {bed ? 'Hide bed height' : 'Show bed height'}
      </button>
      {support && (
        <button type="button" className="btn" onClick={go(support)}>
          Show support contact
        </button>
      )}
      {card && (
        <ShareCardButton
          key={card.name}
          card={card}
          waiting={
            <button type="button" className="btn btn-quiet" disabled>
              Save comparison image
            </button>
          }
        />
      )}
      <p className="small muted">Drawn from the {check ? 'moves in the file' : 'model'}. Drag to turn it.</p>
    </div>
  );
}

/** Slides a cut down through the model. All the way right shows the whole thing. */
function SliceDock({ project: { mesh, share, height, cutAt } }: { project: Project }) {
  const full = share >= 100;
  return (
    <label className="dock slice">
      <span>Slice height</span>
      <input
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
  );
}

/** Playback and the layer strip for a sliced print. */
export function LayerDock({ check }: { check: Check }) {
  const { view, total, data, original } = check;
  if (!total || !data) return <div className="dock dock-wait" />;
  const { layer, playing } = view;
  return (
    <div className="dock dock-layers">
      <Play playing={playing} toggle={check.togglePlayback} />
      <LayerStrip
        data={data}
        original={original}
        layer={layer}
        step={check.step}
      />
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
            Flow limit
          </span>
        )}
      </span>
    </div>
  );
}

const NOTHING: View = {
  layer: 1, all: true, color: 'Filament', preset: 'iso', playing: false, playSpeed: 1, scrubbed: false,
};

/** The lit plate with nothing on it: before a file is open, and when one could not be read. */
export function EmptyPlate({ slate, children }: { slate: boolean; children?: ReactNode }) {
  const [lost, setLost] = useState(false);
  const lose = useCallback(() => setLost(true), []);
  return (
    <div className="chamber">
      <div className="chamber-view">
        <Viewport view={NOTHING} flat={lost} onLost={lose} reset={0} slate={slate} />
        {children}
      </div>
    </div>
  );
}
