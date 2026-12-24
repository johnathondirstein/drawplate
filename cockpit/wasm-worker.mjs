/**
 * Dedicated Node.js worker_threads WASM runner for Drawplate local HTTP API & MCP server.
 * Isolates heavy G-code / 3MF computation from the HTTP event loop so /v1/printer/status
 * stays responsive during large verifies. Zero npm dependencies.
 */
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { parentPort } from 'node:worker_threads';

import { ENGINE_MISSING, engineDirectory } from './engine-directory.mjs';
import {
  combineVerdict,
  createSettingLines,
  declaredHead,
  evaluateBedMesh,
  polymerFamily,
  settingLines,
  sliceSetupIssues,
  slicedHeadRequirements,
  slicedHeaders,
  wrongSpoolFindings,
} from './u1-telemetry.mjs';
import { listZip, ownsBuffer, packedBytes, release, unpack, unpackInPieces } from './zip.mjs';

let wasmModPromise = null;
/** The engine's own memory. It only ever grows, so its size is the most any job here has needed. */
let engineMemory = null;
async function getWasm() {
  if (!wasmModPromise) {
    wasmModPromise = (async () => {
      const pkgDir = engineDirectory();
      const jsPath = path.join(pkgDir, 'drawplate_wasm.js');
      if (!fs.existsSync(jsPath) || !fs.existsSync(path.join(pkgDir, 'drawplate_wasm_bg.wasm'))) {
        throw new Error(ENGINE_MISSING);
      }
      const jsUrl = pathToFileURL(jsPath).href;
      const wasmBytes = fs.readFileSync(path.join(pkgDir, 'drawplate_wasm_bg.wasm'));
      const mod = await import(jsUrl);
      engineMemory = (await mod.default({ module_or_path: wasmBytes }))?.memory ?? null;
      return mod;
    })().catch((err) => {
      wasmModPromise = null;
      throw err;
    });
  }
  return wasmModPromise;
}

