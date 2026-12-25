import { U1Activity } from '../U1Activity';
import { useEffect, useLayoutEffect, useMemo, useState } from 'react';
import { U1_REAL_BED_MESH } from '../../data/u1RealBedMesh';
import {
  analyzeBedTopography,
  isSafeSpot,
  liveBedMesh,
  meshIsLive,
  meshLabel,
  SAFE_ZONE,
  type BedMesh,
  type BedReport,
  type Footprint,
  type MeshOrigin,
  type Topography,
} from '../../lib/bedTopography';
import { drawplateWorker, onPublicSite } from '../../lib/drawplate';
import { stem } from '../../lib/sources';
import { useU1Link } from '../../lib/useU1Link';
import { download } from '../Inspector';
import type { Project } from '../ProjectMode';
import type { PlateOverlay } from '../ToolpathViewport';

/** A part to talk about when nothing with a size is open: a 68 by 30 mm bracket, centered. */
const EXAMPLE_FOOTPRINT: Footprint = { minX: 101, maxX: 169, minY: 120, maxY: 150 };

/** The connected printer's own mesh when the home server has one, else the captured one. */
function useMesh(open: boolean) {
  const { badgeState } = useU1Link();
  const [state, set] = useState<MeshOrigin & { mesh: BedMesh; staleAdaptive: boolean }>({
    mesh: U1_REAL_BED_MESH,
    source: 'captured',
    current: false,
    staleAdaptive: false,
  });
  useEffect(() => {
    if (!open || onPublicSite()) return;
    const controller = new AbortController();
    fetch('/api/u1/topography', { cache: 'no-store', signal: controller.signal })
      .then((res) => (res.ok ? (res.json() as Promise<Topography>) : undefined))
      .then((found) => {
        const live = liveBedMesh(found);
        if (live && !controller.signal.aborted) set({ source: 'printer', ...live });
      })
      // No home server here. The captured mesh is already showing, labelled as captured.
      .catch(() => undefined);
    return () => controller.abort();
    // Read again when the printer comes back, because the bed may have been probed since.
  }, [open, badgeState === 'live']);
  return { ...state, live: meshIsLive(state, badgeState), label: meshLabel(state, badgeState) };
}

type Rgb = readonly [number, number, number];
const LOW: Rgb = [200, 67, 18],
  MID: Rgb = [226, 205, 160],
  HIGH: Rgb = [13, 148, 136];
const blend = (a: Rgb, b: Rgb, t: number) => a.map((v, i) => v + (b[i] - v) * t);

/** Heights as color, with the safe zone, the part where it is and the part where it would be. */
function drawMesh({ heatmapGrid: g }: BedReport, part: Footprint, moved?: Footprint) {
  const size = 1024,
    cells = g.zUm.length;
  const heights = g.zUm.flat(),
    low = Math.min(...heights),
    range = Math.max(...heights) - low || 1;
  const small = document.createElement('canvas');
  small.width = small.height = cells;
  const pixels = small.getContext('2d')!.createImageData(cells, cells);
  g.zUm.forEach((row, j) =>
    row.forEach((z, i) => {
      const t = (z - low) / range;
      const rgb = t < 0.5 ? blend(LOW, MID, t * 2) : blend(MID, HIGH, t * 2 - 1);
      // The picture's top row is the back of the plate.
      pixels.data.set([...rgb, 214], ((cells - 1 - j) * cells + i) * 4);
    }),
  );
  small.getContext('2d')!.putImageData(pixels, 0, 0);

  const image = document.createElement('canvas');
  image.width = image.height = size;
  const c = image.getContext('2d')!;
  // Half a cell in on each side puts every probed height where it was probed.
  c.drawImage(small, 0.5, 0.5, cells - 1, cells - 1, 0, 0, size, size);
  const x = (mm: number) => ((mm - g.minX) / (g.maxX - g.minX)) * size,
    y = (mm: number) => size - ((mm - g.minY) / (g.maxY - g.minY)) * size;
  const outline = (f: Footprint, color: string, width: number, dash: number[] = []) => {
    c.strokeStyle = color;
    c.lineWidth = width;
    c.setLineDash(dash);
    c.strokeRect(x(f.minX), y(f.maxY), x(f.maxX) - x(f.minX), y(f.minY) - y(f.maxY));
  };
  outline(SAFE_ZONE, 'rgb(255 255 255 / 90%)', 5, [20, 14]);
  outline(part, '#161716', 6, moved ? [14, 10] : []);
  if (moved) {
    outline(moved, '#ffffff', 14);
    outline(moved, '#0f5f58', 6);
  }
  return image;
}

