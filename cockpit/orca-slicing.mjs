/**
 * What Slice & Verify needs around the Snapmaker Orca CLI: the installed U1 profiles, the few parts
 * of the .3mf zip it reads or rewrites, and a check of what Orca actually sliced.
 * Zero npm dependencies (Node.js 20+ built-ins only). Installed profiles are only ever read.
 */

import fs from 'node:fs';
import path from 'node:path';
import { crc32 } from 'node:zlib';
import { codedError as fail } from './http-util.mjs';
import { polymerFamily } from './u1-telemetry.mjs';
import { listZip, packedBytes, unpack } from './zip.mjs';

const MAX_ENTRY_BYTES = 256 * 1024 * 1024;
export const SETTINGS_ENTRY = 'Metadata/project_settings.config';

/** The area a U1 job may print in, and the smaller one a moved prime tower is placed inside. */
export const HEATED_CORE = Object.freeze([22, 24, 248, 248]);
export const TOWER_AREA = Object.freeze([28, 28, 242, 242]);
const TOWER_CLEARANCE_MM = 3;

const PROCESS_FOR = { 0.4: '0.20mm Standard', 0.6: '0.24mm Standard' };

/** The plate the U1 ships with. Its machine profiles name it only as a default, not as the choice. */
export const DEFAULT_BED_TYPE = 'Textured PEI Plate';
/** Plates whose temperatures are too low for PLA on the U1's textured sheet. */
const COLD_PLATES = new Set(['Cool Plate', 'Engineering Plate']);
const COLD_BED_C = 50;

/** What a project may ask for that the system process profile would otherwise replace. */
const PROJECT_PROCESS_KEYS = [
  'layer_height',
  'initial_layer_print_height',
  'enable_prime_tower',
  'prime_tower_width',
  'prime_tower_brim_width',
  'enable_support',
  'support_type',
  'support_top_z_distance',
  'support_bottom_z_distance',
  'support_interface_spacing',
  'wall_loops',
  'sparse_infill_density',
  'sparse_infill_pattern',
  'support_interface_filament',
  'support_filament',
  'enable_support_interface',
  'support_bottom_interface_spacing',
  'independent_support_layer_height',
  'support_threshold_angle',
  'wipe_tower_filament',
  'prime_tower_wall_extruder',
  'wipe_tower_no_sparse_layers',
  'wipe_tower_wall_type',
  'elefant_foot_compensation',
  'initial_layer_line_width',
  'brim_type',
  'brim_width',
  'brim_object_gap',
  'adaptive_layer_height',
  'flush_into_infill',
  'flush_into_support',
  'curr_bed_type',
];

/** Project choices checked against every plate, independently of the merged process profile. */
const PRINT_SETTINGS = [
  ['supportInterfaceSpeed', 'support_interface_speed', 'Support interface speed'],
  ['supportInterfaceTopLayers', 'support_interface_top_layers', 'Top interface layers'],
  ['supportInterfaceBottomLayers', 'support_interface_bottom_layers', 'Bottom interface layers'],
  ['topShellLayers', 'top_shell_layers', 'Top shell layers'],
  ['supportInterfacePattern', 'support_interface_pattern', 'Support interface pattern'],
  ['supportInterfaceLoopPattern', 'support_interface_loop_pattern', 'Support interface loops'],
  ['supportAngle', 'support_angle', 'Support direction'],
  ['supportInterfaceSpacing', 'support_interface_spacing', 'Top interface spacing'],
  ['supportBottomInterfaceSpacing', 'support_bottom_interface_spacing', 'Bottom interface spacing'],
  ['supportTopZDistance', 'support_top_z_distance', 'Top support gap'],
  ['supportBottomZDistance', 'support_bottom_z_distance', 'Bottom support gap'],
  ['printSequence', 'print_sequence', 'Print sequence'],
];

// Snapmaker Orca can silently replace an unknown pattern with "auto".
const INTERFACE_PATTERNS = new Set(['auto', 'rectilinear', 'rectilinear_interlaced', 'grid', 'concentric']);

