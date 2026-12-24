/** The one-file offline copy, packed from a tiny made-up build so no real build is needed. */
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { gunzipSync } from 'node:zlib';
import { compressOffline, expandOffline, outsideLoads, packOffline, withOfflineAddress } from '../../scripts/build-offline.mjs';

const KEY = '0.1.0-test';
const DEPS = '__vite__mapDeps=(i,m=__vite__mapDeps,d=(m.f||(m.f=["assets/Page-b.js","assets/Page-b.css"])))=>i.map(i=>d[i])';
const BUILD = {
  'index.html': `<!doctype html><html lang="en"><head><title>Test</title>
    <meta http-equiv="Content-Security-Policy" content="default-src 'self'" />
    <script type="module" crossorigin src="/assets/index-a.js"></script>
    <link rel="stylesheet" crossorigin href="/assets/index-a.css"></head><body><div id="root"></div></body></html>`,
  'assets/index-a.js': `import{x}from"./vendor-c.js";const ${DEPS};const page=()=>import("./Page-b.js");console.log("</script><b>$&",location.pathname,x,page);`,
  'assets/Page-b.js': 'import{x}from"./vendor-c.js";export const photo="media/photo.jpg";export default x;',
  'assets/vendor-c.js': 'export const x=1;',
  'assets/index-a.css': "@font-face{src:url('/fonts/a.woff2')}",
  'assets/Page-b.css': '.page{color:red}',
  'fonts/a.woff2': 'font',
  'favicon.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
  'media/photo.jpg': 'photo',
  'media/readme-only.jpg': 'a picture for the README',
  'demo/slice.gcode.gz': 'a slice',
  'worker.js': `const WASM_CACHE_KEY = '${KEY}';
    self.ready = (async () => {
      const mod = await import(\`./pkg/${KEY}/drawplate_wasm.js?v=\${WASM_CACHE_KEY}\`);
      const wasmUrl = new URL(\`./pkg/${KEY}/drawplate_wasm_bg.wasm?v=\${WASM_CACHE_KEY}\`, import.meta.url);
      await mod.default({ module_or_path: wasmUrl });
      return [mod.check(), new mod.Handle().name];
    })();`,
  [`pkg/${KEY}/drawplate_wasm.js`]: `let given;
export class Handle { name = 'handle'; }
export function check() { return given; }
async function init({ module_or_path }) {
  const body = module_or_path ?? new URL('x', import.meta.url);
  given = String.fromCharCode(...(body.headers?.get('Content-Type') === 'application/wasm' ? new Uint8Array(await body.arrayBuffer()) : body));
}
export { init as default };
`,
  [`pkg/${KEY}/drawplate_wasm_bg.wasm`]: 'engine bytes',
};

function build(t, changes = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-offline-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  for (const [name, body] of Object.entries({ ...BUILD, ...changes })) {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), body);
  }
  return dir;
}
const block = (html, id) => JSON.parse(new RegExp(`id="${id}">([\\s\\S]*?)</script>`).exec(html)[1]);

