import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  cardDetails,
  cardFileName,
  cardFromAudit,
  cardFromLive,
  cardFromSlice,
  cardLine,
  cardMarkdown,
  cardStats,
  cardStatus,
  cardSvg,
  cardText,
  NOT_MEASURED,
  SOURCE_LABELS,
} from '../src/lib/receiptCard.ts';
import { siteLabel } from '../src/lib/siteAddress.ts';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const json = (path) => JSON.parse(read(path));
const AUDIT = json('../../fixtures/hardware_proof/print1_closed_loop_receipt.json');
const STATUS = json('../../cockpit/test/fixtures/status-v2.json');
const FACTS = json('../../spec/facts.json').physicalPrintStatus.closedLoopReceipt;

const audit = (change = {}) => cardFromAudit({ ...AUDIT, ...change });
const live = (change = {}) => cardFromLive({ ...STATUS, ...change });
const DONE = {
  state: 'complete',
  layer: 121,
  totalLayers: 121,
  exceptions: [],
  swaps: { count: 6, timed: 5, medianS: 12.4, minS: 11, maxS: 14, plusMinusS: 1.1, last: null },
};
const head = (used) => ({ used });
const REPORT = {
  verdict: 'PASS',
  passed: true,
  incompleteCoverage: false,
  layerCount: 100,
  toolchangeCount: 10,
  totalEstimatedGrams: 57.01,
  totalViolationCount: 0,
  headPolymers: ['PLA', 'PETG', 'PLA', 'PLA'],
  materialSources: ['detected', 'detected', 'default', 'default'],
  headNozzleMm: [0.6, 0.6, 0.4, 0.4],
  fileDeclaredNozzleMm: [0.6, 0.6, 0.4, 0.4],
  heads: [head(true), head(true), head(false), head(false)],
  layer1BoundsMm: [100, 100, 150, 150],
  advisories: [],
};
const slice = (change = {}, name = 'part.gcode.3mf') => cardFromSlice({ ...REPORT, ...change }, name);
const everywhere = (card) => [cardText(card), cardMarkdown(card), cardSvg(card)];
/** The words of a picture, put back on one line, because the picture wraps them. */
const words = (svg) =>
  [...svg.matchAll(/<text[^>]*>([^<]*)<\/text>/g)].map((m) => m[1]).join(' ');

test('the real Print #1 receipt keeps its own numbers and is called a past receipt', () => {
  const card = audit();
  assert.equal(card.provenance, 'historical-receipt');
  assert.equal(card.title, 'Drawplate_AB_Showdown_SideBySide_06mm');
  assert.equal(card.layersCompleted, FACTS.layersCompleted);
  assert.equal(card.headSwaps, FACTS.measuredSwaps);
  assert.equal(card.medianSwapSeconds, FACTS.medianSwapSeconds);
  assert.equal(card.errors, FACTS.errors);
  assert.equal(card.chainSha256Short, FACTS.chainSha256.slice(7, 19) + '…');
  assert.equal(cardLine(card), '100 layers, 10 head swaps, 11.3 s typical, 0 errors');
  assert.deepEqual(cardStatus(card), { tone: 'pass', label: 'Finished', warning: null });
  for (const text of everywhere(card)) {
    assert.match(text, /Past saved receipt/);
    assert.doesNotMatch(text, /my own printer/i);
  }
  // The size is in the file name, but the receipt itself never says it.
  assert.equal(card.nozzleMm, null);
});

test('each source has its own label and only one of them', () => {
  const cards = [live(DONE), audit(), slice()];
  assert.deepEqual(
    cards.map((card) => card.sourceLabel),
    ['Read off my own printer. No cloud.', 'Past saved receipt', 'Estimated before print'],
  );
  for (const card of cards)
    for (const text of everywhere(card))
      for (const label of Object.values(SOURCE_LABELS))
        assert.equal(text.includes(label), label === card.sourceLabel, label);
});