/** A move smaller than this, or a gain smaller than this, is not worth making. */
const WORTH_MM = 2,
  WORTH_TIMES = 1.15;

function useBedMesh(open: boolean, footprint: Footprint | undefined) {
  const { mesh, live, label, staleAdaptive } = useMesh(open);
  const part = footprint ?? EXAMPLE_FOOTPRINT;
  const { minX, maxX, minY, maxY } = part;
  const spotKey = `${minX},${maxX},${minY},${maxY}`;
  const [state, set] = useState<{
    mesh: BedMesh;
    spotKey: string;
    part: Footprint;
    report?: BedReport;
    problem?: boolean;
  }>({
    mesh,
    spotKey,
    part,
  });
  useEffect(() => {
    if (!open) return;
    let stale = false;
    const spot = { minX, maxX, minY, maxY };
    drawplateWorker
      .analyzeBedTopography(mesh, spot)
      // A browser that cannot run the engine can still do this much arithmetic.
      .catch(() => null)
      // An engine build with a wider safe zone may pick a spot the check before Layer 1 refuses.
      .then((found) =>
        found && (!found.optimalPlacement || isSafeSpot(found.optimalPlacement, spot))
          ? found
          : analyzeBedTopography(mesh, spot),
      )
      .then(
        (report) => !stale && set({ mesh, spotKey, part: spot, report }),
        () => !stale && set({ mesh, spotKey, part: spot, problem: true }),
      );
    return () => {
      stale = true;
    };
  }, [open, mesh, spotKey, minX, maxX, minY, maxY]);

  const current = state.mesh === mesh && state.spotKey === spotKey ? state : undefined;
  const report = current?.report;
  const problem = current?.problem;
  const activePart = current?.part ?? { minX, maxX, minY, maxY };
  const at = report?.optimalPlacement;
  const worth =
    !!at && at.warpReductionFactor >= WORTH_TIMES && Math.hypot(at.dxMm, at.dyMm) >= WORTH_MM;
  const overlay = useMemo(() => {
    if (!open || !report) return undefined;
    const f = activePart;
    const moved =
      worth && at
        ? {
            minX: f.minX + at.dxMm,
            maxX: f.maxX + at.dxMm,
            minY: f.minY + at.dyMm,
            maxY: f.maxY + at.dyMm,
          }
        : undefined;
    const { minX, maxX, minY, maxY } = report.heatmapGrid;
    return { image: drawMesh(report, f, moved), minX, maxX, minY, maxY };
  }, [open, report, activePart, worth, at]);

  return {
    live,
    label,
    staleAdaptive,
    report,
    problem,
    /** The part the report is about. */
    part: activePart,
    example: !footprint,
    worth,
    overlay,
  };
}

const um = (v: number) => v.toFixed(1) + ' µm';
/** To a tenth. Rounding to whole mm could push the part back over the edge of the safe zone. */
const signed = (v: number) => (v > 0 ? '+' : '') + v.toFixed(1);

