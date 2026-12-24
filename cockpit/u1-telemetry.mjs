/**
 * Moonraker status normalization, swap stopwatch and poll pacing for the Snapmaker U1.
 * Pure functions plus one small stateful tracker. No I/O.
 *
 * The U1-specific objects (`filament_feed left/right`) are read tolerantly: any field
 * that is missing or shaped differently becomes null or "unknown", never a guess.
 */

import path from 'node:path';

export const EXTRUDER_KEYS = ['extruder', 'extruder1', 'extruder2', 'extruder3'];

const STATUS_OBJECTS = [
  'print_stats',
  'virtual_sdcard',
  'display_status',
  'heater_bed',
  ...EXTRUDER_KEYS,
  'toolhead',
  'gcode_move',
  'motion_report',
  'filament_feed left',
  'filament_feed right',
  'filament_motion_sensor e0_filament',
  'filament_motion_sensor e1_filament',
  'filament_motion_sensor e2_filament',
  'filament_motion_sensor e3_filament',
  'filament_detect',
  'print_task_config',
  'exception_manager',
  'temperature_sensor cavity',
  'led cavity_led',
  'exclude_object',
  'tmc2240 stepper_x',
  'tmc2240 stepper_y',
  'homing_precise_corexy',
];

/** The states of a print that is under way. */
export const ACTIVE_STATES = new Set(['printing', 'paused']);
const EXTRUDING_MM_S = 0.05;
const MAX_SWAP_EVENTS = 5000;

/** Query string for GET /printer/objects/query. `configfile` and `bed_mesh` are large, so ask rarely. */
export function statusQuery({ includeConfig = false } = {}) {
  const parts = STATUS_OBJECTS.map((name) => encodeURIComponent(name));
  if (includeConfig) {
    parts.push('bed_mesh=mesh_min,mesh_max,profile_name,probed_matrix,mesh_matrix,profiles');
    parts.push('configfile=settings');
  }
  return parts.join('&');
}

const obj = (v) => (v && typeof v === 'object' && !Array.isArray(v) ? v : null);
const num = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const round1 = (v) => (num(v) === null ? null : Number(v.toFixed(1)));
const text = (v) => (typeof v === 'string' && v.trim() ? v.trim() : null);
const bool = (v) => (typeof v === 'boolean' ? v : null);
// Adding 0 turns a rounded -0 back into 0.
const round6 = (v) => Number(v.toFixed(6)) + 0;

const NO_CHANNEL_ERROR = new Set(['', 'ok', 'none', 'no_error', 'normal', '0', 'false']);

/** The U1 reports `channel_error: "ok"` and `channel_error_state: "none"` when all is well. */
function isChannelError(value) {
  if (value === undefined || value === null) return false;
  return !NO_CHANNEL_ERROR.has(String(value).trim().toLowerCase());
}

/**
 * `channel_state` keeps saying `load_finish` after a later fault, so an error always wins.
 * With `disableAuto` the spool bypasses the feeder. Only the sensor at the toolhead can tell then,
 * so leave `filamentDetected` null when that sensor was not reported.
 */
export function feedState(
  channelState,
  { disableAuto = false, filamentDetected = null, channelError = null, channelErrorState = null } = {}
) {
  if (isChannelError(channelError) || isChannelError(channelErrorState)) return 'error';
  const s = text(channelState)?.toLowerCase();
  if (!s) return 'unknown';
  if (s === 'load_finish') return 'loaded';
  if (s === 'preload_finish') return 'preloaded';
  if (s === 'wait_insert') {
    if (!disableAuto) return 'empty';
    if (filamentDetected === null) return 'unknown';
    return filamentDetected ? 'loaded' : 'empty';
  }
  if (s === 'unload_finish' || s === 'empty') return 'empty';
  if (/err|fail/.test(s)) return 'error';
  // load_start, load_heating, load_feeding, preload_prepare, unload_start and the like.
  if (/^(pre|un)?load_|loading|unloading|feeding/.test(s)) return 'moving';
  return 'unknown';
}

function rgbIntToHex(value) {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0 || value > 0xffffff) {
    return null;
  }
  return `#${Math.trunc(value).toString(16).padStart(6, '0').toUpperCase()}`;
}

/**
 * The U1 polymer family a slicer or spool name says, or null for one the U1 tables do not cover.
 * Whole tokens are read, as in try_parse_filament_kind in crates/drawplate-3mf/src/bambu_color.rs,
 * so a vendor before the polymer is ignored and PCTG is never read as PC. CPE counts as PETG here
 * too. web/src/lib/polymer.ts has the same function, and web/test/audit-findings.test.mjs compares them.
 */
export function polymerFamily(name) {
  let fiber = false;
  const tokens = [];
  for (const token of String(name ?? '').toUpperCase().split(/[^A-Z0-9]+/)) {
    const grade = /^(.*?)(?:CF|GF)\d*$/.exec(token);
    if (grade) fiber = true;
    const base = grade ? grade[1] : token;
    if (base) tokens.push(base);
  }
  // A grade number may follow the polymer directly: TPU95A, PA6, PA12.
  const is = (t, ...names) => names.some((n) => t.startsWith(n) && /^(\d|$)/.test(t.slice(n.length)));
  const has = (...names) => tokens.some((t) => is(t, ...names));
  // Preset names also say "PA 0.02" (pressure advance), "PA settings" and "PC-look".
  // Only "0.0x" is pressure advance: "PA 0.4" is nylon for a 0.4 nozzle.
  const nylon = tokens.some((t, i) => {
    const next = tokens[i + 1] ?? '';
    if (t === 'PA')
      return (
        !(next === '0' && (tokens[i + 2] ?? '').startsWith('0')) &&
        !tokens.slice(0, i).some((before) => is(before, 'PLA', 'PETG', 'PCTG', 'ABS', 'ASA', 'TPU'))
      );
    return !(t === 'PA0' && next.startsWith('0')) && is(t, 'PA', 'PAHT', 'PPA', 'NYLON');
  });
  const base = tokens.findIndex((t) => is(t, 'PLA', 'PETG', 'PCTG'));
  const polycarbonate = tokens.slice(0, base < 0 ? tokens.length : base).some((t) => is(t, 'PC'));
  if (has('PEBA')) return 'PEBA';
  if (has('TPU', 'TPE')) return 'TPU';
  if (has('PVA', 'BVOH')) return 'PVA';
  if (nylon) return 'PA';
  if (polycarbonate) return 'PC';
  if (has('ASA')) return 'ASA';
  if (has('ABS')) return 'ABS';
  if (has('PETG', 'PCTG', 'CPE')) return fiber ? 'PETG-CF' : 'PETG';
  if (has('PLA')) return 'PLA';
  // Last, because "flex plate" is common. Alone it still means a flexible filament.
  return has('FLEX') ? 'TPU' : null;
}

function joinMaterial(mainType, subType) {
  const main = text(mainType);
  if (!main) return null;
  const sub = text(subType);
  return sub && !main.toLowerCase().includes(sub.toLowerCase()) ? `${main} ${sub}` : main;
}

function colorHex(value) {
  const match = /^#?([0-9a-f]{6})(?:[0-9a-f]{2})?$/i.exec(text(value) || '');
  return match ? `#${match[1].toUpperCase()}` : null;
}

/** Nozzle diameters from `configfile`, one per head, or null if the object is absent. */
export function parseNozzles(configfile) {
  const tree = obj(configfile?.settings) || obj(configfile?.config);
  if (!tree) return null;
  return EXTRUDER_KEYS.map((key) => {
    const mm = Number(tree[key]?.nozzle_diameter);
    return Number.isFinite(mm) && mm > 0 ? mm : null;
  });
}

function numericMatrix(rows) {
  const ok =
    Array.isArray(rows) &&
    rows.length > 0 &&
    rows.every((row) => Array.isArray(row) && row.length > 0 && row.every((v) => num(v) !== null));
  return ok ? rows : null;
}

