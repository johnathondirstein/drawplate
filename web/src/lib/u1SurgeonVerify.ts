// u1SurgeonVerify.ts - independent invariant verifier for a relocated prime tower.
//
// This file is a second, from-scratch reader of G-code. It shares no parsing
// code with u1Surgeon.ts (it does not import it): it decodes the bytes to text
// and reads words with a tokenising pattern, where the surgeon scans bytes.
// It re-reads the original and the repaired file and proves:
//   I1  every non-tower extruding segment is unchanged (ends, height, E), same order and count
//   I2  M82/M83, G90/G91, G92 E events and per-head E totals are unchanged; no E jump anywhere
//   I3  tower-to-part clearance, zero overhang of the claimed region, and no
//       retargeted travel passing through an island taller than the travel
//   I4  the engine before and after (engine is injected): the verdict must not get
//       worse, no violation or advisory count may rise (a code that moves from
//       advisory to violation is a rise), and the envelope codes must be gone
//   I5  every tower segment is the original translated by one constant (dx, dy);
//       the repaired file has no NUL byte, no new malformed motion word and no
//       tower extrusion from an unknown position
// A line number ("N12 G1 ...", optional "*checksum") is read through, so a
// repair that skipped such lines is seen as a tower that did not move rigidly.
// Zero dependencies.

export interface EngineView {
  verdict: string;
  violationCodes: string[];
  advisoryCodes: string[];
  /** How many findings of each code. I4 fails when either map is missing. */
  violationCountsByCode: Record<string, number>;
  advisoryCountsByCode: Record<string, number>;
}
export interface VerifyClaim {
  region: 'mesh' | 'core' | 'wide';
  clearanceMm?: number;
}
export interface Check {
  ok: boolean;
  detail: string;
}
export interface InvariantReport {
  ok: boolean;
  I1: Check;
  I2: Check;
  I3: Check;
  I4: Check;
  I5: Check;
  measured: {
    dxMm: number;
    dyMm: number;
    partSegments: number;
    towerSegments: number;
    eMoves: number;
    perHeadE: number[];
    perHeadEMaxDiff: number;
    clearanceMm: number;
    regionBox: [number, number, number, number] | null;
    regionOverhangMm: number;
    towerBoxAfter: [number, number, number, number] | null;
    stitches: number;
    rigidTowerTravels: number;
    stitchCrossings: number;
    insertedLines: number;
  };
  engine: {
    ran: boolean;
    before: EngineView | null;
    after: EngineView | null;
    removedCodes: string[];
    addedCodes: string[];
    /** Codes whose violation or advisory count went up, e.g. "FLOW_AT_LIMIT violations 0 -> 1". */
    raisedCounts: string[];
    verdictWorse: boolean;
  };
}

const CORE: [number, number, number, number] = [22, 24, 248, 248];
const WIDE: [number, number, number, number] = [2, 2, 268, 268];

const KIND_TRAVEL = 0;
const KIND_PART = 1;
const KIND_TOWER = 2;

interface Model {
  lines: number;
  kind: number[];
  ax: number[];
  ay: number[];
  az: number[];
  bx: number[];
  by: number[];
  bz: number[];
  de: number[];
  rad: number[];
  ln: number[];
  eSeq: number[];
  eAbs: number[];
  modal: string[];
  headE: number[];
  finalState: string;
  polyBox: [number, number, number, number] | null;
  adaptive: boolean;
  nozzle: number;
  /** Motion lines with text that is not a letter-number word. */
  malformed: number;
  firstMalformedLine: number;
  /** Tower-labelled extruding moves whose start or end is not a known position. */
  unknownTower: number;
  /** Largest |X| or |Y| target seen. */
  maxAbsXY: number;
}

const COORD_LIMIT = 1000;
const LINE_NUMBER = /^[Nn]\d+\s*/;
const CHECKSUM = /\*\d+\s*$/;

const WORD = /([A-Za-z])\s*([-+]?(?:\d+\.?\d*|\.\d+))/g;

