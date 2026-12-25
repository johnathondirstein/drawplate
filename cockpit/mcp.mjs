#!/usr/bin/env node
/**
 * Drawplate for Snapmaker U1: Zero-Dependency Stdio MCP Server (JSON-RPC 2.0).
 * Gives AI CAD/slicing agents deterministic pre-flight physics verification, safe patching,
 * .3mf conversion, bed, head and run solvers, and offline proofs over stdio. File access is opt-in.
 * No printer-control tools: the live snapshot only reads the Drawplate cockpit on this computer.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { callCliTool, CLI_TOOL_LIST, isCliTool } from './cli-tools.mjs';
import { createEngineRunner } from './engine-runner.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WORKER_PATH = path.join(__dirname, 'wasm-worker.mjs');
const MAX_LINE_BYTES = 16 * 1024 * 1024;
const WORKER_TIMEOUT_MS = 30_000;
const VALID_SAMPLES = new Set(['tpu-spike', 'clean-four-head', 'cold-heat']);

if (process.argv.some((a) => a.startsWith('--workspace='))) {
  throw new Error('Use --workspace <dir>, with a space.');
}
const workspaceFlag = process.argv.indexOf('--workspace');
if (workspaceFlag >= 0 && (!process.argv[workspaceFlag + 1] || process.argv[workspaceFlag + 1].startsWith('--'))) {
  throw new Error('--workspace requires a directory path.');
}
const root = workspaceFlag < 0 ? process.env.DRAWPLATE_MCP_OUT_DIR : process.argv[workspaceFlag + 1];
const workspace = root && path.resolve(root);
const workspaceStat = workspace && fs.lstatSync(workspace, { bigint: true });
const inputPath = { type: 'string', description: 'Existing file inside the configured workspace, up to 16 MiB.' };
const outputPath = { type: 'string', description: 'New file inside the configured workspace. Never overwrites.' };
const xy = { type: 'array', items: { type: 'number' }, minItems: 2, maxItems: 2 };
const heights = { type: 'array', items: { type: 'array', items: { type: 'number' } } };

function openArtifact(file, suffixes, flags) {
  if (!workspace) throw new Error('File access requires --workspace or DRAWPLATE_MCP_OUT_DIR.');
  const allowed = Array.isArray(suffixes) ? suffixes : [suffixes];
  if (typeof file !== 'string' || !allowed.some((s) => file.toLowerCase().endsWith(s)) ||
      file.includes('\0') || file.split(/[\\/]/).includes('..')) {
    throw new Error('Expected a workspace file ending in ' + allowed.join(' or ') + ' without traversal.');
  }
  const target = path.resolve(workspace, file);
  const relative = path.relative(workspace, target);
  if (!relative || relative.split(path.sep)[0] === '..' || path.isAbsolute(relative)) {
    throw new Error('File is outside the workspace.');
  }
  // Resolve one component at a time from a pinned working directory. No awaits
  // while cwd is changed. Recheck identity after entering each directory, so
  // swapping a checked parent for a symlink cannot redirect the final open.
  const cwd = process.cwd();
  let openedFd = null;
  try {
    for (const dir of [workspace, ...relative.split(path.sep).slice(0, -1)]) {
      const before = dir === workspace ? workspaceStat : fs.lstatSync(dir, { bigint: true });
      if (!before.isDirectory() || before.isSymbolicLink()) throw new Error('Expected a directory without symlinks.');
      process.chdir(dir);
      const after = fs.statSync('.', { bigint: true });
      if (after.dev !== before.dev || after.ino !== before.ino) throw new Error('Workspace directory changed.');
    }
    openedFd = fs.openSync(path.basename(target), flags, 0o600);
    return { fd: openedFd, target };
  } finally {
    try {
      process.chdir(cwd);
    } catch (restoreErr) {
      if (openedFd !== null) {
        try { fs.closeSync(openedFd); } catch {}
      }
      throw restoreErr;
    }
  }
}

function readArtifact(file, suffixes) {
  const flags = fs.constants;
  if (!flags.O_NOFOLLOW) throw new Error('This platform lacks symlink-safe file reads.');
  const { fd } = openArtifact(file, suffixes, flags.O_RDONLY | flags.O_NOFOLLOW | flags.O_NONBLOCK);
  try {
    const info = fs.fstatSync(fd);
    if (!info.isFile() || !info.size || info.size > MAX_LINE_BYTES) throw new Error('Expected a nonempty file up to 16 MiB.');
    const bytes = Buffer.alloc(info.size);
    let offset = 0;
    while (offset < bytes.length) {
      const count = fs.readSync(fd, bytes, offset, bytes.length - offset);
      if (!count) throw new Error('Input changed during read.');
      offset += count;
    }
    return bytes;
  } finally {
    fs.closeSync(fd);
  }
}

function writeArtifact(file, suffix, data) {
  if (file === undefined) return undefined;
  if (!data?.length || Buffer.byteLength(data) > 64 * 1024 * 1024) throw new Error('Expected output up to 64 MiB.');
  const { fd, target } = openArtifact(file, suffix, 'wx');
  try {
    fs.writeFileSync(fd, data);
  } finally {
    fs.closeSync(fd);
  }
  return target;
}

/** Refuses a bad output name before any work is done. Writing it checks everything again. */
function checkOutput(file) {
  if (!workspace) throw new Error('File access requires --workspace or DRAWPLATE_MCP_OUT_DIR.');
  if (typeof file !== 'string' || !file.toLowerCase().endsWith('.gcode')) throw new Error('"outputPath" must end in .gcode.');
}