/** The saved full-bed `default` profile, which outlives every adaptive mesh. Null when absent. */
export function parseDefaultMesh(rawMesh, configfile = null) {
  const profile = obj(obj(rawMesh?.profiles)?.default);
  const params = obj(profile?.mesh_params);
  const points = numericMatrix(profile?.points);
  if (!params || !points) return null;
  const [minX, minY, maxX, maxY] = [params.min_x, params.min_y, params.max_x, params.max_y].map(num);
  if ([minX, minY, maxX, maxY].includes(null) || !(minX < maxX && minY < maxY)) return null;
  const fadeEnd = Number(configfile?.settings?.bed_mesh?.fade_end ?? 0);
  return {
    profileName: 'default',
    min: [minX, minY],
    max: [maxX, maxY],
    points,
    algo: text(params.algo),
    tension: num(params.tension),
    fadeEnd: Number.isFinite(fadeEnd) ? fadeEnd : 0.0,
  };
}

export function isAdaptiveMesh(mesh) {
  return /^adaptive-/i.test(mesh?.profileName || '');
}

/**
 * Active probed bed mesh from Klipper `bed_mesh`, or null when unprobed/malformed.
 * `defaultMesh` rides along; use `parseDefaultMesh` when no mesh is active.
 */
export function parseBedMesh(rawMesh, configfile = null) {
  const m = obj(rawMesh);
  if (!m) return null;
  const min = Array.isArray(m.mesh_min) ? m.mesh_min : null;
  const max = Array.isArray(m.mesh_max) ? m.mesh_max : null;
  if (!min || !max || min.length < 2 || max.length < 2) return null;
  const minX = num(min[0]);
  const minY = num(min[1]);
  const maxX = num(max[0]);
  const maxY = num(max[1]);
  if (minX === null || minY === null || maxX === null || maxY === null) return null;
  if (!(minX < maxX && minY < maxY)) return null;
  const probedMatrix = numericMatrix(m.probed_matrix);
  if (!probedMatrix) return null;
  const profileName = text(m.profile_name) || 'default';
  return {
    min: [Number(minX.toFixed(2)), Number(minY.toFixed(2))],
    max: [Number(maxX.toFixed(2)), Number(maxY.toFixed(2))],
    profileName,
    isAdaptive: isAdaptiveMesh({ profileName }),
    probedMatrix,
    meshMatrix: numericMatrix(m.mesh_matrix),
    defaultMesh: parseDefaultMesh(m, configfile),
  };
}

const MAX_SEEN_MESHES = 64;

/**
 * Decides whether an active mesh may certify the current job. An adaptive mesh only covers the
 * footprint it was probed for, and Klipper keeps it active after that job ends, so one that was
 * already seen before the job started never certifies it. Meshes are compared by content.
 */
export function createJobMeshTracker() {
  const seen = new Set();
  let beforeJob = new Set();
  let latest = null;
  let certified = null;
  let fresh = false;

  function note(mesh) {
    const key = JSON.stringify([mesh.profileName, mesh.min, mesh.max, mesh.probedMatrix ?? null]);
    seen.delete(key);
    seen.add(key);
    if (seen.size > MAX_SEEN_MESHES) seen.delete(seen.values().next().value);
    return key;
  }

  return {
    /** Call with the mesh active at the moment the job starts, or null if unknown. */
    startJob(mesh = null) {
      if (mesh) note(mesh);
      beforeJob = new Set(seen);
      latest = mesh;
      fresh = false;
      certified = mesh && !isAdaptiveMesh(mesh) ? mesh : null;
    },
    /** Call with each later reading. A missing mesh leaves this job's result alone. */
    offer(mesh) {
      if (!mesh) return;
      latest = mesh;
      fresh = !beforeJob.has(note(mesh));
      certified = fresh || !isAdaptiveMesh(mesh) ? mesh : null;
    },
    /** The printer has no active mesh, or it is out of reach. Meshes already seen stay old news. */
    clear() {
      latest = null;
      certified = null;
      fresh = false;
    },
    /** `latest` is what the printer uses now; `certified` is what may be checked against. */
    state: () => ({ latest, certified, fresh }),
  };
}

export const U1_SAFE_PEI_BOUNDS = Object.freeze({
  min: Object.freeze([22, 24]),
  max: Object.freeze([248, 248]),
});

export const COREXY_STEPS_PER_MM = 320.0;
export const RECOVERY_DRIFT_LIMIT_MM = 0.5;
export const HOMING_PHASE_LIMIT_MM = 0.4;
const ELECTRICAL_CYCLE_MM = 0.8;
const GT2_PITCH_MM = 2.0;
const GT2_TOLERANCE_MM = 0.15;
const CYCLE_TOLERANCE_MM = 0.05;
/** Belt travel below this is ordinary homing repeatability. */
const BELT_MOVED_MM = 0.2;

/**
 * CoreXY origin in mm from the two TMC2240 phase offsets, which stock U1 Klipper streams.
 * 40 mm per turn / (200 full steps * 64 microsteps) = 3.125 um per microstep. The origin only
 * changes when the printer homes again.
 */
export function computeTmcCoreXYOrigin(tmcX, tmcY, stepsPerMm = COREXY_STEPS_PER_MM) {
  const [posA, posB] = [num(tmcX?.phase_offset_position), num(tmcY?.phase_offset_position)];
  const [phaseA, phaseB] = [num(tmcX?.mcu_phase_offset), num(tmcY?.mcu_phase_offset)];
  if ([posA, posB, phaseA, phaseB, num(stepsPerMm)].includes(null) || stepsPerMm <= 0) return null;
  const oA = posA - phaseA / stepsPerMm;
  const oB = posB - phaseB / stepsPerMm;
  return {
    x: round6((oA + oB) / 2),
    y: round6((oA - oB) / 2),
    oA: round6(oA),
    oB: round6(oB),
    source: 'tmc2240',
    tempXC: num(tmcX.temperature),
    tempYC: num(tmcY.temperature),
    sgResultX: num(tmcX.drv_status?.sg_result),
    sgResultY: num(tmcY.drv_status?.sg_result),
  };
}

/**
 * Compute CoreXY MCU-to-kinematic origin `(O_X, O_Y)` in mm from signed A/B stepper microsteps
 * and kinematic XY position (`corexy.py` on Snapmaker U1: 320 usteps/mm, scale = 640).
 * For replaying recorded runs whose steps/mm are known. Live status never goes through here.
 */
export function computeCoreXYOrigin(aSteps, bSteps, xKin, yKin, stepsPerMm = COREXY_STEPS_PER_MM) {
  if (![aSteps, bSteps, xKin, yKin, stepsPerMm].every((v) => typeof v === 'number' && Number.isFinite(v))) {
    return null;
  }
  if (stepsPerMm <= 0) return null;
  const scale = 2.0 * stepsPerMm;
  return {
    x: round6((aSteps + bSteps) / scale - xKin),
    y: round6((aSteps - bSteps) / scale - yKin),
    source: 'mcu_stepper_position',
  };
}

/**
 * Did the belts skip teeth? Belt A moves by dX+dY, belt B by dX-dY. Every belt that moved must have
 * travelled whole GT2 teeth: one belt landing on a multiple of 2.00 mm by itself proves nothing.
 */
function evaluateToothSlip(belts) {
  const moved = belts.map(Math.abs).filter((travel) => travel > BELT_MOVED_MM);
  const teeth = moved.map((travel) => Math.round(travel / GT2_PITCH_MM));
  const toothSlipLikely =
    moved.length > 0 &&
    moved.every(
      (travel, i) => teeth[i] >= 1 && Math.abs(travel - teeth[i] * GT2_PITCH_MM) <= GT2_TOLERANCE_MM + 1e-9
    );
  return { toothSlipLikely, estimatedTeeth: toothSlipLikely ? Math.max(...teeth) : null };
}

