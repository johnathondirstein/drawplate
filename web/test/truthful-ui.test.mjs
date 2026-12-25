import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { ignoredNote, readDropNote, setDropNote, watchDropNote } from '../src/lib/dropNotice.ts';
import { verdictBadge } from '../src/lib/drawplate.ts';
import { errorBase, errorWords } from '../src/lib/healthWords.ts';
import { createOpenedFiles, openedLine } from '../src/lib/openedFiles.ts';
import { evaluatePreflight } from '../src/lib/preflight.ts';
import { verifyPrintReceipt } from '../src/lib/printReceipt.ts';
import {
  classifyHealth,
  firstReadingWindow,
  lastReadWords,
  runOf,
  sameRun,
  setupAtOpen,
  TROUBLE_WORDS,
  troubleOf,
} from '../src/lib/printerLink.ts';
import { detailsNote, reportFile } from '../src/lib/reportFile.ts';
import { outcomeNote, sentinelBarState } from '../src/lib/sentinelState.ts';
import {
  contentId,
  detectedSetupDiff,
  fileSetups,
  setupForFile,
  exportName,
  follow,
  KEY,
  parseStored,
  readBays,
  saveSetup,
} from '../src/lib/setupStore.ts';
import { hasFlowFinding, headOverFlow, layerFlow } from '../src/lib/severity.ts';
import {
  heldSlice,
  namesNozzle,
  overrideNote,
  placementOverflow,
  recordSlice,
  slicePassed,
  sliceHold,
} from '../src/lib/verdictScope.ts';

const WEB = fileURLToPath(new URL('..', import.meta.url));
const source = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');

/* A small report in the engine's shape */

const head = (used, peakFlowMm3S = 0) => ({ used, peakFlowMm3S });
const report = (extra = {}) => ({
  verdict: 'PASS',
  headPolymers: ['PLA', 'PETG', 'PLA', 'TPU'],
  materialSources: ['detected', 'detected', 'detected', 'detected'],
  headNozzleMm: [0.4, 0.4, 0.4, 0.4],
  headFlowCapsMm3S: [12, 12, 12, 3.2],
  heads: [head(true), head(false), head(false), head(false)],
  violations: [],
  violationCountsByCode: {},
  totalViolationCount: 0,
  advisories: [],
  ...extra,
});

/* P0-05: severity comes from the findings */

test('P0-05: a head is over its flow limit only when the findings say so', () => {
  // Rounding put the peak a hair past the cap, and the engine still passed it.
  const clean = report({ heads: [head(true, 12.0004), head(false), head(false), head(false)] });
  assert.equal(hasFlowFinding(clean), false);
  assert.equal(headOverFlow(clean, [], 1), false);

  const marker = { head: 1, code: 'VOLUMETRIC_OVERFLOW' };
  const failed = report({ violationCountsByCode: { VOLUMETRIC_OVERFLOW: 1 } });
  assert.equal(headOverFlow(failed, [marker], 1), true);
  assert.equal(headOverFlow(failed, [marker], 2), false);

  // Past the listed markers, a head over its cap still counts.
  const many = report({
    violationCountsByCode: { VOLUMETRIC_OVERFLOW: 9 },
    heads: [head(true, 20), head(true, 30), head(false), head(false)],
  });
  assert.equal(headOverFlow(many, [marker], 2), true);
});

test('P0-05: the layer strip marks a layer only when the report has a flow finding', () => {
  // One segment on one layer at 1.2 times its limit: x, y, z, x, y, ratio, kind.
  const data = (counts) => ({
    segments: Float32Array.from([0, 0, 0, 1, 1, 1.2, 0]),
    meta: { layerZMm: [0.2], layerSegmentOffsets: [0, 1], report: report({ violationCountsByCode: counts }) },
  });
  assert.equal(layerFlow(data({}))[0].over, false);
  assert.equal(layerFlow(data({ VOLUMETRIC_OVERFLOW: 1 }))[0].over, true);
});

test('P0-05: modeled flow is never called a jam', () => {
  for (const file of ['src/components/studio/HeadRail.tsx', 'src/components/studio/LayerStrip.tsx'])
    assert.doesNotMatch(source(file), /\bjam\b/i, file);
});

/* P0-05: placement and overrides are disclosed */

test('P0-05: a first layer outside the heated middle is never ready to print', () => {
  const inside = report({ layer1BoundsMm: [22, 24, 248, 248] });
  assert.equal(placementOverflow(inside), null);
  assert.deepEqual(verdictBadge(inside), { label: 'File check passed', tone: 'pass' });
  assert.deepEqual(verdictBadge({ ...inside, advisories: [{ code: 'PRIME_TOWER_MIXED_MATERIAL_RISK' }] }),
    { label: 'Review before printing', tone: 'warn' });

  const outside = report({ layer1BoundsMm: [40, 20.5, 251, 100] });
  assert.equal(placementOverflow(outside), '3.5 mm past the front and 3 mm past the right');
  assert.deepEqual(verdictBadge(outside), { label: 'Outside the heated area', tone: 'warn' });

  const advised = report({ advisories: [{ code: 'COLD_CORE_INTRUSION' }] });
  assert.equal(verdictBadge(advised).tone, 'warn');
});