const blank = (value) =>
  value === undefined ||
  value === null ||
  (Array.isArray(value) ? value.every(blank) : typeof value === 'string' && !value.trim());

/** A prime tower brim width of zero or more, or null when the value gives none. */
export function brimWidth(value) {
  const one = [value].flat()[0];
  const width = blank(one) ? NaN : Number(one);
  return Number.isFinite(width) && width >= 0 ? width : null;
}

// ---- Zip ------------------------------------------------------------------------------------------

/**
 * Entries of a zip archive by name, read from its central directory. Null when it is not a zip that can
 * be read. Their `data` are views into `bytes`.
 */
export function readZip(bytes) {
  let listed;
  try {
    listed = listZip(bytes);
  } catch {
    return null;
  }
  if (!listed) return null;
  const entries = new Map();
  for (const entry of listed) {
    const data = packedBytes(bytes, entry);
    if (!data) return null;
    const { name, method, crc, size } = entry;
    entries.set(name, { method, crc, size, data });
  }
  return entries;
}

export const entryBytes = (entry) => (entry ? unpack(entry, entry.data, MAX_ENTRY_BYTES) : null);

/** A new archive with one entry's content replaced (stored), every other entry as it was. */
export function replaceZipEntry(bytes, name, content) {
  const entries = readZip(bytes);
  if (!entries) throw fail(422, 'INVALID_3MF', `The .3mf is not a readable zip archive, so ${name} could not be replaced.`);
  entries.set(name,{ method: 0, crc: crc32(content), size: content.length, data: content });
  const local = [];
  const central = [];
  let offset = 0;
  for (const [entryName, entry] of entries) {
    const file = Buffer.from(entryName);
    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50, 0);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(0x0800, 6);
    header.writeUInt16LE(entry.method, 8);
    header.writeUInt32LE(entry.crc, 14);
    header.writeUInt32LE(entry.data.length, 18);
    header.writeUInt32LE(entry.size, 22);
    header.writeUInt16LE(file.length, 26);
    const record = Buffer.alloc(46);
    record.writeUInt32LE(0x02014b50, 0);
    record.writeUInt16LE(20, 4);
    record.writeUInt16LE(20, 6);
    header.copy(record, 8, 6, 26);
    record.writeUInt16LE(file.length, 28);
    record.writeUInt32LE(offset, 42);
    local.push(header, file, entry.data);
    central.push(record, file);
    offset += header.length + file.length + entry.data.length;
  }
  const directory = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(entries.size, 8);
  end.writeUInt16LE(entries.size, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, directory, end]);
}

