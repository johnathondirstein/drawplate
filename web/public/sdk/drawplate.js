/**
 * Drawplate Browser & Edge ESM SDK (zero upload, compiled Rust physics in WebAssembly).
 *
 * Usage:
 *   import { verify, patch, convert, sample, proofs } from '/sdk/drawplate.js';
 *   const gcode = await sample('tpu-spike');
 *   const { receipt, report } = await verify(gcode);
 */

const WASM_CACHE_KEY = '0.1.0-v14';
let wasmPromise = null;
let unusable = false;

async function engine() {
  if (!wasmPromise) {
    const load = (async () => {
      const wasmUrl = new URL(`../pkg/drawplate_wasm_bg.wasm?v=${WASM_CACHE_KEY}`, import.meta.url);
      // Both parts at once. The bindings await the binary, and report it if it fails.
      const binary = wasmUrl instanceof URL ? fetch(wasmUrl) : wasmUrl;
      if (binary instanceof Promise) binary.catch(() => {});
      const mod = await import(`../pkg/drawplate_wasm.js?v=${WASM_CACHE_KEY}`);
      await mod.default({ module_or_path: binary });
      return mod;
    })();
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('The file checker took too long to load.')), 30_000);
    });
    wasmPromise = Promise.race([load, timeout]).finally(() => clearTimeout(timer)).catch((err) => {
      wasmPromise = null;
      throw err;
    });
  }
  return wasmPromise;
}

// All calls into the engine are synchronous once loaded. A trap invalidates
// this module instance, including any callers already waiting for the same load.
async function run(read) {
  const wasm = await engine();
  if (unusable) throw new Error('The checker stopped. Reload this page to try again.');
  try {
    return read(wasm);
  } catch (error) {
    if (error instanceof WebAssembly.RuntimeError || error instanceof RangeError) unusable = true;
    throw error;
  }
}

function withHandle(handle, read) {
  let result;
  try {
    result = read();
  } catch (error) {
    try { handle.free(); } catch { unusable = true; }
    throw error;
  }
  handle.free();
  return result;
}

/** Packed or not, the most the engine takes. It has the same limit, in drawplate-3mf/src/zip.rs. */
const MOST_FILE_BYTES = 256 * 1024 * 1024;

// Callers own their buffers. Snapshot a view before yielding to the loader.
// Uint8Array(source) also copies a Node Buffer, whose slice() is a shared view.
function snapshot(input) {
  // Asked first, because a copy of a huge file can take all the memory a tab has.
  if ((input?.byteLength ?? input?.length ?? 0) > MOST_FILE_BYTES) {
    throw new RangeError('This file is over 256 MB, too large to check here. Check it with the command line: drawplate verify, then the file name.');
  }
  if (input instanceof Uint8Array) return new Uint8Array(input);
  if (input instanceof ArrayBuffer) return new Uint8Array(input.slice(0));
  return input;
}

function toBytes(input) {
  if (input instanceof Uint8Array) return input;
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  if (typeof input === 'string' || input === undefined || input === null) return new TextEncoder().encode(input ?? '');
  const kind = input.constructor?.name ?? typeof input;
  throw new TypeError(`Unsupported input type ${kind}. Pass a string, Uint8Array or ArrayBuffer.`);
}

export async function version() {
  return run((wasm) => {
    return wasm.api_version();
  });
}

export async function sample(variant = 'tpu-spike') {
  return run((wasm) => {
    if (variant === 'support-bridge-3mf') return wasm.generate_showcase_support_3mf();
    if (variant === 'nozzle-caddy-3mf') return wasm.generate_showcase_3mf();
    return wasm.generate_showcase_gcode(String(variant));
  });
}

// Left out or null means the default plate. A 0 is a mistake, never "left out".
function plateOption(plate) {
  if (plate !== undefined && plate !== null && !(Number.isInteger(plate) && plate > 0)) {
    throw new Error(`Invalid plate ${String(plate)}. Plate numbers are whole numbers starting at 1.`);
  }
  return plate ?? undefined;
}

