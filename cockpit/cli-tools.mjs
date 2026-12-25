/**
 * MCP tools that ask the Drawplate command line program one question about a file.
 * Zero npm dependencies. Nothing here talks to a printer.
 *
 * - The program is started directly with a list of arguments. There is no shell to inject into, and
 *   every value is checked first, so none can be read as another option.
 * - It never sees a workspace path. It works on copies with fixed names in a private folder that is
 *   deleted afterwards, so it cannot follow a symlink or write over a file of yours.
 * - One runs at a time, with a time limit, an output limit and a limit on what an archive unpacks to.
 */
import { execFile } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { listZip } from './zip.mjs';

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const TIMEOUT_MS = 30_000;
const MAX_OUTPUT_BYTES = 32 * 1024 * 1024;
const BUILD_HINT =
  'Unpack a release drawplate binary beside cockpit/, build it with "cargo build --locked --release -p drawplate-cli", or set DRAWPLATE_CLI to the program.';
/** What the program's exit code says about the answer, so "not enough information" never reads as good. */
const OUTCOMES = { 0: 'GOOD', 1: 'PROBLEM_FOUND', 2: 'NOT_ENOUGH_INFORMATION' };

const text = (description) => ({ type: 'string', description });
const headNumber = { type: 'integer', minimum: 1, maximum: 4 };
const GCODE_INPUT = {
  inputPath: text('Existing .gcode or .gcode.3mf inside the configured workspace, up to 16 MiB.'),
  gcode: text('Raw G-code text. Alternative to inputPath, base64_file, or sample.'),
  base64_file: text('Base64-encoded .gcode or sliced .gcode.3mf bytes.'),
  sample: { type: 'string', enum: ['tpu-spike', 'clean-four-head', 'cold-heat'] },
};
const plate = { type: 'integer', minimum: 1, description: 'Plate number as stored in the .gcode.3mf. Required when the archive holds more than one plate.' };
const materials = {
  type: 'array',
  maxItems: 4,
  items: { type: ['string', 'null'] },
  description: 'Loaded filaments, Head 1 first. null leaves a head to what the file says.',
};

/* Values. Each returns the words for the command line, or throws a sentence that names the field. */

const given = (value) => value !== undefined && value !== null;
function number(name, value, min, max) {
  if (typeof value !== 'number' || !(value >= min && value <= max)) throw new Error(`"${name}" must be a number from ${min} to ${max}.`);
  return String(value);
}
function whole(name, value, min = 1, max = 4_294_967_295) {
  if (!Number.isInteger(value) || value < min || value > max) throw new Error(`"${name}" must be a whole number from ${min} to ${max}.`);
  return String(value);
}
function material(name, value) {
  // No comma, which would add a head, and no leading dash, which would start an option.
  if (typeof value !== 'string' || !/^[a-z0-9][a-z0-9 +._()/-]{0,63}$/i.test(value.trim())) {
    throw new Error(`"${name}" must be a filament name, such as "PETG".`);
  }
  return value.trim();
}
function heads(name, value, length) {
  if (!Array.isArray(value) || !value.length || value.length > 4 || (length && value.length !== length)) {
    throw new Error(`"${name}" must list ${length ?? '1 to 4'} heads, numbered 1 to 4.`);
  }
  return value.map((head) => whole(name, head, 1, 4)).join(',');
}
function loadout(value) {
  if (!Array.isArray(value) || !value.length || value.length > 4) throw new Error('"materials" must list up to 4 filaments.');
  return value.map((name) => (name === null ? '-' : material('materials', name))).join(',');
}
const option = (flag, value, read) => (given(value) ? [flag, read(value)] : []);
const flag = (name, word, value) => {
  if (given(value) && typeof value !== 'boolean') throw new Error(`"${name}" must be true or false.`);
  return value === true ? [word] : [];
};
const onPlate = (args) => option('--plate', args.plate, (v) => whole('plate', v));
const loaded = (args) => option('--materials', args.materials, loadout);

/**
 * The most an archive may unpack to for these tools, all its files together. On its own the program
 * takes up to 2 GB, which suits a person at a terminal and not a call an assistant makes.
 */
