/** One job a screen: the words and the main button on Watch, in Studio, on the front page and on Developers. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const root = new URL('../', import.meta.url);
const source = (path) => fs.readFileSync(new URL(path, root), 'utf8');
let server, engine, lib, ui, createElement, render;

before(async () => {
  // The Developers page asks where it is served from.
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
  lib = {
    ...(await load('lib/drawplate.ts')),
    ...(await load('lib/plateChecks.ts')),
    ...(await load('components/watch/fileProblem.ts')),
  };
  ui = {
    ...(await load('components/studio/HeadRail.tsx')),
    ...(await load('components/studio/PlateStage.tsx')),
    ...(await load('pages/WorkbenchPage.tsx')),
    ...(await load('pages/Tools.tsx')),
  };
  engine = await import('../public/pkg/drawplate_wasm.js');
  await engine.default({ module_or_path: fs.readFileSync(new URL('public/pkg/drawplate_wasm_bg.wasm', root)) });
});
after(() => server.close());

const sample = (name) => engine.generate_showcase_gcode(name);
const verify = (gcode) => JSON.parse(engine.verify_gcode_receipt_json(new TextEncoder().encode(gcode), '{}')).report;
const main = (html) => [...html.matchAll(/btn-primary"[^>]*>([^<]*)</g)].map((m) => m[1].trim());
const nothing = () => {};

test('Watch names the cause of every unfinished check it can name', () => {
  const clean = sample('clean-four-head');
  const strange = (names) => clean.replace(';LAYER_CHANGE', names.join('\n') + '\n;LAYER_CHANGE');
  const say = (gcode) => {
    const report = verify(gcode);
    assert.equal(report.verdict, 'INCOMPLETE');
    return lib.fileProblem(report);
  };
  assert.equal(say(strange(['MY_STRANGE_MACRO'])), "It uses a command Drawplate doesn't know. Open it in Studio to see it.");
  assert.equal(say(strange(['MY_STRANGE_MACRO', 'ANOTHER_ONE'])), "It uses 2 commands Drawplate doesn't know. Open it in Studio to see them.");
  const noNozzle = clean.replace(/^;.*nozzle_diameter.*\n/gm, '').replace(/^; *filament_type.*$/gm, '; filament_type = PLA;PETG;PLA;PLA');
  assert.equal(say(noNozzle), 'The file leaves out a nozzle size. Confirm it before printing.');
  // Every reason the engine gives for stopping short is a reason here too.
  const blank = { verdict: 'INCOMPLETE', violations: [], unknownMacrosSeen: [] };
  for (const code of ['UNSUPPORTED_NOZZLE_DIAMETER', 'SUPPORT_SETTING_CONFLICT', 'TOOL_HEAD_NOT_KNOWN', 'FLOW_LIMIT_NOT_IN_FILE', 'TOWER_CHECK_LIMITED'])
    assert.equal(lib.fileProblem({ ...blank, advisories: [{ code, detail: '' }] }), lib.advisoryText(code));
});

test('on Watch a file that cannot be printed yet leads to Studio, and a good one does not', () => {
  const answer = (gcode) => {
    const report = verify(gcode);
    return render(createElement(ui.Answer, {
      answer: { file: { name: 'part.gcode' }, checked: { report, plate: 1, plates: 1 } },
      result: { go: report.verdict === 'PASS', headline: 'Words', heads: [], jobHoldReason: null },
      example: true, held: false, forgotten: false, choose: nothing, openInStudio: nothing,
    }));
  };
  assert.deepEqual(main(answer(sample('tpu-spike'))), ['Open in Studio']);
  assert.deepEqual(main(answer(sample('clean-four-head'))), ['Choose another file']);
});

test('Watch calls its built-in print a demo, the word the server uses', () => {
  const words = [];
  for (const file of ['src/pages/Tools.tsx', ...['Monitor', 'BayRack', 'ProofCard', 'PeelLab', 'Timeline', 'HardwareTelemetryStack', 'PrintPlate', 'RealPrints', 'HowMeasured'].map((n) => `src/components/watch/${n}.tsx`), 'src/components/link/LinkBadge.tsx']) {
    const code = source(file).replace(/\/\*[\s\S]*?\*\/|^\s*\/\/.*$/gm, '');
    for (const [, quoted, plain] of code.matchAll(/['"`]([^'"`\n]*\bexample\b[^'"`\n]*)['"`]|>([^<>{}()=?]*\bexample\b[^<>{}()=?]*)</gi)) {
      const said = (quoted ?? plain).trim();
      if (said !== 'example' && said !== 'peel-example') words.push(`${file}: ${said}`);
    }
  }
  assert.deepEqual(words, []);
});

/** What the page holds after a check, with the engine's real report and markers. */
function checked(gcode) {
  const preview = engine.extract_gcode_preview_bytes(new TextEncoder().encode(gcode), '{}');
  const data = { meta: JSON.parse(preview.metadataJson()), receipt: JSON.parse(preview.receiptJson()), segments: preview.takeSegments() };
  return { source: { origin: 'user', name: 'part.gcode' }, original: data, data, selected: data.meta.markers[0], custom: false, override: null, configure: nothing };
}

