import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  orcaFixRecipe,
  unreadableReason,
  VIOLATION_LABELS,
} from '../src/lib/drawplate.ts';
import { detailsNote } from '../src/lib/reportFile.ts';
import { COLD_ATTACH_NOTE, fetchSealedReceipt, sentinelBarState } from '../src/lib/sentinelState.ts';
import { follow } from '../src/lib/setupStore.ts';

const source = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');

test('CR-only files get a plain name and say how to fix them', () => {
  const report = { violationCountsByCode: { UNSUPPORTED_LINE_ENDINGS: 1 } };
  assert.match(VIOLATION_LABELS.UNSUPPORTED_LINE_ENDINGS, /line endings/);
  assert.match(unreadableReason(report), /Snapmaker Orca.*LF or CRLF/);
});

test('Z-hop is only advised for a travel that retraction can lift', () => {
  const report = { headPolymers: ['PLA', 'PLA', 'PLA', 'PLA'] };
  const recipe = (detail, snippet = '') =>
    orcaFixRecipe({ code: 'TRAVEL_THROUGH_DEPOSITED_PART', head: 1, detail, snippet }, report);
  const zHop = /Z-hop when retracting/;

  for (const detail of [
    'T0 travel passes through deposited part at (10.0, 10.0) Z=0.20 mm < deposited 4.00 mm.',
    'T1 arc travel passes through deposited part at (10.0, 10.0) Z=0.20 mm < deposited 4.00 mm.',
  ]) {
    assert.match(recipe(detail).breadcrumb, zHop);
    assert.equal(recipe(detail).copyValue, '0.6');
  }

  for (const [detail, snippet] of [
    ['Tool switch/pickup to T1 (Head 2) while Z (0.20 mm, known=true) is below required clearance 4.50 mm.'],
    ['ACTIVATE_EXTRUDER pickup for Head 2 while Z (0.20 mm, known=true) is below required clearance 4.50 mm.'],
    ['T1 sweeps carriage to dock while Z (0.20 mm, known=true) is not safely above deposited height 4.00 mm.'],
    ['Mid-print G28 homes X/Y while Z (0.20 mm, known=true) is not safely above deposited height 4.00 mm.', 'G28'],
    ['SET_GCODE_OFFSET MOVE=1 passes through deposited part at (1.0, 1.0) Z=0.20 mm < deposited 4.00 mm.'],
  ]) {
    const other = recipe(detail, snippet);
    assert.doesNotMatch(other.breadcrumb, zHop, detail);
    assert.equal(other.copyValue, '', detail);
  }
  assert.match(recipe('Tool switch/pickup to T1').setting, /By object.*re-orient/);
  assert.match(recipe('Mid-print G28 homes X/Y').setting, /G28/);
});

test('a print joined midway is disclosed, and never looks passed', () => {
  const facts = (extra) => ({ state: 'idle', bedMeshOk: null, sealedReceipt: null, ...extra });
  assert.equal(sentinelBarState(facts({ coldAttached: true })), 'partial');
  assert.equal(sentinelBarState(facts({ coldAttached: true, connectionGap: true })), 'partial');
  assert.equal(sentinelBarState(facts({ coldAttached: true, state: 'fail' })), 'stop');
  assert.equal(sentinelBarState(facts({})), null);
  assert.match(COLD_ATTACH_NOTE, /checks before Layer 1 were skipped/);
  assert.match(source('src/components/link/SentinelBar.tsx'), /sentinel\.coldAttached && <span> \{COLD_ATTACH_NOTE\}/);
});

test('a receipt that cannot be downloaded says why', async () => {
  const answer = (body, status) => fetchSealedReceipt(async () => new Response(body, { status }));
  assert.deepEqual(await answer('{"verdict":"FAILED"}', 200), { ok: true, text: '{"verdict":"FAILED"}' });
  assert.match((await answer('{"error":"PIN authentication required"}', 401)).error, /not saved\. PIN/);
  assert.match((await answer('<html>', 502)).error, /answered 502/);
  const offline = await fetchSealedReceipt(async () => {
    throw new TypeError('fetch failed');
  });
  assert.equal(offline.ok, false);
  assert.match(offline.error, /could not be reached/);
});

