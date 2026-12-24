import { archiveSettings } from './archiveSettings';
import {
  drawplateWorker,
  refuseLarge,
  type ConvertInspectReport,
  type FlightCheckReceipt,
  type U1GcodeVerifyReport,
} from './drawplate';
import { commandTakes, convertNozzle, type ConvertNozzle } from './projectNozzle';
import { stem } from './sources';

/** The nozzle for a model that names no single size of its own. */
const NOZZLE_MM = 0.4;
/** The filaments every converted model on the developer page is set up for, here and in each call. */
const LOADOUT = ['PLA', 'PETG', 'PLA', 'TPU'];

type CheckSettings = import('./drawplate').CheckOptions;

/** What the engine said about one dropped file. */
export type FileAnswer =
  | {
      kind: 'print';
      receipt: FlightCheckReceipt;
      report: U1GcodeVerifyReport;
      /** Read from a sliced archive. Without them the G-code headers decide. */
      settings: CheckSettings;
      /** The file inside a .gcode.3mf that was checked. */
      entryName?: string;
      plates: number;
      elapsedMs: number;
    }
  | {
      kind: 'model';
      stl: boolean;
      report: ConvertInspectReport;
      /** The nozzle it was converted for. A project keeps its own. */
      nozzle: ConvertNozzle;
      /** The command line can convert this file as well. */
      command: boolean;
      xray: Uint8Array | null;
      elapsedMs: number;
    };

/** The size a project was saved for, or the usual one when it has none or lists several. */
async function ownNozzle(project?: Uint8Array): Promise<ConvertNozzle> {
  const own = await convertNozzle(project).catch(() => undefined);
  return own?.source === 'project' ? own : convertNozzle(project, NOZZLE_MM);
}

/** Runs the same engine calls as the studio. A message it throws is written for the reader. */
export async function inspectFile(file: File): Promise<FileAnswer> {
  refuseLarge(file.size);
  const buffer = await file.arrayBuffer();
  // One snapshot of the file. It goes to the worker by reference, not as another copy each time.
  const bytes = new Blob([buffer]);
  const kind = await drawplateWorker.inspectUpload(bytes);
  switch (kind) {
    case 'gcode': {
      const checked = await drawplateWorker.verifyReceipt(new Uint8Array(buffer));
      return { kind: 'print', ...checked, settings: {}, plates: 1 };
    }
    case 'sliced_3mf': {
      const info = await drawplateWorker.inspectSliced(bytes);
      if (!info.isU1Printer)
        throw new Error(
          `This file was sliced for ${info.printerModel ?? 'another printer'}, not the Snapmaker U1.`,
        );
      const entryName = info.plates[0]?.entryName;
      if (!entryName) throw new Error('This sliced file has no plate that can be read.');
      const gcode = await drawplateWorker.extractPlate(bytes, entryName);
      const settings: CheckSettings = archiveSettings(info) ?? {};
      const checked = await drawplateWorker.verifyReceipt(gcode, settings);
      return { kind: 'print', ...checked, settings, entryName, plates: info.plates.length };
    }
    case 'project_3mf':
    case 'stl_binary':
    case 'stl_ascii': {
      const stl = kind !== 'project_3mf';
      const project = stl ? undefined : new Uint8Array(buffer);
      const nozzle = await ownNozzle(project);
      // The command line has no .stl input yet.
      const command = !!project && (await commandTakes(project, nozzle.mm));
      const setup = { bytes, nozzleMm: nozzle.mm, polymers: LOADOUT };
      const made = stl
        ? await drawplateWorker.convertStl({ ...setup, targetHead: 1, unitScale: 1 })
        : await drawplateWorker.convert3mf(setup);
      return {
        kind: 'model',
        stl,
        report: made.report,
        nozzle,
        command,
        xray: made.xrayPngBytes,
        elapsedMs: made.elapsedMs,
      };
    }
    default:
      throw new Error('This is not a 3D model or a sliced print that Drawplate can read.');
  }
}

