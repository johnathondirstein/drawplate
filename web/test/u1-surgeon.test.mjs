/** Moving the prime tower: what it changes, what it refuses, and what the page may say about it. */
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import zlib from 'node:zlib';
import * as model from '../src/lib/surgeonCardModel.ts';
import { canRelocateTower } from '../src/lib/towerCheck.ts';
import { moveTower, partLoops, partOutlines } from '../src/lib/towerSurgeon.ts';
import { relocateTower } from '../src/lib/u1Surgeon.ts';
import { verifyRelocation } from '../src/lib/u1SurgeonVerify.ts';
import { crc32, listZip, md5HexUpper, readZipEntry, repackSlicedPlate } from '../src/lib/u1Zip.ts';

const root = new URL('../', import.meta.url);
const source = (path) => fs.readFileSync(new URL(path, root), 'utf8');
const enc = (text) => new TextEncoder().encode(text);
const dec = (bytes) => new TextDecoder().decode(bytes);
let engine, server, ui, createElement, render;

before(async () => {
  engine = await import('../public/pkg/drawplate_wasm.js');
  engine.initSync({ module: fs.readFileSync(new URL('public/pkg/drawplate_wasm_bg.wasm', root)) });
  const { createServer } = await import('vite');
  server = await createServer({
    root: fileURLToPath(root), appType: 'custom', logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
  });
  ({ createElement } = await import('react'));
  ({ renderToStaticMarkup: render } = await import('react-dom/server'));
  ui = {
    ...(await server.ssrLoadModule('/src/components/studio/SurgeonPreviewCard.tsx')),
    ...(await server.ssrLoadModule('/src/components/studio/TowerMove.tsx')),
    ...(await server.ssrLoadModule('/src/components/studio/useTowerMove.ts')),
    ...(await server.ssrLoadModule('/src/pages/WorkbenchPage.tsx')),
    ...(await server.ssrLoadModule('/src/lib/drawplate.ts')),
  };
});
after(() => server?.close());

/* Small prints with a labelled prime tower. The real engine passes each of them. */

const PER_MM = (0.5 * 0.2) / (Math.PI * 0.875 ** 2);
const n = (v) => String(Number(v.toFixed(5)));
/** `parts` are [x, y, width, depth]. The tower is 20 mm wide and deep from its front left corner. */
function slice({ tower: [tx, ty], parts, layers = 3 }) {
  const out = ['; nozzle_diameter = 0.4,0.4,0.4,0.4', '; filament_type = PLA;PLA;PLA;PLA',
    '; printer_model = Snapmaker U1', 'M140 S60', 'M190 S60', 'G28', 'G90', 'M83', 'BED_MESH_CALIBRATE PROBE_COUNT=11,11'];
  parts.forEach(([x, y, w, h], i) => out.push(
    `EXCLUDE_OBJECT_DEFINE NAME=p${i} CENTER=${x + w / 2},${y + h / 2} POLYGON=[[${x},${y}],[${x + w},${y}],[${x + w},${y + h}],[${x},${y + h}]]`));
  out.push('T1', 'M109 S220 T1', 'T0', 'M109 S220 T0', 'G1 Z5 F3000');
  let tool = 0;
  for (let layer = 1; layer <= layers; layer += 1) {
    const z = n(0.2 * layer);
    out.push(';LAYER_CHANGE', `;Z:${z}`, ';HEIGHT:0.2');
    parts.forEach(([x, y, w, h], i) => {
      out.push(`EXCLUDE_OBJECT_START NAME=p${i}`, `G1 X${x + 1} Y${y + 1} F12000`, `G1 Z${z} F3000`, ';TYPE:Outer wall', ';WIDTH:0.5', 'G1 F1800');
      for (const [px, py, d] of [[x + w - 1, y + 1, w - 2], [x + w - 1, y + h - 1, h - 2], [x + 1, y + h - 1, w - 2], [x + 1, y + 1, h - 2]])
        out.push(`G1 X${px} Y${py} E${n(d * PER_MM)}`);
      out.push(`EXCLUDE_OBJECT_END NAME=p${i}`, 'G1 E-0.8 F1800', 'G1 Z5 F3000');
    });
    tool = 1 - tool;
    out.push(';TYPE:Prime tower', ';WIDTH:0.5', '; CP TOOLCHANGE START', '; WIPE_TOWER_START',
      `T${tool}`, `M109 S220 T${tool}`, `G1 X${tx} Y${ty} F12000`, `G1 Z${z} F3000`, 'G1 F1800');
    let x = tx;
    for (let row = 0; row <= 20; row += 1) {
      if (row) out.push(`G1 Y${n(ty + row)} E${n(PER_MM)}`);
      x = x === tx ? tx + 20 : tx;
      out.push(`G1 X${n(x)} E${n(20 * PER_MM)}`);
    }
    out.push('; WIPE_TOWER_END', '; CP TOOLCHANGE END', 'G1 E-0.8 F1800', 'G1 Z5 F3000');
  }
  out.push('M104 S0 T0', 'M104 S0 T1', 'M140 S0', '');
  return enc(out.join('\n'));
}
/** The tower stands behind the probed area, and there is room for it inside. */
const behind = () => slice({ tower: [150, 190], parts: [[90, 60, 30, 130], [180, 60, 20, 60]] });
/** The tower reaches past the back edge, and the one small part leaves it no probed area to fit in. */
const pastEdge = () => slice({ tower: [120, 252], parts: [[110, 110, 18, 18]] });
/** Every spot in the probed area is too close to a part. The parts are outlines, so none is wide enough to hold a tower. */
const full = () => slice({ tower: [150, 200], parts: [90, 118, 146, 174].map((x) => [x, 60, 26, 130]) });