/** The project's settings, or an empty object when the archive carries none that can be read. */
export function projectSettings(bytes) {
  try {
    const raw = entryBytes(readZip(bytes)?.get(SETTINGS_ENTRY));
    const parsed = raw ? JSON.parse(raw.toString('utf8')) : null;
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

const first = (value) => (Array.isArray(value) ? value[0] : value);

/** The same parser checks both the project and the final per-plate settings. */
function printSetting(key, value) {
  // Bambu Studio can store one speed per source slot. Orca's process accepts one value.
  const values = Array.isArray(value) ? value : [value];
  if (key !== 'support_interface_speed' && values.length !== 1) return null;
  const n = printScalar(key, values[0]);
  return n !== null && values.every((v) => printScalar(key, v) === n) ? n : null;
}

function printScalar(key, scalar) {
  if (typeof scalar !== 'string' && typeof scalar !== 'number') return null;
  const text = String(scalar).trim();
  if (key === 'print_sequence') return text === 'by layer' || text === 'by object' ? text : null;
  if (key === 'support_interface_pattern') return INTERFACE_PATTERNS.has(text) ? text : null;
  if (key === 'support_interface_loop_pattern') return /^[01]$/.test(text) ? Number(text) : null;
  if (key === 'support_interface_bottom_layers' && text === '-1') return -1;
  if (!(key.endsWith('_layers') ? /^\d+(?:\.0+)?$/ : /^\d+(?:\.\d+)?$/).test(text)) return null;
  const n = Number(text);
  const maximum = key === 'support_angle' ? 359 : 2_147_483_647;
  return n >= (key === 'support_interface_speed' ? 1 : 0) && n <= maximum ? n : null;
}

/** 0.4 or 0.6 when the project names that one size for every head, else null. */
export function projectNozzle(settings) {
  const listed = [settings.nozzle_diameter ?? []].flat().flatMap((v) => (typeof v === 'string' ? v.split(/[,;]/) : [v]));
  const sizes = new Set(listed.filter((v) => !blank(v)).map(Number));
  const [size] = sizes;
  return sizes.size === 1 && (size === 0.4 || size === 0.6) ? size : null;
}

// ---- Installed profiles ---------------------------------------------------------------------------

/** Where this Orca install keeps its Snapmaker system profiles, or null. */
export function findProfilesDir({ binaryPath, appBundlePath, env = process.env, existsSync = fs.existsSync } = {}) {
  const override = String(env?.DRAWPLATE_ORCA_PROFILES_DIR || '').trim();
  const beside = binaryPath ? path.dirname(binaryPath) : null;
  // Builds differ in how they spell the folder, and not every file system ignores case.
  const under = (...base) => ['Resources', 'resources'].map((folder) => path.join(...base, folder, 'profiles', 'Snapmaker'));
  return (
    [
      override,
      ...(appBundlePath ? under(appBundlePath, 'Contents') : []),
      ...(beside ? [...under(beside), ...under(beside, '..')] : []),
      beside && path.join(beside, '..', 'share', 'Snapmaker_Orca', 'profiles', 'Snapmaker'),
    ].find((dir) => dir && existsSync(path.join(dir, 'machine'))) || null
  );
}

/** One profile with everything it inherits, the child's own values winning. */
export function flattenProfile(dir, name) {
  const chain = [];
  const seen = new Set();
  for (let next = name; next; ) {
    if (seen.has(next) || chain.length > 16 || path.basename(next) !== next) {
      throw fail(503, 'SLICE_PROFILES_INCOMPLETE', `Snapmaker Orca's "${name}" profile inherits in a loop.`);
    }
    seen.add(next);
    let profile;
    try {
      // Snapmaker Orca 2.4.3 ships 0.20mm Standard @Snapmaker U1 (0.4 nozzle).json with a UTF-8 BOM.
      const raw = fs.readFileSync(path.join(dir, `${next}.json`), 'utf8').replace(/^\uFEFF/, '');
      profile = JSON.parse(raw);
    } catch {
      throw fail(503, 'SLICE_PROFILES_INCOMPLETE', `Snapmaker Orca's "${next}" profile is missing or unreadable.`);
    }
    chain.unshift(profile);
    next = profile.inherits;
  }
  const flat = Object.assign({}, ...chain);
  delete flat.inherits;
  return { ...flat, name, instantiation: 'true' };
}

/** The U1 machine and process profiles for one nozzle size, with the project's own requests on top. */
export function resolveSliceProfiles(profilesDir, nozzleMm, settings = {}) {
  if (!profilesDir) {
    throw fail(503, 'SLICE_PROFILES_NOT_FOUND', "Snapmaker Orca's U1 profiles were not found in this install, so nothing was sliced.");
  }
  const machine = flattenProfile(path.join(profilesDir, 'machine'), `Snapmaker U1 (${nozzleMm} nozzle)`);
  const processName = `${PROCESS_FOR[nozzleMm]} @Snapmaker U1 (${nozzleMm} nozzle)`;
  const asked = Object.fromEntries(
    PROJECT_PROCESS_KEYS.filter((key) => !blank(settings[key])).map((key) => [key, settings[key]])
  );
  for (const [, key, label] of PRINT_SETTINGS) {
    if (blank(settings[key])) continue;
    const value = printSetting(key, settings[key]);
    // Use the installed machine's normal XY limits, never limits supplied by the project.
    const overSpeed = key === 'support_interface_speed' &&
      [machine.machine_max_speed_x, machine.machine_max_speed_y].some((axis) => value > Number(first(axis)));
    if (value === null || overSpeed) {
      throw fail(422, 'INVALID_PRINT_SETTING', `Check “${label}” in Snapmaker Orca and save the project again.`);
    }
    asked[key] = String(value);
  }
  if (brimWidth(asked.prime_tower_brim_width) === null) delete asked.prime_tower_brim_width;
  return {
    machine,
    // A project that names no plate gets the U1's own. One that names another keeps it, and is audited.
    process: {
      ...flattenProfile(path.join(profilesDir, 'process'), processName),
      curr_bed_type: DEFAULT_BED_TYPE,
      ...asked,
    },
    asked,
  };
}

// ---- What Orca actually sliced --------------------------------------------------------------------

const round1 = (v) => Number(v.toFixed(1));

const emptyBox = () => ({ minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity });

function grow(box, x, y) {
  box.minX = Math.min(box.minX, x);
  box.minY = Math.min(box.minY, y);
  box.maxX = Math.max(box.maxX, x);
  box.maxY = Math.max(box.maxY, y);
}

/** Every millimetre along a move, as cells of a set. */
function mark(cells, x, y, toX, toY) {
  const steps = Math.max(1, Math.ceil(Math.hypot(toX - x, toY - y)));
  for (let i = 0; i <= steps; i += 1) {
    cells.add(`${Math.round(x + ((toX - x) * i) / steps)},${Math.round(y + ((toY - y) * i) / steps)}`);
  }
}

// Screen the deposited paths, not the whole rectangle around a tower. The object can
// fit beside a rounded corner of the brim. At most 0.2 mm between samples means two
// crossing lines share a grid corner. This is a proximity check, not a nozzle model.
function towerPathScreen() {
  const scale = 5;
  const side = 280 * scale + 2;
  const cells = new Uint32Array(side * side);
  return (layer, tower, x, y, u, v) => {
    if (!(x >= 0 && y >= 0 && u >= 0 && v >= 0 && x <= 280 && y <= 280 && u <= 280 && v <= 280)) return false;
    const steps = Math.max(1, Math.ceil(Math.hypot(u - x, v - y) * scale));
    const tag = (layer + 1) * 2 + Number(tower);
    const other = tag ^ 1;
    for (let i = 0; i <= steps; i++) {
      const column = Math.floor((x + (u - x) * i / steps) * scale);
      const row = Math.floor((y + (v - y) * i / steps) * scale);
      const a = row * side + column;
      const b = a + side;
      if (cells[a] === other || cells[a + 1] === other || cells[b] === other || cells[b + 1] === other) return true;
      cells[a] = cells[a + 1] = cells[b] = cells[b + 1] = tag;
    }
    return false;
  };
}

/** How far the skirt is drawn outside everything it goes round, or 0 without a skirt. */
function skirtMarginOf(skirt, inside) {
  if (!Number.isFinite(skirt.minX) || !Number.isFinite(inside.minX)) return 0;
  return round1(
    Math.max(0, inside.minX - skirt.minX, inside.minY - skirt.minY, skirt.maxX - inside.maxX, skirt.maxY - inside.maxY)
  );
}

/**
 * One pass over a sliced plate: the settings Orca recorded, whether it waited for bed and nozzle heat
 * before the first extrusion, the prime tower's extent, the Layer 1 skirt and where everything else
 * was laid down.
 */
export function readSlicedPlate(gcode) {
  const config = new Map();
  const tower = emptyBox();
  const skirt = emptyBox();
  /** What Layer 1 holds apart from the skirt, which is what the skirt goes round. */
  const enclosed = emptyBox();
  const occupied = new Set();
  const skirtCells = new Set();
  const tools = new Set();
  const screen = /; (?:WIPE_TOWER_START|FEATURE: ?Prime [Tt]ower)|;TYPE: ?Prime [Tt]ower/.test(gcode)
    ? towerPathScreen() : null;
  let towerConflict = false;
  let [x, y, e] = [0, 0, 0];
  let [relative, relativeE, inConfig, inTower] = [false, false, false, false];
  let [tool, layer] = [0, 0];
  let type = null;
  let bedWait = false;
  let nozzleWait = false;
  let bedTarget = null;
  let bedTempC = null;
  let heating = null;

  for (const line of gcode.split('\n')) {
    if (line.startsWith(';')) {
      if (inConfig) {
        const setting = /^; ([a-z0-9_]+) = (.*?)\s*$/.exec(line);
        if (setting) {
          const [, key, value] = setting;
          if (!config.has(key)) config.set(key, value);
          // Orca can repeat settings in different formats, e.g. a tower X of 15.000 then 15.
          else if (
            PRINT_SETTINGS.some(([, name]) => name === key) &&
            printSetting(key, config.get(key)) !== printSetting(key, value)
          ) config.set(key, null);
        }
        if (line.startsWith('; CONFIG_BLOCK_END')) inConfig = false;
      } else if (line.startsWith('; CONFIG_BLOCK_START')) inConfig = true;
      else if (line.startsWith(';TYPE:')) type = line.slice(6).trim();
      else if (line.startsWith('; FEATURE:')) type = line.slice(10).trim();
      else if (line.startsWith(';LAYER_CHANGE') || line.startsWith('; CHANGE_LAYER')) layer += 1;
      else if (line.startsWith('; WIPE_TOWER_START')) inTower = true;
      else if (line.startsWith('; WIPE_TOWER_END')) inTower = false;
      continue;
    }
    const code = line.split(';', 1)[0].trim();
    if (!code) continue;
    const word = (letter) => {
      const found = new RegExp(`(?:^|\\s)${letter}(-?\\d*\\.?\\d+)`).exec(code);
      return found ? Number(found[1]) : null;
    };
    const command = code.split(/\s+/, 1)[0];
    // `R` also waits, for cooling as well as heating.
    const target = () => word('S') ?? word('R');
    if (command === 'G90') relative = false;
    else if (command === 'G91') relative = true;
    else if (command === 'M82') relativeE = false;
    else if (command === 'M83') relativeE = true;
    else if (command === 'G92') e = word('E') ?? e;
    else if (command === 'M140' && target() > 0) bedTarget = target();
    else if (command === 'M190' && target() > 0) [bedWait, bedTarget] = [true, target()];
    else if (command === 'M109' && target() > 0) nozzleWait = true;
    else if (/^T[0-3]$/.test(command)) tool = Number(command[1]);
    if (!/^G[0-3]$/.test(command)) continue;

    const [nx, ny, ne] = [word('X'), word('Y'), word('E')];
    const toX = nx === null ? x : relative ? x + nx : nx;
    const toY = ny === null ? y : relative ? y + ny : ny;
    const extruded = ne === null ? 0 : relativeE || relative ? ne : ne - e;
    if (ne !== null) e = relativeE || relative ? e + ne : ne;
    if (extruded > 0 && (toX !== x || toY !== y)) {
      if (!heating) {
        heating = { bedWaitBeforeExtrusion: bedWait, nozzleWaitBeforeExtrusion: nozzleWait };
        bedTempC = bedTarget;
      }
      const towerMove = inTower || type === 'Prime tower' || type === 'Prime Tower';
      if (towerMove || (type && type !== 'Custom')) {
        tools.add(tool);
        const skirtMove = !towerMove && (type === 'Skirt' || type === 'Skirt/Brim');
        if (screen && !towerConflict && !skirtMove && (command === 'G0' || command === 'G1')) {
          towerConflict = screen(layer, towerMove, x, y, toX, toY);
        }
        if (layer <= 1) {
          const box = skirtMove ? skirt : enclosed;
          grow(box, x, y);
          grow(box, toX, toY);
          if (skirtMove) mark(skirtCells, x, y, toX, toY);
        }
        if (towerMove) {
          grow(tower, x, y);
          grow(tower, toX, toY);
        } else if (!skirtMove) mark(occupied, x, y, toX, toY);
      }
    }
    [x, y] = [toX, toY];
  }
  // Half a line width lies outside the path of its centre. The same figures as the engine's bead.
  const half = Number(config.get('nozzle_diameter')?.split(/[,;]/)[0]) >= 0.6 ? 0.55 : 0.4;
  const widened = (box) =>
    Number.isFinite(box.minX) ? [box.minX - half, box.minY - half, box.maxX + half, box.maxY + half].map(round1) : null;
  return {
    config,
    heating,
    bedTempC,
    tools,
    occupied,
    tower: widened(tower),
    towerConflict,
    skirt: widened(skirt),
    skirtCells,
    skirtMargin: skirtMarginOf(skirt, enclosed),
  };
}

/** The prime tower together with the skirt that is drawn round it, or null without a tower. */
export function towerFootprint({ tower, skirtMargin = 0 }) {
  if (!tower) return null;
  const [minX, minY, maxX, maxY] = tower;
  return [minX - skirtMargin, minY - skirtMargin, maxX + skirtMargin, maxY + skirtMargin].map(round1);
}

/** How far a box reaches past the heated core on each side, or null when it is inside. */
export function coreOverflow([minX, minY, maxX, maxY]) {
  const over = {
    left: round1(Math.max(0, HEATED_CORE[0] - minX)),
    front: round1(Math.max(0, HEATED_CORE[1] - minY)),
    right: round1(Math.max(0, maxX - HEATED_CORE[2])),
    back: round1(Math.max(0, maxY - HEATED_CORE[3])),
  };
  return Object.values(over).some((mm) => mm > 0) ? over : null;
}

/**
 * The nearest spot inside the tower area where a box of this size clears everything else by
 * `TOWER_CLEARANCE_MM`, as the distance to move it, or null when there is none.
 */
export function findTowerSpot([minX, minY, maxX, maxY], occupied) {
  const [left, front, right, back] = TOWER_AREA;
  const [width, depth] = [maxX - minX, maxY - minY];
  const spots = [];
  for (let x = left; x + width <= right; x += 2) {
    for (let y = front; y + depth <= back; y += 2) spots.push([(x - minX) ** 2 + (y - minY) ** 2, x, y]);
  }
  spots.sort((a, b) => a[0] - b[0]);
  const cells = [...occupied].map((cell) => cell.split(',').map(Number));
  for (const [, x, y] of spots) {
    const clear = !cells.some(
      ([cx, cy]) =>
        cx >= x - TOWER_CLEARANCE_MM &&
        cx <= x + width + TOWER_CLEARANCE_MM &&
        cy >= y - TOWER_CLEARANCE_MM &&
        cy <= y + depth + TOWER_CLEARANCE_MM
    );
    if (clear) return [round1(x - minX), round1(y - minY)];
  }
  return null;
}

/**
 * Where to move a plate's tower. Spots clear of the old skirt come first. The skirt is drawn again
 * round a moved tower, so a spot across the old one is better than none.
 */
export function findPlateTowerSpot(plate) {
  const box = towerFootprint(plate);
  const avoid = new Set([...plate.occupied, ...(plate.skirtCells ?? [])]);
  return findTowerSpot(box, avoid) ?? findTowerSpot(box, plate.occupied);
}

/** The plates of a sliced archive, each read by `readSlicedPlate`. */
export function readSlicedArchive(bytes) {
  const entries = readZip(bytes);
  if (!entries) return [];
  return [...entries.keys()]
    .map((name) => ({ name, plate: Number(/^Metadata\/plate_(\d+)\.gcode$/.exec(name)?.[1]) }))
    .filter((e) => e.plate > 0)
    .sort((a, b) => a.plate - b.plate)
    .map(({ name, plate }) => ({ plate, ...readSlicedPlate(entryBytes(entries.get(name))?.toString('utf8') ?? '') }));
}

export function describeBlocker(plate, bounds, over, withSkirt = false) {
  const sides = Object.entries(over)
    .filter(([, mm]) => mm > 0)
    .map(([side, mm]) => `${mm} mm past the ${side} edge`);
  return (
    `The prime tower on plate ${plate}${withSkirt ? ', with its skirt,' : ''} covers X ${bounds[0]} to ${bounds[2]} and Y ${bounds[1]} to ${bounds[3]} mm, ` +
    `${sides.join(' and ')} of the heated area (X ${HEATED_CORE[0]} to ${HEATED_CORE[2]}, Y ${HEATED_CORE[1]} to ${HEATED_CORE[3]}). ` +
    'No free spot was found for it. Move or remove parts in Snapmaker Orca to make room.'
  );
}

/**
 * Project settings with the tower of each plate in `moves` shifted by its [dx, dy]. Each plate has its
 * own position: one plate never takes another's. A position that nothing gives is never written.
 */
export function moveTowers(settings, plates, moves) {
  const count = Math.max(1, ...plates.map((p) => p.plate));
  const coordinate = (v) => (blank(v) ? NaN : Number(v));
  const next = { ...settings };
  for (const [axis, key] of ['wipe_tower_x', 'wipe_tower_y'].entries()) {
    const values = [settings[key] ?? []].flat();
    const positions = [];
    for (let i = 0; i < Math.max(count, values.length); i += 1) {
      const recorded = plates.find((p) => p.plate === i + 1)?.config.get(key)?.split(',') ?? [];
      const source = [values[i], recorded[i]].find((v) => Number.isFinite(coordinate(v)));
      // The list is positional, so it ends at the first plate nothing is known about.
      if (source === undefined) break;
      const move = moves.get(i + 1);
      positions.push(move ? (coordinate(source) + move[axis]).toFixed(3) : String(source));
    }
    if (positions.length) next[key] = positions;
  }
  return next;
}

const list = (value) => String(value ?? '').split(/[;,]/).map((v) => v.trim().replace(/^"|"$/g, '')).filter(Boolean);
const areaOf = (value) => {
  const points = (Array.isArray(value) ? value : list(value)).map((p) => String(p).split('x').map(Number));
  if (points.length < 3 || points.flat().some((n) => !Number.isFinite(n))) return null;
  const xs = points.map((p) => p[0]);
  const ys = points.map((p) => p[1]);
  return `${round1(Math.max(...xs) - Math.min(...xs))}x${round1(Math.max(...ys) - Math.min(...ys))}`;
};
const same = (a, b) =>
  !blank(a) && !blank(b) && Number.isFinite(Number(a)) && Number.isFinite(Number(b))
    ? Math.abs(Number(a) - Number(b)) < 1e-6
    : String(a) === String(b);

/** Settings the output has to have kept. A drift in a `critical` one blocks the result. */
const SETTING_CHECKS = [
  ['layerHeight', 'layer_height', true],
  ['firstLayerHeight', 'initial_layer_print_height', true],
  ['primeTowerBrimWidth', 'prime_tower_brim_width', true],
  ['enablePrimeTower', 'enable_prime_tower', true],
  ['enableSupport', 'enable_support', false],
  ['supportInterfaceFilament', 'support_interface_filament', true],
];

const sameMaterial = (a, b) =>
  (polymerFamily(a) ?? String(a).toUpperCase()) === (polymerFamily(b) ?? String(b).toUpperCase());

/** The filament list Orca recorded against the project's, and against the spools the caller named. */
function checkFilaments({ got, asked, chosen, tools }) {
  const keptProject = !asked.length || asked.join() === got.join();
  // Only tools that print are compared with the caller's spools: other slots lay nothing down.
  const slots = tools?.size ? [...tools] : got.map((_, i) => i);
  const matches =
    !chosen || (got.length > 0 && slots.every((i) => got[i] && chosen[i] && sameMaterial(got[i], chosen[i])));
  return { requested: (keptProject && chosen ? chosen : asked).join(','), ok: keptProject && matches };
}

/**
 * Requested against effective settings, per plate. A `critical` check that fails or cannot be read
 * means the output is not what a U1 should be sent, so it is never handed back as passed.
 */
export function auditEffectiveSettings({ plates, settings, profiles, nozzleMm, printerNozzleMm, polymers = null, interfacePlates = [] }) {
  const checks = [];
  const flag = settings.enable_support_interface;
  const contactOff = [false, 0, '0'].includes(Array.isArray(flag) && flag.length === 1 ? flag[0] : flag);
  const add = (id, plate, requested, effective, ok, critical = false, detail = undefined) =>
    checks.push({ id, plate, requested, effective, ok, critical, ...(detail ? { detail } : {}) });
  if (!plates.length) add('slicedOutput', null, 'readable plates', null, false, true);
  for (const { plate, config, heating, tower, tools, bedTempC } of plates) {
    const read = (key) => config.get(key) ?? null;
    const area = areaOf(read('printable_area'));
    add('printableArea', plate, areaOf(profiles.machine.printable_area), area, area !== null && area === areaOf(profiles.machine.printable_area), true);
    const sizes = [...new Set(list(read('nozzle_diameter')))];
    add('nozzleDiameter', plate, String(nozzleMm), sizes.join(',') || null, sizes.length === 1 && same(sizes[0], nozzleMm), true);
    const waits = heating ? heating.bedWaitBeforeExtrusion && heating.nozzleWaitBeforeExtrusion : null;
    add('heatingBeforeExtrusion', plate, 'bed and nozzle waits', heating, waits === true, true);

    const bed = read('curr_bed_type');
    const passedToOrca = first(profiles.process.curr_bed_type) ?? DEFAULT_BED_TYPE;
    const types = list(read('filament_type'));
    const coldForPla =
      COLD_PLATES.has(bed) && !(bedTempC >= COLD_BED_C) && (!types.length || types.some((t) => polymerFamily(t) === 'PLA'));
    const elsewhere =
      bed === DEFAULT_BED_TYPE
        ? undefined
        : `Sliced for ${bed ?? 'an unrecorded plate'}${bedTempC ? ` with the bed at ${bedTempC} C` : ''}, not the U1's ${DEFAULT_BED_TYPE}.`;
    add('currBedType', plate, DEFAULT_BED_TYPE, bed, !elsewhere, bed !== passedToOrca || coldForPla, elsewhere);

    for (const [id, key, critical] of SETTING_CHECKS) {
      // `profiles.process` already holds the project's own requests over the system profile.
      const requested = first(profiles.process[key]) ?? null;
      if (requested === null || (id === 'primeTowerBrimWidth' && !tower)) continue;
      // Orca's default for the interface filament is no request of anyone's.
      if (id === 'supportInterfaceFilament' && blank(settings[key])) continue;
      add(id, plate, requested, read(key), read(key) !== null && same(requested, read(key)), critical);
    }

    for (const [id, key] of PRINT_SETTINGS) {
      // A change to the inherited top gap is still worth disclosing, even without a request.
      const inherited = blank(settings[key]);
      if (inherited && (id !== 'supportTopZDistance' || blank(profiles.process[key]))) continue;
      const requested = printSetting(key, inherited ? profiles.process[key] : settings[key]);
      const effective = read(key);
      const ok = requested !== null && requested === printSetting(key, effective);
      add(id, plate, requested === null ? null : String(requested), effective, ok, !inherited);
    }

    // Orca 2.4.3 omits this switch from its footer and can emit contact layers even with it off.
    if (contactOff && interfacePlates.includes(plate)) {
      add('enableSupportInterface', plate, 'off', 'on', false, true,
        'The project turns off contact layers, but this plate still prints them. Check both interface layer counts in Snapmaker Orca.');
    }

    const asked = list([settings.filament_type ?? []].flat().join(';'));
    const chosen = polymers?.length ? polymers : null;
    if (asked.length || chosen) {
      const { requested, ok } = checkFilaments({ got: types, asked, chosen, tools });
      add('filamentMapping', plate, requested, types.join(',') || null, ok, true);
    }
  }
  if (printerNozzleMm) {
    add('printerNozzle', null, String(printerNozzleMm), String(nozzleMm), same(printerNozzleMm, nozzleMm), true);
  }
  const drift = checks.filter((c) => !c.ok);
  return {
    profiles: { machine: profiles.machine.name, process: profiles.process.name },
    ok: drift.length === 0,
    blocking: [...new Set(drift.filter((c) => c.critical).map((c) => c.id))],
    drift: [...new Set(drift.map((c) => c.id))],
    checks,
  };
}