export const MAX_UNPACKED_BYTES = 256 * 1024 * 1024;

/**
 * What the file list of a zip says its files unpack to, or null when the list cannot be read. The
 * program refuses an archive that holds more than its list says, so the list is enough here.
 */
export function unpackedSize(zip) {
  try {
    return listZip(zip)?.reduce((total, { size }) => total + size, 0) ?? null;
  } catch {
    return null;
  }
}

function refuseLargeArchive(name, bytes) {
  if (!bytes.subarray(0, 4).equals(Buffer.from('PK\x03\x04'))) return;
  const total = unpackedSize(bytes);
  if (total === null) throw new Error(`The file list of ${name} cannot be read, so it was not opened. Export it again.`);
  if (total > MAX_UNPACKED_BYTES) {
    const mb = (size) => Math.ceil(size / 1024 / 1024);
    throw new Error(
      `${name} unpacks to ${mb(total)} MB, and the limit here is ${mb(MAX_UNPACKED_BYTES)} MB. ` +
        'Check it with the command line program instead.'
    );
  }
}

/** JSON handed to the program as a file. */
function jsonFile(name, value) {
  const json = JSON.stringify(value);
  if (json.length > 16 * 1024 * 1024) throw new Error(`"${name}" is over 16 MiB.`);
  return json;
}

/**
 * Each tool: its command, what it takes, and how its arguments become words and files. `files` are
 * extra inputs, and `out` names the one file the program may make.
 */