test('a file that is the wrong one is not asked about its filaments', () => {
  const rail = (gcode) =>
    render(createElement(ui.HeadRail, { mode: 'check', check: checked(gcode), myU1: { nozzleMm: 0.6, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] } }));
  const bare = sample('clean-four-head').replace(/^; *filament_type.*$/gm, '');
  assert.match(rail(bare), /Is this what you loaded\?/);
  assert.doesNotMatch(rail('; printer_model = Bambu Lab X1 Carbon\n' + bare), /Is this what you loaded\?/);
  assert.match(source('src/components/CheckMode.tsx'), /const first = wholeFileProblem\(markers\) \?\? markers\.find\(isPlaced\)/);
});

test('a file for an 0.8 mm nozzle gets no green flow mark on any head', () => {
  const wide = sample('clean-four-head').replace(/^; *nozzle_diameter.*$/gm, '; nozzle_diameter = 0.8,0.8,0.8,0.8');
  const check = checked(wide);
  assert.equal(check.data.meta.report.verdict, 'INCOMPLETE');
  const html = render(createElement(ui.HeadRail, { mode: 'check', check, myU1: { nozzleMm: 0.8, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] } }));
  assert.match(html, /Not checked/);
  assert.doesNotMatch(html, /Flow within limit|Check filament/);
});

test('the flow limit line and its key show only when a head has a limit', () => {
  const dock = (gcode) => {
    const view = { layer: 1, all: true, playing: false, playSpeed: 1, color: 'Filament' };
    const check = checked(gcode);
    const html = render(createElement(ui.LayerDock, { check: { ...check, view, total: check.data.meta.layerZMm.length, step: nothing } }));
    assert.match(html, /Layer 1 of \d+/);
    return html;
  };
  const clean = sample('clean-four-head');
  const known = dock(clean);
  assert.match(known, /Flow limit/);
  assert.match(known, /stroke-dasharray="6 4"/);
  assert.match(known, /flow within limit/);
  for (const size of ['0.2', '0.8']) {
    const html = dock(clean.replace(/^; *nozzle_diameter.*$/gm, `; nozzle_diameter = ${Array(4).fill(size).join()}`));
    assert.doesNotMatch(html, /Flow limit|stroke-dasharray|within limit/, size);
    assert.match(html, /no flow limit known/);
  }
});

