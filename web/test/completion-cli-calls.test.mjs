/** The command lines the developer page prints must run on the file that was dropped. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { zipOf } from '../../cockpit/test/orca-fixture.mjs';

const WEB = fileURLToPath(new URL('..', import.meta.url));
let vite;
let engine;
before(async () => {
  const { createServer } = await import('vite');
  [vite, engine] = await Promise.all([
    createServer({
      root: WEB, appType: 'custom', logLevel: 'silent',
      server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
    }),
    import('../public/pkg/drawplate_wasm.js'),
  ]);
  await engine.default({ module_or_path: fs.readFileSync(path.join(WEB, 'public/pkg/drawplate_wasm_bg.wasm')) });
});
after(() => vite.close());

/** The page's own client, with worker.js answering in this thread. */
async function pageWorker(t) {
  const replies = [];
  const realFetch = globalThis.fetch;
  const scope = globalThis.self;
  t.after(() => ([globalThis.fetch, globalThis.self] = [realFetch, scope]));
  globalThis.fetch = async (url, init) =>
    String(url).startsWith('file:')
      ? new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } })
      : realFetch(url, init);
  globalThis.self = { postMessage: (m, transfer) => replies.push(structuredClone(m, { transfer })) };
  await import('../public/worker.js?' + encodeURIComponent(t.name));
  const inside = globalThis.self;
  const { drawplateWorker } = await vite.ssrLoadModule('/src/lib/drawplate.ts');
  drawplateWorker.worker = {
    postMessage({ id, action, payload }) {
      const call = drawplateWorker.pending.get(id);
      drawplateWorker.pending.delete(id);
      inside.onmessage({ data: { id: 1, action, payload } }).then(() => {
        const reply = replies.pop();
        if (reply.ok) call.resolve({ ok: true, elapsedMs: 0, result: reply.result });
        else call.reject(new Error(reply.error));
      });
    },
  };
}

const project = (nozzleMm) => {
  const handle = engine.convert_and_inspect_3mf(engine.generate_showcase_3mf(), JSON.stringify({ nozzleMm, renderXray: false }));
  try {
    return handle.take3mfBytes();
  } finally {
    handle.free();
  }
};
const MODEL =
  '<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="20"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="1" v2="2" v3="3"/><triangle v1="0" v2="3" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>';
const bare = (sizes) => zipOf({
  '3D/3dmodel.model': MODEL,
  ...(sizes ? { 'Metadata/project_settings.config': JSON.stringify({ nozzle_diameter: sizes }) } : {}),
});

test('every printed convert call names the nozzle the project was saved with', async (t) => {
  await pageWorker(t);
  const { inspectFile, waysFor } = await vite.ssrLoadModule('/src/lib/fileCalls.ts');
  const commands = async (bytes) => {
    const answer = await inspectFile(new File([bytes], 'part.3mf'));
    const ways = waysFor('part.3mf', answer);
    // The assistant and website calls ask for the same nozzle as the page used.
    for (const way of ways.slice(0, 2)) assert.match(way.code, new RegExp(`"nozzleMm": ?${answer.nozzle.mm}\\b`), way.name);
    return ways.filter((way) => way.code.includes('drawplate convert'));
  };
  for (const [what, bytes] of [
    ['a 0.4 mm project', project(0.4)],
    ['no size named', bare()],
    ['0.4 and 0.6 mm heads', bare(['0.4', '0.6'])],
  ]) {
    const ways = await commands(bytes);
    assert.deepEqual(ways.map((way) => way.name), ['Command line', 'GitHub Actions'], what);
    for (const way of ways) assert.match(way.code, /--nozzle 0\.4 --polymers/, what);
  }
  const six = await commands(project(0.6));
  assert.deepEqual(six.map((way) => way.name), ['Command line', 'GitHub Actions']);
  for (const way of six) {
    assert.match(way.code, /--nozzle 0\.6 --polymers/);
    assert.equal(way.note, undefined, 'the command and the page make the same file');
  }
  // The command line converts for 0.4 or 0.6 mm only, so there is no command to offer.
  assert.deepEqual(await commands(bare(['0.2'])), []);
});