const TOOLS = [
  {
    name: 'drawplate_verify_gcode',
    description:
      'Verify Snapmaker U1 .gcode or sliced .gcode.3mf physics (volumetric flow, thermal sequencing, bed/nozzle limits, travel collisions) and return a deterministic drawplate.receipt/v1.',
    inputSchema: {
      type: 'object',
      properties: {
        inputPath,
        gcode: { type: 'string', description: 'Raw G-code text to verify as an alternative to inputPath, base64_file, or sample.' },
        base64_file: { type: 'string', description: 'Base64-encoded .gcode or sliced .gcode.3mf bytes.' },
        plate: { type: 'integer', minimum: 1, description: 'Plate number as stored in the .gcode.3mf (default: the lowest one).' },
        sample: {
          type: 'string',
          enum: ['tpu-spike', 'clean-four-head', 'cold-heat'],
          description: 'Built-in Nozzle Caddy sample variant as an alternative to inputPath or gcode.',
        },
        preset: { type: 'string', description: 'Optional U1 preset (auto, u1-0.4-stock, u1-0.6-hardened).' },
        nozzleMm: { type: 'number', description: 'Optional nozzle diameter override (0.4 or 0.6).' },
        polymers: {
          type: 'array',
          items: { type: 'string' },
          minItems: 4,
          maxItems: 4,
          description: 'Optional 4-head polymer names, e.g. ["PLA","PETG","PLA","TPU"].',
        },
        allowFullBed: { type: 'boolean', description: 'Accept Layer 1 outside the flat heated core.' },
        allowHighSwaps: { type: 'boolean', description: 'Accept more than 60 head swaps.' },
      },
    },
  },
  {
    name: 'drawplate_patch_gcode',
    description:
      'Propose a G-code patch for .gcode or sliced .gcode.3mf (5% flow-margin feedrate clamp + safe M109 wait) and immediately re-verify into a new Flight-Check Receipt. Gives no patched file when the result does not pass, and says why.',
    inputSchema: {
      type: 'object',
      properties: {
        inputPath, outputPath,
        gcode: { type: 'string', description: 'Raw G-code text to inspect and patch as an alternative to inputPath, base64_file, or sample.' },
        base64_file: { type: 'string', description: 'Base64-encoded .gcode or sliced .gcode.3mf bytes.' },
        plate: { type: 'integer', minimum: 1, description: 'Plate number as stored in the .gcode.3mf (default: the lowest one).' },
        sample: {
          type: 'string',
          enum: ['tpu-spike', 'clean-four-head', 'cold-heat'],
          description: 'Built-in sample variant as an alternative to inputPath or gcode.',
        },
        preset: { type: 'string' },
        nozzleMm: { type: 'number' },
        polymers: {
          type: 'array',
          items: { type: 'string' },
          minItems: 4,
          maxItems: 4,
        },
        allowFullBed: { type: 'boolean', description: 'Accept Layer 1 outside the flat heated core.' },
        allowHighSwaps: { type: 'boolean', description: 'Accept more than 60 head swaps.' },
      },
    },
  },
  {
    name: 'drawplate_convert_3mf',
    description:
      'Convert a Bambu/MakerWorld .3mf or raw .stl (or built-in 4-head Nozzle Caddy sample) into a verified Snapmaker U1 .3mf with fidelity diff and a 6-panel visual X-ray PNG image block.',
    inputSchema: {
      type: 'object',
      properties: {
        inputPath, outputPath,
        polymers: { type: 'array', items: { type: 'string' }, minItems: 4, maxItems: 4 },
        base64_3mf: { type: 'string', description: 'Base64-encoded input .3mf or .stl bytes. Alternative to inputPath or useShowcase.' },
        base64_stl: { type: 'string', description: 'Base64-encoded input .stl bytes. Alternative to base64_3mf, inputPath, or useShowcase.' },
        useShowcase: { type: 'boolean', description: 'Convert the built-in 4-head Nozzle Caddy .3mf.' },
        nozzleMm: { type: 'number', description: 'Target U1 nozzle diameter (0.4 or 0.6). Left out, a project keeps the size it was saved for. The answer says which size was used and why.' },
        targetHead: { type: 'integer', minimum: 1, maximum: 4, description: 'Target U1 head (1..4) for raw .stl input (default 1).' },
        unitScale: { type: 'number', description: 'Optional scale multiplier for raw .stl input (e.g. 25.4 for inches to mm).' },
        preserveSourceLoadout: { type: 'boolean' },
        promoteZeroScarSupport: { type: 'boolean' },
        enableSupports: { type: 'boolean' },
      },
    },
  },
  {
    name: 'drawplate_run_proofs',
    description: 'Run the built-in 18-case deterministic physics, mutation-trap, and X-ray offline proof suite.',
    inputSchema: { type: 'object', properties: {} },
  },
  {
    name: 'drawplate_analyze_bed_topography',
    description:
      'Analyze a probed Snapmaker U1 bed mesh under a part footprint: relief, steepest slope, the flattest position in the safe zone, and whether an adaptive mesh covers the part. Reads nothing and moves nothing.',
    inputSchema: {
      type: 'object',
      required: ['mesh', 'footprint'],
      properties: {
        mesh: {
          type: 'object',
          description: 'Bed mesh in mm. Rows run front to back, values left to right.',
          required: ['profileName', 'meshMin', 'meshMax', 'points'],
          properties: {
            profileName: { type: 'string' },
            meshMin: xy,
            meshMax: xy,
            points: heights,
            activeProfileName: { type: 'string', description: 'Name of the adaptive mesh in use, if any.' },
            activeMin: xy,
            activeMax: xy,
            activePoints: heights,
            fadeEnd: { type: 'number', description: 'Klipper fade_end in mm. 0 means that fade is off.' },
          },
        },
        footprint: {
          type: 'object',
          description: 'Layer 1 bounds of the part on the plate, in mm.',
          required: ['minX', 'maxX', 'minY', 'maxY'],
          properties: {
            minX: { type: 'number' },
            maxX: { type: 'number' },
            minY: { type: 'number' },
            maxY: { type: 'number' },
            label: { type: 'string' },
          },
        },
      },
    },
  },
  {
    name: 'drawplate_translate_3mf_xy',
    description:
      'Move every part of an unsliced .3mf project by a distance in X and Y and save it as a new workspace file. Never overwrites. Slice the result again before printing.',
    inputSchema: {
      type: 'object',
      required: ['outputPath', 'dxMm', 'dyMm'],
      properties: {
        inputPath,
        base64_3mf: { type: 'string', description: 'Base64-encoded .3mf bytes. Alternative to inputPath.' },
        outputPath,
        dxMm: { type: 'number', minimum: -270, maximum: 270, description: 'Distance in X, in mm.' },
        dyMm: { type: 'number', minimum: -270, maximum: 270, description: 'Distance in Y, in mm.' },
      },
    },
  },
  {
    name: 'drawplate_evaluate_head_contract',
    description:
      'Compare what a sliced file needs per tool (T0 to T3) with what the four U1 heads hold, report mismatches, and find which of the 24 tool-to-head arrangements work.',
    inputSchema: {
      type: 'object',
      required: ['requirements', 'live'],
      properties: {
        requirements: {
          type: 'array',
          maxItems: 4,
          items: {
            type: 'object',
            required: ['toolIndex', 'used', 'material'],
            properties: {
              toolIndex: { type: 'integer', minimum: 0, maximum: 3 },
              used: { type: 'boolean' },
              material: { type: 'string' },
              nozzleMm: { type: 'number' },
              firstLayerTempC: { type: 'number' },
              minTempC: { type: 'number' },
              maxTempC: { type: 'number' },
              hasExplicitPa: { type: 'boolean', description: 'The file sets pressure advance for this tool.' },
              layerHeightMm: { type: 'number' },
            },
          },
        },
        live: {
          type: 'array',
          minItems: 4,
          maxItems: 4,
          description: 'All four heads, each exactly once.',
          items: {
            type: 'object',
            required: ['head', 'feedState'],
            properties: {
              head: { type: 'integer', minimum: 1, maximum: 4 },
              material: { type: 'string' },
              subType: { type: 'string' },
              nozzleMm: { type: 'number' },
              feedState: { type: 'string', enum: ['loaded', 'preloaded', 'moving', 'empty', 'error', 'unknown'] },
              filamentDetected: { type: 'boolean' },
              disableAuto: { type: 'boolean', description: 'The spool is fed directly, past the feeder.' },
              rfidPresent: { type: 'boolean' },
              rfidHotendMinC: { type: 'number' },
              rfidHotendMaxC: { type: 'number' },
              rfidFirstLayerC: { type: 'number', description: 'First layer temperature on the spool tag. A file more than 5 °C cooler gets a warning.' },
              pressureAdvance: { type: 'number' },
            },
          },
        },
      },
    },
  },
  {
    name: 'drawplate_audit_run',
    description:
      'Audit a finished print: bind its G-code to the recorded telemetry (and an optional peel receipt) in one tamper-evident drawplate.run-audit/v1 receipt.',
    inputSchema: {
      type: 'object',
      properties: {
        inputPath,
        gcode: { type: 'string', description: 'Raw G-code text. Alternative to inputPath, base64_file, or sample.' },
        base64_file: { type: 'string', description: 'Base64-encoded .gcode or sliced .gcode.3mf bytes.' },
        sample: { type: 'string', enum: ['tpu-spike', 'clean-four-head', 'cold-heat'] },
        plate: { type: 'integer', minimum: 1 },
        telemetryPath: { type: 'string', description: 'Flight recorder .jsonl file inside the workspace, up to 16 MiB.' },
        telemetry: { type: 'string', description: 'Telemetry as JSON Lines text. Alternative to telemetryPath.' },
        missingRows: {
          type: 'integer',
          minimum: 0,
          description: 'Readings the recorder dropped (omittedRows in the Sentinel status). With any missing, the audit is never VERIFIED.',
        },
        peelReceiptPath: { type: 'string', description: 'Optional Peel Lab receipt .json inside the workspace.' },
        preset: { type: 'string' },
        nozzleMm: { type: 'number' },
        polymers: { type: 'array', items: { type: 'string' }, minItems: 4, maxItems: 4 },
      },
    },
  },
  {
    name: 'drawplate_live_snapshot',
    description:
      'Read the current U1 status and hardware health from the Drawplate cockpit running on this computer (DRAWPLATE_PORT, default 7894). Read-only. Sends DRAWPLATE_RO_TOKEN when it is set. In demo mode the answer is labeled RECORDED_DEMO.',
    inputSchema: { type: 'object', properties: {} },
  },
  ...CLI_TOOL_LIST,
];