test('the front page has one headline, one main button and one idea to a section', async () => {
  // The demo it sends people to does what its name says: it fails, and Drawplate's copy passes with a note.
  const { HERO_DEMO: shown } = await server.ssrLoadModule('/src/data/heroDemo.ts');
  const { data } = checked(sample('tpu-spike'));
  const { report, markers } = data.meta;
  const marker = markers.find((m) => m.code === 'VOLUMETRIC_OVERFLOW');
  const patch = JSON.parse(engine.suggest_safe_gcode_patch_json(new TextEncoder().encode(sample('tpu-spike')), '{}'));
  const at = (r) => Number(r.heads[marker.head - 1].peakFlowMm3S.toFixed(2));
  assert.equal(report.verdict, 'FAIL');
  assert.equal(patch.afterReport.verdict, 'PASS');
  assert.deepEqual({ ...shown }, {
    head: marker.head, filament: report.headPolymers[marker.head - 1], layer: marker.layer, flow: at(report),
    limit: Number(report.headFlowCapsMm3S[marker.head - 1].toFixed(2)), fixedFlow: at(patch.afterReport), changedLines: patch.changes.length,
  });
  assert.equal(lib.plateOutcome(patch.afterReport, false), 'notes');
  assert.deepEqual([...new Set(patch.afterReport.advisories.map((a) => a.code))], ['PRIME_TOWER_MIXED_MATERIAL_RISK']);

  const { default: LandingPage } = await server.ssrLoadModule('/src/pages/LandingPage.tsx');
  const { HeroPlate } = await server.ssrLoadModule('/src/components/landing/HeroPlate.tsx');
  const page = render(createElement(LandingPage, { nav: { go: nothing } })).replaceAll('<!-- -->', '');
  const plate = render(createElement(HeroPlate, { slate: true })).replaceAll('<!-- -->', '');
  // What is folded away has sections of its own, and does not count here.
  const open = page.slice(page.indexOf('<main'), page.indexOf('</main>')).replace(/<details[\s\S]*<\/details>/, '');
  const sections = open.split('<section ').slice(1);
  const [hero, answer] = sections;
  assert.equal(page.match(/<h1/g).length, 1);
  assert.equal(page.match(/btn-primary/g).length, 1, 'one main button on the whole page');
  assert.match(hero, /<button[^>]*btn-primary[^>]*>Check a file<\/button>/);
  assert.match(hero, /Snapmaker U1/);
  // Someone without a file gets one more way in: the demo that fails, in one click.
  assert.deepEqual(
    [...hero.matchAll(/<a [^>]*href="([^"]+)"[^>]*>([^<]+)</g)].map((m) => [m[1], m[2].trim()]),
    [['/app?sample=tpu-spike', 'Try failing demo slice']],
  );
  // The plate gives its answer in words too, for anyone who cannot see it.
  assert.match(plate, /role="status">As sliced: the prime tower reaches 14\.8 mm outside the area the printer probes\.</);
  assert.match(plate, /aria-pressed="true">As sliced<[\s\S]*aria-pressed="false">Moved by Drawplate</);
  assert.match(plate, /My prime tower stuck out\. Layer 1 tore\./);
  // Right after it comes what a visitor gets back: the engine's answer to the demo, and to its fixed copy.
  const [, failing, fixed] = answer.split('<li ');
  assert.match(failing, /^data-answer="fail"[\s\S]*Do not print yet[\s\S]*12\.82[\s\S]*Head 4 pushes TPU past its 4\.20 limit on layer 28/);
  assert.match(fixed, /^data-answer="fixed"[\s\S]*Fixed copy[\s\S]*3\.99[\s\S]*3 lines slowed\. It passes, with a note/);
  assert.match(answer, /href="\/app\?sample=tpu-spike"[^>]*>\s*Open this demo in Studio/, 'and it is named as a demo');
  assert.match(sections.at(-1), /How we measured this/, 'measured numbers and limits come last, in one place');

  // Everything on a page has to earn its place.
  const words = (html) => html.slice(html.indexOf('>') + 1).replace(/<code[\s\S]*?<\/code>/g, ' ')
    .replace(/<p class="sr-only"[\s\S]*?<\/p>/g, ' ').replace(/<[^>]+>/g, ' ').trim().split(/\s+/).length;
  assert.ok(words(hero) + words(plate) <= 60, `${words(hero) + words(plate)} words on the first screen`);
  for (const section of sections) {
    assert.ok(words(section) <= 60, `${words(section)} words in ${section.slice(0, 60)}`);
    assert.equal(section.match(/<h[12]/g).length, 1, 'one headline to a section');
  }
});