test('a run that is not a whole clean print never looks like one', () => {
  const telemetry = (change) => ({ telemetry: { ...AUDIT.telemetry, ...change } });
  const bad = [
    audit({ verdict: 'INCOMPLETE', passed: false }),
    audit({ verdict: 'FAILED', passed: false }),
    audit({ verdict: 'UNKNOWN' }),
    audit({ verdict: undefined }),
    // Each of these says VERIFIED and then contradicts itself.
    audit({ passed: false }),
    audit({ checks: [] }),
    audit({ checks: [...AUDIT.checks, { id: 'x', passed: false }] }),
    audit(telemetry({ finalState: 'printing' })),
    audit(telemetry({ maxLayerReached: 61 })),
    audit(telemetry({ totalLayersReported: undefined })),
    audit(telemetry({ maxLayerReached: 0, totalLayersReported: 0 })),
    audit(telemetry({ errorCount: 2 })),
    live(),
    live({ ...DONE, stale: true }),
    live({ ...DONE, state: 'cancelled' }),
    live({ ...DONE, state: 'error' }),
    live({ ...DONE, layer: null }),
    live({ ...DONE, exceptions: [{ code: '1', message: 'Jam' }] }),
    slice({ verdict: 'FAIL', passed: false, totalViolationCount: 3 }),
    slice({ verdict: 'INCOMPLETE', passed: false, incompleteCoverage: true }),
    slice({ layer1BoundsMm: [2, 100, 150, 150] }),
  ];
  for (const card of bad) {
    const { tone, label, warning } = cardStatus(card);
    assert.ok(tone === 'warn' || tone === 'fail', label);
    assert.ok(warning);
    // The warning goes along with the picture and the copied words.
    assert.ok(cardText(card).includes(warning));
    assert.ok(cardMarkdown(card).includes(warning));
    const svg = cardSvg(card);
    assert.ok(words(svg).includes(warning), warning);
    assert.doesNotMatch(svg, /class="pass/);
  }
  assert.match(cardLine(live()), /^61 of 121 layers/);
});

test('a state set by hand cannot turn a card with gaps green', () => {
  const full = audit();
  for (const gap of ['layersCompleted', 'totalLayers', 'headSwaps', 'medianSwapSeconds', 'errors'])
    assert.notEqual(cardStatus({ ...full, [gap]: null }).tone, 'pass', gap);
  assert.equal(cardStatus({ ...full, headSwaps: 0, medianSwapSeconds: null }).tone, 'pass');
  assert.equal(cardStatus({ ...slice(), state: 'finished' }).tone, 'warn');
});

test('what nobody measured says so, and no number takes its place', () => {
  const card = audit({
    telemetry: { finalState: 'complete', hardwareCountersObserved: false, errorCount: 0 },
    // The engine falls back to these when it timed nothing.
    swapCalibration: { measuredSwaps: 0, medianSwapS: null, calibratedU1SwapS: 5, nominalSlicerSwapS: 5 },
    chainSha256: 'sha256:nonsense',
  });
  for (const key of ['layersCompleted', 'totalLayers', 'headSwaps', 'medianSwapSeconds', 'errors'])
    assert.equal(card[key], null, key);
  assert.ok(cardStats(card).every(({ value, missing }) => missing && value === NOT_MEASURED));
  assert.deepEqual(
    cardDetails(card).map(({ value }) => value),
    [NOT_MEASURED, NOT_MEASURED, 'Not included'],
  );
  assert.equal(
    cardLine(card),
    'Layers not measured, Head swaps not measured, Swap time not measured, Errors not measured',
  );
  for (const text of everywhere(card)) assert.doesNotMatch(text, /undefined|NaN|\bnull\b|5\.0 s/);
  for (const bad of [-1, 1.5, NaN, Infinity, '100', {}])
    assert.equal(audit({ telemetry: { maxLayerReached: bad } }).layersCompleted, null);
});

test('live readings are not stretched past what the printer said', () => {
  const card = live(DONE);
  assert.equal(card.medianSwapSeconds, 12.4);
  assert.ok(card.caveats.includes('The typical swap time covers 5 of 6 swaps.'));
  // An empty message list is what the printer shows now, not a count for the whole print.
  assert.equal(card.errors, null);
  const { tone, warning } = cardStatus(card);
  assert.equal(tone, 'neutral');
  assert.equal(warning, 'Not measured for this print: errors.');
  // Drawplate may have started watching after the last swap.
  assert.equal(live({ ...DONE, swaps: { count: 0, timed: 0, medianS: null } }).headSwaps, null);

  const bay = (n, change) => ({ ...STATUS.bays[0], head: n, nozzleMm: 0.6, nozzleSource: 'printer-config', ...change });
  const nozzle = (last) => live({ ...DONE, bays: [bay(1), bay(2), bay(3), bay(4, last)] }).nozzleMm;
  assert.equal(nozzle({}), 0.6);
  assert.equal(nozzle({ nozzleMm: 0.4 }), null);
  assert.equal(nozzle({ nozzleSource: 'stale-cache' }), null);
  // Head 2 waits at the feeder in this reading, so its own sensor sees nothing.
  assert.equal(card.filamentSummary, 'Spools: PLA on Head 1, PETG on Head 2, PLA on Head 3, TPU on Head 4');
  const empty = live({ bays: [bay(1, { material: 'PLA', filamentDetected: false, feed: 'empty' })] });
  assert.equal(empty.filamentSummary, null);
});

test('only a connected printer gets a live card', () => {
  for (const mode of ['RECORDED_DEMO', 'DISCONNECTED', 'live', undefined])
    assert.equal(live({ mode }), null, mode);
  assert.equal(cardFromLive(null), null);
  assert.equal(live({ job: null, jobName: undefined }), null);
});

test('a sliced file is a plan, never a finished print', () => {
  const card = slice();
  assert.equal(card.layersCompleted, null);
  assert.equal(card.medianSwapSeconds, null);
  assert.equal(card.nozzleMm, 0.6);
  assert.equal(card.filamentSummary, 'PLA on Head 1, PETG on Head 2, about 57 g in all');
  assert.match(cardLine(card), /^100 layers planned, 10 head swaps planned, Swap time not measured/);
  assert.equal(cardStatus(card).tone, 'neutral');
  assert.equal(slice({ fileDeclaredNozzleMm: [0.6, 0.4, null, null] }).nozzleMm, null);
  // `headNozzleMm` still says 0.6 here, because the engine assumes a size the file never named.
  for (const none of [[], null, undefined]) assert.equal(slice({ fileDeclaredNozzleMm: none }).nozzleMm, null);
  const guessed = slice({ materialSources: ['detected', 'default', 'default', 'default'] });
  assert.doesNotMatch(guessed.filamentSummary, /PETG/);
  assert.ok(guessed.caveats.some((line) => /does not name the filament/.test(line)));
  const edge = slice({ layer1BoundsMm: [2, 100, 150, 150] });
  assert.equal(cardStatus(edge).label, 'Check placement');
  assert.ok(edge.caveats.includes('The first layer reaches 20 mm past the left.'), edge.caveats.join());
  assert.equal(cardFromSlice(undefined, 'a.gcode'), null);
});

test('anything else is refused without throwing', () => {
  for (const input of [null, undefined, 3, 'x', [], {}, { schema: 'drawplate.receipt/v1' }])
    assert.equal(cardFromAudit(input), null);
  const bare = cardFromAudit({ schema: 'drawplate.run-audit/v1', checks: 'x', telemetry: [] });
  assert.equal(cardStatus(bare).label, 'Unknown');
  assert.equal(bare.title, 'Untitled print');
  everywhere(bare);
});

const NASTY = `<script>alert("x")</script> & 'y' \u0000\u202e\ud800 ]]> <img src=x onerror=a>`;

test('names from outside cannot become markup', () => {
  const card = {
    ...audit(),
    title: NASTY,
    filamentSummary: NASTY,
    caveats: [NASTY],
    swapBillSummary: { headline: NASTY, lines: [NASTY] },
  };
  const svg = cardSvg(card, { site: NASTY });
  assert.doesNotMatch(svg, /<script|<img|[\u0000-\u0008\u202e]/);
  assert.ok(svg.isWellFormed());
  assert.match(svg, /&lt;script&gt;/);
  assert.match(svg, /&amp;/);
  assert.match(svg, /&quot;/);
  // Every tag left is one this module writes, and every one is closed.
  const open = [];
  for (const [, close, name, self] of svg.matchAll(/<(\/?)([a-z]+)[^>]*?(\/?)>/g)) {
    assert.ok(['svg', 'title', 'desc', 'style', 'rect', 'text'].includes(name), name);
    if (close) assert.equal(open.pop(), name);
    else if (!self) open.push(name);
  }
  assert.deepEqual(open, []);
  assert.doesNotMatch(svg.replace(/&(amp|lt|gt|quot|#39);/g, ''), /&/);

  const post = cardMarkdown({ ...card, title: '[a](https://evil.example) **b** `c`' });
  assert.doesNotMatch(post, /<script|<img|[^\\]\]\(|https:\/\//);
  assert.match(post, /\\\*\\\*b/);
});

test('a path from somebody’s computer is cut down to the file name', () => {
  // Written in pieces, so this file does not hold such a path either.
  const mac = ['', 'Users', 'sam', 'My Prints', 'cube.gcode'].join('/');
  const linux = ['', 'home', 'sam', 'cube.gcode'].join('/');
  const windows = ['C:', 'Users', 'sam', 'cube.gcode'].join('\\');
  for (const path of [mac, linux, windows]) {
    assert.equal(slice({}, path).title, 'cube');
    const card = { ...slice(), title: path, caveats: ['From ' + path], swapBillSummary: { headline: path, lines: [path] } };
    for (const text of [...everywhere(card), cardFileName(card)]) assert.doesNotMatch(text, /sam/);
  }
});

test('the picture is the same every time, loads nothing and works in light and dark', () => {
  const svg = cardSvg(audit(), { site: 'drawplate.example' });
  assert.equal(svg, cardSvg(audit(), { site: 'drawplate.example' }));
  const addresses = svg.match(/https?:[^"'\s<]*/g);
  assert.deepEqual(addresses, ['http://www.w3.org/2000/svg']);
  assert.doesNotMatch(svg, /@import|@font-face|url\(|href|<image|style=/);
  assert.match(svg, /prefers-color-scheme:dark/);
  assert.match(svg, /at drawplate\.example/);
  assert.doesNotMatch(cardSvg(audit()), /Snapmaker U1 at/);
  for (const [, size] of svg.matchAll(/font-size="(\d+)"/g)) assert.ok(Number(size) >= 13);

  // A file name breaks between its words, not inside "06mm".
  assert.match(svg, />Drawplate_AB_Showdown_SideBySide_<[^>]*>[^<]*<text[^>]*>06mm</);
  // Long names stay inside the picture, in any script.
  const long = cardSvg({ ...audit(), title: 'W'.repeat(300), caveats: ['印'.repeat(200)] });
  const lines = [...long.matchAll(/<text[^>]*>([^<]*)<\/text>/g)].map((m) => m[1]);
  assert.ok(lines.filter((line) => /^W+…?$/.test(line)).every((line) => line.length <= 36));
  assert.ok(lines.filter((line) => /^印+$/.test(line)).every((line) => line.length <= 42));
});

test('every color on the picture has enough contrast in both themes', () => {
  const svg = cardSvg(audit());
  const dark = Object.fromEntries(
    [...svg.matchAll(/\.([a-z-]+)\{fill:(#[0-9a-f]{6})\}/g)].map((m) => [m[1], m[2]]),
  );
  const tones = [audit(), live(DONE), live(), audit({ verdict: 'FAILED' })].map((card) => cardSvg(card)).join('');
  const light = Object.fromEntries(
    [...tones.matchAll(/class="([a-z-]+)" fill="(#[0-9a-f]{6})"/g)].map((m) => [m[1], m[2]]),
  );
  const luminance = (hex) => {
    const [r, g, b] = [1, 3, 5].map((i) => {
      const v = parseInt(hex.slice(i, i + 2), 16) / 255;
      return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const contrast = (a, b) => {
    const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
  };
  for (const theme of [light, dark]) {
    for (const name of ['ink', 'muted']) assert.ok(contrast(theme[name], theme.paper) >= 4.5, name);
    for (const tone of ['pass', 'neutral', 'warn', 'fail'])
      assert.ok(contrast(theme[tone], theme[tone + '-wash']) >= 4.5, tone);
  }
});

test('the Swap Bill slot is left out until it is filled, and is always an estimate', () => {
  for (const text of everywhere(audit())) assert.doesNotMatch(text, /Swap Bill/);
  const card = {
    ...audit(),
    swapBillSummary: { headline: 'Head 3 costs the most', lines: ['4 of 10 swaps', ''] },
  };
  for (const text of everywhere(card)) {
    assert.match(text, /Swap Bill, estimated/);
    assert.match(text, /Head 3 costs the most/);
    assert.match(text, /4 of 10 swaps/);
  }
  const empty = { ...audit(), swapBillSummary: { headline: ' ', lines: [] } };
  assert.doesNotMatch(cardText(empty), /Swap Bill/);
});

test('a picture only carries an address that a reader can open', () => {
  const page = (origin, base = '/') => ({ origin, base });
  assert.equal(siteLabel(undefined, page('https://maker.github.io', '/drawplate/')), 'maker.github.io/drawplate');
  assert.equal(siteLabel('https://drawplate.example/', page('http://localhost:5173')), 'drawplate.example');
  assert.equal(siteLabel('https://me:secret@drawplate.example/a/?t=1#x', undefined), 'drawplate.example/a');
  for (const origin of [
    'http://localhost:4141',
    'http://127.0.0.1:4141',
    'http://192.168.1.20',
    'http://[fd00::1]:4141',
    'http://printer.local',
    'http://u1.home.arpa',
    'http://nas:8080',
    'null',
  ])
    assert.equal(siteLabel(undefined, page(origin)), null, origin);
  // A bad setting falls back to the page, which is known to work.
  for (const bad of ['', ' ', 'not an address', 'javascript:alert(1)', 'http://localhost:5173'])
    assert.equal(siteLabel(bad, page('https://drawplate.example')), 'drawplate.example', bad);
});

/* The component itself, drawn to HTML by the same tools that build the site */

let server;
after(() => server?.close());
async function load(path) {
  const { createServer } = await import('vite');
  server ??= await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    configFile: false,
    logLevel: 'error',
    appType: 'custom',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  return server.ssrLoadModule('/src/components/studio/' + path);
}
async function html(data) {
  const { PrintReceiptCard } = await load('PrintReceiptCard.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  return renderToStaticMarkup(createElement(PrintReceiptCard, { data }));
}

test('the card on the page shows the same answer, and no green for an unfinished run', async () => {
  const good = await html(audit());
  assert.match(good, /data-tone="pass"[^>]*>Finished</);
  assert.match(good, /11\.3 s/);
  assert.match(good, /Past saved receipt/);
  assert.doesNotMatch(good, /receipt-warning/);

  const bad = await html(audit({ verdict: 'INCOMPLETE', passed: false }));
  assert.match(bad, /class="receipt-warning" data-tone="warn"/);
  assert.doesNotMatch(bad, /data-tone="pass"/);

  const nasty = await html({ ...audit(), title: NASTY });
  assert.doesNotMatch(nasty, /<script|<img/);
  for (const page of [good, bad, nasty]) assert.doesNotMatch(page, /style=/);
  assert.equal(await html(null), '');

  // The before and after picture only lists settings that Drawplate itself changed.
  const { shareCard } = await load('shareCard.ts');
  const project = { source: { name: 'a.stl' }, mesh: { scarClasses: [1], colors: [] }, choices: { nozzleMm: 0.6 } };
  const changes = (applied, more) =>
    shareCard(
      project,
      { scarMap: { totalAreaCm2: 1 }, release: { head: 2, material: 'PETG' }, releaseSupport: { applied }, active: [] },
      [],
      more,
    ).otherChanges;
  assert.deepEqual(changes(true), ['no support gap', 'solid contact layers']);
  assert.deepEqual(changes(false), []);
  assert.deepEqual(changes(false, ['3 walls instead of 2']), ['3 walls instead of 2']);
});

test('the new files keep the house rules', () => {
  const word = new RegExp('cou' + 'pon', 'i');
  const paths = new RegExp(['', '(Users|home)', ''].join('/'));
  for (const file of [
    '../src/lib/receiptCard.ts',
    '../src/components/studio/PrintReceiptCard.tsx',
    '../src/lib/siteAddress.ts',
    '../src/components/studio/shareCard.ts',
    '../src/components/studio/ShareCardButton.tsx',
    '../src/components/studio/print-receipt.css',
    './print-receipt.test.mjs',
  ]) {
    const text = read(file);
    assert.doesNotMatch(text, word, file);
    assert.doesNotMatch(text, paths, file);
    if (file.startsWith('./')) continue;
    assert.doesNotMatch(text, /style=|\.style\b|dangerouslySetInnerHTML|innerHTML/, file);
    const addresses = text.match(/https?:\/\/[a-z][^"'\s]*/gi) ?? [];
    assert.deepEqual(addresses.filter((url) => url !== 'http://www.w3.org/2000/svg'), [], file);
  }
});
