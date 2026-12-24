/** What loads when: the engine starts beside the page, the 3D view waits, and a phone never scrolls sideways. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

const WEB = fileURLToPath(new URL('..', import.meta.url));
const source = (file) => fs.readFileSync(path.join(WEB, file), 'utf8');
const { EARLY_ID, engineKey, sampleRequest, startEarlyWorker, takeEarlyWorker } = await import('../src/lib/earlyWorker.ts');

/** A page with a Worker that only writes down what it is sent. */
async function page(t) {
  const before = globalThis.Worker;
  const made = [];
  globalThis.Worker = class {
    sent = [];
    constructor(url) {
      this.url = url;
      made.push(this);
    }
    postMessage(message) { this.sent.push(message); }
    /** What it was asked to do. The engine that follows the first request is no request. */
    get asked() { return this.sent.filter((message) => message.action !== 'engine'); }
    terminate() { this.stopped = true; }
  };
  const client = await import('../src/lib/drawplate.ts?startup=' + encodeURIComponent(t.name));
  t.after(() => {
    client.studioWorker.cancelPending();
    takeEarlyWorker();
    globalThis.Worker = before;
  });
  return { ...client, made };
}
const READY = { data: { type: 'READY', engine: engineKey } };
const answer = (id, n) => ({
  data: {
    id, ok: true, elapsedMs: 1,
    result: { bytes: Uint8Array.of(n), meta: { n }, receipt: { n }, segmentsBuffer: new Float32Array([n]).buffer },
  },
});

test('the check the entry script asked for is the one Studio shows, on one worker', async (t) => {
  const { studioWorker, drawplateWorker, made } = await page(t);
  startEarlyWorker('tpu-spike');
  startEarlyWorker('cold-heat');
  assert.equal(made.length, 1, 'only one early worker');
  assert.deepEqual(made[0].sent, [{ id: EARLY_ID, action: 'check_sample', payload: { sample: 'tpu-spike', preset: 'auto' }, engine: 'follows' }]);
  // All of this happens before the client's code has even arrived.
  made[0].onmessage(READY);
  made[0].onmessage(answer(EARLY_ID, 7));
  // Watch and window.Drawplate have a worker of their own and must not take this one.
  drawplateWorker.showcaseGcode('tpu-spike').catch(() => {});
  assert.equal(made.length, 2);

  const { bytes, data } = await studioWorker.checkSample('tpu-spike');
  assert.equal(made.length, 2, 'Studio took over the early one');
  assert.deepEqual([bytes[0], data.meta.n, data.receipt.n, data.segments[0]], [7, 7, 7, 7]);
  assert.equal(made[0].asked.length, 1, 'nothing was asked twice');

  // "Check again" is a new check, never the old answer.
  const again = studioWorker.checkSample('tpu-spike');
  assert.deepEqual(made[0].asked[1], { id: 1, action: 'check_sample', payload: sampleRequest('tpu-spike') });
  made[0].onmessage(answer(1, 8));
  assert.equal((await again).data.meta.n, 8);
  drawplateWorker.cancelPending();
});

test('an early check of one example is never shown for another', async (t) => {
  const { studioWorker, made } = await page(t);
  startEarlyWorker('tpu-spike');
  made[0].onmessage(READY);
  made[0].onmessage(answer(EARLY_ID, 7));
  const other = studioWorker.checkSample('clean-four-head');
  assert.equal(made[0].asked[1].payload.sample, 'clean-four-head');
  await Promise.resolve();
  made[0].onmessage(answer(1, 9));
  assert.equal((await other).data.meta.n, 9);
});

test('an early worker of another build is refused, and one that broke is replaced', async (t) => {
  const { studioWorker, isUpdateRequired, made } = await page(t);
  startEarlyWorker('tpu-spike');
  made[0].onmessage({ data: { type: 'READY', engine: 'obsolete' } });
  await assert.rejects(studioWorker.checkSample('tpu-spike'), isUpdateRequired);
  assert.equal(made[0].stopped, true);

  startEarlyWorker('tpu-spike');
  made[1].onerror();
  assert.equal(made[1].stopped, true);
  const fresh = studioWorker.checkSample('tpu-spike');
  assert.equal(made.length, 3);
  made[2].onmessage(READY);
  made[2].onmessage(answer(1, 3));
  assert.equal((await fresh).data.meta.n, 3);
});