test('the live run on Developers gives the fixed copy the same notes as Studio, counted from the report', async () => {
  const { FixedCopy, FixedNotes } = await server.ssrLoadModule('/src/components/FlightConsole.tsx');
  const patch = JSON.parse(engine.suggest_safe_gcode_patch_json(new TextEncoder().encode(sample('tpu-spike')), '{}'));
  const notes = lib.reviewNotes(patch.afterReport);
  assert.equal(notes.length, 1);
  // The count stands under the plate, and each note in full stands under the run.
  const say = (list) =>
    (render(createElement(FixedCopy, { lines: 3, notes: list })) + render(createElement(FixedNotes, { notes: list }))).replaceAll('<!-- -->', '');
  assert.match(say(notes), />3 lines changed\. Passes, 1 note</);
  // Its own class, because a phone hides some small lines and must still show the note.
  assert.ok(say(notes).includes(`<p class="dev-note"><strong>Note on the fixed copy.</strong> ${notes[0]}</p>`));
  assert.doesNotMatch(source('src/pages/developers.css'), /dev-(?:note|fine)(?![\w-])[^{}]*\{[^}]*display: none/);
  assert.match(say(notes), /Check its walls in Orca’s preview/);
  assert.match(say(['One.', 'Two.']), />3 lines changed\. Passes, 2 notes</);
  assert.equal(say(['One.', 'Two.']).match(/class="dev-note"/g).length, 2);
  assert.match(say([]), />3 lines changed\. Passes<\/p>$/);
  // The run hands over the notes of its own fixed copy, and the page prints no pass of its own beside it.
  const page = source('src/components/FlightConsole.tsx');
  assert.match(page, /notes: reviewNotes\(patch\.afterReport\)/);
  assert.match(page, /<FixedCopy notes=\{r\.notes\} lines=\{r\.lines\} \/>/);
  // The reading on the plate, the limit beside it and the moves under it all come from that same run.
  assert.match(page, /value: fixed \? r\.after : r\.peak,/);
  assert.match(page, /note: `\$\{fixed \? 'under' : 'over'\} the \$\{r\.cap\.toFixed\(2\)\} limit`,/);
  assert.match(page, /data: fixed \? r\.moves\.fixed : r\.moves\.original,/);
  // On its way down the number is called over until it is under, and not a moment longer.
  assert.match(page, /limit: r\.cap,/);
  assert.match(source('src/components/ToolpathViewport.tsx'), /there \|\|= value <= spot\.limit === spot\.value <= spot\.limit;/);
  assert.match(page, /previewGcode\(new TextEncoder\(\)\.encode\(patch\.patchedGcode\)\)/);
  assert.match(page, /<FixedNotes notes=\{r\.notes\} \/>/);
});

test('a small print is shown on the whole plate, not on a cropped one', () => {
  const view = source('src/components/ToolpathViewport.tsx');
  const printed = view.slice(view.indexOf('else if (printed && !printed.isEmpty())'), view.indexOf('else r.framePlate(0)'));
  assert.match(printed, /r\.framePlate\(box\.max\.y\)/);
  assert.doesNotMatch(printed, /frameOnPlate|frameModel/);
});

