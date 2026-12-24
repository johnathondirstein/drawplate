/** Watch answers in the same words, badges and tints as Studio, and no two answers look alike. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const root = new URL('../', import.meta.url);
const source = (path) => fs.readFileSync(new URL(path, root), 'utf8');
let server, engine, ui, createElement, render;

before(async () => {
  globalThis.location ??= { hostname: 'drawplate.test', hash: '', search: '', pathname: '/' };
  const { createServer } = await import('vite');
  server = await createServer({
    root: fileURLToPath(root),
    appType: 'custom',
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  ({ createElement } = await import('react'));
  ({ renderToStaticMarkup: render } = await import('react-dom/server'));
  const load = (path) => server.ssrLoadModule('/src/' + path);
  ui = {
    ...(await load('pages/Tools.tsx')),
    ...(await load('lib/preflight.ts')),
    ...(await load('lib/sentinelState.ts')),
    ...(await load('components/link/SentinelBar.tsx')),
    ...(await load('components/studio/verdictState.ts')),
    ...(await load('components/watch/moments.ts')),
    ...(await load('components/watch/HardwareTelemetryStack.tsx')),
  };
  engine = await import('../public/pkg/drawplate_wasm.js');
  await engine.default({ module_or_path: fs.readFileSync(new URL('public/pkg/drawplate_wasm_bg.wasm', root)) });
});
after(() => server.close());

const sample = (name) => engine.generate_showcase_gcode(name);
const verify = (gcode) => JSON.parse(engine.verify_gcode_receipt_json(new TextEncoder().encode(gcode), '{}')).report;
const nothing = () => {};
const demo = JSON.parse(source('../cockpit/demo/recorded-four-head.json'));
const loaded = demo.bays.map((bay) => ({ ...bay, feed: 'loaded', channelState: 'load_finish', filamentDetected: true }));
const NOW = '2026-01-01T00:00:00.000Z';
const idle = { mode: 'RECORDED_DEMO', observedAtIso: NOW, state: 'standby', bays: loaded };

/** The answer on the page for a checked file beside a printer, both read by the real code. */
function answer(report, status = idle, { plates = 1, ...more } = {}) {
  const scope = { plate: 1, plates };
  const result = report && ui.evaluatePreflight(report, [null, null, null, null], status, [], Date.parse(NOW), scope);
  return render(createElement(ui.Answer, {
    answer: { file: { name: 'part.gcode' }, checked: report && { report, ...scope }, ...more },
    result, example: false, held: false, forgotten: false, choose: nothing, openInStudio: nothing,
  }));
}
const look = (html) => ({
  state: /<section[^>]* data-state="(\w+)"/.exec(html)?.[1],
  tint: /class="answer-head" data-verdict="(\w+)"/.exec(html)?.[1],
  badge: /class="answer-badge"><svg.*?<\/svg>([^<]+)</.exec(html)?.[1],
  icon: /class="answer-badge">(<svg.*?<\/svg>)/.exec(html)?.[1],
});

test('every answer on Watch wears the badge and the tint of its state, and keeps one main button', () => {
  const noted = verify(sample('clean-four-head'));
  assert.ok(noted.verdict === 'PASS' && noted.advisories.length, 'the example passes with a note');
  const clean = { ...noted, advisories: [] };
  const strange = sample('clean-four-head').replace(';LAYER_CHANGE', 'MY_STRANGE_MACRO\n;LAYER_CHANGE');
  const trouble = { state: 'unreadable', title: "We can't check this file", text: 'Why.' };
  const all = {
    pass: answer(clean),
    notes: answer(noted),
    fail: answer(verify(sample('tpu-spike'))),
    incomplete: answer(verify(strange)),
    heads: answer(clean, { ...idle, bays: demo.bays }),
    printer: answer(clean, { ...idle, state: 'error' }),
    unreadable: answer(undefined, idle, { problem: trouble }),
  };
  for (const [name, html] of Object.entries(all)) {
    const seen = look(html);
    assert.equal(seen.state, name);
    assert.equal(seen.tint, name, name + ' has no tint');
    assert.equal(seen.badge, ui.BADGES[name]);
    assert.equal(html.match(/btn-primary/g).length, 1, name);
    assert.match(html, /<h2 id="load-title"/);
  }
  assert.equal(new Set(Object.values(all).map((html) => look(html).icon)).size, 7, 'no two share a drawing');
  assert.match(all.heads, /Head\u00a02 is not ready/, 'the number stays on the line with its word');
});