test('leaving the example before its early answer arrives stops the work', async (t) => {
  const { studioWorker, made } = await page(t);
  startEarlyWorker('tpu-spike');
  const left = studioWorker.checkSample('tpu-spike');
  studioWorker.cancelPending();
  await assert.rejects(left, { name: 'AbortError' });
  assert.equal(made[0].stopped, true);
});

test('one trip gives exactly the answer of two, and fetches the engine once', async (t) => {
  const fetched = [];
  const [realFetch, scope] = [globalThis.fetch, globalThis.self];
  t.after(() => ([globalThis.fetch, globalThis.self] = [realFetch, scope]));
  globalThis.fetch = async (url) => {
    fetched.push(String(url));
    return new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } });
  };
  const replies = [];
  globalThis.self = { postMessage: (m, transfer) => replies.push(structuredClone(m, { transfer })) };
  await import('../public/worker.js?startup');
  const inside = globalThis.self;
  const ask = async (action, payload) => {
    await inside.onmessage({ data: { id: 1, action, payload } });
    const reply = replies.pop();
    assert.equal(reply.ok, true, reply.error);
    return reply.result;
  };
  for (const [sample, verdict] of [['tpu-spike', 'FAIL'], ['clean-four-head', 'PASS']]) {
    const one = await ask('check_sample', sampleRequest(sample));
    const { gcode } = await ask('showcase_gcode', { variant: sample });
    assert.deepEqual(Buffer.from(one.bytes), Buffer.from(gcode));
    const two = await ask('preview_gcode', { bytes: new TextEncoder().encode(gcode), preset: 'auto' });
    assert.equal(one.meta.report.verdict, verdict);
    assert.deepEqual([one.meta, one.receipt], [two.meta, two.receipt]);
    assert.deepEqual(new Uint8Array(one.segmentsBuffer), new Uint8Array(two.segmentsBuffer));
  }
  assert.equal(fetched.length, 1);
  assert.match(fetched[0], /drawplate_wasm_bg\.wasm/);
});