test('P0-05: a filament or nozzle chosen by hand is named next to what the file says', () => {
  const file = report();
  const chosen = report({
    headPolymers: ['TPU', 'PETG', 'PLA', 'TPU'],
    materialSources: ['user-confirmed', 'user-confirmed', 'user-confirmed', 'user-confirmed'],
    headNozzleMm: [0.6, 0.6, 0.6, 0.6],
  });
  assert.equal(
    overrideNote(chosen, { report: file, nozzle: true }),
    'Checked with your choice. Head 1 checked as TPU, file declares PLA. Head 1 checked as 0.6 mm nozzle, file declares 0.4 mm.',
  );
  // A size the engine assumed is not something the file declared.
  assert.doesNotMatch(overrideNote(chosen, { report: file, nozzle: false }), /nozzle/);
  assert.equal(overrideNote(file, { report: file, nozzle: true }), null);

  // Newer engines say it themselves.
  const told = report({ fileDeclaredPolymers: ['PETG', null, null, null] });
  assert.equal(overrideNote(told), 'Checked with your choice. Head 1 checked as PLA, file declares PETG.');

  const bytes = (text) => new TextEncoder().encode(text);
  assert.equal(namesNozzle(bytes('; nozzle_diameter = 0.6\nG28\n')), true);
  assert.equal(namesNozzle(bytes('G28\n')), false);
});

test('P0-05: a slice check that did not pass holds until a newer one passes', () => {
  const done = (result) => ({ phase: 'done', result });
  const pass = { verdict: 'PASS', bedMeshCheck: { ok: null } };
  assert.equal(slicePassed(pass), true);
  assert.equal(slicePassed({ verdict: 'PASS', bedMeshCheck: { ok: false } }), false);
  assert.equal(sliceHold(done(pass)), null);
  assert.equal(
    sliceHold(done({ verdict: 'FAIL', placementBlockers: [{ message: 'Tower past the front.' }] })),
    'Tower past the front.',
  );
  assert.equal(
    sliceHold(done({ verdict: 'INCOMPLETE', effectiveSettingsAudit: { blocking: ['layerHeight'] } })),
    'Check layer height in Snapmaker Orca. The exported file has different or missing settings.',
  );

  recordSlice('a', sliceHold({ phase: 'error', message: 'Timed out.' }));
  assert.equal(heldSlice('a'), 'The check stopped. Timed out.');
  assert.equal(heldSlice('b'), null, 'other settings are not held');
  recordSlice('a', null);
  assert.equal(heldSlice('a'), null);
});

/* P0-07: a report belongs to one exact file */

test('P0-07: the original and the fixed copy each save their own receipt', () => {
  const original = reportFile({
    role: 'original',
    file: 'cube.gcode.3mf',
    receipt: { receiptId: 'one', claim: { verdict: 'FAIL' } },
    report: { verdict: 'FAIL' },
  });
  const fixed = reportFile({
    role: 'fixed',
    file: 'cube-fixed.gcode.3mf',
    receipt: { receiptId: 'two', claim: { verdict: 'PASS' } },
    report: { verdict: 'PASS' },
  });
  assert.equal(original.name, 'cube.original.receipt.json');
  assert.equal(fixed.name, 'cube-fixed.receipt.json');
  assert.deepEqual(
    [original, fixed].map(({ text }) => {
      const saved = JSON.parse(text);
      return [saved.artifact.file, saved.receiptId, saved.claim.verdict, saved.report.verdict];
    }),
    [
      ['cube.gcode.3mf', 'one', 'FAIL', 'FAIL'],
      ['cube-fixed.gcode.3mf', 'two', 'PASS', 'PASS'],
    ],
  );
});