// `allowFullBed` accepts Layer 1 outside the flat heated core, `allowHighSwaps` over 60 head swaps.
function checkOptions(options) {
  return JSON.stringify({
    preset: options.preset || undefined,
    nozzleMm: options.nozzleMm || undefined,
    polymers: options.polymers || undefined,
    inferredMaterials: options.inferredMaterials,
    sourceArchive: options.sourceArchive,
    plate: plateOption(options.plate),
    allowFullBed: options.allowFullBed === true || undefined,
    allowHighSwaps: options.allowHighSwaps === true || undefined,
  });
}

// The nozzle sizes the first filled-in `nozzle_diameter` header lists, one per head or one for all.
function headerNozzles(bytes) {
  const headers = /^[ \t]*;[ \t]*nozzle_diameter[ \t]*[=:](.*)$/gim;
  for (const [, value] of new TextDecoder().decode(bytes).matchAll(headers)) {
    const fields = value.split(/[;,]/).map((field) => field.trim().replace(/^"|"$/g, ''));
    // A line with every field blank says nothing. A single blank still belongs to a head:
    // removing it would move the next size to the wrong tool.
    if (!fields.some(Boolean)) continue;
    return fields.map((field) => {
      const size = Number(field);
      return Number.isFinite(size) && size > 0 ? size : null;
    });
  }
  return [];
}

// 0.4 or 0.6 when every entry is that one size.
const oneNozzle = (sizes) =>
  (sizes[0] === 0.4 || sizes[0] === 0.6) && sizes.every((size) => size === sizes[0]) ? sizes[0] : undefined;

function nozzleForMaterials(bytes) {
  const sizes = headerNozzles(bytes);
  const size = oneNozzle(sizes);
  if (size) return size;
  const listed = sizes.map((mm, i) => `Head ${i + 1} ${mm === null ? 'unknown' : mm + ' mm'}`).join(', ');
  throw new Error(
    sizes.length
      ? `The file names these nozzles: ${listed}. Materials can be set here only for one size, 0.4 or 0.6 mm, so choose it.`
      : 'Neither the file nor its archive names the nozzle size for Heads 1 to 4. Choose 0.4 or 0.6 mm.'
  );
}

/** Pass the original settings through, so the Rust reader can fill gaps
 * in a plate without turning the archive into a person's override. */
function plateSettings(info, gcode, options) {
  const sourceArchive = {
    nozzlesMm: info.archiveNozzlesMm,
    polymers: info.archivePolymers,
    flowLimitsMm3S: info.archiveFlowLimitsMm3S,
  };
  const polymers = options.polymers || undefined;
  let nozzleMm = options.nozzleMm || undefined;
  if (polymers && !nozzleMm && !options.preset) {
    const listed = headerNozzles(gcode);
    nozzleMm = oneNozzle(listed.length ? listed : info.archiveNozzlesMm) ?? nozzleForMaterials(gcode);
  }
  return { preset: options.preset, nozzleMm, polymers, sourceArchive };
}

// The G-code and options the engine is given: a .gcode.3mf is checked one plate at a time.
function checkInput(wasm, input, options) {
  const bytes = toBytes(input);
  if (wasm.inspect_upload_kind(bytes) !== 'sliced_3mf') {
    const needsNozzle = options.polymers && !options.nozzleMm && !options.preset;
    return {
      bytes,
      options: needsNozzle ? { ...options, nozzleMm: nozzleForMaterials(bytes) } : options,
      plate: null,
    };
  }
  const info = JSON.parse(wasm.inspect_sliced_3mf(bytes));
  if (!info.isU1Printer) {
    const model = info.printerModel ? ` (${info.printerModel})` : '';
    throw new Error(`Sliced .gcode.3mf was made for another printer${model}, not Snapmaker U1.`);
  }
  const index = plateOption(options.plate) ?? info.plates[0]?.index;
  const chosen = info.plates.find((p) => p.index === index);
  if (!chosen) {
    throw new Error(`Plate ${index} not found. This archive has plate(s) ${info.plates.map((p) => p.index).join(', ')}.`);
  }
  const gcode = wasm.extract_sliced_plate(bytes, chosen.entryName);
  return {
    bytes: gcode,
    options: { ...options, ...plateSettings(info, gcode, options), plate: undefined },
    plate: { plate: index, plateCount: info.plates.length, entryName: chosen.entryName },
    // The printer was sent the archive, so a run audit compares file sizes against this.
    containerBytes: bytes.byteLength,
  };
}