let stdinClosed = false;
let inflightLines = 0;
const engine = createEngineRunner({
  workerPath: WORKER_PATH,
  timeoutMs: WORKER_TIMEOUT_MS,
  timeoutMessage: 'Drawplate engine timed out after 30 s.',
  keepAlive: true,
});

/** Runs after every request line, so an idle worker cannot keep the process open. */
function maybeShutdown() {
  if (stdinClosed && inflightLines === 0 && engine.pendingCount() === 0) engine.terminate();
}

/** Every byte array here was read or decoded for one call, so the engine takes it over. */
async function callWorker(action, payload = {}) {
  return (await engine.run(action, payload, { disposable: true })).result;
}

async function resolveGcodeBytes(args) {
  const hasGcode = Object.prototype.hasOwnProperty.call(args, 'gcode') && args.gcode !== undefined;
  const hasBase64 = typeof args.base64_file === 'string' && args.base64_file.trim().length > 0;
  const hasSample = Object.prototype.hasOwnProperty.call(args, 'sample') && args.sample !== undefined;
  const hasPath = args.inputPath !== undefined;
  if ([hasPath, hasGcode, hasBase64, hasSample].filter(Boolean).length !== 1) {
    throw new Error('Provide exactly one input: inputPath (.gcode or .gcode.3mf), gcode, base64_file, or sample.');
  }
  if (hasPath) {
    return readArtifact(args.inputPath, ['.gcode', '.gcode.3mf']);
  }
  if (hasBase64) {
    return Buffer.from(args.base64_file, 'base64');
  }
  if (hasGcode) {
    if (typeof args.gcode !== 'string' || args.gcode.trim().length === 0) {
      throw new Error('"gcode" must be a non-empty string.');
    }
    return Buffer.from(args.gcode, 'utf8');
  }
  if (typeof args.sample !== 'string' || !VALID_SAMPLES.has(args.sample)) {
    throw new Error('Invalid "sample". Use "tpu-spike", "clean-four-head", or "cold-heat".');
  }
  return Buffer.from(await callWorker('sample', { variant: args.sample }), 'utf8');
}

