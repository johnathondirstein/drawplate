// u1Surgeon.ts - first-principles G-code surgery for the Snapmaker U1.
//
// Capability 1: rigid, all-layer prime-tower relocation (relocateTower).
// Capability 2: opt-in surgical modes (clampBedWindow, applyLayer1Policy) and a
//               lossless .gcode.3mf repack (re-exported from u1Zip.ts).
//
// Pure functions over Uint8Array. Zero dependencies. Nothing here is copied,
// adapted or translated from any slicer or firmware source.
//
// How a tower move is decided (all in millimetres):
//   * tower deposit  = a move with positive extrusion and XY travel while inside
//                      a "; WIPE_TOWER_START".."; WIPE_TOWER_END" block or under
//                      ";TYPE:Prime tower" / ";TYPE:Wipe tower".
//   * tower context  = block, tower type label, or "; CP TOOLCHANGE START".."END".
//   * tower-owned XY = a target named inside tower context that lies within the
//                      tower deposit box padded by ownershipPadMm. Only those
//                      targets are shifted. Everything else is never touched.
//   * a travel whose two ends have different owners is a "stitch"; only its
//     tower end is retargeted.
// Slicer setting comments (wipe_tower_x / wipe_tower_y) are left as they are, so
// after a repair they name the old position; every repaired result says so in `caveats`.
//
// Fail-closed before anything else is decided ("unreadable G-code"): a line that
// starts with an N word (line-numbered G-code), an X/Y target or arc radius beyond
// COORD_LIMIT_MM, and option values outside their ranges.

export { crc32, md5HexUpper, inflateRaw, listZip, readZipEntry, readSlicedPlate, repackSlicedPlate } from './u1Zip.ts';
export type { ZipEntry, ZipListing, ZipResult, SlicedPlate } from './u1Zip.ts';

export type Box = readonly [number, number, number, number]; // minX, minY, maxX, maxY

export const U1_ENVELOPE: Box = [0.5, 1.0, 270.5, 271.0];
export const U1_SAFE_CORE: Box = [22, 24, 248, 248];
export const U1_WIDE: Box = [2, 2, 268, 268];
export const U1_Z_MAX = 270.05;
/** No X/Y target or arc radius of a readable file is further out than this (the plate is 271 mm). */
export const COORD_LIMIT_MM = 1000;
/** Up to 15 digits a number is read exactly; longer ones are refused (moves) or read as not-a-number (comments). */
export const MAX_NUMBER_DIGITS = 15;
const DEFAULT_OWNERSHIP_PAD_MM = 5.0;
/** Allowed range of gridCellMm. */
export const GRID_CELL_MIN_MM = 0.2;
export const GRID_CELL_MAX_MM = 5;

export interface RelocateOptions {
  /** Bead edge to bead edge distance kept between tower and every other extrusion. Default 6.0. Range 0..1000. */
  clearanceMm?: number;
  /** Padding around the tower deposit box inside which in-context targets are tower-owned. Default 5.0. Range 0..1000. */
  ownershipPadMm?: number;
  /**
   * When the tower is past the printer envelope and cannot fit the adaptive mesh
   * box, still move it into the safe core (the mesh overhang stays and is reported).
   * Default true.
   */
  allowCoreWhenMeshInfeasible?: boolean;
  /** Search grid cell. Default 0.5. Range 0.2..5. */
  gridCellMm?: number;
}

export type RegionKind = 'mesh' | 'core' | 'wide';

export interface RelocateResult {
  repaired: boolean;
  status: 'repaired' | 'not-needed' | 'fail-closed';
  reason: string | null;
  /** Repaired bytes, or the very same input array when nothing was repaired. */
  bytes: Uint8Array;
  dxMm: number;
  dyMm: number;
  region: RegionKind | null;
  regionBox: Box | null;
  /** How the shift was found: exact projection into the region, or the grid search. */
  method: 'clamp' | 'grid' | null;
  trigger: { pastEnvelopeMm: number; meshOverhangMm: number; adaptiveMesh: boolean };
  /** Bead radius used for the tower footprint, and the larger one used for region containment. */
  towerBeadRadiusMm: number;
  towerRegionRadiusMm: number;
  /** Tower footprint (centre lines grown by towerRegionRadiusMm) before and after. */
  towerBoxBefore: Box | null;
  towerBoxAfter: Box | null;
  meshBox: Box | null;
  /** Largest remaining overhang of the mesh box after the move (0 when covered or no adaptive mesh). */
  meshOverhangAfterMm: number;
  /** Exact bead-edge clearance to the nearest non-tower extrusion after the move. */
  clearanceMm: number;
  regionNotes: string[];
  /**
   * True when the file was repaired but the tower still overhangs the probed
   * (adaptive mesh) area: the envelope fault is gone, the mesh overhang is not.
   */
  partial: boolean;
  /** True when the tower footprint is wider or taller than the probed box, so no move can cover it. */
  meshBoxTooSmall: boolean;
  /** Plain statements of what a repaired file still does not guarantee. Empty unless repaired. */
  caveats: string[];
  stats: {
    lines: number;
    partSegments: number;
    towerSegments: number;
    contextMoves: number;
    editedWords: number;
    stitches: number;
    stitchExactChecks: number;
    zHops: number;
    scanMs: number;
    solveMs: number;
    emitMs: number;
    totalMs: number;
  };
}

// ---------------------------------------------------------------- byte helpers
function bytesOf(text: string): Uint8Array {
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i += 1) out[i] = text.charCodeAt(i);
  return out;
}

const P10 = [1, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22];

const K_TYPE = bytesOf('TYPE:');
const K_FEATURE = bytesOf('FEATURE:');
const K_WIDTH = bytesOf('WIDTH:');
const K_LAYER_CHANGE = bytesOf('LAYER_CHANGE');
const K_CHANGE_LAYER = bytesOf('CHANGE_LAYER');
const K_WIPE_TOWER = bytesOf('WIPE_TOWER_');
const K_PRIME_TOWER = bytesOf('PRIME_TOWER_');
const K_START = bytesOf('START');
const K_END = bytesOf('END');
const K_CP = bytesOf('CP TOOLCHANGE ');
const K_UNLOAD = bytesOf('UNLOAD');
const K_NOZZLE = bytesOf('nozzle_diameter');
const K_ROLE_PRIME = bytesOf('prime tower');
const K_ROLE_WIPE = bytesOf('wipe tower');
const K_BED_MESH = bytesOf('BED_MESH_CALIBRATE');
const K_MESH_MIN = bytesOf('MESH_MIN');
const K_MESH_MAX = bytesOf('MESH_MAX');
const K_EXCLUDE_DEFINE = bytesOf('EXCLUDE_OBJECT_DEFINE');
const K_POLYGON = bytesOf('POLYGON=');
const K_SET_GCODE_OFFSET = bytesOf('SET_GCODE_OFFSET');
const K_SAVE_STATE = bytesOf('SAVE_GCODE_STATE');
const K_RESTORE_STATE = bytesOf('RESTORE_GCODE_STATE');

