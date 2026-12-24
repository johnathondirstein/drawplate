import { useEffect, useState } from 'react';
import { CAPTURED_BAYS } from '../data/u1CapturedHardware';
import { drawplateWorker } from '../lib/drawplate';
import {
  solveHeads,
  type AssignmentSolver,
  type LiveHeadState,
  type SlicedHeadRequirement,
} from '../lib/headSolver';
import { Segments, StateIcon, Swatch } from './Inspector';
import { PhoneFold } from './PhoneFold';

/** The captured printer's four heads, in the engine's words. */
const LOADOUT: LiveHeadState[] = CAPTURED_BAYS.map((bay): LiveHeadState => {
  const active = bay.dock?.state === 'ACTIVATE';
  return {
    head: bay.head,
    material: bay.material,
    nozzleMm: bay.nozzleMm,
    // Head 4 is fed by hand: its feeder is empty and the sensor at the nozzle sees filament.
    feedState: bay.head === 4 ? 'empty' : 'loaded',
    disableAuto: bay.head === 4,
    filamentDetected: true,
    rfidPresent: true,
    rfidHotendMinC: bay.rfid?.hotendMinC ?? null,
    rfidHotendMaxC: bay.rfid?.hotendMaxC ?? null,
    rfidFirstLayerC: bay.rfid?.firstLayerTempC ?? null,
    pressureAdvance: bay.pressureAdvance,
    dockState: bay.dock?.state,
    parkPin: !active,
    activePin: active,
    grabValidPin: active,
  };
});

const tool = (toolIndex: number, material: string, temp: number): SlicedHeadRequirement => ({
  toolIndex,
  used: true,
  material,
  nozzleMm: 0.6,
  firstLayerTempC: temp,
  hasExplicitPa: true,
  layerHeightMm: 0.24,
});

const TWO_PLA = 'Four filaments',
  SWAPPABLE = 'Two filaments';
const PRESETS = [TWO_PLA, SWAPPABLE] as const;
const JOBS: Record<(typeof PRESETS)[number], SlicedHeadRequirement[]> = {
  [TWO_PLA]: [tool(0, 'PLA', 220), tool(1, 'PETG', 245), tool(2, 'PLA', 220), tool(3, 'TPU', 230)],
  [SWAPPABLE]: [tool(0, 'PLA', 220), tool(1, 'PETG', 245)],
};

export function HeadSolverCard() {
  const [preset, pick] = useState<(typeof PRESETS)[number]>(TWO_PLA);
  const job = JOBS[preset];
  const [engine, set] = useState<{ job: SlicedHeadRequirement[]; answer: AssignmentSolver }>();
  useEffect(() => {
    let stale = false;
    drawplateWorker.evaluateHeadContract(job, LOADOUT).then(
      (report) => {
        if (report && !stale) set({ job, answer: report.assignmentSolver });
      },
      // The same search runs here, so there is nothing to report.
      () => undefined,
    );
    return () => {
      stale = true;
    };
  }, [job]);
  const solved = engine?.job === job ? engine.answer : solveHeads(job, LOADOUT);

  return (
    <section className="sheet solver" aria-labelledby="solver-title">
      <div className="dev-title">
        <h2 id="solver-title">4-Head Arrangement Solver (4! = 24)</h2>
        <p className="muted">
          Every way to put a file's tools on four heads, checked against the spools a real U1
          reported.
        </p>
      </div>
      <PhoneFold label="Show the four heads" section="solver">
        <div>
          <Segments label="Sample job" items={PRESETS} value={preset} set={pick} />
        </div>
        <ul className="solver-heads">
          {CAPTURED_BAYS.map((bay, i) => {
            const wanted = job.find((t) => t.toolIndex === i);
            return (
              <li key={bay.head}>
                <span className="solver-want">
                  <Swatch color={bay.colorHex ?? 'none'} />
                  Head {bay.head}
                </span>
                <span>Loaded: {bay.material}</span>
                <span className="muted">
                  {wanted ? `T${i} wants ${wanted.material}` : `T${i} is not used`}
                </span>
              </li>
            );
          })}
        </ul>
        <p className="solver-answer" role="status">
          <StateIcon tone={solved.feasibleCount ? 'pass' : 'warn'} />
          <span>
            {solved.feasibleCount} of {solved.totalPermutations} arrangements work.{' '}
            {/* With none, the summary opens with the same count. Only its reason is new. */}
            {solved.summary.replace(/^None of the \d+ arrangements works\.\s*/, '')}
          </span>
        </p>
      </PhoneFold>
    </section>
  );
}