/** A name safe to paste into a shell, whatever is in it. */
export const shell = (name: string) =>
  "'" + (name.startsWith('-') ? './' + name : name).replace(/'/g, "'\\''") + "'";
const pretty = (value: unknown) => JSON.stringify(value, null, 2);
const indent = (text: string, by: string) => text.replace(/^/gm, by);

export type Way = { name: string; title: string; code: string; note?: string };

const BUILD = 'cargo build --locked --release -p drawplate-cli';
const WORKSPACE = 'The file has to be in the folder you gave to --workspace.';
const workflow = (step: string, run: string) => `- name: Build Drawplate
  run: ${BUILD}
- name: ${step}
  run: |
${indent(run, '    ')}`;

/** The call that gives this same answer from each place it can run. */
export function waysFor(fileName: string, answer: FileAnswer): Way[] {
  const name = fileName.replace(/\p{Cc}/gu, '_');
  const sdk = `${import.meta.env.BASE_URL}sdk/drawplate.js`;
  const mcp = (tool: string, args: object, note = WORKSPACE): Way => ({
    name: 'AI assistant',
    title: 'MCP tool call',
    code: pretty({ name: tool, arguments: args }),
    note,
  });

  if (answer.kind === 'model') {
    const output = stem(name) + '-U1.3mf';
    const setup = { nozzleMm: answer.nozzle.mm, polymers: LOADOUT };
    const ways = [
      mcp('drawplate_convert_3mf', { inputPath: name, outputPath: output, ...setup }),
      {
        name: 'Website',
        title: 'convert.js',
        code: `import { convert } from '${sdk}';

// "file" is a File from an input or a drop
const { report, output3mf, xrayPng } = await convert(
  await file.arrayBuffer(),
  ${JSON.stringify(setup)},
);`,
      },
    ];
    if (!answer.command) return ways;
    const run = `./target/release/drawplate convert ${shell(name)} --out ${shell(output)} --nozzle ${answer.nozzle.mm} --polymers ${LOADOUT.join(',')} --json`;
    return [
      ...ways,
      { name: 'Command line', title: 'Terminal, in the Drawplate folder', code: `${BUILD}\n${run}` },
      { name: 'GitHub Actions', title: 'Workflow steps', code: workflow('Convert for the U1', run) },
    ];
  }

  const { entryName } = answer;
  // Drawplate looks inside the file, but MCP also wants the usual ending on its name.
  const ending = entryName ? '.gcode.3mf' : '.gcode';
  const wanted = name.toLowerCase().endsWith(ending) ? name : stem(name) + ending;
  // All three interfaces accept the archive directly. Unpacking it here
  // would lose any filament or nozzle sizes supplied only by the project.
  const run = `./target/release/drawplate verify ${shell(name)} --json --receipt receipt.json`;
  return [
    mcp(
      'drawplate_verify_gcode',
      { inputPath: wanted },
      wanted === name ? WORKSPACE : `Rename the file to ${wanted} first. ${WORKSPACE}`,
    ),
    {
      name: 'Website',
      title: 'check.js',
      code: entryName
        ? `import { patch, repackSlicedPlate, verify } from '${sdk}';

// "file" is a File from an input or a drop
const bytes = await file.arrayBuffer();
const entry = ${JSON.stringify(entryName)};
const { receipt, report } = await verify(bytes);

// Patch a copy and pack it back into the .gcode.3mf, with its .md5 updated
const fix = await patch(bytes);
if (fix.changed) {
  const { archiveBytes } = await repackSlicedPlate(bytes, entry, fix.patchedGcode);
}`
        : `import { verify } from '${sdk}';

// "file" is a File from an input or a drop
const { receipt, report } = await verify(await file.arrayBuffer());`,
    },
    {
      name: 'Command line',
      title: 'Terminal, in the Drawplate folder',
      code: `${BUILD}\n${run}`,
      note: 'Exit codes: 0 PASS, 1 FAIL, 2 INCOMPLETE or INVALID, 3 a file could not be read or written.',
    },
    {
      name: 'GitHub Actions',
      title: 'Workflow steps',
      code: workflow('Check the print before Layer 1', run),
      note: 'For a workflow that has Drawplate checked out with this file next to it. A failed check fails the step.',
    },
  ];
}