test('the headline of an answer on Watch is as large as in Studio', () => {
  const size = /:is\(h1, h2\) \{\s*font-size: var\(--size-answer\);/.source;
  assert.match(source('src/workspace.css'), new RegExp('\\n\\.answer-head \\.answer-copy > ' + size));
  // The page shell sizes every h2 and ties with the shared rule, so Watch needs one that outranks both.
  assert.match(source('src/pages/hub.css'), /\n\.hub h2:not\(\.card-title\) \{\s*font-size:/);
  assert.match(source('src/pages/watch.css'), new RegExp('\\n\\.hub \\.answer-head \\.answer-copy > ' + size));
});

test('a problem in the file comes before the printer, and the printer before its heads', () => {
  const clean = { ...verify(sample('clean-four-head')), advisories: [] };
  const state = (...args) => look(answer(...args)).state;
  assert.equal(state(verify(sample('tpu-spike')), { ...idle, state: 'error', bays: demo.bays }), 'fail');
  assert.equal(state(clean, { ...idle, state: 'error', bays: demo.bays }), 'printer');
  assert.equal(state(clean, null), 'printer', 'no reading is about the printer, not the heads');
  assert.equal(state({ ...clean, layer1BoundsMm: [1, 100, 120, 120] }), 'fail', 'as in Studio');
  assert.equal(state({ ...clean, heads: clean.heads.map((h) => ({ ...h, used: false })) }), 'fail');
  // A print that is running is not a fault, and the badge says which it is.
  assert.equal(look(answer(clean, { ...idle, state: 'printing' })).badge, 'Printer busy');
});

test('"Passed, read the note" always comes with the note', () => {
  const noted = verify(sample('clean-four-head'));
  const note = (html) => /class="answer-note">([^<]+)</.exec(html)?.[1];
  assert.match(note(answer(noted)), /prime tower/);
  const plates = answer({ ...noted, advisories: [] }, idle, { plates: 2 });
  assert.equal(look(plates).state, 'notes');
  assert.match(note(plates), /Only Plate 1 was compared/);
  assert.match(answer(noted, idle, { plates: 2 }), /Studio shows 1 more note\./);
  assert.equal(note(answer({ ...noted, advisories: [] })), undefined);
});

test('a file that passed keeps its note, and its plate, while the printer is busy or silent', () => {
  const noted = verify(sample('clean-four-head'));
  for (const [status, badge] of [[{ ...idle, state: 'printing' }, 'Printer busy'], [null, ui.BADGES.printer]]) {
    const one = answer(noted, status);
    assert.equal(look(one).badge, badge);
    assert.match(one, /Your file passed its check/);
    assert.match(one, /class="answer-note">[^<]*prime tower/);
    const many = answer(noted, status, { plates: 3 });
    assert.match(many, /Plate\u00a01 passed its check/);
    assert.doesNotMatch(many, /Your file passed/);
    assert.match(many, /Only Plate 1 was compared\./);
    assert.match(many, /class="answer-note">[^<]*prime tower/);
  }
  const bad = answer(verify(sample('tpu-spike')), { ...idle, state: 'printing' });
  assert.doesNotMatch(bad, /passed its check/);
});

test('while a file is checked, and before there is one, Watch gives no answer', () => {
  const checking = answer(undefined);
  assert.equal(look(checking).state, 'checking');
  assert.match(checking, /class="answer-checking"><svg/);
  assert.doesNotMatch(checking, /answer-badge|data-verdict/);
  const none = render(createElement(ui.Answer, {
    example: false, held: false, forgotten: false, choose: nothing, openInStudio: nothing,
  }));
  assert.doesNotMatch(none, /answer-badge|data-verdict|data-state/);
  // A model is not a print yet, so it is not called unreadable.
  assert.equal(look(answer(undefined, idle, { model: true })).badge, 'Not sliced yet');
});

test('the bar for a running print wears the same badges, and never says "Do not print yet"', () => {
  const states = ['pass', 'sealed', 'stop', 'partial', 'failed'];
  assert.deepEqual(Object.keys(ui.BAR_VERDICT).sort(), states.sort());
  for (const verdict of Object.values(ui.BAR_VERDICT)) assert.ok(ui.BADGES[verdict]);
  const bar = source('src/components/link/SentinelBar.tsx');
  assert.match(bar, /data-verdict=\{verdict\}/);
  assert.match(bar, /\{verdict && <VerdictBadge state=\{verdict\} word=\{word\} \/>\}/);
  assert.match(bar, /const word = !isAlert \? undefined\s*: cancel \? 'Cancel this print' : sentinel\.sealedReceipt \? 'Problem found' : 'Pause this print';/);
  assert.match(bar, /: ''\}\.\s*<\/strong>\{' '\}\s*Tap Pause on your U1's screen\./, 'two sentences, two full stops');
  // Both of these were lost to a rule or a default that is easy to miss.
  assert.match(source('src/workspace.css'), /\n\.hub \.notice\[data-verdict\] \{[^}]*gap: 8px 16px;/, '.hub .notice has its own gap');
  assert.match(source('src/pages/watch.css'), /\n\.timeline-track \{\s*overflow: visible;/, 'the dot is whole at both ends');
});

/** The printer view as it is drawn before anything has loaded. */
function view(more = {}) {
  globalThis.window = { matchMedia: () => ({ matches: false }) };
  globalThis.document = { hidden: false };
  try {
    return render(createElement(ui.WatchView, {
      nav: { go: nothing, slate: true }, views: null, toConnect: false, connected: false, chosen: false, forgotten: false,
      example: true, trouble: null, history: [], readAt: null, again: nothing, ...more,
    })).replaceAll('<!-- -->', '');
  } finally {
    delete globalThis.window;
    delete globalThis.document;
  }
}
const words = (html) => html.replace(/<details[\s\S]*?<\/details>|<p class="sr-only"[\s\S]*?<\/p>/g, ' ').replace(/<[^>]+>/g, ' ').trim().split(/\s+/).length;

test('the demo has one headline, one main button and one idea to a section, and says it is a demo', () => {
  const html = view();
  const sections = html.split('<section ').slice(1).map((part) => part.slice(part.indexOf('>') + 1));
  const [hero] = sections;
  assert.equal(html.match(/<h1/g).length, 1);
  assert.deepEqual([...html.matchAll(/btn-primary[^"]*"[^>]*>([^<]*)</g)].map((m) => m[1]), ['Connect my U1']);
  assert.match(hero, /This one is a demo\./);
  assert.match(hero, /<strong>Demo<\/strong>/, 'and again beside the print itself');
  assert.match(hero, />Choose sliced file</, 'a file is one click away too');
  // The switch to Undersides and the label on the plate add at most ten.
  assert.ok(words(hero) <= 50, `${words(hero)} words on the first screen`);
  for (const section of sections) assert.equal(section.match(/<h[12]/g).length, 1, 'one headline to a section');
  assert.match(html, /id="connect"[\s\S]*A website cannot reach a printer/);
  assert.match(sections.at(-1), /How we measured this[\s\S]*<details/, 'the limits come last, in one closed place');
  assert.match(view({ forgotten: true }), /choose your file again/);
});

test('an owner reads the state of the printer in the headline, and never a number from the demo', () => {
  const now = new Date().toISOString();
  const status = { mode: 'LIVE', state: 'printing', observedAtIso: now, layer: 3, totalLayers: 9, bays: loaded };
  const live = (more) => view({ example: false, connected: true, history: [{ at: 0, serverMs: 0, status }], ...more });
  const title = (html) => /<h1>([^<]+)</.exec(html)[1];
  assert.equal(title(live()), 'Your U1 is printing');
  assert.equal(title(live({ trouble: 'access_denied' })), 'No access to your U1');
  assert.equal(title(live({ trouble: 'printer_unreachable' })), 'Your U1 is not answering');
  const gone = live({ trouble: 'host_unreachable', showExample: nothing });
  assert.match(gone, /role="alert"[\s\S]*tries again/);
  assert.match(gone, /btn-primary[^>]*>Try again</);
  assert.match(gone, /No live picture/);
  for (const html of [live(), gone]) {
    assert.doesNotMatch(html, /Demo|a demo\.|11\.3|8\.41|Connect my U1/);
    assert.ok((html.match(/btn-primary/g) ?? []).length <= 1);
  }
  assert.equal(render(createElement(ui.ShiftAlert, { health: { ok: true, mode: 'LIVE', corexy: { driftMm: 0.5 } } })), '');
  assert.equal(render(createElement(ui.ShiftAlert, { health: { ok: true, mode: 'LIVE', label: 'Demo', corexy: { driftMm: 8 } } })), '');
  assert.match(render(createElement(ui.ShiftAlert, { health: { ok: true, mode: 'LIVE', corexy: { driftMm: 0.51 } } })), /role="alert"[\s\S]*has shifted 0\.51 mm/);
  // It stands under the headline, not among the readings that are folded away.
  const page = source('src/pages/Tools.tsx');
  assert.match(page, /<\/h1>\s*\{!example && <ShiftAlert health=\{health\} \/>\}/);
});

test('the head the demo names is the one that prints there in its own G-code', () => {
  const preview = engine.extract_gcode_preview_bytes(new TextEncoder().encode(sample('clean-four-head')), '{}');
  const data = { meta: JSON.parse(preview.metadataJson()), segments: preview.takeSegments() };
  const { segments: a, meta } = data;
  const moments = ui.momentsOf(data);
  const printed = (from, to) => {
    const heads = new Set();
    for (let i = from; i < to; i++) if (a[i * 7 + 6] !== 1) heads.add(a[i * 7 + 4] + 1);
    return [...heads];
  };
  for (const m of moments.slice(1, -1)) {
    assert.deepEqual(printed(m.from, m.to), [m.head], `layer ${m.layer}`);
    assert.ok(m.from >= meta.layerSegmentOffsets[m.layer - 1] && m.to <= meta.layerSegmentOffsets[m.layer]);
  }
  assert.ok(moments.every((m, i) => !i || (m.at > moments[i - 1].at && m.to >= moments[i - 1].to)), 'it only ever grows');
  assert.deepEqual([moments[0].to, moments[0].head, moments.at(-1).head, moments.at(-1).at], [0, 0, 0, 100]);
  assert.equal(moments.at(-1).layer, demo.totalLayers);
  assert.ok(moments.some((m) => m.layer === 28 && m.head === 4), 'where the page comes to rest');
  assert.deepEqual(ui.joins(moments).map((m) => [m.layer, m.head]), [[23, 3], [28, 4], [37, 2]]);
  // A printer that names a head the file does not use on that layer gets no nozzle drawn.
  assert.equal(ui.momentAt(data, 11, 2).head, 0);
  assert.equal(ui.momentAt(data, 28, 4).head, 4);
});

test('the two measurements on Watch are the recorded ones, with their source beside them and their limits below', async () => {
  const facts = JSON.parse(source('../spec/facts.json')).physicalPrintStatus;
  const { CAPTURED_U1: u1, RESUME_SHIFT: shift } = await import('../src/data/u1CapturedHardware.ts');
  assert.deepEqual([u1.swapMedianS, u1.swapsTimed], [facts.measuredSwapSeconds.median, facts.measuredSwapSeconds.count]);
  const { run3DetachShiftMm, warningThresholdMm, normalSettleMm, motorCyclesA, motorCyclesB } = facts.resumeShiftReplay;
  assert.deepEqual({ ...shift }, { normalMm: normalSettleMm, limitMm: warningThresholdMm, detachMm: run3DetachShiftMm, motorCyclesA, motorCyclesB });
  const html = view();
  const [times] = html.split('id="times-title"')[1].split('</section>');
  assert.match(times, /5\.0 <span>s<[\s\S]*slicer’s guess[\s\S]*11\.3 <span>s<[\s\S]*The median of 10, timed in one print on a real U1/);
  const [resumed] = html.split('id="shift-title"')[1].split('</section>');
  assert.match(resumed, /8\.41 <span>mm[\s\S]*motor positions\. Drawplate warns past 0\.50 mm\. You\s+stop the print on your U1/);
  const limits = html.split('id="how-measured"')[1].split('</section>')[0];
  for (const said of ['made-up print', 'not a camera picture', '45 changes had a median of 8.1 s', 'we do not know why the two differ', 'not from a ruler on the part',
    'It cannot pause, stop or change a print', 'it cannot see a shift', 'raw logs are not in the project', 'The recording is not in the project', 'They are not live'])
    assert.ok(limits.includes(said), said);
});
