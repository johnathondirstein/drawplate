/**
 * The bed mesh math from crates/drawplate-u1-core/src/bed_topography.rs, for a build of the engine
 * that does not have it yet. Heights are in mm, relief is reported in micrometres.
 */

export type BedMesh = {
  profileName: string;
  meshMin: [number, number];
  meshMax: [number, number];
  /** Rows run front to back, values left to right. */
  points: readonly (readonly number[])[];
  activeProfileName?: string;
  activeMin?: [number, number];
  activeMax?: [number, number];
  activePoints?: readonly (readonly number[])[];
  fadeEnd?: number;
};

export type Footprint = { minX: number; maxX: number; minY: number; maxY: number };

export type BedReport = {
  bedSpanUm: number;
  fadeEndMm: number;
  fadeDisabled: boolean;
  currentWarpUm: number;
  currentMaxGradientMmPerM: number;
  gradientWarning: boolean;
  optimalPlacement: {
    optMinX: number;
    optMinY: number;
    dxMm: number;
    dyMm: number;
    optimalWarpUm: number;
    warpReductionFactor: number;
    maxGradientMmPerM: number;
  } | null;
  adaptiveFeasibility: {
    dxRange: [number, number];
    dyRange: [number, number];
    fitsCurrent: boolean;
    translationFeasible: boolean;
    excessWidthMm: number;
    excessHeightMm: number;
    maxClampedSquishErrorUm: number | null;
  } | null;
  heatmapGrid: { minX: number; maxX: number; minY: number; maxY: number; zUm: number[][] };
};

const STEP = 2;
/**
 * The part of the textured plate that grips reliably, 0.5 mm inside the limits of the check before
 * Layer 1. That check (evaluateBedMesh in cockpit/u1-telemetry.mjs) allows a part to touch X 22,
 * Y 24 or 248, so a spot suggested here keeps a margin on the right side of it.
 */
export const SAFE_ZONE = { minX: 22.5, minY: 24.5, maxX: 247.5, maxY: 247.5 } as const;
export const PLATE_MM = 270;

/** Does the suggested spot keep the whole part inside the safe zone? */
export const isSafeSpot = (
  at: NonNullable<BedReport['optimalPlacement']>,
  { minX, maxX, minY, maxY }: Footprint,
): boolean =>
  minX + at.dxMm >= SAFE_ZONE.minX - 1e-6 &&
  minY + at.dyMm >= SAFE_ZONE.minY - 1e-6 &&
  maxX + at.dxMm <= SAFE_ZONE.maxX + 1e-6 &&
  maxY + at.dyMm <= SAFE_ZONE.maxY + 1e-6;

/** The parts of GET /api/u1/topography this page reads. */
export type Topography = {
  ok: boolean;
  mode: string;
  /** The server's last reading of the printer is old. */
  stale?: boolean;
  label?: string;
  /** False for an adaptive mesh that was probed for an earlier job. */
  activeMeshFresh?: boolean;
  defaultMesh?: {
    min: [number, number];
    max: [number, number];
    points: number[][];
    fadeEnd?: number;
  } | null;
  activeMesh?: {
    min: [number, number];
    max: [number, number];
    profileName: string;
    probedMatrix: number[][];
  } | null;
};

/**
 * The connected printer's own mesh, or undefined when it did not send one. An adaptive mesh from an
 * earlier job says nothing about this part, so it is left out and only reported as stale.
 */
export function liveBedMesh(
  found: Topography | undefined,
): { mesh: BedMesh; staleAdaptive: boolean; current: boolean } | undefined {
  const full = found?.defaultMesh;
  if (!full || found.mode !== 'LIVE' || found.label) return undefined;
  const active = found.activeMeshFresh === true ? found.activeMesh : null;
  return {
    current: !found.stale,
    staleAdaptive: !active && !!found.activeMesh?.profileName.startsWith('adaptive-'),
    mesh: {
      profileName: 'default',
      meshMin: full.min,
      meshMax: full.max,
      points: full.points,
      fadeEnd: full.fadeEnd,
      activeProfileName: active?.profileName,
      activeMin: active?.min,
      activeMax: active?.max,
      activePoints: active?.probedMatrix,
    },
  };
}

/** Which mesh is showing: this printer's own, or the captured one. */
export type MeshOrigin = { source: 'printer' | 'captured'; current: boolean };

/** `link` is the state of the printer link. Any state but "live" means nobody is reading it now. */
export const meshIsLive = ({ source, current }: MeshOrigin, link: string) =>
  source === 'printer' && current && link === 'live';

export const meshLabel = (origin: MeshOrigin, link: string) =>
  origin.source === 'captured'
    ? 'Captured Snapmaker U1 13x13 bed mesh'
    : meshIsLive(origin, link)
      ? 'Live from your Snapmaker U1'
      : 'Last read from your Snapmaker U1, which is not connected now';