// Says which plate of an archive was checked, and whether that was all of it.
function withPlate(result, plate) {
  if (!plate) return result;
  const partial = plate.plateCount > 1;
  return Object.assign(result, {
    plateInfo: plate,
    plateIndex: plate.plate,
    plateCount: plate.plateCount,
    checkedScope: partial ? 'single_plate' : 'all_plates',
    ...(partial ? { plateScope: 'partial' } : {}),
  });
}

export async function verify(gcodeOrBytes, options = {}) {
  gcodeOrBytes = snapshot(gcodeOrBytes);
  options = structuredClone(options);
  return run((wasm) => {
    const input = checkInput(wasm, gcodeOrBytes, options);
    return withPlate(JSON.parse(wasm.verify_gcode_receipt_json(input.bytes, checkOptions(input.options))), input.plate);
  });
}

/** The settings a plate can leave to the archive around it. */
const ARCHIVE_SETTING_LINE =
  /^[^\S\n]*;[^\S\n]*(filament_type|filament_settings_id|nozzle_diameter|filament_max_volumetric_speed)[^\S\n]*[=:](.*)$/gim;
const FLOW_LIMIT_LINE = /^[^\S\n]*;[^\S\n]*filament_max_volumetric_speed[^\S\n]*[=:].*$/gim;

/**
 * A plate taken out of its archive loses the settings only the archive states, such as the flow limit of
 * each head (Snapmaker/OrcaSlicer#1068). This writes them into the G-code as comments, so the loose file
 * is checked the same way on its own. A value the G-code gives is never replaced. When the two disagree
 * on a flow limit, the archive describes another slice, so none of its limits are used.
 * The local server (cockpit/wasm-worker.mjs) has the same function, and a test holds the two together.
 */
function withArchiveSettings(gcode, archive) {
  const positive = (value) => (Number.isFinite(Number(value)) && Number(value) > 0 ? Number(value) : null);
  const inFile = { filament_type: [], filament_settings_id: [], nozzle_diameter: [], filament_max_volumetric_speed: [] };
  for (const [, key, value] of gcode.matchAll(ARCHIVE_SETTING_LINE)) {
    const fields = value.split(/[;,]/).map((field) => field.replaceAll('"', '').trim());
    // A line with every field blank says nothing.
    if (fields.some(Boolean)) inFile[key.toLowerCase()].push(fields);
  }
  const lines = new Map();
  if (!inFile.filament_type.length && !inFile.filament_settings_id.length && archive?.polymers?.some(Boolean)) {
    const names = archive.polymers.map((name) => `"${String(name).replace(/["\\\r\n]/g, '')}"`);
    lines.set('filament_type', `; filament_type = ${names.join(';')}`);
  }
  if (!inFile.nozzle_diameter.length && archive?.nozzlesMm?.length) {
    lines.set('nozzle_diameter', `; nozzle_diameter = ${archive.nozzlesMm.join(',')}`);
  }
  const limits = (archive?.flowLimitsMm3S ?? []).map(positive);
  const stated = limits.map((_, slot) =>
    inFile.filament_max_volumetric_speed.map((fields) => positive(fields[slot])).filter((value) => value !== null)
  );
  const agree = limits.every((limit, slot) => limit === null || stated[slot].every((value) => Math.abs(value - limit) <= 1e-6));
  if (agree && limits.some((limit, slot) => limit !== null && !stated[slot].length)) {
    const all = limits.map((limit, slot) => limit ?? stated[slot][0] ?? 'nil');
    lines.set('filament_max_volumetric_speed', `; filament_max_volumetric_speed = ${all.join(',')}`);
  }
  const added = [...lines.keys()];
  if (!added.length) return { gcode, added };

  // A full list stands where the short one was, so line numbers in the list of changes stay right.
  const flow = lines.get('filament_max_volumetric_speed');
  let text = gcode;
  if (flow && gcode.search(FLOW_LIMIT_LINE) >= 0) {
    text = gcode.replace(FLOW_LIMIT_LINE, flow);
    lines.delete('filament_max_volumetric_speed');
  }
  if (lines.size) {
    const newline = text.includes('\r\n') ? '\r\n' : '\n';
    const start = text.endsWith('\n') || !text ? '' : newline;
    text += start + [...lines.values()].map((line) => line + newline).join('');
  }
  return { gcode: text, added };
}

