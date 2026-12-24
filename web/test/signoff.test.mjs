/** Regressions for the final sign-off: plate 0 in the browser, and split plates that are not ready. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const WEB = fileURLToPath(new URL('..', import.meta.url));
const source = (file) => fs.readFileSync(new URL(`../${file}`, import.meta.url), 'utf8');

/* P1-6: a plate 0 is refused, never read as "no plate" */

// Node's fetch does not open files, and the engine loader asks for its .wasm that way.
const realFetch = globalThis.fetch;
before(() => {
  globalThis.fetch = async (url, init) =>
    String(url).startsWith('file:')
      ? new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } })
      : realFetch(url, init);
});
after(() => {
  globalThis.fetch = realFetch;
});

const REFUSED = /Plate numbers are whole numbers starting at 1/;
const BAD_PLATES = [0, -1, 1.5, '1', Number.NaN];
const GOOD_PLATES = [undefined, null, 1];

test('the browser SDK refuses a bad plate number and accepts a left out one', async () => {
  const sdk = await import('../public/sdk/drawplate.js');
  for (const call of [sdk.verify, sdk.patch]) {
    for (const plate of BAD_PLATES) await assert.rejects(call('G28\n', { plate }), REFUSED, `${call.name} ${plate}`);
    for (const plate of GOOD_PLATES) await call('G28\n', { plate });
  }
});

test('the browser worker refuses a bad plate number and accepts a left out one', async (t) => {
  const posted = [];
  globalThis.self = { postMessage: (message) => posted.push(message) };
  t.after(() => delete globalThis.self);
  await import('../public/worker.js');
  const send = async (action, payload) => {
    await globalThis.self.onmessage({ data: { id: 1, action, payload } });
    return posted.at(-1);
  };
  const telemetry = `${JSON.stringify({ state: 'complete', layer: 1, totalLayers: 1 })}\n`;
  for (const action of ['audit_print_run', 'suggest_safe_patch', 'verify_receipt']) {
    for (const plate of BAD_PLATES) {
      const reply = await send(action, { gcode: 'G28\n', telemetry, plate });
      assert.equal(reply.ok, false, `${action} ${plate}`);
      assert.match(reply.error, REFUSED);
    }
    for (const plate of GOOD_PLATES) {
      const reply = await send(action, { gcode: 'G28\n', telemetry, plate });
      assert.equal(reply.ok, true, `${action} ${plate} ${reply.error}`);
    }
  }
});

test('no browser path turns a falsy plate number into a left out one', () => {
  for (const file of ['public/worker.js', 'public/sdk/drawplate.js']) {
    assert.doesNotMatch(source(file), /plate\s*\|\|/, file);
  }
});

/* P1-7: a split plate that is not ready is never offered as ready */

const plate = (plateIndex, extra = {}) => ({
  plateIndex,
  recommendedBedTempC: 65,
  bedWindowC: [55, 65],
  polymersUsed: ['PLA'],
  objectCount: 1,
  compatible: true,
  unresolved: false,
  ...extra,
});
const INVERTED = { bedWindowC: [70, 65], polymersUsed: ['PETG', 'TPU'], compatible: false, unresolved: true };

async function renderer(t) {
  const { createServer } = await import('vite');
  const server = await createServer({
    root: WEB,
    appType: 'custom',
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  t.after(() => server.close());
  const { SplitPlates } = await server.ssrLoadModule('/src/components/studio/ModelSetupBento.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  return (plates, warnings = []) =>
    renderToStaticMarkup(
      createElement(SplitPlates, {
        stem: 'part',
        split: {
          report: { sourceRequiredMinC: 70, sourceAllowedMaxC: 65, plates, warnings },
          plates: plates.map(() => new Uint8Array()),
        },
      })
    ).replaceAll('\u00a0', ' ');
}

test('split plates say which ones are ready, and count only those', async (t) => {
  const render = await renderer(t);
  const count = (html, pattern) => html.match(pattern)?.length ?? 0;
  const READY = />Ready to slice</g;
  const NOT_READY = />Not ready to slice</g;

  const mixed = render([plate(1), plate(2, INVERTED)]);
  assert.match(mixed, /Only 1 of 2 split plates is ready to slice\./);
  assert.doesNotMatch(mixed, /ready-to-slice/);
  assert.deepEqual([count(mixed, READY), count(mixed, NOT_READY)], [1, 1]);
  assert.match(mixed, /needs at least 70 °C and allows at most 65 °C/);
  assert.match(mixed, /65 °C bed/);
  assert.match(mixed, />Save Plate 1</);
  assert.match(mixed, />Save Plate 2 \(not ready\)</);
  assert.doesNotMatch(mixed, /Save Plate 2 \(65|Plate 2:.*°C bed/);

  // Either flag alone is enough.
  for (const flags of [{ compatible: false }, { unresolved: true }]) {
    const html = render([plate(1), plate(2, flags)]);
    assert.deepEqual([count(html, READY), count(html, NOT_READY)], [1, 1], JSON.stringify(flags));
  }

  // The one highlighted download is a ready plate, wherever it sits.
  const second = render([plate(1, INVERTED), plate(2)]);
  assert.equal(count(second, /btn-primary/g), 1);
  assert.match(second, /btn-primary">Save Plate 2</);

  const none = render([plate(1, INVERTED), plate(2, INVERTED)]);
  assert.match(none, /None of the 2 split plates is ready to slice yet\./);
  assert.equal(count(none, /btn-primary/g), 0);

  const all = render([plate(1), plate(2)]);
  assert.match(all, /Download 2 ready-to-slice U1 plates instead\./);
  assert.deepEqual([count(all, READY), count(all, NOT_READY)], [2, 0]);

  for (const html of [mixed, none, all]) assert.doesNotMatch(html, /style=|\u2014/);
});

test('split plates display engine warnings such as removed hardware insert pauses', async (t) => {
  const render = await renderer(t);
  const warning = 'Hardware insert pauses in custom_gcode_per_layer.xml were removed during multi-plate split and must be reassigned per plate.';
  const html = render([plate(1), plate(2)], [warning]);
  assert.match(html, /Hardware insert pauses in custom_gcode_per_layer\.xml were removed/);
  // The long list of changed settings folds away, and never hides another warning.
  const folded = render([plate(1), plate(2)], [warning, 'Plate 1: split changed 2 of your print settings: brim_width (0 to 8).']);
  assert.match(folded, /Hardware insert pauses/);
  assert.match(folded, /aria-expanded="false"[^>]*><span>Show the print settings this changed</);
  assert.doesNotMatch(folded, /brim_width/);
  assert.doesNotMatch(html, /style=|\u2014/);
});

test('browser verify_receipt worker and client forward plate selection', async () => {
  const fs = await import('node:fs');
  const workerSrc = fs.readFileSync(new URL('../public/worker.js', import.meta.url), 'utf8');
  const clientSrc = fs.readFileSync(new URL('../src/lib/drawplate.ts', import.meta.url), 'utf8');
  assert.match(workerSrc, /action === 'verify_receipt'[\s\S]*?plate:\s*wantedPlate/);
  assert.match(clientSrc, /'verify_receipt',[\s\S]*?plate:\s*options\.plate/);
});