test('on a phone Developers folds its detail, keeps the limits in sight, and a link into a fold opens it', async () => {
  const load = async (phone) => {
    globalThis.window = { matchMedia: () => ({ matches: phone }) };
    try {
      const { PhoneFold } = await server.ssrLoadModule('/src/components/PhoneFold.tsx');
      return render(createElement(PhoneFold, { label: 'Show the code', section: 'ways' }, createElement('p', null, 'inside')));
    } finally {
      delete globalThis.window;
    }
  };
  assert.equal(await load(false), '<p>inside</p>', 'a wide page shows it at once');
  // Closed, and marked so that openSection opens it for its own address (checked below).
  assert.match(await load(true), /^<details class="dev-fold" data-with="ways"><summary>Show the code<\/summary>[\s\S]*inside/);

  // The whole page as a phone first draws it.
  const before = globalThis.location;
  globalThis.location = { hostname: 'drawplate.test', hash: '', search: '', pathname: '/developers' };
  globalThis.window = { matchMedia: () => ({ matches: true }), location: globalThis.location };
  let html;
  try {
    const { default: Page } = await server.ssrLoadModule('/src/pages/DevelopersPage.tsx');
    html = render(createElement(Page, { nav: { go: () => {}, theme: 'light', setTheme: () => {} }, route: { path: '/developers' } }));
  } finally {
    delete globalThis.window;
    if (before) globalThis.location = before;
    else delete globalThis.location;
  }
  // Every address that Home, the guides and old bookmarks use is there before anything is opened.
  for (const id of ['try', 'lab', 'ways', 'cli', 'orca-hook', 'rules', 'tpu-limits', 'solver', 'roadmap', 'accuracy', 'limits', 'receipts', 'prints'])
    assert.equal(html.split(`id="${id}"`).length, 2, '#' + id + ' is on the page once');
  // The editor works on a phone without opening anything.
  assert.match(html, /aria-label="G-code to check"/);
  // The known limits and the read-only promise are never folded away.
  for (const id of ['limits', 'printer']) {
    const before = html.slice(0, html.indexOf(`id="${id}"`));
    assert.equal(before.split('<details').length, before.split('</details>').length, '#' + id + ' stands in no fold');
    const own = html.slice(html.indexOf(`id="${id}"`)).split(/<\/dl>|<\/ul>/)[0];
    assert.doesNotMatch(own, /<details|aria-expanded/);
  }
  for (const id of ['solver', 'receipts', 'prints', 'measured'])
    assert.match(html, new RegExp(`<details(?![^>]*\\sopen=)[^>]* id="${id}"`), id + ' starts closed');
  // Home's "How it was measured" goes to #accuracy, so the method under the score opens for it.
  assert.match(html, /<details class="dev-how" id="measured" data-with="accuracy">/);
  // The front page's failures link to #rules: every rule, the limits and the saved Orca slice open from there.
  assert.equal(html.match(/data-with="rules"/g).length, 3);

  const { openSection } = await server.ssrLoadModule('/src/components/DevFold.tsx');
  const node = (tagName, parentElement = null) => ({ tagName, parentElement, open: false });
  const around = node('DETAILS'), target = node('DIV', around), beside = node('DETAILS');
  const doc = {
    getElementById: (id) => (id === 'rules' ? target : null),
    querySelectorAll: (query) => (query === 'details[data-with="rules"]' ? [beside] : []),
  };
  assert.equal(openSection('rules', doc), target);
  assert.ok(around.open && beside.open);
  assert.equal(openSection('nothing', doc), null);
  assert.equal(openSection('"]', doc), null);
  assert.match(source('src/pages/DevelopersPage.tsx'), /openSection\(window\.location\.hash\.slice\(1\)\)/);

  const css = source('src/pages/developers.css');
  const phone = css.slice(css.indexOf('@media (max-width: 767px)'));
  assert.match(phone, /\.code-window pre code \{\s*white-space: pre-wrap;/, 'a command is never cut at the edge');
});

test('while a check runs, the screen says once that it is checking', () => {
  const said = (path) => [...source(path).matchAll(/'(Checking your print[^']*)'/g)].map((m) => m[1]);
  assert.deepEqual([...said('src/pages/WorkbenchPage.tsx'), ...said('src/components/studio/PlateStage.tsx')], ['Checking your print']);
});

test('on a flow failure the Orca path and the margin are each said once', async () => {
  const load = (path) => server.ssrLoadModule('/src/components/studio/' + path);
  const { FlowReadout } = await load('ScarReadout.tsx');
  const { OrcaFixSheet } = await load('OrcaFixSheet.tsx');
  const check = checked(sample('tpu-spike'));
  const readout = render(createElement(FlowReadout, { check }));
  const page = readout + render(createElement(OrcaFixSheet, { check }));
  assert.match(readout, /class="hero-number">3\.99 <span>mm³\/s</, 'the number to set is the largest thing beside its steps');
  assert.match(readout, /Max volumetric speed for TPU on Head\u00a04/, 'and it is named');
  assert.match(readout, /peak melt flow on Head\u00a04/, 'a head number stays on the line with its word');
  for (const words of [/Volumetric speed limitation/g, /5% under the 4\.20 cap/g])
    assert.equal(page.match(words)?.length, 1, String(words));
});