function readModel(bytes: Uint8Array): Model {
  const text = new TextDecoder('utf-8').decode(bytes);
  const m: Model = {
    lines: 0,
    kind: [],
    ax: [],
    ay: [],
    az: [],
    bx: [],
    by: [],
    bz: [],
    de: [],
    rad: [],
    ln: [],
    eSeq: [],
    eAbs: [],
    modal: [],
    headE: [0, 0, 0, 0],
    finalState: '',
    polyBox: null,
    adaptive: false,
    nozzle: 0,
    malformed: 0,
    firstMalformedLine: 0,
    unknownTower: 0,
    maxAbsXY: 0,
  };
  let x = Number.NaN;
  let y = Number.NaN;
  let z = 0;
  let absolute = true;
  let absoluteE = true;
  let ePrev = 0;
  let head = 0;
  let width = 0;
  let towerLabel = false;
  let towerBlock = false;
  let meshCalls = 0;
  let meshExplicit = 0;
  let pos = 0;
  const push = (kind: number, x0: number, y0: number, z0: number, x1: number, y1: number, z1: number, e: number): void => {
    m.kind.push(kind);
    m.ax.push(x0);
    m.ay.push(y0);
    m.az.push(z0);
    m.bx.push(x1);
    m.by.push(y1);
    m.bz.push(z1);
    m.de.push(e);
    m.rad.push(width / 2);
    m.ln.push(m.lines);
  };
  while (pos < text.length) {
    let end = text.indexOf('\n', pos);
    if (end < 0) end = text.length;
    let raw = text.slice(pos, end).trim();
    pos = end + 1;
    m.lines += 1;
    if (raw.length === 0) continue;
    if ((raw[0] === 'N' || raw[0] === 'n') && LINE_NUMBER.test(raw)) {
      raw = raw.replace(LINE_NUMBER, '');
      if (raw.length === 0) continue;
    }
    const first = raw[0];
    if (first === ';') {
      const body = raw.slice(1).trim();
      const upper = body.toUpperCase();
      if (upper.startsWith('TYPE:') || upper.startsWith('FEATURE:')) {
        const role = upper.slice(upper.indexOf(':') + 1).split(';')[0].trim();
        towerLabel = role === 'PRIME TOWER' || role === 'WIPE TOWER';
      } else if (upper.startsWith('WIDTH:')) {
        const w = Number(body.slice(6));
        if (Number.isFinite(w) && w > 0) width = w;
      } else if (upper.startsWith('LAYER_CHANGE') || upper.startsWith('CHANGE_LAYER')) {
        towerLabel = false;
      } else if (upper.startsWith('WIPE_TOWER_') || upper.startsWith('PRIME_TOWER_')) {
        const word = upper.split(/[\s=:]/)[0];
        const follower = upper.charAt(word.length);
        if (follower !== '=' && follower !== ':') {
          if (word.endsWith('_TOWER_START')) towerBlock = true;
          else if (word.endsWith('_TOWER_END')) towerBlock = false;
        }
      } else if (body.startsWith('nozzle_diameter')) {
        const eq = body.indexOf('=');
        if (eq > 0) {
          for (const part of body.slice(eq + 1).split(',')) {
            const v = Number(part);
            if (Number.isFinite(v) && v > m.nozzle && v < 5) m.nozzle = v;
          }
        }
      }
      continue;
    }
    const cut = raw.indexOf(';');
    const code = (cut < 0 ? raw : raw.slice(0, cut)).replace(CHECKSUM, '');
    const letter = first.toUpperCase();
    if (letter === 'G') {
      let cmd = -1;
      let hasDot = false;
      const got: Record<string, number> = {};
      WORD.lastIndex = 0;
      let hit = WORD.exec(code);
      let firstWord = true;
      let wordsEnd = 0;
      let clean = true;
      while (hit !== null) {
        if (hit.index > wordsEnd && code.slice(wordsEnd, hit.index).trim() !== '') clean = false;
        wordsEnd = hit.index + hit[0].length;
        if (firstWord) {
          cmd = Number(hit[2]);
          hasDot = hit[2].includes('.');
          firstWord = false;
        } else got[hit[1].toUpperCase()] = Number(hit[2]);
        hit = WORD.exec(code);
      }
      if (wordsEnd < code.length && code.slice(wordsEnd).trim() !== '') clean = false;
      if (hasDot) continue;
      if (cmd >= 0 && cmd <= 3) {
        if (!clean) {
          m.malformed += 1;
          if (m.firstMalformedLine === 0) m.firstMalformedLine = m.lines;
        }
        let nx = x;
        let ny = y;
        let nz = z;
        if (absolute) {
          if ('X' in got) nx = got.X;
          if ('Y' in got) ny = got.Y;
          if ('Z' in got) nz = got.Z;
        } else {
          if ('X' in got) nx = x + got.X;
          if ('Y' in got) ny = y + got.Y;
          if ('Z' in got) nz = z + got.Z;
        }
        let e = 0;
        if ('E' in got) {
          if (absoluteE && absolute) {
            e = got.E - ePrev;
            ePrev = got.E;
            m.eAbs.push(got.E);
          } else e = got.E;
          m.eSeq.push(e);
          if (head >= 0 && head < 4) m.headE[head] += e;
        }
        const named = 'X' in got || 'Y' in got;
        const isArc = cmd >= 2 && ('I' in got || 'J' in got);
        const tower = towerLabel || towerBlock;
        if (Math.abs(nx) > m.maxAbsXY) m.maxAbsXY = Math.abs(nx);
        if (Math.abs(ny) > m.maxAbsXY) m.maxAbsXY = Math.abs(ny);
        if (tower && e > 0 && (named || isArc) && !(Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(nx) && Number.isFinite(ny))) m.unknownTower += 1;
        if (isArc && e > 0 && Number.isFinite(x) && Number.isFinite(y)) {
          // Chords from the centre offsets; the count depends only on radius and sweep.
          const oi = got.I ?? 0;
          const oj = got.J ?? 0;
          const cx = x + oi;
          const cy = y + oj;
          const radius = Math.hypot(oi, oj);
          const start = Math.atan2(-oj, -oi);
          let sweep = Math.atan2(ny - cy, nx - cx) - start;
          sweep = Math.round(sweep * 1e9) / 1e9;
          if (cmd === 2) {
            if (sweep >= 0) sweep -= 2 * Math.PI;
          } else if (sweep <= 0) sweep += 2 * Math.PI;
          const pieces = Math.max(1, Math.ceil((Math.abs(sweep) * radius) / 0.2));
          let qx = x;
          let qy = y;
          for (let k = 1; k <= pieces; k += 1) {
            const a = start + (sweep * k) / pieces;
            const wx = k === pieces ? nx : cx + radius * Math.cos(a);
            const wy = k === pieces ? ny : cy + radius * Math.sin(a);
            push(tower ? KIND_TOWER : KIND_PART, qx, qy, nz, wx, wy, nz, e / pieces);
            qx = wx;
            qy = wy;
          }
        } else if (named && (nx !== x || ny !== y)) {
          if (e > 0 && Number.isFinite(x) && Number.isFinite(y)) push(tower ? KIND_TOWER : KIND_PART, x, y, nz, nx, ny, nz, e);
          else push(KIND_TRAVEL, x, y, z, nx, ny, nz, e);
        }
        x = nx;
        y = ny;
        z = nz;
      } else if (cmd === 90) {
        absolute = true;
        m.modal.push('G90');
      } else if (cmd === 91) {
        absolute = false;
        m.modal.push('G91');
      } else if (cmd === 92) {
        if ('E' in got) {
          ePrev = got.E;
          m.modal.push(`G92 E${got.E}`);
        }
        if ('X' in got || 'Y' in got || 'Z' in got) m.modal.push('G92 XYZ');
      } else if (cmd === 28) {
        x = Number.NaN;
        y = Number.NaN;
        m.modal.push('G28');
      }
      continue;
    }
    if (letter === 'M') {
      const num = /^[Mm](\d+)(?!\d)/.exec(code);
      if (num !== null) {
        if (num[1] === '82') {
          absoluteE = true;
          m.modal.push('M82');
        } else if (num[1] === '83') {
          absoluteE = false;
          m.modal.push('M83');
        }
      }
      continue;
    }
    if (letter === 'T') {
      const t = /^[Tt](\d+)\s*$/.exec(code);
      if (t !== null) head = Number(t[1]);
      continue;
    }
    if (code.startsWith('BED_MESH_CALIBRATE')) {
      meshCalls += 1;
      if (code.includes('MESH_MIN') || code.includes('MESH_MAX')) meshExplicit += 1;
      continue;
    }
    if (code.startsWith('EXCLUDE_OBJECT_DEFINE')) {
      const at = code.indexOf('POLYGON=');
      if (at >= 0) {
        const stop = code.indexOf(']]', at);
        const span = code.slice(at + 8, stop < 0 ? code.length : stop);
        const nums = span.match(/[-+]?(?:\d+\.?\d*|\.\d+)/g) ?? [];
        for (let k = 0; k + 1 < nums.length; k += 2) {
          const px = Number(nums[k]);
          const py = Number(nums[k + 1]);
          if (m.polyBox === null) m.polyBox = [px, py, px, py];
          else {
            m.polyBox[0] = Math.min(m.polyBox[0], px);
            m.polyBox[1] = Math.min(m.polyBox[1], py);
            m.polyBox[2] = Math.max(m.polyBox[2], px);
            m.polyBox[3] = Math.max(m.polyBox[3], py);
          }
        }
      }
    }
  }
  m.adaptive = meshCalls > 0 && meshExplicit === 0 && m.polyBox !== null;
  m.finalState = `${absolute ? 'G90' : 'G91'} ${absoluteE ? 'M82' : 'M83'} E${ePrev}`;
  return m;
}