test('any sealed receipt can be downloaded, and a failure is announced', () => {
  const bar = source('src/components/link/SentinelBar.tsx');
  assert.match(bar, /\{sentinel\.sealedReceipt && \(\s*<button/);
  assert.match(bar, /<span role="alert"> \{downloadError\.message\}<\/span>/);
  assert.match(bar, /fetchSealedReceipt\(fetch, sentinel\.sealedReceipt, request\.signal\)/);
  assert.match(bar, /<U1Activity compact label="Saving receipt"/);
  assert.match(bar, /data-state=\{barState === 'sealed' && saveFailed \? 'failed' : barState\}/);
});

test('the downloaded receipt belongs to the visible print, preserves its bytes, and can be canceled', async () => {
  const seal = { chainSha256: 'a'.repeat(64), passed: false, verdict: 'FAILED' };
  const body = JSON.stringify({ ...seal, detail: 'kept' }, null, 2) + '\n';
  const read = (text) => fetchSealedReceipt(async () => new Response(text), seal);
  assert.deepEqual(await read(body), { ok: true, text: body });
  for (const mismatch of [{ chainSha256: 'b'.repeat(64) }, { passed: true }, { verdict: 'VERIFIED' }])
    assert.match((await read(JSON.stringify({ ...seal, ...mismatch }))).error, /does not match/);
  for (const malformed of ['null', '{}', '<html>']) assert.equal((await read(malformed)).ok, false);
  const cancel = new AbortController();
  const seen = [];
  const pending = fetchSealedReceipt(async (_, options) => {
    seen.push(options.signal.aborted);
    cancel.abort();
    seen.push(options.signal.aborted);
    return new Response(body);
  }, seal, cancel.signal);
  assert.equal((await pending).ok, false);
  assert.deepEqual(seen, [false, true]);
});

test('Peel Lab blocks repeated U1 captures and drops a late image after the owner switches photos', () => {
  const lab = source('src/components/watch/PeelLab.tsx');
  assert.match(lab, /if \(!canCapture \|\| captureRequest\.current\) return/);
  assert.match(lab, /disabled=\{capturing\}[\s\S]{0,200}<U1Activity compact label="Taking a picture"/);
  assert.match(lab, /fetch\(PICTURES\.still, \{ cache: 'no-store', signal \}\)/);
  assert.match(lab, /signal\.throwIfAborted\(\);\s*add\(/);
  assert.match(lab, /function showSample\(\) \{\s*cancelCapture\(\)/);
  assert.match(lab, /if \(!photos\.length\) return;\s*cancelCapture\(\)/);
  assert.match(lab, /function openReal[\s\S]{0,420}AbortSignal\.timeout\([\d_]+\)/);
  assert.match(lab, /fetch\(import\.meta\.env\.BASE_URL \+ src, \{ signal \}\)/);
});

test('a missing route after a cockpit reply cannot start the example or stop link polling', () => {
  const watch = source('src/pages/Tools.tsx');
  const link = source('src/lib/useU1Link.ts');
  assert.match(watch, /if \(health === 'cockpit'\) \{\s*foundServer\.current = true/);
  assert.match(watch, /health === 'absent' && !foundServer\.current\) update\('static'\)/);
  assert.match(watch, /usePrinter\(controls\.hasServer\)/);
  assert.match(link, /!foundServer\.current && \(res\.status === 404 \|\| res\.status === 405\)\) return false/);
  assert.match(link, /if \(!foundServer\.current\) return false;\s*throw new Error\('No link reading'\)/);
  assert.doesNotMatch(link, /setHasServer\(false\)/);
});

test('the list of findings says the report keeps a sample, and only when it does', () => {
  const report = (extra) => ({ totalViolationCount: 100, violations: [], ...extra });
  assert.match(detailsNote(report({ detailsShown: 8 }), 8), /details 8 \(at most 8 of each kind, 48 in all\)\./);
  assert.match(detailsNote(report({ totalViolationCount: 30, detailsShown: 30 }), 20), /details 30\.$/);
});

test('the full-size photo is fetched only once it is asked for', () => {
  assert.match(
    source('src/components/hybrid/HeroProofCompare.tsx'),
    /\{lightboxOpen && <img src=\{mediaSrc\} alt=\{mediaAlt\} className="hlightbox-img" \/>\}/,
  );
});

test('a nozzle size taken from your own setup is never marked as the printer’s', () => {
  const mine = { nozzleMm: 0.6, polymers: ['PLA', 'PLA', 'PLA', 'PLA'] };
  const silent = { polymers: ['PETG', 'PLA', 'PLA', 'PLA'], nozzles: [null, null, null, null], nozzleMm: null };
  assert.equal(follow(mine, silent, { nozzleChosen: false, fromPrinter: false }).fromPrinter, false);
});

test('a save from another tab replaces what was laid over the old one', () => {
  const hook = source('src/lib/myU1.ts');
  assert.match(hook, /window\.addEventListener\('storage', other\)/);
  assert.match(hook, /setTheirs\(null\);[\s\S]{0,120}setFollowed\(null\);\s*mark\('saved'\);/);
});

test('the privacy line names the local Orca pairing, and both loaders share one engine key', () => {
  assert.match(
    source('src/components/landing/Measured.tsx'),
    /Browser checks stay in your tab; optional Orca pairing runs locally on this computer\./,
  );
  assert.match(source('src/pages/LandingPage.tsx'), /<Measured \/>/, 'and the front page shows it');
  for (const file of ['public/worker.js', 'public/sdk/drawplate.js'])
    assert.match(source(file), /const WASM_CACHE_KEY = '0\.1\.0-v14';/, file);
});