/**
 * Did both motors land a whole number of electrical cycles away? A stepper that loses sync settles
 * on the same phase, so each belt then moves by exact multiples of 0.800 mm.
 */
function evaluateMotorCycles(belts) {
  const cycles = belts.map((travel) => Math.round(travel / ELECTRICAL_CYCLE_MM) + 0);
  const exactCycleMatch =
    cycles.some((n) => n !== 0) &&
    belts.every((travel, i) => Math.abs(travel - cycles[i] * ELECTRICAL_CYCLE_MM) <= CYCLE_TOLERANCE_MM + 1e-9);
  return { exactCycleMatch, nA: exactCycleMatch ? cycles[0] : null, nB: exactCycleMatch ? cycles[1] : null };
}

/**
 * Compare the last precise homing against the calibrated magnetic phase, before Layer 1.
 * One electrical cycle is 4 full steps, or 0.800 mm of belt.
 */
export function evaluatePreprintHomingPhase(homingPrecise, limitMm = HOMING_PHASE_LIMIT_MM) {
  const origin = Array.isArray(homingPrecise?.calibrated_origin) ? homingPrecise.calibrated_origin : [];
  const [cA, cB] = [num(homingPrecise?.c_a_full_phase), num(homingPrecise?.c_b_full_phase)];
  const [cA0, cB0] = [num(origin[0]), num(origin[1])];
  if ([cA, cB, cA0, cB0].includes(null)) return null;
  const dA = ELECTRICAL_CYCLE_MM * (cA - cA0);
  const dB = ELECTRICAL_CYCLE_MM * (cB - cB0);
  const dxHomeMm = round6((dA + dB) / 2);
  const dyHomeMm = round6((dA - dB) / 2);
  const radialMm = round6(Math.hypot(dxHomeMm, dyHomeMm));
  const ok = radialMm < limitMm;
  return {
    ok,
    code: ok ? null : 'PREPRINT_COREXY_HOMING_PHASE_SHIFT',
    dxHomeMm,
    dyHomeMm,
    radialMm,
    limitMm,
  };
}

/**
 * Compare a post-recovery CoreXY origin against the immutable job baseline.
 * Flags `critical = true` when radial origin discontinuity exceeds `limitMm` (default 0.50 mm).
 */
export function evaluateRecoveryRegistrationDrift(baseline, current, limitMm = RECOVERY_DRIFT_LIMIT_MM) {
  if (!baseline || !current) return null;
  if (![baseline.x, baseline.y, current.x, current.y].every((v) => typeof v === 'number' && Number.isFinite(v))) {
    return null;
  }
  // The two sources use opposite signs, so origins from different sources are not comparable.
  if (baseline.source && current.source && baseline.source !== current.source) return null;
  const dxMm = round6(current.x - baseline.x);
  const dyMm = round6(current.y - baseline.y);
  const distanceMm = round6(Math.hypot(dxMm, dyMm));
  const belts = [dxMm + dyMm, dxMm - dyMm];
  return {
    dxMm,
    dyMm,
    distanceMm,
    limitMm,
    critical: distanceMm > limitMm,
    gt2ToothMultiple: evaluateToothSlip(belts),
    motorCycleSnap: evaluateMotorCycles(belts),
  };
}

/**
 * One firmware fault as `{ code, message }`, in the short form the U1 screen uses: `523-1-46`.
 * Accepts `0002-0523-0001-0046`, `523-1-46`, or separate `id`, `index` and `code` numbers. Any
 * other code is passed on as it came. Null when there is neither a code nor a message.
 */
export function describeException(item) {
  if (typeof item === 'string') return describeException({ code: item });
  if (!obj(item)) return null;
  const message = text(item.message) ?? text(item.msg) ?? text(item.name);
  const rawCode = item.code ?? item.error_code ?? item.err_code;
  const written = text(rawCode);
  const parts = /^(?:\d+-)?(\d+)-(\d+)-(\d+)$/.exec(written ?? '');
  let code = written;
  if (parts) {
    code = parts.slice(1).map(Number).join('-');
  } else {
    const wholeNumber = (v) => (v !== undefined && v !== null && v !== '' && Number.isInteger(Number(v)) ? Number(v) : null);
    const [id, index, number] = [item.id ?? item.error_id ?? item.err_id, item.index, rawCode].map(wholeNumber);
    if (id !== null && number !== null) code = [id, ...(index === null ? [] : [index]), number].join('-');
    else if (number !== null) code = String(number);
  }
  return code || message ? { code: code ?? null, message } : null;
}

/** Every fault the printer lists right now, each once. */
function listExceptions(exceptionObj) {
  const nested = Array.isArray(exceptionObj.exceptions) ? exceptionObj.exceptions : [exceptionObj];
  const seen = new Map();
  for (const found of nested.map(describeException)) {
    if (found) seen.set(`${found.code}|${found.message}`, found);
  }
  return [...seen.values()];
}

/**
 * Detects Snapmaker U1 toolhead detachment exceptions (`0002-0523-*-0046`, structured `id=523, code=46`,
 * or `FFF` / detached text) that invalidate XY registration until physical verification. A fault that
 * carries the id of another module, such as 530 or 531, is only a detach if it names the toolhead.
 */
export function isToolheadDetachException(exceptionObj) {
  if (!exceptionObj || typeof exceptionObj !== 'object') return false;
  const flat = JSON.stringify(exceptionObj);
  if (/0523-\d{4}-0046/i.test(flat) || /\b523[-/:]\d+[-/:]46\b/.test(flat)) return true;
  if (/\b1-\(FFF\)|\b[0-3]-\(FFF\)/i.test(flat)) return true;
  const list = Array.isArray(exceptionObj.exceptions) ? exceptionObj.exceptions : [exceptionObj];
  for (const item of list) {
    if (!item || typeof item !== 'object') continue;
    const id = Number(item.id ?? item.error_id ?? item.err_id);
    const code = Number(item.code ?? item.error_code ?? item.err_code);
    if (id === 523 && (code === 45 || code === 46 || code === 47)) return true;
    const msg = String(item.message ?? item.msg ?? item.name ?? '').toLowerCase();
    const module = /^(\d+)-\d+-\d+$/.exec(describeException(item)?.code ?? '')?.[1] ?? (id || null);
    const otherModule = module !== null && Number(module) !== 523;
    if (msg.includes('detached') && (!otherModule || /tool[ _-]?head/.test(msg))) return true;
  }
  return false;
}

/**
 * Both places the U1 reports faults, as one object. An unrelated `print_stats.exception` must not
 * hide a detach that only `exception_manager` lists, so with both present the list holds both.
 */
function mergeExceptions(printStats, manager) {
  const own = printStats && Object.keys(printStats).length > 0 ? printStats : null;
  const listed = Array.isArray(manager) ? manager : [];
  if (!listed.length) return own ?? {};
  if (!own) return { exceptions: listed };
  const nested = Array.isArray(own.exceptions) ? own.exceptions : [];
  return { ...own, exceptions: [own, ...nested, ...listed] };
}