const TOOLS = {
  drawplate_surface_promise: {
    command: 'surface-promise',
    description:
      'Check what a sliced print puts under its overhangs: the release filament, its coverage and spacing. Needs at least one promise to check. Reads only.',
    properties: {
      ...GCODE_INPUT, plate, materials,
      interfaceMaterial: text('Filament that must sit under the overhangs, e.g. "PETG".'),
      forbiddenMaterial: text('Filament that must not. Needs interfaceMaterial.'),
      minCoverage: { type: 'number', minimum: 0.01, maximum: 1, description: 'Share that must be covered (default 0.9). Needs interfaceMaterial.' },
      layer: { type: 'integer', minimum: 1, description: 'Only judge this layer. Needs interfaceMaterial.' },
      supportHeads: { type: 'array', items: headNumber, description: 'Heads that may print supports only, never the model.' },
      minDotMm: { type: 'number', minimum: 0.01, maximum: 1000, description: 'Shortest useful contact patch, in mm.' },
      maxGapMm: { type: 'number', minimum: 0, maximum: 5, description: 'Largest gap between support and model, in mm.' },
      minFill: { type: 'number', minimum: 0.01, maximum: 1, description: 'Smallest contact fill (default 0.85). Needs maxGapMm.' },
    },
    words: (args) => [
      ...option('--interface', args.interfaceMaterial, (v) => material('interfaceMaterial', v)),
      ...option('--forbid', args.forbiddenMaterial, (v) => material('forbiddenMaterial', v)),
      ...option('--min-coverage', args.minCoverage, (v) => number('minCoverage', v, 0.01, 1)),
      ...option('--layer', args.layer, (v) => whole('layer', v)),
      ...option('--support-heads', args.supportHeads, (v) => heads('supportHeads', v)),
      ...option('--min-dot', args.minDotMm, (v) => number('minDotMm', v, 0.01, 1000)),
      ...option('--max-gap', args.maxGapMm, (v) => number('maxGapMm', v, 0, 5)),
      ...option('--min-fill', args.minFill, (v) => number('minFill', v, 0.01, 1)),
      ...loaded(args), ...onPlate(args),
    ],
  },
  drawplate_swap_bill: {
    command: 'swap-bill',
    description:
      'Count what the head changes in a sliced print cost, per head: changes, plastic and prime tower. Times are estimates unless you give a measured swapSeconds. Reads only.',
    properties: {
      ...GCODE_INPUT, plate, materials,
      swapSeconds: { type: 'number', minimum: 0, maximum: 3600, description: 'Seconds one head change takes on your U1, if you measured it.' },
    },
    words: (args) => [...option('--swap-seconds', args.swapSeconds, (v) => number('swapSeconds', v, 0, 3600)), ...loaded(args), ...onPlate(args)],
  },
  drawplate_passport: {
    command: 'passport',
    description: 'Check that a sliced .gcode.3mf package is sound: its directory, plates, checksums and settings. Reads only, and repairs nothing.',
    properties: { inputPath: text('Existing .gcode.3mf inside the configured workspace, up to 16 MiB.'), base64_file: GCODE_INPUT.base64_file },
    archiveOnly: true,
    words: () => [],
  },
  drawplate_asked_vs_got: {
    command: 'asked-vs-got',
    description:
      'Compare the settings a project asked for with what the sliced file really does: heads, temperatures, layer heights and supports. It also lists what it could not check. Reads only.',
    properties: { ...GCODE_INPUT, projectPath: text('The project .3mf it was sliced from, inside the workspace. A .gcode.3mf can carry its own.') },
    files: (args, { readArtifact }) => (given(args.projectPath) ? { 'asked.3mf': readArtifact(args.projectPath, '.3mf') } : {}),
    words: (args) => (given(args.projectPath) ? ['--project', 'asked.3mf'] : []),
  },
  drawplate_fit_check: {
    command: 'fit-check',
    description:
      'Compare sliced G-code paths against a 3MF mesh to catch tight holes, thin walls, lost small features and shifted paint before printing. Software-proven path-vs-mesh check, not a physical print-fit guarantee. Reads only.',
    properties: {
      ...GCODE_INPUT,
      plate,
      projectPath: text('The project .3mf mesh it was sliced from, inside the workspace. A .gcode.3mf that carries its own mesh does not need it.'),
    },
    files: (args, { readArtifact }) => (given(args.projectPath) ? { 'project.3mf': readArtifact(args.projectPath, '.3mf') } : {}),
    words: (args) => [...(given(args.projectPath) ? ['--project', 'project.3mf'] : []), ...onPlate(args)],
  },
  drawplate_my_u1_fit: {
    command: 'my-u1-fit',
    description:
      'Check that every head can reach what a sliced file asks of it, with the offsets, nozzles and travel limits of one real U1. Takes a saved Moonraker status and never contacts the printer.',
    properties: {
      ...GCODE_INPUT, plate,
      machinePath: text('Saved Moonraker /printer/objects/query answer (.json) inside the workspace.'),
      machineStatus: { type: 'object', description: 'The same answer as an object. Alternative to machinePath.' },
      headMap: { type: 'array', items: headNumber, minItems: 4, maxItems: 4, description: 'Which head prints T0 to T3, if it is not 1, 2, 3, 4.' },
    },
    files: (args, { readArtifact }) => {
      const inline = given(args.machineStatus);
      if (inline === given(args.machinePath)) throw new Error('Provide exactly one of machinePath (.json) or machineStatus.');
      if (inline && (typeof args.machineStatus !== 'object' || Array.isArray(args.machineStatus))) throw new Error('"machineStatus" must be an object.');
      return { 'machine.json': inline ? jsonFile('machineStatus', args.machineStatus) : readArtifact(args.machinePath, '.json') };
    },
    words: (args) => ['--machine', 'machine.json', ...option('--head-map', args.headMap, (v) => heads('headMap', v, 4)), ...onPlate(args)],
  },
  drawplate_shrink: {
    command: 'shrink',
    description:
      'Cut a failing G-code file down to the few lines that still show one finding, for a bug report. The result is a software test case, so never print it.',
    properties: {
      ...GCODE_INPUT, plate,
      code: text('The finding to keep, e.g. "VOLUMETRIC_OVERFLOW". drawplate_verify_gcode lists them.'),
      outputPath: text('Optional new .gcode inside the workspace for the small file. Never overwrites.'),
    },
    required: ['code'],
    out: 'small.gcode',
    words: (args) => {
      if (typeof args.code !== 'string' || !/^[A-Z][A-Z0-9_]{1,79}$/.test(args.code)) throw new Error('"code" must be a finding code, such as "VOLUMETRIC_OVERFLOW".');
      return ['--code', args.code, '--out', 'small.gcode', ...onPlate(args)];
    },
  },
  drawplate_finish_part: {
    command: 'finish-part',
    description:
      'Plan how to finish a stopped print after one head fails, and prove that the plan prints only what is left. Checked by software only: no plan has ever been test-printed. It sends nothing to a printer, and saves the plan only if you give outputPath.',
    properties: {
      ...GCODE_INPUT, plate,
      failedHead: headNumber,
      stopLayer: { type: 'integer', minimum: 1, description: 'Where printing stopped. Give exactly one of stopLayer, stopLine or stopZMm.' },
      stopLine: { type: 'integer', minimum: 1 },
      stopZMm: { type: 'number', minimum: 0.01, maximum: 270.05 },
      spools: {
        type: 'array',
        minItems: 1,
        maxItems: 4,
        description: 'What is really loaded. Every value comes from the owner.',
        items: {
          type: 'object',
          required: ['head', 'material', 'color', 'nozzleMm', 'tempC', 'printTempC', 'bedC'],
          properties: {
            head: headNumber,
            material: { type: 'string' },
            color: { type: 'string' },
            nozzleMm: { type: 'number' },
            tempC: { type: 'array', items: { type: 'number' }, minItems: 2, maxItems: 2 },
            printTempC: { type: 'number' },
            bedC: { type: 'array', items: { type: 'number' }, minItems: 2, maxItems: 2 },
          },
        },
      },
      policy: { type: 'string', enum: ['same-material', 'drop', 'abort'], description: 'Default same-material. Not together with takeOverHead.' },
      takeOverHead: { ...headNumber, description: 'The head that prints the rest instead.' },
      allowMaterialChange: { type: 'boolean' },
      allowInterfaceChange: { type: 'boolean' },
      outputPath: text('Optional new .gcode inside the workspace for the plan. Never overwrites.'),
    },
    required: ['failedHead', 'spools'],
    out: 'finish.gcode',
    files: ({ spools }) => {
      if (!Array.isArray(spools) || !spools.length || spools.length > 4) throw new Error('"spools" must list 1 to 4 loaded heads.');
      return { 'spools.json': jsonFile('spools', spools) };
    },
    words: (args) => {
      const stops = [
        ...option('--stop-layer', args.stopLayer, (v) => whole('stopLayer', v)),
        ...option('--stop-line', args.stopLine, (v) => whole('stopLine', v)),
        ...option('--stop-z', args.stopZMm, (v) => number('stopZMm', v, 0.01, 270.05)),
      ];
      if (stops.length !== 2) throw new Error('Give exactly one of stopLayer, stopLine or stopZMm.');
      if (given(args.policy) && !['same-material', 'drop', 'abort'].includes(args.policy)) throw new Error('"policy" must be same-material, drop or abort.');
      return [
        '--failed-head', whole('failedHead', args.failedHead, 1, 4), ...stops, '--spools', 'spools.json', '--out', 'finish.gcode',
        ...option('--policy', args.policy, String),
        ...option('--take-over-head', args.takeOverHead, (v) => whole('takeOverHead', v, 1, 4)),
        ...flag('allowMaterialChange', '--allow-material-change', args.allowMaterialChange),
        ...flag('allowInterfaceChange', '--allow-interface-change', args.allowInterfaceChange),
        ...onPlate(args),
      ];
    },
  },
};

