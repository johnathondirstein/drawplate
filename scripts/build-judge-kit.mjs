#!/usr/bin/env node
/**
 * Deterministically generates the clean-room Judge Verification Kit in `fixtures/judge_kit/`:
 *   - `bushing_plate.3mf`             Unsliced U1 3MF project (24x24x4 mm mounting block at bed center with a 6.0 mm square bore)
 *   - `bushing_clean.gcode.3mf`       Valid U1 .gcode.3mf (21/21 passport PASS, verify PASS, fit-check CLEAR)
 *   - `bushing_tight_hole.gcode.3mf`  Valid U1 .gcode.3mf whose inner wall narrows the 6.0 mm bore (verify PASS, fit-check PROBLEM: OPENING_TIGHT)
 *
 * Zero external dependencies (`node:*` only), zero vendor start/end G-code macros, zero personal paths,
 * fixed DOS timestamps for byte-for-byte reproducible SHA-256 digests.
 */

import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const OUT_DIR = path.join(ROOT, 'fixtures', 'judge_kit');

// --- CRC32 & deterministic stored/deflated PKZIP writer ---
const CRC_TABLE = new Uint32Array(256);
for (let n = 0; n < 256; n += 1) {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
  CRC_TABLE[n] = c >>> 0;
}

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function buildZip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  // Fixed DOS timestamp: 2026-12-24 12:00:00
  const dosTime = (12 << 11) | (0 << 5) | 0;
  const dosDate = ((2026 - 1980) << 9) | (12 << 5) | 24;

  for (const [name, rawInput] of entries) {
    const nameBuf = Buffer.from(name, 'utf8');
    const raw = Buffer.isBuffer(rawInput) ? rawInput : Buffer.from(rawInput, 'utf8');
    const crc = crc32(raw);
    const deflated = zlib.deflateRawSync(raw, { level: 9 });
    const useDeflate = deflated.length + 8 < raw.length;
    const method = useDeflate ? 8 : 0;
    const body = useDeflate ? deflated : raw;

    const local = Buffer.alloc(30 + nameBuf.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6); // UTF-8 filename
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(dosTime, 10);
    local.writeUInt16LE(dosDate, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28);
    nameBuf.copy(local, 30);

    locals.push(local, body);

    const central = Buffer.alloc(46 + nameBuf.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(dosTime, 12);
    central.writeUInt16LE(dosDate, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(raw.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset, 42);
    nameBuf.copy(central, 46);
    centrals.push(central);

    offset += local.length + body.length;
  }

  const centralBuf = Buffer.concat(centrals);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...locals, centralBuf, eocd]);
}