/** Cubic Hermite weights along one axis, with end tangents from the neighbouring probes. */
function axis(at: number, n: number): [number[], number[]] {
  const u = Math.max(0, Math.min(n - 1, at));
  const i = Math.min(Math.floor(u), n - 2);
  const t = u - i;
  const blend = t * t * (3 - 2 * t);
  const a = 0.2 * t * (1 - t) * (1 - t);
  const b = 0.2 * t * t * (1 - t);
  return [
    [Math.max(i - 1, 0), i, i + 1, Math.min(i + 2, n - 1)],
    [-a, 1 - blend + b, blend + a, -b],
  ];
}

function surface(
  points: readonly (readonly number[])[],
  min: [number, number],
  max: [number, number],
) {
  const width = points[0]?.length ?? 0;
  if (
    !(min[0] < max[0] && min[1] < max[1]) ||
    width < 2 ||
    points.length < 2 ||
    points.some((row) => row.length !== width || !row.every(Number.isFinite))
  )
    throw new Error('Provide a rectangular mesh with at least two rows and columns.');
  const sx = (width - 1) / (max[0] - min[0]),
    sy = (points.length - 1) / (max[1] - min[1]);
  const z = (x: number, y: number) => {
    const [cols, wx] = axis((x - min[0]) * sx, width);
    const [rows, wy] = axis((y - min[1]) * sy, points.length);
    let total = 0;
    for (let j = 0; j < 4; j++) {
      let across = 0;
      for (let i = 0; i < 4; i++) across += wx[i] * points[rows[j]][cols[i]];
      total += wy[j] * across;
    }
    return total;
  };
  return {
    z,
    /** Steepness in mm of height per metre of travel. */
    gradient(x: number, y: number) {
      const h = 0.001;
      return (
        (Math.hypot(z(x + h, y) - z(x - h, y), z(x, y + h) - z(x, y - h)) * 1000) / (2 * h)
      );
    },
  };
}

/** Sample positions along a length. The far edge is always one of them. */
const offsets = (length: number) => [
  ...Array.from({ length: Math.ceil(length / STEP) }, (_, i) => i * STEP),
  length,
];

const samples = (x: number, y: number, w: number, h: number): [number, number][] =>
  offsets(h).flatMap((v) => offsets(w).map((u): [number, number] => [x + u, y + v]));

/** The highest less the lowest of some heights, in micrometres. */
function span(values: Iterable<number>) {
  let low = Infinity,
    high = -Infinity;
  for (const z of values) {
    low = Math.min(low, z);
    high = Math.max(high, z);
  }
  return (high - low) * 1000;
}

/** Every spot the part fits inside the safe zone, on a 2 mm step, keeping the flattest. */
function search(
  bed: ReturnType<typeof surface>,
  f: Footprint,
  current: number,
): BedReport['optimalPlacement'] {
  const w = f.maxX - f.minX,
    h = f.maxY - f.minY;
  const { minX: x0, minY: y0, maxX, maxY } = SAFE_ZONE;
  if (w > maxX - x0 || h > maxY - y0) return null;
  const grid = offsets(maxY - y0).map((v) => offsets(maxX - x0).map((u) => bed.z(x0 + u, y0 + v)));
  const across = offsets(w),
    along = offsets(h);
  let best = Infinity,
    origin: [number, number] = [x0, y0];
  for (let j = 0; j <= Math.floor((maxY - y0 - h) / STEP); j++) {
    const y = y0 + j * STEP;
    for (let i = 0; i <= Math.floor((maxX - x0 - w) / STEP); i++) {
      const x = x0 + i * STEP;
      let low = Infinity,
        high = -Infinity;
      // A spot stops being read as soon as it can no longer beat the best one.
      scan: for (let r = 0; r < along.length; r++)
        for (let c = 0; c < across.length; c++) {
          const u = across[c],
            v = along[r];
          const z = u === c * STEP && v === r * STEP ? grid[j + r][i + c] : bed.z(x + u, y + v);
          low = Math.min(low, z);
          high = Math.max(high, z);
          if (high - low >= best) break scan;
        }
      if (high - low < best) {
        best = high - low;
        origin = [x, y];
      }
    }
  }
  const [x, y] = origin;
  const optimalWarpUm = best * 1000;
  return {
    optMinX: x,
    optMinY: y,
    dxMm: x - f.minX,
    dyMm: y - f.minY,
    optimalWarpUm,
    warpReductionFactor: current / Math.max(optimalWarpUm, 0.1),
    maxGradientMmPerM: Math.max(...samples(x, y, w, h).map(([px, py]) => bed.gradient(px, py))),
  };
}