function distPointSeg(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const vx = bx - ax;
  const vy = by - ay;
  const len2 = vx * vx + vy * vy;
  let t = len2 === 0 ? 0 : ((px - ax) * vx + (py - ay) * vy) / len2;
  t = Math.min(1, Math.max(0, t));
  return Math.hypot(px - (ax + t * vx), py - (ay + t * vy));
}
function side(ax: number, ay: number, bx: number, by: number, px: number, py: number): number {
  return Math.sign((bx - ax) * (py - ay) - (by - ay) * (px - ax));
}
function distSegSeg(a: number[], b: number[]): number {
  const s1 = side(a[0], a[1], a[2], a[3], b[0], b[1]);
  const s2 = side(a[0], a[1], a[2], a[3], b[2], b[3]);
  const s3 = side(b[0], b[1], b[2], b[3], a[0], a[1]);
  const s4 = side(b[0], b[1], b[2], b[3], a[2], a[3]);
  if (s1 * s2 < 0 && s3 * s4 < 0) return 0;
  return Math.min(
    distPointSeg(a[0], a[1], b[0], b[1], b[2], b[3]),
    distPointSeg(a[2], a[3], b[0], b[1], b[2], b[3]),
    distPointSeg(b[0], b[1], a[0], a[1], a[2], a[3]),
    distPointSeg(b[2], b[3], a[0], a[1], a[2], a[3]),
  );
}