// --- Deterministic 32x32 solid dark-slate PNG thumbnail ---
function makePreviewPng(w = 32, h = 32) {
  const pngChunk = (type, data) => {
    const typeBuf = Buffer.from(type, 'ascii');
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length, 0);
    const crcBuf = Buffer.alloc(4);
    crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
    return Buffer.concat([len, typeBuf, data, crcBuf]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; // 8-bit RGB
  ihdr[9] = 2;
  const raw = Buffer.alloc(h * (1 + w * 3));
  for (let y = 0; y < h; y += 1) {
    const row = y * (1 + w * 3);
    raw[row] = 0;
    for (let x = 0; x < w; x += 1) {
      const inPart = x >= 6 && x < 26 && y >= 6 && y < 26 && !(x >= 13 && x < 19 && y >= 13 && y < 19);
      const [r, g, b] = inPart ? [45, 212, 191] : [21, 24, 28];
      raw[row + 1 + x * 3] = r;
      raw[row + 2 + x * 3] = g;
      raw[row + 3 + x * 3] = b;
    }
  }
  const idat = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', idat),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

// --- Clean-room 24x24x4 mm square bushing mesh with a 6.0x6.0 mm center through-hole at (135, 135) ---
function buildHollowSquareMesh({ cx = 135, cy = 135, outer = 24, inner = 6, z0 = 0, z1 = 4 }) {
  const o = outer / 2;
  const h = inner / 2;
  // 8 planar ring points: 0..3 outer CCW, 4..7 inner CCW
  const ring = [
    [cx - o, cy - o],
    [cx + o, cy - o],
    [cx + o, cy + o],
    [cx - o, cy + o],
    [cx - h, cy - h],
    [cx + h, cy - h],
    [cx + h, cy + h],
    [cx - h, cy + h],
  ];
  // Bottom vertices 0..7 (z0), top vertices 8..15 (z1)
  const verts = [
    ...ring.map(([x, y]) => [x, y, z0]),
    ...ring.map(([x, y]) => [x, y, z1]),
  ];
  // 4 trapezoids around the ring, CCW when viewed from +Z:
  const quads = [
    [0, 1, 5, 4], // south
    [1, 2, 6, 5], // east
    [2, 3, 7, 6], // north
    [3, 0, 4, 7], // west
  ];
  const tris = [];
  for (const [a, b, c, d] of quads) {
    // Bottom face (outward normal -Z -> reverse winding)
    tris.push([a, c, b], [a, d, c]);
    // Top face (outward normal +Z -> CCW winding)
    tris.push([a + 8, b + 8, c + 8], [a + 8, c + 8, d + 8]);
  }
  // Outer vertical walls (outward normal away from center)
  for (let k = 0; k < 4; k += 1) {
    const a = k;
    const b = (k + 1) % 4;
    tris.push([a, b, b + 8], [a, b + 8, a + 8]);
  }
  // Inner bore vertical walls (outward normal points INTO the hole -> reverse a/b)
  for (let k = 0; k < 4; k += 1) {
    const a = 4 + ((k + 1) % 4);
    const b = 4 + k;
    tris.push([a, b, b + 8], [a, b + 8, a + 8]);
  }
  return { verts, tris };
}

// --- Clean-room neutral U1 G-code generator for the 24x24x4 mm bushing ---
function buildBushingGcode({ cx = 135, cy = 135, outer = 24, boreSize = 6.0, layers = 20, layerH = 0.2, lineW = 0.42 }) {
  const flow = 0.98;
  const filDia = 1.75;
  const density = 1.24;
  const filArea = (Math.PI / 4) * filDia * filDia;
  const pitch = lineW - layerH * (1 - Math.PI / 4);

  const lines = [];
  let totalExtrudedMm = 0;

  const rectLoop = (half) => [
    [cx - half, cy - half],
    [cx + half, cy - half],
    [cx + half, cy + half],
    [cx - half, cy + half],
    [cx - half, cy - half],
  ];

  const bodyLines = [];
  for (let i = 0; i < layers; i += 1) {
    const top = Number(((i + 1) * layerH).toFixed(4));
    bodyLines.push(
      ';LAYER_CHANGE',
      `;Z:${top.toFixed(4)}`,
      `;HEIGHT:${layerH.toFixed(4)}`,
      'G92 E0',
      `SET_PRINT_STATS_INFO TOTAL_LAYER=${layers} CURRENT_LAYER=${i + 1}`,
      `G1 Z${top.toFixed(4)} F600`,
    );

    const perMm = (layerH * (lineW - layerH * (1 - Math.PI / 4)) * flow) / filArea;

    const emitPath = (pts, feed = 2400) => {
      bodyLines.push(`G1 X${pts[0][0].toFixed(3)} Y${pts[0][1].toFixed(3)} F9000`);
      bodyLines.push(`G1 F${feed}`);
      for (let k = 0; k < pts.length - 1; k += 1) {
        const [a, b] = [pts[k], pts[k + 1]];
        const dist = Math.hypot(b[0] - a[0], b[1] - a[1]);
        const e = dist * perMm;
        totalExtrudedMm += e;
        bodyLines.push(`G1 X${b[0].toFixed(3)} Y${b[1].toFixed(3)} E${e.toFixed(5)}`);
      }
    };

    const outerHalf1 = outer / 2 - lineW / 2;
    const outerHalf2 = outerHalf1 - pitch;
    const innerHalf1 = boreSize / 2 + lineW / 2;
    const innerHalf2 = innerHalf1 + pitch;

    // Inner walls first, then outer walls (classic wall_sequence = inner wall/outer wall)
    bodyLines.push(';TYPE:Inner wall', `;WIDTH:${lineW.toFixed(4)}`);
    emitPath(rectLoop(outerHalf2));
    emitPath(rectLoop(innerHalf2));

    bodyLines.push(';TYPE:Outer wall', `;WIDTH:${lineW.toFixed(4)}`);
    emitPath(rectLoop(outerHalf1));
    emitPath(rectLoop(innerHalf1));

    // Monotonic X infill around the central bore
    const fillOuter = outerHalf2 - pitch * 0.5;
    const fillInner = innerHalf2 + pitch * 0.5;
    bodyLines.push(';TYPE:Internal solid infill', `;WIDTH:${lineW.toFixed(4)}`);
    const rows = Math.max(1, Math.round((2 * fillOuter) / pitch));
    for (let r = 0; r < rows; r += 1) {
      const y = (cy - fillOuter) + (2 * fillOuter) * ((r + 0.5) / rows);
      if (Math.abs(y - cy) < fillInner) {
        emitPath([[cx - fillOuter, y], [cx - fillInner, y]], 3000);
        emitPath([[cx + fillInner, y], [cx + fillOuter, y]], 3000);
      } else {
        emitPath([[cx - fillOuter, y], [cx + fillOuter, y]], 3000);
      }
    }
  }

  const grams = Number(((totalExtrudedMm * filArea / 1000) * density).toFixed(2));
  const meters = Number((totalExtrudedMm / 1000).toFixed(2));
  const maxZ = (layers * layerH).toFixed(2);

  lines.push(
    '; HEADER_BLOCK_START',
    '; generated by Drawplate Judge Kit (clean-room neutral U1 fixture)',
    `; total layer number: ${layers}`,
    '; filament_density: 1.24,1.24,1.24,1.24',
    '; filament_diameter: 1.75,1.75,1.75,1.75',
    `; max_z_height: ${maxZ}`,
    '; HEADER_BLOCK_END',
    '',
    `; total filament used [g] = ${grams.toFixed(2)}`,
    `; filament used [mm] = ${totalExtrudedMm.toFixed(2)}, 0.00, 0.00, 0.00`,
    `; filament used [g] = ${grams.toFixed(2)}, 0.00, 0.00, 0.00`,
    '',
    '; EXECUTABLE_BLOCK_START',
    `EXCLUDE_OBJECT_DEFINE NAME=bushing_id_0_copy_0 CENTER=${cx},${cy} POLYGON=[[${cx - outer / 2},${cy - outer / 2}],[${cx + outer / 2},${cy - outer / 2}],[${cx + outer / 2},${cy + outer / 2}],[${cx - outer / 2},${cy + outer / 2}],[${cx - outer / 2},${cy - outer / 2}]]`,
    'M73 P0 R4',
    'M106 S0',
    ';TYPE:Custom',
    '; Neutral clean-room start sequence (zero vendor profile macros)',
    'G90',
    'G21',
    'M83',
    'G28',
    'M140 S60',
    'M190 S60',
    'T0',
    'M104 T0 S215',
    'M109 T0 S215',
    `EXCLUDE_OBJECT_START NAME=bushing_id_0_copy_0`,
    ...bodyLines,
    `EXCLUDE_OBJECT_END NAME=bushing_id_0_copy_0`,
    ';TYPE:Custom',
    '; Neutral clean-room end sequence',
    'M104 T0 S0',
    'M140 S0',
    'M106 S0',
    'M73 P100 R0',
    '; EXECUTABLE_BLOCK_END',
    '',
    '; CONFIG_BLOCK_START',
    '; printer_model = Snapmaker U1',
    '; nozzle_diameter = 0.4,0.4,0.4,0.4',
    '; filament_type = PLA;PLA;PLA;PLA',
    '; filament_settings_id = "Snapmaker PLA SnapSpeed @U1";"Snapmaker PLA SnapSpeed @U1";"Snapmaker PLA SnapSpeed @U1";"Snapmaker PLA SnapSpeed @U1"',
    '; filament_colour = #2DD4BF;#FF7F1A;#15181C;#F1F4F7',
    '; filament_flow_ratio = 0.98,0.98,0.98,0.98',
    '; filament_diameter = 1.75,1.75,1.75,1.75',
    '; filament_max_volumetric_speed = 18,18,18,18',
    '; layer_height = 0.2',
    '; initial_layer_print_height = 0.2',
    '; line_width = 0.42',
    '; outer_wall_line_width = 0.42',
    '; inner_wall_line_width = 0.42',
    '; wall_loops = 2',
    '; wall_generator = classic',
    '; wall_sequence = inner wall/outer wall',
    '; sparse_infill_density = 100%',
    '; brim_type = no_brim',
    '; brim_width = 0',
    '; enable_support = 0',
    '; enable_prime_tower = 0',
    '; spiral_mode = 0',
    '; raft_layers = 0',
    '; fuzzy_skin = none',
    '; xy_hole_compensation = 0',
    '; xy_contour_compensation = 0',
    '; first_layer_bed_temperature = 60,60,60,60',
    '; textured_plate_temp = 60,60,60,60',
    '; textured_plate_temp_initial_layer = 60,60,60,60',
    '; nozzle_temperature = 215,215,215,215',
    '; nozzle_temperature_initial_layer = 215,215,215,215',
    '; bed_shape = 0.5x1,270.5x1,270.5x271,0.5x271',
    '; use_relative_e_distances = 1',
    '; start_gcode = G28',
    '; end_gcode = M104 S0',
    '; layer_change_gcode = ',
    '; change_filament_gcode = ',
    '; time_lapse_gcode = ',
    '; CONFIG_BLOCK_END',
    '',
  );

  return { gcode: lines.join('\n'), grams, meters };
}

const PROJECT_SETTINGS = {
  printer_model: 'Snapmaker U1',
  curr_bed_type: 'Textured PEI Plate',
  nozzle_diameter: ['0.4', '0.4', '0.4', '0.4'],
  filament_type: ['PLA', 'PLA', 'PLA', 'PLA'],
  filament_colour: ['#2DD4BF', '#FF7F1A', '#15181C', '#F1F4F7'],
  filament_diameter: ['1.75', '1.75', '1.75', '1.75'],
  filament_flow_ratio: ['0.98', '0.98', '0.98', '0.98'],
  filament_max_volumetric_speed: ['18', '18', '18', '18'],
  layer_height: '0.2',
  initial_layer_print_height: '0.2',
  line_width: '0.42',
  outer_wall_line_width: '0.42',
  inner_wall_line_width: '0.42',
  wall_loops: '2',
  wall_generator: 'classic',
  sparse_infill_density: '100%',
  brim_type: 'no_brim',
  brim_width: '0',
  enable_support: '0',
  enable_prime_tower: '0',
  spiral_mode: '0',
  raft_layers: '0',
  fuzzy_skin: 'none',
  xy_hole_compensation: '0',
  xy_contour_compensation: '0',
  textured_plate_temp: ['60', '60', '60', '60'],
  textured_plate_temp_initial_layer: ['60', '60', '60', '60'],
  nozzle_temperature: ['215', '215', '215', '215'],
  nozzle_temperature_initial_layer: ['215', '215', '215', '215'],
  post_process: [],
};

function buildUnsliced3mf(mesh) {
  const vertsXml = mesh.verts.map(([x, y, z]) => `<vertex x="${x}" y="${y}" z="${z}"/>`).join('');
  const trisXml = mesh.tris.map(([a, b, c]) => `<triangle v1="${a}" v2="${b}" v3="${c}"/>`).join('');
  const objModel = `<?xml version="1.0" encoding="UTF-8"?>\n<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices>${vertsXml}</vertices><triangles>${trisXml}</triangles></mesh></object></resources><build/></model>\n`;
  const rootModel = `<?xml version="1.0" encoding="UTF-8"?>\n<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"><metadata name="Application">Drawplate Judge Kit</metadata><metadata name="Snapmaker_Orca:3mfVersion">1</metadata><resources><object id="100" type="model"><components><component p:path="/3D/Objects/object_1.model" objectid="1"/></components></object></resources><build><item objectid="100" transform="1 0 0 0 1 0 0 0 1 0 0 0" printable="1"/></build></model>\n`;
  const contentTypes = `<?xml version="1.0" encoding="UTF-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/><Default Extension="config" ContentType="text/xml"/><Default Extension="png" ContentType="image/png"/></Types>\n`;
  const rels = `<?xml version="1.0" encoding="UTF-8"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>\n`;
  const modelSettings = `<?xml version="1.0" encoding="UTF-8"?>\n<config><object id="100"><metadata key="name" value="MountingBushing_6mm"/><metadata key="extruder" value="1"/><part id="1" subtype="normal_part"><metadata key="name" value="MountingBushing_6mm"/><metadata key="extruder" value="1"/></part></object><plate><metadata key="plater_id" value="1"/><metadata key="plater_name" value="JudgeKit"/><model_instance><metadata key="object_id" value="100"/><metadata key="instance_id" value="0"/></model_instance></plate></config>\n`;

  return buildZip([
    ['[Content_Types].xml', contentTypes],
    ['_rels/.rels', rels],
    ['3D/3dmodel.model', rootModel],
    ['3D/Objects/object_1.model', objModel],
    ['Metadata/model_settings.config', modelSettings],
    ['Metadata/project_settings.config', JSON.stringify(PROJECT_SETTINGS, null, 2) + '\n'],
    ['Metadata/plate_1.png', makePreviewPng()],
  ]);
}

function buildSlicedGcode3mf({ gcode, grams, meters }) {
  const gcodeBuf = Buffer.from(gcode, 'utf8');
  const md5Upper = createHash('md5').update(gcodeBuf).digest('hex').toUpperCase();
  const previewPng = makePreviewPng();

  const contentTypes = `<?xml version="1.0" encoding="UTF-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/><Default Extension="gcode" ContentType="text/x.gcode"/><Default Extension="md5" ContentType="text/plain"/><Default Extension="config" ContentType="text/xml"/><Default Extension="png" ContentType="image/png"/></Types>\n`;
  const rels = `<?xml version="1.0" encoding="UTF-8"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/><Relationship Target="/Metadata/plate_1.png" Id="rel-2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"/></Relationships>\n`;
  const emptyShellModel = `<?xml version="1.0" encoding="UTF-8"?>\n<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">Drawplate Judge Kit</metadata><metadata name="Snapmaker_Orca:3mfVersion">1</metadata><resources/><build/></model>\n`;
  const modelSettings = `<?xml version="1.0" encoding="UTF-8"?>\n<config><plate><metadata key="plater_id" value="1"/><metadata key="plater_name" value="JudgeKit"/><metadata key="locked" value="false"/><metadata key="gcode_file" value="Metadata/plate_1.gcode"/><metadata key="thumbnail_file" value="Metadata/plate_1.png"/></plate></config>\n`;
  const modelSettingsRels = `<?xml version="1.0" encoding="UTF-8"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/Metadata/plate_1.gcode" Id="rel-gcode-1" Type="http://schemas.snapmaker.com/package/2025/relationships/gcode"/></Relationships>\n`;
  const sliceInfo = `<?xml version="1.0" encoding="UTF-8"?>\n<config><header><header_item key="X-SM-Client-Version" value="Drawplate-JudgeKit-0.2.0"/></header><plate><metadata key="index" value="1"/><metadata key="printer_model_id" value="Snapmaker U1"/><metadata key="nozzle_diameters" value="0.4,0.4,0.4,0.4"/><metadata key="prediction" value="240"/><metadata key="weight" value="${grams.toFixed(2)}"/><metadata key="outside" value="false"/><filament id="1" type="PLA" color="#2DD4BF" used_m="${meters.toFixed(2)}" used_g="${grams.toFixed(2)}"/></plate></config>\n`;

  return buildZip([
    ['[Content_Types].xml', contentTypes],
    ['_rels/.rels', rels],
    ['3D/3dmodel.model', emptyShellModel],
    ['Metadata/model_settings.config', modelSettings],
    ['Metadata/_rels/model_settings.config.rels', modelSettingsRels],
    ['Metadata/slice_info.config', sliceInfo],
    ['Metadata/project_settings.config', JSON.stringify(PROJECT_SETTINGS, null, 2) + '\n'],
    ['Metadata/plate_1.png', previewPng],
    ['Metadata/plate_1.gcode', gcodeBuf],
    ['Metadata/plate_1.gcode.md5', md5Upper],
  ]);
}

fs.mkdirSync(OUT_DIR, { recursive: true });

const mesh = buildHollowSquareMesh({ cx: 135, cy: 135, outer: 24, inner: 6, z0: 0, z1: 4 });
const unsliced = buildUnsliced3mf(mesh);
const cleanSlice = buildSlicedGcode3mf(buildBushingGcode({ boreSize: 6.0 }));
const tightSlice = buildSlicedGcode3mf(buildBushingGcode({ boreSize: 5.2 }));

const outputs = [
  ['bushing_plate.3mf', unsliced],
  ['bushing_clean.gcode.3mf', cleanSlice],
  ['bushing_tight_hole.gcode.3mf', tightSlice],
];

for (const [name, buf] of outputs) {
  const full = path.join(OUT_DIR, name);
  fs.writeFileSync(full, buf);
  const sha = createHash('sha256').update(buf).digest('hex');
  console.log(`${name.padEnd(30)} ${String(buf.length).padStart(6)} B  sha256:${sha}`);
}
