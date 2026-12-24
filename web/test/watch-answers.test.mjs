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
  assert.match(source('src/pages/developers.css'), /\n\.hub h2:not\(\.card-title\) \{\s*font-size:/);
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