export const CLI_TOOL_LIST = Object.entries(TOOLS).map(([name, { description, properties, required }]) => ({
  name,
  description,
  inputSchema: { type: 'object', ...(required ? { required } : {}), properties },
}));
export const isCliTool = (name) => Object.hasOwn(TOOLS, name);

/** The program someone chose, or the newest local target build, or a pre-built binary beside cockpit/. */
export function findProgram({ env = process.env, repo = REPO, platform = process.platform } = {}) {
  const chosen = String(env?.DRAWPLATE_CLI || '').trim();
  const file = platform === 'win32' ? 'drawplate.exe' : 'drawplate';
  const live = (candidates) =>
    candidates
      .map((program) => ({ program, stat: fs.statSync(program, { throwIfNoEntry: false }) }))
      .filter(({ stat }) => stat?.isFile() && (platform === 'win32' || (stat.mode & 0o111) !== 0))
      .sort((a, b) => b.stat.mtimeMs - a.stat.mtimeMs);
  if (chosen) {
    const found = live([path.resolve(chosen)]);
    if (found.length) return found[0].program;
    throw new Error(`This tool needs the Drawplate command line program, and it is not here. ${BUILD_HINT}`);
  }
  const built = live(['release', 'debug'].map((kind) => path.join(repo, 'target', kind, file)));
  if (built.length) return built[0].program;
  const bundled = live([path.join(repo, file)]);
  if (bundled.length) return bundled[0].program;
  throw new Error(`This tool needs the Drawplate command line program, and it is not here. ${BUILD_HINT}`);
}