test('three.js is gone: no package, no script and no notice names it', () => {
  const wanted = JSON.parse(source('package.json')),
    lock = JSON.parse(source('package-lock.json'));
  const all = { ...wanted.dependencies, ...wanted.devDependencies };
  assert.deepEqual(Object.keys(wanted.dependencies), ['react', 'react-dom']);
  assert.deepEqual(Object.keys(all).filter((name) => /three/.test(name)), []);
  assert.deepEqual(lock.packages[''].dependencies, wanted.dependencies, 'the lock asks for the same packages');
  assert.deepEqual(lock.packages[''].devDependencies, wanted.devDependencies);

  // Only what a package on the list needs is locked, so nothing three.js brought along is left behind.
  const needed = new Set();
  const need = (name, from) => {
    for (let at = from; ; at = at.slice(0, Math.max(0, at.lastIndexOf('/node_modules/')))) {
      const place = (at ? at + '/' : '') + 'node_modules/' + name;
      const found = lock.packages[place];
      if (found) {
        if (needed.has(place)) return;
        needed.add(place);
        for (const next of Object.keys({ ...found.dependencies, ...found.optionalDependencies, ...found.peerDependencies })) need(next, place);
        return;
      }
      if (!at) return;
    }
  };
  for (const name of Object.keys(all)) need(name, '');
  assert.deepEqual(Object.keys(lock.packages).filter((place) => place && !needed.has(place)), []);

  const files = fs.readdirSync(path.join(WEB, 'src'), { recursive: true }).filter((name) => /\.tsx?$/.test(name));
  assert.ok(files.length > 60);
  for (const name of [...files.map((file) => 'src/' + file), 'vite.config.ts', 'scripts/emit-spa-routes.mjs'])
    assert.doesNotMatch(source(name), /['"`/]three(?:['"`/]|-vendor)|\bTHREE\b/, name);
  for (const notice of ['public/THIRD_PARTY_NOTICES.md', '../THIRD_PARTY_NOTICES.md'])
    assert.doesNotMatch(source(notice), /`three`/, notice);
});

test('the first answer waits for no 3D view and no part behind it, and the plate comes after it', () => {
  const src = path.join(WEB, 'src');
  const seen = new Set();
  /** Follows every import that runs at once. `import type` and `import()` do not. */
  const follow = (file) => {
    if (seen.has(file)) return;
    seen.add(file);
    const text = fs.readFileSync(file, 'utf8');
    for (const [, from] of text.matchAll(/^(?:import|export)\s+(?!type\b)(?:[^;'"]*?\sfrom\s+)?['"]([^'"]+)['"]/gm)) {
      if (!from.startsWith('.')) continue;
      const base = path.resolve(path.dirname(file), from);
      const found = ['', '.ts', '.tsx', '/index.ts', '/index.tsx'].map((end) => base + end).find((name) => fs.statSync(name, { throwIfNoEntry: false })?.isFile());
      if (found && /\.tsx?$/.test(found)) follow(found);
    }
  };
  const reached = (names) => [...seen].map((file) => path.basename(file).replace(/\.tsx?$/, '')).filter((name) => names.includes(name));
  // The loading picture runs during a check, so it counts too.
  for (const start of ['main.tsx', 'pages/WorkbenchPage.tsx', 'components/activityScene.ts']) follow(path.join(src, start));
  assert.ok(seen.size > 40, `followed only ${seen.size} files`);
  assert.deepEqual(
    reached(['ModelBanner', 'ModelSetupBento', 'PrintDetails', 'TechnicalDrawer', 'PrintReceiptCard', 'receiptCard', 'SupportDetail', 'BedMeshPanel', 'ShareCardButton', 'FlightConsole']),
    [], 'each of these is a script of its own',
  );
  for (const start of ['pages/Tools.tsx', 'pages/DevelopersPage.tsx']) follow(path.join(src, start));
  assert.deepEqual(reached(['ToolpathViewport', 'gl', 'studio', 'sketch', 'toolpath']), []);

  const stage = source('src/components/studio/PlateStage.tsx');
  assert.equal(stage.match(/import\('\.\.\/ToolpathViewport'\)/g).length, 1);
  assert.match(stage, /const answered = useAfterPaint\(!checking\);/);
  assert.match(stage, /\(checking \? held : !drawn && answered\) && \(\s*<Viewport/);
});

/** worker.js with an engine of its own. Bindings another test has started would never look at a new one. */
async function freshWorker(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-startup-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, 'pkg'));
  fs.writeFileSync(path.join(dir, 'package.json'), '{"type":"module"}');
  for (const file of ['worker.js', 'pkg/drawplate_wasm.js', 'pkg/drawplate_wasm_bg.wasm'])
    fs.copyFileSync(path.join(WEB, 'public', file), path.join(dir, file));
  await import(pathToFileURL(path.join(dir, 'worker.js')).href);
}

test('the page compiles the engine while the worker starts, and the worker then fetches none', async (t) => {
  const bytes = fs.readFileSync(path.join(WEB, 'public/pkg/drawplate_wasm_bg.wasm'));
  const { made } = await page(t);
  const before = { fetch: globalThis.fetch, self: globalThis.self };
  t.after(() => Object.assign(globalThis, before));
  const fetched = [];
  let arrive;
  globalThis.fetch = (url) => {
    fetched.push(String(url));
    return new Promise((resolve) => (arrive = () => resolve(new Response(bytes, { headers: { 'Content-Type': 'application/wasm' } }))));
  };
  startEarlyWorker('tpu-spike');
  // One turn, no waiting in between: the worker, its task and the download of the engine.
  assert.equal(made.length, 1);
  assert.deepEqual(made[0].sent.map((m) => [m.id, m.action, m.engine]), [[EARLY_ID, 'check_sample', 'follows']]);
  assert.deepEqual(fetched, [`/pkg/drawplate_wasm_bg.wasm?v=${engineKey}`]);

  const replies = [];
  globalThis.self = { postMessage: (m) => replies.push(m) };
  await freshWorker(t);
  const checked = globalThis.self.onmessage({ data: made[0].sent[0] });
  arrive();
  while (made[0].sent.length < 2) await new Promise((done) => setTimeout(done, 1));
  assert.ok(made[0].sent[1].module instanceof WebAssembly.Module);
  // What a real worker gets is a clone.
  await globalThis.self.onmessage({ data: structuredClone(made[0].sent[1]) });
  await checked;
  assert.equal(fetched.length, 1, 'the worker used the engine it was given');
  assert.deepEqual(replies.filter((m) => 'id' in m).map((m) => [m.id, m.ok, m.result.meta.report.verdict]), [[EARLY_ID, true, 'FAIL']]);
});

test('without an engine from the page the worker fetches its own, and an old one is not waited for', async (t) => {
  const { made } = await page(t);
  const before = { fetch: globalThis.fetch, self: globalThis.self };
  t.after(() => Object.assign(globalThis, before));
  globalThis.fetch = async () => new Response('', { status: 404 });
  startEarlyWorker('clean-four-head');
  while (made[0].sent.length < 2) await new Promise((done) => setTimeout(done, 1));
  assert.deepEqual(made[0].sent[1], { action: 'engine', module: undefined });

  const fetched = [], replies = [];
  globalThis.fetch = async (url) => {
    fetched.push(String(url));
    if (fetched.length === 1) throw new TypeError('offline');
    return new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } });
  };
  globalThis.self = { postMessage: (m) => replies.push(m) };
  await freshWorker(t);
  const [asked, empty] = made[0].sent;
  const first = globalThis.self.onmessage({ data: asked });
  await globalThis.self.onmessage({ data: empty });
  await first;
  // The next request says nothing about an engine to come, so it must not wait for one.
  await globalThis.self.onmessage({ data: { id: 1, action: 'check_sample', payload: sampleRequest('clean-four-head') } });
  const answers = replies.filter((m) => 'id' in m);
  assert.deepEqual(answers.map((m) => [m.id, m.ok]), [[EARLY_ID, false], [1, true]]);
  assert.equal(answers[0].engineFailure, true);
  assert.equal(answers[1].result.meta.report.verdict, 'PASS');
  assert.equal(fetched.length, 2);
});

