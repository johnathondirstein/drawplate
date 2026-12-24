/**
 * The built-in fit gauge: a real slice whose first try tore on layer 1. Its prime tower stood partly
 * outside the area the U1 probes. fixtures/gcode/README.md says where the file comes from, and
 * web/test/fit-gauge.test.mjs runs the engine and the tower mover on it to hold these numbers.
 */
const base = import.meta.env?.BASE_URL || '/';

export const GAUGE = {
  sample: 'fit-gauge',
  /** The bounding box of the parts, which is what the printer is asked to probe. */
  probed: [24.3, 27, 234.7, 229.2],
  /** Where "Move prime tower" puts it, in mm from where it stood. */
  move: [-10.606, -14.808],
  layers: 46,
  firstLayerMm: 0.3,
  layerMm: 0.24,
} as const;

/** Some servers unpack a .gz on the way, and some hand it over as it is. */
async function unpacked(path: string): Promise<Uint8Array> {
  const answer = await fetch(base + path);
  if (!answer.ok) throw new Error('HTTP ' + answer.status);
  const bytes = new Uint8Array(await answer.arrayBuffer());
  if (bytes[0] !== 0x1f || bytes[1] !== 0x8b) return bytes;
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** The whole slice, as Studio checks it. */
export const gaugeGcode = () => unpacked('demo/fit-gauge.gcode.gz');

export type GaugeBeads = {
  count: number;
  /** The tower's beads are the last ones. */
  tower: number;
  /** x0, y0, x1, y1 in 0.01 mm, one column after another. */
  at: Uint16Array;
  layer: Uint8Array;
  head: Uint8Array;
};

/** The same print, small enough for the front page. web/scripts/fit-gauge-plate.mjs draws it up. */
export function readBeads(bytes: Uint8Array): GaugeBeads {
  // A copy, because the columns have to start on an even address.
  const buffer = bytes.slice().buffer;
  const [count, towerBeads] = new Uint32Array(buffer, 0, 2);
  if (!count || buffer.byteLength !== 8 + count * 10) throw new Error('The plate drawing is damaged');
  return {
    count,
    tower: towerBeads,
    at: new Uint16Array(buffer, 8, count * 4),
    layer: new Uint8Array(buffer, 8 + count * 8, count),
    head: new Uint8Array(buffer, 8 + count * 9, count),
  };
}
export const gaugeBeads = async () => readBeads(await unpacked('demo/fit-gauge-plate.bin'));