/** Check deposited Layer-1 XY bounds against U1 Textured PEI safe zone and live probed bed_mesh. */
export function evaluateBedMesh(layer1BoundsArr, bedMesh) {
  const pei = { min: [22, 24], max: [248, 248] };
  const mesh =
    bedMesh &&
    Array.isArray(bedMesh.min) &&
    Array.isArray(bedMesh.max) &&
    bedMesh.min.length === 2 &&
    bedMesh.max.length === 2
      ? { min: [Number(bedMesh.min[0]), Number(bedMesh.min[1])], max: [Number(bedMesh.max[0]), Number(bedMesh.max[1])] }
      : null;
  if (
    !Array.isArray(layer1BoundsArr) ||
    layer1BoundsArr.length !== 4 ||
    !layer1BoundsArr.every((v) => typeof v === 'number' && Number.isFinite(v))
  ) {
    return { ok: null, layer1: null, mesh, pei, reason: 'unknown-geometry' };
  }
  const [minX, minY, maxX, maxY] = layer1BoundsArr.map((v) => Number(v.toFixed(2)));
  const layer1 = { min: [minX, minY], max: [maxX, maxY] };
  // The plate edges are inclusive, as in finish.rs, and read before rounding.
  const [rawMinX, rawMinY, rawMaxX, rawMaxY] = layer1BoundsArr;
  if (rawMinX < pei.min[0] || rawMinY < pei.min[1] || rawMaxX > pei.max[0] || rawMaxY > pei.max[1]) {
    return { ok: false, layer1, mesh, pei, reason: 'outside-pei' };
  }
  if (!mesh) {
    return { ok: null, layer1, mesh: null, pei, reason: 'missing-mesh' };
  }
  // The probed area is stricter: Layer 1 has to sit inside it, not on its edge.
  if (minX <= mesh.min[0] || minY <= mesh.min[1] || maxX >= mesh.max[0] || maxY >= mesh.max[1]) {
    return { ok: false, layer1, mesh, pei, reason: 'outside-mesh' };
  }
  return { ok: true, layer1, mesh, pei, reason: 'inside' };
}

const BLOCKING_SEVERITIES = new Set(['error', 'blocking', 'critical']);

/** A size the printer has not reported is unknown, not wrong, even from an engine that calls it an error. */
const isBlocking = (f) =>
  f?.code !== 'MISSING_LIVE_NOZZLE' && BLOCKING_SEVERITIES.has(String(f?.severity).toLowerCase());

/** The first finding of a head contract that forbids the print, or null. */
export function blockingContractFinding(contract) {
  const findings = Array.isArray(contract?.findings) ? contract.findings : [];
  return findings.find(isBlocking) ?? null;
}

/**
 * Heads whose own sensor sees filament of another polymer than the file asks of them. The engine only
 * counts shortages across all four heads, where a silent head's shortage could hide a wrong spool.
 */
export function wrongSpoolFindings(requirements, liveHeads) {
  return requirements.flatMap((req) => {
    const head = req.toolIndex + 1;
    const live = liveHeads.find((h) => h.head === head);
    const needed = req.used ? polymerFamily(req.material) : null;
    if (!needed || live?.filamentDetected !== true || polymerFamily(live.material) === needed) return [];
    const has = live.material ? `has ${live.material} loaded` : 'has filament loaded with no material named';
    return {
      severity: 'error',
      code: 'HEAD_CONTRACT_MISMATCH',
      head,
      title: `Head ${head} spool differs`,
      detail: `Head ${head} ${has}. This file needs ${needed} there.`,
    };
  });
}

/**
 * What the head contract says about the spools as they are loaded now. `INCOMPLETE` means that it
 * could not be evaluated: no materials in the file, an older engine, or heads that did not report.
 * A missing nozzle size or a silent direct-feed sensor is such a gap, never a `PASS`.
 */
export function headContractVerdict(contract) {
  if (!obj(contract)) return 'INCOMPLETE';
  const findings = Array.isArray(contract.findings) ? contract.findings : [];
  // The engine warns, and does not fail, for a direct-fed head whose toolhead sensor is silent. It
  // also leaves that head out of the loaded count, so its own material is listed as missing.
  const silentHeads = new Set(
    findings
      .filter((f) => f?.code === 'FILAMENT_NOT_LOADED' && String(f.severity).toLowerCase() === 'warning')
      .map((f) => f.head)
  ).size;
  const missing = contract.assignmentSolver?.missingMaterials?.length ?? 0;
  if (blockingContractFinding(contract) || missing > silentHeads) return 'FAIL';
  if (silentHeads || findings.some((f) => f?.code === 'MISSING_LIVE_NOZZLE' || f?.code === 'MISSING_FILE_NOZZLE')) return 'INCOMPLETE';
  const answers = [contract.valid, contract.currentValid, contract.assignmentSolver?.currentIdentityValid];
  if (answers.includes(false)) return 'FAIL';
  return answers.includes(true) ? 'PASS' : 'INCOMPLETE';
}

/**
 * Fold the Layer-1 mesh check and the head contract into the physics verdict. A missing mesh can
 * never pass, and neither can a contract that is null. Leave the contract out where no live heads
 * are part of the check.
 */
export function combineVerdict(physicsVerdict, bedMeshCheck, contract = undefined) {
  const heads = contract === undefined ? 'PASS' : headContractVerdict(contract);
  if (physicsVerdict === 'INVALID') return 'INVALID';
  if (physicsVerdict === 'FAIL' || bedMeshCheck?.ok === false || heads === 'FAIL') return 'FAIL';
  if (physicsVerdict !== 'PASS' || bedMeshCheck?.ok === null || heads !== 'PASS') return 'INCOMPLETE';
  return 'PASS';
}

/**
 * M1 spool tag as last read by the feeder. The tag data stays after the spool leaves the channel,
 * so `ghostRfid` marks a tag whose feeder channel is empty. It uses the channel's own sensor: a
 * direct-fed spool (TPU) still trips the toolhead motion sensor, and then `bay.feed` is `loaded`.
 * `sensed` is false when a direct-fed head did not report that sensor, so nothing is known.
 */
function parseRfid(info, channel, sensed) {
  const mainType = text(info?.MAIN_TYPE);
  const present = mainType !== null && !/^none$/i.test(mainType);
  return {
    present,
    vendor: text(info?.VENDOR),
    manufacturer: text(info?.MANUFACTURER),
    mainType,
    subType: text(info?.SUB_TYPE),
    sku: num(info?.SKU) ?? text(info?.SKU),
    hotendMinC: num(info?.HOTEND_MIN_TEMP),
    hotendMaxC: num(info?.HOTEND_MAX_TEMP),
    bedTempC: num(info?.BED_TEMP),
    firstLayerTempC: num(info?.FIRST_LAYER_TEMP),
    otherLayerTempC: num(info?.OTHER_LAYER_TEMP),
    dryingTempC: num(info?.DRYING_TEMP),
    dryingHours: num(info?.DRYING_TIME),
    official: bool(info?.OFFICIAL),
    ghostRfid: Boolean(
      present && sensed && feedState(channel?.channel_state) === 'empty' && channel?.filament_detected !== true
    ),
  };
}

/** Three Hall pins per head. `healthy` is null when a pin or a known state is not reported. */
function parseDock(ext) {
  const state = text(ext?.state)?.toUpperCase() ?? null;
  const readings = [ext?.park_pin, ext?.active_pin, ext?.grab_valid_pin];
  const [parkPin, activePin, grabValidPin] = readings.map(bool);
  let healthy = null;
  if (![parkPin, activePin, grabValidPin].includes(null)) {
    if (state === 'PARKED') healthy = parkPin && !activePin && !grabValidPin;
    else if (state === 'ACTIVATE') healthy = !parkPin && activePin && grabValidPin;
  }
  // Some firmware omits a pin. A supplied but unreadable value is a different situation.
  const invalidPin = readings.some((v) => v !== undefined && bool(v) === null);
  return { state, parkPin, activePin, grabValidPin, healthy, ...(invalidPin ? { invalidPin } : {}) };
}

/** Per-head facts that live on the Klipper `extruder*` object. */
function parseHeadHardware(ext) {
  const offset = Array.isArray(ext?.extruder_offset) ? ext.extruder_offset.slice(0, 3).map(num) : [];
  return {
    pressureAdvance: num(ext?.pressure_advance),
    dock: parseDock(ext),
    extruderOffset: offset.length === 3 && !offset.includes(null) ? offset : null,
    counters: {
      switchCount: num(ext?.switch_count),
      retryCount: num(ext?.retry_count),
      errorCount: num(ext?.error_count),
    },
  };
}

