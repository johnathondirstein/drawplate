/** Every answer the studio gives about a file looks different, names the real problem and has one way on. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const root = new URL('../', import.meta.url);
const source = (path) => fs.readFileSync(new URL(path, root), 'utf8');
let server, engine, lib, ui, createElement, render;

before(async () => {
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
  lib = { ...(await load('lib/drawplate.ts')), ...(await load('lib/plateChecks.ts')) };
  ui = {
    ...(await load('components/studio/VerdictBanner.tsx')),
    ...(await load('components/studio/PrimaryActionBar.tsx')),
    ...(await load('components/studio/ModelSetupBento.tsx')),
    ...(await load('components/studio/plateSplit.ts')),
    ...(await load('components/studio/PrintReceiptCard.tsx')),
    ...(await load('components/studio/TechnicalDrawer.tsx')),
    ...(await load('components/studio/OrcaFixSheet.tsx')),
    ...(await load('components/studio/LayerStrip.tsx')),
    ...(await load('components/studio/HeadRail.tsx')),
    ...(await load('components/EngineRules.tsx')),
    ...(await load('components/link/SentinelBar.tsx')),
    ...(await load('lib/sentinelState.ts')),
    ...(await load('components/studio/verdictState.ts').catch(() => ({}))),
    ...(await load('pages/WorkbenchPage.tsx')),
    ...(await load('lib/receiptCard.ts')),
  };
  engine = await import('../public/pkg/drawplate_wasm.js');
  await engine.default({ module_or_path: fs.readFileSync(new URL('public/pkg/drawplate_wasm_bg.wasm', root)) });
});
after(() => server.close());

/* Files, all made from the engine's own examples */

const bytes = (gcode) => new TextEncoder().encode(gcode);
const sample = (name) => engine.generate_showcase_gcode(name);
const cutOff = () => sample('tpu-spike').split('\n').slice(0, 3000).join('\n');
const otherPrinter = () => '; printer_model = Bambu Lab X1 Carbon\n' + sample('clean-four-head');
const noFilament = () => sample('clean-four-head').replace(/^; *filament_type.*$/gm, '');
const unknownCommand = () => sample('clean-four-head').replace(';LAYER_CHANGE', 'MY_STRANGE_MACRO\n;LAYER_CHANGE');

/** What the page holds after a check, with the engine's real report and markers. */
function checked(gcode, extra = {}) {
  const preview = engine.extract_gcode_preview_bytes(bytes(gcode), '{}');
  const meta = JSON.parse(preview.metadataJson());
  const receipt = JSON.parse(preview.receiptJson());
  const selected = meta.markers.find(lib.isPlaced) ?? meta.markers[0];
  const original = { meta, receipt, segments: preview.takeSegments() };
  return {
    source: { origin: 'user', name: 'part.gcode' }, original, data: original, selected, custom: false,
    override: null, configure() {}, repair() {}, again() {}, showFixed() {}, jump() {}, ...extra,
  };
}
const text = (html) => html.replace(/<[^>]+>/g, '|').replaceAll('\u00a0', ' ').replaceAll('&#x27;', "'");
const nothing = () => {};
const banner = (check, props = {}) =>
  render(createElement(ui.PrintBanner, {
    source: check.source, check, archive: {}, marks: new Map(), copy: { ending: '.gcode', save: nothing },
    open: nothing, leadTo: nothing, openFilaments: nothing, checkLoaded: nothing, ledOn: false, ...props,
  }));
const main = (html) => [...html.matchAll(/btn-primary"[^>]*>([^<]*)</g)].map((m) => m[1]);
const state = (html) => /data-state="([^"]+)"/.exec(html)?.[1];

/* The words for every code */

/** The argument list that starts at an opening parenthesis. */
function args(code, at) {
  let depth = 0, quoted = false;
  for (let i = at; i < code.length; i++) {
    if (code[i] === '\\') i++;
    else if (code[i] === '"') quoted = !quoted;
    else if (!quoted && code[i] === '(') depth++;
    else if (!quoted && code[i] === ')' && !--depth) return code.slice(at, i + 1);
  }
  throw new Error('unbalanced call');
}

