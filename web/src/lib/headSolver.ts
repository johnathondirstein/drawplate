/**
 * The spool arrangement part of crates/drawplate-u1-core/src/head_contract.rs, for a build of the
 * engine that does not have it yet. The other head findings only come from the engine.
 */
import { polymerFamily } from './polymer.ts';

export type LiveHeadState = {
  head: number;
  material: string | null;
  subType?: string | null;
  nozzleMm: number | null;
  feedState: 'loaded' | 'preloaded' | 'moving' | 'empty' | 'error' | 'unknown';
  filamentDetected: boolean | null;
  disableAuto: boolean;
  rfidPresent: boolean;
  rfidHotendMinC: number | null;
  rfidHotendMaxC: number | null;
  /** First layer temperature on the spool tag. A cooler file gets a warning, and still fits the head. */
  rfidFirstLayerC?: number | null;
  pressureAdvance?: number | null;
  dockState?: string | null;
  parkPin?: boolean | null;
  activePin?: boolean | null;
  grabValidPin?: boolean | null;
  extruderOffset?: [number, number, number] | null;
};

export type SlicedHeadRequirement = {
  toolIndex: number;
  used: boolean;
  material: string;
  nozzleMm?: number;
  firstLayerTempC?: number;
  maxTempC?: number;
  minTempC?: number;
  hasExplicitPa?: boolean;
  layerHeightMm?: number;
};

export type AssignmentSolver = {
  totalPermutations: number;
  feasibleCount: number;
  currentIdentityValid: boolean;
  bestMapping: number[] | null;
  feasibleMappings: number[][];
  missingMaterials: string[];
  summary: string;
};

export type HeadContractReport = {
  findings: {
    severity: string;
    code: string;
    head: number;
    title: string;
    detail: string;
  }[];
  assignmentSolver: AssignmentSolver;
};

/** "Snapmaker PETG HF" is PETG and "Generic TPU 95A" is TPU. Only PETG-CF is its own fiber family. */
export const family: (name: string) => string | null = polymerFamily;

const headFamily = (h: LiveHeadState) =>
  h.material ? family(`${h.material} ${h.subType ?? ''}`) : null;

/**
 * The toolhead sensor has to see filament. Past that, the feeder has to report it loaded, or the
 * spool has to be direct-fed (past the feeder) without a preload, error, or moving state.
 */
const loaded = (h: LiveHeadState) =>
  h.filamentDetected === true &&
  (h.feedState === 'loaded' ||
    (h.disableAuto &&
      h.feedState !== 'preloaded' &&
      h.feedState !== 'error' &&
      h.feedState !== 'moving'));

function compatible(h: LiveHeadState, req: SlicedHeadRequirement) {
  const temps = [req.firstLayerTempC, req.minTempC, req.maxTempC].filter((t): t is number => t != null);
  return (
    loaded(h) &&
    headFamily(h) !== null &&
    headFamily(h) === family(req.material) &&
    (h.nozzleMm == null || req.nozzleMm == null || Math.abs(h.nozzleMm - req.nozzleMm) < 1e-6) &&
    (!h.rfidPresent ||
      temps.every(
        (t) =>
          !(h.rfidHotendMinC != null && t < h.rfidHotendMinC) &&
          !(h.rfidHotendMaxC != null && t > h.rfidHotendMaxC),
      ))
  );
}

const permutations = (items: number[]): number[][] =>
  items.length < 2
    ? [items]
    : items.flatMap((first) =>
        permutations(items.filter((n) => n !== first)).map((rest) => [first, ...rest]),
      );

/** Every way of putting tools T0 to T3 on heads 1 to 4, fewest changes first. */
export function solveHeads(
  requirements: SlicedHeadRequirement[],
  live: LiveHeadState[],
): AssignmentSolver {
  const heads = [...live].sort((a, b) => a.head - b.head);
  const byHead = new Map(heads.map((h) => [h.head, h]));
  const tools = requirements.filter((r) => r.used);
  const all = permutations([1, 2, 3, 4]);
  const changes = (m: number[]) => m.filter((head, tool) => head !== tool + 1).length;
  const feasible = all
    .filter((m) =>
      tools.every((req) => {
        const candidate = byHead.get(m[req.toolIndex]);
        return candidate !== undefined && compatible(candidate, req);
      }),
    )
    .sort((a, b) => changes(a) - changes(b) || a.join('').localeCompare(b.join('')));

  const demand = new Map<string, number>();
  for (const req of tools) {
    const name = family(req.material) ?? 'Unknown';
    demand.set(name, (demand.get(name) ?? 0) + 1);
  }
  const missingMaterials: string[] = [],
    shortages: string[] = [];
  for (const [name, needed] of [...demand].sort(([a], [b]) => a.localeCompare(b))) {
    const have = heads.filter((h) => loaded(h) && headFamily(h) === name).length;
    if (have >= needed) continue;
    missingMaterials.push(...Array<string>(needed - have).fill(name));
    shortages.push(`${name} (${needed} needed, ${have} loaded)`);
  }

  const best = feasible[0] ?? null;
  const moved = best ? [0, 1, 2, 3].filter((tool) => best[tool] !== tool + 1) : [];
  const summary = !best
    ? 'None of the 24 arrangements works. ' +
      (shortages.length
        ? `Check the loaded spools for ${shortages.join(', ')}.`
        : 'Check nozzle sizes and spool temperature limits.')
    : !moved.length
      ? 'The current spool arrangement matches the file.'
      : moved.length === 2
        ? `Swap T${moved[0]} and T${moved[1]} in Snapmaker Orca to use the loaded spools.`
        : `In Snapmaker Orca, map T0 to H${best[0]}, T1 to H${best[1]}, T2 to H${best[2]} and T3 to H${best[3]}.`;
  return {
    totalPermutations: all.length,
    feasibleCount: feasible.length,
    currentIdentityValid: !!best && !moved.length,
    bestMapping: best,
    feasibleMappings: feasible,
    missingMaterials,
    summary,
  };
}