/** The page's worker with the real engine behind it, in this process. */
const calls = [];
const worker = {
  async previewGcode(bytes, options = {}) {
    calls.push('previewGcode');
    const p = engine.extract_gcode_preview_bytes(bytes, JSON.stringify(options));
    return { meta: JSON.parse(p.metadataJson()), receipt: JSON.parse(p.receiptJson()) };
  },
  async inspectSliced(file) {
    return JSON.parse(engine.inspect_sliced_3mf(await raw(file)));
  },
  async extractPlate(file, entry) {
    return new Uint8Array(engine.extract_sliced_plate(await raw(file), entry));
  },
};
const raw = async (file) => (file instanceof Blob ? new Uint8Array(await file.arrayBuffer()) : file);
const reportOf = (bytes) => JSON.parse(engine.verify_gcode_bytes(bytes, '{}'));
/** Opens loose G-code the way the page does, then moves its tower. */
async function move(gcode, over = {}) {
  const shown = await worker.previewGcode(gcode, { preset: 'auto' });
  return moveTower({ file: new Blob([gcode]), receiptId: shown.receipt.receiptId, worker, ...over });
}
const okay = (proof) => ['I1', 'I2', 'I3', 'I4', 'I5'].map((k) => proof[k].ok);
const lead = (m) => model.cardLead(m.repair, m.proof).join(' ').replaceAll('\u00a0', ' ');
const card = (m) => render(createElement(ui.SurgeonPreviewCard, { move: m }));
const words = (html) => html.replace(/<[^>]+>/g, '|').replaceAll('\u00a0', ' ').replaceAll('&#x27;', "'");

/* When it is offered */

test('the move is offered for the two tower notes on a print that passed, and "Try a fix" is not', () => {
  const report = (verdict, notes) => ({ verdict, advisoryCountsByCode: notes, violationCountsByCode: {} });
  for (const code of ['PRIME_TOWER_OUTSIDE_MESH', 'PRIME_TOWER_PAST_EDGE']) {
    assert.equal(canRelocateTower(report('PASS', { [code]: 1 })), true);
    assert.equal(ui.canRepair(report('PASS', { [code]: 1 })), false, 'a note is not a problem');
    assert.equal(ui.canRepair({ violationCountsByCode: { [code]: 1 } }), false, 'and never on the automatic fix list');
    for (const verdict of ['FAIL', 'INCOMPLETE', 'INVALID']) assert.equal(canRelocateTower(report(verdict, { [code]: 1 })), false);
    assert.equal(canRelocateTower(report('PASS', { [code]: 0 })), false);
  }
  assert.equal(canRelocateTower(report('PASS', { PRIME_TOWER_MIXED_MATERIAL_RISK: 1 })), false);
  assert.equal(canRelocateTower(report('PASS', undefined)), false, 'an older engine gives no totals');
  assert.match(source('src/lib/drawplate.ts'), /const REPAIRABLE = \['VOLUMETRIC_OVERFLOW', 'COLD_EXTRUSION'\];/);
});