/**
 * Proposes a fixed copy. For a plate of a .gcode.3mf, `patchedGcode` is a loose file: the settings its
 * archive held are written into it, and `afterReceipt` is the receipt of exactly those bytes.
 */
export async function patch(gcodeOrBytes, options = {}) {
  gcodeOrBytes = snapshot(gcodeOrBytes);
  options = structuredClone(options);
  return run((wasm) => {
    const input = checkInput(wasm, gcodeOrBytes, options);
    const result = JSON.parse(wasm.suggest_safe_gcode_patch_json(input.bytes, checkOptions(input.options)));
    if (input.plate) {
      const loose = withArchiveSettings(result.patchedGcode, input.options.sourceArchive);
      result.patchedGcode = loose.gcode;
      result.archiveSettingsAdded = loose.added;
      const alone = checkInput(wasm, new TextEncoder().encode(loose.gcode), { ...options, plate: undefined });
      const checked = JSON.parse(wasm.verify_gcode_receipt_json(alone.bytes, checkOptions(alone.options)));
      result.afterReceipt = checked.receipt;
      result.afterReport = checked.report;
    }
    return withPlate(result, input.plate);
  });
}

// Binds a finished print's G-code and telemetry (JSONL), and optionally a peel receipt, into one audit.
export async function auditRun(gcodeOrBytes, telemetry, options = {}) {
  gcodeOrBytes = snapshot(gcodeOrBytes);
  telemetry = snapshot(telemetry);
  options = structuredClone(options);
  return run((wasm) => {
    const input = checkInput(wasm, gcodeOrBytes, options);
    const optsJson = JSON.stringify({
      ...JSON.parse(checkOptions(input.options)),
      expectedFilename: options.expectedFilename || undefined,
      // A caller who took the plate out of the archive can name the size that was sent.
      containerBytes: input.containerBytes ?? options.containerBytes,
      // The recorder's count of dropped telemetry rows. Without it a cut record reads as whole.
      coverage: options.coverage || undefined,
    });
    const peel = options.peelReceipt ? toBytes(options.peelReceipt) : undefined;
    return withPlate(JSON.parse(wasm.audit_print_run_json(input.bytes, toBytes(telemetry), peel, optsJson)), input.plate);
  });
}

const PROJECT_SETTINGS = 'metadata/project_settings.config';

