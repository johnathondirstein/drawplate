/** A file that is not fully checked leads with what stopped the check, and tiny parts claim no unseen tower. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

let server, engine, stoppingNote, explainProblem, advisoryText, plateOutcome, reviewNotes;

before(async () => {
  const { createServer } = await import('vite');
  server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    appType: 'custom',
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  ({ stoppingNote, explainProblem } = await server.ssrLoadModule('/src/lib/drawplate.ts'));
  ({ advisoryText, plateOutcome, reviewNotes } = await server.ssrLoadModule('/src/lib/plateChecks.ts'));
  engine = await import('../public/pkg/drawplate_wasm.js');
  await engine.default({ module_or_path: fs.readFileSync(new URL('../public/pkg/drawplate_wasm_bg.wasm', import.meta.url)) });
});
after(() => server.close());

const notes = (...codes) => ({ advisories: codes.map((code) => ({ code, detail: '' })) });

test('the note that stopped the check outranks hints listed before it', () => {
  for (const code of ['UNSUPPORTED_NOZZLE_DIAMETER', 'TOWER_CHECK_LIMITED', 'SUPPORT_SETTING_CONFLICT', 'MISSING_NOZZLE', 'TOOL_HEAD_NOT_KNOWN', 'FLOW_LIMIT_NOT_IN_FILE'])
    assert.equal(stoppingNote(notes('REDUNDANT_M109_WAIT', 'WEAK_PEI_SQUISH', code)), code);
  // A missing or conflicting fact is something the owner can fix, so it leads over the tower limit.
  assert.equal(stoppingNote(notes('TOWER_CHECK_LIMITED', 'SUPPORT_SETTING_CONFLICT')), 'SUPPORT_SETTING_CONFLICT');
  for (const hint of ['REDUNDANT_M109_WAIT', 'PA_SENT_WHILE_OFF', 'FLOW_AT_LIMIT', 'BED_HOT_FOR_LATER_MATERIAL', 'STRAY_SETTING_LINE'])
    assert.equal(stoppingNote(notes(hint)), undefined);
});

test('the real engine: conflicting support settings are the reason, not the doubled heat wait', () => {
  const gcode = `; filament_type = PLA;PLA;PLA;PLA
; nozzle_diameter = 0.4,0.4,0.4,0.4
; enable_support = 0
; enable_support = 1
M83
G28
M190 S65
T0
M109 S215
M109 S215
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
G1 X50 Y55 Z0.2 F600
;TYPE:Outer wall
G1 X60 E0.4 F1200
`;
  const { report } = JSON.parse(engine.verify_gcode_receipt_json(new TextEncoder().encode(gcode), '{}'));
  assert.equal(report.verdict, 'INCOMPLETE');
  assert.ok(report.advisories.some((a) => a.code === 'REDUNDANT_M109_WAIT'));
  assert.equal(stoppingNote(report), 'SUPPORT_SETTING_CONFLICT');
  assert.match(advisoryText(stoppingNote(report)), /support settings disagree/);
});

test('the workbench banner asks for the stopping note and never borrows a hint', () => {
  const page = fs.readFileSync(new URL('../src/pages/WorkbenchPage.tsx', import.meta.url), 'utf8');
  assert.match(page, /const stop = stoppingNote\(report\);/);
  assert.match(page, /: stop \? advisoryText\(stop\) : 'Review the sliced file in Snapmaker Orca before printing\.'/);
});

test('a tiny part only mentions the prime tower when this head put plastic in one', () => {
  const marker = {
    code: 'PHANTOM_MULTI_EXTRUDER_VOLUME', line: 1, layer: 1,
    detail: 'Head 2 prints only 1.0 mm^3 of the part (0.10%)',
  };
  const cause = (primeTowerMm3) => explainProblem(marker, {
    headPolymers: ['PLA', 'PETG', 'PLA', 'PLA'],
    heads: [], advisories: [],
    featureExtrusion: { heads: [{ head: 1, primeTowerMm3: 50 }, { head: 2, primeTowerMm3 }] },
  }).cause;
  assert.match(cause(12), /swaps heads and feeds the prime tower for it/);
  assert.doesNotMatch(cause(0), /prime tower/);
  assert.match(cause(0), /swaps heads for it/);
});

test('the real engine: a small part on its own head passes with a note that names it', () => {
  let gcode = `; filament_type = PLA;PLA;PLA;PLA
; nozzle_diameter = 0.4,0.4,0.4,0.4
; layer_height = 0.2
G28
M190 S60
G90
M83
M109 S215 T0
M109 S215 T1
`;
  for (let layer = 1; layer <= 12; layer++) {
    const z = (layer * 0.2).toFixed(2), hop = (layer * 0.2 + 2).toFixed(2);
    gcode += `;LAYER_CHANGE\n;Z:${z}\n;HEIGHT:0.2\n`;
    for (const [head, x, long, lines] of [[0, 40, 100, 5], [1, 200, 8, 1]]) {
      gcode += `G1 Z${hop} F600\nT${head}\nG1 X${x} Y60 F6000\nG1 Z${z} F600\n;TYPE:Outer wall\n`;
      for (let row = 0; row < lines; row++)
        gcode += `G1 X${x} Y${(60 + row * 0.42).toFixed(2)} F6000\nG1 X${x + long} E${(long * 0.035).toFixed(3)} F1200\n`;
    }
  }
  const { report } = JSON.parse(engine.verify_gcode_receipt_json(new TextEncoder().encode(gcode), '{}'));
  assert.equal(report.verdict, 'PASS', JSON.stringify(report.violations));
  const code = 'PHANTOM_MULTI_EXTRUDER_VOLUME';
  assert.equal(report.advisoryCountsByCode[code], 1);
  assert.equal(plateOutcome(report, false), 'notes');
  assert.equal(stoppingNote(report), undefined);
  // The page says this one in its own words, and never as an order to change the print.
  assert.ok(reviewNotes(report).includes(advisoryText(code)));
  assert.notEqual(advisoryText(code), advisoryText('NOT_A_CODE'));
  assert.match(advisoryText(code), /If you meant that, nothing needs changing\./);
  assert.doesNotMatch(advisoryText(code), /strip|merge|remove|delete|waste/i);
});

test('the real engine: many head changes without a prime tower never mention one', () => {
  let gcode = `; filament_type = PLA;PLA;PLA;PLA
; nozzle_diameter = 0.4,0.4,0.4,0.4
; layer_height = 0.2
; enable_prime_tower = 0
G28
M190 S60
G90
M83
M109 S215 T0
M109 S215 T1
`;
  for (let layer = 1; layer <= 35; layer++) {
    const z = (layer * 0.2).toFixed(2), hop = (layer * 0.2 + 2).toFixed(2);
    gcode += `;LAYER_CHANGE\n;Z:${z}\n;HEIGHT:0.2\n`;
    for (const [head, x] of [[0, 40], [1, 160]])
      gcode += `G1 Z${hop} F600\nT${head}\nG1 X${x} Y60 F6000\nG1 Z${z} F600\n;TYPE:Outer wall\nG1 X${x + 60} E2.1 F1200\n`;
  }
  const { report } = JSON.parse(engine.verify_gcode_receipt_json(new TextEncoder().encode(gcode), '{}'));
  assert.equal(report.verdict, 'PASS', JSON.stringify(report.violations));
  assert.ok(report.toolchangeCount > 60);
  assert.ok(report.featureExtrusion.heads.every((h) => !h.primeTowerMm3));
  const code = 'EXCESSIVE_SWAP_BUDGET';
  const note = report.advisories.find((a) => a.code === code);
  // The Studio list, the Studio card and the engine each have their own words for this note.
  const texts = { list: advisoryText(code), card: explainProblem({ line: 0, layer: 1, ...note }, report).cause, engine: note.detail };
  for (const [where, text] of Object.entries(texts)) {
    assert.match(text, /Each change adds time\./, where);
    assert.doesNotMatch(text, /tower/i, where);
  }
});