export function analyzeBedTopography(mesh: BedMesh, f: Footprint): BedReport {
  const bed = surface(mesh.points, mesh.meshMin, mesh.meshMax);
  const w = f.maxX - f.minX,
    h = f.maxY - f.minY;
  if (!(w > 0 && h > 0)) throw new Error('Expected increasing X and Y bounds in mm.');
  if (w > PLATE_MM || h > PLATE_MM)
    throw new Error('The footprint exceeds the U1 plate dimensions.');
  const under = samples(f.minX, f.minY, w, h);
  const currentWarpUm = span(under.map(([x, y]) => bed.z(x, y)));
  const gradient = Math.max(...under.map(([x, y]) => bed.gradient(x, y)));

  let adaptiveFeasibility: BedReport['adaptiveFeasibility'] = null;
  const { activeMin: min, activeMax: max, activePoints } = mesh;
  if (mesh.activeProfileName?.startsWith('adaptive-') && min && max) {
    const active = activePoints ? surface(activePoints, min, max) : null;
    const dx: [number, number] = [min[0] - f.minX, max[0] - f.maxX],
      dy: [number, number] = [min[1] - f.minY, max[1] - f.maxY];
    adaptiveFeasibility = {
      dxRange: dx,
      dyRange: dy,
      fitsCurrent: [dx, dy].every((d) => d[0] <= 0 && d[1] >= 0),
      translationFeasible: dx[0] <= dx[1] && dy[0] <= dy[1],
      excessWidthMm: Math.max(0, dx[0] - dx[1]),
      excessHeightMm: Math.max(0, dy[0] - dy[1]),
      maxClampedSquishErrorUm: active
        ? Math.max(...under.map(([x, y]) => Math.abs(active.z(x, y) - bed.z(x, y)) * 1000))
        : null,
    };
  }

  const [minX, minY] = mesh.meshMin,
    [maxX, maxY] = mesh.meshMax;
  const fadeEndMm = mesh.fadeEnd ?? 0;
  return {
    bedSpanUm: span(mesh.points.flat()),
    fadeEndMm,
    fadeDisabled: fadeEndMm === 0,
    currentWarpUm,
    currentMaxGradientMmPerM: gradient,
    gradientWarning: gradient > 5,
    optimalPlacement: search(bed, f, currentWarpUm),
    adaptiveFeasibility,
    heatmapGrid: {
      minX,
      maxX,
      minY,
      maxY,
      zUm: Array.from({ length: 25 }, (_, j) =>
        Array.from(
          { length: 25 },
          (_, i) => bed.z(minX + ((maxX - minX) * i) / 24, minY + ((maxY - minY) * j) / 24) * 1000,
        ),
      ),
    },
  };
}

/**
 * Whether the triangle starting at `t` is on the first plate. Orca lays plates out in rows, 324 mm
 * apart, so later ones sit to the right (higher X) and, from three plates, in front (negative Y).
 */
export function onFirstPlate(positions: ArrayLike<number>, t: number): boolean {
  const x = (positions[t] + positions[t + 3] + positions[t + 6]) / 3,
    y = (positions[t + 1] + positions[t + 4] + positions[t + 7]) / 3;
  return x >= -27 && x < 297 && y >= -27 && y < 297;
}

/** Around one plate of a model. Extra plates are left out. */
export function footprintOfTriangles(positions: ArrayLike<number>): Footprint | undefined {
  let minX = Infinity,
    maxX = -Infinity,
    minY = Infinity,
    maxY = -Infinity;
  for (let t = 0; t + 8 < positions.length; t += 9) {
    if (!onFirstPlate(positions, t)) continue;
    for (let i = t; i < t + 9; i += 3) {
      minX = Math.min(minX, positions[i]);
      maxX = Math.max(maxX, positions[i]);
      minY = Math.min(minY, positions[i + 1]);
      maxY = Math.max(maxY, positions[i + 1]);
    }
  }
  return maxX > minX && maxY > minY ? { minX, maxX, minY, maxY } : undefined;
}

/** Around every printed move of a sliced file. Seven numbers a move, a 1 in the last is travel. */
export function footprintOfMoves(segments: ArrayLike<number>): Footprint | undefined {
  let minX = Infinity,
    maxX = -Infinity,
    minY = Infinity,
    maxY = -Infinity;
  for (let i = 0; i + 6 < segments.length; i += 7) {
    if (segments[i + 6] === 1) continue;
    minX = Math.min(minX, segments[i], segments[i + 2]);
    maxX = Math.max(maxX, segments[i], segments[i + 2]);
    minY = Math.min(minY, segments[i + 1], segments[i + 3]);
    maxY = Math.max(maxY, segments[i + 1], segments[i + 3]);
  }
  return maxX > minX && maxY > minY ? { minX, maxX, minY, maxY } : undefined;
}