function matchAt(b: Uint8Array, at: number, key: Uint8Array): boolean {
  for (let k = 0; k < key.length; k += 1) if (b[at + k] !== key[k]) return false;
  return true;
}
/** Case-insensitive match of an ASCII lower-case key. */
function matchLowerAt(b: Uint8Array, at: number, key: Uint8Array): boolean {
  for (let k = 0; k < key.length; k += 1) if ((b[at + k] | 32) !== key[k]) return false;
  return true;
}
/** Like matchAt, but lower-case letters in the file match the upper-case key. */
function matchUpperAt(b: Uint8Array, at: number, key: Uint8Array): boolean {
  for (let k = 0; k < key.length; k += 1) {
    const c = b[at + k];
    if ((c >= 97 && c <= 122 ? c - 32 : c) !== key[k]) return false;
  }
  return true;
}
function isWordByte(c: number): boolean {
  return (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c === 61 || c === 58;
}
function findInLine(b: Uint8Array, from: number, to: number, key: Uint8Array): number {
  const last = to - key.length;
  for (let i = from; i <= last; i += 1) if (b[i] === key[0] && matchAt(b, i, key)) return i;
  return -1;
}
/** Parse a decimal number starting at `at`; returns NaN when there is none. Writes the end offset to numEnd. */
let numEnd = 0;
function numberAt(b: Uint8Array, at: number): number {
  let j = at;
  let neg = false;
  let c = b[j];
  if (c === 45) {
    neg = true;
    j += 1;
    c = b[j];
  } else if (c === 43) {
    j += 1;
    c = b[j];
  }
  let m = 0;
  let digits = 0;
  while (c >= 48 && c <= 57) {
    m = m * 10 + (c - 48);
    digits += 1;
    j += 1;
    c = b[j];
  }
  let frac = 0;
  if (c === 46) {
    j += 1;
    c = b[j];
    while (c >= 48 && c <= 57) {
      m = m * 10 + (c - 48);
      frac += 1;
      j += 1;
      c = b[j];
    }
  }
  numEnd = j;
  if (digits + frac === 0 || digits + frac > MAX_NUMBER_DIGITS) return NaN;
  const v = frac > 0 ? m / P10[frac] : m;
  return neg ? -v : v;
}

// ---------------------------------------------------------------- scan
const F_CTX = 1;
const F_REL = 2;
const F_ARC = 4;
const F_DEP = 8;
const F_PRE = 16;
const F_PRIMED = 32; // an E-only push (un-retract) happened in tower context at this record's start point

// Record layout (REC doubles per in-context motion line).
const REC = 16;
const R_LS = 0; // line start offset
const R_CE = 1; // end of the command part
const R_XS = 2; // X number start (-1 when absent)
const R_XE = 3;
const R_YS = 4;
const R_YE = 5;
const R_PX = 6; // position before the move
const R_PY = 7;
const R_TX = 8; // target of the move
const R_TY = 9;
const R_Z0 = 10;
const R_Z1 = 11;
const R_TOP = 12; // highest deposit so far
const R_PM = 13; // part segment count so far
const R_TM = 14; // tower segment count so far
const R_FL = 15; // flags
// Part deposit layout: x0, y0, x1, y1, z, bead half width.  Tower: x0, y0, x1, y1, z.
const PS = 6;
const TS = 5;

interface Scan {
  unreadable: string;
  unsupported: string;
  lines: number;
  pN: number;
  part: Float64Array;
  tN: number;
  tower: Float64Array;
  towerHalfW: number;
  partHalfWMax: number;
  hasArcDeposits: boolean;
  tb: [number, number, number, number];
  rN: number;
  rec: Float64Array;
  /** Arcs met in tower context, ARC numbers each: end x, end y, swept box. */
  aN: number;
  arcs: Float64Array;
  polyBox: [number, number, number, number];
  polyCount: number;
  meshCalls: number;
  meshExplicit: number;
  nozzleMax: number;
}

const POOL_LIMIT_BYTES = 96 * 1024 * 1024;
let pool: Scan | null = null;
function release(s: Scan): void {
  if (s.part.byteLength + s.tower.byteLength + s.rec.byteLength <= POOL_LIMIT_BYTES) pool = s;
}
/**
 * Drop the work arrays kept between calls (up to POOL_LIMIT_BYTES). The next
 * call allocates fresh ones, so this trades speed for memory.
 */
export function releaseWorkMemory(): void {
  pool = null;
  ctxArcs = new Float64Array(ARC * 16);
  ctxArcN = 0;
  arcBuf = new Float64Array(512);
}
function grown(old: Float64Array, length: number): Float64Array {
  const a = new Float64Array(length);
  a.set(old);
  return a;
}

// Rarely-run steps live in small helpers so the big scan loop keeps one stable optimised form.
function workArray(pooled: Scan | null, which: number, n: number): Float64Array {
  if (pooled !== null) return which === 0 ? pooled.part : which === 1 ? pooled.tower : pooled.rec;
  if (which === 0) return new Float64Array(Math.max(1024, (n / 40) | 0) * PS);
  if (which === 1) return new Float64Array(Math.max(1024, (n / 80) | 0) * TS);
  return new Float64Array(Math.max(1024, (n / 100) | 0) * REC);
}
function lineEnd(b: Uint8Array, from: number, n: number): number {
  const e = b.indexOf(10, from);
  return e < 0 ? n : e;
}
function arcRadius(hasR: boolean, vr: number, vi: number, vj: number): number {
  return hasR ? Math.abs(vr) : Math.sqrt(vi * vi + vj * vj);
}

/**
 * Box swept by the centre line of an arc that starts at (sx, sy), ends at
 * (ex, ey) and has its centre at the offset (i, j) from the start. Written to
 * sweepBox as minX, minY, maxX, maxY. No trigonometry: the box of the two ends
 * is grown to each of the four axis extremes of the circle that the arc passes.
 * A direction p lies on the counter-clockwise arc from u to v when
 *   the turn u->v is under half a circle:  cross(u, p) >= 0 and cross(p, v) >= 0
 *   otherwise:                             not (cross(u, p) < 0 and cross(p, v) < 0)
 * (u = start - centre, v = end - centre; a clockwise arc swaps them). Equal
 * directions mean a full circle, as in arcChords.
 */
export const sweepBox = new Float64Array(4);
export function arcSweepBox(sx: number, sy: number, ex: number, ey: number, i: number, j: number, clockwise: boolean): void {
  const cx = sx + i;
  const cy = sy + j;
  const r = Math.sqrt(i * i + j * j);
  let x0 = sx < ex ? sx : ex;
  let x1 = sx > ex ? sx : ex;
  let y0 = sy < ey ? sy : ey;
  let y1 = sy > ey ? sy : ey;
  let ux = -i;
  let uy = -j;
  let vx = ex - cx;
  let vy = ey - cy;
  if (clockwise) {
    const tx = ux;
    const ty = uy;
    ux = vx;
    uy = vy;
    vx = tx;
    vy = ty;
  }
  const turn = ux * vy - uy * vx;
  const minor = turn > 0;
  const full = turn === 0 && ux * vx + uy * vy > 0;
  // the four axis directions p = (1,0), (0,1), (-1,0), (0,-1): cross(u,p) and cross(p,v)
  // (1,0):  cross(u,p) = -uy, cross(p,v) = vy
  let a = -uy;
  let b2 = vy;
  if (full || (minor ? a >= 0 && b2 >= 0 : !(a < 0 && b2 < 0))) if (cx + r > x1) x1 = cx + r;
  // (0,1):  cross(u,p) = ux, cross(p,v) = -vx
  a = ux;
  b2 = -vx;
  if (full || (minor ? a >= 0 && b2 >= 0 : !(a < 0 && b2 < 0))) if (cy + r > y1) y1 = cy + r;
  // (-1,0): cross(u,p) = uy, cross(p,v) = -vy
  a = uy;
  b2 = -vy;
  if (full || (minor ? a >= 0 && b2 >= 0 : !(a < 0 && b2 < 0))) if (cx - r < x0) x0 = cx - r;
  // (0,-1): cross(u,p) = -ux, cross(p,v) = vx
  a = -ux;
  b2 = vx;
  if (full || (minor ? a >= 0 && b2 >= 0 : !(a < 0 && b2 < 0))) if (cy - r < y0) y0 = cy - r;
  sweepBox[0] = x0;
  sweepBox[1] = y0;
  sweepBox[2] = x1;
  sweepBox[3] = y1;
}

// Arcs met in tower context during the current scan (rare; kept out of the scan loop's own state).
const ARC = 6;
let ctxArcs: Float64Array = new Float64Array(ARC * 16);
let ctxArcN = 0;
/**
 * Remember where an in-context arc ends and the box its centre line sweeps.
 * With I/J the box is exact. With R (or no centre at all) the centre is not
 * worked out: every point of such an arc is within one diameter of the chord,
 * so the box of the two ends is grown by 2 R.
 */
function noteCtxArc(ox: number, oy: number, nx: number, ny: number, vi: number, vj: number, exact: boolean, radius: number, clockwise: boolean): void {
  if (!(ox === ox && oy === oy)) return;
  if (exact) arcSweepBox(ox, oy, nx, ny, vi, vj, clockwise);
  else {
    const g = 2 * radius;
    sweepBox[0] = (ox < nx ? ox : nx) - g;
    sweepBox[1] = (oy < ny ? oy : ny) - g;
    sweepBox[2] = (ox > nx ? ox : nx) + g;
    sweepBox[3] = (oy > ny ? oy : ny) + g;
  }
  if ((ctxArcN + 1) * ARC > ctxArcs.length) ctxArcs = grown(ctxArcs, ctxArcs.length * 2);
  const o = ctxArcN * ARC;
  ctxArcs[o] = nx;
  ctxArcs[o + 1] = ny;
  ctxArcs[o + 2] = sweepBox[0];
  ctxArcs[o + 3] = sweepBox[1];
  ctxArcs[o + 4] = sweepBox[2];
  ctxArcs[o + 5] = sweepBox[3];
  ctxArcN += 1;
}

/**
 * Chord end points of an arc, written to arcBuf as x,y pairs. At most 0.01 mm sagitta.
 *
 * No trigonometry, so every runtime gives the same bits: with c = 1 - sagitta / radius
 * (the cosine of half a chord's angle), one chord turns the radius vector by the
 * angle whose cosine is 2c^2 - 1 and whose sine is 2c sqrt(1 - c^2). The vector is
 * turned chord by chord until the end direction lies inside the next chord's
 * sector; that last chord ends exactly on the end point. An end direction equal
 * to the start direction means a full circle.
 */
const ARC_SAGITTA_MM = 0.01;
const ARC_MAX_CHORDS = 4096;
let arcBuf: Float64Array = new Float64Array(512);
function arcChords(ox: number, oy: number, nx: number, ny: number, cx: number, cy: number, radius: number, clockwise: boolean): number {
  const c = radius > ARC_SAGITTA_MM ? 1 - ARC_SAGITTA_MM / radius : 0.7071067811865476;
  const cosT = 2 * c * c - 1;
  const sinAbs = 2 * c * Math.sqrt(1 - c * c);
  const sinT = clockwise ? -sinAbs : sinAbs;
  const vx = nx - cx;
  const vy = ny - cy;
  let wx = ox - cx;
  let wy = oy - cy;
  let parts = 0;
  for (;;) {
    const rx = wx * cosT - wy * sinT;
    const ry = wx * sinT + wy * cosT;
    // Is the end direction v inside the sector from w to r (the start edge does not count on the first chord)?
    const a = clockwise ? vx * wy - vy * wx : wx * vy - wy * vx;
    const b2 = clockwise ? rx * vy - ry * vx : vx * ry - vy * rx;
    if (arcBuf.length < (parts + 1) * 2) arcBuf = grown(arcBuf, arcBuf.length * 2);
    if (((parts === 0 ? a > 0 : a >= 0) && b2 >= 0) || parts >= ARC_MAX_CHORDS) {
      arcBuf[parts * 2] = nx;
      arcBuf[parts * 2 + 1] = ny;
      return parts + 1;
    }
    arcBuf[parts * 2] = cx + rx;
    arcBuf[parts * 2 + 1] = cy + ry;
    parts += 1;
    wx = rx;
    wy = ry;
  }
}

// Running state of the scan. The scan itself runs in chunks (scanChunk) so the
// engine sees a function that is called many times and keeps it optimised;
// one giant loop would be re-optimised from scratch whenever its on-stack code is dropped.
interface ScanState {
  i: number;
  unreadable: string;
  unsupported: string;
  part: Float64Array;
  tower: Float64Array;
  rec: Float64Array;
  pN: number;
  tN: number;
  rN: number;
  lines: number;
  ox: number;
  oy: number;
  oz: number;
  eLast: number;
  plane: number;
  lastRecord: number;
  halfW: number;
  maxDep: number;
  towerHalfW: number;
  partHalfWMax: number;
  tbx0: number;
  tby0: number;
  tbx1: number;
  tby1: number;
  px0: number;
  py0: number;
  px1: number;
  py1: number;
  polyCount: number;
  meshCalls: number;
  meshExplicit: number;
  nozzleMax: number;
  absXYZ: boolean;
  absE: boolean;
  inBlock: boolean;
  typeTower: boolean;
  inCP: boolean;
  pendingExit: boolean;
  lastUnrecorded: boolean;
  hasArcDeposits: boolean;
  primed: boolean;
}

const CHUNK_BYTES = 32768;

function scanGcode(b: Uint8Array): Scan {
  const n = b.length;
  const pooled = pool;
  pool = null;
  ctxArcN = 0;
  const st: ScanState = {
    i: 0,
    unreadable: '',
    unsupported: '',
    part: workArray(pooled, 0, n),
    tower: workArray(pooled, 1, n),
    rec: workArray(pooled, 2, n),
    pN: 0,
    tN: 0,
    rN: 0,
    lines: 0,
    ox: NaN,
    oy: NaN,
    oz: 0,
    eLast: 0,
    plane: 17,
    lastRecord: -1,
    halfW: 0,
    maxDep: 0,
    towerHalfW: 0,
    partHalfWMax: 0,
    tbx0: Infinity,
    tby0: Infinity,
    tbx1: -Infinity,
    tby1: -Infinity,
    px0: Infinity,
    py0: Infinity,
    px1: -Infinity,
    py1: -Infinity,
    polyCount: 0,
    meshCalls: 0,
    meshExplicit: 0,
    nozzleMax: 0,
    absXYZ: true,
    absE: true,
    inBlock: false,
    typeTower: false,
    inCP: false,
    pendingExit: false,
    lastUnrecorded: false,
    hasArcDeposits: false,
    primed: false,
  };
  while (st.i < n) scanChunk(b, st, st.i + CHUNK_BYTES < n ? st.i + CHUNK_BYTES : n);
  return {
    unreadable: st.unreadable,
    unsupported: st.unsupported,
    lines: st.lines,
    pN: st.pN,
    part: st.part,
    tN: st.tN,
    tower: st.tower,
    towerHalfW: st.towerHalfW,
    partHalfWMax: st.partHalfWMax,
    hasArcDeposits: st.hasArcDeposits,
    tb: [st.tbx0, st.tby0, st.tbx1, st.tby1],
    rN: st.rN,
    rec: st.rec,
    aN: ctxArcN,
    arcs: ctxArcs,
    polyBox: [st.px0, st.py0, st.px1, st.py1],
    polyCount: st.polyCount,
    meshCalls: st.meshCalls,
    meshExplicit: st.meshExplicit,
    nozzleMax: st.nozzleMax,
  };
}

/** Scan whole lines starting at st.i until a line starts at or after `limit`. No closures, no per-line allocation. */
function scanChunk(b: Uint8Array, st: ScanState, limit: number): void {
  const n = b.length;
  let part = st.part;
  let tower = st.tower;
  let rec = st.rec;
  let pCap = (part.length / PS) | 0;
  let tCap = (tower.length / TS) | 0;
  let rCap = (rec.length / REC) | 0;
  let unsupported = st.unsupported;
  let unreadable = st.unreadable;
  let pN = st.pN;
  let tN = st.tN;
  let rN = st.rN;
  let lines = st.lines;
  let ox = st.ox;
  let oy = st.oy;
  let oz = st.oz;
  let eLast = st.eLast;
  let plane = st.plane;
  let lastRecord = st.lastRecord;
  let halfW = st.halfW;
  let maxDep = st.maxDep;
  let towerHalfW = st.towerHalfW;
  let partHalfWMax = st.partHalfWMax;
  let tbx0 = st.tbx0;
  let tby0 = st.tby0;
  let tbx1 = st.tbx1;
  let tby1 = st.tby1;
  let px0 = st.px0;
  let py0 = st.py0;
  let px1 = st.px1;
  let py1 = st.py1;
  let polyCount = st.polyCount;
  let meshCalls = st.meshCalls;
  let meshExplicit = st.meshExplicit;
  let nozzleMax = st.nozzleMax;
  let absXYZ = st.absXYZ;
  let absE = st.absE;
  let inBlock = st.inBlock;
  let typeTower = st.typeTower;
  let inCP = st.inCP;
  let pendingExit = st.pendingExit;
  let lastUnrecorded = st.lastUnrecorded;
  let hasArcDeposits = st.hasArcDeposits;
  let primed = st.primed;

  let i = st.i;
  while (i < limit) {
    const ls = i;
    lines += 1;
    let c = b[i];
    while (c === 32 || c === 9) {
      i += 1;
      c = b[i];
    }
    if (c === 71 || c === 103) {
      // ---- G word
      let j = i + 1;
      let code = 0;
      let d = b[j];
      const codeStart = j;
      while (d >= 48 && d <= 57) {
        code = code * 10 + (d - 48);
        j += 1;
        d = b[j];
      }
      if (j === codeStart || d === 46) code = -1;
      if (code >= 0 && code <= 3) {
        let hasX = false;
        let hasY = false;
        let hasZ = false;
        let hasE = false;
        let hasIJ = false;
        let hasR = false;
        let vx = 0;
        let vy = 0;
        let vz = 0;
        let ve = 0;
        let vi = 0;
        let vj = 0;
        let vr = 0;
        let xs = -1;
        let xe = -1;
        let ys = -1;
        let ye = -1;
        let codeEnd = j;
        let longNumber = false;
        for (;;) {
          d = b[j];
          if (d === 32 || d === 9) {
            j += 1;
            continue;
          }
          if (d === 10 || d === 13 || d === 59 || j >= n) break;
          const letter = d & 0xdf;
          if ((letter < 65 || letter > 90) && unreadable === '') unreadable = 'a move word that does not start with a letter (line ' + lines + ')';
          j += 1;
          const ns = j;
          let neg = false;
          d = b[j];
          if (d === 45) {
            neg = true;
            j += 1;
            d = b[j];
          } else if (d === 43) {
            j += 1;
            d = b[j];
          }
          let m = 0;
          const ds = j;
          while (d >= 48 && d <= 57) {
            m = m * 10 + (d - 48);
            j += 1;
            d = b[j];
          }
          const intDigits = j - ds;
          let frac = 0;
          if (d === 46) {
            j += 1;
            d = b[j];
            const fs = j;
            while (d >= 48 && d <= 57) {
              m = m * 10 + (d - 48);
              j += 1;
              d = b[j];
            }
            frac = j - fs;
          }
          if (intDigits + frac === 0) {
            // "X 275" or a bare letter: the value cannot be tied to its word, so the file is refused
            if (unreadable === '') unreadable = 'a move word with no number right after its letter (line ' + lines + ')';
            codeEnd = j;
            continue;
          }
          if (intDigits + frac > MAX_NUMBER_DIGITS) longNumber = true;
          let v = frac > 0 ? m / P10[frac > 22 ? 22 : frac] : m;
          if (neg) v = -v;
          codeEnd = j;
          if (letter === 88) {
            hasX = true;
            vx = v;
            xs = ns;
            xe = j;
          } else if (letter === 89) {
            hasY = true;
            vy = v;
            ys = ns;
            ye = j;
          } else if (letter === 69) {
            hasE = true;
            ve = v;
          } else if (letter === 90) {
            hasZ = true;
            vz = v;
          } else if (letter === 73) {
            hasIJ = true;
            vi = v;
          } else if (letter === 74) {
            hasIJ = true;
            vj = v;
          } else if (letter === 82) {
            hasR = true;
            vr = v;
          }
        }
        let nx = ox;
        let ny = oy;
        let nz = oz;
        if (absXYZ) {
          if (hasX) nx = vx;
          if (hasY) ny = vy;
          if (hasZ) nz = vz;
        } else {
          if (hasX) nx = ox + vx;
          if (hasY) ny = oy + vy;
          if (hasZ) nz = oz + vz;
        }
        if ((nx > COORD_LIMIT_MM || nx < -COORD_LIMIT_MM || ny > COORD_LIMIT_MM || ny < -COORD_LIMIT_MM) && unreadable === '') {
          unreadable = 'an X/Y target further than ' + COORD_LIMIT_MM + ' mm from the origin (line ' + lines + ')';
        }
        if (longNumber && unreadable === '') unreadable = 'a number with more than ' + MAX_NUMBER_DIGITS + ' digits (line ' + lines + ')';
        let dE = 0;
        if (hasE) {
          if (absE) {
            if (absXYZ) {
              dE = ve - eLast;
              eLast = ve;
            } else {
              dE = ve;
              if (unsupported === '') unsupported = 'an E word in a G91 move while M82 is active (line ' + lines + ')';
            }
          } else {
            dE = ve;
            eLast += ve; // the printer keeps one E position in both modes
          }
        }
        const hasXY = hasX || hasY;
        const ctx = inBlock || typeTower || inCP;
        if (!hasXY) {
          if (ctx && dE > 0) primed = true;
        }
        const isTower = inBlock || typeTower;
        let flags = (ctx ? F_CTX : 0) | (absXYZ ? 0 : F_REL);
        // deposits made by this line: 0, 1, or the chords of an arc
        let chords = 0;
        let fromArc = false;
        if (code >= 2) {
          flags |= F_ARC;
          if (plane !== 17 && unsupported === '') unsupported = 'an arc outside the XY plane (line ' + lines + ')';
          const radius = arcRadius(hasR, vr, vi, vj);
          if (!(radius <= COORD_LIMIT_MM)) {
            if (unreadable === '') unreadable = 'an arc radius above ' + COORD_LIMIT_MM + ' mm (line ' + lines + ')';
          } else {
            if (ctx) noteCtxArc(ox, oy, nx, ny, vi, vj, hasIJ && !hasR, radius, code === 2);
            if (hasIJ && !hasR && (ctx || dE > 0) && ox === ox && oy === oy) {
              // The end must sit on the circle the centre offsets describe, or there is no one true path.
              const ex = nx - (ox + vi);
              const ey = ny - (oy + vj);
              const off = Math.sqrt(ex * ex + ey * ey) - radius;
              if ((off > ARC_SAGITTA_MM || off < -ARC_SAGITTA_MM) && unsupported === '') {
                unsupported = 'an arc whose end point is more than ' + ARC_SAGITTA_MM + ' mm off its circle (line ' + lines + ')';
              }
            }
            if (dE > 0 && ox === ox && oy === oy) {
              if (hasR || !hasIJ) {
                if (unsupported === '') unsupported = 'an extruding arc without I/J centre offsets (line ' + lines + ')';
              } else {
                hasArcDeposits = true;
                fromArc = true;
                chords = arcChords(ox, oy, nx, ny, ox + vi, oy + vj, radius, code === 2);
              }
            }
          }
        } else if (dE > 0 && hasXY && (nx !== ox || ny !== oy) && ox === ox && oy === oy) chords = 1;
        if (chords > 0) {
          let qx = ox;
          let qy = oy;
          for (let q = 0; q < chords; q += 1) {
            const wx = fromArc ? arcBuf[q * 2] : nx;
            const wy = fromArc ? arcBuf[q * 2 + 1] : ny;
            if (isTower) {
              if (tN === tCap) {
                tCap *= 2;
                tower = grown(tower, tCap * TS);
              }
              const o = tN * TS;
              tower[o] = qx;
              tower[o + 1] = qy;
              tower[o + 2] = wx;
              tower[o + 3] = wy;
              tower[o + 4] = nz;
              tN += 1;
              if (qx < tbx0) tbx0 = qx;
              if (wx < tbx0) tbx0 = wx;
              if (qx > tbx1) tbx1 = qx;
              if (wx > tbx1) tbx1 = wx;
              if (qy < tby0) tby0 = qy;
              if (wy < tby0) tby0 = wy;
              if (qy > tby1) tby1 = qy;
              if (wy > tby1) tby1 = wy;
              if (halfW > towerHalfW) towerHalfW = halfW;
            } else {
              if (pN === pCap) {
                pCap *= 2;
                part = grown(part, pCap * PS);
              }
              const o = pN * PS;
              part[o] = qx;
              part[o + 1] = qy;
              part[o + 2] = wx;
              part[o + 3] = wy;
              part[o + 4] = nz;
              part[o + 5] = halfW;
              pN += 1;
              if (halfW > partHalfWMax) partHalfWMax = halfW;
            }
            qx = wx;
            qy = wy;
          }
          if (fromArc && isTower) {
            // chords lie inside the arc: grow the tower box to the arc's own extent
            arcSweepBox(ox, oy, nx, ny, vi, vj, code === 2);
            if (sweepBox[0] < tbx0) tbx0 = sweepBox[0];
            if (sweepBox[1] < tby0) tby0 = sweepBox[1];
            if (sweepBox[2] > tbx1) tbx1 = sweepBox[2];
            if (sweepBox[3] > tby1) tby1 = sweepBox[3];
          }
          if (nz > maxDep) maxDep = nz;
        }
        if (hasXY) {
          if (dE > 0) flags |= F_DEP;
          if (rN + 2 > rCap) {
            rCap *= 2;
            rec = grown(rec, rCap * REC);
          }
          if (ctx) {
            // The travel that brought the head here may sit just before the tower context opens:
            // commit the staged line, or mark the exit record that came right before.
            if (lastUnrecorded) {
              rec[rN * REC + R_FL] += F_PRE;
              rN += 1;
              lastUnrecorded = false;
            } else if (lastRecord >= 0) {
              const fl = rec[lastRecord * REC + R_FL];
              if ((fl & (F_CTX | F_PRE)) === 0) rec[lastRecord * REC + R_FL] = fl + F_PRE;
            }
          }
          const o = rN * REC;
          rec[o] = ls;
          rec[o + R_CE] = codeEnd;
          rec[o + R_XS] = xs;
          rec[o + R_XE] = xe;
          rec[o + R_YS] = ys;
          rec[o + R_YE] = ye;
          rec[o + R_PX] = ox;
          rec[o + R_PY] = oy;
          rec[o + R_TX] = nx;
          rec[o + R_TY] = ny;
          rec[o + R_Z0] = oz;
          rec[o + R_Z1] = nz;
          rec[o + R_TOP] = maxDep;
          rec[o + R_PM] = pN;
          rec[o + R_TM] = tN;
          rec[o + R_FL] = flags | (primed && ctx ? F_PRIMED : 0);
          primed = false;
          if (ctx) {
            lastRecord = rN;
            rN += 1;
            pendingExit = true;
          } else if (pendingExit) {
            lastRecord = rN;
            rN += 1;
            pendingExit = false;
            lastUnrecorded = false;
          } else {
            lastUnrecorded = true; // staged in slot rN, not committed
            lastRecord = -1;
          }
        }
        ox = nx;
        oy = ny;
        oz = nz;
        if (b[j] !== 10) j = lineEnd(b, j, n);
        i = j + 1;
        continue;
      }
      if (code === 90) absXYZ = true;
      else if (code === 91) absXYZ = false;
      else if (code === 92) {
        // G92: only an E reset is understood
        let g92Words = 0;
        for (;;) {
          d = b[j];
          if (d === 32 || d === 9) {
            j += 1;
            continue;
          }
          if (d === 10 || d === 13 || d === 59 || j >= n) break;
          const letter = d & 0xdf;
          const v = numberAt(b, j + 1);
          j = numEnd > j + 1 ? numEnd : j + 1;
          g92Words += 1;
          if (letter === 69) eLast = v === v ? v : 0;
          else if ((letter === 88 || letter === 89 || letter === 90) && unsupported === '') {
            unsupported = 'G92 moves the X/Y/Z origin (line ' + lines + ')';
          }
        }
        if (g92Words === 0 && unsupported === '') unsupported = 'G92 with no words resets every axis (line ' + lines + ')';
      } else if (code === 28) {
        ox = NaN;
        oy = NaN;
      } else if (code === 17 || code === 18 || code === 19) plane = code;
    } else if (c === 59) {
      // ---- comment
      let j = i + 1;
      let d = b[j];
      while (d === 32 || d === 9) {
        j += 1;
        d = b[j];
      }
      if (d === 84 || d === 70) {
        let at = -1;
        if (d === 84 && matchAt(b, j, K_TYPE)) at = j + 5;
        else if (d === 70 && matchAt(b, j, K_FEATURE)) at = j + 8;
        if (at >= 0) {
          while (b[at] === 32) at += 1;
          let tw = false;
          const prime = matchLowerAt(b, at, K_ROLE_PRIME);
          if (prime || matchLowerAt(b, at, K_ROLE_WIPE)) {
            let e = at + (prime ? 11 : 10);
            while (b[e] === 32 || b[e] === 9 || b[e] === 13) e += 1;
            tw = e >= n || b[e] === 10 || b[e] === 59;
          }
          typeTower = tw;
        }
      } else if (d === 87) {
        if (matchAt(b, j, K_WIDTH)) {
          const w = numberAt(b, j + 6);
          if (w === w && w > 0) halfW = w / 2;
        } else if (matchAt(b, j, K_WIPE_TOWER)) {
          const at = j + 11;
          if (matchAt(b, at, K_START) && !isWordByte(b[at + 5])) inBlock = true;
          else if (matchAt(b, at, K_END) && !isWordByte(b[at + 3])) inBlock = false;
        }
      } else if (d === 80) {
        if (matchAt(b, j, K_PRIME_TOWER)) {
          const at = j + 12;
          if (matchAt(b, at, K_START) && !isWordByte(b[at + 5])) inBlock = true;
          else if (matchAt(b, at, K_END) && !isWordByte(b[at + 3])) inBlock = false;
        }
      } else if (d === 76) {
        if (matchAt(b, j, K_LAYER_CHANGE)) typeTower = false;
      } else if (d === 67) {
        if (matchAt(b, j, K_CP)) {
          const at = j + 14;
          if (matchAt(b, at, K_START) || matchAt(b, at, K_UNLOAD)) inCP = true;
          else if (matchAt(b, at, K_END)) inCP = false;
        } else if (matchAt(b, j, K_CHANGE_LAYER)) typeTower = false;
      } else if (d === 110) {
        if (matchAt(b, j, K_NOZZLE)) {
          let at = j + 15;
          while (b[at] === 32) at += 1;
          if (b[at] === 61) {
            at += 1;
            for (;;) {
              while (b[at] === 32 || b[at] === 44) at += 1;
              const v = numberAt(b, at);
              if (v !== v) break;
              if (v > nozzleMax && v < 5) nozzleMax = v;
              at = numEnd;
            }
          }
        }
      }
    } else if (c === 77 || c === 109) {
      // ---- M82 / M83
      if (b[i + 1] === 56 && !(b[i + 3] >= 48 && b[i + 3] <= 57)) {
        if (b[i + 2] === 50) absE = true;
        else if (b[i + 2] === 51) absE = false;
      }
    } else if (c === 66) {
      if (matchAt(b, i, K_BED_MESH)) {
        const e = lineEnd(b, i, n);
        meshCalls += 1;
        if (findInLine(b, i, e, K_MESH_MIN) >= 0 || findInLine(b, i, e, K_MESH_MAX) >= 0) meshExplicit += 1;
      }
    } else if (c === 69) {
      if (matchAt(b, i, K_EXCLUDE_DEFINE)) {
        const e = lineEnd(b, i, n);
        let at = findInLine(b, i, e, K_POLYGON);
        if (at >= 0) {
          at += 8;
          let isX = true;
          let px = 0;
          let pairs = 0;
          while (at < e) {
            const ch = b[at];
            if ((ch >= 48 && ch <= 57) || ch === 45 || ch === 46) {
              const v = numberAt(b, at);
              if (v !== v) {
                at += 1;
                continue;
              }
              at = numEnd;
              if (isX) px = v;
              else {
                if (px < px0) px0 = px;
                if (px > px1) px1 = px;
                if (v < py0) py0 = v;
                if (v > py1) py1 = v;
                pairs += 1;
              }
              isX = !isX;
            } else if (ch === 32 && pairs > 0 && b[at - 1] === 93 && b[at - 2] === 93) {
              break; // end of the POLYGON value
            } else at += 1;
          }
          if (pairs > 0) polyCount += 1;
        }
      }
    } else if (c === 83 || c === 115) {
      if ((matchUpperAt(b, i, K_SET_GCODE_OFFSET) || matchUpperAt(b, i, K_SAVE_STATE)) && unsupported === '') {
        unsupported = 'SET_GCODE_OFFSET / SAVE_GCODE_STATE changes the coordinate frame (line ' + lines + ')';
      }
    } else if (c === 82 || c === 114) {
      if (matchUpperAt(b, i, K_RESTORE_STATE) && unsupported === '') unsupported = 'RESTORE_GCODE_STATE changes the coordinate frame (line ' + lines + ')';
    } else if (c === 78 || c === 110) {
      // "N123 G1 ..." : the command behind a line number is not read here, so the file is refused
      if (b[i + 1] >= 48 && b[i + 1] <= 57 && unreadable === '') unreadable = 'a line that starts with a line number (N word, line ' + lines + ')';
    }
    const e = b.indexOf(10, i);
    i = e < 0 ? n : e + 1;
  }

  st.i = i;
  st.unreadable = unreadable;
  st.unsupported = unsupported;
  st.part = part;
  st.tower = tower;
  st.rec = rec;
  st.pN = pN;
  st.tN = tN;
  st.rN = rN;
  st.lines = lines;
  st.ox = ox;
  st.oy = oy;
  st.oz = oz;
  st.eLast = eLast;
  st.plane = plane;
  st.lastRecord = lastRecord;
  st.halfW = halfW;
  st.maxDep = maxDep;
  st.towerHalfW = towerHalfW;
  st.partHalfWMax = partHalfWMax;
  st.tbx0 = tbx0;
  st.tby0 = tby0;
  st.tbx1 = tbx1;
  st.tby1 = tby1;
  st.px0 = px0;
  st.py0 = py0;
  st.px1 = px1;
  st.py1 = py1;
  st.polyCount = polyCount;
  st.meshCalls = meshCalls;
  st.meshExplicit = meshExplicit;
  st.nozzleMax = nozzleMax;
  st.absXYZ = absXYZ;
  st.absE = absE;
  st.inBlock = inBlock;
  st.typeTower = typeTower;
  st.inCP = inCP;
  st.pendingExit = pendingExit;
  st.lastUnrecorded = lastUnrecorded;
  st.hasArcDeposits = hasArcDeposits;
  st.primed = primed;
}

// ---------------------------------------------------------------- geometry
/** Squared distance from point (px,py) to segment a-b. */
function pointSegSq(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const ux = bx - ax;
  const uy = by - ay;
  const wx = px - ax;
  const wy = py - ay;
  const uu = ux * ux + uy * uy;
  let t = uu > 0 ? (wx * ux + wy * uy) / uu : 0;
  if (t < 0) t = 0;
  else if (t > 1) t = 1;
  const dx = wx - t * ux;
  const dy = wy - t * uy;
  return dx * dx + dy * dy;
}
function orient(ax: number, ay: number, bx: number, by: number, cx: number, cy: number): number {
  return (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
}
/** Squared distance between segments a-b and c-d (0 when they cross). */
export function segSegSq(ax: number, ay: number, bx: number, by: number, cx: number, cy: number, dx: number, dy: number): number {
  const o1 = orient(ax, ay, bx, by, cx, cy);
  const o2 = orient(ax, ay, bx, by, dx, dy);
  const o3 = orient(cx, cy, dx, dy, ax, ay);
  const o4 = orient(cx, cy, dx, dy, bx, by);
  if (((o1 > 0 && o2 < 0) || (o1 < 0 && o2 > 0)) && ((o3 > 0 && o4 < 0) || (o3 < 0 && o4 > 0))) return 0;
  let m = pointSegSq(ax, ay, cx, cy, dx, dy);
  let v = pointSegSq(bx, by, cx, cy, dx, dy);
  if (v < m) m = v;
  v = pointSegSq(cx, cy, ax, ay, bx, by);
  if (v < m) m = v;
  v = pointSegSq(dx, dy, ax, ay, bx, by);
  if (v < m) m = v;
  return m;
}

/**
 * Euclidean distance transform, squared, in cell units. Two separable passes.
 * `grid` holds 0 on obstacle cells and any value >= 1e20 elsewhere, and is
 * overwritten with the squared distance to the nearest obstacle cell.
 *
 * Pass 1 (columns): the input is 0 or "infinite", so the lower envelope of the
 * parabolas (y - q)^2 is simply the squared distance to the nearest obstacle in
 * the column, found with one sweep down and one sweep up.
 * Pass 2 (rows): for each row, the lower envelope of the parabolas
 * (x - q)^2 + g(q), where g is the pass-1 result, built left to right with a
 * stack of parabola vertices and the abscissas where neighbours intersect.
 */
export function distanceTransformSq(grid: Float64Array, w: number, h: number): void {
  const INF = 1e20;
  for (let x = 0; x < w; x += 1) {
    let run = -1; // cells since the last obstacle, -1 when none seen yet
    for (let y = 0, o = x; y < h; y += 1, o += w) {
      if (grid[o] === 0) run = 0;
      else if (run >= 0) {
        run += 1;
        grid[o] = run * run;
      } else grid[o] = INF;
    }
    run = -1;
    for (let y = h - 1, o = x + (h - 1) * w; y >= 0; y -= 1, o -= w) {
      if (grid[o] === 0) run = 0;
      else if (run >= 0) {
        run += 1;
        const d = run * run;
        if (d < grid[o]) grid[o] = d;
      }
    }
  }
  const f = new Float64Array(w);
  const v = new Int32Array(w);
  const z = new Float64Array(w + 1);
  for (let y = 0; y < h; y += 1) {
    const row = y * w;
    let k = -1;
    for (let q = 0; q < w; q += 1) {
      const fq = grid[row + q];
      f[q] = fq;
      if (fq >= INF) continue;
      if (k < 0) {
        k = 0;
        v[0] = q;
        z[0] = -INF;
        z[1] = INF;
        continue;
      }
      let sx = 0;
      for (;;) {
        const p = v[k];
        sx = (fq + q * q - (f[p] + p * p)) / (2 * (q - p));
        if (sx <= z[k] && k > 0) k -= 1;
        else break;
      }
      k += 1;
      v[k] = q;
      z[k] = sx;
      z[k + 1] = INF;
    }
    if (k < 0) continue;
    let j = 0;
    for (let q = 0; q < w; q += 1) {
      while (z[j + 1] < q) j += 1;
      const p = v[j];
      grid[row + q] = (q - p) * (q - p) + f[p];
    }
  }
}

// ---------------------------------------------------------------- solver
// The loops below are kept free of closures and object literals so each stays
// in one optimised form; small results travel through module-level scratch slots.

interface TowerIndex {
  cell: number;
  x0: number;
  y0: number;
  nx: number;
  ny: number;
  start: Int32Array;
  items: Int32Array;
  /** Unique tower segments (layers repeat the same paths), 4 numbers each. */
  seg: Float64Array;
  count: number;
}

/** Copy tower segments into `seg`, dropping exact repeats. Returns how many are kept. */
function uniqueSegments(src: Float64Array, n: number, stride: number, seg: Float64Array): number {
  let size = 1024;
  while (size < n * 2) size *= 2;
  const table = new Int32Array(size).fill(-1);
  let count = 0;
  for (let k = 0; k < n; k += 1) {
    const o = k * stride;
    const a = src[o];
    const b2 = src[o + 1];
    const c = src[o + 2];
    const d = src[o + 3];
    let h = (Math.round(a * 1000) * 73856093) ^ (Math.round(b2 * 1000) * 19349663) ^ (Math.round(c * 1000) * 83492791) ^ (Math.round(d * 1000) * 2654435761);
    h = (h ^ (h >>> 15)) & (size - 1);
    for (;;) {
      const at = table[h];
      if (at < 0) {
        table[h] = count;
        const u = count * 4;
        seg[u] = a;
        seg[u + 1] = b2;
        seg[u + 2] = c;
        seg[u + 3] = d;
        count += 1;
        break;
      }
      const u = at * 4;
      if (seg[u] === a && seg[u + 1] === b2 && seg[u + 2] === c && seg[u + 3] === d) break;
      h = (h + 1) & (size - 1);
    }
  }
  return count;
}

function bucketOf(v: number, origin: number, cell: number, limit: number): number {
  const q = Math.floor((v - origin) / cell);
  return q < 0 ? 0 : q >= limit ? limit - 1 : q;
}

/** Bucket the unique segments on a coarse grid (counting sort into `start` / `items`). */
function fillBuckets(seg: Float64Array, count: number, x0: number, y0: number, cell: number, nx: number, ny: number, start: Int32Array, items: Int32Array | null): number {
  let total = 0;
  for (let k = 0; k < count; k += 1) {
    const o = k * 4;
    const ax = seg[o];
    const ay = seg[o + 1];
    const bx = seg[o + 2];
    const by = seg[o + 3];
    const c0 = bucketOf(ax < bx ? ax : bx, x0, cell, nx);
    const c1 = bucketOf(ax > bx ? ax : bx, x0, cell, nx);
    const r0 = bucketOf(ay < by ? ay : by, y0, cell, ny);
    const r1 = bucketOf(ay > by ? ay : by, y0, cell, ny);
    for (let r = r0; r <= r1; r += 1) {
      for (let c = c0; c <= c1; c += 1) {
        if (items === null) start[r * nx + c + 1] += 1;
        else {
          items[start[r * nx + c]] = k;
          start[r * nx + c] += 1;
        }
        total += 1;
      }
    }
  }
  return total;
}

function buildTowerIndex(s: Scan): TowerIndex {
  const cell = 4;
  const x0 = s.tb[0];
  const y0 = s.tb[1];
  const nx = Math.max(1, Math.ceil((s.tb[2] - x0) / cell + 1e-9));
  const ny = Math.max(1, Math.ceil((s.tb[3] - y0) / cell + 1e-9));
  const seg = new Float64Array(s.tN * 4);
  const count = uniqueSegments(s.tower, s.tN, TS, seg);
  const start = new Int32Array(nx * ny + 1);
  const total = fillBuckets(seg, count, x0, y0, cell, nx, ny, start, null);
  for (let q = 0; q < nx * ny; q += 1) start[q + 1] += start[q];
  const items = new Int32Array(total);
  const cursor = start.slice();
  fillBuckets(seg, count, x0, y0, cell, nx, ny, cursor, items);
  return { cell, x0, y0, nx, ny, start, items, seg, count };
}

/**
 * How many separate groups the tower deposits form. Two deposits are in one
 * group when their index buckets (4 mm cells) touch, corners included, so
 * separate groups are always at least one whole empty cell (4 mm) apart.
 */
function towerClusters(idx: TowerIndex): number {
  const nx = idx.nx;
  const ny = idx.ny;
  const total = nx * ny;
  const seen = new Uint8Array(total);
  const stack = new Int32Array(total);
  let groups = 0;
  for (let q0 = 0; q0 < total; q0 += 1) {
    if (seen[q0] === 1 || idx.start[q0 + 1] === idx.start[q0]) continue;
    groups += 1;
    let top = 0;
    stack[0] = q0;
    seen[q0] = 1;
    while (top >= 0) {
      const q = stack[top];
      top -= 1;
      const cc = q % nx;
      const rr = (q - cc) / nx;
      for (let dr = -1; dr <= 1; dr += 1) {
        const r2 = rr + dr;
        if (r2 < 0 || r2 >= ny) continue;
        for (let dc = -1; dc <= 1; dc += 1) {
          const c2 = cc + dc;
          if (c2 < 0 || c2 >= nx) continue;
          const q2 = r2 * nx + c2;
          if (seen[q2] === 1 || idx.start[q2 + 1] === idx.start[q2]) continue;
          seen[q2] = 1;
          top += 1;
          stack[top] = q2;
        }
      }
    }
  }
  return groups;
}

/** Lower `best` with the distance from one part segment (already in the tower's frame) to the tower. */
function gapToTower(idx: TowerIndex, ax: number, ay: number, cx: number, cy: number, r: number, bestIn: number): number {
  let best = bestIn;
  const seg = idx.seg;
  const cell = idx.cell;
  const lox = ax < cx ? ax : cx;
  const hix = ax > cx ? ax : cx;
  const loy = ay < cy ? ay : cy;
  const hiy = ay > cy ? ay : cy;
  let c0 = 0;
  let r0 = 0;
  let c1 = idx.nx - 1;
  let r1 = idx.ny - 1;
  if (best !== Infinity) {
    const reach = best + r;
    c0 = Math.floor((lox - reach - idx.x0) / cell);
    c1 = Math.floor((hix + reach - idx.x0) / cell);
    r0 = Math.floor((loy - reach - idx.y0) / cell);
    r1 = Math.floor((hiy + reach - idx.y0) / cell);
    if (c0 < 0) c0 = 0;
    if (r0 < 0) r0 = 0;
    if (c1 >= idx.nx) c1 = idx.nx - 1;
    if (r1 >= idx.ny) r1 = idx.ny - 1;
  }
  for (let rr = r0; rr <= r1; rr += 1) {
    const cy0 = idx.y0 + rr * cell;
    const gy = loy > cy0 + cell ? loy - cy0 - cell : hiy < cy0 ? cy0 - hiy : 0;
    for (let cc = c0; cc <= c1; cc += 1) {
      const q = rr * idx.nx + cc;
      const end = idx.start[q + 1];
      let it = idx.start[q];
      if (end === it) continue;
      // skip a bucket whose box cannot hold anything nearer than the best so far
      const cx0 = idx.x0 + cc * cell;
      const gx = lox > cx0 + cell ? lox - cx0 - cell : hix < cx0 ? cx0 - hix : 0;
      if (Math.sqrt(gx * gx + gy * gy) - r >= best) continue;
      for (; it < end; it += 1) {
        const t = idx.items[it] * 4;
        const d = Math.sqrt(segSegSq(ax, ay, cx, cy, seg[t], seg[t + 1], seg[t + 2], seg[t + 3])) - r;
        if (d < best) best = d;
      }
    }
  }
  return best;
}

/**
 * Exact minimum over all (tower segment, part segment) pairs of
 * centre distance - part bead radius, with the tower shifted by (dx, dy).
 * Returns Infinity when there are no part segments.
 */
function exactGap(s: Scan, idx: TowerIndex, dx: number, dy: number, fallbackR: number): number {
  const ps = s.part;
  const pN = s.pN;
  const bx0 = s.tb[0];
  const by0 = s.tb[1];
  const bx1 = s.tb[2];
  const by1 = s.tb[3];
  // Work in the tower's own frame: move the part by (-dx, -dy).
  // Pass 1: the part segment whose box is nearest the tower box gives a tight first bound.
  let first = -1;
  let firstLb = Infinity;
  for (let k = 0; k < pN; k += 1) {
    const o = k * PS;
    const ax = ps[o] - dx;
    const ay = ps[o + 1] - dy;
    const cx = ps[o + 2] - dx;
    const cy = ps[o + 3] - dy;
    const lox = ax < cx ? ax : cx;
    const hix = ax > cx ? ax : cx;
    const loy = ay < cy ? ay : cy;
    const hiy = ay > cy ? ay : cy;
    const gx = lox > bx1 ? lox - bx1 : hix < bx0 ? bx0 - hix : 0;
    const gy = loy > by1 ? loy - by1 : hiy < by0 ? by0 - hiy : 0;
    const lb = Math.sqrt(gx * gx + gy * gy) - (ps[o + 5] > 0 ? ps[o + 5] : fallbackR);
    if (lb < firstLb) {
      firstLb = lb;
      first = k;
    }
  }
  if (first < 0) return Infinity;
  const o1 = first * PS;
  let best = gapToTower(idx, ps[o1] - dx, ps[o1 + 1] - dy, ps[o1 + 2] - dx, ps[o1 + 3] - dy, ps[o1 + 5] > 0 ? ps[o1 + 5] : fallbackR, Infinity);
  // Pass 2: every part segment whose box could still beat the bound.
  for (let k = 0; k < pN; k += 1) {
    const o = k * PS;
    const ax = ps[o] - dx;
    const ay = ps[o + 1] - dy;
    const cx = ps[o + 2] - dx;
    const cy = ps[o + 3] - dy;
    const lox = ax < cx ? ax : cx;
    const hix = ax > cx ? ax : cx;
    const loy = ay < cy ? ay : cy;
    const hiy = ay > cy ? ay : cy;
    const gx = lox > bx1 ? lox - bx1 : hix < bx0 ? bx0 - hix : 0;
    const gy = loy > by1 ? loy - by1 : hiy < by0 ? by0 - hiy : 0;
    const r = ps[o + 5] > 0 ? ps[o + 5] : fallbackR;
    if (Math.sqrt(gx * gx + gy * gy) - r < best && k !== first) best = gapToTower(idx, ax, ay, cx, cy, r, best);
  }
  return best;
}

/** Mark every grid cell a part centre line passes through (0 = obstacle). */
function rasterParts(s: Scan, grid: Float64Array, N: number, cell: number): void {
  const ps = s.part;
  const half = cell / 2;
  const inv = 1 / cell;
  for (let k = 0; k < s.pN; k += 1) {
    const o = k * PS;
    const ax = ps[o];
    const ay = ps[o + 1];
    const ux = ps[o + 2] - ax;
    const uy = ps[o + 3] - ay;
    const mx = ux < 0 ? -ux : ux;
    const my = uy < 0 ? -uy : uy;
    const span = mx > my ? mx : my;
    const steps = span <= half ? 1 : Math.ceil((span * 1.4143) / half);
    const sx = ux / steps;
    const sy = uy / steps;
    for (let q = 0; q <= steps; q += 1) {
      const gx = Math.floor((ax + sx * q) * inv);
      const gy = Math.floor((ay + sy * q) * inv);
      if (gx >= 0 && gy >= 0 && gx < N && gy < N) grid[gy * N + gx] = 0;
    }
  }
}

/** Row prefix counts of forbidden cells (squared distance under reachSq). */
function forbiddenPrefix(grid: Float64Array, N: number, reachSq: number, pre: Int32Array): void {
  for (let y = 0; y < N; y += 1) {
    let acc = 0;
    const row = y * N;
    const prow = y * (N + 1);
    for (let x = 0; x < N; x += 1) {
      if (grid[row + x] < reachSq) acc += 1;
      pre[prow + x + 1] = acc;
    }
  }
}

/** Tower footprint as one filled span of cells per grid row. Returns first row * 65536 + last row. */
function towerRows(s: Scan, N: number, cell: number, rowMin: Int32Array, rowMax: Int32Array): number {
  const ts = s.tower;
  const half = cell / 2;
  const inv = 1 / cell;
  let tr0 = N;
  let tr1 = 0;
  for (let k = 0; k < s.tN; k += 1) {
    const o = k * TS;
    const ax = ts[o];
    const ay = ts[o + 1];
    const ux = ts[o + 2] - ax;
    const uy = ts[o + 3] - ay;
    const mx = ux < 0 ? -ux : ux;
    const my = uy < 0 ? -uy : uy;
    const span = mx > my ? mx : my;
    const steps = span <= half ? 1 : Math.ceil((span * 1.4143) / half);
    const sx = ux / steps;
    const sy = uy / steps;
    for (let q = 0; q <= steps; q += 1) {
      const gx = Math.floor((ax + sx * q) * inv);
      const gy = Math.floor((ay + sy * q) * inv);
      if (gy < 0 || gy >= N) continue;
      if (gx < rowMin[gy]) rowMin[gy] = gx;
      if (gx > rowMax[gy]) rowMax[gy] = gx;
      if (gy < tr0) tr0 = gy;
      if (gy > tr1) tr1 = gy;
    }
  }
  return tr0 * 65536 + tr1;
}

function shiftIsFree(kx: number, ky: number, N: number, tr0: number, tr1: number, rowMin: Int32Array, rowMax: Int32Array, pre: Int32Array): boolean {
  for (let r = tr0; r <= tr1; r += 1) {
    if (rowMax[r] < 0) continue;
    const row = r + ky;
    const c0 = rowMin[r] + kx;
    const c1 = rowMax[r] + kx;
    if (row < 0 || row >= N || c0 < 0 || c1 >= N) return false;
    const p = row * (N + 1);
    if (pre[p + c1 + 1] - pre[p + c0] !== 0) return false;
  }
  return true;
}

/**
 * Nearest free whole-cell shift to (0, 0), searched in square rings. Returns
 * true and writes the shift to foundShift[0..1], or false when none exists.
 * Shifts listed in `banned` (kx, ky pairs) are skipped.
 */
const foundShift = new Int32Array(2);
function nearestFreeShift(
  kx0: number,
  kx1: number,
  ky0: number,
  ky1: number,
  N: number,
  tr0: number,
  tr1: number,
  rowMin: Int32Array,
  rowMax: Int32Array,
  pre: Int32Array,
  banned: Int32Array,
  bannedCount: number,
): boolean {
  const a = kx0 < 0 ? -kx0 : kx0;
  const b2 = kx1 < 0 ? -kx1 : kx1;
  const c = ky0 < 0 ? -ky0 : ky0;
  const d = ky1 < 0 ? -ky1 : ky1;
  const maxRing = Math.max(a, b2, c, d);
  let best = Infinity;
  let found = false;
  for (let ring = 0; ring <= maxRing && ring * ring < best; ring += 1) {
    // the four sides of the square ring; side 0/1 are the full bottom/top rows
    for (let sideIdx = 0; sideIdx < 4; sideIdx += 1) {
      const from = sideIdx < 2 ? -ring : -ring + 1;
      const to = sideIdx < 2 ? ring : ring - 1;
      for (let t = from; t <= to; t += 1) {
        const kx = sideIdx === 0 || sideIdx === 1 ? t : sideIdx === 2 ? -ring : ring;
        const ky = sideIdx === 0 ? -ring : sideIdx === 1 ? ring : t;
        if (kx < kx0 || kx > kx1 || ky < ky0 || ky > ky1) continue;
        const d2 = kx * kx + ky * ky;
        if (d2 >= best) continue;
        let skip = false;
        for (let q = 0; q < bannedCount; q += 1) if (banned[q * 2] === kx && banned[q * 2 + 1] === ky) skip = true;
        if (skip) continue;
        if (shiftIsFree(kx, ky, N, tr0, tr1, rowMin, rowMax, pre)) {
          best = d2;
          found = true;
          foundShift[0] = kx;
          foundShift[1] = ky;
        }
      }
      if (ring === 0) break;
    }
  }
  return found;
}

interface SolveInput {
  s: Scan;
  idx: TowerIndex;
  region: Box;
  /** bbox of every tower-owned XY target (travel included) */
  travelBox: Box;
  envelope: Box;
  towerR: number;
  regionR: number;
  fallbackPartR: number;
  need: number; // clearance + arc slack
  cell: number;
}
type SolveOutput = { ok: true; dx: number; dy: number; gap: number; method: 'clamp' | 'grid' } | { ok: false; reason: string };

function roundUpMm(v: number): number {
  return Math.ceil((v + 1e-6) * 1000) / 1000;
}
function roundDownMm(v: number): number {
  return Math.floor((v - 1e-6) * 1000) / 1000;
}

function solveShift(inp: SolveInput): SolveOutput {
  const { s, region, travelBox, envelope, towerR, regionR, need } = inp;
  const tb = s.tb;
  // Allowed shifts form a box; its edges are rounded inward to whole microns with 1e-6 mm to spare.
  const loX = roundUpMm(Math.max(region[0] - (tb[0] - regionR), envelope[0] - travelBox[0]));
  const hiX = roundDownMm(Math.min(region[2] - (tb[2] + regionR), envelope[2] - travelBox[2]));
  const loY = roundUpMm(Math.max(region[1] - (tb[1] - regionR), envelope[1] - travelBox[1]));
  const hiY = roundDownMm(Math.min(region[3] - (tb[3] + regionR), envelope[3] - travelBox[3]));
  if (loX > hiX || loY > hiY) {
    const w = tb[2] - tb[0] + 2 * regionR;
    const h = tb[3] - tb[1] + 2 * regionR;
    return {
      ok: false,
      reason: `the tower footprint ${w.toFixed(2)} x ${h.toFixed(2)} mm does not fit the region ${(region[2] - region[0]).toFixed(2)} x ${(region[3] - region[1]).toFixed(2)} mm`,
    };
  }
  // 1. Exact projection of "no move" onto the box of allowed shifts: the true minimum when it is clear.
  const cx = loX > 0 ? loX : hiX < 0 ? hiX : 0;
  const cy = loY > 0 ? loY : hiY < 0 ? hiY : 0;
  const gap0 = exactGap(s, inp.idx, cx, cy, inp.fallbackPartR) - towerR;
  if (gap0 >= need) return { ok: true, dx: cx, dy: cy, gap: gap0, method: 'clamp' };

  // 2. Occupancy grid + distance transform, searched outward from "no move".
  const cell = inp.cell;
  const N = Math.ceil(280 / cell);
  const grid = new Float64Array(N * N).fill(1e20);
  rasterParts(s, grid, N, cell);
  distanceTransformSq(grid, N, N);
  // A tower cell is forbidden when a part cell is nearer than the needed centre distance
  // plus 1.5 cells of quantisation margin, so the grid can only be stricter than the truth.
  const reach = (need + towerR + Math.max(s.partHalfWMax, inp.fallbackPartR)) / cell + 1.5;
  const pre = new Int32Array((N + 1) * N);
  forbiddenPrefix(grid, N, reach * reach, pre);
  const rowMin = new Int32Array(N).fill(1 << 30);
  const rowMax = new Int32Array(N).fill(-1);
  const rows = towerRows(s, N, cell, rowMin, rowMax);
  const tr0 = Math.floor(rows / 65536);
  const tr1 = rows % 65536;
  const kx0 = Math.ceil(loX / cell - 1e-9);
  const kx1 = Math.floor(hiX / cell + 1e-9);
  const ky0 = Math.ceil(loY / cell - 1e-9);
  const ky1 = Math.floor(hiY / cell + 1e-9);
  if (kx0 > kx1 || ky0 > ky1) return { ok: false, reason: 'no whole-cell shift fits the region' };
  const banned = new Int32Array(16);
  for (let attempt = 0; attempt < 8; attempt += 1) {
    if (!nearestFreeShift(kx0, kx1, ky0, ky1, N, tr0, tr1, rowMin, rowMax, pre, banned, attempt)) break;
    const kx = foundShift[0];
    const ky = foundShift[1];
    const dx = kx * cell;
    const dy = ky * cell;
    // Exact (non-grid) confirmation: the grid never certifies a clearance on its own.
    const gap = exactGap(s, inp.idx, dx, dy, inp.fallbackPartR) - towerR;
    if (gap >= need) return { ok: true, dx, dy, gap, method: 'grid' };
    banned[attempt * 2] = kx;
    banned[attempt * 2 + 1] = ky;
  }
  return { ok: false, reason: `no placement keeps ${need.toFixed(2)} mm from every other extrusion inside the region` };
}

// ---------------------------------------------------------------- emit helpers
/** Set when putCoord is handed a value it must never write; relocateTower then fails closed. */
let emitFault = false;
/**
 * Write a coordinate with up to `dec` decimals, trailing zeros trimmed. Returns the new offset.
 * A value that is not a plain plate-scale number is never written: "0" goes out and emitFault is set.
 */
function putCoord(out: Uint8Array, at: number, v: number, dec: number): number {
  let o = at;
  if (!(v > -1e6 && v < 1e6)) {
    emitFault = true;
    out[o] = 48;
    return o + 1;
  }
  let scaled = Math.round(v * P10[dec]);
  if (scaled < 0) {
    out[o] = 45;
    o += 1;
    scaled = -scaled;
  }
  let ip = Math.floor(scaled / P10[dec]);
  let fp = scaled - ip * P10[dec];
  // integer part
  if (ip === 0) {
    out[o] = 48;
    o += 1;
  } else {
    let digits = 0;
    let t = ip;
    while (t > 0) {
      digits += 1;
      t = Math.floor(t / 10);
    }
    for (let k = digits - 1; k >= 0; k -= 1) {
      out[o + k] = 48 + (ip % 10);
      ip = Math.floor(ip / 10);
    }
    o += digits;
  }
  if (fp !== 0) {
    let len = dec;
    while (fp % 10 === 0) {
      fp = Math.floor(fp / 10);
      len -= 1;
    }
    out[o] = 46;
    for (let k = len; k >= 1; k -= 1) {
      out[o + k] = 48 + (fp % 10);
      fp = Math.floor(fp / 10);
    }
    o += len + 1;
  }
  return o;
}
function decimalsOf(b: Uint8Array, from: number, to: number): number {
  for (let i = from; i < to; i += 1) if (b[i] === 46) return to - i - 1;
  return 0;
}
function coordText(v: number, dec: number): string {
  const tmp = new Uint8Array(32);
  const end = putCoord(tmp, 0, v, dec);
  let s = '';
  for (let i = 0; i < end; i += 1) s += String.fromCharCode(tmp[i]);
  return s;
}
function asciiSlice(b: Uint8Array, from: number, to: number): string {
  let s = '';
  for (let i = from; i < to; i += 1) s += String.fromCharCode(b[i]);
  return s;
}

function boxOverhang(inner: Box, outer: Box): number {
  return Math.max(outer[0] - inner[0], outer[1] - inner[1], inner[2] - outer[2], inner[3] - outer[3], 0);
}

// ---------------------------------------------------------------- relocateTower
/** Outputs of the loop helpers below: travel box [0..3], stitch counts [4..6], edited words [7]. */
const scratch = new Float64Array(8);

function partNearBox(s: Scan, x0: number, y0: number, x1: number, y1: number): boolean {
  const ps = s.part;
  for (let k = 0; k < s.pN; k += 1) {
    const o = k * PS;
    const ax = ps[o];
    const ay = ps[o + 1];
    const bx = ps[o + 2];
    const by = ps[o + 3];
    if ((ax < bx ? ax : bx) <= x1 && (ax > bx ? ax : bx) >= x0 && (ay < by ? ay : by) <= y1 && (ay > by ? ay : by) >= y0) return true;
  }
  return false;
}

/** Decide which recorded targets belong to the tower; writes the box of those targets to scratch[0..3]. */
function markOwnership(s: Scan, own: Uint8Array, x0: number, y0: number, x1: number, y1: number): void {
  const rec = s.rec;
  let vx0 = s.tb[0];
  let vy0 = s.tb[1];
  let vx1 = s.tb[2];
  let vy1 = s.tb[3];
  for (let k = 0; k < s.rN; k += 1) {
    const fl = rec[k * REC + R_FL];
    // in tower context, or the travel just before the context opened
    if ((fl & F_CTX) === 0 && (fl & (F_PRE | F_DEP)) !== F_PRE) continue;
    const x = rec[k * REC + R_TX];
    const y = rec[k * REC + R_TY];
    if (x >= x0 && x <= x1 && y >= y0 && y <= y1) {
      own[k] = 1;
      if (x < vx0) vx0 = x;
      if (x > vx1) vx1 = x;
      if (y < vy0) vy0 = y;
      if (y > vy1) vy1 = y;
    }
  }
  // An arc that ends on a tower-owned spot is tower travel too: the box it sweeps moves with the tower.
  const arcs = s.arcs;
  for (let k = 0; k < s.aN; k += 1) {
    const o = k * ARC;
    const x = arcs[o];
    const y = arcs[o + 1];
    if (x >= x0 && x <= x1 && y >= y0 && y <= y1) {
      if (arcs[o + 2] < vx0) vx0 = arcs[o + 2];
      if (arcs[o + 3] < vy0) vy0 = arcs[o + 3];
      if (arcs[o + 4] > vx1) vx1 = arcs[o + 4];
      if (arcs[o + 5] > vy1) vy1 = arcs[o + 5];
    }
  }
  scratch[0] = vx0;
  scratch[1] = vy0;
  scratch[2] = vx1;
  scratch[3] = vy1;
}

/**
 * First record the emitter would have to rewrite (tower-owned, or a stitch)
 * whose start or target is not a known position, e.g. after G28. Returns the
 * record index or -1.
 */
function unknownPositionAt(s: Scan, own: Uint8Array): number {
  const rec = s.rec;
  let frame = 0;
  for (let k = 0; k < s.rN; k += 1) {
    const f = own[k];
    if (f === 1 || f !== frame) {
      const ro = k * REC;
      const sum = rec[ro + R_PX] + rec[ro + R_PY] + rec[ro + R_TX] + rec[ro + R_TY];
      if (!(sum - sum === 0)) return k;
    }
    frame = f;
  }
  return -1;
}
function lineNumberAt(b: Uint8Array, offset: number): number {
  let line = 1;
  for (let i = b.indexOf(10); i >= 0 && i < offset; i = b.indexOf(10, i + 1)) line += 1;
  return line;
}

/** Does the chord a-b pass within a bead of any earlier deposit taller than `limit`? */
function chordCrossesTaller(s: Scan, k: number, ax: number, ay: number, bx: number, by: number, limit: number, dx: number, dy: number, towerR: number, fallbackR: number): boolean {
  const rec = s.rec;
  const pEnd = rec[k * REC + R_PM];
  const pp = s.part;
  for (let q = 0; q < pEnd; q += 1) {
    const o = q * PS;
    if (pp[o + 4] <= limit) continue;
    const r = (pp[o + 5] > 0 ? pp[o + 5] : fallbackR) + 0.2;
    if (segSegSq(ax, ay, bx, by, pp[o], pp[o + 1], pp[o + 2], pp[o + 3]) < r * r) return true;
  }
  const tEnd = rec[k * REC + R_TM];
  const tt = s.tower;
  const tr = towerR + 0.2;
  for (let q = 0; q < tEnd; q += 1) {
    const o = q * TS;
    if (tt[o + 4] <= limit) continue;
    if (segSegSq(ax, ay, bx, by, tt[o] + dx, tt[o + 1] + dy, tt[o + 2] + dx, tt[o + 3] + dy) < tr * tr) return true;
  }
  return false;
}

const STITCH_OK = 0;
const STITCH_ARC = 1;
const STITCH_AMBIGUOUS = 2;
const STITCH_RELATIVE = 3;
const STITCH_NO_ROOM = 4;
const STITCH_PRIME = 5;

/**
 * Swept travel-corridor proof. A stitch is a travel whose two ends have
 * different owners. Each retargeted chord must not cross an island taller than
 * the travel + 0.05 mm; where it would, hop[k] is set so the emitter lifts first.
 * Counts go to scratch[4..6] (stitches, exact checks, hops).
 */
function proveStitches(s: Scan, own: Uint8Array, hop: Uint8Array, dx: number, dy: number, towerR: number, fallbackR: number, x0: number, y0: number, x1: number, y1: number, nearMm: number): number {
  const rec = s.rec;
  let stitches = 0;
  let exactChecks = 0;
  let hops = 0;
  let frame = 0;
  let status = STITCH_OK;
  for (let k = 0; k < s.rN && status === STITCH_OK; k += 1) {
    const f = own[k];
    if (f === frame) continue;
    stitches += 1;
    const ro = k * REC;
    const flags = rec[ro + R_FL];
    if ((flags & F_ARC) !== 0) status = STITCH_ARC;
    // Plastic pushed out at a spot that stays behind while the next move goes to the moved tower
    // (an un-retract in place, or a bead that starts off the tower) would be left at the old tower spot.
    if (f === 1 && (flags & F_DEP) !== 0) status = STITCH_PRIME;
    else if (f === 1 && (flags & F_PRIMED) !== 0) {
      const qx = rec[ro + R_PX];
      const qy = rec[ro + R_PY];
      if (!(qx < x0 - nearMm || qx > x1 + nearMm || qy < y0 - nearMm || qy > y1 + nearMm)) status = STITCH_PRIME;
    }
    // The part-side end of a stitch must be clearly off the tower, or ownership is ambiguous.
    const mx = rec[ro + (f === 1 ? R_PX : R_TX)];
    const my = rec[ro + (f === 1 ? R_PY : R_TY)];
    if (mx >= x0 && mx <= x1 && my >= y0 && my <= y1) status = STITCH_AMBIGUOUS;
    const z0 = rec[ro + R_Z0];
    const z1 = rec[ro + R_Z1];
    const zmin = z0 < z1 ? z0 : z1;
    const top = rec[ro + R_TOP];
    if (top > zmin + 0.05) {
      // Something taller than this travel exists: test the new chord against every earlier, taller deposit.
      exactChecks += 1;
      const ax = rec[ro + R_PX] + (frame === 1 ? dx : 0);
      const ay = rec[ro + R_PY] + (frame === 1 ? dy : 0);
      const bx = rec[ro + R_TX] + (f === 1 ? dx : 0);
      const by = rec[ro + R_TY] + (f === 1 ? dy : 0);
      const crosses = ax === ax && ay === ay ? chordCrossesTaller(s, k, ax, ay, bx, by, zmin + 0.05, dx, dy, towerR, fallbackR) : true;
      if (crosses) {
        if ((flags & F_REL) !== 0) status = STITCH_RELATIVE;
        else if (top + 0.4 > U1_Z_MAX) status = STITCH_NO_ROOM;
        else {
          hop[k] = 1;
          hops += 1;
        }
      }
    }
    frame = f;
  }
  scratch[4] = stitches;
  scratch[5] = exactChecks;
  scratch[6] = hops;
  return status;
}

function copyBytes(src: Uint8Array, from: number, to: number, out: Uint8Array, at: number): number {
  const len = to - from;
  if (len > 64) out.set(src.subarray(from, to), at);
  else for (let q = 0; q < len; q += 1) out[at + q] = src[from + q];
  return at + len;
}

/**
 * Text for a stitch that must lift first: rise, travel, come down to the line's own Z.
 * Words are read letter by letter (so "G1X10Y20" works), the indent is kept, and
 * added lines end the way the edited line ends (CR LF stays CR LF).
 */
function hopLines(bytes: Uint8Array, ls: number, ce: number, wantX: number, wantY: number, lift: number, z1: number): string {
  let j = ls;
  while (j < ce && (bytes[j] === 32 || bytes[j] === 9)) j += 1;
  const indent = asciiSlice(bytes, ls, j);
  let cmd = '';
  let rest = '';
  while (j < ce) {
    const ws = j;
    j += 1;
    while (j < ce) {
      const c = bytes[j];
      if (!((c >= 48 && c <= 57) || c === 46 || c === 45 || c === 43)) break;
      j += 1;
    }
    const head = bytes[ws] & 0xdf;
    const word = asciiSlice(bytes, ws, j);
    if (cmd === '') cmd = word;
    else if (head !== 88 && head !== 89 && head !== 90) rest += ' ' + word;
    while (j < ce && (bytes[j] === 32 || bytes[j] === 9)) j += 1;
  }
  const le = lineEnd(bytes, ce, bytes.length);
  const eol = le > 0 && bytes[le - 1] === 13 ? '\r\n' : '\n';
  return `${indent}G1 Z${coordText(lift, 3)}${eol}${indent}${cmd} X${coordText(wantX, 6)} Y${coordText(wantY, 6)}${rest}${eol}${indent}G1 Z${coordText(z1, 6)}`;
}

/**
 * Write the repaired file. Only X/Y numbers of tower-owned targets change
 * (plus a missing X or Y word added on a stitch, and lift lines where hop[k] is set).
 * Returns the output length.
 * The count of edited words goes to scratch[7].
 */
function emitShifted(bytes: Uint8Array, s: Scan, own: Uint8Array, hop: Uint8Array, dx: number, dy: number, out: Uint8Array): number {
  const rec = s.rec;
  let o = 0;
  let last = 0;
  let edited = 0;
  let frame = 0;
  for (let k = 0; k < s.rN; k += 1) {
    const f = own[k];
    if (f === 0 && frame === 0) continue;
    const ro = k * REC;
    const rel = (rec[ro + R_FL] & F_REL) !== 0;
    const xs = rec[ro + R_XS];
    const ys = rec[ro + R_YS];
    const xe = rec[ro + R_XE];
    const ye = rec[ro + R_YE];
    const changed = f !== frame;
    // value each word must carry in the output
    const wantX = rel ? rec[ro + R_TX] - rec[ro + R_PX] + (f - frame) * dx : rec[ro + R_TX] + f * dx;
    const wantY = rel ? rec[ro + R_TY] - rec[ro + R_PY] + (f - frame) * dy : rec[ro + R_TY] + f * dy;
    const editX = dx !== 0 && (rel ? changed : xs >= 0 ? f === 1 : changed);
    const editY = dy !== 0 && (rel ? changed : ys >= 0 ? f === 1 : changed);
    frame = f;
    if (hop[k] === 1) {
      const ls = rec[ro + R_LS];
      const ce = rec[ro + R_CE];
      const text = hopLines(bytes, ls, ce, wantX, wantY, rec[ro + R_TOP] + 0.4, rec[ro + R_Z1]);
      o = copyBytes(bytes, last, ls, out, o);
      for (let q = 0; q < text.length; q += 1) out[o + q] = text.charCodeAt(q);
      o += text.length;
      last = ce;
      edited += 1;
      continue;
    }
    if (!editX && !editY) continue;
    const firstIsX = xs >= 0 && (ys < 0 || xs < ys);
    for (let pass = 0; pass < 2; pass += 1) {
      const doX = pass === 0 ? firstIsX : !firstIsX;
      if (doX) {
        if (editX && xs >= 0) {
          o = copyBytes(bytes, last, xs, out, o);
          const dec = decimalsOf(bytes, xs, xe);
          o = putCoord(out, o, wantX, dec > 6 ? (dec > 9 ? 9 : dec) : 6);
          last = xe;
          edited += 1;
        }
      } else if (editY && ys >= 0) {
        o = copyBytes(bytes, last, ys, out, o);
        const dec = decimalsOf(bytes, ys, ye);
        o = putCoord(out, o, wantY, dec > 6 ? (dec > 9 ? 9 : dec) : 6);
        last = ye;
        edited += 1;
      }
    }
    if ((editX && xs < 0) || (editY && ys < 0)) {
      o = copyBytes(bytes, last, rec[ro + R_CE], out, o);
      last = rec[ro + R_CE];
      if (editX && xs < 0) {
        out[o] = 32;
        out[o + 1] = 88;
        o = putCoord(out, o + 2, wantX, 6);
        edited += 1;
      }
      if (editY && ys < 0) {
        out[o] = 32;
        out[o + 1] = 89;
        o = putCoord(out, o + 2, wantY, 6);
        edited += 1;
      }
    }
  }
  scratch[7] = edited;
  // A file may end with the head still at the tower: no later line names X or Y, so nothing is left to fix.
  return copyBytes(bytes, last, bytes.length, out, o);
}

function blankResult(bytes: Uint8Array, lines: number, partSegments: number, towerSegments: number, contextMoves: number, scanMs: number): RelocateResult {
  return {
    repaired: false,
    status: 'fail-closed',
    reason: null,
    bytes,
    dxMm: 0,
    dyMm: 0,
    region: null,
    regionBox: null,
    method: null,
    trigger: { pastEnvelopeMm: 0, meshOverhangMm: 0, adaptiveMesh: false },
    towerBeadRadiusMm: 0,
    towerRegionRadiusMm: 0,
    towerBoxBefore: null,
    towerBoxAfter: null,
    meshBox: null,
    meshOverhangAfterMm: 0,
    clearanceMm: NaN,
    regionNotes: [],
    partial: false,
    meshBoxTooSmall: false,
    caveats: [],
    stats: {
      lines,
      partSegments,
      towerSegments,
      contextMoves,
      editedWords: 0,
      stitches: 0,
      stitchExactChecks: 0,
      zHops: 0,
      scanMs,
      solveMs: 0,
      emitMs: 0,
      totalMs: 0,
    },
  };
}

export function relocateTower(bytes: Uint8Array, options: RelocateOptions = {}): RelocateResult {
  const t0 = performance.now();
  const clearance = options.clearanceMm ?? 6.0;
  const padOption = options.ownershipPadMm ?? DEFAULT_OWNERSHIP_PAD_MM;
  const cell = options.gridCellMm ?? 0.5;
  // Option values are checked before anything is read: a bad one never reaches the solver.
  let optionFault = '';
  if (!(clearance >= 0 && clearance <= 1000)) optionFault = 'clearanceMm must be a number from 0 to 1000';
  else if (!(padOption >= 0 && padOption <= 1000)) optionFault = 'ownershipPadMm must be a number from 0 to 1000';
  else if (!(cell >= GRID_CELL_MIN_MM && cell <= GRID_CELL_MAX_MM)) optionFault = 'gridCellMm must be a number from 0.2 to 5';
  if (optionFault !== '') {
    const refused = blankResult(bytes, 0, 0, 0, 0, 0);
    refused.reason = `invalid option: ${optionFault}`;
    refused.stats.totalMs = performance.now() - t0;
    return refused;
  }
  // Which travel belongs to the tower does not depend on the clearance that was asked for.
  const pad = padOption;
  const s = scanGcode(bytes);
  const t1 = performance.now();
  const result = blankResult(bytes, s.lines, s.pN, s.tN, s.rN, t1 - t0);
  const finish = (status: RelocateResult['status'], reason: string | null): RelocateResult => {
    result.status = status;
    result.reason = reason;
    result.repaired = status === 'repaired';
    if (!result.repaired) result.bytes = bytes;
    release(s);
    result.stats.totalMs = performance.now() - t0;
    return result;
  };

  if (s.unreadable !== '') return finish('fail-closed', `unreadable G-code: ${s.unreadable}`);
  if (s.tN === 0) return finish('not-needed', 'no prime tower deposits were found');
  const nozzle = s.nozzleMax > 0 ? s.nozzleMax : 0.6;
  const fallbackR = nozzle / 2;
  const towerR = s.towerHalfW > 0 ? s.towerHalfW : fallbackR;
  const regionR = Math.max(towerR, nozzle / 2 + 0.25);
  result.towerBeadRadiusMm = towerR;
  result.towerRegionRadiusMm = regionR;
  const tb = s.tb;
  const before: Box = [tb[0] - regionR, tb[1] - regionR, tb[2] + regionR, tb[3] + regionR];
  result.towerBoxBefore = before;
  const adaptive = s.meshCalls > 0 && s.meshExplicit === 0 && s.polyCount > 0;
  const meshBox: Box | null = s.polyCount > 0 ? [s.polyBox[0], s.polyBox[1], s.polyBox[2], s.polyBox[3]] : null;
  result.meshBox = meshBox;
  const pastEnvelope = boxOverhang(before, U1_ENVELOPE);
  const meshOverhang = adaptive && meshBox !== null ? boxOverhang(before, meshBox) : 0;
  result.trigger = { pastEnvelopeMm: pastEnvelope, meshOverhangMm: meshOverhang, adaptiveMesh: adaptive };
  const footW = before[2] - before[0];
  const footH = before[3] - before[1];
  const meshTooSmall = adaptive && meshBox !== null && (footW > meshBox[2] - meshBox[0] || footH > meshBox[3] - meshBox[1]);
  result.meshBoxTooSmall = meshTooSmall;
  if (pastEnvelope <= 0 && meshOverhang <= 0) {
    return finish('not-needed', 'the tower is inside the envelope and inside the probed area');
  }
  if (s.unsupported !== '') return finish('fail-closed', `unsupported G-code: ${s.unsupported}`);

  // ---- the tower must be one block
  const idx = buildTowerIndex(s);
  const clusters = towerClusters(idx);
  if (clusters > 1) {
    return finish('fail-closed', `extrusion labelled as prime tower sits in ${clusters} separate places, so it cannot be moved as one block`);
  }

  // ---- ownership: which targets belong to the tower
  const ox0 = tb[0] - pad;
  const oy0 = tb[1] - pad;
  const ox1 = tb[2] + pad;
  const oy1 = tb[3] + pad;
  if (partNearBox(s, ox0, oy0, ox1, oy1)) {
    return finish(
      'fail-closed',
      `another extrusion lies within ${pad.toFixed(1)} mm of the tower box, so tower travel cannot be told apart from part travel`,
    );
  }
  const own = new Uint8Array(s.rN);
  markOwnership(s, own, ox0, oy0, ox1, oy1);
  const travelBox: Box = [scratch[0], scratch[1], scratch[2], scratch[3]];
  const unknown = unknownPositionAt(s, own);
  if (unknown >= 0) {
    return finish('fail-closed', `a move at the tower starts or ends at an unknown position, for example right after homing (line ${lineNumberAt(bytes, s.rec[unknown * REC + R_LS])})`);
  }
  // travelBox already holds the box swept by every tower-owned arc, so the envelope is used as it is.
  const envelope: Box = U1_ENVELOPE;

  // ---- region tiers: the probed (adaptive mesh) box first when that rule fired, then core, then wide
  const tiers: { kind: RegionKind; box: Box }[] = [];
  if (meshOverhang > 0 && meshBox !== null) tiers.push({ kind: 'mesh', box: meshBox });
  if (meshOverhang <= 0 || (pastEnvelope > 0 && (options.allowCoreWhenMeshInfeasible ?? true))) {
    tiers.push({ kind: 'core', box: U1_SAFE_CORE }, { kind: 'wide', box: U1_WIDE });
  }
  // A chord lies up to one sagitta inside its arc, on the tower side and on the part side.
  const need = clearance + (s.hasArcDeposits ? 2 * ARC_SAGITTA_MM : 0);
  let solved: { dx: number; dy: number; gap: number; method: 'clamp' | 'grid'; kind: RegionKind; box: Box } | null = null;
  for (const tier of tiers) {
    const out = solveShift({ s, idx, region: tier.box, travelBox, envelope, towerR, regionR, fallbackPartR: fallbackR, need, cell });
    if (out.ok) {
      solved = { dx: out.dx, dy: out.dy, gap: out.gap, method: out.method, kind: tier.kind, box: tier.box };
      break;
    }
    result.regionNotes.push(`${tier.kind}: ${out.reason}`);
  }
  const t2 = performance.now();
  result.stats.solveMs = t2 - t1;
  if (solved === null) {
    if (meshTooSmall && meshBox !== null && tiers.length === 1) {
      // Nothing to search: a rigid move cannot shrink the tower. Say so, the same way on every pass.
      result.partial = true;
      result.meshOverhangAfterMm = meshOverhang;
      return finish(
        'fail-closed',
        `the tower footprint ${footW.toFixed(2)} x ${footH.toFixed(2)} mm is larger than the probed area ${(meshBox[2] - meshBox[0]).toFixed(2)} x ${(meshBox[3] - meshBox[1]).toFixed(2)} mm, so no move can bring it inside` +
          (pastEnvelope <= 0 ? '; it is inside the printer envelope and was left where it is' : '; the move into the safe core is switched off'),
      );
    }
    return finish('fail-closed', `no collision-free tower placement exists (${result.regionNotes.join('; ')})`);
  }
  const dx = solved.dx;
  const dy = solved.dy;
  if (dx === 0 && dy === 0) return finish('fail-closed', 'the solver found no move that would help');

  // ---- stitches
  const hop = new Uint8Array(s.rN);
  const stitchStatus = proveStitches(s, own, hop, dx, dy, towerR, fallbackR, ox0, oy0, ox1, oy1, Math.max(pad, clearance, DEFAULT_OWNERSHIP_PAD_MM) - pad);
  result.stats.stitches = scratch[4];
  result.stats.stitchExactChecks = scratch[5];
  result.stats.zHops = scratch[6];
  if (stitchStatus === STITCH_ARC) return finish('fail-closed', 'an arc travels between a part and the tower; it cannot be retargeted');
  if (stitchStatus === STITCH_AMBIGUOUS) {
    return finish('fail-closed', 'a move next to the tower lies outside the tower markers, so tower travel cannot be told apart from part travel');
  }
  if (stitchStatus === STITCH_RELATIVE) return finish('fail-closed', 'a relative-mode travel to the tower would cross a taller printed part');
  if (stitchStatus === STITCH_PRIME) {
    return finish('fail-closed', 'plastic is pushed out next to the tower at a spot that is not tower-owned (an un-retract or bead start before a tower line), so it would be left at the old tower spot');
  }
  if (stitchStatus === STITCH_NO_ROOM) return finish('fail-closed', 'no room above the print for a safe lift');

  // ---- emit
  const out = new Uint8Array(bytes.length + s.rN * 28 + scratch[6] * 128 + 64);
  emitFault = false;
  const length = emitShifted(bytes, s, own, hop, dx, dy, out);
  if (emitFault) return finish('fail-closed', 'a coordinate that cannot be written came up while writing the repaired file');
  const t3 = performance.now();
  result.stats.editedWords = scratch[7];
  result.stats.emitMs = t3 - t2;
  result.bytes = out.subarray(0, length);
  result.dxMm = dx;
  result.dyMm = dy;
  result.region = solved.kind;
  result.regionBox = solved.box;
  result.method = solved.method;
  result.clearanceMm = solved.gap;
  const after: Box = [before[0] + dx, before[1] + dy, before[2] + dx, before[3] + dy];
  result.towerBoxAfter = after;
  result.meshOverhangAfterMm = adaptive && meshBox !== null ? boxOverhang(after, meshBox) : 0;
  result.partial = result.meshOverhangAfterMm > 0;
  if (solved.kind === 'mesh') {
    result.caveats.push('the probed area is taken as the bounding box of the object outlines in the file; whether the printer probes every corner of that box is not measured');
    const travelAfter: Box = [travelBox[0] + dx, travelBox[1] + dy, travelBox[2] + dx, travelBox[3] + dy];
    const travelOver = meshBox !== null ? boxOverhang(travelAfter, meshBox) : 0;
    if (travelOver > 0) result.caveats.push(`tower travel without extrusion still reaches ${travelOver.toFixed(2)} mm outside the probed area`);
  }
  if (result.partial) {
    result.caveats.push(
      `the tower still reaches ${result.meshOverhangAfterMm.toFixed(2)} mm outside the probed area` +
        (meshTooSmall ? ': its footprint is larger than that area, so no move can cover it, and a second pass will say so' : ''),
    );
  }
  result.caveats.push('slicer comments and .gcode.3mf metadata that name the tower position (wipe_tower_x, wipe_tower_y, plate bounding boxes) still give the old position');
  return finish(
    'repaired',
    result.partial ? `partial repair: the tower is now inside the ${solved.kind} region, but it still reaches ${result.meshOverhangAfterMm.toFixed(2)} mm outside the probed area` : null,
  );
}

// ---------------------------------------------------------------- capability 2: line tools
interface TextEdit {
  start: number;
  end: number;
  text: string;
}
function applyEdits(bytes: Uint8Array, edits: TextEdit[]): Uint8Array {
  let extra = 0;
  for (const e of edits) extra += e.text.length - (e.end - e.start);
  const out = new Uint8Array(bytes.length + extra);
  let o = 0;
  let last = 0;
  for (const e of edits) {
    out.set(bytes.subarray(last, e.start), o);
    o += e.start - last;
    for (let q = 0; q < e.text.length; q += 1) out[o + q] = e.text.charCodeAt(q);
    o += e.text.length;
    last = e.end;
  }
  out.set(bytes.subarray(last), o);
  return out;
}
/** End of the command part of a line: before any comment, trailing blanks trimmed. */
function codeEndOf(b: Uint8Array, ls: number, le: number): number {
  let e = ls;
  while (e < le && b[e] !== 59) e += 1;
  while (e > ls && (b[e - 1] === 32 || b[e - 1] === 9 || b[e - 1] === 13)) e -= 1;
  return e;
}
/** Find a parameter letter in a command; returns [valueStart, valueEnd, value] or null. */
function wordOf(b: Uint8Array, from: number, to: number, letter: number): [number, number, number] | null {
  let j = from;
  while (j < to) {
    const c = b[j];
    if (c === 32 || c === 9) {
      j += 1;
      continue;
    }
    const v = numberAt(b, j + 1);
    const end = numEnd > j + 1 ? numEnd : j + 1;
    if ((c & 0xdf) === letter && v === v) return [j + 1, end, v];
    j = end;
  }
  return null;
}
function tempText(v: number): string {
  return coordText(v, 2);
}
/** Does the line's first word look like a line number ("N123 ...")? Such files are refused. */
function isLineNumbered(b: Uint8Array, j: number): boolean {
  return (b[j] | 32) === 110 && b[j + 1] >= 48 && b[j + 1] <= 57;
}
/** On a G/M/T command line: is a word letter split from its number by a blank ("S 100", "T 1")? Such files are refused. */
function hasSpacedWord(b: Uint8Array, j: number, e: number): boolean {
  const c0 = b[j] | 32;
  if ((c0 !== 103 && c0 !== 109 && c0 !== 116) || !(b[j + 1] >= 48 && b[j + 1] <= 57)) return false;
  for (let q = j + 1; q + 2 < e; q += 1) {
    const c = b[q];
    if (c === 59) return false;
    if (c !== 32 && c !== 9) continue;
    const l = b[q + 1] | 32;
    if (l < 97 || l > 122 || (b[q + 2] !== 32 && b[q + 2] !== 9)) continue;
    let r = q + 2;
    while (r < e && (b[r] === 32 || b[r] === 9)) r += 1;
    const d = b[r];
    if (r < e && ((d >= 48 && d <= 57) || d === 46 || d === 45 || d === 43)) return true;
  }
  return false;
}
const K_SET_HEATER = bytesOf('set_heater_temperature');
const K_HEATER_BED = bytesOf('heater_bed');
/** Match of an ASCII lower-case key, ignoring the case of letters only (so "_" stays "_"). */
function matchNoCaseAt(b: Uint8Array, at: number, key: Uint8Array): boolean {
  for (let k = 0; k < key.length; k += 1) {
    let c = b[at + k];
    if (c >= 65 && c <= 90) c += 32;
    if (c !== key[k]) return false;
  }
  return true;
}
/** Case-insensitive search for an ASCII lower-case key inside [from, to). */
function findNoCaseInLine(b: Uint8Array, from: number, to: number, key: Uint8Array): number {
  const last = to - key.length;
  for (let i = from; i <= last; i += 1) if (matchNoCaseAt(b, i, key)) return i;
  return -1;
}

export interface BedWindow {
  minC: number;
  maxC: number;
}
export interface BedClampResult {
  repaired: boolean;
  status: 'repaired' | 'not-needed' | 'fail-closed';
  reason: string | null;
  bytes: Uint8Array;
  windowC: [number, number] | null;
  changes: { line: number; command: string; fromC: number; toC: number }[];
}

/**
 * Clamp every non-zero M140/M190 bed target into the range that suits every
 * head's layer-1 polymer. An empty range fails closed. So does a bed target
 * this tool cannot rewrite: M140/M190 without a readable S value (for example
 * "M190 R65"), SET_HEATER_TEMPERATURE for the bed, or line-numbered G-code.
 */
export function clampBedWindow(bytes: Uint8Array, perHead: readonly (BedWindow | null)[]): BedClampResult {
  let lo = -Infinity;
  let hi = Infinity;
  let any = false;
  for (const w of perHead) {
    if (w === null) continue;
    any = true;
    if (w.minC > lo) lo = w.minC;
    if (w.maxC < hi) hi = w.maxC;
  }
  const fail = (reason: string): BedClampResult => ({ repaired: false, status: 'fail-closed', reason, bytes, windowC: null, changes: [] });
  if (!any) return fail('no bed windows were given');
  if (!(lo <= hi)) {
    return fail(
      `the layer-1 bed windows of these materials do not overlap (need at least ${lo} C and at most ${hi} C). No single bed temperature suits them; use "drawplate split" to print them as separate plates`,
    );
  }
  const edits: TextEdit[] = [];
  const changes: BedClampResult['changes'] = [];
  const n = bytes.length;
  let i = 0;
  let line = 0;
  while (i < n) {
    line += 1;
    let e = bytes.indexOf(10, i);
    if (e < 0) e = n;
    let j = i;
    while (bytes[j] === 32 || bytes[j] === 9) j += 1;
    if (isLineNumbered(bytes, j)) return fail(`line ${line} starts with a line number (N word); line-numbered G-code is not read`);
    if (hasSpacedWord(bytes, j, e)) return fail(`line ${line} has a blank between a word letter and its number; such G-code is not read`);
    if ((bytes[j] | 32) === 115 && matchNoCaseAt(bytes, j, K_SET_HEATER)) {
      if (findNoCaseInLine(bytes, j, codeEndOf(bytes, j, e), K_HEATER_BED) >= 0) {
        return fail(`the bed target on line ${line} is set with SET_HEATER_TEMPERATURE, which this tool does not rewrite (only M140/M190 with an S value)`);
      }
    } else if ((bytes[j] | 32) === 109 && bytes[j + 1] === 49 && (bytes[j + 2] === 52 || bytes[j + 2] === 57) && bytes[j + 3] === 48 && !(bytes[j + 4] >= 48 && bytes[j + 4] <= 57)) {
      const ce = codeEndOf(bytes, j, e);
      const w = wordOf(bytes, j + 4, ce, 83);
      if (w === null || wordOf(bytes, j + 4, ce, 82) !== null) {
        return fail(`the bed command on line ${line} has no plain S value (or uses R), so its target cannot be clamped`);
      }
      if (w[2] > 0) {
        const to = w[2] < lo ? lo : w[2] > hi ? hi : w[2];
        if (to !== w[2]) {
          edits.push({ start: w[0], end: w[1], text: tempText(to) });
          changes.push({ line, command: bytes[j + 2] === 52 ? 'M140' : 'M190', fromC: w[2], toC: to });
        }
      }
    }
    i = e + 1;
  }
  if (edits.length === 0) return { repaired: false, status: 'not-needed', reason: 'every bed target is already inside the window', bytes, windowC: [lo, hi], changes };
  return { repaired: true, status: 'repaired', reason: null, bytes: applyEdits(bytes, edits), windowC: [lo, hi], changes };
}

export interface Layer1Policy {
  /** Cap for layer-1 extruding moves, mm/s. */
  maxLayer1SpeedMmS?: number;
  /** RFID first-layer nozzle temperature per head; null leaves that head alone. */
  rfidFirstLayerC?: readonly (number | null)[];
  /** A target more than this far below the RFID value is a standby target and is left alone. Default 40. */
  standbyGapC?: number;
}
export interface Layer1PolicyResult {
  repaired: boolean;
  status: 'repaired' | 'not-needed' | 'fail-closed';
  reason: string | null;
  bytes: Uint8Array;
  speedCapMmMin: number | null;
  cappedMoves: number;
  feedRestores: number;
  raisedTargets: { line: number; head: number; fromC: number; toC: number }[];
  restoredTargets: { head: number; toC: number }[];
}

/**
 * Layer-1 policy. Speed: extruding moves (positive E with XY travel) on layer 1
 * never run above the cap; E words and travel feedrates are not changed (where a
 * cap is appended, the file's own feedrate is put back on the next non-printing
 * move). Heat: a layer-1 nozzle target below a head's RFID first-layer value is
 * raised to it, and the file's own target is put back at the layer-2 marker.
 */
export function applyLayer1Policy(bytes: Uint8Array, policy: Layer1Policy): Layer1PolicyResult {
  const base: Layer1PolicyResult = {
    repaired: false,
    status: 'fail-closed',
    reason: null,
    bytes,
    speedCapMmMin: null,
    cappedMoves: 0,
    feedRestores: 0,
    raisedTargets: [],
    restoredTargets: [],
  };
  const capS = policy.maxLayer1SpeedMmS;
  const rfid = policy.rfidFirstLayerC ?? [];
  const wantsHeat = rfid.some((v) => v !== null);
  if (capS === undefined && !wantsHeat) return { ...base, status: 'not-needed', reason: 'the policy asks for nothing' };
  if (capS !== undefined && !(capS > 0)) return { ...base, reason: 'maxLayer1SpeedMmS must be above zero' };
  const cap = capS === undefined ? Infinity : Math.round(capS * 60 * 1000) / 1000;
  const gap = policy.standbyGapC ?? 40;
  const edits: TextEdit[] = [];
  const n = bytes.length;
  let i = 0;
  let line = 0;
  let layer = 0;
  let absXYZ = true;
  let absE = true;
  let eLast = 0;
  let x = NaN;
  let y = NaN;
  let fileF = NaN; // feedrate the original file would have here
  let outF = NaN; // feedrate the edited file has here
  let tool = 0;
  const fileTarget: (number | null)[] = [];
  const outTarget: (number | null)[] = [];
  let done = false;
  while (i < n && !done) {
    line += 1;
    let e = bytes.indexOf(10, i);
    if (e < 0) e = n;
    let j = i;
    while (bytes[j] === 32 || bytes[j] === 9) j += 1;
    const c = bytes[j];
    if (isLineNumbered(bytes, j)) {
      return { ...base, cappedMoves: 0, feedRestores: 0, raisedTargets: [], restoredTargets: [], reason: `line ${line} starts with a line number (N word); line-numbered G-code is not read` };
    }
    if (hasSpacedWord(bytes, j, e)) {
      return { ...base, cappedMoves: 0, feedRestores: 0, raisedTargets: [], restoredTargets: [], reason: `line ${line} has a blank between a word letter and its number; such G-code is not read` };
    }
    if (c === 59) {
      let q = j + 1;
      while (bytes[q] === 32) q += 1;
      if (matchAt(bytes, q, K_LAYER_CHANGE) || matchAt(bytes, q, K_CHANGE_LAYER)) {
        layer += 1;
        if (layer === 2) {
          // Put the file's own state back, right after this marker.
          let text = '';
          for (let h = 0; h < outTarget.length; h += 1) {
            const want = fileTarget[h];
            if (want !== null && want !== undefined && outTarget[h] !== want) {
              text += `\nM104 S${tempText(want)} T${h}`;
              base.restoredTargets.push({ head: h, toC: want });
            }
          }
          if (fileF === fileF && outF !== fileF) {
            text += `\nG1 F${coordText(fileF, 3)}`;
            base.feedRestores += 1;
          }
          if (text !== '') {
            const at = codeEndOf(bytes, j, e) > j ? e : e;
            const cr = at > i && bytes[at - 1] === 13 ? at - 1 : at;
            // in a CR LF file every added line ends in CR LF too, and the marker keeps its own
            if (cr < at) text = text.replace(/\n/g, '\r\n');
            edits.push({ start: cr, end: cr, text });
          }
          done = true;
        }
      }
    } else if ((c | 32) === 103) {
      let q = j + 1;
      let code = 0;
      const qs = q;
      while (bytes[q] >= 48 && bytes[q] <= 57) {
        code = code * 10 + (bytes[q] - 48);
        q += 1;
      }
      if (q === qs || bytes[q] === 46) code = -1;
      const ce = codeEndOf(bytes, j, e);
      if (code >= 0 && code <= 3) {
        const wx = wordOf(bytes, q, ce, 88);
        const wy = wordOf(bytes, q, ce, 89);
        const we = wordOf(bytes, q, ce, 69);
        const wf = wordOf(bytes, q, ce, 70);
        const wi = code >= 2 ? wordOf(bytes, q, ce, 73) ?? wordOf(bytes, q, ce, 74) : null;
        const nx = wx === null ? x : absXYZ ? wx[2] : x + wx[2];
        const ny = wy === null ? y : absXYZ ? wy[2] : y + wy[2];
        let dE = 0;
        if (we !== null) {
          if (absE && absXYZ) {
            dE = we[2] - eLast;
            eLast = we[2];
          } else {
            dE = we[2];
            if (!absE) eLast += we[2]; // the printer keeps one E position in both modes
          }
        }
        const printing = dE > 0 && ((wx !== null || wy !== null) && (nx !== x || ny !== y) || wi !== null);
        if (wf !== null) {
          fileF = wf[2];
          outF = wf[2];
        }
        if (layer === 1 && cap !== Infinity) {
          if (printing) {
            if (outF === outF && outF > cap) {
              if (wf !== null) edits.push({ start: wf[0], end: wf[1], text: coordText(cap, 3) });
              else edits.push({ start: ce, end: ce, text: ` F${coordText(cap, 3)}` });
              outF = cap;
              base.cappedMoves += 1;
            }
          } else if (wf === null && fileF === fileF && outF !== fileF && (wx !== null || wy !== null || we !== null || wordOf(bytes, q, ce, 90) !== null)) {
            // a non-printing move must keep the file's own feedrate
            edits.push({ start: ce, end: ce, text: ` F${coordText(fileF, 3)}` });
            outF = fileF;
            base.feedRestores += 1;
          }
        }
        x = nx;
        y = ny;
      } else if (code === 90) absXYZ = true;
      else if (code === 91) absXYZ = false;
      else if (code === 92) {
        const we = wordOf(bytes, q, ce, 69);
        if (we !== null) eLast = we[2];
      } else if (code === 28) {
        x = NaN;
        y = NaN;
      }
    } else if ((c | 32) === 109) {
      let q = j + 1;
      let code = 0;
      while (bytes[q] >= 48 && bytes[q] <= 57) {
        code = code * 10 + (bytes[q] - 48);
        q += 1;
      }
      if (code === 82) absE = true;
      else if (code === 83) absE = false;
      else if (code === 104 || code === 109) {
        const ce = codeEndOf(bytes, j, e);
        const ws = wordOf(bytes, q, ce, 83);
        const wt = wordOf(bytes, q, ce, 84);
        const head = wt !== null ? wt[2] : tool;
        if (ws !== null && Number.isInteger(head) && head >= 0 && head < 16) {
          while (fileTarget.length <= head) {
            fileTarget.push(null);
            outTarget.push(null);
          }
          fileTarget[head] = ws[2];
          outTarget[head] = ws[2];
          const want = rfid[head] ?? null;
          if (want !== null && layer <= 1 && ws[2] > 0 && ws[2] < want && ws[2] >= want - gap) {
            edits.push({ start: ws[0], end: ws[1], text: tempText(want) });
            outTarget[head] = want;
            base.raisedTargets.push({ line, head, fromC: ws[2], toC: want });
          }
        }
      }
    } else if ((c | 32) === 116 && bytes[j + 1] >= 48 && bytes[j + 1] <= 57) {
      const v = numberAt(bytes, j + 1);
      if (v === v && numEnd >= codeEndOf(bytes, j, e)) tool = v;
    }
    i = e + 1;
  }
  if (layer < 2 && (base.raisedTargets.length > 0 || base.cappedMoves > 0)) {
    return { ...base, cappedMoves: 0, feedRestores: 0, raisedTargets: [], restoredTargets: [], reason: 'the file has no second layer marker, so layer 1 cannot be bounded' };
  }
  if (layer < 1) return { ...base, reason: 'the file has no layer markers' };
  if (edits.length === 0) return { ...base, status: 'not-needed', reason: 'layer 1 already meets the policy', speedCapMmMin: cap === Infinity ? null : cap };
  edits.sort((a, b2) => a.start - b2.start || a.end - b2.end);
  return { ...base, repaired: true, status: 'repaired', bytes: applyEdits(bytes, edits), speedCapMmMin: cap === Infinity ? null : cap };
}
