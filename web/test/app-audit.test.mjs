/** Regressions for the app audit: false all-clears in the browser, and work that blocked the page. */
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../../cockpit/engine-runner.mjs';
import { zipOf } from '../../cockpit/test/orca-fixture.mjs';
import { findResidue } from '../src/lib/peel.ts';

const WEB = fileURLToPath(new URL('..', import.meta.url));
const source = (file) => fs.readFileSync(path.join(WEB, file), 'utf8');
const four = (value) => Array(4).fill(value);

const realFetch = globalThis.fetch;
let vite;
let sdk;
let engine;
before(async () => {
  globalThis.fetch = async (url, init) =>
    String(url).startsWith('file:')
      ? new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } })
      : realFetch(url, init);
  const { createServer } = await import('vite');
  [vite, sdk, engine] = await Promise.all([
    createServer({
      root: WEB, appType: 'custom', logLevel: 'silent',
      server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
    }),
    import('../public/sdk/drawplate.js'),
    import('../public/pkg/drawplate_wasm.js'),
  ]);
  await engine.default({ module_or_path: fs.readFileSync(path.join(WEB, 'public/pkg/drawplate_wasm_bg.wasm')) });
});
after(async () => {
  globalThis.fetch = realFetch;
  await vite.close();
});

async function markup(file, name, props) {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const component = (await vite.ssrLoadModule(file))[name];
  return renderToStaticMarkup(createElement(component, props));
}

/** worker.js itself, answering in this thread. */
async function pageWorker(t) {
  const replies = [];
  const scope = globalThis.self;
  t.after(() => (globalThis.self = scope));
  globalThis.self = { postMessage: (m, transfer) => replies.push(structuredClone(m, { transfer })) };
  await import('../public/worker.js?' + encodeURIComponent(t.name));
  const inside = globalThis.self;
  return async (action, payload) => {
    await inside.onmessage({ data: { id: 1, action, payload } });
    const reply = replies.pop();
    assert.equal(reply.ok, true, reply.error);
    return reply.result;
  };
}

/** The page's own client, with worker.js answering in this thread. */
function overWorker(client, run) {
  client.worker = {
    postMessage({ id, action, payload }) {
      const call = client.pending.get(id);
      client.pending.delete(id);
      run(action, payload).then((result) => call.resolve({ ok: true, elapsedMs: 0, result }), call.reject);
    },
  };
}

// ---- A check that only passed with settings chosen by hand ------------------------------------

const report = (verdict, extra = {}) => ({
  verdict, advisories: [], violations: [], layer1BoundsMm: [100, 100, 120, 120],
  heads: [{ used: true }, {}, {}, {}], headPolymers: four('PLA'), headNozzleMm: four(0.4), headFlowCapsMm3S: four(20), ...extra,
});
const check = (extra = {}) => ({ original: { meta: { report: report('PASS'), markers: [] } }, ...extra });
const steps = (extra) => markup('/src/components/studio/WhatDrawplateDid.tsx', 'NextInOrca', { check: check(extra) });

test('P1: a file that fails on its own settings gets no print steps, whatever passes by hand', async () => {
  assert.match(await steps(), /Print this exact file/);
  for (const extra of [
    { custom: true, declared: { report: report('FAIL') } },
    // First layer off the heated area with the file's own settings.
    { custom: true, declared: { report: report('PASS', { layer1BoundsMm: [1, 100, 120, 120] }) } },
    { custom: true, missingComparison: true },
  ]) {
    const html = await steps(extra);
    assert.doesNotMatch(html, /Print this exact file/, JSON.stringify(extra));
    assert.match(html, /slice again/, 'it says what to do instead');
  }
  // The file left something out and a person filled it in. The steps say whose settings passed.
  const filled = await steps({ custom: true, declared: { report: report('INCOMPLETE') } });
  assert.match(filled, /Print this exact file/);
  assert.match(filled, /passed with the settings you chose/);
  assert.doesNotMatch(await steps(), /settings you chose/);
});