function validatePolymers(raw) {
  if (raw === undefined) return undefined;
  if (!Array.isArray(raw) || raw.length !== 4 || !raw.every((p) => typeof p === 'string' && p.trim().length > 0)) {
    throw new Error('"polymers" must be an array of 4 non-empty filament names.');
  }
  return raw.map((p) => p.trim());
}

const isObject = (v) => Boolean(v) && typeof v === 'object' && !Array.isArray(v);

function telemetryBytes(args) {
  const hasText = typeof args.telemetry === 'string' && args.telemetry.trim().length > 0;
  if (hasText === (args.telemetryPath !== undefined)) {
    throw new Error('Provide exactly one of telemetryPath (.jsonl) or telemetry.');
  }
  return hasText ? Buffer.from(args.telemetry, 'utf8') : readArtifact(args.telemetryPath, '.jsonl');
}

/** Always this computer, always GET. Tool arguments cannot change where it connects. */
async function readCockpit(route) {
  const port = Number(process.env.DRAWPLATE_PORT || 7894);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('DRAWPLATE_PORT is not a valid port.');
  const token = (process.env.DRAWPLATE_RO_TOKEN || '').trim();
  let res;
  try {
    res = await fetch(`http://127.0.0.1:${port}${route}`, {
      method: 'GET',
      redirect: 'error',
      headers: token ? { Authorization: `Bearer ${token}` } : {},
      signal: AbortSignal.timeout(5000),
    });
  } catch {
    throw new Error(`No Drawplate cockpit answered on port ${port}. Start it with: node cockpit/server.mjs`);
  }
  const body = await res.json().catch(() => null);
  if (res.status === 401) {
    throw new Error('The cockpit needs a token. Set DRAWPLATE_RO_TOKEN to the value of its --ro-token.');
  }
  if (!res.ok || !body) throw new Error(`The cockpit answered HTTP ${res.status}${body?.error ? `: ${body.error}` : '.'}`);
  return body;
}