test('the offer is the one main button of the answer, and only on a print with the settings in the file', () => {
  const read = engine.extract_gcode_preview_bytes(behind(), '{}');
  const meta = JSON.parse(read.metadataJson());
  const segments = new Float32Array(read.takeSegments());
  const { report } = meta;
  const copy = { stem: 'part-fixed', ending: '.gcode' };
  const check = (extra = {}, of = report) => ({
    ticket: {}, original: { meta: { ...meta, report: of }, segments, receipt: { receiptId: 'r' } }, source: { origin: 'user', file: new Blob([]) }, custom: false, ...extra,
  });
  /** The answer and the proof under it, as the page draws them from the one hook they share. */
  const Shown = ({ check }) => {
    const tower = ui.useTowerMove(check);
    return createElement('div', { 'data-offered': tower.offered },
      tower.offered && createElement(ui.TowerBanner, { tower, copy, pastEdge: false, alone: true, subject: 'Plate 1', example: false, open() {}, spools: { label: 'Check loaded spools', act() {} } }),
      createElement(ui.TowerMove, { check, copy, tower }));
  };
  const show = (of) => render(createElement(Shown, { check: of }));
  const html = show(check());
  assert.match(html, /class="btn btn-large btn-primary">Move prime tower</);
  assert.equal(html.match(/Move prime tower/g).length, 1, 'it is offered once');
  // A tower that can tear loose never stands under a green "Passed". That the file check passed is still said.
  assert.match(html, /Read this first<[\s\S]*The prime tower can tear loose[\s\S]*The file check itself passed\./);
  assert.doesNotMatch(html, /Passed, read the note|data-verdict="(?:notes|pass)"/);
  assert.equal(html.match(/btn-primary/g).length, 1, 'and the main button stays the only one');
  assert.doesNotMatch(html, /Save moved copy|What moving the tower changed/, 'nothing is claimed before the press');
  for (const hidden of [check({ custom: true }), check({ source: { origin: 'example' } }), check({}, { ...report, advisoryCountsByCode: {} }), check({}, { ...report, verdict: 'FAIL' }), check({ original: undefined })])
    assert.equal(show(hidden), '<div data-offered="false"></div>');
  // The page asks the same question before it draws that answer, and has no other way to the button.
  const page = source('src/pages/WorkbenchPage.tsx');
  assert.match(page, /if \(passed && tower\?\.offered\)\s*return \(\s*<TowerBanner/);
  assert.equal(page.match(/<TowerBanner\b/g).length, 1);
});

test('the surgeon and its card are fetched on the press, and no page asks for them sooner', () => {
  const src = new URL('src/', root);
  const files = fs.readdirSync(src, { recursive: true }).filter((f) => /\.tsx?$/.test(f));
  const heavy = /^(?:import|export)\s+(?!type\b)[^;]*?from\s+'[^']*\/(towerSurgeon|SurgeonPreviewCard|surgeonCardModel|u1Surgeon|u1SurgeonVerify|u1Zip)(?:\.ts)?';/gm;
  const own = ['towerSurgeon.ts', 'SurgeonPreviewCard.tsx', 'surgeonCardModel.ts', 'u1Surgeon.ts', 'u1SurgeonVerify.ts'];
  const early = files.filter((f) => !own.includes(f.split(/[\\/]/).at(-1)) && source('src/' + f).match(heavy));
  assert.deepEqual(early, []);
  assert.deepEqual(files.filter((f) => /from '[^']*\/TowerMove'/.test(source('src/' + f))).map((f) => f.split(/[\\/]/).at(-1)), ['PrintDetails.tsx']);
  assert.match(source('src/components/studio/useTowerMove.ts'), /import\('\.\.\/\.\.\/lib\/towerSurgeon'\)/);
  for (const f of files) assert.doesNotMatch(source('src/' + f), /u1Kinematics/, f + ' has no print time estimate of its own');
});

/* The move itself, against the real engine */

/**
 * A real slice from the owner's computer. They are too large for the repository. They are extra cases
 * in a test and not tests of their own, because the number of passing tests is published and has to be
 * the same on every computer. A run without them says so.
 */
function realSlice(t, path) {
  const file = new URL('../scratch/' + path, root);
  if (fs.existsSync(file)) return new Uint8Array(fs.readFileSync(file));
  t.diagnostic(`Not checked here, the slice is not in the repository: ${path}`);
}

test('a tower behind the probed area moves inside it, and the note about it is gone', async (t) => {
  const gcode = behind();
  assert.equal(reportOf(gcode).advisoryCountsByCode.PRIME_TOWER_OUTSIDE_MESH, 1);
  const kept = gcode.slice();
  const m = await move(gcode);
  assert.deepEqual(okay(m.proof), [true, true, true, true, true]);
  assert.equal(m.repair.region, 'mesh');
  assert.deepEqual(model.cardHeadline(m.repair, m.proof), { word: 'Repaired', tone: 'safe' });
  assert.match(lead(m), /moved 20\.5 mm toward the front, into the area the U1 probes\. No part moved\.$/);
  assert.equal(m.copy.ending, '.gcode');
  const again = reportOf(m.copy.bytes);
  assert.equal(again.verdict, 'PASS');
  assert.equal(again.advisoryCountsByCode.PRIME_TOWER_OUTSIDE_MESH ?? 0, 0);
  assert.deepEqual(gcode, kept, 'the original is untouched');
  assert.deepEqual(again.layer1BoundsMm, reportOf(gcode).layer1BoundsMm);

  // The drawing shows what is printed on Layer 1. The outline from the file is only a dashed line.
  assert.deepEqual(m.loops, [
    [[91, 61], [119, 61], [119, 189], [91, 189], [91, 61]],
    [[181, 61], [199, 61], [199, 119], [181, 119], [181, 61]],
  ]);
  const drawn = card(m);
  assert.match(drawn, /<path class="surgeon-part" d="M91,209 119,209 119,81 91,81 91,209ZM181,209 /);
  assert.equal(drawn.match(/<polygon class="surgeon-group"/g).length, 2);
  assert.match(source('src/components/studio/surgeon.css'), /\.surgeon-group \{\s*fill: none;/);
  assert.match(drawn, /viewBox="-6 -6 282 282"/);
  // Moves the drawing does not follow leave the outlines alone on the plate.
  assert.deepEqual(partLoops(enc(dec(gcode).replace(';LAYER_CHANGE', ';LAYER_CHANGE\nG91\nG1 X5\nG90'))), []);
  assert.deepEqual(partLoops(enc(dec(gcode).replace(';LAYER_CHANGE', ';LAYER_CHANGE\nG91\nG1 Z1.5\nG90\nG3 Z.6 I-.8 J-.9 P1'))), m.loops, 'a lift is not a move');

  const atlas = realSlice(t, 'fable-winners/out/proof-print/fit-atlas.gcode');
  if (!atlas) return;
  const r = await move(atlas);
  assert.deepEqual(okay(r.proof), [true, true, true, true, true]);
  assert.deepEqual(r.proof.engine.removedCodes, ['PRIME_TOWER_OUTSIDE_MESH']);
  assert.deepEqual(r.proof.engine.addedCodes, []);
  assert.equal(model.cardHeadline(r.repair, r.proof).word, 'Repaired');
  assert.match(lead(r), /moved 10\.6 mm left and 14\.8 mm toward the front/);
  assert.ok(r.copy);
});

test('a tower past the back edge comes back in, and the card says what is left', async (t) => {
  const gcode = pastEdge();
  assert.deepEqual(reportOf(gcode).advisoryCountsByCode, { PRIME_TOWER_OUTSIDE_MESH: 1, PRIME_TOWER_PAST_EDGE: 1 });
  const m = await move(gcode);
  assert.ok(m.proof.ok && m.repair.partial && m.copy);
  const [left, top, wide] = card(m).match(/viewBox="(-?\d+) (-?\d+) (\d+)/).slice(1).map(Number);
  const [x0, y0, x1, y1] = m.repair.towerBoxBefore;
  assert.ok(270 - y1 >= top + 6 && 270 - y0 <= top + wide - 6 && x0 >= left + 6 && x1 <= left + wide - 6, 'the old tower is drawn whole');
  assert.deepEqual(reportOf(m.copy.bytes).advisoryCountsByCode, { PRIME_TOWER_OUTSIDE_MESH: 1 });
  assert.deepEqual(model.cardHeadline(m.repair, m.proof), { word: 'Partly repaired', tone: 'warn' });
  assert.match(lead(m), /no longer reaches past the back edge/);
  assert.match(lead(m), /still up to [\d.]+ mm outside the area the U1 probes, because the tower is bigger than that area\. That note stays, and the tower can still come loose there\./);

  const rear = realSlice(t, 'completion/exam/files/E_multi/E_multi_013/plate_1.gcode');
  if (!rear) return;
  const r = await move(rear);
  assert.deepEqual(okay(r.proof), [true, true, true, true, true]);
  assert.deepEqual(r.proof.engine.removedCodes, ['PRIME_TOWER_PAST_EDGE']);
  assert.equal(r.proof.engine.after.advisoryCountsByCode.PRIME_TOWER_OUTSIDE_MESH, 1);
  assert.equal(model.cardHeadline(r.repair, r.proof).word, 'Partly repaired');
  assert.match(lead(r), /no longer reaches past the back edge .* still up to 86\.6 mm outside the area the U1 probes/);
});

test('no free spot means no copy, the same bytes and a plain reason', async () => {
  const gcode = full();
  const direct = relocateTower(gcode);
  assert.equal(direct.status, 'fail-closed');
  assert.equal(direct.bytes, gcode, 'the very same bytes come back');
  const m = await move(gcode);
  assert.equal(m.copy, undefined);
  assert.equal(m.proof, null);
  assert.equal(model.cardHeadline(m.repair, null).word, 'Not repaired');
  assert.match(lead(m), /There is no free spot that keeps the tower 6 mm away from your parts\..* Your file was not changed\.$/);
});

test('files the surgeon cannot read for certain are refused untouched', () => {
  const text = dec(behind());
  for (const [what, changed] of [
    ['line numbers', text.split('\n').map((l, i) => (/^G/.test(l) ? `N${i} ${l}` : l)).join('\n')],
    ['a moved origin', text.replace('G1 Z5 F3000', 'G92 X10\nG1 Z5 F3000')],
    ['an absurd coordinate', text.replace('G1 X91 Y61', 'G1 X9100000 Y61')],
    ['two towers', text.replace(';TYPE:Outer wall', ';TYPE:Prime tower')],
  ]) {
    const bytes = enc(changed);
    const r = relocateTower(bytes);
    assert.equal(r.status, 'fail-closed', what);
    assert.equal(r.bytes, bytes, what);
  }
  const bytes = behind();
  for (const options of [{ clearanceMm: -1 }, { clearanceMm: NaN }, { gridCellMm: 0 }, { ownershipPadMm: 5000 }])
    assert.equal(relocateTower(bytes, options).status, 'fail-closed', JSON.stringify(options));
  const moved = relocateTower(bytes);
  assert.equal(relocateTower(moved.bytes.slice()).status, 'not-needed', 'a second pass has nothing to do');
});

test('the second reader catches a moved part, a changed amount, a bent tower and a new finding', () => {
  const gcode = behind();
  const { bytes, region } = relocateTower(gcode);
  const good = dec(bytes);
  const view = (b) => ({ ...reportOf(b), violationCodes: [], advisoryCodes: [] });
  const read = (text, as = view) => verifyRelocation(gcode, enc(text), { region }, as);
  assert.ok(read(good).ok);
  const first = (text, from, to) => {
    assert.ok(text.includes(from), from);
    return text.replace(from, to);
  };
  assert.equal(read(first(good, 'G1 X119 Y61 ', 'G1 X119.5 Y61 ')).I1.ok, false, 'a part line moved');
  assert.equal(read(first(good, `E${n(20 * PER_MM)}`, `E${n(21 * PER_MM)}`)).I2.ok, false, 'more filament');
  assert.equal(read(good.replace(/G1 X170 E/, 'G1 X169 E')).I5.ok, false, 'one tower line is short');
  const added = (b) => (b === gcode ? view(b) : { ...view(b), advisoryCountsByCode: { FLOW_AT_LIMIT: 1 } });
  assert.equal(read(good, added).I4.ok, false, 'a new note');
  assert.equal(read(good, (b) => ({ ...view(b), advisoryCountsByCode: undefined })).I4.ok, false, 'no totals to compare');
  assert.equal(verifyRelocation(gcode, enc(good), { region }).ok, false, 'without the engine nothing is proven');
});

test('a copy is offered only when the engine passes it, and only for the file on screen', async () => {
  const gcode = behind();
  assert.equal(await move(gcode, { receiptId: 'another' }), 'changed');
  /** The real engine, with its answer about the copy changed. */
  const lying = (change) => {
    let seen = 0;
    return { ...worker, async previewGcode(...args) {
      const answer = await worker.previewGcode(...args);
      if (++seen === 2) change(answer);
      return answer;
    } };
  };
  for (const [what, change] of [
    ['a failed copy', (a) => (a.meta.report.verdict = 'FAIL')],
    ['a receipt that failed', (a) => (a.receipt.claim.verdict = 'FAIL')],
    ['an unfinished check', (a) => (a.receipt.claim.incompleteCoverage = true)],
    ['other settings', (a) => (a.receipt.claim.policySha256 = 'x')],
    ['a first layer off the heated middle', (a) => (a.meta.report.layer1BoundsMm = [1, 100, 120, 120])],
    ['a new note', (a) => (a.meta.report.advisoryCountsByCode.FLOW_AT_LIMIT = 1)],
  ])
    assert.equal((await move(gcode, { worker: lying(change) })).copy, undefined, what);
  await assert.rejects(move(gcode, { worker: { ...worker, previewGcode: async () => { throw new Error('stopped'); } } }));
});

/* The archive */

/** A small .gcode.3mf made here, with Node's own compressor. */
function archive(files) {
  const local = [], central = [];
  let offset = 0;
  for (const [name, data] of files) {
    const packed = zlib.deflateRawSync(data), title = Buffer.from(name);
    const head = Buffer.alloc(26);
    head.writeUInt16LE(20, 0);
    head.writeUInt16LE(8, 4);
    head.writeUInt32LE(crc32(data), 10);
    head.writeUInt32LE(packed.length, 14);
    head.writeUInt32LE(data.length, 18);
    head.writeUInt16LE(title.length, 22);
    const tail = Buffer.alloc(14);
    tail.writeUInt32LE(offset, 10);
    const record = Buffer.concat([Buffer.from('PK\x03\x04'), head, title, packed]);
    local.push(record);
    central.push(Buffer.from('PK\x01\x02'), Buffer.from([20, 0]), head, tail, title);
    offset += record.length;
  }
  const directory = Buffer.concat(central), end = Buffer.alloc(18);
  end.writeUInt16LE(files.length, 4);
  end.writeUInt16LE(files.length, 6);
  end.writeUInt32LE(directory.length, 8);
  end.writeUInt32LE(offset, 12);
  return new Uint8Array(Buffer.concat([...local, directory, Buffer.from('PK\x05\x06'), end]));
}
const md5 = (data) => createHash('md5').update(data).digest('hex').toUpperCase();
const twoPlates = () => [
  ['[Content_Types].xml', enc('<Types/>')],
  ['Metadata/plate_1.gcode', enc('G28\n')],
  ['Metadata/plate_1.gcode.md5', enc(md5('G28\n'))],
  ['Metadata/plate_2.gcode', behind()],
  ['Metadata/plate_2.gcode.md5', enc(md5(behind()))],
];
const entry = 'Metadata/plate_2.gcode';
/** The archive's own list is not what is tested here, so its settings are left empty. */
const inArchive = { ...worker, inspectSliced: async () => ({ archiveNozzlesMm: [], archivePolymers: [], archiveFlowLimitsMm3S: [] }) };
async function moveInArchive(files, use = inArchive) {
  const { archiveSettings } = await import('../src/lib/archiveSettings.ts');
  const shown = await worker.previewGcode(behind(), archiveSettings(await use.inspectSliced()));
  return moveTower({ file: new Blob([archive(files)]), entryName: entry, receiptId: shown.receipt.receiptId, worker: use });
}

test('a plate from a .gcode.3mf goes back into its archive, and nothing else in there changes', async () => {
  const files = twoPlates();
  const { copy, proof } = await moveInArchive(files);
  assert.ok(proof.ok);
  assert.deepEqual([copy.ending, copy.plainOnly], ['.gcode.3mf', false]);
  const list = listZip(copy.bytes);
  assert.ok(list.ok);
  assert.deepEqual(list.value.entries.map((e) => e.name), files.map(([name]) => name));
  const inside = Object.fromEntries(list.value.entries.map((e) => [e.name, readZipEntry(copy.bytes, e).value]));
  for (const [name, data] of files.slice(0, 3)) assert.deepEqual(inside[name], data, name);
  assert.equal(dec(inside[entry + '.md5']), md5(inside[entry]), 'the checksum is the one of the moved plate');
  const { bytes } = relocateTower(behind());
  assert.deepEqual(inside[entry], bytes.slice());
  assert.deepEqual(new Uint8Array(engine.extract_sliced_plate(copy.bytes, entry)), inside[entry], 'the engine reads it back');
});

test('an archive that cannot be packed again gives plain G-code, and says so', async () => {
  const files = twoPlates();
  files[4][1] = enc(md5('something else'));
  const wrong = await moveInArchive(files);
  assert.deepEqual([wrong.copy.ending, wrong.copy.plainOnly], ['.gcode', true]);
  let read = 0;
  const other = { ...inArchive, extractPlate: async (...a) => (++read === 2 ? enc('G28\n') : worker.extractPlate(...a)) };
  assert.equal((await moveInArchive(twoPlates(), other)).copy.plainOnly, true, 'a plate that reads back differently');
  assert.equal(md5HexUpper(enc('abc')), md5('abc'));
  assert.equal(repackSlicedPlate(archive(files).slice(0, 200), 2, enc('G28\n')).ok, false, 'a cut-off archive');
});

/* What the card says */

test('"Repaired" is said only when all five checks passed and no tower note is left', async () => {
  const { repair, proof } = await move(behind());
  const word = (r, p) => model.cardHeadline(r, p).word;
  assert.equal(word(repair, proof), 'Repaired');
  for (const key of ['I1', 'I2', 'I3', 'I4', 'I5'])
    assert.equal(word(repair, { ...proof, ok: false, [key]: { ok: false, detail: '' } }), 'Moved, but a check failed', key);
  const notRun = { ...proof, ok: false, I4: { ok: false, detail: '' }, engine: { ...proof.engine, ran: false } };
  assert.equal(word(repair, notRun), 'Moved, not fully checked');
  assert.equal(word(repair, { ...proof, ok: false }), 'Moved, not fully checked');
  assert.equal(word(repair, null), 'Moved, not checked');
  assert.equal(word({ ...repair, partial: true }, proof), 'Partly repaired');
  for (const code of ['PRIME_TOWER_OUTSIDE_MESH', 'PRIME_TOWER_PAST_EDGE']) {
    const left = { ...proof, engine: { ...proof.engine, after: { ...proof.engine.after, advisoryCountsByCode: { [code]: 1 } } } };
    assert.equal(word(repair, left), 'Partly repaired', code);
  }
  for (const status of ['fail-closed', 'not-needed']) assert.doesNotMatch(word({ ...repair, status }, proof), /^(Partly r|R)epaired/);
  assert.notEqual(word({ ...repair, towerBoxAfter: null }, proof), 'Repaired');
  assert.match(model.cardLead(repair, null).join(' '), /there is no copy to save/);
});

test('every card is in plain words, holds the honest note, and never sets its own style', async () => {
  const [good, partly, none] = [await move(behind()), await move(pastEdge()), await move(full())];
  const failed = { ...good, copy: undefined, proof: { ...good.proof, ok: false, I2: { ok: false, detail: 'E jump 1e-9' } } };
  for (const m of [good, partly, none, failed]) {
    const html = card(m), text = words(html);
    assert.doesNotMatch(text, /\bI[1-5]\b|fail-closed|coupon|[A-Z]+_[A-Z]+|\d+e-\d|NaN|Infinity|undefined|null|invariant|envelope|adaptive/i);
    assert.doesNotMatch(html, /style=/);
    assert.equal(text.includes(model.HONESTY_NOTE), m !== none, 'a move is always called untested');
  }
  assert.match(words(card(good)), /5 of 5 checks passed/);
  assert.match(words(card(failed)), /4 of 5 checks passed/);
  assert.match(words(card(partly)), /Partly repaired/);
  assert.equal(model.HONESTY_NOTE,
    "Software-proven geometry move, not yet physically print-tested. Check the moved prime tower in Snapmaker Orca's preview before printing.");
});

test('every reason the surgeon can give has words of its own, or the careful ones', () => {
  const surgeon = source('src/lib/u1Surgeon.ts');
  const body = surgeon.slice(surgeon.indexOf('export function relocateTower('), surgeon.indexOf('capability 2: line tools'));
  const reasons = [...body.matchAll(/finish\(\s*'fail-closed',\s*(['`])([\s\S]*?)\1/g)].map((m) => m[2]);
  assert.ok(reasons.length >= 10, `only ${reasons.length} were read`);
  for (const reason of [...reasons, null, 'something new']) {
    assert.match(model.refusal(reason), /^[A-Z].*\.$/);
    assert.doesNotMatch(model.refusal(reason), /\$\{|extrusion|retarget|stitch|relative-mode/, reason);
  }
  assert.equal(model.mm(0.04), 'under 0.1\u00a0mm', 'a real distance is never shown as none');
  assert.equal(partOutlines(enc('EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[1,2],["x",3]]\nEXCLUDE_OBJECT_DEFINE NAME=b')).length, 0);
});

/* How it looks */

test('every word and mark on the card can be read in light, in dark and on a dark band', () => {
  const css = source('src/index.css'), own = source('src/components/studio/surgeon.css');
  const tokens = (sheet, selector) => {
    const from = sheet.indexOf('\n' + selector + ' {');
    assert.ok(from >= 0, selector);
    return Object.fromEntries([...sheet.slice(from, sheet.indexOf('}', from)).matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1], m[2]]));
  };
  const light = (hex) => [1, 3, 5].reduce((sum, i, k) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return sum + [0.2126, 0.7152, 0.0722][k] * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  }, 0);
  const contrast = (a, b) => {
    const [hi, lo] = [light(a), light(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
  };
  const grounds = ['paper', 'surface', 'surface-subtle'];
  const text = [
    ...grounds.flatMap((on) => [['ink', on], ['ink-muted', on]]),
    ...['paper', 'surface'].flatMap((on) => [['safe-text', on], ['warn-text', on], ['fault-text', on]]),
    ['safe-text', 'safe-wash'], ['warn-text', 'warn-wash'], ['fault-text', 'fault-wash'],
  ];
  const marks = [['safe', 'stage'], ['fault', 'stage'], ['hold', 'stage'], ['ink', 'stage'], ['bar', 'surface-hover']];
  const ceramic = tokens(css, ':root'), slate = tokens(css, "[data-theme='slate']");
  const band = { ...ceramic, ...tokens(css, '.obsidian'), ...tokens(own, '.obsidian .surgeon-card') };
  band.paper = ceramic.band;
  for (const [name, t] of Object.entries({ ceramic, slate, band }))
    for (const [pairs, floor] of [[text, 4.5], [marks, 3]])
      for (const [front, back] of pairs)
        assert.ok(contrast(t[front], t[back]) >= floor, `${name}: ${front} on ${back} is ${contrast(t[front], t[back]).toFixed(2)}`);

  // Each text color in the sheet is one of those tested above, and each size is on the page's scale.
  for (const [, color] of own.matchAll(/(?:^|[\s;{])color: var\(--([\w-]+)\)/g)) assert.ok(text.some(([front]) => front === color), color);
  for (const [, size] of own.matchAll(/font-size: ([^;]+);/g)) {
    // A name may point at another size, and a size that grows with the page starts at its smallest.
    const smallest = (name) => {
      const value = new RegExp(`${name}: ([^;]+);`).exec(css)[1];
      const next = /^var\((--[\w-]+)\)$/.exec(value);
      return next ? smallest(next[1]) : Number(/^(?:clamp\()?([\d.]+)rem/.exec(value)[1]);
    };
    assert.ok(smallest(/var\((--[\w-]+)\)/.exec(size)[1]) * 16 >= 13, size);
  }
  for (const [, radius] of own.matchAll(/border-radius: ([^;]+);/g)) assert.equal(radius, 'var(--r-control)');
});