test('the engine starts from a small script of its own, ahead of React', () => {
  const imports = (file) => [...source(file).matchAll(/^import\s[^'"]*['"]([^'"]+)['"]/gm)].map((m) => m[1]);
  assert.deepEqual(imports('src/early.ts'), ['./lib/earlyWorker', './lib/sources']);
  assert.deepEqual(imports('src/lib/earlyWorker.ts'), []);
  assert.equal(imports('src/main.tsx')[0], './early', 'the dev server and the offline copy have no tag for it');
  const config = source('vite.config.ts');
  assert.match(config, /<script type="module" crossorigin src="\$\{src\}" async><\/script>/);
  // The offline packer takes the one tag that ends in its address for the entry.
  const packer = fs.readFileSync(path.join(WEB, '../scripts/build-offline.mjs'), 'utf8');
  assert.ok(packer.includes('"><\\/script>/'), 'the packer still looks for that tag');
});

test('nothing on a page waits behind a Suspense fallback, which React keeps up for 300 ms', () => {
  const src = path.join(WEB, 'src');
  for (const name of fs.readdirSync(src, { recursive: true }).filter((file) => /\.tsx?$/.test(file)))
    assert.doesNotMatch(fs.readFileSync(path.join(src, name), 'utf8'), /<Suspense\b|\blazy\(/, name);
});

const rule = (css, selector) => {
  const at = css.indexOf(`${selector} {`);
  assert.ok(at >= 0, selector);
  return css.slice(at, css.indexOf('}', at));
};

test('on a phone the line about an example wraps, and cannot widen the page', () => {
  const css = source('src/pages/studio.css');
  // Every rule about the name of a demo or a file, on every width.
  const names = [...css.matchAll(/([^{}]*\.switcher-name[^{}]*)\{([^}]*)\}/g)];
  assert.ok(names.length > 0);
  for (const [, , body] of names) assert.doesNotMatch(body, /nowrap|hidden|ellipsis/, 'it is never cut');
  assert.match(rule(css, '.studio-sheet .switcher-name'), /min-width: 0;\s*overflow-wrap: anywhere;/);
  const phone = css.slice(css.indexOf('@media (max-width: 767px)'));
  assert.match(rule(phone, '.studio-sheet .studio-toolbar > *'), /max-width: 100%;/);
  assert.match(rule(phone, '.studio-sheet .switcher .popover-card'), /width: calc\(100vw - 32px\);/);
  // Where a demo came from is a plain sentence of its own, with no class that could cut it.
  assert.match(source('src/components/studio/TechnicalDrawer.tsx'), /\{provenance && <p>\{provenance\}<\/p>\}/);
});

test('an answer is never a tinted box inside a bordered one', () => {
  // On the front page nothing is boxed at all: no tint, no border and no shadow around an idea.
  const landing = source('src/pages/landing.css');
  assert.doesNotMatch(landing, /wash|box-shadow|\bborder(?:-(?:top|right|bottom|left))?:/);
  // The answer in the Studio is not boxed either. Its color is in the word and the drawing.
  const css = source('src/pages/studio.css');
  assert.match(rule(css, '.studio-sheet .answer-head[data-verdict]'), /padding: 0;\s*border-radius: 0;\s*background: none;/);
  assert.match(rule(css, '.studio-sheet .answer-copy > .answer-badge'), /padding: 0;\s*background: none;/);
  assert.match(rule(css, '.studio-sheet .answer-copy > p:not(.answer-badge)'), /padding: 0;\s*border: 0;/);
  for (const [, selector, body] of css.matchAll(/([^{}]*)\{([^{}]*)\}/g))
    if (/\.(?:studio-answer|answer-)/.test(selector))
      assert.doesNotMatch(body, /wash|box-shadow|\bborder(?:-(?:top|right|bottom|left))?: (?!0;)/, selector.trim());
});

test('the answer to a print comes in where the waiting words were, and moves nothing below them', () => {
  const css = source('src/pages/studio.css');
  const waiting = '.studio-sheet .answer-head:has(> .answer-checking + .answer-copy > p)';
  // The badge and the clock each stand in a row of 24px, with nothing around them.
  assert.match(rule(css, '.studio-sheet .answer-copy > .answer-badge'), /min-height: 24px;\s*margin: 0;\s*padding: 0;/);
  assert.match(rule(css, '.studio-sheet .answer-checking:has(+ .answer-copy > p)'), /height: 24px;\s*margin: 0;/);
  // The space under the clock is the space under the badge, on both widths.
  const gap = (from, selector) => /\n\s*gap: (\d+px);/.exec(rule(from, selector))[1];
  const [wide, phone] = [css, css.slice(css.indexOf('@media (max-width: 767px)'))];
  assert.equal(css.split(`${waiting},\n`).length, 3, 'the clock follows the badge on both widths');
  for (const at of [wide, phone]) {
    const list = at.slice(at.indexOf(`${waiting},\n`));
    assert.equal(gap(list, '.studio-sheet .answer-head[data-verdict]'), at === wide ? gap(wide, '.studio-sheet .answer-copy') : '8px');
  }
  assert.match(phone, /\.studio-sheet \.answer-copy,\n\s*\.studio-sheet \.answer-head,\n\s*[^{]*\{\s*gap: 8px;/);
  // The row under the plate has its height before there is a layer to choose.
  assert.match(rule(css, '.studio-sheet .under-plate'), /min-height: 48px;/);
});

test('no corner is fully round, on a button or anywhere else', () => {
  const src = path.join(WEB, 'src');
  for (const name of fs.readdirSync(src, { recursive: true }).filter((file) => file.endsWith('.css')))
    assert.doesNotMatch(fs.readFileSync(path.join(src, name), 'utf8'), /border-radius:\s*(?:999|9999|100)px/, name);
});
