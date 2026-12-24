/** The support close-up may only say what matched lines and named materials show. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

let server, engine, supportReview, SupportDetail, createElement, render;

before(async () => {
  const { createServer } = await import('vite');
  server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    appType: 'custom',
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  ({ createElement } = await import('react'));
  ({ renderToStaticMarkup: render } = await import('react-dom/server'));
  ({ supportReview } = await server.ssrLoadModule('/src/lib/support.ts'));
  ({ SupportDetail } = await server.ssrLoadModule('/src/components/studio/SupportDetail.tsx'));
  engine = await import('../public/pkg/drawplate_wasm.js');
  await engine.default({ module_or_path: fs.readFileSync(new URL('../public/pkg/drawplate_wasm_bg.wasm', import.meta.url)) });
});
after(() => server.close());

// Layer 1 is a PLA top surface, layer 2 a PETG interface on it, layer 3 a PLA bridge over that.
const layers = ({ top, third = 'Bridge' }) => `; filament_type = PLA;PETG;PLA;PLA
; nozzle_diameter = 0.4,0.4,0.4,0.4
; support_interface_top_layers = ${top}
; support_interface_bottom_layers = 2
M83
G28
M190 S65
T0
M109 S215
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
EXCLUDE_OBJECT_START NAME=arch
G1 X50 Y55 Z0.2 F600
;TYPE:Top surface
G1 X60 E0.4 F1200
EXCLUDE_OBJECT_END NAME=arch
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
G1 Z1 F600
T1
M109 S240
G1 Z0.4 F600
EXCLUDE_OBJECT_START NAME=arch
G1 X55 Y50 F6000
;TYPE:Support interface
G1 Y60 E0.4 F1200
EXCLUDE_OBJECT_END NAME=arch
;LAYER_CHANGE
;Z:0.6
;HEIGHT:0.2
G1 Z1 F600
T0
M109 S215
G1 Z0.6 F600
EXCLUDE_OBJECT_START NAME=arch
G1 X50 Y57 F6000
;TYPE:${third}
G1 X60 E0.4 F1200
EXCLUDE_OBJECT_END NAME=arch
`;

const read = (gcode) =>
  JSON.parse(engine.verify_gcode_receipt_json(new TextEncoder().encode(gcode), '{}')).report;

const data = { segments: new Float32Array(), meta: { layerZMm: [0.2, 0.4, 0.6], layerSegmentOffsets: [0, 0, 0, 0], decimated: false } };
const markup = (review) => render(createElement(SupportDetail, { data, review, plate: () => {} }));

test('a matched bridge names both materials, heads and layers', () => {
  const review = supportReview(read(layers({ top: 1 })));
  const [roof, base] = review.spots;
  assert.equal(roof.title, 'PETG interface under this PLA bridge');
  assert.equal(roof.fix, undefined);
  assert.equal(base.title, 'PETG interface on this PLA surface');
  const html = markup(review);
  assert.match(html, /Head 2, layer 2<\/span>/);
  assert.match(html, /Head 1, layer 3<\/span>/);
  assert.match(html, /PETG on Head 2, layer 2, Z 0\.4 mm, line \d+/);
  assert.doesNotMatch(html, /·/, 'nothing is joined with a middle dot');
  assert.match(html, /X 55\.0, Y 57\.0 mm/);
  assert.match(html, /The lines cross at X 55, Y 57 mm\./);
  assert.match(html, /One crossing shows one spot/);
  assert.match(html, /Whether the support will come off cleanly/);
  assert.match(html, /Back to plate/);
});

test('PETG at the base is never reported as reaching the underside', () => {
  const review = supportReview(read(layers({ top: 0, third: 'Inner wall' })));
  assert.equal(review.spots.length, 1);
  assert.equal(review.spots[0].roof, false);
  assert.match(review.spots[0].fix, /Top interface layers is 0 .* asks for no interface under bridges/);
  const html = markup(review);
  assert.doesNotMatch(html, /under this PLA bridge/);
  assert.match(html, /Any support interface under a bridge\. None was matched\./);
});

/* The cases below shape the report directly. */

const feature = (head, over) => ({ head, modelMm3: 0, supportBodyMm3: 0, supportInterfaceMm3: 0, primeTowerMm3: 0, otherMm3: 0, ...over });
const crossing = (supportHead, supportLayer, over = {}) => ({
  supportHead, supportLayer, supportLine: 10, supportZMm: 1, modelHead: 1, modelLayer: supportLayer + 1,
  modelLine: 20, modelZMm: 1.2, supportPathMm: [[0, 1], [2, 1]], modelPathMm: [[1, 0], [1, 2]], xyMm: [1, 1], ...over,
});
const report = ({ heads, evidence = {}, ...extra }) => ({
  verdict: 'PASS',
  headPolymers: ['PLA', 'PETG', 'PLA', 'PLA'],
  materialSources: ['detected', 'detected', 'detected', 'detected'],
  heads: [0, 1, 2, 3].map((i) => ({ used: heads.some((h) => h.head === i + 1) })),
  advisories: [],
  featureExtrusion: {
    heads,
    supportLayers: {
      topLayers: 2, bottomLayers: 2, topSpacingMm: 0, bottomSpacingMm: 0, settingsConflict: false,
      interfaceByHead: [[], [], [], []], rangesIncomplete: false, underBridge: null, aboveSurface: null,
      bodyUnderBridge: null, bodyAboveSurface: null, searchLimited: false, ...evidence,
    },
  },
  ...extra,
});
const petgTower = [feature(1, { modelMm3: 100 }), feature(2, { primeTowerMm3: 20 })];