function summarizeDocks(bays) {
  const anomalyHeads = bays.filter((b) => b.dock.healthy === false).map((b) => b.head);
  const activeCount = bays.filter((b) => b.dock.state === 'ACTIVATE').length;
  const z = bays.flatMap((b) => (b.extruderOffset ? [b.extruderOffset[2]] : []));
  let healthy = null;
  if (anomalyHeads.length > 0 || activeCount > 1) healthy = false;
  else if (bays.every((b) => b.dock.healthy === true)) healthy = true;
  return {
    healthy,
    activeCount,
    anomalyHeads,
    maxOffsetZSpreadMm: z.length > 1 ? round6(Math.max(...z) - Math.min(...z)) : null,
  };
}

function feedChannel(status, idx) {
  const side = obj(status[idx < 2 ? 'filament_feed left' : 'filament_feed right']);
  return obj(side?.[`extruder${idx}`]) || (idx === 0 ? obj(side?.extruder) : null);
}

export function parseBays(status, nozzles = null, { staleConfig = false } = {}) {
  const detectInfo = Array.isArray(status.filament_detect?.info) ? status.filament_detect.info : [];
  const taskCfg = obj(status.print_task_config);
  return [0, 1, 2, 3].map((idx) => {
    const ext = obj(status[EXTRUDER_KEYS[idx]]);
    const channel = feedChannel(status, idx);
    const sensor =
      obj(status[`filament_motion_sensor e${idx}_filament`]) ||
      obj(status[`filament_switch_sensor e${idx}_filament`]);
    const disableAuto = channel?.disable_auto === true;
    // Disabled sensors can retain their last positive reading. A full feeder does not repair it.
    const disabled = sensor?.enabled !== undefined && sensor.enabled !== true;
    const atHead = disabled ? null : bool(sensor?.filament_detected);
    const atFeeder = disabled ? null : bool(channel?.filament_detected);
    // A direct-fed spool never passes the feeder, so the feeder says nothing about it either way:
    // only the sensor at the toolhead counts, and without that reading nobody knows.
    const filamentDetected = disableAuto ? atHead : atHead ?? atFeeder;
    const filamentDetectedSource =
      atHead !== null ? 'head_sensor' : !disableAuto && atFeeder !== null ? 'feeder_sensor' : 'unknown';
    const channelState = text(channel?.channel_state);
    const feed = feedState(channelState, {
      disableAuto,
      filamentDetected,
      channelError: channel?.channel_error,
      channelErrorState: channel?.channel_error_state,
    });
    const rfid = obj(detectInfo[idx]);
    const tag = parseRfid(rfid, channel, !disableAuto || filamentDetected !== null);

    const taskMat = joinMaterial(taskCfg?.filament_type?.[idx], taskCfg?.filament_sub_type?.[idx]);
    const rfidMat = joinMaterial(rfid?.MAIN_TYPE, rfid?.SUB_TYPE);
    const chanMat = text(channel?.material) || text(channel?.filament_type);
    // A direct feed bypasses the reader. Its empty channel can retain a previous spool's
    // tag. Keep the raw tag for diagnosis, but only use it when the active setting agrees.
    const uncertain = disableAuto && tag.ghostRfid &&
      (!taskMat || taskMat.toLowerCase() !== rfidMat?.toLowerCase());
    const material = uncertain ? null : rfidMat || taskMat || chanMat || null;

    let materialSource = 'unknown';
    if (material) {
      const explicitSource = text(channel?.material_source)?.toLowerCase();
      if (explicitSource === 'rfid' || explicitSource === 'manual') {
        materialSource = explicitSource;
      } else if (rfid?.OFFICIAL === true || taskCfg?.filament_official?.[idx] === true) {
        materialSource = 'rfid';
      } else if (taskCfg?.filament_edit?.[idx] === true || rfidMat || taskMat) {
        materialSource = 'manual';
      }
    }

    const hex =
      colorHex(taskCfg?.filament_color_rgba?.[idx]) ||
      (rfid && typeof rfid.RGB_1 === 'number' && (rfid.OFFICIAL || rfidMat)
        ? rgbIntToHex(rfid.RGB_1)
        : null) ||
      colorHex(channel?.color_hex ?? channel?.filament_color);

    const extNozzle = num(ext?.nozzle_diameter);
    const live = extNozzle && extNozzle > 0 ? extNozzle : null;
    const nozzleMm = live ?? nozzles?.[idx] ?? null;
    // 'stale-cache' is a size kept from an earlier reply while the printer left the settings out of
    // a reply that asked for them. It is shown, but it confirms nothing.
    const nozzleSource =
      nozzleMm === null ? 'unknown' : live !== null ? 'extruder-object' : staleConfig ? 'stale-cache' : 'printer-config';
    return {
      head: idx + 1,
      side: idx < 2 ? 'left' : 'right',
      filamentDetected,
      filamentDetectedSource,
      disableAuto,
      channelState,
      // A feeder can finish loading while the toolhead is still empty. Keep the raw
      // channel and sensor fields, but never publish a contradiction as settled.
      feed: (feed === 'loaded' && atHead !== true) || (feed === 'empty' && filamentDetected === true)
        ? 'unknown' : feed,
      material,
      materialSource,
      colorHex: uncertain ? null : hex,
      nozzleMm,
      nozzleSource,
      rfid: tag,
      ...parseHeadHardware(ext),
    };
  });
}

/**
 * Status bays in the shape the head contract solver reads. It treats every dock reading that is not
 * a settled position as a fault, so a head that is on the move, or whose firmware leaves out a pin,
 * goes in as not reported.
 */
export function liveHeadStates(bays) {
  const settled = (dock) => (dock?.healthy == null ? null : dock);
  return bays.map(({ rfid: tag, dock, ...bay }) => {
    const rfid = tag?.ghostRfid && bay.disableAuto && !bay.material ? null : tag;
    return {
      head: bay.head,
      material: bay.material,
      nozzleMm: bay.nozzleSource === 'stale-cache' ? null : bay.nozzleMm,
      // Already counts a direct-fed spool as loaded.
      feedState: bay.feed,
      // The head contract asks about the nozzle, not the inlet to the machine.
      filamentDetected: bay.filamentDetectedSource === 'feeder_sensor' ? null : bay.filamentDetected,
      // The engine lets a direct-fed TPU head count as loaded whatever its feeder state says, so a
      // channel fault or a move in progress is never sent as direct-fed.
      disableAuto: bay.disableAuto === true && bay.feed !== 'error' && bay.feed !== 'moving',
      rfidPresent: Boolean(rfid?.present),
      rfidHotendMinC: rfid?.hotendMinC ?? null,
      rfidHotendMaxC: rfid?.hotendMaxC ?? null,
      rfidFirstLayerC: rfid?.firstLayerTempC ?? null,
      rfidBedTempC: rfid?.bedTempC ?? null,
      rfidDryingTempC: rfid?.dryingTempC ?? null,
      rfidDryingHours: rfid?.dryingHours ?? null,
      rfidSku: Number.isInteger(rfid?.sku) && rfid.sku >= 0 ? rfid.sku : null,
      rfidManufacturer: rfid?.manufacturer ?? null,
      pressureAdvance: bay.pressureAdvance ?? null,
      dockState: settled(dock)?.state ?? null,
      parkPin: settled(dock)?.parkPin ?? null,
      activePin: settled(dock)?.activePin ?? null,
      grabValidPin: settled(dock)?.grabValidPin ?? null,
      extruderOffset: bay.extruderOffset ?? null,
    };
  });
}

const REQUIREMENT_HEADERS =
  /^[^\S\r\n]*;[^\S\r\n]*(filament_type|filament_settings_id|nozzle_diameter|nozzle_temperature|nozzle_temperature_initial_layer|layer_height)[^\S\r\n]*[=:](.*)$/gim;