// The settings text inside a project archive, or undefined when it has none. Throws on corrupt ZIP64.
async function projectSettings(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let end = bytes.length - 22;
  const stop = Math.max(0, end - 65535);
  while (end >= stop && view.getUint32(end, true) !== 0x06054b50) end--;
  if (end < 0 || end < stop) return undefined;
  let entries = view.getUint16(end + 10, true);
  let at = view.getUint32(end + 16, true);
  if (entries === 0xffff || at === 0xffffffff) {
    if (end < 20 || view.getUint32(end - 20, true) !== 0x07064b50) {
      throw new Error('unreadable ZIP64 archive');
    }
    const eocd64 = Number(view.getBigUint64(end - 12, true));
    if (!Number.isSafeInteger(eocd64) || eocd64 < 0 || eocd64 + 56 > bytes.length || view.getUint32(eocd64, true) !== 0x06064b50) {
      throw new Error('unreadable ZIP64 archive');
    }
    const total64 = view.getBigUint64(eocd64 + 32, true);
    const cd64 = view.getBigUint64(eocd64 + 48, true);
    if (total64 > BigInt(Number.MAX_SAFE_INTEGER) || cd64 > BigInt(bytes.length)) {
      throw new Error('unreadable ZIP64 archive');
    }
    entries = Number(total64);
    at = Number(cd64);
  }
  const decoder = new TextDecoder();
  for (let left = entries; left > 0 && at + 46 <= bytes.length; left--) {
    const nameLength = view.getUint16(at + 28, true);
    const extraLength = view.getUint16(at + 30, true);
    const commentLength = view.getUint16(at + 32, true);
    const nameEnd = at + 46 + nameLength;
    if (decoder.decode(bytes.subarray(at + 46, nameEnd)).toLowerCase() === PROJECT_SETTINGS) {
      let uncompressed = view.getUint32(at + 24, true);
      let size = view.getUint32(at + 20, true);
      let local = view.getUint32(at + 42, true);
      if (uncompressed === 0xffffffff || size === 0xffffffff || local === 0xffffffff) {
        let p = nameEnd;
        const extraEnd = Math.min(bytes.length, p + extraLength);
        while (p + 4 <= extraEnd) {
          const id = view.getUint16(p, true);
          const len = view.getUint16(p + 2, true);
          p += 4;
          if (id === 0x0001 && p + len <= extraEnd) {
            let q = p;
            if (uncompressed === 0xffffffff && q + 8 <= p + len) { uncompressed = Number(view.getBigUint64(q, true)); q += 8; }
            if (size === 0xffffffff && q + 8 <= p + len) { size = Number(view.getBigUint64(q, true)); q += 8; }
            if (local === 0xffffffff && q + 8 <= p + len) { local = Number(view.getBigUint64(q, true)); }
            break;
          }
          p += len;
        }
        if (uncompressed === 0xffffffff || size === 0xffffffff || local === 0xffffffff) {
          throw new Error('unreadable ZIP64 entry');
        }
      }
      // Settings are small. Anything huge is not a settings file.
      if (!Number.isSafeInteger(size) || !Number.isSafeInteger(local) || size > 4 * 1024 * 1024 || local + 30 > bytes.length) {
        return undefined;
      }
      const from = local + 30 + view.getUint16(local + 26, true) + view.getUint16(local + 28, true);
      const packed = bytes.slice(from, from + size);
      if (view.getUint16(at + 10, true) === 0) return decoder.decode(packed);
      const stream = new Blob([packed]).stream().pipeThrough(new DecompressionStream('deflate-raw'));
      return new Response(stream).text();
    }
    at = nameEnd + extraLength + commentLength;
  }
  return undefined;
}

// The nozzle a conversion is made for. A size the caller names wins. Without one the project keeps
// its own, because quietly turning a 0.6 mm project into a 0.4 mm one makes a wrong file that looks right.
async function convertNozzle(bytes, isStl, requested) {
  let mm;
  let listed;
  if (!isStl) {
    try {
      const text = await projectSettings(bytes);
      const raw = text === undefined ? undefined : JSON.parse(text.replace(/^\uFEFF/, '')).nozzle_diameter;
      const sizes = [raw ?? []].flat().flatMap((v) => String(v).split(/[;,]/)).map((v) => v.trim()).filter(Boolean);
      mm = sizes.length ? [0.4, 0.6].find((size) => sizes.every((v) => Math.abs(Number(v) - size) < 0.01)) : undefined;
      if (sizes.length && !mm) listed = sizes.join(', ') + ' mm';
    } catch {
      listed = 'unreadable settings';
    }
  }
  if (requested !== undefined && requested !== null) {
    return {
      mm: requested,
      source: 'requested',
      ...(mm && Math.abs(mm - requested) > 0.01
        ? { warning: `This project was saved for a ${mm} mm nozzle. It was converted for ${requested} mm, as asked.` }
        : {}),
    };
  }
  if (listed) throw new Error(`This project does not name one U1 nozzle size (${listed}). Choose 0.4 or 0.6 mm.`);
  if (mm) return { mm, source: 'project' };
  return {
    mm: 0.4,
    source: 'assumed',
    warning: 'The file does not say which nozzle it is for, so 0.4 mm was assumed. Choose 0.6 mm if your U1 has that.',
  };
}

// Splits an unsliced project into plates of compatible bed temperatures.
export async function split(input, options = {}) {
  input = snapshot(input);
  options = structuredClone(options);
  return run((wasm) => {
    const handle = wasm.analyze_and_split_3mf_plates(
      toBytes(input),
      JSON.stringify({ nozzleMm: options.nozzleMm || undefined, polymers: options.polymers || undefined }),
    );
    return withHandle(handle, () => {
      const report = JSON.parse(handle.reportJson());
      const plates = Array.from({ length: handle.plateCount() }, (_, i) => handle.takePlateBytes(i));
      return { report, plates };
    });
  });
}