test('a PLA support under a PLA bridge says what to change, with PETG at the base named', () => {
  const review = supportReview(report({
    heads: [feature(1, { modelMm3: 100, supportBodyMm3: 40 }), feature(2, { supportInterfaceMm3: 5 })],
    evidence: {
      topLayers: 0,
      bodyUnderBridge: crossing(1, 54),
      aboveSurface: crossing(2, 7),
    },
  }));
  assert.equal(review.spots[0].title, 'PLA support under this PLA bridge');
  assert.match(review.spots[0].fix, /PETG is at the support base on layer 7\. Top interface layers is 0/);
  assert.match(review.spots[0].fix, /choose PETG for Support\/raft interface/);
});

test('advice is not offered for what the file already does, or for other plastics', () => {
  const already = supportReview(report({
    heads: [feature(1, { modelMm3: 100, supportBodyMm3: 40 }), feature(2, { supportInterfaceMm3: 5 })],
    evidence: { underBridge: crossing(2, 7), bodyUnderBridge: crossing(1, 54) },
  }));
  assert.equal(already.spots[1].title, 'PLA support under this PLA bridge');
  assert.equal(already.spots[1].fix, undefined);
  const flexible = supportReview(report({
    heads: [feature(1, { modelMm3: 100 }), feature(2, { supportInterfaceMm3: 5 })],
    headPolymers: ['TPU', 'PETG', 'PLA', 'PLA'],
    evidence: { topLayers: 0, aboveSurface: crossing(2, 7) },
  }));
  assert.equal(flexible.spots[0].fix, undefined);
});

test('a tower-only file opens without a contact spot and makes no underside claim', () => {
  const review = supportReview(report({ heads: petgTower }));
  assert.deepEqual(review.spots, []);
  const html = markup(review);
  assert.match(html, /No contact spot found/);
  assert.match(html, /PETG on Head 2<\/dt><dd>prime tower/);
  assert.doesNotMatch(html, /under this/);
});

test('failed, overridden, unfinished or conflicting reports get no close-up', () => {
  for (const extra of [
    { verdict: 'FAIL' },
    { verdict: 'INCOMPLETE' },
    { overrideActive: true },
    { incompleteCoverage: true },
    { advisories: [{ code: 'MATERIAL_HEADER_CONFLICT' }] },
  ])
    assert.equal(supportReview(report({ heads: petgTower, ...extra })), undefined, JSON.stringify(extra));
});

test('a material the file does not name is never filled in', () => {
  const review = supportReview(report({
    heads: [feature(1, { modelMm3: 100 }), feature(2, { supportInterfaceMm3: 5 })],
    evidence: { underBridge: crossing(2, 3) },
    materialSources: ['detected', 'assumed', 'detected', 'detected'],
  }));
  assert.deepEqual(review.spots, []);
  assert.deepEqual(review.unnamed, [2]);
  const html = markup(review);
  assert.doesNotMatch(html, /PETG/);
  assert.match(html, /does not name its plastic/);
});

test('the drawing shows the paths around the crossing, taken from the real preview', async () => {
  const { detailPaths } = await server.ssrLoadModule('/src/lib/support.ts');
  // A second bridge line beside the crossing one, on the same layer.
  const gcode = layers({ top: 1 }).replace(
    /G1 X60 E0\.4 F1200\nEXCLUDE_OBJECT_END NAME=arch\n$/,
    'G1 X60 E0.4 F1200\nG1 X60 Y58 E0.04\nG1 X50 E0.4\nEXCLUDE_OBJECT_END NAME=arch\n',
  );
  const handle = engine.extract_gcode_preview_bytes(new TextEncoder().encode(gcode), '{}');
  const preview = { meta: JSON.parse(handle.metadataJson()), segments: handle.takeSegments() };
  handle.free();
  const [roof] = supportReview(preview.meta.report).spots;
  const model = detailPaths(preview, roof, true);
  assert.match(model.focus, /^M/);
  assert.ok(model.nearby.split('M').length > 3, model.nearby);
  // A layer without the crossing's own line contributes nothing around it.
  assert.equal(detailPaths(preview, { ...roof, at: { ...roof.at, modelLayer: 1 } }, true).nearby, '');
});

test('the close-up keeps the style rules: no inline styles, nothing under 13px', () => {
  assert.doesNotMatch(markup(supportReview(read(layers({ top: 1 })))), /style=/);
  const css = fs.readFileSync(new URL('../src/components/studio/support.css', import.meta.url), 'utf8');
  for (const [, size] of css.matchAll(/font-size:\s*([^;]+);/g))
    assert.match(size, /^var\(--size-(micro|control|label|body|heading)\)$/);
});

test('a file that already prints PETG interface is not told to choose PETG for it', () => {
  for (const topLayers of [1, 2]) {
    const review = supportReview(report({
      heads: [feature(1, { modelMm3: 100, supportBodyMm3: 40 }), feature(2, { supportInterfaceMm3: 5 })],
      evidence: { topLayers, bodyUnderBridge: crossing(1, 54) },
    }));
    const { fix } = review.spots[0];
    assert.doesNotMatch(fix, /choose PETG/);
    assert.match(fix, new RegExp(`already prints PETG support interface on Head 2 and asks for ${topLayers} top interface layer`));
    assert.match(fix, /Preview, check around layer 54 whether PETG interface reaches under this bridge/);
  }
});