/** A sliced archive whose directory says its plate unpacks to `declared` bytes. */
function claims(declared) {
  // Three MB that do not pack, so the engine cannot call it a decompression bomb.
  const zip = Buffer.from(zipOf({
    'Metadata/plate_1.gcode': 'G28\n',
    'Metadata/noise.bin': Buffer.alloc(3 * 1024 * 1024, 7),
  }));
  const at = zip.indexOf('Metadata/plate_1.gcode', zip.lastIndexOf('PK\x01\x02') - 200) - 46;
  assert.equal(zip.readUInt32LE(at), 0x02014b50);
  zip.writeUInt32LE(declared, at + 24);
  return new Uint8Array(zip);
}

test('a print this page has no room for is sent to the command line, not called broken', async (t) => {
  await pageWorker(t);
  const page = await vite.ssrLoadModule('/src/lib/drawplate.ts');
  const { drawplateWorker, readFailure, refuseLarge, LARGE_FILE, MOST_FILE_BYTES } = page;
  const rust = fs.readFileSync(new URL('../../crates/drawplate-3mf/src/zip.rs', import.meta.url), 'utf8');
  assert.equal(Number(rust.match(/MOST_IN_BROWSER: usize = (\d+) \* MB/)[1]) * 1024 ** 2, MOST_FILE_BYTES);

  // The archive route: the engine's own words, over and under the limit.
  const extract = (declared) =>
    drawplateWorker.extractPlate(claims(declared), 'Metadata/plate_1.gcode').then(() => undefined, (err) => err);
  const over = await extract(MOST_FILE_BYTES + 1);
  assert.match(over.message, /^This file is too large to check here: it holds 257 MB and the limit is 256 MB\./);
  assert.equal(readFailure(over), 'large');
  assert.equal(await extract(4), undefined);
  // A damaged file is still a damaged file.
  assert.equal(readFailure(await extract(5)), 'file');

  // Before reading: a file this size is never pulled into memory.
  const huge = { name: 'big.gcode', size: MOST_FILE_BYTES + 1, arrayBuffer: () => assert.fail('read') };
  assert.doesNotThrow(() => refuseLarge(MOST_FILE_BYTES));
  const { inspectFile } = await vite.ssrLoadModule('/src/lib/fileCalls.ts');
  const refused = await inspectFile(huge).then(() => undefined, (err) => err);
  assert.equal(refused.message, LARGE_FILE);
  assert.equal(readFailure(refused), 'large');
  assert.match(LARGE_FILE, /command line/);

  // The engine running out of memory on a large file is not "try again".
  const { EngineStopped, EngineFailure } = page;
  assert.equal(readFailure(new EngineStopped('The file checker stopped.'), 100 * 1024 ** 2), 'large');
  assert.equal(readFailure(new RangeError('Array buffer allocation failed'), 100 * 1024 ** 2), 'large');
  assert.equal(readFailure(new EngineStopped('The file checker stopped.'), 1024), 'engine');
  assert.equal(readFailure(new EngineFailure('It could not start.'), 100 * 1024 ** 2), 'engine');
});

test('a large print says the check did not finish, with one command to copy', async () => {
  const { choose } = await vite.ssrLoadModule('/src/components/studio/PrimaryActionBar.tsx');
  const { BADGES } = await vite.ssrLoadModule('/src/components/studio/verdictState.ts');
  const command = "./target/release/drawplate verify 'big one.gcode.3mf'";
  const { main, second } = choose({ kind: 'large', command }, () => {});
  assert.equal(main.copy, command);
  assert.equal(second.label, 'Open another file');
  assert.equal(BADGES.incomplete, 'Check not finished');
  const studio = fs.readFileSync(path.join(WEB, 'src/pages/WorkbenchPage.tsx'), 'utf8');
  assert.match(studio, /TOO_LARGE = \{ state: 'incomplete'/);
  assert.equal(studio.match(/\{\.\.\.TOO_LARGE\}/g).length, 2);
});