function asBytes(input) {
  if (input instanceof Uint8Array) return input;
  if (Buffer.isBuffer(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  return new TextEncoder().encode(String(input ?? ''));
}

/** Buffers a reply can hand over instead of copying. */
const transferOf = (views) => [...new Set(views.filter(ownsBuffer).map((v) => v.buffer))];

const PROJECT_SETTINGS = 'metadata/project_settings.config';
/** Settings are small. Anything huge is not a settings file. */
const MAX_SETTINGS_BYTES = 4 * 1024 * 1024;

/** The settings text inside a project archive, or undefined when it has none. Throws on corrupt ZIP64. */
function projectSettings(bytes) {
  const entry = listZip(bytes)?.find(({ name }) => name.toLowerCase() === PROJECT_SETTINGS);
  if (!entry || entry.packedSize > MAX_SETTINGS_BYTES) return undefined;
  const packed = packedBytes(bytes, entry);
  return packed ? unpack(entry, packed, MAX_SETTINGS_BYTES)?.toString('utf8').replace(/^\uFEFF/, '') : undefined;
}

/** The nozzle a project was saved for: 0.4 or 0.6, null when it does not say, or the sizes it names. */
function projectNozzle(bytes) {
  let listed;
  try {
    const text = projectSettings(bytes);
    listed = text === undefined ? undefined : JSON.parse(text).nozzle_diameter;
  } catch {
    return { listed: 'unreadable settings' };
  }
  const sizes = [listed ?? []].flat().flatMap((v) => String(v).split(/[;,]/)).map((v) => v.trim()).filter(Boolean);
  if (!sizes.length) return { mm: null };
  const mm = [0.4, 0.6].find((size) => sizes.every((v) => Math.abs(Number(v) - size) < 0.01));
  return mm ? { mm } : { listed: sizes.join(', ') + ' mm' };
}

/**
 * The nozzle a conversion is made for. A size the caller names wins. Without one the project keeps its
 * own, because quietly turning a 0.6 mm project into a 0.4 mm one makes a wrong file that looks right.
 */
function convertNozzle(bytes, isStl, requested) {
  const project = isStl ? { mm: null } : projectNozzle(bytes);
  if (requested !== undefined && requested !== null) {
    const mm = Number(requested);
    const warning = project.mm && Math.abs(project.mm - mm) > 0.01
      ? `This project was saved for a ${project.mm} mm nozzle. It was converted for ${mm} mm, as asked.`
      : undefined;
    return { mm, source: 'requested', ...(warning ? { warning } : {}) };
  }
  if (project.listed) {
    throw new Error(`This project does not name one U1 nozzle size (${project.listed}). Choose 0.4 or 0.6 mm.`);
  }
  if (project.mm) return { mm: project.mm, source: 'project' };
  return {
    mm: 0.4,
    source: 'assumed',
    warning: 'The file does not say which nozzle it is for, so 0.4 mm was assumed. Choose 0.6 mm if your U1 has that.',
  };
}

/** A body that is neither an STL nor a ZIP gets named for what it is, not for the ZIP it is not. */
function refuseUnreadableModel(bytes) {
  if (bytes[0] === 0x50 && bytes[1] === 0x4b) return;
  const start = new TextDecoder().decode(bytes.subarray(0, 64)).replace(/^\uFEFF/, '').trimStart();
  throw new Error(
    /^solid\b/i.test(start)
      ? 'This is a text STL with no complete triangles. Export the model again, then send it.'
      : 'This is not a readable .3mf project or a complete STL model. Export the model again, then send it.'
  );
}

/** Newer exports may be missing from an older WASM build, so say how to get them. */
function engineExport(wasm, name) {
  if (typeof wasm[name] !== 'function') {
    throw new Error(`This engine build does not include ${name} yet. Rebuild the Drawplate WASM package.`);
  }
  return wasm[name];
}

/**
 * A head the file uses whose nozzle the printer has not confirmed can never count as matching.
 * Each such head is named with the size the file needs there.
 */
function addNozzleFindings(contract, requirements, liveHeads) {
  if (!Array.isArray(contract?.findings)) return { contract, note: null };
  const unconfirmed = [];
  for (const req of requirements) {
    if (!req.used) continue;
    const head = req.toolIndex + 1;
    const needed = req.nozzleMm;
    const actual = liveHeads.find((h) => h.head === head)?.nozzleMm ?? null;
    if (needed === null) {
      const detail = `The file does not give a nozzle size for Head ${head}. Check it in Snapmaker Orca.`;
      contract.findings.push({
        severity: 'warning', code: 'MISSING_FILE_NOZZLE', head, title: `Head ${head} size missing from file`, detail,
      });
      unconfirmed.push(detail);
      if (actual !== null) continue;
    }
    if (actual !== null && Math.abs(actual - needed) < 1e-6) continue;
    const size = needed === null ? 'a known nozzle size' : `a ${needed} mm nozzle`;
    const finding =
      actual === null
        ? {
            severity: 'warning',
            code: 'MISSING_LIVE_NOZZLE',
            head,
            title: `Head ${head} nozzle not reported`,
            detail: `The printer has not confirmed the nozzle on Head ${head}. This file needs ${size} there.`,
          }
        : {
            severity: 'error',
            code: 'NOZZLE_DIAMETER_MISMATCH',
            head,
            title: `Head ${head} nozzle differs`,
            detail: `Head ${head} has a ${actual} mm nozzle. This file needs ${size} there.`,
          };
    if (actual === null) unconfirmed.push(finding.detail);
    if (!contract.findings.some((f) => f.code === finding.code && f.head === head)) contract.findings.push(finding);
  }
  if (!unconfirmed.length) return { contract, note: null };
  // "Matches" cannot be claimed for heads nobody has measured. A "does not match" stays.
  for (const key of ['valid', 'currentValid']) if (contract[key] === true) contract[key] = null;
  const solver = contract.assignmentSolver;
  if (solver?.currentIdentityValid === true) {
    solver.currentIdentityValid = null;
    solver.summary = 'Confirm the nozzle size on every head the file uses.';
  }
  return { contract, note: unconfirmed.join(' ') };
}

/** The head contract is an extra, so an older engine or a bare file explains itself instead of failing. */
function headContract(wasm, lines, report, liveHeads, archive) {
  if (!liveHeads) return { headContract: null, headContractNote: 'The printer did not report all four heads.' };
  const requirements = slicedHeadRequirements(lines, report, archive);
  if (!requirements) {
    return { headContract: null, headContractNote: 'The file does not name a filament for every head it uses.' };
  }
  try {
    const evaluate = engineExport(wasm, 'evaluate_head_contract_json');
    const evaluated = JSON.parse(evaluate(JSON.stringify(requirements), JSON.stringify(liveHeads)));
    const { contract, note } = addNozzleFindings(evaluated, requirements, liveHeads);
    const engineMismatched = new Set(
      (contract.findings ?? [])
        .filter((f) => f?.code === 'MATERIAL_MISMATCH')
        .map((f) => f.head)
    );
    const extraWrong = wrongSpoolFindings(requirements, liveHeads).filter(
      (f) => !engineMismatched.has(f.head)
    );
    contract.findings?.push(...extraWrong);
    return { headContract: contract, headContractNote: note };
  } catch (err) {
    if (err instanceof WebAssembly.RuntimeError) throw err;
    return { headContract: null, headContractNote: err instanceof Error ? err.message : String(err) };
  }
}

/** The nozzle sizes the first `nozzle_diameter` header lists, one per head or one for all. */
function headerNozzles(text) {
  return (slicedHeaders(text).get('nozzle_diameter') ?? []).map((field) => {
    const size = Number(field);
    return Number.isFinite(size) && size > 0 ? size : null;
  });
}

/** 0.4 or 0.6 when every entry is that one size. */
const oneNozzle = (sizes) =>
  (sizes[0] === 0.4 || sizes[0] === 0.6) && sizes.every((size) => size === sizes[0]) ? sizes[0] : undefined;

/** Pass the original settings through, so the Rust reader can fill gaps
 * in a plate without turning the archive into a person's override. */
async function plateSettings(info, source, options) {
  const sourceArchive = {
    nozzlesMm: info.archiveNozzlesMm,
    polymers: info.archivePolymers,
    flowLimitsMm3S: info.archiveFlowLimitsMm3S,
  };
  const polymers = options.polymers || undefined;
  let nozzleMm = options.nozzleMm || undefined;
  if (polymers && !nozzleMm && !options.preset) {
    const listed = headerNozzles(await source.lines());
    nozzleMm = oneNozzle(listed.length ? listed : info.archiveNozzlesMm) ?? (await nozzleForMaterials(source));
  }
  return { preset: options.preset, nozzleMm, polymers, sourceArchive };
}

/**
 * A bay with no filament says nothing about its head, so the file's own filament stands there.
 * `unloadedHeads` are 1 to 4. A head the file does not name keeps what was sent.
 */
async function fillUnloadedHeads(source, polymers, unloadedHeads, archive) {
  if (!polymers || !unloadedHeads?.length) return polymers;
  const headers = slicedHeaders(await source.lines(), archive);
  const presets = headers.get('filament_settings_id') ?? [];
  return polymers.map((sent, i) => {
    const family = unloadedHeads.includes(i + 1) && polymerFamily(declaredHead(headers, i).material);
    if (!family) return sent;
    // The engine has its own limits for these presets, and only the family's for any other name.
    const preset = presets[i] ?? '';
    return /^(snapmaker|generic)\b/i.test(preset) && polymerFamily(preset) === family && !/\bcpe/i.test(preset)
      ? preset
      : family;
  });
}

/** Checks a person may wave through. Only a real `true` counts. */
const allowances = (payload) => ({
  allowFullBed: payload.allowFullBed === true || undefined,
  allowHighSwaps: payload.allowHighSwaps === true || undefined,
});

/** Left out or null means no plate was asked for. A 0 is a mistake, never "left out". */
function plateOption(plate) {
  if (plate !== undefined && plate !== null && !(Number.isInteger(plate) && plate > 0)) {
    throw new Error(`Invalid plate ${String(plate)}. Plate numbers are whole numbers starting at 1.`);
  }
  return plate ?? undefined;
}

/** A fallback loadout must never clear a conflict as an owner's explicit choice. */
function inferredMaterials(settings, payload, live = false) {
  if (!settings.polymers) return undefined;
  if (!payload.polymers) return 'archive';
  return live ? 'live' : payload.inferredMaterials;
}

/** One check by the engine. With `last`, the input is given back before the answer is unpacked. */
function check(wasm, bytes, options, last = false) {
  const json = wasm.verify_gcode_receipt_json(bytes, JSON.stringify(options));
  if (last) release(bytes);
  return JSON.parse(json);
}

/*
 * What a job reads. `lines` is the text of the settings in it, `check` verifies it, and `bytes` is the
 * G-code itself. A plate unpacks to many times the size of its archive, so only a job that changes or
 * audits the G-code takes a copy of it out of the engine.
 */

function looseSource(wasm, bytes) {
  let lines;
  return {
    bytes: () => bytes,
    lines: async () => (lines ??= settingLines(bytes)),
    check: (options, last) => check(wasm, bytes, options, last),
  };
}

/** The most one plate may unpack to here. The engine has the same limit, and refuses a larger one. */
const MAX_PLATE_BYTES = 256 * 1024 * 1024;

/**
 * The setting lines of a plate, read while it unpacks, so that they cost no copy of it. Undefined when
 * that does not work out. Every answer still waits for the engine, which checks the whole plate and its
 * checksum.
 */
async function streamedPlateLines(archive, { entryName, bytes }) {
  try {
    const entry = listZip(archive)?.find(({ name }) => name === entryName);
    const packed = entry?.size === bytes && bytes <= MAX_PLATE_BYTES ? packedBytes(archive, entry) : null;
    if (!packed) return undefined;
    const lines = createSettingLines();
    for await (const piece of unpackInPieces(entry, packed)) lines.push(piece);
    return lines.end();
  } catch {
    return undefined;
  }
}

function plateSource(wasm, archive, plate) {
  let lines;
  const bytes = () => wasm.extract_sliced_plate(archive, plate.entryName);
  return {
    bytes,
    async lines() {
      // A plate that cannot be streamed goes through the engine, which reads it or says what is wrong.
      lines ??= (await streamedPlateLines(archive, plate)) ?? settingLines(bytes());
      return lines;
    },
    // The engine finds the plate itself, along with the settings its archive gives.
    check: (options, last) => check(wasm, archive, { ...options, plate: plate.index }, last),
  };
}

/** What a sliced archive holds. Refuses one for another printer. `made` words that refusal. */
function inspectU1Archive(wasm, archive, made) {
  const info = JSON.parse(wasm.inspect_sliced_3mf(archive));
  if (!info.isU1Printer) {
    const model = info.printerModel ? ` (${info.printerModel})` : '';
    throw new Error(`Sliced .gcode.3mf ${made} another printer${model}, not Snapmaker U1.`);
  }
  const plates = info.plates || [];
  if (!plates.length) throw new Error('Sliced .gcode.3mf contains no readable G-code plates.');
  return { info, plates };
}

/**
 * A plate is asked for by the number stored in the archive, as in the engine. Archives can skip
 * numbers, so its place in the list means nothing.
 */
function findPlate(plates, number) {
  const plate = plates.find((p) => p.index === number);
  if (plate) return plate;
  throw new Error(`Plate ${number} not found. This archive has plate(s) ${plates.map((p) => p.index).join(', ')}.`);
}

async function resolveInput(wasm, rawBytes, payload, live = false) {
  // Checked for raw G-code too, which has no plates to look the number up in.
  const wantedPlate = plateOption(payload.plate);
  const bytes = asBytes(rawBytes);
  let source = looseSource(wasm, bytes);
  let settings = {
    preset: payload.preset || undefined,
    nozzleMm: payload.nozzleMm || undefined,
    polymers: payload.polymers || undefined,
  };
  let plateInfo = null;
  let unverifiedPlates = [];

  // Every archive starts with a P. Asking about anything else would copy it into the engine for nothing.
  if (bytes[0] === 0x50 && wasm.inspect_upload_kind(bytes) === 'sliced_3mf') {
    const { info, plates } = inspectU1Archive(wasm, bytes, 'was made for');
    // With no number, the lowest one is checked.
    const plate = findPlate(plates, wantedPlate ?? plates[0].index);
    source = plateSource(wasm, bytes, plate);
    plateInfo = { plate: plate.index, plateCount: plates.length, entryName: plate.entryName };
    unverifiedPlates = plates.map((p) => p.index).filter((index) => index !== plate.index);
    settings = await plateSettings(info, source, payload);
  }
  settings.polymers = await fillUnloadedHeads(source, settings.polymers, payload.unloadedHeads, settings.sourceArchive);
  if (settings.polymers && !settings.nozzleMm && !settings.preset) settings.nozzleMm = await nozzleForMaterials(source);
  // Only the run audit reads the job filename and its telemetry coverage.
  const options = {
    ...settings,
    inferredMaterials: inferredMaterials(settings, payload, live),
    ...allowances(payload),
    expectedFilename: payload.expectedFilename || undefined,
    coverage: payload.coverage || undefined,
  };
  return { source, options, plateInfo, unverifiedPlates, sourceArchive: settings.sourceArchive };
}

/** Materials were chosen without a nozzle size, so the file's own header supplies it, or the reason why not. */
async function nozzleForMaterials(source) {
  const sizes = headerNozzles(await source.lines());
  const size = oneNozzle(sizes);
  if (size) return size;
  const listed = sizes.map((mm, i) => `Head ${i + 1} ${mm === null ? 'unknown' : mm + ' mm'}`).join(', ');
  throw new Error(
    sizes.length
      ? `The file names these nozzles: ${listed}. Materials can be set here only for one size, 0.4 or 0.6 mm, so choose it.`
      : 'Neither the file nor its archive names the nozzle size for Heads 1 to 4. Choose 0.4 or 0.6 mm.'
  );
}

/** Advisories that leave a check unfinished. The engine lists others that do not. */
const UNFINISHED_CHECK_CODES = new Set([
  'UNSUPPORTED_NOZZLE_DIAMETER',
  'MISSING_MATERIAL',
  'UNKNOWN_POLYMER',
  'MATERIAL_HEADER_CONFLICT',
  'SUPPORT_SETTING_CONFLICT',
  'TOOL_HEAD_NOT_KNOWN',
  'FLOW_LIMIT_NOT_IN_FILE',
  'TOWER_CHECK_LIMITED',
]);

/** Every reason the check of a result could not be finished. None of them is a failed setting. */
function whyNotChecked({ advisories = [], unknownMacrosSeen = [] }) {
  const reasons = [];
  if (advisories.some((a) => a.code === 'MISSING_NOZZLE')) {
    reasons.push('The file does not say which nozzle it is for, so the result could not be checked. Send it again with the nozzle size, 0.4 or 0.6 mm.');
  }
  const unknown = [...new Set(unknownMacrosSeen)];
  if (unknown.length) {
    const more = unknown.length > 3 ? ` and ${unknown.length - 3} more` : '';
    reasons.push(`The file has a command Drawplate does not know (${unknown.slice(0, 3).join(', ')}${more}), so the result could not be fully checked.`);
  }
  reasons.push(...new Set(advisories.filter((a) => UNFINISHED_CHECK_CODES.has(a.code)).map((a) => a.detail)));
  return reasons.join(' ') || 'Drawplate could not finish checking the result.';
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
 * The browser SDK (web/public/sdk/drawplate.js) has the same function, and a test holds the two together.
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

/** Why a patch result must not be passed off as a fixed file, or undefined when it passes. */
function notFixed({ changed, changes, afterReport }) {
  if (afterReport?.verdict === 'PASS') return undefined;
  if (afterReport?.verdict === 'INCOMPLETE') return `No patched file was made. ${whyNotChecked(afterReport)}`;
  if (!changed) {
    return 'Nothing could be fixed automatically, so there is no patched file. Change the flagged settings in Snapmaker Orca and slice again.';
  }
  const lines = changes.length === 1 ? '1 change was' : `${changes.length} changes were`;
  return `${lines} possible, but the file still does not pass, so there is no patched file. Change the flagged settings in Snapmaker Orca and slice again.`;
}

/** Which plate of an archive was checked, and whether that was all of it. */
function withPlate(out, { plateInfo, unverifiedPlates }) {
  if (!plateInfo) return out;
  const partial = plateInfo.plateCount > 1;
  const scope = {
    plateIndex: plateInfo.plate,
    plateCount: plateInfo.plateCount,
    checkedScope: partial ? 'single_plate' : 'all_plates',
  };
  if (out.report && typeof out.report === 'object') {
    Object.assign(out.report, scope);
  }
  return Object.assign(out, {
    plateInfo,
    ...scope,
    checkedPlate: plateInfo.plate,
    totalPlates: plateInfo.plateCount,
    unverifiedPlates,
    ...(partial
      ? {
          plateScope: 'partial',
          scopeNote: `This covers Plate ${plateInfo.plate} only. Not checked: ${unverifiedPlates.map((n) => `Plate ${n}`).join(', ')}.`,
        }
      : {}),
  });
}

function sample(wasm, payload) {
  const variant = String(payload.variant || 'tpu-spike');
  if (variant !== 'nozzle-caddy-3mf') return { result: wasm.generate_showcase_gcode(variant) };
  const bytes = wasm.generate_showcase_3mf();
  return { result: bytes, moved: [bytes] };
}

async function verify(wasm, payload) {
  const input = await resolveInput(wasm, payload.bytes, payload);
  return { result: withPlate(input.source.check(input.options, true), input) };
}

async function patch(wasm, payload) {
  const input = await resolveInput(wasm, payload.bytes, payload);
  const gcode = input.source.bytes();
  if (input.plateInfo) release(payload.bytes);
  const json = wasm.suggest_safe_gcode_patch_json(gcode, JSON.stringify(input.options));
  release(gcode);
  const out = JSON.parse(json);
  if (input.sourceArchive) {
    const loose = withArchiveSettings(out.patchedGcode, input.sourceArchive);
    out.patchedGcode = loose.gcode;
    out.archiveSettingsAdded = loose.added;
    // The receipt has to be about the very bytes that are handed over, checked without the archive.
    const alone = await resolveInput(wasm, new TextEncoder().encode(loose.gcode), { ...payload, plate: undefined });
    const checked = alone.source.check(alone.options, true);
    out.afterReceipt = checked.receipt;
    out.afterReport = checked.report;
  }
  withPlate(out, input);
  out.notFixed = notFixed(out);
  // The engine's note speaks of settings to change, and an unfinished check has found none.
  if (out.afterReport?.verdict === 'INCOMPLETE') out.note = whyNotChecked(out.afterReport);
  return { result: out };
}

function convert(wasm, payload) {
  const bytes = payload.useShowcase ? wasm.generate_showcase_3mf() : asBytes(payload.bytes);
  const kind = payload.useShowcase ? 'project_3mf' : wasm.inspect_upload_kind(bytes);
  const isStl = kind === 'stl_binary' || kind === 'stl_ascii';
  if (!isStl) {
    refuseUnreadableModel(bytes);
    // The engine would ignore these for a project, so say so rather than hand back something else.
    if (payload.targetHead != null || payload.unitScale != null) {
      throw new Error('Choosing a head or a scale only works for .stl files. A .3mf project keeps its own, so leave them out.');
    }
  }
  if (isStl && payload.preserveSourceLoadout) {
    throw new Error('Keeping the source filament order only works for .3mf projects. An .stl file has none, so leave that option out.');
  }
  const nozzle = convertNozzle(bytes, isStl, payload.nozzleMm);
  const optsJson = JSON.stringify({
    nozzleMm: nozzle.mm,
    polymers: Array.isArray(payload.polymers) && payload.polymers.length === 4 ? payload.polymers : undefined,
    targetHead: payload.targetHead != null ? Number(payload.targetHead) : undefined,
    unitScale: payload.unitScale != null ? Number(payload.unitScale) : undefined,
    preserveSourceLoadout: Boolean(payload.preserveSourceLoadout),
    promoteZeroScarSupport: Boolean(payload.promoteZeroScarSupport),
    enableSupports: Boolean(payload.enableSupports),
    buddy: payload.buddy || 'auto',
    renderXray: payload.renderXray !== false,
  });
  const handle = isStl ? wasm.prepare_stl_for_u1(bytes, optsJson) : wasm.convert_and_inspect_3mf(bytes, optsJson);
  release(bytes);
  try {
    const report = JSON.parse(handle.reportJson());
    const output3mf = handle.take3mfBytes();
    const xrayPng = handle.takeXrayPng() || null;
    return { result: { report, nozzle, output3mf, xrayPng }, moved: [output3mf, xrayPng] };
  } finally {
    handle.free();
  }
}

function sanitize3mf(wasm, payload) {
  const bytes = asBytes(payload.bytes);
  const kind = wasm.inspect_upload_kind(bytes);
  if (kind !== 'project_3mf' && kind !== 'sliced_3mf') {
    throw new Error(`Expected a .3mf archive, got "${kind}".`);
  }
  // Never hand over the original bytes: they may carry post-processing scripts.
  if (typeof wasm.sanitize_project_3mf !== 'function') {
    throw new Error('WASM build lacks sanitize_project_3mf; handoff refused.');
  }
  const sanitized = wasm.sanitize_project_3mf(bytes);
  return { result: { kind, sanitized }, moved: [sanitized] };
}

async function verifyLive(wasm, payload) {
  const input = await resolveInput(wasm, payload.bytes, payload, true);
  // Read before the check, which gives the file back.
  const lines = payload.liveHeads ? await input.source.lines() : '';
  const out = withPlate(input.source.check(input.options, true), input);
  const bedMeshCheck = evaluateBedMesh(out.report?.layer1BoundsMm, payload.bedMesh || null);
  // Null heads mean "asked for, but the printer did not say", which can never pass.
  const heads =
    payload.liveHeads === undefined ? {} : headContract(wasm, lines, out.report, payload.liveHeads, input.sourceArchive);
  const staticVerdict = out.report?.verdict || 'INVALID';
  return {
    result: {
      ...out,
      // `report.verdict` and this are about the file alone. `verdict` is about this printer now.
      staticVerdict,
      bedMeshCheck,
      ...heads,
      verdict: combineVerdict(staticVerdict, bedMeshCheck, heads.headContract),
    },
  };
}

async function verifySlice(wasm, payload) {
  const wantedPlate = plateOption(payload.plate);
  const archiveBytes = asBytes(payload.bytes);
  if (wasm.inspect_upload_kind(archiveBytes) !== 'sliced_3mf') {
    throw new Error('Orca output is not a valid sliced .gcode.3mf archive.');
  }
  const { info, plates } = inspectU1Archive(wasm, archiveBytes, 'targets');
  // The whole archive is handed back, so without a plate number every plate is checked.
  const wanted = wantedPlate === undefined ? plates : [findPlate(plates, wantedPlate)];
  let patched = false;
  let finalArchive = archiveBytes;
  const checked = [];
  // One after the other: a patched plate goes into the archive that the next one is read from.
  for (const plate of wanted) {
    let source = plateSource(wasm, finalArchive, plate);
    const settings = await plateSettings(info, source, { nozzleMm: payload.nozzleMm, polymers: payload.polymers });
    settings.polymers = await fillUnloadedHeads(source, settings.polymers, payload.unloadedHeads, settings.sourceArchive);
    const options = { ...settings, inferredMaterials: inferredMaterials(settings, payload), ...allowances(payload) };
    let verified = source.check(options);

    if (payload.autoPatch && verified.report?.verdict === 'FAIL') {
      const gcode = source.bytes();
      const json = wasm.suggest_safe_gcode_patch_json(gcode, JSON.stringify(options));
      release(gcode);
      const patchRes = JSON.parse(json);
      if (patchRes.changed && patchRes.afterReport?.verdict === 'PASS' && typeof patchRes.patchedGcode === 'string') {
        const patchedBytes = new TextEncoder().encode(patchRes.patchedGcode);
        finalArchive = wasm.repack_sliced_plate(finalArchive, plate.entryName, patchedBytes);
        // Read the plate again from the repacked archive and re-verify final bytes!
        source = plateSource(wasm, finalArchive, plate);
        verified = source.check(options);
        patched = true;
      }
    }
    const bedMeshCheck = evaluateBedMesh(verified.report?.layer1BoundsMm, payload.bedMesh || null);
    const physicsVerdict = verified.report?.verdict || 'INVALID';
    // When no live U1 bed mesh is connected, local Slice & Verify still enforces U1_SAFE_PEI_BOUNDS
    // and preserves PASS instead of downgrading clean slices to INCOMPLETE.
    const fileAndBed =
      !payload.bedMesh && bedMeshCheck?.reason === 'missing-mesh'
        ? physicsVerdict
        : combineVerdict(physicsVerdict, bedMeshCheck);
    // Read the actual returned plate. A live or inferred policy in the
    // report cannot also stand in for what the file requested.
    const requirements = [];
    if (payload.inferredMaterials || payload.liveHeads !== undefined) {
      const headers = slicedHeaders(await source.lines(), settings.sourceArchive);
      verified.report?.heads?.forEach((head, i) => {
        if (head.used) requirements.push({ plate: plate.index, head: i + 1, ...declaredHead(headers, i) });
      });
    }
    const setupIssues = sliceSetupIssues(requirements, payload);
    const verdict = fileAndBed === 'PASS' && setupIssues.length ? 'INCOMPLETE' : fileAndBed;
    checked.push({ plate, verdict, verified, bedMeshCheck, setupIssues, requirements });
  }
  // The answer is the worst plate's, the first one of them when several tie.
  const severity = (verdict) => ({ PASS: 0, FAIL: 2, INVALID: 3 })[verdict] ?? 1;
  const worst = checked.reduce((a, b) => (severity(b.verdict) > severity(a.verdict) ? b : a));
  const scope = {
    plateIndex: worst.plate.index,
    plateCount: plates.length,
    checkedScope: checked.length === plates.length ? 'all_plates' : 'single_plate',
  };
  if (worst.verified.report && typeof worst.verified.report === 'object') {
    Object.assign(worst.verified.report, scope);
  }
  // An archive with a plate nobody checked is never handed back as passed.
  const output3mf = worst.verdict === 'PASS' && checked.length === plates.length ? finalArchive : null;
  return {
    result: {
      verdict: worst.verdict,
      receipt: worst.verified.receipt,
      report: worst.verified.report,
      bedMeshCheck: worst.bedMeshCheck,
      setupIssues: checked.flatMap((item) => item.setupIssues),
      requirements: checked.flatMap((item) => item.requirements),
      patched,
      output3mf,
      plateInfo: { plate: worst.plate.index, plateCount: plates.length, entryName: worst.plate.entryName },
      ...scope,
      interfacePlates: checked
        .filter(({ verified }) => verified.report?.featureExtrusion?.supportInterfaceProof)
        .map(({ plate }) => plate.index),
      plates: checked.map(({ plate, verdict, verified }) => ({
        plate: plate.index,
        entryName: plate.entryName,
        verdict,
        receiptId: verified.receipt?.receiptId ?? null,
      })),
    },
    moved: [output3mf],
  };
}

async function auditRun(wasm, payload) {
  // Not live by default: a caller's chosen filaments are a choice. The Sentinel, whose
  // filaments are read from the printer, says so with `inferredMaterials`.
  const { source, options, plateInfo } = await resolveInput(wasm, payload.bytes, payload);
  // The printer reports the size of the file it was sent, which for a plate taken out of a
  // .gcode.3mf is the archive's size and not the plate's.
  const containerBytes = plateInfo ? asBytes(payload.bytes).byteLength : payload.containerBytes;
  const gcode = source.bytes();
  if (plateInfo) release(payload.bytes);
  const telemetryBytes = asBytes(payload.telemetryBytes);
  const peelBytes = payload.peelReceiptBytes ? asBytes(payload.peelReceiptBytes) : undefined;
  const json = wasm.audit_print_run_json(gcode, telemetryBytes, peelBytes, JSON.stringify({ ...options, containerBytes }));
  release(gcode);
  return { result: JSON.parse(json) };
}

function analyzeBedTopography(wasm, payload) {
  const analyze = engineExport(wasm, 'analyze_bed_topography_json');
  return { result: JSON.parse(analyze(JSON.stringify(payload.mesh ?? null), JSON.stringify(payload.footprint ?? null))) };
}

function translate3mfXy(wasm, payload) {
  const translate = engineExport(wasm, 'translate_3mf_xy');
  const { dxMm, dyMm } = payload;
  if (!Number.isFinite(dxMm) || !Number.isFinite(dyMm)) {
    throw new Error('Provide finite X and Y distances in mm.');
  }
  const bytes = asBytes(payload.bytes);
  // Moving the model would leave the embedded toolpaths where they were.
  if (wasm.inspect_upload_kind(bytes) !== 'project_3mf') {
    throw new Error('Expected an unsliced .3mf project. Move the project, then slice it again.');
  }
  const output3mf = translate(bytes, dxMm, dyMm);
  return { result: { output3mf }, moved: [output3mf] };
}

function evaluateHeadContract(wasm, payload) {
  const evaluate = engineExport(wasm, 'evaluate_head_contract_json');
  return { result: JSON.parse(evaluate(JSON.stringify(payload.requirements ?? []), JSON.stringify(payload.live ?? []))) };
}

/** Each action answers with its `result`, and with the bytes in it that can be `moved` instead of copied. */
const ACTIONS = new Map(Object.entries({
  version: (wasm) => ({ result: wasm.api_version() }),
  proofs: (wasm) => ({ result: JSON.parse(wasm.run_offline_proofs_json()) }),
  sample,
  verify,
  patch,
  convert,
  'sanitize-3mf': sanitize3mf,
  'verify-live': verifyLive,
  'verify-slice': verifySlice,
  'audit-run': auditRun,
  analyzeBedTopography,
  translate3mfXy,
  evaluateHeadContract,
}));

parentPort.on('message', async (msg) => {
  const { id, action, payload = {} } = msg || {};
  const t0 = performance.now();
  const reply = (body, moved = []) => {
    const engineBytes = engineMemory?.buffer.byteLength ?? 0;
    parentPort.postMessage({ id, elapsedMs: performance.now() - t0, engineBytes, ...body }, transferOf(moved));
  };
  try {
    const wasm = await getWasm();
    const act = ACTIONS.get(action);
    if (!act) throw new Error(`Unknown engine action: ${action}`);
    const { result, moved } = await act(wasm, payload);
    reply({ ok: true, result }, moved);
  } catch (err) {
    reply({ ok: false, error: err instanceof Error ? err.message : String(err) });
  }
});