async function handleToolCall(name, args = {}) {
  if (!args || typeof args !== 'object' || Array.isArray(args)) {
    throw new Error('Tool arguments must be a JSON object.');
  }
  if (name === 'drawplate_verify_gcode') {
    const bytes = await resolveGcodeBytes(args);
    const out = await callWorker('verify', {
      bytes,
      plate: args.plate,
      preset: args.preset,
      nozzleMm: args.nozzleMm,
      polymers: validatePolymers(args.polymers),
      allowFullBed: args.allowFullBed,
      allowHighSwaps: args.allowHighSwaps,
    });
    return [{ type: 'text', text: JSON.stringify(out, null, 2) }];
  }
  if (name === 'drawplate_patch_gcode') {
    const bytes = await resolveGcodeBytes(args);
    const result = await callWorker('patch', {
      bytes,
      plate: args.plate,
      preset: args.preset,
      nozzleMm: args.nozzleMm,
      polymers: validatePolymers(args.polymers),
      allowFullBed: args.allowFullBed,
      allowHighSwaps: args.allowHighSwaps,
    });
    if (result.notFixed) {
      // No file, inline or on disk, that could be mistaken for a fixed one.
      if (args.outputPath !== undefined) result.outputPath = null;
      delete result.patchedGcode;
    } else if (args.outputPath !== undefined) {
      result.outputPath = writeArtifact(args.outputPath, '.gcode', result.patchedGcode);
      delete result.patchedGcode;
    }
    return [{ type: 'text', text: JSON.stringify(result, null, 2) }];
  }
  if (name === 'drawplate_convert_3mf') {
    const has3mf = typeof args.base64_3mf === 'string' && args.base64_3mf.trim().length > 0;
    const hasStl = typeof args.base64_stl === 'string' && args.base64_stl.trim().length > 0;
    const useShowcase = args.useShowcase === true;
    if ([has3mf, hasStl, useShowcase, args.inputPath !== undefined].filter(Boolean).length !== 1) {
      throw new Error('Choose one of base64_3mf, base64_stl, inputPath (.3mf or .stl), or useShowcase.');
    }
    const bytes = args.inputPath !== undefined ? readArtifact(args.inputPath, ['.3mf', '.stl'])
      : has3mf ? Buffer.from(args.base64_3mf, 'base64')
      : hasStl ? Buffer.from(args.base64_stl, 'base64') : null;
    const res = await callWorker('convert', {
      bytes,
      useShowcase,
      polymers: validatePolymers(args.polymers) ?? ['PLA', 'PETG', 'PLA', 'TPU'],
      nozzleMm: args.nozzleMm,
      targetHead: args.targetHead,
      unitScale: args.unitScale,
      preserveSourceLoadout: Boolean(args.preserveSourceLoadout),
      promoteZeroScarSupport: Boolean(args.promoteZeroScarSupport),
      enableSupports: Boolean(args.enableSupports),
      renderXray: true,
    });
    const summary = {
      outputPath: writeArtifact(args.outputPath, '.3mf', res.output3mf),
      nozzle: res.nozzle,
      report: res.report,
      output3mfBytes: res.output3mf ? res.output3mf.length : 0,
      xrayPngBytes: res.xrayPng ? res.xrayPng.length : 0,
    };
    const content = [{ type: 'text', text: JSON.stringify(summary, null, 2) }];
    if (res.xrayPng && res.xrayPng.length > 0) {
      content.push({
        type: 'image',
        data: Buffer.from(res.xrayPng).toString('base64'),
        mimeType: 'image/png',
      });
    }
    return content;
  }
  if (name === 'drawplate_run_proofs') {
    const out = await callWorker('proofs');
    return [{ type: 'text', text: JSON.stringify(out, null, 2) }];
  }
  if (name === 'drawplate_analyze_bed_topography') {
    if (!isObject(args.mesh) || !isObject(args.footprint)) throw new Error('Provide "mesh" and "footprint" objects.');
    const out = await callWorker('analyzeBedTopography', { mesh: args.mesh, footprint: args.footprint });
    return [{ type: 'text', text: JSON.stringify(out, null, 2) }];
  }
  if (name === 'drawplate_translate_3mf_xy') {
    const { dxMm, dyMm } = args;
    if (![dxMm, dyMm].every((d) => Number.isFinite(d) && Math.abs(d) <= 270)) {
      throw new Error('"dxMm" and "dyMm" must be numbers from -270 to 270.');
    }
    if (!workspace || args.outputPath === undefined) {
      throw new Error('Provide "outputPath", and start the server with --workspace or DRAWPLATE_MCP_OUT_DIR.');
    }
    const hasBase64 = typeof args.base64_3mf === 'string' && args.base64_3mf.trim().length > 0;
    if (hasBase64 === (args.inputPath !== undefined)) throw new Error('Provide exactly one of inputPath (.3mf) or base64_3mf.');
    const bytes = hasBase64 ? Buffer.from(args.base64_3mf, 'base64') : readArtifact(args.inputPath, '.3mf');
    const { output3mf } = await callWorker('translate3mfXy', { bytes, dxMm, dyMm });
    const summary = {
      outputPath: writeArtifact(args.outputPath, '.3mf', output3mf),
      output3mfBytes: output3mf.length,
      dxMm,
      dyMm,
      note: 'Slice this project again before printing.',
    };
    return [{ type: 'text', text: JSON.stringify(summary, null, 2) }];
  }
  if (name === 'drawplate_evaluate_head_contract') {
    if (!Array.isArray(args.requirements) || !Array.isArray(args.live)) {
      throw new Error('Provide "requirements" and "live" arrays.');
    }
    const out = await callWorker('evaluateHeadContract', { requirements: args.requirements, live: args.live });
    return [{ type: 'text', text: JSON.stringify(out, null, 2) }];
  }
  if (name === 'drawplate_audit_run') {
    const { missingRows } = args;
    if (missingRows !== undefined && !(Number.isSafeInteger(missingRows) && missingRows >= 0)) {
      throw new Error('"missingRows" must be a whole number, 0 or more.');
    }
    const telemetry = telemetryBytes(args);
    const capturedRows = telemetry.toString('utf8').split('\n').filter((row) => row.trim()).length;
    const out = await callWorker('audit-run', {
      bytes: await resolveGcodeBytes(args),
      telemetryBytes: telemetry,
      peelReceiptBytes: args.peelReceiptPath === undefined ? undefined : readArtifact(args.peelReceiptPath, '.json'),
      plate: args.plate,
      preset: args.preset,
      nozzleMm: args.nozzleMm,
      polymers: validatePolymers(args.polymers),
      coverage: missingRows === undefined ? undefined : { capturedRows, omittedRows: missingRows },
      // Inline input has no filename, so the auditor reports the job identity as unconfirmed.
      expectedFilename: args.inputPath === undefined ? undefined : path.basename(args.inputPath),
    });
    return [{ type: 'text', text: JSON.stringify(out, null, 2) }];
  }
  if (name === 'drawplate_live_snapshot') {
    const [status, hardwareHealth] = await Promise.all([
      readCockpit('/v1/printer/status'),
      readCockpit('/api/u1/hardware-health'),
    ]);
    return [{ type: 'text', text: JSON.stringify({ status, hardwareHealth }, null, 2) }];
  }
  if (isCliTool(name)) {
    const out = await callCliTool(name, args, { readInput: resolveGcodeBytes, readArtifact, writeArtifact, checkOutput });
    return [{ type: 'text', text: JSON.stringify(out, null, 2) }];
  }
  throw new Error(`Unknown tool: ${name}`);
}

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + '\n');
}