// Like the engine's profiles::fields, never advance a tool for a separator inside
// a quoted preset, and never slide a later tool into an empty slot.
export function toolFields(value) {
  const fields = [];
  let quoted = false;
  let start = 0;
  for (let i = 0; i <= value.length && fields.length < 4; i++) {
    const c = value[i];
    if (quoted && c === '\\' && i + 1 < value.length) i++;
    else if (c === '"') quoted = !quoted;
    else if (i === value.length || (!quoted && (c === ';' || c === ','))) {
      const raw = value.slice(start, i).trim();
      let left = 0;
      let right = raw.length;
      while (left < right && raw[left] === '"') left++;
      while (right > left && raw[right - 1] === '"') right--;
      fields.push(raw.slice(left, right).trim());
      start = i + 1;
    }
  }
  return fields;
}

/** Bytes that open a comment, a `T0` or a `SET_PRESSURE_ADVANCE`: all that the readers below match. */
const SETTING_STARTS = new Set([...';TtSs'].map((c) => c.charCodeAt(0)));

/**
 * Collects the lines of a G-code file that `slicedHeaders` and `slicedHeadRequirements` can match. Both
 * read the same from these as from the whole file, whose moves would take up to twice its size as a
 * string. The file can come in pieces cut anywhere. No piece is kept.
 */
export function createSettingLines() {
  const kept = [];
  let unfinished = [];
  let started = false;

  function read(raw) {
    // A pattern also starts a line after these two and can run across them, so a line with one is kept.
    const separated = raw.includes('\u2028') || raw.includes('\u2029');
    const marked = !started && raw[0] === 0xef && raw[1] === 0xbb && raw[2] === 0xbf;
    started ||= raw.length > 0;
    for (let line = marked ? 3 : 0; line < raw.length; ) {
      let at = line;
      // Tab, VT, FF and space.
      while (raw[at] === 32 || raw[at] === 9 || raw[at] === 11 || raw[at] === 12) at += 1;
      // Other spaces are not ASCII, so any such byte keeps its line.
      let wanted = SETTING_STARTS.has(raw[at]) || raw[at] >= 0x80;
      while (at < raw.length && raw[at] !== 10 && raw[at] !== 13) at += 1;
      if (separated && !wanted) {
        const text = raw.subarray(line, at);
        wanted = text.includes('\u2028') || text.includes('\u2029');
      }
      if (wanted) kept.push(raw.toString('utf8', line, at));
      line = at + 1;
    }
  }

  return {
    push(bytes) {
      const piece = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      const end = Math.max(piece.lastIndexOf(10), piece.lastIndexOf(13)) + 1;
      let from = 0;
      if (end && unfinished.length) {
        // Only the line that was cut is joined. Joining the whole piece would copy the file bit by bit.
        while (piece[from] !== 10 && piece[from] !== 13) from += 1;
        read(Buffer.concat([...unfinished, piece.subarray(0, from)]));
        unfinished = [];
      }
      read(piece.subarray(from, end));
      if (end < piece.length) unfinished.push(Buffer.from(piece.subarray(end)));
    },
    end() {
      read(Buffer.concat(unfinished));
      unfinished = [];
      return kept.join('\n');
    },
  };
}

/** The same for a file that is already in memory. */
export function settingLines(bytes) {
  const lines = createSettingLines();
  lines.push(bytes);
  return lines.end();
}

/** File evidence only. Whole missing lists can come from the archive, never from the printer. */
export function slicedHeaders(gcode, archive) {
  const headers = new Map();
  for (const [, rawKey, value] of gcode.matchAll(REQUIREMENT_HEADERS)) {
    const key = rawKey.toLowerCase();
    if (!headers.has(key)) {
      const values = toolFields(value);
      if (values.some(Boolean)) headers.set(key, values);
    }
  }
  if (!headers.has('filament_type') && !headers.has('filament_settings_id') && archive?.polymers?.length) {
    headers.set('filament_type', archive.polymers);
  }
  if (!headers.has('nozzle_diameter') && archive?.nozzlesMm?.length) {
    headers.set('nozzle_diameter', archive.nozzlesMm);
  }
  return headers;
}

export function declaredHead(headers, tool) {
  const sizes = headers.get('nozzle_diameter') ?? [];
  const size = Number(sizes[sizes.length === 1 ? 0 : tool]);
  return {
    material: headers.get('filament_type')?.[tool] || headers.get('filament_settings_id')?.[tool] || '',
    nozzleMm: Number.isFinite(size) && size > 0 ? size : null,
  };
}

/** Additional evidence for Slice & Verify. These holds never rewrite the file's own receipt.
 * A request with no live context remains a file check. Only heads that deposit material count. */
export function sliceSetupIssues(requirements, { liveHeads, inferredMaterials, polymers, nozzleMm, unloadedHeads }) {
  const issues = [];
  for (const { plate, head, material, nozzleMm: required } of requirements) {
    const add = (id, requested, effective, detail) =>
      issues.push({ id, plate, head, requested, effective, detail, ok: false, critical: true });
    const expected = polymerFamily(material);
    const live = liveHeads?.find((h) => h.head === head);
    const inferred = inferredMaterials && polymers && !unloadedHeads?.includes(head);
    const actualSize = liveHeads !== undefined ? live?.nozzleMm : inferredMaterials ? nozzleMm : undefined;
    if (liveHeads !== undefined || actualSize != null) {
      if (required === null) {
        add('printerNozzle', null, actualSize ?? null,
          `The file has no nozzle size for Head ${head}. Check the nozzle in Snapmaker Orca.`);
      } else if (actualSize == null) {
        add('printerNozzle', required, null,
          `Check the ${required} mm nozzle on Head ${head}. The U1 has not reported its size.`);
      } else if (Math.abs(actualSize - required) >= 1e-6) {
        const source = live ? 'The U1 reports' : 'The selected size is';
        add('printerNozzle', required, actualSize,
          `Head ${head} needs a ${required} mm nozzle. ${source} ${actualSize} mm. Check the nozzle and slice again.`);
      }
    }
    const loaded = polymerFamily(live?.material);
    const selected = inferred ? polymerFamily(polymers[head - 1]) : null;
    if (unloadedHeads?.includes(head) ||
        (liveHeads !== undefined && (live?.filamentDetected !== true || live?.feedState !== 'loaded'))) {
      add('filamentMapping', expected, null,
        `Check the filament at Head ${head}. The U1 has not confirmed it reached the nozzle.`);
    } else if (!expected && (live || inferred)) {
      add('filamentMapping', null, loaded ?? selected,
        `Check the filament for Head ${head} in Snapmaker Orca. The file does not identify it.`);
    } else if (live && loaded !== expected) {
      const reading = loaded ? `The U1 reports ${loaded}.` : 'The U1 has not named the filament.';
      add('filamentMapping', expected, loaded,
        `Head ${head} needs ${expected}. ${reading} Check the spool and slice again.`);
    } else if (inferred && selected !== expected) {
      const choice = selected ? `${selected} is selected.` : 'No filament is selected.';
      add('filamentMapping', expected, selected,
        `Head ${head} needs ${expected}. ${choice} Check the filament and slice again.`);
    }
  }
  return issues;
}

