/** The landing, Developers and Watch pages: they say no more than the evidence does. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { COMPARISON_TABS, HARDWARE_CATCH_ROWS } from '../src/data/empiricalProof.ts';
import { REAL_PEEL_PROOF } from '../src/data/peelProof.ts';

const WEB = fileURLToPath(new URL('..', import.meta.url));
const source = (file) => fs.readFileSync(path.join(WEB, file), 'utf8');
const facts = JSON.parse(source('../spec/facts.json'));
const tab = (id) => COMPARISON_TABS.find((t) => t.id === id);
const row = (id) => HARDWARE_CATCH_ROWS.find((r) => r.id === id);

let vite;
before(async () => {
  const { createServer } = await import('vite');
  vite = await createServer({
    root: WEB, appType: 'custom', logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
  });
});
after(async () => {
  await vite?.close();
});

async function markup(file, name, props = {}) {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const component = (await vite.ssrLoadModule(file))[name];
  return renderToStaticMarkup(createElement(component, props));
}

test('the landing photo beside the measured numbers is the photo they were measured from', async () => {
  const measured = facts.physicalPrintStatus.liveShowdownPrint.peelLabRealPhoto.image;
  assert.equal(REAL_PEEL_PROOF.a.src, measured);
  assert.equal(tab('clean-undersides').file, measured);
  assert.equal(tab('clean-undersides').cropClass, 'crop-whole', 'and it is shown whole');
  assert.match(source('src/components/hybrid/hybrid.css'), /\.crop-whole \{\s*object-fit: contain;/);
  const hero = await markup('/src/components/hybrid/HeroProofCompare.tsx', 'HeroProofCompare');
  assert.match(hero, /src="\/media\/peel-real-ab-underside\.jpg"/);
  assert.match(hero, /image contrast measured from this photo, not roughness or peel force/);
  assert.match(hero, /Reported from a separate live print/);
});

test('every example and failure shows the evidence class spec/facts.json gives it', async () => {
  const carried = [
    ...COMPARISON_TABS.map((t) => t.evidence),
    ...COMPARISON_TABS.flatMap((t) => (t.timelapse ? [t.timelapse.evidence] : [])),
    ...HARDWARE_CATCH_ROWS.filter((r) => r.id !== 'pair-orca').map((r) => r.evidence),
  ];
  assert.ok(carried.length >= 9);
  for (const evidence of carried) {
    assert.ok(evidence, 'nothing is shown without saying what it rests on');
    if (evidence.record)
      assert.equal(evidence.class, facts.physicalPrintStatus[evidence.record].evidenceClass, evidence.record);
    else assert.equal(evidence.class, 'photo-only');
  }
  const rows = await markup('/src/components/hybrid/ProofRowList.tsx', 'ProofRowList');
  assert.equal(rows.match(/class="hhistory-evidence"/g).length, 4);
  assert.equal(rows.match(/class="hhistory-row"/g).length, 4, 'setup is not listed as a failure');
  assert.match(rows, /drawplate pair-orca/);
  // A photo takes a moment to arrive, so every tile has a drawing of its own under it.
  const tiles = [...rows.matchAll(/class="hhistory-icon-tile"[^>]*><svg[^>]*><path d="([^"]+)"/g)].map((m) => m[1]);
  assert.equal(new Set(tiles).size, 4);
});

test('a row about a real failure opens the photo of that failure, never a clean demo', async () => {
  const rows = await markup('/src/components/hybrid/ProofRowList.tsx', 'ProofRowList');
  const goes = [...rows.matchAll(/class="hhistory-row" href="([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual(goes, ['/#first-layer-grip', '/#stray-swap-catch', '/developers#rules', '/#resume-shift-halt']);
  for (const r of HARDWARE_CATCH_ROWS.filter((r) => r.tab)) assert.equal(tab(r.tab).file, r.thumb, r.id);
});

test('links to the source follow REPO_PUBLIC, and the license texts come with the site', async () => {
  const { REPO_PUBLIC, REPO_URL } = await import('../src/lib/basics.ts');
  const footer = await markup('/src/components/Navigation.tsx', 'SiteFooter');
  assert.equal(footer.includes(REPO_URL), REPO_PUBLIC);
  for (const name of ['LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md']) {
    assert.ok(footer.includes(`href="/${name}"`), name);
    assert.equal(source('public/' + name), source('../' + name), name + ' is the same text');
  }
  // One switch opens every link, so none may be written past it.
  const pages = fs.readdirSync(path.join(WEB, 'src'), { recursive: true }).filter((f) => f.endsWith('.tsx'));
  const loose = pages.filter((f) => !f.endsWith('Navigation.tsx') && /REPO_URL|github\.com\/johnathondirstein/.test(source('src/' + f)));
  assert.deepEqual(loose, []);
});

test('one corner photo is not given a cause, and a note is not called a catch', () => {
  assert.equal(row('brim').evidence.class, 'photo-only');
  assert.doesNotMatch(row('brim').summary, /pulled|caused|because/i);
  assert.match(row('brim').summary, /note about the elephant-foot setting, and the file can still pass/);
  assert.match(tab('first-layer-grip').evidence.note, /cause is not proven/);
  assert.doesNotMatch(row('temperature').summary, /Drawplate split/);
});

test('the landing page puts no green PASS on an archived slice and merges no two prints', async () => {
  const nav = { go: () => {}, theme: 'light', setTheme: () => {} };
  const page = await markup('/src/pages/LandingPage.tsx', 'default', { nav });
  assert.doesNotMatch(page, /slice-proof|status-pill|>PASS</);
  assert.doesNotMatch(page, /this same part|Printed live/);
  assert.match(page, /href="\/developers#rules"[^>]*>Numbers from the saved Orca 2\.4\.2 test slice/);
});

test('where you are is shown by a filled shape, never by a line under the word', () => {
  const sheets = fs.readdirSync(path.join(WEB, 'src'), { recursive: true }).filter((f) => f.endsWith('.css'));
  const current = /\[aria-(current|selected|pressed)\b/;
  const bad = [];
  let seen = 0;
  for (const file of sheets) {
    const css = source('src/' + file).replace(/\/\*[\s\S]*?\*\//g, '');
    for (const [, selector, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!current.test(selector)) continue;
      seen += 1;
      if (
        /::(after|before)/.test(selector) ||
        /border-bottom(?!-(left|right)-radius)|text-decoration(-line)?\s*:\s*underline|box-shadow\s*:\s*inset 0 -/.test(body)
      )
        bad.push(`${file}: ${selector.trim()}`);
    }
  }
  assert.ok(seen >= 4, `only ${seen} current-item rules found`);
  assert.deepEqual(bad, []);
});

test('moving the tower on the front page does not move the headline or a button', () => {
  // The two columns share a row and the words are centered in it, so nothing beside them may change height.
  const css = source('src/pages/landing.css');
  assert.match(css, /\.plate-view \{\s*position: relative;\s*height: min\(/);
  assert.match(css, /\.plate-bar > p \{\s*min-width: 15em;/, 'and the line beside the two buttons keeps its width');
  assert.match(source('src/pages/LandingPage.tsx'), /const PLACE = <div className="plate"><div className="plate-view" \/><div className="plate-bar" \/><\/div>;/);
  assert.match(css, /\.plate-bar \{[^}]*min-height: 72px;/, 'nor does the page jump when the plate arrives');
});

test('the Developers page lists every printer read that SECURITY.md lists', async () => {
  const { PRINTER_READS } = await import('../src/data/printerReads.ts');
  const table = source('../SECURITY.md').split('| Path | Port | When |')[1].split('\n\n')[0];
  const documented = table
    .split('\n')
    .filter((line) => line.startsWith('| `'))
    .flatMap((line) => [...line.split('|')[1].matchAll(/`([^`]+)`/g)].map((m) => m[1]));
  assert.ok(documented.length >= 6, documented.join());
  assert.deepEqual([...new Set(PRINTER_READS.flatMap((r) => r.paths))].sort(), [...documented].sort());
  assert.match(source('src/pages/DevelopersPage.tsx'), /PRINTER_READS\.map/);
});

test('on a phone each limit is named beside its number and nothing scrolls sideways', () => {
  const css = source('src/pages/developers.css');
  const phone = css.slice(css.indexOf('@media (max-width: 599px)'));
  assert.match(phone, /\.hub \.limits-table \{\s*display: block;\s*min-width: 0;/);
  const headings = [...source('src/components/EngineRules.tsx').matchAll(/<th scope="col">([^<]+)<\/th>/g)].map((m) => m[1]);
  headings.slice(1).forEach((heading, i) => {
    assert.ok(phone.includes(`td:nth-child(${i + 2})::before {\n    content: '${heading}';`), heading);
  });
});

const report = (extra) => ({
  verdict: 'PASS',
  violations: [],
  advisories: [],
  layer1BoundsMm: null,
  headPolymers: ['PLA', 'PLA', 'PLA', 'TPU'],
  headFlowCapsMm3S: [15, 15, 15, 4.2],
  heads: [0, 0, 0, 12.82].map((peakFlowMm3S) => ({ peakFlowMm3S })),
  featureExtrusion: { heads: [] },
  violationCountsByCode: {},
  ...extra,
});

test('Watch says what is wrong with your own file, in the words Studio uses', async () => {
  const { fileProblem } = await vite.ssrLoadModule('/src/components/watch/fileProblem.ts');
  assert.equal(fileProblem(report()), null, 'a clean file has nothing to say');
  const spike = fileProblem(report({
    verdict: 'FAIL',
    violations: [{ line: 6749, code: 'VOLUMETRIC_OVERFLOW', detail: 'Head 4 flow is over its cap' }],
  }));
  assert.match(spike, /^Head\s4 is over its flow limit\. Flexible TPU is pushed/);
  assert.match(
    fileProblem(report({ verdict: 'INVALID', violationCountsByCode: { ZERO_DEPOSITION: 1 } })),
    /There is no printing in it/,
  );
  assert.equal(
    fileProblem(report({ verdict: 'FAIL', violations: [{ line: 1, code: 'A_CODE_WITH_NO_WORDS', detail: '' }] })),
    'Open it in Studio to see what is wrong.',
    'an unnamed finding is not called an unsafe move',
  );
  assert.match(
    fileProblem(report({
      verdict: 'INCOMPLETE',
      advisories: [{ code: 'MISSING_MATERIAL', detail: 'Head 1 has no material header.' }],
    })),
    /^The filament on Head 1 is not clear from the file\./,
  );
  const page = source('src/pages/Tools.tsx');
  assert.match(page, /const made = example && !!result && !problem && !model && !fault;/);
  assert.match(page, /: fault\s*\? fault/);
  assert.match(page, /const hush = example && !!own && !!fileProblem\(own\.report\);/);
  // The demo's own remarks never stand beside the print, with or without a file of yours.
  assert.match(page, /!example && status\.event && <p>\{status\.event\}<\/p>/);
  assert.equal(page.match(/<p>\{status\.event\}<\/p>/g).length, 1);
  assert.match(page, /hush\s*\? readings\.map\([^\n]*event: undefined/);
});

test('a good example result wears the check mark, not the warning triangle', () => {
  const page = source('src/pages/Tools.tsx');
  // The look comes from the report and the heads alone, so being a demo cannot turn it into a warning.
  assert.doesNotMatch(page, /result\?\.go && !made/);
  assert.match(page, /\? answerState\(report, result, checked\?\.plates\)/);
  assert.doesNotMatch(source('src/components/watch/answerState.ts'), /example|demo/i);
});

test('with no current reading no head is listed as loaded', async () => {
  const bays = [1, 2, 3, 4].map((head) => ({
    head, feed: head === 2 ? 'preloaded' : 'loaded', channelState: 'load_finish', material: 'PLA',
    materialSource: 'rfid', colorHex: null, nozzleMm: 0.6, nozzleSource: 'printer-config',
    filamentDetected: true, filamentDetectedSource: 'head_sensor',
  }));
  const confirm = () => {};
  const live = await markup('/src/components/watch/BayRack.tsx', 'BayRack', { bays, confirm });
  assert.match(live, /Loaded to the nozzle/);
  const stale = await markup('/src/components/watch/BayRack.tsx', 'BayRack', { bays, confirm, stale: true });
  assert.doesNotMatch(stale, /Loaded to the nozzle|Only preloaded|PLA|nozzle<|Filament not named/);
  assert.match(stale, /no current reading/);
  assert.equal(stale.match(/Not known right now/g).length, 4);
  assert.match(source('src/pages/Tools.tsx'), /stale=\{offline && !example\}/);
});

test('Undersides speaks of image texture, never of a rougher surface, and quotes the published figures', async () => {
  const { peelVerdict } = await vite.ssrLoadModule('/src/components/watch/ProofCard.tsx');
  const words = peelVerdict({ a: { relief: 5.79 }, b: { relief: 3.22 } });
  assert.equal(words, 'A shows 1.8 times the image texture of B');
  const { PUBLISHED_PEEL } = await import('../src/data/peelProof.ts');
  const photo = facts.physicalPrintStatus.liveShowdownPrint.peelLabRealPhoto;
  assert.deepEqual(PUBLISHED_PEEL.reliefPct, { a: photo.stockReliefPct, b: photo.drawplateReliefPct });
  assert.deepEqual(PUBLISHED_PEEL.edgesPct, { a: photo.stockEdgesPct, b: photo.drawplateEdgesPct });
  assert.doesNotMatch(source('src/components/watch/PeelLab.tsx'), /calls one\s+rougher|how rough a surface/);
});

test('on a phone the chart scale stays inside its card', () => {
  const css = source('src/components/hybrid/hybrid.css');
  const narrow = css.slice(css.indexOf('@container (max-width: 359px)'));
  assert.match(narrow.slice(0, 400), /\.echart-svg \{[^}]*margin-left: 24px;/);
});

test('the bed-mesh picture is not cut where its notch is written', () => {
  const rule = source('src/components/hybrid/hybrid.css').match(/\.hcompare-img-mesh \{[^}]*\}/)[0];
  assert.doesNotMatch(rule, /clip-path/);
});

test('Known limits calls the easy-peel print reported, as spec/facts.json does', () => {
  assert.equal(facts.physicalPrintStatus.liveShowdownPrint.evidenceClass, 'reported-only-separate-print');
  const limits = source('src/pages/DevelopersPage.tsx').split('const LIMITS = [')[1].split('\n];')[0];
  assert.match(limits, /PLA with PETG easy-peel is reported from one live 0\.6 mm U1 print, with a photo\./);
  assert.doesNotMatch(limits, /verified/i);
});

test('the grip line label stays clear of both low spots at every type size', async () => {
  const { chart, resVal, resSub } = tab('first-layer-grip');
  const svg = await markup('/src/components/hybrid/EmpiricalChart.tsx', 'EmpiricalChart', { chart, resVal, resSub });
  const spots = [...svg.matchAll(/class="echart-dot-alert" x="([\d.]+)"/g)].map((m) => Number(m[1]));
  assert.equal(spots.length, 2);
  const [, x, words] = svg.match(/class="echart-thresh-label" x="([\d.]+)"[^>]*text-anchor="middle">([^<]+)</);
  const css = source('src/components/hybrid/hybrid.css');
  const sizes = [...css.matchAll(/\.echart-thresh-label \{[^}]*font-size: ([\d.]+)px/g)].map((m) => Number(m[1]));
  assert.ok(sizes.length >= 4, 'the type grows as the drawing narrows');
  for (const size of sizes) {
    // Measured in the built page, this type runs 0.48 to 0.54 em a letter.
    const half = (words.length * 0.55 * size) / 2;
    assert.ok(Math.min(...spots) + 6 < Number(x) - half, `runs into the notch at ${size}px`);
    assert.ok(Math.max(...spots) > Number(x) + half, `runs into the front-right dip at ${size}px`);
  }
});

test('Developers gives the archived slice no green PASS and keeps the live print separate from it', () => {
  const card = source('src/components/FlightConsole.tsx').split('Checked on real Snapmaker Orca slices')[1].split('</section>')[0];
  assert.doesNotMatch(card, /className="safe"|verified/i);
  assert.match(card, /\{slice\.verdict\}, older check rules \(ruleset \{ORCA_PEEL_PROOF\.receiptRuleset\}\)/);
  assert.match(card, /Reported from a separate live 0\.6 mm U1 print, whose sliced file is not in the\s+project:/);
});

test('the sealed exam line and its section say what spec/facts.json records, limits included', async () => {
  const { ACCURACY } = await import('../src/data/accuracy.ts');
  const exam = facts.accuracy;
  for (const [key, value] of Object.entries(ACCURACY)) assert.equal(value, exam[key], key);

  const nav = { go: () => {}, theme: 'light', setTheme: () => {} };
  const plain = (html) => html.replaceAll('<!-- -->', '');
  const landing = plain(await markup('/src/pages/LandingPage.tsx', 'default', { nav }));
  assert.match(landing, new RegExp(`${exam.right} of ${exam.counted} test files right\\. Another ${exam.unsure} had no clear\\s+answer, so we left\\s+them out\\. The ${exam.missed} it got wrong were good files that it failed\\.</p>`));
  assert.match(landing.split('id="measured"')[1], /<a [^>]*href="\/developers#accuracy"[^>]*>How it was measured<\/a>/);
  assert.equal(landing.match(/test files right/g).length, 1, 'said once, and quietly');

  globalThis.location ??= { hostname: 'drawplate.test', hash: '', search: '', pathname: '/' };
  const section = plain(await markup('/src/pages/DevelopersPage.tsx', 'Measured'));
  assert.match(section, /<section[^>]* id="accuracy"/);
  for (const words of [
    `${exam.right} of ${exam.counted} counted test files right`,
    `All ${exam.mustFail} with a planted defect failed`,
    `${exam.mustPassRight} of ${exam.mustPass} healthy slices passed`,
    ...(exam.missedSideBySideFlow > 0
      ? [
          `The ${exam.missed} wrong answers are false alarms on plates that mix two materials: ${exam.missedStacked} with one material stacked on another`,
          `${exam.missedStackedOverFlowLimit} of those also ${exam.missedStackedOverFlowLimit === 1 ? 'goes' : 'go'} over a flow limit`,
          `and ${exam.missedSideBySideFlow} with PLA beside TPU, where stock prime-tower ramming goes over`,
        ]
      : [
          `The ${exam.missed} wrong answers are false alarms on plates with one material stacked on another`,
          `${exam.missedOverFlowLimit} of them also ${exam.missedOverFlowLimit === 1 ? 'goes' : 'go'} over a flow limit`,
        ]),
    `The other ${exam.unsure} files were ruled unclear beforehand and left out`,
    `Drawplate failed ${exam.unsureFailed} of those`,
    'A pass does not promise a good print',
    'nobody else has repeated this',
    'The test files are not in the project',
  ]) assert.ok(section.includes(words), words);
  const { REPO_PUBLIC } = await import('../src/lib/basics.ts');
  assert.match(section, REPO_PUBLIC ? /href="[^"]*\/blob\/main\/docs\/accuracy\.md"/ : /<code>docs\/accuracy\.md<\/code>/);
  assert.doesNotMatch(section, /style=|100%/);
  assert.doesNotMatch(section + landing, /accurate/);

  // The logged prints, the speed test and the failures of our own are the recorded ones too.
  const { PRINT_2, PRINT_RUNS, SPEED, SWAPS, TOWER } = await import('../src/data/measured.ts');
  const records = facts.physicalPrintStatus;
  const same = (shown, record, what) => {
    for (const [key, value] of Object.entries(shown)) assert.equal(value, record[key], `${what} ${key}`);
  };
  for (const { record, name, part, ...numbers } of PRINT_RUNS) same(numbers, records[record], name);
  same(PRINT_2, records.print2FitAtlas, 'Print #2');
  same(SPEED, facts.performance, 'speed');
  same(SWAPS, records.miniU1SwapCatch, 'swaps');
  same(TOWER, facts.towerSurgeon.ownFirstSlice, 'tower');
  // Every limit the front page names stands in one place, and none of them may be dropped.
  const strip = landing.split('id="measured"')[1].split('</section>')[0];
  for (const words of [exam.pct, `${exam.files} files with ${exam.slicerVersion}`, `all ${exam.mustFail} planted faults, of ${exam.defectKinds} kinds`,
    `The ${exam.missed} it got wrong were good files`, 'Nobody else has repeated it', 'The second stays incomplete', 'a log cannot see if layers line up',
    'we cannot say which one helped', 'Whether the printer probes every corner of it is not measured', 'on our Mac', 'Nothing is sent to control your U1',
    'What Drawplate cannot check, it never calls a pass', 'no log of it was kept',
    'wrote this file to trip the flow check. It is not a slicer export', 'look at the prime tower in Orca’s preview',
    `The plate in the photo had ${SWAPS.strayOrangePlateSwaps} of the extra swaps`, 'Drawplate adds a note about such a head, and the file can still pass',
    'not roughness or the force to pull supports off', 'lines 90 degrees apart'])
    assert.ok(strip.includes(words), words);
  // The swap count belongs to a whole project and the photo to one of its plates. The page keeps them apart.
  assert.match(landing, /204 head swaps where 16 would do<\/h2><p>That was one whole project\. On one plate, the orange head had almost nothing to print/);
  // A missing download has to stop the command, and Mac, Windows, and Linux each get a safe one-line command.
  const { PAIR_ON_A_MAC, PAIR_ON_WINDOWS, PAIR_ON_LINUX, PAIR_COMMANDS } = await import('../src/lib/basics.ts');
  assert.match(PAIR_ON_A_MAC, /curl -fLo drawplate\.tgz \S+drawplate-macos-arm64\.tar\.gz && tar -xzf drawplate\.tgz && rm -f drawplate\.tgz && \.\/drawplate pair-orca/);
  assert.match(PAIR_ON_WINDOWS, /curl\.exe -fLo drawplate\.zip \S+drawplate-windows-x86_64\.zip; if \(\$LASTEXITCODE -eq 0\) \{[\s\S]*pair-orca \}/);
  assert.match(PAIR_ON_LINUX, /curl -fLo drawplate\.tgz \S+drawplate-linux-x86_64\.tar\.gz && tar -xzf drawplate\.tgz && rm -f drawplate\.tgz && \.\/drawplate pair-orca/);
  assert.deepEqual(PAIR_COMMANDS.map((c) => c.label), ['Mac', 'Windows', 'Linux']);
  assert.match(landing, /Apple chips only\./);
  assert.match(strip, /Nobody has printed a copy that Drawplate moved/);
  const runs = plain(await markup('/src/pages/DevelopersPage.tsx', 'PrintRuns'));
  for (const words of ['INCOMPLETE', 'no measurement of how layers line up', 'have not been inspected', 'on our own Mac'])
    assert.ok(runs.includes(words), words);
  assert.doesNotMatch(landing + runs, /style=/);
});

test('display proof media uses WebP while keeping peel-real-ab-underside.jpg intact, and App gates View Transitions on reduced motion', async () => {
  const landing = await markup('/src/pages/LandingPage.tsx', 'default', {
    nav: { slate: false, toggle() {}, go() {} },
  });
  assert.match(landing, /src="\/media\/fail-phantom-orange\.webp"/);
  assert.match(landing, /src="\/media\/peel-real-ab-underside\.jpg"/);
  const appSource = fs.readFileSync(new URL('../src/App.tsx', import.meta.url), 'utf8');
  assert.match(appSource, /startViewTransition/);
  assert.match(appSource, /prefers-reduced-motion: no-preference/);
  const hwLive = await markup('/src/components/watch/HardwareTelemetryStack.tsx', 'HardwareTelemetryStack', {
    example: false,
    health: {
      ok: true,
      mode: 'LIVE',
      stale: false,
      bays: [],
      moonrakerLatency: { samples: 12, lastMs: 21, p50Ms: 18, p95Ms: 37 },
    },
  });
  assert.match(hwLive, /18 ms typical, 37 ms slow \(p95\)/);
  const hwDemo = await markup('/src/components/watch/HardwareTelemetryStack.tsx', 'HardwareTelemetryStack', {
    example: true,
    health: {
      ok: true,
      mode: 'RECORDED_DEMO',
      label: 'Real U1 hardware capture (demo mode)',
      bays: [],
      moonrakerLatency: null,
    },
  });
  assert.doesNotMatch(hwDemo, /Printer reply time/);
});
