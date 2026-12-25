/**
 * A synthetic sliced archive of any size, for memory and stress tests. Not for printing.
 * The same input always gives the same bytes. Built in memory, so nothing is left on disk.
 */
import { deflateRawSync } from 'node:zlib';
import { crc32 } from '../zip.mjs';

const SETTINGS = {
  filament_type: ['PLA', 'PETG', 'PLA', 'PLA'],
  filament_settings_id: ['Generic PLA', 'Generic PETG', 'Generic PLA', 'Generic PLA'],
  nozzle_diameter: ['0.4', '0.4', '0.4', '0.4'],
  filament_max_volumetric_speed: ['12', '8', '12', '12'],
  printer_model: 'Snapmaker U1',
  printer_settings_id: 'Snapmaker U1 (0.4 nozzle)',
};

/** One-head U1 G-code of at least `targetBytes`, in the block layout of Snapmaker Orca. */
export function syntheticPlate(targetBytes) {
  const head = [
    '; HEADER_BLOCK_START',
    '; synthetic test plate, not for printing',
    '; HEADER_BLOCK_END',
    'PRINT_START',
    'M140 S65',
    'M190 S65',
    'G28',
    'G90',
    'M83',
    'M109 S220 T0',
    'T0',
  ].join('\n');
  const tail = [
    'PRINT_END',
    '; CONFIG_BLOCK_START',
    ...Object.entries(SETTINGS).map(([key, value]) => `; ${key} = ${[value].flat().join(key.startsWith('filament_') && key !== 'filament_max_volumetric_speed' ? ';' : ',')}`),
    '; CONFIG_BLOCK_END',
    '',
  ].join('\n');
  const parts = [head];
  let size = head.length + tail.length;
  for (let layer = 1; size < targetBytes; layer += 1) {
    const z = (0.2 * layer).toFixed(2);
    const lines = [';LAYER_CHANGE', `;Z:${z}`, ';HEIGHT:0.2', `G1 Z${z} F1200`, 'G1 X60.000 Y60.000 F18000', ';TYPE:Sparse infill', 'G1 F2400'];
    for (let row = 0; row < 40; row += 1) {
      for (let i = 1; i <= 50; i += 1) {
        const x = row % 2 ? 160 - i * 2 : 60 + i * 2;
        lines.push(`G1 X${x.toFixed(3)} Y${(60 + row * 2 + ((layer + i) % 7) / 100).toFixed(3)} E0.06652`);
      }
    }
    const text = lines.join('\n');
    parts.push(text);
    size += text.length + 1;
  }
  parts.push(tail);
  return Buffer.from(parts.join('\n'));
}

/** A deflated ZIP of `entries`, in the order given. */
export function zipOf(entries) {
  const locals = [];
  const directory = [];
  let offset = 0;
  for (const [name, body] of Object.entries(entries)) {
    const plain = Buffer.from(body);
    const packed = deflateRawSync(plain);
    const fileName = Buffer.from(name);
    const common = Buffer.alloc(26);
    common.writeUInt16LE(20, 0);
    common.writeUInt16LE(8, 4);
    common.writeUInt16LE(0x21, 8);
    common.writeUInt32LE(crc32(plain), 10);
    common.writeUInt32LE(packed.length, 14);
    common.writeUInt32LE(plain.length, 18);
    common.writeUInt16LE(fileName.length, 22);
    const local = Buffer.concat([Buffer.from('PK\x03\x04'), common, fileName, packed]);
    const extra = Buffer.alloc(14);
    extra.writeUInt32LE(offset, 10);
    directory.push(Buffer.concat([Buffer.from('PK\x01\x02'), Buffer.from([20, 0]), common, extra, fileName]));
    locals.push(local);
    offset += local.length;
  }
  const list = Buffer.concat(directory);
  const end = Buffer.alloc(22);
  end.write('PK\x05\x06', 'latin1');
  end.writeUInt16LE(directory.length, 8);
  end.writeUInt16LE(directory.length, 10);
  end.writeUInt32LE(list.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, list, end]);
}

/** A sliced `.gcode.3mf` around `plates`, given as `{ number: gcode }`. */
export function slicedArchive(plates) {
  return zipOf({
    '[Content_Types].xml': '<?xml version="1.0" encoding="UTF-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="gcode" ContentType="text/x.gcode"/></Types>',
    'Metadata/project_settings.config': JSON.stringify(SETTINGS),
    ...Object.fromEntries(Object.entries(plates).map(([number, gcode]) => [`Metadata/plate_${number}.gcode`, gcode])),
  });
}