test('P0-07: a checked file is never told to use Print Plate', async (t) => {
  const workbench = source('src/pages/WorkbenchPage.tsx');
  // The headline has already said that it passed. The body starts with what that leaves alone.
  assert.match(workbench, /: 'Your Orca project is unchanged\.'\)/);
  assert.doesNotMatch(workbench, /File check passed for/);
  // A check of the file is all it is. Nothing here may promise the print itself.
  assert.doesNotMatch(workbench, /will (?:print|succeed|work)\b|guarantee/i);
  assert.doesNotMatch(workbench, /click Print Plate as usual/);

  const { createServer } = await import('vite');
  const server = await createServer({
    root: WEB,
    appType: 'custom',
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  t.after(() => server.close());
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { NextInOrca } = await server.ssrLoadModule('/src/components/studio/WhatDrawplateDid.tsx');
  const next = (extra) =>
    renderToStaticMarkup(
      createElement(NextInOrca, {
        check: { original: { meta: { report: report(extra), markers: [] } }, error: false },
      }),
    );
  assert.match(next(), /Print this exact file/);
  assert.doesNotMatch(next(), /Print Plate/);
  assert.equal(next({ layer1BoundsMm: [5, 30, 100, 100] }), '', 'no print steps off the plate');

  /* S-10: one plate with no workable bed temperature is shown, not hidden */
  const { SplitResult } = await server.ssrLoadModule('/src/components/studio/ModelSetupBento.tsx');
  const split = (plate) =>
    renderToStaticMarkup(
      createElement(SplitResult, {
        stem: 'part',
        split: { report: { needsSplit: true, plates: [plate] }, plates: [new Uint8Array()] },
      }),
    );
  const stuck = split({
    compatible: false,
    unresolved: true,
    bedWindowC: [70, 65],
    polymersUsed: ['PETG', 'TPU'],
  });
  assert.match(stuck, /cannot share a bed temperature/);
  assert.match(stuck, /PETG and TPU/);
  assert.equal(
    split({ compatible: true, unresolved: false, bedWindowC: [55, 65], polymersUsed: ['PLA'] }),
    '',
  );
});

test('P0-07: a list that cannot show every finding says how many there are', () => {
  assert.equal(detailsNote(report({ totalViolationCount: 3 }), 3), null);
  const violations = Array.from({ length: 8 }, () => ({}));
  assert.equal(
    detailsNote(report({ totalViolationCount: 1200, violations }), 20),
    'Showing 20 of 1,200 findings. The saved report counts all of them and details 8 (at most 8 of each kind, 48 in all).',
  );
});

/* S-14: what was dropped and left out, and which file is which */

test('S-14: a drop of several files says what was ignored', () => {
  assert.equal(ignoredNote(['a.3mf']), null);
  const note = ignoredNote(['a.3mf', 'b.3mf', 'c.3mf']);
  assert.match(note, /Only a\.3mf was opened\. 2 other files were ignored: b\.3mf, c\.3mf\./);
  let heard = 0;
  const stop = watchDropNote(() => heard++);
  setDropNote(note);
  assert.deepEqual([readDropNote(), heard], [note, 1]);
  stop();
  setDropNote(null);
});

test('S-14: two files with one name are told apart by time, verdict and receipt', () => {
  const files = createOpenedFiles('s');
  const first = new File(['1'], 'part.gcode');
  const second = new File(['2'], 'part.gcode');
  files.remember(first);
  files.remember(second);
  files.note(second, { label: 'Will fail', receiptId: 'dp1:abcdef0123456789' });
  const [a, b] = files.list().map(openedLine);
  assert.match(a, /^Opened .*\d.*, not checked$/);
  assert.match(b, /Will fail, receipt abcdef01$/);
});

/* P0-03: three ways to be down, and no example by accident */

test('P0-03: a failed first request never turns into the example', () => {
  assert.equal(classifyHealth(null), 'unreachable');
  assert.equal(classifyHealth({ status: 503 }), 'unreachable');
  assert.equal(classifyHealth({ status: 404 }), 'absent', 'a static copy has no server');
  assert.equal(classifyHealth({ status: 200, body: null }), 'absent');
  assert.equal(
    classifyHealth({ status: 200, body: { service: 'drawplate-cockpit', readOnly: true } }),
    'cockpit',
  );
  const page = source('src/pages/Tools.tsx');
  assert.match(page, /const health = classifyHealth\(response\);/);
  assert.match(page, /if \(chosen\) \{\s*update\('example'\);/, 'a chosen example polls nothing');
});

test('P0-03: the computer, the printer and your own disconnect are told apart', () => {
  assert.equal(troubleOf({ mode: 'LIVE' }, true), null);
  assert.equal(troubleOf({ mode: 'LIVE' }, false), 'host_unreachable');
  assert.equal(troubleOf({ mode: 'DISCONNECTED' }, true), 'printer_unreachable');
  assert.equal(troubleOf({ mode: 'LIVE', stale: true }, true), 'printer_unreachable');
  assert.equal(
    troubleOf({ mode: 'DISCONNECTED', disconnectedByUser: true }, true),
    'user_disconnected',
  );
  assert.equal(troubleOf({ mode: 'LIVE' }, true), null, 'recovered');
  assert.match(TROUBLE_WORDS.printer_unreachable, /tries again/);
  assert.doesNotMatch(TROUBLE_WORDS.user_disconnected, /tries again/);
  assert.equal(lastReadWords(null), 'No reading from your U1 yet.');
  assert.match(lastReadWords(Date.now()), /^Last reading at /);
});

test('P0-03: nothing live, and no printer advice, appears beside the example', () => {
  const page = source('src/pages/Tools.tsx');
  assert.match(page, /\{!peel && !example && <SentinelBar \/>\}/);
  assert.match(page, /<SiteHeader nav=\{nav\} page="watch" example=\{example && !peel\} \/>/);
  assert.match(source('src/components/Navigation.tsx'), /if \(example \|\| link\.badgeState === 'none'\)/);
  const demo = source('../cockpit/demo/recorded-four-head.json');
  assert.doesNotMatch(demo, /safe to|can be removed|ready to print|lift off/i);
});

/* S-19: one name, two prints */

test('S-19: two prints with one name do not share a history', () => {
  const run = (extra) =>
    runOf({ jobName: 'a.gcode', state: 'printing', progressPct: 40, job: { sizeBytes: 10, printS: 100 }, ...extra });
  assert.equal(sameRun(run(), run({ progressPct: 41, job: { sizeBytes: 10, printS: 102 } })), true);
  assert.equal(sameRun(run(), run({ state: 'paused' })), true);
  assert.equal(sameRun(run(), run({ job: { sizeBytes: 11, printS: 102 } })), false);
  assert.equal(sameRun(run(), run({ job: { sizeBytes: 10, printS: 99 } })), false);
  assert.equal(sameRun(run(), run({ progressPct: 2 })), false);
  assert.equal(sameRun(run({ state: 'complete' }), run()), false);
});

/* P1-09 and P1-10: the banner says how the run ended */

test('P1-10: a run that was not followed to its end is never shown as sealed or passed', () => {
  const facts = (extra) => ({ state: 'pass', bedMeshOk: true, sealedReceipt: null, ...extra });
  const sealed = { passed: true, verdict: 'VERIFIED' };
  assert.equal(sentinelBarState(facts({ sealedReceipt: sealed, finalOutcome: 'VERIFIED' })), 'sealed');
  assert.equal(sentinelBarState(facts({ finalOutcome: 'FAILED', sealedReceipt: sealed })), 'stop');
  assert.equal(sentinelBarState(facts({ finalOutcome: 'INCOMPLETE', sealedReceipt: sealed })), 'partial');
  assert.equal(sentinelBarState(facts({ finalOutcome: 'CANCELLED' })), 'partial');
  assert.equal(sentinelBarState(facts({ connectionGap: true })), 'partial');
  assert.equal(sentinelBarState(facts({ state: 'idle', connectionGap: true })), null);
  assert.match(
    outcomeNote(facts({ coverageTruncated: true, omittedRows: 1200 })),
    /1,200 readings were left out/,
  );
});

test('P1-09: "Try again" asks the server to read the job again', () => {
  const link = source('src/lib/useU1Link.ts');
  assert.match(link, /fetch\('\/v1\/sentinel\/retry', \{\s*method: 'POST'/);
  const bar = source('src/components/link/SentinelBar.tsx');
  assert.match(bar, /onClick=\{\(\) => void retry\(\)\}/);
  assert.match(bar, /aria-busy=\{retrying\}/);
});

/* S-12: missing is not zero */

test('S-12: a counter nobody sent is unavailable, not clean', () => {
  const none = [null, null, null, null];
  assert.equal(errorWords(true, none, none), 'Error count unavailable.');
  assert.equal(
    errorWords(true, [0, null, 0, 0], [0, null, 0, 0]),
    'Error count unavailable on Head 2.',
  );
  assert.equal(errorWords(true, [2, 0, 0, 0], [0, 0, 0, 0]), '2 new errors since this page opened.');
  assert.equal(errorWords(true, [0, 0, 0, 0], [0, 0, 0, 0]), 'No new errors since this page opened.');
  assert.deepEqual(errorBase([null, 3, null, null], [1, 9, null, 2]), [1, 3, null, 2]);
});

/* S-11, S-20 */

test('S-11: each kind of receipt is recognised and pointed the right way', async () => {
  const problem = async (schema) => (await verifyPrintReceipt({ schema })).problem;
  assert.match(await problem('drawplate.receipt/v1'), /drawplate receipt verify/);
  assert.match(await problem('drawplate.run-audit/v1'), /drawplate audit-run/);
  assert.equal(await problem('something else'), 'This is not a Drawplate print receipt.');
  assert.match(
    source('src/components/watch/ProofCard.tsx'),
    /run audit does not accept a picture from the U1 camera/,
  );
});

test('S-20: the command to copy never carries a PIN, isolates shell env, and pins versioned upgrade markers', async () => {
  const page = source('src/pages/Tools.tsx');
  const basicsSrc = source('src/lib/basics.ts');
  assert.doesNotMatch(page + basicsSrc, /my8charpin|--pin \$\{|Build Drawplate once|export DRAWPLATE_PIN/);
  const { COCKPIT_MARKER, COCKPIT_MARKER_WIN, COCKPIT_RELEASE, isPrinterAddress, watchCommand } =
    await import('../src/lib/basics.ts');
  assert.match(COCKPIT_RELEASE, /^v\d+\.\d+\.\d+$/);
  for (const os of ['mac', 'linux']) {
    const localCmd = watchCommand(os, '192.168.1.50', false);
    assert.ok(localCmd.includes(`[ -f ${COCKPIT_MARKER} ]`), localCmd);
    assert.ok(
      localCmd.includes(
        `curl -fLo .cockpit.tgz https://github.com/johnathondirstein/drawplate/releases/download/${COCKPIT_RELEASE}/drawplate-cockpit.tar.gz && tar -xzf .cockpit.tgz && rm -f .cockpit.tgz`,
      ),
      localCmd,
    );
    assert.doesNotMatch(localCmd, /\|\s*tar\b/, 'must not pipe curl into bsdtar without pipefail');
    const sharedCmd = watchCommand(os, '192.168.1.50', true);
    assert.match(sharedCmd, /&& \[ -f web\/dist\/\.cockpit-v\d+\.\d+\.\d+ \] && \(printf .*read -rs DRAWPLATE_PIN; echo; DRAWPLATE_PIN="\$DRAWPLATE_PIN" exec node /);
    assert.doesNotMatch(sharedCmd, /--pin\b/);
    // Invalid or placeholder printer strings are quoted so < and > never act as shell redirects.
    assert.match(watchCommand(os, '<printer-address>', false), /--printer '<printer-address>'$/);
  }
  const winLocal = watchCommand('windows', '192.168.1.50', false);
  assert.ok(winLocal.includes(`Set-Location -ErrorAction Stop "$HOME\\drawplate"`), winLocal);
  assert.ok(winLocal.includes(`Test-Path "${COCKPIT_MARKER_WIN}"`), winLocal);
  assert.ok(winLocal.includes(`/releases/download/${COCKPIT_RELEASE}/drawplate-cockpit.zip`), winLocal);
  assert.match(watchCommand('windows', '192.168.1.50', true), /Read-Host -AsSecureString[\s\S]*finally \{ Remove-Item Env:DRAWPLATE_PIN/);
  assert.doesNotMatch(watchCommand('windows', '192.168.1.50', true), /--pin\b/);
  assert.equal(isPrinterAddress('192.168.1.50'), true);
  assert.equal(isPrinterAddress('printer.local'), true);
  assert.equal(isPrinterAddress('drawplate-test.local'), true);
  assert.equal(isPrinterAddress('192.168.01.50'), false);
  assert.equal(isPrinterAddress('0.0.0.0'), false);
  assert.equal(isPrinterAddress('192.168.1.256'), false);
  assert.equal(isPrinterAddress('--port' + '.local'), false);
  assert.equal(isPrinterAddress('printer-' + '.local'), false);
});

test('S-20b: detectPairSystem preselects Windows, desktop Linux, and macOS accurately', async () => {
  const { detectPairSystem } = await import('../src/lib/basics.ts');
  assert.equal(detectPairSystem('Mozilla/5.0 (Windows NT 10.0; Win64; x64)'), 'windows');
  assert.equal(detectPairSystem('Mozilla/5.0 (X11; Ubuntu; Linux x86_64)'), 'linux');
  assert.equal(detectPairSystem('Mozilla/5.0 (Linux; Android 14; Pixel 8)'), 'mac');
  assert.equal(detectPairSystem('Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)'), 'mac');
  assert.equal(detectPairSystem(''), 'mac');
});

test('S-20c: Connect marks invalid inputs for screen readers and shows <printer-address> instead of a live IP', () => {
  const page = source('src/pages/Tools.tsx');
  assert.match(page, /aria-invalid=\{hasInvalidInput \|\| undefined\}/);
  assert.match(page, /role=\{hasInvalidInput \? 'alert' : undefined\}/);
  assert.match(page, /Remove extra leading zeros/);
  assert.match(page, /hasInvalidInput \? '<printer-address>' : EXAMPLE_IP/);
  assert.match(page, /path="#3-lan-cockpit-optional"/);
});

/* P0-06: the browser pre-flight */

test('P0-06: a kept nozzle size or a feeder-only reading does not clear a head', () => {
  const report = {
    verdict: 'PASS',
    heads: [head(true), head(false), head(false), head(false)],
    headPolymers: ['TPU', 'PLA', 'PLA', 'PLA'],
    materialSources: ['detected', 'detected', 'detected', 'detected'],
    headNozzleMm: [0.6, 0.6, 0.6, 0.6],
  };
  const now = Date.parse('2026-01-01T00:00:00Z');
  const spool = {
    head: 1,
    filamentDetected: true,
    filamentDetectedSource: 'head_sensor',
    channelState: 'wait_insert',
    feed: 'loaded',
    material: 'TPU',
    materialSource: 'rfid',
    colorHex: null,
    nozzleMm: 0.6,
    nozzleSource: 'printer-config',
  };
  const look = (extra, confirmed = []) =>
    evaluatePreflight(
      report,
      [null, null, null, null],
      {
        mode: 'LIVE',
        state: 'standby',
        observedAtIso: new Date(now).toISOString(),
        bays: [{ ...spool, ...extra }],
      },
      confirmed,
      now,
    );

  assert.equal(look().go, true, 'the compatible case still passes');
  for (const extra of [{ nozzleSource: 'stale-cache' }, { nozzleMm: null, nozzleSource: 'unknown' }]) {
    assert.equal(look(extra).go, false, extra.nozzleSource);
    assert.equal(look(extra).heads[0].needsUserConfirm, true);
    assert.equal(look(extra, [1]).go, true, 'a person may confirm what the printer cannot say');
  }
  // A kept size that differs is not proof of a mismatch either.
  assert.match(look({ nozzleMm: 0.4, nozzleSource: 'stale-cache' }).heads[0].headline, /Check the nozzle/);
  assert.equal(look({ filamentDetectedSource: 'feeder_sensor' }).go, false);
  assert.equal(look({ filamentDetected: null, filamentDetectedSource: 'unknown' }).go, false);
});

/* S-17 */

test('S-17: pictures below the fold load when they are needed, and the hero does not wait', () => {
  assert.match(source('src/components/hybrid/ProofRowList.tsx'), /loading="lazy"\s+decoding="async"/);
  assert.match(source('src/components/hybrid/HeroProofCompare.tsx'), /loading="eager"/);
});

/* P0-04: settings hold still */

const bay = (material, nozzleMm, nozzleSource = 'printer-config') => ({
  material,
  nozzleMm,
  nozzleSource: nozzleMm === null ? 'unknown' : nozzleSource,
});
const bays = (nozzles, materials = ['PLA', 'PETG', 'PLA', 'TPU'], from) =>
  nozzles.map((mm, i) => ({
    ...bay(materials[i], mm, from), head: i + 1, feed: 'loaded', channelState: 'load_finish',
    materialSource: 'rfid', filamentDetected: true, filamentDetectedSource: 'head_sensor',
  }));
const MINE = { nozzleMm: 0.6, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] };
const chosen = { nozzleChosen: true, fromPrinter: false };
const followed = { nozzleChosen: false, fromPrinter: true };

test('P0-04: an outage, a mixed, unknown, stale or empty reading changes no nozzle', () => {
  // A 503 or a stale answer leaves no reading at all.
  assert.equal(follow(MINE, null, followed), null);
  assert.equal(detectedSetupDiff(MINE, null), null);

  for (const [name, reading] of [
    ['mixed', readBays(bays([0.4, 0.4, 0.6, 0.4]))],
    ['unknown head', readBays(bays([0.4, 0.4, null, 0.4]))],
    ['kept from before', readBays(bays([0.4, 0.4, 0.4, 0.4], undefined, 'stale-cache'))],
  ]) {
    assert.equal(follow(MINE, reading, followed).nozzleMm, 0.6, name);
    const diff = detectedSetupDiff(MINE, reading);
    assert.equal(diff.apply, null, name);
    assert.match(diff.lines[0], /0\.6 mm stays in use/, name);
  }

  // An empty sensor reports no material, so nothing at all is taken.
  const empty = readBays(bays([0.4, 0.4, 0.4, 0.4], ['PLA', null, 'PLA', 'TPU']));
  assert.equal(follow(MINE, empty, followed), null);
});

test('P0-04: a different size is offered, and taken only when it was never chosen by hand', () => {
  const reading = readBays(bays([0.4, 0.4, 0.4, 0.4]));
  assert.equal(follow(MINE, reading, chosen).nozzleMm, 0.6);
  assert.deepEqual(detectedSetupDiff(MINE, reading).apply, { nozzleMm: 0.4 });
  assert.deepEqual(follow(MINE, reading, followed), { ...MINE, nozzleMm: 0.4, fromPrinter: true });

  // Restored: the reading matches again, and there is nothing to say.
  const restored = readBays(bays([0.6, 0.6, 0.6, 0.6]));
  assert.equal(detectedSetupDiff(MINE, restored), null);
});

test('P0-04: nothing follows the printer while a file is open', () => {
  const hook = source('src/lib/myU1.ts');
  assert.match(hook, /if \(projectOpen \|\| !link\.autoSync\) return;/);
  const page = source('src/pages/WorkbenchPage.tsx');
  assert.match(page, /useMyU1\(\{ source, projectOpen: phase === 'locked' \}\)/);
  assert.match(page, /isProject && !waitingForSetup \? source : undefined/);

  const file = { name: 'holder.3mf' };
  const live = { autoSync: true, initializing: false, busy: false, badgeState: 'live' };
  const connecting = { ...live, badgeState: 'connecting' };
  assert.equal(setupAtOpen(file, undefined, { ...live, initializing: true }), 'waiting');
  assert.equal(setupAtOpen(file, undefined, connecting), 'waiting');
  assert.equal(setupAtOpen(file, undefined, { ...live, busy: true }), 'waiting');
  assert.equal(setupAtOpen(file, undefined, { ...connecting, autoSync: false }), 'take');
  assert.equal(setupAtOpen(file, undefined, live), 'take');
  // A timed-out first read releases the file. A subsequent reply cannot silently edit it.
  const first = firstReadingWindow();
  assert.equal(first(true, 0), true);
  assert.equal(first(true, 8000), false);
  const offline = { ...live, badgeState: 'offline' };
  for (const badgeState of ['none', 'offline'])
    assert.equal(setupAtOpen(file, undefined, { ...live, badgeState, initializing: true }), 'waiting');
  assert.equal(setupAtOpen(file, undefined, offline), 'take');
  for (const later of [live, offline, connecting, live, { ...live, busy: true }])
    assert.equal(setupAtOpen(file, file, later), 'locked');
  assert.equal(setupAtOpen({ ...file }, file, connecting), 'waiting');
  assert.equal(setupAtOpen(undefined, file, connecting), 'closed');
});

test('P0-04: a tab never writes over a newer save from another tab', () => {
  const store = new Map();
  const storage = {
    getItem: (k) => store.get(k) ?? null,
    setItem: (k, v) => store.set(k, v),
  };
  const known = (p) => typeof p === 'string';
  const save = (setup, seen) => saveSetup(storage, setup, true, seen, known, 1000);
  const stale = { ...MINE, nozzleMm: 0.4 };

  assert.deepEqual(save(stale, 0), { kind: 'saved', rev: 1 });
  // Both tabs read revision 1. The first picks 0.6 and saves.
  assert.deepEqual(save(MINE, 1), { kind: 'saved', rev: 2 });
  // The second still holds 0.4 and revision 1.
  const result = save({ ...stale, polymers: ['PLA', 'PLA', 'PLA', 'PLA'] }, 1);
  assert.equal(result.kind, 'conflict');
  assert.equal(result.theirs.nozzleMm, 0.6);
  assert.equal(parseStored(store.get(KEY), known).nozzleMm, 0.6);
  // Saving what is already stored is not a new revision.
  assert.deepEqual(save(MINE, 1), { kind: 'saved', rev: 2 });
  // Keeping its own is a choice made after seeing theirs.
  assert.deepEqual(save(stale, 2), { kind: 'saved', rev: 3 });

  assert.equal(parseStored(JSON.stringify(MINE), known).rev, 0, 'saves from before revisions');
});

test('P0-04: an export is named for its setup and its bytes', () => {
  const a = Uint8Array.from([1, 2, 3]);
  const b = Uint8Array.from([1, 2, 4]);
  assert.match(exportName('part', 0.6, a), /^part-U1-0\.6mm-[0-9a-f]{6}\.3mf$/);
  assert.notEqual(contentId(a), contentId(b));
  assert.equal(contentId(a), contentId(Uint8Array.from(a)));
});

test('Studio never presents an empty, ambiguous or out-of-order head as a live four-head setup', () => {
  const live = MINE.polymers.map((material, index) => ({
    ...bay(material, 0.6), head: index + 1, feed: 'loaded', channelState: 'load_finish',
    materialSource: 'rfid', filamentDetected: true, filamentDetectedSource: 'head_sensor',
  }));
  assert.equal(detectedSetupDiff(MINE, readBays(live)), null);
  assert.equal(readBays(live.toReversed()), null);
  assert.equal(readBays([live[0], live[0], live[2], live[3]]), null);
  for (const change of [
    { feed: 'empty' }, { feed: 'moving' }, { feed: 'preloaded' }, { feed: 'unknown' },
    { materialSource: 'unknown' }, { filamentDetected: false }, { filamentDetectedSource: 'feeder_sensor' },
    { material: null }, { material: 'mystery' }, { channelState: 'preload_finish' },
  ]) {
    const partial = readBays(live.map((b, i) => i === 1 ? { ...b, ...change } : b));
    assert.equal(follow(MINE, partial, followed), null, JSON.stringify(change));
    const diff = detectedSetupDiff(MINE, partial);
    assert.equal(diff.apply, null);
    assert.match(diff.lines[0], /Head 2/);
  }
});

test('Open setup survives a sync pause, leaving Studio and later different spools until explicitly changed', () => {
  const setups = fileSetups();
  const project = { name: 'tunnel.stl' };
  const start = { setup: { nozzleMm: 0.6, polymers: ['PETG', 'PLA', 'PETG', 'ABS'] }, nozzleSet: true, origin: 'printer' };
  const alternative = { setup: { nozzleMm: 0.4, polymers: ['PLA', 'PLA', 'ABS', 'PLA'] }, nozzleSet: false, origin: 'stock' };
  const opened = setups.open(project, start);
  assert.deepEqual(opened, start);
  start.setup.polymers[0] = 'TPU';
  assert.equal(setups.get(project).setup.polymers[0], 'PETG');
  assert.equal(setups.open(project, alternative), opened);
  assert.deepEqual(setups.open({ ...project }, alternative), alternative);
  setups.replace(project, alternative);
  assert.deepEqual(setups.open(project, start), alternative);
});

test('a partial report can supply a unanimous nozzle size but never four live materials', () => {
  const read = (sizes) => readBays(bays(sizes, ['PETG-CF', null, 'PLA', 'TPU']));
  const stock = { setup: { ...MINE, nozzleMm: 0.4 }, nozzleSet: false, origin: 'stock' };
  const partial = setupForFile(stock, read([0.6,0.6,0.6,0.6]));
  assert.equal(partial.origin, 'partial');
  assert.equal(partial.nozzleSet, true);
  assert.equal(partial.setup.nozzleMm, 0.6);
  assert.deepEqual(partial.setup.polymers, ['PETG-CF','PETG','PLA','TPU']);
  assert.equal(setupForFile(stock, read([0.6,null,0.6,0.6])).nozzleSet, false);
  assert.equal(setupForFile(stock, read([0.6,0.4,0.6,0.6])).nozzleSet, false);
  const chosen = setupForFile({ ...stock, nozzleSet: true }, read([0.6,0.6,0.6,0.6]));
  assert.equal(chosen.setup.nozzleMm, 0.4);
});

test('copy never says a release head prints only contact layers, or tells anyone to strip a small part', async (t) => {
  const { createServer } = await import('vite');
  const server = await createServer({
    root: WEB, appType: 'custom', logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  t.after(() => server.close());
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { NextInOrca } = await server.ssrLoadModule('/src/components/studio/WhatDrawplateDid.tsx');
  const feature = (underBridge, extra = {}) => ({
    heads: [{ head: 2, modelMm3: 0, supportBodyMm3: 0, supportInterfaceMm3: 697.3, primeTowerMm3: 144.9, otherMm3: 181.9, ...extra }],
    supportInterfaceProof: { interfaceHeads: [2], isolatedReleaseHeads: [2], contaminatedReleaseHeads: [] },
    supportLayers: { underBridge },
  });
  const next = (featureExtrusion, extra = {}) =>
    renderToStaticMarkup(
      createElement(NextInOrca, {
        check: { original: { meta: { report: report({ featureExtrusion, ...extra }), markers: [] } }, error: false },
      }),
    );
  // A file that did not pass earns no green check about its release head.
  assert.doesNotMatch(next(feature(null), { verdict: 'FAIL' }), /support contact layers and no part/);
  const based = next(feature(null));
  assert.doesNotMatch(based, /printed only/);
  assert.match(based, /no part of your model\. It also printed prime tower and other paths\./);
  assert.match(based, /No support contact layer was matched under a bridge/);
  assert.doesNotMatch(next(feature({})), /matched under a bridge/);
  assert.match(next(feature({}, { supportBodyMm3: 3 })), /support body, prime tower and other paths/);

  const { explainProblem, orcaFixes, humanizeDetail } = await server.ssrLoadModule('/src/lib/drawplate.ts');
  assert.equal(
    humanizeDetail('with 3.00x overhead. Merge or strip this stray child-part extruder.'),
    'with 3.00x overhead. Check that this part is meant to use that filament.',
  );
  const marker = { head: 4, code: 'PHANTOM_MULTI_EXTRUDER_VOLUME', layer: 1, line: 1 };
  const words = JSON.stringify([explainProblem(marker, report()), orcaFixes([marker], report())]);
  assert.doesNotMatch(words, /strip|scrap|stray|wrong filament\./i);
  assert.match(words, /needs its own filament/);
  // It is a note, so the words never say that Drawplate stops the file.
  assert.match(words, /nothing needs changing/);
  assert.doesNotMatch(words, /flags the file|stops/i);
});