/** Every code the checker can put in a report, read from the Rust source. */
function engineCodes() {
  const dir = new URL('../crates/drawplate-u1-core/src/', root);
  const files = [
    'gcode_verify.rs',
    ...fs.readdirSync(new URL('gcode_verify/', dir), { recursive: true })
      .filter((f) => f.endsWith('.rs') && !/^(tests|regressions)\b/.test(f))
      .map((f) => 'gcode_verify/' + f),
  ];
  const CODE = /"([A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+)"/;
  const problems = new Set(), notes = new Set(), unread = [];
  for (const file of files) {
    // Up to the tests at the end. A helper that only tests use can stand anywhere before them.
    const rust = fs.readFileSync(new URL(file, dir), 'utf8').split(/#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))? )?mod\b/)[0];
    for (const call of rust.matchAll(/(?<!fn )\b(?:push_violation|push_repeated|invalid_input_report)\(/g)) {
      const list = args(rust, call.index + call[0].length - 1);
      // Left out: the helper that passes on the code it was given.
      if (/^\(log, line, code, detail\)$/.test(list)) continue;
      const into = /advisories/.test(list) ? [notes] : [problems];
      if (/advisories/.test(list) && /violations/.test(list)) into.push(problems);
      const found = CODE.exec(list)?.[1];
      if (found) into.forEach((set) => set.add(found));
      else {
        // The code was chosen just above: let code = if ... { "A" } else { "B" };
        const above = rust.slice(0, call.index);
        const chosen = above.slice(above.lastIndexOf('let code ='));
        const both = /^let code = if[^;]*;/.exec(chosen)?.[0].matchAll(new RegExp(CODE, 'g'));
        const named = both ? [...both].map((m) => m[1]).filter((c) => !/EXTRUDER$/.test(c)) : [];
        if (!named.length) unread.push(file + ': ' + list.slice(0, 80));
        named.forEach((c) => into.forEach((set) => set.add(c)));
      }
    }
    for (const field of rust.matchAll(/\bcode: ([^,\n]+)/g)) {
      const found = CODE.exec(field[1])?.[1];
      if (found) (/advisories,\s*GcodeViolation \{[^}]*$/.test(rust.slice(0, field.index)) ? notes : problems).add(found);
      else if (!/^(code\.(?:into|to_owned)\(\)|v\.code\.clone\(\)|finding\.code\.clone\(\)|String|&str)/.test(field[1]))
        unread.push(file + ': code: ' + field[1]);
    }
  }
  return { problems, notes, unread };
}

test('every problem the engine can report has a plain name and one thing to do', () => {
  const { problems, notes, unread } = engineCodes();
  assert.deepEqual(unread, [], 'each place that reports a finding names its code');
  assert.ok(problems.size >= 45, `only ${problems.size} codes were read`);
  for (const code of ['PROGRAM_TRUNCATED', 'UNSUPPORTED_MOTION_COMMAND', 'UNSUPPORTED_EXTRUSION_OVERRIDE',
    'BINARY_OR_ARCHIVE_INPUT', 'BED_TEMP_DROP', 'PRIME_TOWER_CROSSES_PART', 'EXCESSIVE_TEMPERATURE'])
    assert.ok(problems.has(code), code + ' was not read from the source');
  const missing = [...problems].filter((code) => !lib.CODE_HELP?.[code] && !notes.has(code));
  assert.deepEqual(missing, []);
  const generic = lib.advisoryText('NOT_A_CODE');
  assert.deepEqual([...notes].filter((c) => !lib.CODE_HELP?.[c] && lib.advisoryText(c) === generic), []);
  for (const [code, { name, todo }] of Object.entries(lib.CODE_HELP)) {
    // The one command a person has to search for in their own custom G-code may be named.
    assert.doesNotMatch(name + todo.replace('RESTORE_GCODE_STATE', ''), /[A-Z]_[A-Z]|\bT[0-3]\b/, code);
    assert.match(todo, /^[A-Z].*\.$/, code);
  }
  assert.doesNotMatch(lib.problemName('BRAND_NEW_CODE'), /BRAND/);
});

test('every problem with the loaded spools or the run itself has words too, and none shows its code', () => {
  const rust = source('../crates/drawplate-u1-core/src/head_contract.rs').split('#[cfg(test)]')[0];
  const spools = new Set([...rust.matchAll(/\.finding\(\s*[^,]+,\s*"([A-Z][A-Z0-9_]+)"/g)].map((m) => m[1]));
  assert.ok(spools.size >= 10, `only ${spools.size} spool codes were read`);
  for (const code of ['FILAMENT_NOT_LOADED', 'STALE_TPU_PA_CLOG_RISK', 'RFID_FIRST_LAYER_TEMP_UNDERSHOOT'])
    assert.ok(spools.has(code), code + ' was not read from the source');
  assert.deepEqual([...spools].filter((code) => !ui.SPOOL_LABELS[code]), []);

  // Answers to a request that was refused. They are never shown as a finding.
  const refusals = ['DEMO_MODE', 'CLI_DISABLED', 'SENTINEL_OFF', 'PRINTER_UNREACHABLE', 'NO_ACTIVE_JOB',
    'AUDIT_IN_PROGRESS', 'NO_RECEIPT', 'CANCEL_DO_NOT_RESUME'];
  const run = new Set(['sentinel', 'u1-telemetry'].flatMap((name) =>
    [...source(`../cockpit/${name}.mjs`).matchAll(/'([A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+|VIOLATION)'/g)].map((m) => m[1])));
  const found = [...run].filter((code) => !refusals.includes(code));
  assert.ok(found.includes('VIOLATION') && found.length >= 10, `only ${found.length} cockpit codes were read`);
  const unnamed = ui.sentinelProblem('BRAND_NEW_CODE');
  assert.doesNotMatch(unnamed, /BRAND/);
  assert.deepEqual([...spools, ...found].filter((code) => ui.sentinelProblem(code) === unnamed), []);
  for (const code of [...spools, ...found]) assert.doesNotMatch(ui.sentinelProblem(code), /[A-Z]_[A-Z]/, code);
});

test('the prime tower, small part and line width notes say what to change in Orca', () => {
  const { problems, notes } = engineCodes();
  const report = (nozzle) => ({
    headNozzleMm: [nozzle, nozzle, nozzle, nozzle], heads: [1, 2, 3, 4].map((head) => ({ head, used: head === 1 })),
  });
  const recipe = (code, nozzle = 0.4) => lib.orcaFixRecipe({ code, detail: '', head: 1, line: 0 }, report(nozzle));
  for (const [code, where] of [
    ['PRIME_TOWER_OUTSIDE_MESH', /Prime tower/], ['PRIME_TOWER_PAST_EDGE', /Prime tower/], ['MANY_SMALL_PARTS_NO_BRIM', /Brim type/],
  ]) {
    assert.ok(notes.has(code) && !problems.has(code), `${code} is a note and never fails a file`);
    assert.ok(lib.CODE_HELP[code], code);
    assert.notEqual(lib.advisoryText(code), lib.advisoryText('NOT_A_CODE'), code);
    assert.match(recipe(code).breadcrumb, where, code);
  }
  // The width the page names is the narrowest one the engine takes without a note.
  const finish = source('../crates/drawplate-u1-core/src/gcode_verify/finish.rs');
  const times = Number(/let min_lw = ([\d.]+) \* nozzle_mm/.exec(finish)?.[1]);
  assert.equal(times, 1.19);
  for (const [nozzle, width] of [[0.4, '0.48'], [0.6, '0.72']]) {
    assert.equal(recipe('WEAK_PEI_SQUISH', nozzle).copyValue, width);
    assert.ok(Number(width) >= times * nozzle && Number(width) - 0.01 < times * nozzle);
  }
});

test('Developers lists what is only ever a note apart from the rules that fail a file', () => {
  const { problems, notes } = engineCodes();
  // A note that leaves the check unfinished also keeps the file from passing, so it is not listed there.
  const stops = (code) => lib.stoppingNote({ advisories: [{ code, detail: '' }] });
  const only = Object.keys(lib.CODE_HELP).filter((code) => notes.has(code) && !problems.has(code) && !stops(code));
  assert.ok(only.includes('PHANTOM_MULTI_EXTRUDER_VOLUME'));
  globalThis.window = { matchMedia: () => ({ matches: false }), location: { hash: '' } };
  const page = render(createElement(ui.EngineRules));
  delete globalThis.window;
  const [rules, rest] = page.split('These are notes. A file can still pass with them.');
  const listed = (html) => [...html.matchAll(/<code[^>]*>([A-Z_0-9]+)<\/code>/g)].map((m) => m[1]);
  assert.deepEqual(listed(rest).sort(), only.sort());
  assert.ok(listed(rules).length >= 5);
  assert.deepEqual(listed(rules).filter((code) => !problems.has(code)), []);
});

test('a cut-off file is called cut off, with no pin, no layer and no automatic fix', () => {
  const check = checked(cutOff());
  const { report, markers } = check.original.meta;
  assert.ok(report.violationCountsByCode.PROGRAM_TRUNCATED);
  assert.ok(!markers.some(lib.isPlaced), 'nothing on the plate is at fault');
  const html = text(banner(check));
  assert.match(html, /This file is cut off/);
  assert.match(html, /It should have 52 layers, but only \d+ are here/);
  assert.doesNotMatch(html, /One move|on layer 1|Try a fix/);
  assert.match(text(render(createElement(ui.OrcaFixSheet, { check }))), /export a new file/);
});

test('loose G-code for another printer says so first', () => {
  const html = text(banner(checked(otherPrinter())));
  assert.match(html, /Made for another printer/);
  assert.doesNotMatch(html, /One move|Try a fix/);
});

test('a problem list never shows an engine code', () => {
  const check = checked(otherPrinter().split('\n').slice(0, 3000).join('\n'));
  const html = text(render(createElement(ui.AttentionCard, { check, showPlate: nothing })));
  assert.match(html, /Made for another printer/);
  assert.match(html, /The end of the file is missing/);
  assert.doesNotMatch(html, /[A-Z]+_[A-Z]+|Show on plate/);
});

test('"Try a fix" is offered exactly when the engine can fix the file', () => {
  for (const [gcode, can] of [
    [sample('tpu-spike'), true], [sample('cold-heat'), true], [cutOff(), false], [otherPrinter(), false],
  ]) {
    const { report } = checked(gcode).original.meta;
    const patch = JSON.parse(engine.suggest_safe_gcode_patch_json(bytes(gcode), '{}'));
    assert.equal(patch.changed && patch.afterReport.verdict === 'PASS', can);
    assert.equal(lib.canRepair(report), can);
    assert.deepEqual(main(banner(checked(gcode))), [can ? 'Try a fix' : 'See how to fix it']);
  }
  // An attempt that did not work out leaves a message, not a gap.
  const patch = { changed: false, afterReport: { verdict: 'FAIL', advisories: [] } };
  const tried = text(banner(checked(sample('tpu-spike'), { fix: patch })));
  assert.match(tried, /could not make a safe copy/);
});

/* One look and one way on for each answer */

test('each answer has its own state, word and drawing', () => {
  const seen = Object.keys(ui.BADGES).map((name) => {
    const html = render(createElement(ui.VerdictBanner, { state: name, title: 'x', actions: null }));
    assert.equal(state(html), name);
    assert.ok(html.includes(ui.BADGES[name]));
    return /<svg.*?<\/svg>/s.exec(html)[0];
  });
  assert.equal(seen.length, 8);
  assert.equal(new Set(seen).size, 8, 'no two share an icon');
  assert.equal(new Set(Object.values(ui.BADGES)).size, 8, 'no two share a word');
  const waiting = render(createElement(ui.VerdictBanner, { title: 'Checking', actions: null }));
  assert.equal(state(waiting), 'checking');
  assert.doesNotMatch(waiting, /answer-badge|data-verdict/);
  assert.match(waiting, /class="answer-checking"><svg/, 'a drawn clock, never a blank square');
  assert.doesNotMatch(waiting, /ghost/);
});

test('the state follows the verdict, and settings chosen by hand never earn a plain pass', () => {
  const report = (verdict, extra) => ({ verdict, advisories: [], layer1BoundsMm: [100, 100, 120, 120], ...extra });
  const pass = report('PASS');
  assert.equal(ui.checkState(pass), 'pass');
  assert.equal(ui.checkState(pass, { siblingsPassed: false }), 'notes');
  assert.equal(ui.checkState(report('PASS', { advisories: [{ code: 'FLOW_AT_LIMIT' }] })), 'notes');
  assert.equal(ui.checkState(report('PASS', { layer1BoundsMm: [1, 100, 120, 120] })), 'fail');
  assert.equal(ui.checkState(report('INCOMPLETE')), 'incomplete');
  assert.equal(ui.checkState(report('INVALID')), 'unreadable');
  assert.equal(ui.checkState(pass, { custom: true }), 'notes');
  assert.equal(ui.checkState(pass, { custom: true, declared: report('FAIL') }), 'fail');
  assert.equal(ui.checkState(pass, { custom: true, missingComparison: true }), 'incomplete');
});

test('each answer has exactly one main button, and it moves you on', () => {
  const clean = { ...checked(sample('clean-four-head')) };
  const bare = structuredClone(clean.original);
  bare.meta.report.advisories = [];
  for (const [check, look, label] of [
    [{ ...clean, original: bare, data: bare }, 'pass', 'Check loaded spools'],
    [clean, 'notes', 'Check loaded spools'],
    [checked(noFilament()), 'incomplete', 'Confirm 4 filaments'],
    [checked(unknownCommand()), 'incomplete', 'See the command'],
    [checked(sample('tpu-spike')), 'fail', 'Try a fix'],
    [{ ...clean, error: 'file' }, 'unreadable', 'Open another file'],
  ]) {
    const html = banner(check);
    assert.equal(state(html), look);
    assert.deepEqual(main(html), [label], look);
    if (look !== 'unreadable') assert.doesNotMatch(html, /Open another file/, 'the toolbar has that one');
  }
  assert.match(text(banner(checked(noFilament()))), /which filament is on all four heads\./);
});

test('"read the note" always comes with a note, and one plate never speaks for the others', () => {
  const clean = checked(sample('clean-four-head'));
  const bare = structuredClone(clean.original);
  bare.meta.report.advisories = [];
  const quiet = { ...clean, original: bare, data: bare };
  const plates = [1, 2].map((n) => ({ entryName: `Metadata/plate_${n}.gcode`, index: n }));
  const two = {
    archive: { info: { plates }, plate: plates[0], choose: nothing },
    marks: new Map([[plates[0].entryName, 'passed']]),
  };
  const byHand = { custom: true, declared: { report: { ...bare.meta.report, verdict: 'INCOMPLETE' } } };
  for (const html of [
    banner(quiet, two), banner(clean, two), banner(clean), banner({ ...quiet, ...byHand }), banner({ ...clean, ...byHand }),
  ]) {
    assert.equal(state(html), 'notes');
    const note = /class="answer-note">([^<]+)</.exec(html)?.[1];
    assert.ok(note, 'the badge points at a note');
    assert.equal(html.split(note).length, 2, 'and it is said once');
  }
  for (const check of [quiet, clean]) {
    const html = text(banner(check, two));
    assert.match(html, /This check covers only Plate 1\./);
    assert.doesNotMatch(html, /Nothing here stops the print/);
  }
  const unknown = text(banner({ ...quiet, custom: true, missingComparison: true }));
  assert.match(unknown, /passes with your settings/);
});

test('while the button above leads, the one it leads to is quiet', () => {
  const check = checked(noFilament());
  const rail = (lead) =>
    main(render(createElement(ui.HeadRail, { mode: 'check', check, lead, myU1: { nozzleMm: 0.6, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] } })));
  assert.deepEqual(rail(false), []);
  assert.deepEqual(rail(true), ['Check these filaments']);
  assert.deepEqual(main(banner(check, { ledOn: true })), []);
});

test('a missing nozzle size is asked for, never said to come from the file', () => {
  // No TPU: without a size the engine assumes 0.4 mm, and the TPU in this sample is too fast for that.
  const check = checked(sample('clean-four-head')
    .replace(/^;.*nozzle_diameter.*\n/gm, '')
    .replace(/^; *filament_type.*$/gm, '; filament_type = PLA;PETG;PLA;PLA'));
  assert.deepEqual(main(banner(check)), ['Confirm nozzle size']);
  const form = render(createElement(ui.Override, {
    check, report: check.original.meta.report, myU1: { nozzleMm: 0.6, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] }, lead: true,
  }));
  assert.match(form, /leaves out the nozzle size/);
  assert.doesNotMatch(form, /read these from/);
  assert.match(form, /btn-primary">\s*Check again/);
  assert.deepEqual(main(banner(check, { ledOn: true })), []);
});

test('after a fix the headline is about the fixed file', () => {
  const gcode = sample('tpu-spike');
  const patch = JSON.parse(engine.suggest_safe_gcode_patch_json(bytes(gcode), '{}'));
  const fixed = checked(patch.patchedGcode).original;
  const html = banner(checked(gcode, { fix: patch, fixed, previewing: true }));
  assert.equal(state(html), 'fixed');
  assert.match(text(html), /\|Fixed copy passed/);
  assert.doesNotMatch(text(html), /over its flow limit/);
  assert.deepEqual(main(html), ['Save fixed file']);
  let shown;
  const live = checked(gcode, { repair: (show) => (shown = show) });
  const bar = createElement(ui.PrintBanner, {
    source: live.source, check: live, archive: {}, marks: new Map(), copy: {}, open: nothing, leadTo: nothing,
  });
  // The fix is put on show at once, on a person's own file as well as on the example.
  const { act } = ui.choose(ui.PrintBanner(bar.props).props.actions.props.actions, nothing).main;
  act();
  assert.equal(shown, true);
});

test('two filaments that need different beds lead to split plates in plain words', () => {
  const plate = (plateIndex, polymersUsed, bedWindowC) =>
    ({ plateIndex, polymersUsed, bedWindowC, compatible: true, objectCount: 1, recommendedBedTempC: bedWindowC[1] });
  const split = {
    report: {
      needsSplit: true, warnings: [], plates: [plate(1, ['PLA', 'TPU'], [50, 65]), plate(2, ['PETG'], [70, 85])],
      conflictSummary: 'Disjoint Textured PEI bed windows: required floor 70 C > softening limit 65 C.',
    },
    plates: [new Uint8Array(), new Uint8Array()],
  };
  const offer = ui.splitOffer(split);
  assert.equal(offer.label, 'Split into 2 plates');
  assert.equal(offer.sentence.replaceAll('\u00a0', ' '),
    'PETG needs a 70 to 85 °C bed. PLA and TPU need a 50 to 65 °C bed. One plate cannot do both.');
  const html = render(createElement(ui.SplitResult, { split, stem: 'part', lead: false }));
  assert.doesNotMatch(html, /Disjoint|softening|plate\(s\)| · /);
  assert.deepEqual(main(html), []);
  const act = () => {};
  const { main: first, second } = ui.choose({ kind: 'example', download: act, split: { label: offer.label, act } }, act);
  assert.deepEqual([first.label, second.label], ['Split into 2 plates', 'Save as one plate']);
});

test('only an archive with no usable model is beyond its settings', () => {
  for (const raw of ['Invalid .3mf archive: missing 3D/3dmodel.model', "CRC32 mismatch on 'a'", 'This archive gives the wrong size for a file inside it, so nothing was checked', 'Invalid PKZIP local header signature'])
    assert.equal(lib.brokenArchive(raw), true, raw);
  // This one can be put right on the page, so its controls stay.
  assert.equal(lib.brokenArchive("Filament slot 2 uses 'WOOD', which has no Snapmaker U1 temperature data here."), false);
});

test('a plan for a print leaves out what nobody has measured, and does not compete', () => {
  const { report } = checked(sample('clean-four-head')).original.meta;
  const html = render(createElement(ui.PrintReceiptCard, { data: ui.cardFromSlice(report, 'part.gcode') }));
  assert.match(html, /Layers planned/);
  assert.doesNotMatch(html, /Not measured|Not included/);
  assert.deepEqual(main(html), []);
});

/* Contrast and cut words, from the stylesheets themselves */

function theme(selector) {
  const css = source('src/index.css');
  const block = css.slice(css.indexOf(selector + ' {'));
  return Object.fromEntries([...block.slice(0, block.indexOf('}')).matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1], m[2]]));
}
function contrast(a, b) {
  const light = (hex) => [1, 3, 5].reduce((sum, i, n) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return sum + [0.2126, 0.7152, 0.0722][n] * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  }, 0);
  const [hi, lo] = [light(a), light(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

test('every badge, tint and rail label reads at 4.5 to 1 or better in both themes', () => {
  const css = source('src/workspace.css');
  const rules = [...css.matchAll(/((?:\[data-verdict='\w+'\],?\s*)+)\{([^}]*)\}/g)];
  const states = new Map();
  for (const [, selectors, body] of rules)
    for (const [, name] of selectors.matchAll(/data-verdict='(\w+)'/g))
      states.set(name, Object.fromEntries([...body.matchAll(/--([\w-]+): var\(--([\w-]+)\)/g)].map((m) => [m[1], m[2]])));
  assert.deepEqual([...states.keys()].sort(), ['fail', 'fixed', 'heads', 'incomplete', 'notes', 'pass', 'printer', 'unreadable']);
  // Every finished answer fills its own tinted block. On bare white, a pass with notes read as not finished.
  for (const [name, own] of states) assert.ok(own['verdict-wash'] && own['verdict-wash'] !== 'surface', `${name} has no tint`);
  for (const [, selectors, body] of rules) assert.doesNotMatch(body, /padding/, `${selectors.trim()} keeps the block's own padding`);
  // Five tints: passed, not finished, do not print, not readable, and waiting on the printer or a head.
  assert.equal(new Set([...states.values()].map((own) => own['verdict-wash'])).size, 5);
  assert.notEqual(states.get('heads')['verdict-wash'], states.get('incomplete')['verdict-wash']);
  for (const key of ['verdict', 'verdict-wash']) assert.equal(states.get('notes')[key], states.get('pass')[key], 'a pass with notes is a pass');
  for (const tokens of [theme(':root'), theme("[data-theme='slate']")]) {
    for (const [name, own] of states) {
      const badge = tokens[own.verdict ?? 'ink-muted'], ink = tokens[own['verdict-ink'] ?? 'on-action'];
      const wash = tokens[own['verdict-wash']];
      assert.ok(contrast(badge, ink) >= 4.5, `${name} badge ${contrast(badge, ink).toFixed(2)}`);
      for (const words of ['ink', 'ink-muted'])
        assert.ok(contrast(tokens[words], wash) >= 4.5, `${name} ${words} on its tint`);
    }
    const label = /\.rail-state\.fault \{\s*color: var\(--([\w-]+)\)/.exec(css)?.[1] ?? 'fault';
    assert.ok(contrast(tokens[label], tokens['fault-wash']) >= 4.5, 'rail label');
  }
});

test('a chosen head is marked by its fill, never by a bar on one side', () => {
  assert.doesNotMatch(source('src/workspace.css'), /inset 0 -?[1-9]\d*px 0|inset -?[1-9]\d*px 0 0/);
});

test('a file name is never cut, and nothing is written over the layer bars', () => {
  const rule = /\.switcher-name \{([^}]*)\}/.exec(source('src/pages/studio.css'))[1];
  assert.doesNotMatch(rule, /ellipsis|nowrap|hidden/);
  const { data } = checked(sample('clean-four-head'));
  const strip = render(createElement(ui.LayerStrip, {
    data, layer: 1, step: nothing, limit: 'Flow limit',
  }));
  assert.doesNotMatch(strip, /<text/);
});