/** Minimum bead-edge distance between tower and part deposits of one model. */
function measureClearance(m: Model, fallbackR: number): number {
  const BUCKET = 6;
  const buckets = new Map<number, number[]>();
  let partCount = 0;
  let maxPartR = fallbackR;
  let pMinX = Infinity;
  let pMinY = Infinity;
  let pMaxX = -Infinity;
  let pMaxY = -Infinity;
  for (let k = 0; k < m.kind.length; k += 1) {
    if (m.kind[k] !== KIND_PART) continue;
    partCount += 1;
    if (m.rad[k] > maxPartR) maxPartR = m.rad[k];
    const x0 = Math.min(m.ax[k], m.bx[k]);
    const x1 = Math.max(m.ax[k], m.bx[k]);
    const y0 = Math.min(m.ay[k], m.by[k]);
    const y1 = Math.max(m.ay[k], m.by[k]);
    pMinX = Math.min(pMinX, x0);
    pMinY = Math.min(pMinY, y0);
    pMaxX = Math.max(pMaxX, x1);
    pMaxY = Math.max(pMaxY, y1);
    for (let gy = Math.floor(y0 / BUCKET); gy <= Math.floor(y1 / BUCKET); gy += 1) {
      for (let gx = Math.floor(x0 / BUCKET); gx <= Math.floor(x1 / BUCKET); gx += 1) {
        const key = gy * 4096 + gx;
        const list = buckets.get(key);
        if (list === undefined) buckets.set(key, [k]);
        else list.push(k);
      }
    }
  }
  if (partCount === 0) return Infinity;
  const bucketList = [...buckets.entries()].map(([key, list]) => ({ gx: key % 4096, gy: Math.floor(key / 4096), list }));
  // Unique tower paths: layers repeat.
  const seen = new Set<string>();
  let best = Infinity;
  for (let k = 0; k < m.kind.length; k += 1) {
    if (m.kind[k] !== KIND_TOWER) continue;
    const rT = m.rad[k] > 0 ? m.rad[k] : fallbackR;
    const key = `${m.ax[k]},${m.ay[k]},${m.bx[k]},${m.by[k]},${rT}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const t = [m.ax[k], m.ay[k], m.bx[k], m.by[k]];
    const tx0 = Math.min(t[0], t[2]);
    const tx1 = Math.max(t[0], t[2]);
    const ty0 = Math.min(t[1], t[3]);
    const ty1 = Math.max(t[1], t[3]);
    // quick reject against the whole part box
    const wholeX = Math.max(pMinX - tx1, tx0 - pMaxX, 0);
    const wholeY = Math.max(pMinY - ty1, ty0 - pMaxY, 0);
    if (Math.hypot(wholeX, wholeY) - rT - maxPartR >= best) continue;
    for (const bucket of bucketList) {
      const bx0 = bucket.gx * BUCKET;
      const by0 = bucket.gy * BUCKET;
      const gapX = Math.max(bx0 - tx1, tx0 - (bx0 + BUCKET), 0);
      const gapY = Math.max(by0 - ty1, ty0 - (by0 + BUCKET), 0);
      if (Math.hypot(gapX, gapY) - rT - maxPartR >= best) continue;
      for (const p of bucket.list) {
        const rP = m.rad[p] > 0 ? m.rad[p] : fallbackR;
        const d = distSegSeg(t, [m.ax[p], m.ay[p], m.bx[p], m.by[p]]) - rT - rP;
        if (d < best) best = d;
      }
    }
  }
  return best;
}

/** Two known numbers within tol. An unknown (NaN) value is never "near" anything. */
const near = (a: number, b: number, tol: number): boolean => Math.abs(a - b) <= tol;
/** The same value, or unknown in both files (a travel that starts right after homing). Used only for travel that did not change. */
const sameOrBothUnknown = (a: number, b: number, tol: number): boolean => Math.abs(a - b) <= tol || (Number.isNaN(a) && Number.isNaN(b));

export function verifyRelocation(
  original: Uint8Array,
  repaired: Uint8Array,
  claim: VerifyClaim,
  engine?: (bytes: Uint8Array) => EngineView,
): InvariantReport {
  const A = readModel(original);
  const B = readModel(repaired);
  const TOL = 1e-9;
  const need = claim.clearanceMm ?? 6.0;
  const nozzle = B.nozzle > 0 ? B.nozzle : 0.6;
  const fallbackR = nozzle / 2;

  const idxOf = (m: Model, kind: number): number[] => {
    const out: number[] = [];
    for (let k = 0; k < m.kind.length; k += 1) if (m.kind[k] === kind) out.push(k);
    return out;
  };

  // ---- I1: non-tower extruding segments
  const pa = idxOf(A, KIND_PART);
  const pb = idxOf(B, KIND_PART);
  let i1: Check = { ok: true, detail: `${pa.length} non-tower extruding segments identical within ${TOL} mm` };
  if (pa.length !== pb.length) i1 = { ok: false, detail: `segment count changed: ${pa.length} -> ${pb.length}` };
  else {
    for (let q = 0; q < pa.length; q += 1) {
      const a = pa[q];
      const b = pb[q];
      if (
        !near(A.ax[a], B.ax[b], TOL) ||
        !near(A.ay[a], B.ay[b], TOL) ||
        !near(A.az[a], B.az[b], TOL) ||
        !near(A.bx[a], B.bx[b], TOL) ||
        !near(A.by[a], B.by[b], TOL) ||
        !near(A.bz[a], B.bz[b], TOL) ||
        !near(A.de[a], B.de[b], TOL)
      ) {
        i1 = { ok: false, detail: `non-tower segment ${q} differs (original line ${A.ln[a]}, repaired line ${B.ln[b]})` };
        break;
      }
    }
  }

  // ---- I5: tower rigid translation
  const ta = idxOf(A, KIND_TOWER);
  const tb = idxOf(B, KIND_TOWER);
  let dx = Number.NaN;
  let dy = Number.NaN;
  let i5: Check;
  if (ta.length === 0 || ta.length !== tb.length) i5 = { ok: false, detail: `tower segment count: ${ta.length} -> ${tb.length}` };
  else {
    dx = B.ax[tb[0]] - A.ax[ta[0]];
    dy = B.ay[tb[0]] - A.ay[ta[0]];
    i5 = { ok: true, detail: `${ta.length} tower segments translated by (${dx.toFixed(3)}, ${dy.toFixed(3)}) within ${TOL} mm, same E` };
    for (let q = 0; q < ta.length; q += 1) {
      const a = ta[q];
      const b = tb[q];
      if (
        !near(A.ax[a] + dx, B.ax[b], TOL) ||
        !near(A.ay[a] + dy, B.ay[b], TOL) ||
        !near(A.bx[a] + dx, B.bx[b], TOL) ||
        !near(A.by[a] + dy, B.by[b], TOL) ||
        !near(A.bz[a], B.bz[b], TOL) ||
        !near(A.de[a], B.de[b], TOL)
      ) {
        i5 = { ok: false, detail: `tower segment ${q} is not the original translated by (${dx}, ${dy}) (original line ${A.ln[a]}, repaired line ${B.ln[b]})` };
        break;
      }
    }
  }
  if (i5.ok) {
    const nulAdded = repaired.includes(0) && !original.includes(0);
    if (nulAdded) i5 = { ok: false, detail: 'the repaired file contains a NUL byte' };
    else if (B.malformed > A.malformed) i5 = { ok: false, detail: `the repaired file has ${B.malformed - A.malformed} more motion line(s) with a malformed word (first at line ${B.firstMalformedLine})` };
    else if (B.unknownTower > 0) i5 = { ok: false, detail: `${B.unknownTower} tower extrusion(s) start or end at an unknown position` };
  }

  // ---- I2: modal state and E
  let i2: Check = { ok: true, detail: '' };
  let headDiff = 0;
  for (let h = 0; h < 4; h += 1) headDiff = Math.max(headDiff, Math.abs(A.headE[h] - B.headE[h]));
  if (A.modal.length !== B.modal.length || A.modal.some((v, k) => v !== B.modal[k])) i2 = { ok: false, detail: 'modal command sequence changed' };
  else if (A.finalState !== B.finalState) i2 = { ok: false, detail: `final modal state changed: ${A.finalState} -> ${B.finalState}` };
  else if (A.eSeq.length !== B.eSeq.length) i2 = { ok: false, detail: `E move count changed: ${A.eSeq.length} -> ${B.eSeq.length}` };
  else if (A.eAbs.length !== B.eAbs.length) i2 = { ok: false, detail: 'absolute E word count changed' };
  else if (headDiff > 1e-6) i2 = { ok: false, detail: `per-head E total differs by ${headDiff}` };
  else {
    for (let k = 0; k < A.eSeq.length; k += 1) {
      if (Math.abs(A.eSeq[k] - B.eSeq[k]) > TOL) {
        i2 = { ok: false, detail: `E step ${k} differs: ${A.eSeq[k]} -> ${B.eSeq[k]}` };
        break;
      }
    }
    for (let k = 0; i2.ok && k < A.eAbs.length; k += 1) {
      if (Math.abs(A.eAbs[k] - B.eAbs[k]) > TOL) i2 = { ok: false, detail: `absolute E word ${k} differs` };
    }
    if (i2.ok) {
      i2.detail = `${A.modal.length} modal commands in the same order, ${A.eSeq.length} E steps identical (${A.eAbs.length} absolute E words), per-head totals within ${headDiff.toExponential(1)} mm`;
    }
  }

  // ---- I3: clearance, region, stitches
  const absurd = !(B.maxAbsXY <= COORD_LIMIT);
  const clearance = absurd ? Number.NaN : measureClearance(B, fallbackR);
  let regionBox: [number, number, number, number] | null = null;
  if (claim.region === 'core') regionBox = CORE;
  else if (claim.region === 'wide') regionBox = WIDE;
  else if (B.adaptive && B.polyBox !== null) regionBox = B.polyBox;
  let towerBox: [number, number, number, number] | null = null;
  const floorR = nozzle / 2 + 0.25;
  for (const k of tb) {
    const r = Math.max(B.rad[k], floorR);
    const x0 = Math.min(B.ax[k], B.bx[k]) - r;
    const y0 = Math.min(B.ay[k], B.by[k]) - r;
    const x1 = Math.max(B.ax[k], B.bx[k]) + r;
    const y1 = Math.max(B.ay[k], B.by[k]) + r;
    if (towerBox === null) towerBox = [x0, y0, x1, y1];
    else {
      towerBox[0] = Math.min(towerBox[0], x0);
      towerBox[1] = Math.min(towerBox[1], y0);
      towerBox[2] = Math.max(towerBox[2], x1);
      towerBox[3] = Math.max(towerBox[3], y1);
    }
  }
  let overhang = Number.NaN;
  if (regionBox !== null && towerBox !== null) {
    overhang = Math.max(regionBox[0] - towerBox[0], regionBox[1] - towerBox[1], towerBox[2] - regionBox[2], towerBox[3] - regionBox[3], 0);
  }

  // travel pairing: untouched, rigid tower travel, or a stitch (exactly one end moved)
  let stitches = 0;
  let rigid = 0;
  let crossings = 0;
  let travelFault = '';
  const CELL = 0.5;
  const GN = 600;
  const height = new Float32Array(GN * GN);
  const stamp = (k: number): void => {
    const r = B.rad[k] > 0 ? B.rad[k] : fallbackR;
    const len = Math.hypot(B.bx[k] - B.ax[k], B.by[k] - B.ay[k]);
    const steps = Math.max(1, Math.ceil(len / 0.25));
    const top = B.bz[k];
    for (let q = 0; q <= steps; q += 1) {
      const px = B.ax[k] + ((B.bx[k] - B.ax[k]) * q) / steps;
      const py = B.ay[k] + ((B.by[k] - B.ay[k]) * q) / steps;
      const gx0 = Math.max(0, Math.floor((px - r) / CELL));
      const gx1 = Math.min(GN - 1, Math.floor((px + r) / CELL));
      const gy0 = Math.max(0, Math.floor((py - r) / CELL));
      const gy1 = Math.min(GN - 1, Math.floor((py + r) / CELL));
      for (let gy = gy0; gy <= gy1; gy += 1) {
        for (let gx = gx0; gx <= gx1; gx += 1) if (height[gy * GN + gx] < top) height[gy * GN + gx] = top;
      }
    }
  };
  const sweepHits = (k: number): boolean => {
    const len = Math.hypot(B.bx[k] - B.ax[k], B.by[k] - B.ay[k]);
    const steps = Math.max(1, Math.ceil(len / 0.1));
    for (let q = 0; q <= steps; q += 1) {
      const f = q / steps;
      const px = B.ax[k] + (B.bx[k] - B.ax[k]) * f;
      const py = B.ay[k] + (B.by[k] - B.ay[k]) * f;
      const pz = B.az[k] + (B.bz[k] - B.az[k]) * f;
      const gx = Math.floor(px / CELL);
      const gy = Math.floor(py / CELL);
      if (gx < 0 || gy < 0 || gx >= GN || gy >= GN) return true;
      if (height[gy * GN + gx] > pz + 0.05) return true;
    }
    return false;
  };
  if (absurd) travelFault = `a coordinate beyond ${COORD_LIMIT} mm`;
  else if (A.kind.length !== B.kind.length) travelFault = `XY move count changed: ${A.kind.length} -> ${B.kind.length}`;
  else if (Number.isFinite(dx) && Number.isFinite(dy)) {
    for (let k = 0; k < B.kind.length && travelFault === ''; k += 1) {
      if (A.kind[k] !== B.kind[k]) {
        travelFault = `move ${k} changed kind`;
        break;
      }
      if (B.kind[k] !== KIND_TRAVEL) {
        stamp(k);
        continue;
      }
      const startSame = sameOrBothUnknown(A.ax[k], B.ax[k], TOL) && sameOrBothUnknown(A.ay[k], B.ay[k], TOL);
      const endSame = sameOrBothUnknown(A.bx[k], B.bx[k], TOL) && sameOrBothUnknown(A.by[k], B.by[k], TOL);
      const known = Number.isFinite(B.ax[k]) && Number.isFinite(B.ay[k]) && Number.isFinite(B.bx[k]) && Number.isFinite(B.by[k]);
      const startMoved = near(A.ax[k] + dx, B.ax[k], TOL) && near(A.ay[k] + dy, B.ay[k], TOL);
      const endMoved = near(A.bx[k] + dx, B.bx[k], TOL) && near(A.by[k] + dy, B.by[k], TOL);
      if (!near(A.de[k], B.de[k], TOL)) travelFault = `travel ${k} changed its E`;
      else if (startSame && endSame) continue;
      else if (!known) travelFault = `travel ${k} was changed although its start or end is an unknown position`;
      else if (startMoved && endMoved) rigid += 1;
      else if ((startSame && endMoved) || (startMoved && endSame)) {
        stitches += 1;
        if (sweepHits(k)) crossings += 1;
      } else travelFault = `travel ${k} was changed in a way that is neither untouched, rigid nor a stitch`;
    }
  } else travelFault = 'no tower shift could be measured';
  const insertedLines = B.lines - A.lines;

  const i3Problems: string[] = [];
  if (!(clearance >= need)) i3Problems.push(`clearance ${clearance.toFixed(3)} mm is under ${need} mm`);
  if (regionBox === null) i3Problems.push(`the claimed region "${claim.region}" cannot be derived from the file`);
  else if (!(overhang <= 0)) i3Problems.push(`tower overhangs the ${claim.region} region by ${overhang} mm`);
  if (travelFault !== '') i3Problems.push(travelFault);
  if (crossings > 0) i3Problems.push(`${crossings} retargeted travel(s) pass through a taller island`);
  const i3: Check = {
    ok: i3Problems.length === 0,
    detail:
      i3Problems.length === 0
        ? `clearance ${clearance.toFixed(3)} mm >= ${need}, overhang of the ${claim.region} region 0.0 mm, ${stitches} retargeted travels with 0 crossings`
        : i3Problems.join('; '),
  };

  // ---- I4: engine
  let i4: Check = { ok: false, detail: 'no engine was supplied, so I4 was not checked' };
  let before: EngineView | null = null;
  let after: EngineView | null = null;
  let removed: string[] = [];
  let added: string[] = [];
  const raised: string[] = [];
  let verdictWorse = false;
  if (engine !== undefined) {
    before = engine(original);
    after = engine(repaired);
    const isMap = (v: unknown): v is Record<string, number> => typeof v === 'object' && v !== null;
    const maps = [before.violationCountsByCode, before.advisoryCountsByCode, after.violationCountsByCode, after.advisoryCountsByCode];
    if (!maps.every(isMap)) {
      i4 = { ok: false, detail: 'the engine view carries no per-code counts, so a count increase could not be ruled out' };
    } else {
      const names = (view: EngineView): string[] => [...new Set([...view.violationCodes, ...view.advisoryCodes, ...Object.keys(view.violationCountsByCode), ...Object.keys(view.advisoryCountsByCode)])];
      const codesBefore = new Set(names(before));
      const codesAfter = new Set(names(after));
      removed = [...codesBefore].filter((c) => !codesAfter.has(c)).sort();
      added = [...codesAfter].filter((c) => !codesBefore.has(c)).sort();
      for (const code of [...codesAfter].sort()) {
        const v0 = before.violationCountsByCode[code] ?? 0;
        const v1 = after.violationCountsByCode[code] ?? 0;
        const a0 = before.advisoryCountsByCode[code] ?? 0;
        const a1 = after.advisoryCountsByCode[code] ?? 0;
        if (!(v1 <= v0)) raised.push(`${code} violations ${v0} -> ${v1}`);
        if (!(a1 <= a0)) raised.push(`${code} advisories ${a0} -> ${a1}`);
      }
      // The engine has two verdicts, PASS and FAIL. Anything that is not PASS after a PASS is worse.
      verdictWorse = before.verdict === 'PASS' && after.verdict !== 'PASS';
      const stillBad = ['OUT_OF_ENVELOPE', 'PRIME_TOWER_PAST_EDGE'].filter((c) => codesAfter.has(c));
      const ok = stillBad.length === 0 && added.length === 0 && raised.length === 0 && !verdictWorse;
      i4 = {
        ok,
        detail: ok
          ? `engine verdict ${before.verdict} -> ${after.verdict}; removed [${removed.join(', ')}]; nothing new, no count went up; still present [${[...codesAfter].sort().join(', ')}]`
          : `engine verdict ${before.verdict} -> ${after.verdict}${verdictWorse ? ' (worse)' : ''}; still present: [${stillBad.join(', ')}]; new: [${added.join(', ')}]; counts up: [${raised.join('; ')}]`,
      };
    }
  }

  return {
    ok: i1.ok && i2.ok && i3.ok && i4.ok && i5.ok,
    I1: i1,
    I2: i2,
    I3: i3,
    I4: i4,
    I5: i5,
    measured: {
      dxMm: dx,
      dyMm: dy,
      partSegments: pa.length,
      towerSegments: ta.length,
      eMoves: A.eSeq.length,
      perHeadE: B.headE.slice(),
      perHeadEMaxDiff: headDiff,
      clearanceMm: clearance,
      regionBox,
      regionOverhangMm: overhang,
      towerBoxAfter: towerBox,
      stitches,
      rigidTowerTravels: rigid,
      stitchCrossings: crossings,
      insertedLines,
    },
    engine: { ran: engine !== undefined, before, after, removedCodes: removed, addedCodes: added, raisedCounts: raised, verdictWorse },
  };
}
