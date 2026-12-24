// A stand-in for an installed Snapmaker Orca: U1 profiles with the same inheritance shape, and a
// "slicer" whose output records whatever settings it was actually given.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { SETTINGS_ENTRY, projectSettings, replaceZipEntry } from '../orca-slicing.mjs';

const EMPTY_ZIP = Buffer.from([0x50, 0x4b, 0x05, 0x06, ...new Array(18).fill(0)]);

export const zipOf = (entries) =>
  Object.entries(entries).reduce((zip, [name, content]) => replaceZipEntry(zip, name, Buffer.from(content)), EMPTY_ZIP);

export const projectArchive = (settings) =>
  zipOf({ '3D/3dmodel.model': '<model/>', [SETTINGS_ENTRY]: JSON.stringify(settings) });

export function fakeProfiles(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-profiles-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const put = (kind, name, body) => {
    fs.mkdirSync(path.join(dir, kind), { recursive: true });
    fs.writeFileSync(path.join(dir, kind, `${name}.json`), JSON.stringify({ name, ...body }));
  };
  put('machine', 'fdm_U1', {
    printable_area: ['0.5x1', '270.5x1', '270.5x271', '0.5x271'],
    change_filament_gcode: 'T[next]',
    machine_max_speed_x: ['500', '200'],
    machine_max_speed_y: ['500', '200'],
  });
  put('process', 'fdm_process_U1_common', {
    prime_tower_brim_width: '5',
    enable_prime_tower: '1',
    support_interface_speed: '80',
    support_interface_top_layers: '2',
    support_interface_bottom_layers: '2',
    top_shell_layers: '3',
    support_interface_pattern: 'auto',
    support_interface_loop_pattern: '0',
    support_angle: '0',
    support_interface_spacing: '0.5',
    support_bottom_interface_spacing: '0.5',
    support_top_z_distance: '0.2',
    support_bottom_z_distance: '0.2',
    print_sequence: 'by layer',
  });
  for (const [nozzle, layer, standard] of [['0.4', '0.2', '0.20mm Standard'], ['0.6', '0.24', '0.24mm Standard']]) {
    put('machine', `Snapmaker U1 (${nozzle} nozzle)`, { inherits: 'fdm_U1', nozzle_diameter: Array(4).fill(nozzle) });
    put('process', `${standard} @Snapmaker U1 (${nozzle} nozzle)`, {
      inherits: 'fdm_process_U1_common',
      layer_height: layer,
      initial_layer_print_height: layer,
    });
  }
  return dir;
}

const rectangle = ([minX, minY, maxX, maxY]) => [
  `G1 X${minX} Y${minY}`,
  `G1 X${maxX} Y${minY} E1`,
  `G1 X${maxX} Y${maxY} E1`,
  `G1 X${minX} Y${maxY} E1`,
  `G1 X${minX} Y${minY} E1`,
];

/**
 * An `execFileFn`. `tower` is the size of the prime tower, placed at the project's wipe_tower_x/y.
 * `effective` overrides what the output says was used, and `heat: false` drops the waits. `skirt` is
 * the gap at which a skirt is drawn round the part and the tower.
 */
export function fakeOrca({
  tower = null,
  towerAt = [50, 200],
  heat = true,
  bedC = 60,
  skirt = null,
  effective = {},
  calls = [],
} = {}) {
  return async (_bin, args, opts) => {
    const after = (flag) => (args.includes(flag) ? args[args.indexOf(flag) + 1] : null);
    const [machine, process] = after('--load-settings')
      .split(';')
      .map((file) => JSON.parse(fs.readFileSync(file, 'utf8')));
    const settings = projectSettings(fs.readFileSync(args.at(-1)));
    calls.push({ args, cwd: opts.cwd, machine, process, settings });
    const config = {
      printable_area: machine.printable_area.join(','),
      nozzle_diameter: machine.nozzle_diameter.join(','),
      layer_height: process.layer_height,
      initial_layer_print_height: process.initial_layer_print_height,
      prime_tower_brim_width: after('--prime-tower-brim-width') ?? process.prime_tower_brim_width,
      filament_type: [settings.filament_type ?? []].flat().join(';'),
      ...Object.fromEntries(
        [
          'curr_bed_type', 'enable_prime_tower', 'enable_support', 'support_top_z_distance', 'support_interface_filament',
          'support_interface_speed', 'support_interface_top_layers', 'support_interface_bottom_layers', 'top_shell_layers',
          'support_interface_pattern', 'support_interface_loop_pattern', 'support_angle',
          'support_interface_spacing', 'support_bottom_interface_spacing', 'support_bottom_z_distance',
          'print_sequence',
        ]
          .filter((key) => process[key] !== undefined)
          .map((key) => [key, process[key]])
      ),
      ...effective,
    };
    const lines = [...(heat ? [`M190 S${bedC}`, 'M109 S220'] : []), 'M83', ';TYPE:Outer wall', 'G1 X100 Y100', 'G1 X140 Y100 E1'];
    const around = [100, 100, 140, 100];
    if (tower) {
      const x = Number([settings.wipe_tower_x ?? towerAt[0]].flat()[0]);
      const y = Number([settings.wipe_tower_y ?? towerAt[1]].flat()[0]);
      lines.push('; WIPE_TOWER_START', `G1 X${x} Y${y}`, `G1 X${x + tower[0]} Y${y + tower[1]} E1`, '; WIPE_TOWER_END');
      around.splice(0, 4, Math.min(100, x), Math.min(100, y), Math.max(140, x + tower[0]), Math.max(100, y + tower[1]));
    }
    if (skirt !== null) {
      const [minX, minY, maxX, maxY] = around;
      lines.push(';TYPE:Skirt', ...rectangle([minX - skirt, minY - skirt, maxX + skirt, maxY + skirt]));
    }
    const recorded = Object.entries(config).filter(([, value]) => value !== undefined);
    lines.push('; CONFIG_BLOCK_START', ...recorded.map(([k, v]) => `; ${k} = ${v}`), '; CONFIG_BLOCK_END', '');
    fs.writeFileSync(path.join(opts.cwd, 'output.gcode.3mf'), zipOf({ 'Metadata/plate_1.gcode': lines.join('\n') }));
    return { stdout: '', stderr: '' };
  };
}