export function BedMeshPanel({
  open,
  footprint,
  project,
  lay,
}: {
  /** Closed, it keeps its last answer for the next time. */
  open: boolean;
  footprint?: Footprint;
  /** The open model, when there is one. A sliced print cannot be moved here. */
  project?: Project;
  /** Puts the picture of the heights on the plate, or takes it off again. */
  lay: (overlay?: PlateOverlay) => void;
}) {
  const { live, label, staleAdaptive, report, problem, part, example, worth, overlay } = useBedMesh(open, footprint);
  const [said, say] = useState<{ part: Footprint; words: string }>();
  const [busy, work] = useState(false);
  useLayoutEffect(() => {
    lay(overlay);
    return () => lay(undefined);
  }, [overlay, lay]);
  if (!open) return null;
  const at = report?.optimalPlacement;
  const w = part.maxX - part.minX,
    h = part.maxY - part.minY;
  const orca = at && `X ${(at.optMinX + w / 2).toFixed(1)}, Y ${(at.optMinY + h / 2).toFixed(1)}`;
  const bytes = project?.source?.origin === 'user' ? project.data?.output3mfBytes : undefined;

  const move = async () => {
    if (!at) return;
    const byHand = `In Snapmaker Orca, put the object's position at ${orca}, then slice.`;
    if (!bytes || !project?.source) return say({ part, words: byHand });
    work(true);
    try {
      const moved = await drawplateWorker.translate3mfXy(bytes, at.dxMm, at.dyMm);
      if (!moved) return say({ part, words: byHand });
      download(
        new Blob([moved.slice()], { type: 'model/3mf' }),
        `${stem(project.source.name)}-flat-spot.3mf`,
      );
      say({
        part,
        words: 'Saved a moved copy. Open it in Snapmaker Orca, check the prime tower, then slice.',
      });
    } catch {
      say({ part, words: byHand });
    } finally {
      work(false);
    }
  };

  // The captured adaptive mesh belongs to someone else's print, so it covers nothing here.
  const adaptive = live ? report?.adaptiveFeasibility : null;
  return (
    <section className="bed-panel" aria-labelledby="bed-title">
      <div className="bed-head">
        <h3 className="label" id="bed-title">
          Bed height
        </h3>
        <p className="small muted">
          {label}
        </p>
      </div>
      {!report ? (
        problem ? <p role="alert">This part does not fit on the plate.</p> : <U1Activity compact label="Checking bed height" />
      ) : (
        <>
          <p className="bed-answer" role="status">
            {example ? 'A 68 × 30 mm part in the middle' : 'This part'} spans{' '}
            <strong className="number">{um(report.currentWarpUm)}</strong> of bed height.
            {worth && at && (
              <>
                {' '}
                The flattest safe spot spans{' '}
                <strong className="number">{um(at.optimalWarpUm)}</strong>,{' '}
                {at.warpReductionFactor.toFixed(1)} times flatter.
              </>
            )}
            {!worth && at && ' It is already about as flat as this bed gets.'}
            {!at && ' It is too large to move inside the safe zone.'}
          </p>
          <dl className="bed-facts">
            <div>
              <dt>Whole bed</dt>
              <dd className="number">{um(report.bedSpanUm)}</dd>
            </div>
            <div>
              <dt>Z-fade end</dt>
              <dd className="number">
                {report.fadeEndMm.toFixed(1)} mm{report.fadeDisabled && ', off'}
              </dd>
            </div>
            {worth && at && (
              <div>
                <dt>Flattest spot</dt>
                <dd className="number">
                  Corner at X{at.optMinX.toFixed(1)}, Y{at.optMinY.toFixed(1)} (dx{' '}
                  {signed(at.dxMm)}, dy {signed(at.dyMm)} mm)
                </dd>
              </div>
            )}
            {staleAdaptive && (
              <div>
                <dt>Adaptive mesh</dt>
                <dd>From an earlier job, not used</dd>
              </div>
            )}
            {adaptive && (
              <div>
                <dt>Adaptive mesh</dt>
                <dd>
                  {adaptive.fitsCurrent
                    ? 'Covers this part'
                    : adaptive.translationFeasible
                      ? 'Does not cover this spot'
                      : 'Smaller than this part'}
                </dd>
              </div>
            )}
          </dl>
          {report.gradientWarning && (
            <p className="small">The bed is steep under this part. Watch the first layer.</p>
          )}
          <p className="bed-key small muted">
            <span className="bed-ramp" aria-hidden="true" />
            Red is low, teal is high. The dashed line is the safe zone.
          </p>
          {worth && (
            <div className="bed-actions">
              <button type="button" className="btn btn-raised" disabled={busy} onClick={move}>
                {busy ? <U1Activity compact label="Moving the model" /> : 'Use flattest spot'}
              </button>
            </div>
          )}
          {said?.part === part && (
            <p className="small" role="status">
              {said.words}
            </p>
          )}
        </>
      )}
    </section>
  );
}