/** Null when a tool that prints has no material in the plate or its archive. */
export function slicedHeadRequirements(gcode, report, archive) {
  const headers = slicedHeaders(gcode, archive);
  const number = (key, tool) => {
    const values = headers.get(key) ?? [];
    const n = Number(values[values.length === 1 ? 0 : tool]);
    return Number.isFinite(n) && n > 0 ? n : null;
  };
  const usedCount = [0, 1, 2, 3].filter((tool) => report?.heads?.[tool]?.used).length;
  // A lone temperature names no head, so it counts only for the one head that prints. Spreading it
  // over every head would ask a PLA spool for another filament's heat.
  const temperature = (key, tool) =>
    headers.get(key)?.length > 1 || (usedCount === 1 && report.heads[tool]?.used) ? number(key, tool) : null;

  // Without EXTRUDER=, Klipper applies pressure advance to the tool that is active at that line.
  const explicitPa = new Set();
  let active = 0;
  for (const [, tool, args] of gcode.matchAll(/^[ \t]*(?:T([0-3])\b|SET_PRESSURE_ADVANCE\b(.*))/gim)) {
    if (tool !== undefined) active = Number(tool);
    else {
      const named = /\bEXTRUDER=(\w+)/i.exec(args)?.[1].toLowerCase();
      explicitPa.add(named === undefined ? active : EXTRUDER_KEYS.indexOf(named));
    }
  }

  const requirements = [0, 1, 2, 3].map((tool) => {
    const head = report?.heads?.[tool];
    const used = Boolean(head?.used);
    const minDepositionTempC = num(head?.minDepositionTempC);
    const maxDepositionTempC = num(head?.maxDepositionTempC);
    // What the toolpaths actually heat this head to wins over what the header says.
    const measured = [minDepositionTempC, maxDepositionTempC].filter((t) => t > 0);
    // That includes the first layer. A lone first-layer value names no head, so it is only asked
    // for when nothing was measured. A value listed per head is still asked for.
    const loneFirstLayer = headers.get('nozzle_temperature_initial_layer')?.length === 1;
    const firstLayerTempC =
      measured.length && loneFirstLayer ? null : temperature('nozzle_temperature_initial_layer', tool);
    const temps = [
      ...(measured.length ? measured : [firstLayerTempC, temperature('nozzle_temperature', tool)]),
      num(head?.maxTempTargetC),
    ].filter((t) => t > 0);
    return {
      toolIndex: tool,
      used,
      ...declaredHead(headers, tool),
      firstLayerTempC,
      minTempC: temps.length ? Math.min(...temps) : null,
      maxTempC: temps.length ? Math.max(...temps) : null,
      minDepositionTempC: minDepositionTempC && minDepositionTempC > 0 ? minDepositionTempC : null,
      maxDepositionTempC: maxDepositionTempC && maxDepositionTempC > 0 ? maxDepositionTempC : null,
      hasExplicitPa: explicitPa.has(tool),
      layerHeightMm: number('layer_height', 0),
    };
  });
  const used = requirements.filter((r) => r.used);
  return used.length > 0 && used.every((r) => r.material) ? requirements : null;
}

function lightState(led) {
  if (Array.isArray(led?.color_data)) {
    return { on: led.color_data.some((px) => Array.isArray(px) && px.some((v) => v > 0)) };
  }
  if (num(led?.value) !== null) return { on: led.value > 0 };
  return { on: null };
}

function excludeObjects(excl) {
  if (!obj(excl)) return null;
  return {
    current: text(excl.current_object),
    excluded: Array.isArray(excl.excluded_objects)
      ? excl.excluded_objects.filter((n) => typeof n === 'string')
      : [],
  };
}

/**
 * Normalize a Moonraker `result` whose `status.print_stats.state` was already validated.
 * `payload` holds the public status fields; `sample` feeds the swap tracker and recorder.
 */
export function parseStatus(result, { nozzles = null, staleConfig = false } = {}) {
  const s = result.status;
  const ps = s.print_stats;
  const vsd = obj(s.virtual_sdcard) || {};
  const bed = obj(s.heater_bed) || {};
  const state = ps.state.trim();
  const activeName = s.toolhead?.extruder;
  const activeIdx = EXTRUDER_KEYS.indexOf(activeName);
  const fresh = parseNozzles(s.configfile);
  const bays = parseBays(s, fresh || nozzles, { staleConfig: !fresh && staleConfig });
  const heads = EXTRUDER_KEYS.map((key, idx) => {
    const e = obj(s[key]) || {};
    const target = round1(e.target);
    return {
      head: idx + 1,
      material: bays[idx].material || 'Unknown (confirm on printer)',
      colorHex: bays[idx].colorHex,
      tempC: round1(e.temperature),
      targetC: target,
      status:
        idx === activeIdx && state === 'printing'
          ? 'printing'
          : target !== null && target >= 50
            ? 'standby'
            : 'idle',
      usedGrams: null,
      spoolRemainingGrams: null,
      pressureAdvance: bays[idx].pressureAdvance,
      dock: bays[idx].dock,
      extruderOffset: bays[idx].extruderOffset,
      counters: bays[idx].counters,
    };
  });
  const filename = text(ps.filename) || '';
  // A layer the printer did not report is unknown, which is not the same as layer 0.
  const current = ps.info?.current_layer;
  const total = ps.info?.total_layer;
  const totalLayers = Number.isSafeInteger(total) && total >= 0 ? total : null;
  const layer = Number.isSafeInteger(current) && current >= 0 && (!totalLayers || current <= totalLayers)
    ? current : null;
  const eventTime = result.eventtime >= 0 ? num(result.eventtime) : null;
  const printS = num(ps.print_duration);
  const light = lightState(s['led cavity_led']);
  const [tmcX, tmcY] = [obj(s['tmc2240 stepper_x']), obj(s['tmc2240 stepper_y'])];
  // Only the TMC2240 figures are known to use 320 steps/mm. A U1 with other motor drivers (`mclib`)
  // has no such objects, so its origin stays unknown instead of being worked out from a guess.
  const corexyOrigin = computeTmcCoreXYOrigin(tmcX, tmcY);
  // One reading has no history: Sentinel owns the Layer-1 baseline, and the server adds the drift.
  const corexy = {
    driftStatus: tmcX && tmcY ? 'waiting' : 'unavailable',
    origin: corexyOrigin,
    homing: evaluatePreprintHomingPhase(s.homing_precise_corexy),
    tmcTempXC: num(tmcX?.temperature),
    tmcTempYC: num(tmcY?.temperature),
    driftMm: null,
    baselineOrigin: null,
  };
  const exception = mergeExceptions(obj(ps.exception), s.exception_manager?.exceptions);
  const reportedProgress = num(vsd.progress) ?? num(s.display_status?.progress);
  const progress = reportedProgress ?? 0;
  const payload = {
    jobName: filename ? path.posix.basename(filename) : '',
    state,
    layer,
    totalLayers,
    progressPct: Number((Math.max(0, Math.min(1, progress)) * 100).toFixed(1)),
    bedTempC: round1(bed.temperature),
    bedTargetC: round1(bed.target),
    cavityTempC: round1(s['temperature_sensor cavity']?.temperature),
    activeHead: activeIdx >= 0 ? activeIdx + 1 : null,
    eventTime,
    job: filename
      ? {
          file: path.posix.basename(filename),
          sizeBytes: num(vsd.file_size),
          positionBytes: num(vsd.file_position),
          printS: printS === null ? null : Math.round(printS),
          totalS: num(ps.total_duration) === null ? null : Math.round(ps.total_duration),
        }
      : null,
    heads,
    bays,
    light,
    objects: excludeObjects(s.exclude_object),
    corexy,
    dockSummary: summarizeDocks(bays),
    exceptions: listExceptions(exception),
  };
  const hwCounters = EXTRUDER_KEYS.map((key) => {
    const e = obj(s[key]);
    const ec = num(e?.error_count);
    const rc = num(e?.retry_count);
    const sc = num(e?.switch_count);
    if (ec === null && rc === null) return null;
    const out = {};
    if (sc !== null) out.switch_count = Math.trunc(sc);
    if (ec !== null) out.error_count = Math.trunc(ec);
    if (rc !== null) out.retry_count = Math.trunc(rc);
    return out;
  });
  const sample = {
    eventTime,
    state,
    file: filename,
    layer,
    totalLayers,
    head: activeIdx >= 0 ? activeIdx + 1 : null,
    activeExtruder: text(activeName),
    filamentUsed: num(ps.filament_used),
    extruderVelocity: num(s.motion_report?.live_extruder_velocity),
    printS,
    totalS: num(ps.total_duration),
    progressPct: reportedProgress === null ? null : payload.progressPct,
    fileSizeBytes: num(vsd.file_size),
    bedC: payload.bedTempC,
    cavityTempC: payload.cavityTempC,
    nozzleC: heads.map((h) => h.tempC),
    lightOn: light.on,
    hwCounters,
    exception,
    corexyOrigin,
    corexy,
  };
  return { payload, sample };
}