// Moves every part of an unsliced project by (dxMm, dyMm). Slice the result again.
export async function move(input, dxMm, dyMm) {
  input = snapshot(input);
  return run((wasm) => {
    if (typeof wasm.translate_3mf_xy !== 'function') throw new Error('This engine build cannot move parts yet.');
    if (!Number.isFinite(dxMm) || !Number.isFinite(dyMm)) throw new Error('Provide finite X and Y distances in mm.');
    const bytes = toBytes(input);
    if (wasm.inspect_upload_kind(bytes) !== 'project_3mf') {
      throw new Error('Expected an unsliced .3mf project. Move the project, then slice it again.');
    }
    return { output3mf: wasm.translate_3mf_xy(bytes, dxMm, dyMm) };
  });
}

export async function inspectUpload(input) {
  input = snapshot(input);
  return run((wasm) => {
    return { kind: wasm.inspect_upload_kind(toBytes(input)) };
  });
}

export async function inspectSliced3mf(input) {
  input = snapshot(input);
  return run((wasm) => {
    return JSON.parse(wasm.inspect_sliced_3mf(toBytes(input)));
  });
}

export async function extractSlicedPlate(input, entryName) {
  input = snapshot(input);
  return run((wasm) => {
    const bytes = wasm.extract_sliced_plate(toBytes(input), entryName);
    return { gcode: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes) };
  });
}

export async function repackSlicedPlate(input, entryName, patchedGcode) {
  input = snapshot(input);
  patchedGcode = snapshot(patchedGcode);
  return run((wasm) => {
    const patched = typeof patchedGcode === 'string'
      ? new TextEncoder().encode(patchedGcode)
      : toBytes(patchedGcode);
    return { archiveBytes: wasm.repack_sliced_plate(toBytes(input), entryName, patched) };
  });
}

// `options.enableSupports` turns supports on. Results carry `scarClasses`, one entry per triangle.
export async function convertStl(input, options = {}) {
  input = snapshot(input);
  options = structuredClone(options);
  const nozzle = await convertNozzle(undefined, true, options.nozzleMm);
  return run((wasm) => {
    return { ...conversionResult(wasm.prepare_stl_for_u1(toBytes(input), JSON.stringify(options))), nozzle };
  });
}

// Converts a project, or an .stl, for the U1. `nozzle` in the result says which size it was made for and
// why. The built-in models are only used when asked for by name: { useShowcase } or { useSupportShowcase }.
export async function convert(input, options = {}) {
  input = snapshot(input);
  const { useShowcase, useSupportShowcase, ...rest } = structuredClone(options);
  const { bytes, isStl } = await run((wasm) => {
    if (useSupportShowcase) return { bytes: wasm.generate_showcase_support_3mf(), isStl: false };
    if (useShowcase) return { bytes: wasm.generate_showcase_3mf(), isStl: false };
    const given = toBytes(input);
    if (!given.byteLength) {
      throw new Error('There is no model to convert. Pass its bytes, or { useShowcase: true } for the built-in sample.');
    }
    return { bytes: given, isStl: wasm.inspect_upload_kind(given).startsWith('stl_') };
  });
  const nozzle = await convertNozzle(bytes, isStl, rest.nozzleMm);
  const settings = JSON.stringify({ ...rest, nozzleMm: nozzle.mm });
  return run((wasm) => ({
    ...conversionResult(isStl ? wasm.prepare_stl_for_u1(bytes, settings) : wasm.convert_and_inspect_3mf(bytes, settings)),
    nozzle,
  }));
}

function conversionResult(handle) {
  return withHandle(handle, () => {
    return {
      report: JSON.parse(handle.reportJson()),
      output3mf: handle.take3mfBytes(),
      meshPositions: handle.takeMeshPositions(),
      meshExtruders: handle.takeMeshExtruders(),
      scarClasses: handle.takeScarClasses?.() ?? new Uint8Array(0),
      xrayPng: handle.takeXrayPng() || null,
    };
  });
}

export async function proofs() {
  return run((wasm) => {
    return JSON.parse(wasm.run_offline_proofs_json());
  });
}

export const DrawplateSDK = { version, sample, verify, patch, auditRun, split, move, inspectUpload, inspectSliced3mf, extractSlicedPlate, repackSlicedPlate, convertStl, convert, proofs };
export default DrawplateSDK;