test('P1: no green release-layer note for a file that only passed by hand', async () => {
  const proof = {
    featureExtrusion: {
      heads: [{ head: 1, modelMm3: 9 }, { head: 2, modelMm3: 0 }],
      supportInterfaceProof: { isolatedReleaseHeads: [2], contaminatedReleaseHeads: [] },
    },
    heads: [{ used: true }, { used: true }, {}, {}],
  };
  const original = { meta: { report: report('PASS', proof), markers: [] } };
  assert.match(await steps({ original }), /printed support contact layers and no part of your model/);
  assert.doesNotMatch(
    await steps({ original, custom: true, declared: { report: report('FAIL') } }),
    /printed support contact layers and no part of your model/,
  );
});

// ---- Release filament of another color --------------------------------------------------------

/** A gray part, 8 pixels per mm, with one leftover spot of the given color. */
function crop(spot) {
  const [width, height] = [28 * 8, 24 * 8];
  const data = new Uint8ClampedArray(width * height * 4);
  for (let i = 0; i < width * height; i += 1) {
    const [x, y] = [i % width, Math.floor(i / width)];
    const on = Math.hypot(x - 100, y - 90) < 12;
    data.set([...(on ? spot : [150, 150, 148]), 255], i * 4);
  }
  return { width, height, data };
}

