/** The front page's plate and its Studio example are one real slice. Every number about it is held here. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { before, test } from 'node:test';
import { gunzipSync } from 'node:zlib';
import { pack, platePrint } from '../scripts/fit-gauge-plate.mjs';
import { TOWER } from '../src/data/measured.ts';
import { GAUGE, readBeads } from '../src/lib/gauge.ts';
import { canRelocateTower } from '../src/lib/towerCheck.ts';
import { relocateTower } from '../src/lib/u1Surgeon.ts';
import { verifyRelocation } from '../src/lib/u1SurgeonVerify.ts';

const root = new URL('../', import.meta.url);
const source = (path) => fs.readFileSync(new URL(path, root), 'utf8');
const demo = (name) => gunzipSync(fs.readFileSync(new URL('public/demo/' + name, root)));
const facts = JSON.parse(source('../spec/facts.json')).towerSurgeon;
const gcode = new Uint8Array(demo('fit-gauge.gcode.gz'));
let engine;

before(async () => {
  engine = await import('../public/pkg/drawplate_wasm.js');
  engine.initSync({ module: fs.readFileSync(new URL('public/pkg/drawplate_wasm_bg.wasm', root)) });
});
const verify = (bytes) => JSON.parse(engine.verify_gcode_receipt_json(bytes, '{}')).report;
const tenth = (mm) => Number(mm.toFixed(1));

test('the engine passes the fit gauge with a note about its tower, and has no such note for the moved copy', () => {
  const report = verify(gcode);
  assert.equal(report.verdict, 'PASS');
  assert.ok(report.advisoryCountsByCode.PRIME_TOWER_OUTSIDE_MESH >= 1);
  assert.ok(canRelocateTower(report), 'Studio offers to move it');
  const after = verify(relocateTower(gcode).bytes.slice());
  assert.equal(after.verdict, 'PASS');
  assert.equal(after.advisoryCountsByCode.PRIME_TOWER_OUTSIDE_MESH, undefined);
});

test('the plate moves the tower exactly as far as Studio does, and shows the measured distance', () => {
  const move = relocateTower(gcode);
  assert.equal(move.status, 'repaired');
  assert.deepEqual([move.dxMm, move.dyMm], [...GAUGE.move]);
  assert.deepEqual([...move.meshBox], [...GAUGE.probed]);
  assert.equal(tenth(move.trigger.meshOverhangMm), TOWER.outsideProbedAreaMm);
  assert.equal(TOWER.outsideProbedAreaMm, facts.ownFirstSlice.outsideProbedAreaMm);
  assert.equal(move.meshOverhangAfterMm, facts.ownFirstSlice.outsideProbedAreaAfterMm);
  // The second reader, which did not make the copy, agrees that only the tower moved.
  const view = (bytes) => {
    const report = verify(bytes);
    return {
      verdict: report.verdict,
      violationCodes: Object.keys(report.violationCountsByCode),
      advisoryCodes: Object.keys(report.advisoryCountsByCode),
      violationCountsByCode: report.violationCountsByCode,
      advisoryCountsByCode: report.advisoryCountsByCode,
    };
  };
  const proof = verifyRelocation(gcode, move.bytes.slice(), { region: move.region }, view);
  assert.deepEqual([proof.measured.dxMm, proof.measured.dyMm].map((v) => Number(v.toFixed(3))), [...GAUGE.move]);
  assert.equal(proof.ok, true, JSON.stringify(proof));
});

test('every bead on the front page is a move in the slice', () => {
  const print = platePrint(Buffer.from(gcode).toString('utf8'));
  const packed = demo('fit-gauge-plate.bin');
  assert.ok(pack(print).equals(packed), 'run web/scripts/fit-gauge-plate.mjs again');
  assert.equal(print.heights.length, GAUGE.layers);
  print.heights.forEach((z, i) => assert.ok(Math.abs(z - (GAUGE.firstLayerMm + i * GAUGE.layerMm)) < 1e-6, `layer ${i + 1}`));
  const { count, tower, at, layer, head } = readBeads(new Uint8Array(packed));
  assert.ok(count > 50000 && tower > 1000 && tower < count);
  assert.deepEqual([Math.min(...new Set(layer)), Math.max(...new Set(layer))], [1, GAUGE.layers]);
  assert.deepEqual([...new Set(head)].sort(), [1, 2], 'two heads print it');
  // The parts stay inside the line, and only the tower stands past it.
  const reach = (from, to) => {
    let [x, y] = [0, 0];
    for (let i = from; i < to; i++) {
      x = Math.max(x, at[i], at[2 * count + i]);
      y = Math.max(y, at[count + i], at[3 * count + i]);
    }
    return [x / 100, y / 100];
  };
  const [partX, partY] = reach(0, count - tower);
  assert.ok(partX <= GAUGE.probed[2] && partY <= GAUGE.probed[3]);
  const [towerX, towerY] = reach(count - tower, count);
  assert.ok(towerX > GAUGE.probed[2] && towerY > GAUGE.probed[3]);
  assert.ok(towerX + GAUGE.move[0] <= GAUGE.probed[2] && towerY + GAUGE.move[1] <= GAUGE.probed[3]);
  assert.throws(() => readBeads(new Uint8Array(packed.subarray(0, 100))), /damaged/);
});

test('nobody is told that the moved tower has been printed', () => {
  assert.equal(facts.printedOnHardware, false);
  assert.match(source('src/components/landing/HeroPlate.tsx'), /moved \? 'Not print-tested yet\.'/);
  assert.match(source('src/components/landing/Measured.tsx'), /Nobody has printed a copy that Drawplate moved\./);
  const move = source('src/components/studio/TowerMove.tsx');
  assert.match(source('src/components/studio/useTowerMove.ts'), /DEMO_COPY = 'This is a demo, so the copy is not saved\. Nobody has printed it yet\.'/);
  // It stands with the answer itself, and a copy of your own says the same thing there.
  assert.match(source('src/pages/WorkbenchPage.tsx'), /note=\{example \? DEMO_COPY : 'Nobody has printed a moved tower yet\./);
  assert.match(move, /\{source\?\.file && \(\s*<button[^>]*onClick=\{save\}/, 'and the demo offers no file to print');
});

test('the plate holds still for anyone who asks for less motion, and falls back to pictures', () => {
  const plate = source('src/components/landing/HeroPlate.tsx');
  assert.equal(plate.match(/prefers-reduced-motion: reduce/g).length, 2, 'neither by itself nor from the buttons');
  for (const state of ['sliced', 'moved'])
    for (const theme of ['dark', 'light'])
      assert.ok(fs.statSync(new URL(`public/demo/plate-${state}-${theme}.webp`, root)).size > 10000, `${state} ${theme}`);
  assert.match(source('src/pages/landing.css'), /prefers-reduced-motion: reduce\) \{\s*\.plate-view/);
});

test('a shared link shows the plate, from a full address and at the size it says', () => {
  const page = source('index.html');
  const tag = (name) => new RegExp(`(?:property|name)="${name}"\\s+content="([^"]+)"`).exec(page)?.[1];
  assert.equal(tag('og:image'), 'https://drawplate.dirstein.dev/share.png');
  assert.equal(tag('twitter:card'), 'summary_large_image');
  const png = fs.readFileSync(new URL('public/share.png', root));
  assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [Number(tag('og:image:width')), Number(tag('og:image:height'))]);
  assert.ok(png.length < 500000);
  assert.ok(tag('og:image:alt').includes(`${TOWER.outsideProbedAreaMm} mm`));
});