test('a plain build of the engine packs, with the home folder name written out', (t) => {
  // What `cargo build` leaves in the engine when nobody remaps the source paths.
  const engine = 'at /Users/someone/.cargo/registry/src/x/serde/lib.rs and /home/ab/.rustup/toolchains/s/lib.rs and C:\\Users\\Some One\\.cargo\\registry\\a.rs';
  const { html } = packOffline(build(t, { [`pkg/${KEY}/drawplate_wasm_bg.wasm`]: engine }));
  const packed = Buffer.from(block(html, 'dp-files')['/engine.wasm'].base64, 'base64').toString('latin1');
  assert.equal(packed.length, engine.length, 'the engine keeps its size, so its offsets still hold');
  assert.doesNotMatch(packed, /someone|Some One|\/ab\/|Users|\/home\//);
  assert.match(packed, /\.cargo\/registry\/src\/x\/serde\/lib\.rs/);
});

test('the offline copy holds every file and its own policy forbids the network', (t) => {
  const { html, scripts, files, bytes, leftOut } = packOffline(build(t));
  assert.deepEqual([scripts, files, bytes], [3, 3, Buffer.byteLength(html)]);
  assert.deepEqual(Object.keys(block(html, 'dp-files')), ['/engine.wasm', '/media/photo.jpg', '/demo/slice.gcode.gz'], 'the built-in slice works without a network');
  assert.deepEqual(leftOut, [{ name: 'readme-only.jpg', bytes: 24 }], 'a picture no page shows is left out, and reported');
  assert.deepEqual(outsideLoads(html), []);
  assert.equal(html.match(/<script\b/g).length, html.match(/<\/script>/g).length, 'app text cannot end a script block');

  const policy = /Content-Security-Policy" content="([^"]+)"/.exec(html)[1];
  assert.match(policy, /^default-src 'none'; /);
  assert.doesNotMatch(policy, /https?:|\*|'self'|unsafe-inline|'unsafe-eval'/);
  const sha = (text) => `'sha256-${createHash('sha256').update(text).digest('base64')}'`;
  assert.ok(policy.includes(sha(/<script>([\s\S]*?)<\/script>/.exec(html)[1])), 'the start-up script is the one allowed');
  assert.ok(policy.includes(sha(/<style>([\s\S]*?)<\/style>/.exec(html)[1])), 'the styles are the ones allowed');
  assert.match(html, /url\(data:font\/woff2;base64,Zm9udA==\)/);

  const { chunks, entry } = block(html, 'dp-code');
  const code = Object.fromEntries(chunks);
  assert.equal(entry, 'index-a.js');
  assert.equal(chunks[0][0], 'vendor-c.js', 'a script comes after everything it imports');
  assert.match(code['index-a.js'], /from"__DP_CHUNK_0__"/);
  assert.match(code['index-a.js'], /__drawplateOffline\.load\("Page-b\.js"\)/);
  assert.ok(code['index-a.js'].includes('"</script><b>$&"'), 'the app text is unchanged');
  assert.ok(code['index-a.js'].startsWith('const{location}=__drawplateOffline;'));
  assert.ok(!code['Page-b.js'].includes('location'));
});

test('CRP-E13: the page address goes in after a script\'s first words, and never over its own names', () => {
  const add = (code) => withOfflineAddress('Page.js', code);
  assert.equal(add('const a=1;'), 'const a=1;');
  assert.equal(
    add('#!/usr/bin/env node\n/* made by a tool; */"use strict";location.reload();'),
    '#!/usr/bin/env node\n/* made by a tool; */"use strict";const{location}=__drawplateOffline;location.reload();',
  );
  assert.equal(
    add('import{x}from"./a.js";history.back(location.hash);'),
    'const{location,history}=__drawplateOffline;import{x}from"./a.js";history.back(location.hash);',
  );
  // The build may give its own variable one of these names. Only the free name is added.
  assert.equal(
    add('const history=[];history.push(location.hash);'),
    'const{location}=__drawplateOffline;const history=[];history.push(location.hash);',
  );
  assert.equal(add('import{b as history}from"./a.js";history();'), 'import{b as history}from"./a.js";history();');
  assert.throws(() => add('location.reload('), /Page\.js is not a script a browser can read/);
});

test('the packed worker starts as a plain script, with the engine inside it', async (t) => {
  // Chrome refuses module workers and page-made addresses on a page opened from disk.
  const { html } = packOffline(build(t));
  const { worker } = block(html, 'dp-code');
  const { base64 } = block(html, 'dp-files')['/engine.wasm'];
  const self = {};
  vm.runInNewContext(worker.split('__DP_WASM__').join(base64), { self, atob, Uint8Array });
  assert.deepEqual([...(await self.ready)], ['engine bytes', 'handle']);
});

test('the compressed copy is smaller, opens to the same page and keeps its policy', async (t) => {
  const engine = 'engine bytes '.repeat(400);
  const { html } = packOffline(build(t, { [`pkg/${KEY}/drawplate_wasm_bg.wasm`]: engine, 'LICENSE-MIT': 'MIT License. '.repeat(80) }));
  const small = compressOffline(html);
  assert.equal(expandOffline(small), html, 'letter for letter');
  assert.equal(compressOffline(html), small, 'the same build gives the same file');
  assert.ok(small.length < html.length * 0.8, `${small.length} of ${html.length}`);

  const files = block(small, 'dp-files');
  assert.deepEqual(Object.keys(files['/engine.wasm']), ['type', 'gzip']);
  assert.deepEqual(Object.keys(files['/LICENSE-MIT']), ['type', 'gzip']);
  assert.deepEqual(files['/media/photo.jpg'], block(html, 'dp-files')['/media/photo.jpg'], 'a picture gains nothing, so it is untouched');
  assert.deepEqual(gunzipSync(Buffer.from(files['/engine.wasm'].gzip, 'base64')).toString(), engine);
  assert.deepEqual(outsideLoads(small), []);
  const policy = (page) => /Content-Security-Policy" content="([^"]+)"/.exec(page)[1];
  assert.equal(policy(small), policy(html));

  // The worker opens the engine while it compiles it.
  const { worker } = JSON.parse(gunzipSync(Buffer.from(block(small, 'dp-code').gzip, 'base64')).toString());
  const self = {};
  vm.runInNewContext(worker.split('__DP_WASM__').join(files['/engine.wasm'].gzip), {
    self, atob, Uint8Array, Blob, Response, DecompressionStream,
  });
  assert.deepEqual([...(await self.ready)], [engine, 'handle']);
});

test('the packer runs when its folder is reached through a symlink', (t) => {
  const repo = fileURLToPath(new URL('../../', import.meta.url));
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-packer-'));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  // A copy with no built web app, so a packer that starts must ask for one.
  fs.mkdirSync(path.join(tmp, 'real', 'scripts'), { recursive: true });
  fs.copyFileSync(path.join(repo, 'scripts/build-offline.mjs'), path.join(tmp, 'real/scripts/build-offline.mjs'));
  fs.symlinkSync(path.join(tmp, 'real'), path.join(tmp, 'link'), 'junction');
  const run = spawnSync(process.execPath, [path.join(tmp, 'link/scripts/build-offline.mjs')], { encoding: 'utf8' });
  assert.equal(run.status, 2, run.stdout + run.stderr);
  assert.match(run.stderr, /Build the web app first/);
});

test('a build with an outside address, a missing script or a personal path is refused', (t) => {
  const refuse = (changes, why) => assert.throws(() => packOffline(build(t, changes)), why);
  refuse({ 'assets/Page-b.js': 'fetch("https://cdn.example.com/x.js")' }, /Unexpected web address.*cdn\.example\.com/);
  refuse({ 'assets/index-a.css': '.a{background:url(https://cdn.example.com/a.png)}' }, /A style loads/);
  refuse({ 'assets/Page-b.js': 'import"./gone.js";' }, /imports gone\.js/);
  refuse({ 'assets/Page-b.js': 'export const photo="media/gone.jpg";' }, /shows media\/gone\.jpg, which is not in the build/);
  refuse({ 'assets/vendor-c.js': 'import"./Page-b.js";export const x=1;' }, /in a circle/);
  refuse({ [`pkg/${KEY}/drawplate_wasm_bg.wasm`]: 'panicked at /Users/someone/src/lib.rs' }, /personal folder path/);
  refuse({ 'worker.js': BUILD['worker.js'] + '\nimport "./more.js";' }, /cannot run from disk/);
  assert.deepEqual(outsideLoads('<img src="https://a.example/x.png"><link href="/y.css">'), ['https://a.example/x.png', '/y.css']);
});