test('P1: Peel Lab looks for a color in your photos only after you pick it', async () => {
  const { releaseColor, leftWords, NO_COLOR } = await vite.ssrLoadModule('/src/lib/releaseColor.ts');
  const shown = { sample: '#F2600C', proof: '#E8622A' };
  const teal = crop([13, 148, 136]);
  // This is the bug: the built-in print's orange was looked for in a photo with stuck teal PETG.
  assert.equal(findResidue(teal, shown.proof).metrics.specks, 0);

  assert.equal(releaseColor('proof', {}, shown), shown.proof);
  assert.equal(releaseColor('sample', {}, shown), shown.sample);
  const unpicked = releaseColor('own', {}, shown);
  assert.equal(unpicked, NO_COLOR);
  const blind = findResidue(teal, unpicked);
  assert.equal(blind.metrics, null, 'the receipt says not measured, never zero');
  assert.match(leftWords(blind, unpicked), /pick/i);
  assert.doesNotMatch(leftWords(blind, unpicked), /none/i);

  const picked = releaseColor('own', { own: '#0D9488' }, shown);
  assert.equal(findResidue(teal, picked).metrics.specks, 1);
  assert.match(leftWords(findResidue(teal, picked), picked), /mm²$/);
  assert.equal(leftWords(findResidue(crop([150, 150, 148]), picked), picked), 'None found');
  // A color picked for the example says nothing about your spool.
  assert.equal(releaseColor('own', { sample: '#0D9488', proof: '#0D9488' }, shown), NO_COLOR);
  assert.match(source('src/components/watch/PeelLab.tsx'), /releaseColor\(/);
});

// ---- The developer page's answer about a model ------------------------------------------------

test('P2: a converted model is green only when it fits, nothing overlaps and nothing hangs', async () => {
  const { modelVerdict } = await vite.ssrLoadModule('/src/lib/modelVerdict.ts');
  const good = {
    receipt: { polymerWarnings: [], supportStatus: null },
    fidelityDiff: { fitsU1Bed: true, sourceObjects: 1, outputObjects: 1, warnings: [] },
    xrayReport: { collidingPartPairs: 0, blockingIssues: [] },
    scarMap: null,
  };
  assert.deepEqual(modelVerdict(good, true), { tone: 'pass', title: 'Converted for the U1', notes: [] });
  const cases = {
    'does not fit': { fidelityDiff: { ...good.fidelityDiff, fitsU1Bed: false } },
    'did not come across': { fidelityDiff: { ...good.fidelityDiff, sourceObjects: 2 } },
    overlap: { xrayReport: { collidingPartPairs: 2, blockingIssues: [] } },
    'needs a fix': { xrayReport: { collidingPartPairs: 0, blockingIssues: ['Body "arm" floats above the bed'] } },
    'supports are off': { scarMap: { totalAreaCm2: 12.04 } },
    'could not look for': { xrayReport: null },
    'check these': { fidelityDiff: { ...good.fidelityDiff, warnings: ['PLA and PETG have no shared bed temperature.'] } },
  };
  for (const [words, change] of Object.entries(cases)) {
    const answer = modelVerdict({ ...good, ...change }, false);
    assert.equal(answer.tone, 'warn', words);
    assert.match([answer.title, ...answer.notes].join(' '), new RegExp(words));
  }
  // An overhang that supports already hold up is not left hanging.
  const held = { ...good, scarMap: { totalAreaCm2: 12 }, releaseSupport: { requested: true, applied: true } };
  assert.equal(modelVerdict(held, true).tone, 'pass');
  const project = (reason) => ({ ...good, scarMap: { totalAreaCm2: 12 }, receipt: { ...good.receipt, supportStatus: { reason } } });
  assert.equal(modelVerdict(project('A compatible head is available for clean-release supports.'), false).tone, 'pass');
  assert.equal(modelVerdict(project('Supports are off in this project.'), false).tone, 'warn');
  assert.match(source('src/components/FlightConsole.tsx'), /modelVerdict\(/);
});

test('P1: the developer page converts a project for the nozzle it was saved with', async (t) => {
  const run = await pageWorker(t);
  const { inspectFile } = await vite.ssrLoadModule('/src/lib/fileCalls.ts');
  const { modelVerdict } = await vite.ssrLoadModule('/src/lib/modelVerdict.ts');
  const { drawplateWorker } = await vite.ssrLoadModule('/src/lib/drawplate.ts');
  overWorker(drawplateWorker, run);
  let asked;
  const convert = drawplateWorker.convert3mf;
  t.after(() => (drawplateWorker.convert3mf = convert));
  drawplateWorker.convert3mf = (setup) => ((asked = setup.nozzleMm), convert.call(drawplateWorker, setup));
  const open = async (bytes, name) => {
    const answer = await inspectFile(new File([bytes], name));
    const { notes } = modelVerdict(answer.report, answer.stl, answer.nozzle);
    return { mm: answer.nozzle.mm, from: answer.nozzle.source, made: asked, notes: notes.join(' ') };
  };
  for (const size of [0.6, 0.4]) {
    const own = await open(project(size), 'own.3mf');
    assert.deepEqual([own.mm, own.from, own.made], [size, 'project', size]);
    assert.doesNotMatch(own.notes, /nozzle/);
  }
  // Heads of two sizes name no single nozzle, so the usual one still stands in.
  const mixed = await open(bare(['0.4', '0.6']), 'mixed.3mf');
  assert.deepEqual([mixed.mm, mixed.from], [0.4, 'requested']);
  // The warning alone is enough to lose the green.
  const clean = {
    receipt: { polymerWarnings: [], supportStatus: null }, scarMap: null,
    fidelityDiff: { fitsU1Bed: true, sourceObjects: 1, outputObjects: 1, warnings: [] },
    xrayReport: { collidingPartPairs: 0, blockingIssues: [] },
  };
  assert.equal(modelVerdict(clean, false, { mm: 0.4, source: 'requested', warning: 'x' }).tone, 'warn');
  assert.equal(modelVerdict(clean, false, { mm: 0.4, source: 'requested' }).tone, 'pass');

  // An .stl goes to the worker by reference as well.
  const stl = fs.readFileSync(path.join(WEB, '../fixtures/peel_test/peel_test_model.stl'));
  const answer = await inspectFile(new File([stl], 'part.stl'));
  assert.deepEqual([answer.kind, answer.stl, answer.report.fidelityDiff.fitsU1Bed], ['model', true, true]);
});

// ---- An old bed mesh --------------------------------------------------------------------------

test('P2: a bed mesh is called live only while the printer is being read', async () => {
  const { liveBedMesh, meshIsLive, meshLabel } = await vite.ssrLoadModule('/src/lib/bedTopography.ts');
  const found = { ok: true, mode: 'LIVE', defaultMesh: { min: [3, 3], max: [267, 267], points: [[0, 0], [0, 0]] } };
  assert.equal(liveBedMesh(found).current, true);
  assert.equal(liveBedMesh({ ...found, stale: true }).current, false);
  const mine = { source: 'printer', current: true };
  assert.equal(meshIsLive(mine, 'live'), true);
  assert.equal(meshLabel(mine, 'live'), 'Live from your Snapmaker U1');
  for (const link of ['offline', 'paused', 'connecting', 'off', 'none', 'demo']) {
    assert.equal(meshIsLive(mine, link), false, link);
    assert.match(meshLabel(mine, link), /^Last read from your Snapmaker U1/, link);
  }
  assert.doesNotMatch(meshLabel({ ...mine, current: false }, 'live'), /^Live/);
  assert.match(meshLabel({ source: 'captured', current: false }, 'live'), /^Captured/);
  const panel = source('src/components/studio/BedMeshPanel.tsx');
  assert.match(panel, /meshLabel\(/);
  assert.match(panel, /useU1Link\(\)/);
});

// ---- The 3D view ------------------------------------------------------------------------------

test('P2: the 3D view stays in place while the same file is read again, and says how zoom works', () => {
  const stage = source('src/components/studio/PlateStage.tsx');
  assert.match(stage, /away=\{checking\}/);
  const viewport = source('src/components/ToolpathViewport.tsx');
  assert.match(viewport, /hidden=\{away\}/);
  assert.doesNotMatch(viewport, /Pinch, or/, 'there is no pinch on a touch screen');
  assert.equal(viewport.match(/Hold Ctrl and scroll, or pinch a trackpad, to zoom\./g).length, 1);
});

// ---- Converting: whose model, and for which nozzle --------------------------------------------

const project = (nozzleMm) => {
  const handle = engine.convert_and_inspect_3mf(engine.generate_showcase_3mf(), JSON.stringify({ nozzleMm, renderXray: false }));
  try {
    return handle.take3mfBytes();
  } finally {
    handle.free();
  }
};
const MODEL =
  '<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="20"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="1" v2="2" v3="3"/><triangle v1="0" v2="3" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>';
const bare = (sizes) => zipOf({
  '3D/3dmodel.model': MODEL,
  ...(sizes ? { 'Metadata/project_settings.config': JSON.stringify({ nozzle_diameter: sizes }) } : {}),
});

/** window.Drawplate over worker.js, as a page has it. */
async function pageApi(t) {
  const run = await pageWorker(t);
  const { drawplateWorker, pageApi: api } = await import('../src/lib/drawplate.ts?' + encodeURIComponent(t.name));
  overWorker(drawplateWorker, run);
  return api;
}

test('P1: the SDK and window.Drawplate never turn a missing file into the demo model', async (t) => {
  const api = await pageApi(t);
  for (const nothing of [null, undefined, '', new Uint8Array(0), new ArrayBuffer(0)]) {
    await assert.rejects(sdk.convert(nothing), /useShowcase/, `sdk ${nothing}`);
    await assert.rejects(api.convert({ bytes: nothing }), /useShowcase/, `page ${nothing}`);
  }
  await assert.rejects(api.convert(), /useShowcase/);
  assert.equal((await sdk.convert(null, { useShowcase: true })).report.receipt.mappedSlots.length, 4);
  assert.equal((await sdk.convert(null, { useSupportShowcase: true })).report.fidelityDiff.fitsU1Bed, true);
  assert.equal((await api.convert({ useShowcase: true })).report.receipt.mappedSlots.length, 4);
});

test('P1: the SDK, window.Drawplate and the cockpit convert for the same nozzle and say why', async (t) => {
  const api = await pageApi(t);
  const runner = createEngineRunner({ workerPath: fileURLToPath(new URL('../../cockpit/wasm-worker.mjs', import.meta.url)) });
  t.after(() => runner.terminate());
  const everyWay = (bytes, nozzleMm) => ({
    sdk: () => sdk.convert(bytes, { nozzleMm }).then((r) => r.nozzle),
    page: () => api.convert({ bytes: new Uint8Array(bytes), nozzleMm }).then((r) => r.nozzle),
    cockpit: () => runner.run('convert', { bytes, nozzleMm }).then((r) => r.result.nozzle),
  });
  const [p04, p06] = [project(0.4), project(0.6)];
  for (const [bytes, asked, mm, from, warning] of [
    [p06, undefined, 0.6, 'project'],
    [p04, undefined, 0.4, 'project'],
    [p06, 0.4, 0.4, 'requested', /saved for a 0\.6 mm nozzle/],
    [p06, 0.6, 0.6, 'requested'],
    [bare(), undefined, 0.4, 'assumed', /does not say which nozzle/],
    [bare(['0.6', '0.6']), undefined, 0.6, 'project'],
    [bare('0.60'), undefined, 0.6, 'project'],
  ]) {
    const answers = [];
    for (const [way, run] of Object.entries(everyWay(bytes, asked))) {
      const nozzle = await run();
      assert.deepEqual([nozzle.mm, nozzle.source], [mm, from], way);
      if (warning) assert.match(nozzle.warning, warning, way);
      else assert.equal(nozzle.warning, undefined, way);
      answers.push(nozzle);
    }
    assert.deepEqual(answers[1], answers[0]);
    assert.deepEqual(answers[2], answers[0]);
  }
  for (const sizes of [['0.4', '0.6'], ['0.2'], ['nonsense']])
    for (const [way, run] of Object.entries(everyWay(bare(sizes))))
      await assert.rejects(run(), /Choose 0\.4 or 0\.6 mm/, `${way} ${sizes}`);
});

// ---- window.Drawplate on a page that has not loaded the engine code ----------------------------

test('window.Drawplate is complete before the engine code is loaded, and keeps every option', async () => {
  const { lazyPageApi } = await vite.ssrLoadModule('/src/lib/pageApi.ts');
  const { pageApi: real } = await vite.ssrLoadModule('/src/lib/drawplate.ts');
  let loads = 0;
  let release;
  const calls = [];
  const names = Object.keys(real);
  const api = lazyPageApi(() => {
    loads += 1;
    return new Promise((resolve) => {
      release = () => resolve({ pageApi: Object.fromEntries(names.map((n) => [n, async (...args) => (calls.push([n, args]), n)])) });
    });
  });
  assert.deepEqual(Object.keys(api).sort(), [...names].sort(), 'the same methods as the real one');
  assert.equal(loads, 0, 'nothing is fetched until it is used');
  const options = { gcodeBytes: Uint8Array.of(1, 2), telemetryBytes: 'x', preset: 'u1-0.4-stock' };
  const pending = api.auditRun(options);
  options.gcodeBytes[0] = 9;
  options.preset = 'changed';
  release();
  assert.equal(await pending, 'auditRun');
  assert.deepEqual(calls[0], ['auditRun', [{ gcodeBytes: Uint8Array.of(1, 2), telemetryBytes: 'x', preset: 'u1-0.4-stock' }]]);

  // The entry page must not pull the engine code in by itself.
  for (const file of ['src/main.tsx', 'src/components/Navigation.tsx', 'src/components/Inspector.tsx', 'src/components/link/LinkBadge.tsx'])
    assert.doesNotMatch(source(file), /^import (?!type)[^;]*lib\/drawplate'/m, file);
  assert.match(source('src/main.tsx'), /installPageApi\(\)/);
});

// ---- Work kept off the page's thread ----------------------------------------------------------

test('the worker names a file and an output by their bytes, so the page never reads them again', async (t) => {
  const { contentId, exportName } = await import('../src/lib/setupStore.ts');
  const run = await pageWorker(t);
  const bytes = project(0.4);
  const sha256 = createHash('sha256').update(bytes).digest('hex');
  const hidden = Object.getOwnPropertyDescriptor(globalThis, 'crypto');
  t.after(() => Object.defineProperty(globalThis, 'crypto', hidden));
  assert.deepEqual(await run('inspect_upload', { bytes: bytes.slice() }), { kind: 'project_3mf', sha256 });
  // A page opened over plain HTTP on a home network has no crypto.subtle.
  Object.defineProperty(globalThis, 'crypto', { value: {}, configurable: true });
  assert.equal((await run('inspect_upload', { bytes: bytes.slice() })).sha256, sha256);
  for (const size of [84, 134, 184, 1084]) {
    const stl = new Uint8Array(size + 50);
    new DataView(stl.buffer).setUint32(80, (size + 50 - 84) / 50, true);
    const { kind, sha256: found } = await run('inspect_upload', { bytes: stl.slice() });
    if (kind.startsWith('stl_')) assert.equal(found, createHash('sha256').update(stl).digest('hex'), String(size));
  }
  assert.equal('sha256' in (await run('inspect_upload', { bytes: new TextEncoder().encode('G28\nG1 X1\n') })), false);

  const made = await run('convert_3mf', { bytes: bytes.slice(), nozzleMm: 0.4, renderXray: false });
  assert.equal(made.contentId, contentId(new Uint8Array(made.output3mfBuffer)));
  assert.equal(exportName('part', 0.4, made.contentId), exportName('part', 0.4, new Uint8Array(made.output3mfBuffer)));

  const page = source('src/pages/WorkbenchPage.tsx');
  assert.doesNotMatch(page, /sha256Hex|contentId\(/, 'no hashing while the page draws');
  assert.doesNotMatch(source('src/pages/Tools.tsx'), /sha256Hex/);
});

test('an opened archive goes to the worker by reference, not as another copy', async (t) => {
  const { studioWorker } = await import('../src/lib/drawplate.ts?' + encodeURIComponent(t.name));
  const sent = [];
  studioWorker.worker = {
    postMessage(message, transfer) {
      sent.push({ ...message, transfer });
      studioWorker.pending.get(message.id).reject(new Error('seen'));
      studioWorker.pending.delete(message.id);
    },
  };
  const file = new Blob([project(0.4)]);
  const calls = [
    () => studioWorker.inspectSliced(file),
    () => studioWorker.extractPlate(file, 'plate'),
    () => studioWorker.repackPlate(file, 'plate', 'G28'),
    () => studioWorker.convert3mf({ bytes: file, nozzleMm: 0.4 }),
  ];
  for (const call of calls) await assert.rejects(call(), /seen/);
  assert.equal(sent.length, 4);
  for (const { payload, transfer } of sent) {
    assert.equal(payload.bytes, file);
    assert.ok(!transfer.includes(file));
  }
  const run = await pageWorker(t);
  assert.equal((await run('inspect_upload', { bytes: file })).kind, 'project_3mf');
  assert.equal((await run('convert_3mf', { bytes: file, nozzleMm: 0.4, renderXray: false })).report.fidelityDiff.fitsU1Bed, true);
});

test('a conversion that a newer setting replaced is stopped, on the worker only this page uses', () => {
  const mode = source('src/components/ProjectMode.tsx');
  assert.match(mode, /studioWorker\.convert3mf\(/);
  assert.match(mode, /studioWorker\.convertStl\(/);
  assert.match(mode, /return \(\) => \{\s*stale = true;[^}]*studioWorker\.cancelPending\(\);\s*\};/);
  assert.doesNotMatch(mode, /drawplateWorker\.c/);
});