function execute(program, words, cwd) {
  return new Promise((resolve, reject) => {
    // Only what a program needs to start. Tokens in this server's environment are not its business.
    const env = process.env.SystemRoot ? { SystemRoot: process.env.SystemRoot } : {};
    const options = { cwd, env, timeout: TIMEOUT_MS, killSignal: 'SIGKILL', maxBuffer: MAX_OUTPUT_BYTES, windowsHide: true, shell: false };
    execFile(program, words, options, (err, stdout, stderr) => {
      if (err?.code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER') return reject(new Error('The answer is over 32 MiB.'));
      if (err?.killed) return reject(new Error(`This took longer than ${TIMEOUT_MS / 1000} s and was stopped.`));
      if (err && typeof err.code !== 'number') return reject(new Error(`The Drawplate program could not run. ${BUILD_HINT}`));
      resolve({ exitCode: err ? err.code : 0, stdout, stderr });
    });
  });
}

let queue = Promise.resolve();

/** `files` reads and writes inside the workspace. This module never opens a workspace path itself. */
export async function callCliTool(name, args, files) {
  const tool = TOOLS[name];
  const { command, out, archiveOnly } = tool;
  const words = tool.words(args);
  const input = await files.readInput(args);
  const zipped = input.subarray(0, 4).equals(Buffer.from('PK\x03\x04'));
  if (archiveOnly && !zipped) throw new Error('This tool needs a sliced .gcode.3mf.');
  const inputs = { [zipped ? 'input.gcode.3mf' : 'input.gcode']: input, ...tool.files?.(args, files) };
  for (const [file, bytes] of Object.entries(inputs)) {
    if (file.endsWith('.3mf')) refuseLargeArchive(file.startsWith('input') ? 'This archive' : 'The project', bytes);
  }
  if (out && given(args.outputPath)) files.checkOutput(args.outputPath);

  const job = queue.then(async () => {
    const program = findProgram();
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-mcp-'));
    try {
      for (const [file, bytes] of Object.entries(inputs)) fs.writeFileSync(path.join(dir, file), bytes, { mode: 0o600 });
      const { exitCode, stdout, stderr } = await execute(program, [command, Object.keys(inputs)[0], ...words, '--json'], dir);
      let result;
      try {
        result = JSON.parse(stdout);
      } catch {
        const why = stderr.trim().split('\n')[0];
        if (/^Unknown command/.test(why)) throw new Error(`The Drawplate program here is too old for this tool. ${BUILD_HINT}`);
        throw new Error(why || `The Drawplate program gave no answer (exit code ${exitCode}).`);
      }
      const made = out && path.join(dir, out);
      return { exitCode, result, made: made && fs.existsSync(made) ? fs.readFileSync(made) : null };
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
  queue = job.catch(() => {});
  const { exitCode, result, made } = await job;
  const answer = { command, outcome: OUTCOMES[exitCode] ?? 'ERROR', exitCode, result };
  if (!out) return answer;
  const saved = made && given(args.outputPath) ? files.writeArtifact(args.outputPath, '.gcode', made) : null;
  return { ...answer, outputPath: saved, ...(made && !saved ? { note: 'Nothing was saved. Give outputPath to keep the file.' } : {}) };
}