/**
 * Cuts a byte stream into lines at "\n", the only separator JSON-RPC over stdio has. JSON text may hold
 * a raw U+2028, which `readline` would also cut at. A line over `maxBytes` is reported once and then
 * skipped up to its end, so it never piles up in memory.
 */
function lineSplitter({ maxBytes, onLine, onTooLong }) {
  let parts = [];
  let size = 0;
  let skipping = false;
  const finish = () => {
    if (!skipping && size) onLine(Buffer.concat(parts, size).toString('utf8'));
    parts = [];
    size = 0;
    skipping = false;
  };
  const take = (piece) => {
    if (skipping || !piece.length) return;
    size += piece.length;
    if (size > maxBytes) {
      parts = [];
      skipping = true;
      onTooLong();
    } else {
      parts.push(piece);
    }
  };
  return {
    push(chunk) {
      let from = 0;
      for (let at = chunk.indexOf(10); at >= 0; at = chunk.indexOf(10, from)) {
        take(chunk.subarray(from, at));
        finish();
        from = at + 1;
      }
      take(chunk.subarray(from));
    },
    /** The last line may have no newline after it. */
    end: finish,
  };
}

async function handleLine(line) {
  const trimmed = line.trim();
  if (!trimmed) return;
  let req;
  try {
    req = JSON.parse(trimmed);
  } catch {
    send({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } });
    return;
  }
  if (!req || typeof req !== 'object' || Array.isArray(req)) {
    send({ jsonrpc: '2.0', id: null, error: { code: -32600, message: 'Invalid Request' } });
    return;
  }
  const { id, method, params } = req;
  if (id === undefined) return; // Notification
  inflightLines++;
  try {
    if (method === 'initialize') {
      send({
        jsonrpc: '2.0',
        id,
        result: {
          protocolVersion: '2024-11-05',
          capabilities: { tools: {} },
          serverInfo: { name: 'drawplate-u1-mcp', version: '0.1.0' },
        },
      });
      return;
    }
    if (method === 'ping') {
      send({ jsonrpc: '2.0', id, result: {} });
      return;
    }
    if (method === 'tools/list') {
      send({ jsonrpc: '2.0', id, result: { tools: TOOLS } });
      return;
    }
    if (method === 'tools/call') {
      try {
        const content = await handleToolCall(params?.name, params?.arguments || {});
        send({
          jsonrpc: '2.0',
          id,
          result: { content },
        });
      } catch (toolErr) {
        send({
          jsonrpc: '2.0',
          id,
          result: {
            isError: true,
            content: [{ type: 'text', text: toolErr instanceof Error ? toolErr.message : String(toolErr) }],
          },
        });
      }
      return;
    }
    send({ jsonrpc: '2.0', id, error: { code: -32601, message: `Method not found: ${method}` } });
  } catch (err) {
    send({
      jsonrpc: '2.0',
      id,
      error: { code: -32000, message: err instanceof Error ? err.message : String(err) },
    });
  } finally {
    inflightLines--;
    maybeShutdown();
  }
}

const lines = lineSplitter({
  maxBytes: MAX_LINE_BYTES,
  onLine: handleLine,
  onTooLong: () => send({ jsonrpc: '2.0', id: null, error: { code: -32600, message: 'Request exceeds 16 MiB limit' } }),
});
process.stdin.on('data', lines.push);
process.stdin.on('end', () => {
  lines.end();
  stdinClosed = true;
  maybeShutdown();
});