/**
 * Shared JSONL serializer for both disk Flight Recorder and Sentinel's in-memory run audit buffer.
 * Only Sentinel knows the registration state, so it passes that in.
 */
export function serializeTelemetryRow(sample, atIso, { registrationAlert = null, corexyDriftMm = null } = {}) {
  const row = {
    at: atIso,
    eventTime: sample.eventTime ?? null,
    filename: sample.file ? String(sample.file).replace(/\\/g, '/').replace(/^\/+/, '') : '',
    state: sample.state,
    layer: sample.layer ?? null,
    totalLayers: sample.totalLayers ?? 0,
    head: sample.head ?? null,
    active_extruder: sample.activeExtruder ?? (sample.head >= 1 && sample.head <= 4 ? EXTRUDER_KEYS[sample.head - 1] : null),
    progressPct: sample.progressPct ?? null,
    printS: sample.printS ?? null,
    total_duration: sample.totalS ?? sample.printS ?? null,
    filamentUsed: sample.filamentUsed ?? null,
    extruderVelocity: sample.extruderVelocity ?? null,
    bedC: sample.bedC ?? null,
    nozzleC: sample.nozzleC ?? [],
    lightOn: sample.lightOn ?? null,
    exception: sample.exception && typeof sample.exception === 'object' ? sample.exception : {},
    corexyOrigin: sample.corexyOrigin ?? null,
  };
  if (corexyDriftMm !== null) row.corexyDriftMm = corexyDriftMm;
  if (registrationAlert) row.registrationAlert = registrationAlert;
  if (Array.isArray(sample.hwCounters)) {
    for (let i = 0; i < 4; i += 1) {
      if (sample.hwCounters[i]) row[`e${i}`] = sample.hwCounters[i];
    }
  }
  return row;
}

function median(sorted) {
  const mid = sorted.length >> 1;
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

/**
 * Swap stopwatch. `activeToActiveS` runs from the last poll that saw the old head extruding
 * to the first poll that saw the new head extruding, in Klipper event time. Polling can only
 * lengthen that interval, by at most `plusMinusS` (the two bracketing poll gaps).
 */
export function createSwapTracker({ maxGapS = 2.5 } = {}) {
  let events = [];
  let count = 0;
  let prev = null;
  let head = null;
  let lastActive = null;
  let taint = null;
  let pending = null;
  let hasExtruded = false;

  function record(swap, activeToActiveS, reason, errorS = null) {
    count += 1;
    events.push({
      from: swap.from,
      to: swap.to,
      layer: swap.layer,
      activeToActiveS,
      dockToDockS: null,
      clean: !swap.taint,
      reason: swap.taint || reason,
      errorS,
    });
    if (events.length > MAX_SWAP_EVENTS) events.shift();
  }

  function reset() {
    events = [];
    count = 0;
    head = null;
    lastActive = null;
    taint = null;
    pending = null;
    hasExtruded = false;
  }

  function taintWith(reason) {
    taint ||= reason;
    if (pending) pending.taint ||= reason;
  }

  function update(sample) {
    // The host's polling cadence is not a measurement of printer movement.
    const now = sample.eventTime >= 0 ? num(sample.eventTime) : null;
    const active = ACTIVE_STATES.has(sample.state);
    const newJob =
      active &&
      prev !== null &&
      (sample.file !== prev.file ||
        !ACTIVE_STATES.has(prev.state) ||
        (sample.printS !== null && prev.printS !== null && sample.printS < prev.printS - 1));
    if (newJob) {
      const carried = ACTIVE_STATES.has(prev.state) ? pending : null;
      reset();
      if (carried) record({ ...carried, taint: 'job-change' }, null, null);
    }

    const gap = prev === null || newJob || now === null || prev.eventTime === null ? null : now - prev.eventTime;
    if (lastActive && lastActive.afterGap === null && gap !== null) lastActive.afterGap = gap;
    if (prev && !newJob && (gap === null || gap > maxGapS || gap <= 0)) {
      taintWith('poll-gap');
      // Nothing was seen across it, so no time measured over it is a time.
      if (pending) pending.gapped = true;
      if (lastActive) lastActive.gapped = true;
    }
    if (sample.state === 'paused') taintWith('pause');
    if (sample.state === 'error') taintWith('error');

    let swapStarted = null;
    if (!active) {
      if (pending) record(pending, null, sample.state === 'error' ? 'error' : 'job-ended');
      pending = null;
    } else if (sample.head !== null && head !== null && sample.head !== head) {
      // Tool picks and priming before the first layer are not part of the print.
      const counts = sample.totalLayers > 0 && sample.layer !== null ? sample.layer >= 1 : hasExtruded;
      if (counts) {
        if (pending) record(pending, null, 'no-extrusion');
        pending = {
          from: head,
          to: sample.head,
          layer: sample.layer,
          startedAt: now,
          start: lastActive?.head === head ? lastActive : null,
          taint,
        };
        swapStarted = { from: head, to: sample.head };
      }
    }
    if (sample.head !== null) head = sample.head;

    // A rise in filament_used across a head change may belong to the old head.
    const rose =
      prev !== null &&
      !newJob &&
      prev.head === sample.head &&
      sample.filamentUsed !== null &&
      prev.filamentUsed !== null &&
      sample.filamentUsed > prev.filamentUsed;
    if (sample.state === 'printing' && sample.head !== null && (sample.extruderVelocity > EXTRUDING_MM_S || rose)) {
      if (pending && sample.head === pending.to) {
        const { start } = pending;
        const measured = start && !pending.gapped && !start.gapped;
        record(
          pending,
          measured ? Number((now - start.t).toFixed(1)) : null,
          start ? null : 'no-baseline',
          measured ? (start.afterGap ?? 0) + (gap ?? 0) : null
        );
        pending = null;
      }
      hasExtruded = true;
      lastActive = { head: sample.head, t: now, afterGap: null };
      taint = null;
    }
    prev = { ...sample, eventTime: now };
    return { swapStarted };
  }

  const publicEvent = ({ errorS, ...event }) => event;

  function summary() {
    const timed = events.filter((e) => e.clean && e.activeToActiveS !== null);
    const sorted = timed.map((e) => e.activeToActiveS).sort((a, b) => a - b);
    return {
      count,
      timed: timed.length,
      medianS: sorted.length ? round1(median(sorted)) : null,
      minS: sorted.length ? sorted[0] : null,
      maxS: sorted.length ? sorted[sorted.length - 1] : null,
      plusMinusS: timed.length ? round1(Math.max(...timed.map((e) => e.errorS))) : null,
      last: events.length ? publicEvent(events[events.length - 1]) : null,
      events: events.slice(-100).map(publicEvent),
    };
  }

  /** True while a swap is open and worth polling quickly for. */
  function swapPending() {
    return Boolean(pending && prev?.state === 'printing' && prev.eventTime !== null &&
      pending.startedAt !== null && prev.eventTime - pending.startedAt < 60);
  }

  return { update, summary, swapPending };
}

export function nextPollDelayMs({ failures = 0, swapPending = false, state = '', feedMoving = false, watched = false } = {}) {
  if (failures > 0) return Math.min(30_000, 1000 * 2 ** Math.min(failures, 5));
  if (swapPending) return 250;
  if (ACTIVE_STATES.has(state) || feedMoving || watched) return 1000;
  return 4000;
}
