#!/usr/bin/env node
/**
 * Draws up the front page's plate from the built-in fit gauge slice.
 *
 *   node --experimental-strip-types web/scripts/fit-gauge-plate.mjs
 *
 * The page shows a real print, so nothing here is made up: every bead is a move in
 * public/demo/fit-gauge.gcode.gz. Inside fill that later layers cover is left out, and moves that
 * follow each other within 0.04 mm of a straight line become one, so the file stays small.
 *
 * Layout, little endian: uint32 beads, uint32 beads that belong to the tower (they come last), then one
 * column after another: x0, y0, x1, y1 as uint16 in 0.01 mm, layer as uint8, head as uint8.
 */
import fs from 'node:fs';
import { gunzipSync, gzipSync } from 'node:zlib';

const at = (rel) => new URL('../public/demo/' + rel, import.meta.url);
const HIDDEN = new Set(['Sparse infill', 'Internal solid infill', 'Internal Bridge', 'Gap infill']);
const LOOSE_MM = 0.04;

export function platePrint(gcode) {
  const heights = [];
  const runs = [];
  let run;
  let [x, y, head, layer, type] = [NaN, NaN, 0, 0, ''];
  for (const raw of gcode.split('\n')) {
    if (raw === ';LAYER_CHANGE') { layer++; run = undefined; continue; }
    if (raw.startsWith(';Z:')) { heights.push(Number(raw.slice(3))); continue; }
    if (raw.startsWith(';TYPE:')) { type = raw.slice(6); run = undefined; continue; }
    if (/^T[0-3]$/.test(raw)) { head = Number(raw[1]); run = undefined; continue; }
    if (/^G[23]\s/.test(raw) && /\sE\.?\d/.test(raw)) throw new Error('An arc prints, and this only reads straight moves');
    if (!/^G[01]\s/.test(raw)) continue;
    const word = (letter) => {
      const found = new RegExp('\\s' + letter + '(-?\\d*\\.?\\d+)').exec(raw);
      return found ? Number(found[1]) : undefined;
    };
    const [toX, toY, e] = [word('X') ?? x, word('Y') ?? y, word('E') ?? 0];
    const moved = toX !== x || toY !== y;
    if (moved && e > 0 && layer > 0 && !HIDDEN.has(type)) {
      if (!run) runs.push((run = { layer, head, tower: type === 'Prime tower', points: [[x, y]] }));
      run.points.push([toX, toY]);
    } else if (moved) run = undefined;
    [x, y] = [toX, toY];
  }
  return { heights, runs };
}

/** Ramer, Douglas and Peucker: drops the points a straight line already passes close to. */
function simpler(points) {
  const keep = new Uint8Array(points.length);
  keep[0] = keep[points.length - 1] = 1;
  const todo = [[0, points.length - 1]];
  while (todo.length) {
    const [a, b] = todo.pop();
    const [[ax, ay], [bx, by]] = [points[a], points[b]];
    const long = Math.hypot(bx - ax, by - ay);
    let [far, most] = [-1, LOOSE_MM];
    for (let i = a + 1; i < b; i++) {
      const [px, py] = points[i];
      const off = long ? Math.abs((bx - ax) * (ay - py) - (ax - px) * (by - ay)) / long : Math.hypot(px - ax, py - ay);
      if (off > most) [far, most] = [i, off];
    }
    if (far > 0) {
      keep[far] = 1;
      todo.push([a, far], [far, b]);
    }
  }
  return points.filter((_, i) => keep[i]);
}

export function pack({ runs }) {
  const beads = [];
  for (const tower of [false, true])
    for (const run of runs.filter((r) => r.tower === tower)) {
      const points = simpler(run.points);
      for (let i = 1; i < points.length; i++) beads.push([...points[i - 1], ...points[i], run.layer, run.head, tower]);
    }
  const n = beads.length;
  const out = Buffer.alloc(8 + n * 10);
  out.writeUInt32LE(n, 0);
  out.writeUInt32LE(beads.filter((b) => b[6]).length, 4);
  beads.forEach((b, i) => {
    for (let c = 0; c < 4; c++) out.writeUInt16LE(Math.round(b[c] * 100), 8 + (c * n + i) * 2);
    out[8 + n * 8 + i] = b[4];
    out[8 + n * 9 + i] = b[5];
  });
  return out;
}

if (import.meta.url === 'file://' + process.argv[1]) {
  const print = platePrint(gunzipSync(fs.readFileSync(at('fit-gauge.gcode.gz'))).toString('utf8'));
  const packed = pack(print);
  fs.writeFileSync(at('fit-gauge-plate.bin'), gzipSync(packed, { level: 9 }));
  console.log(`${packed.readUInt32LE(0)} beads, ${packed.readUInt32LE(4)} of them the tower, ${print.heights.length} layers up to ${print.heights.at(-1)} mm`);
}
