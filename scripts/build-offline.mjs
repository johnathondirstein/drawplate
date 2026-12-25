#!/usr/bin/env node
/**
 * Packs the built web app (`web/dist/`) into one HTML file that works from a USB stick.
 *
 *   npm --prefix web run build
 *   node scripts/build-offline.mjs [output.html]
 *
 * Everything the page loads is inside the file: scripts, styles, fonts, pictures, the worker and
 * the WebAssembly engine. Its Content-Security-Policy starts from `default-src 'none'` and names
 * no web address, so the browser itself refuses any load from the network.
 *
 * Node built-ins only. The output is a build product and does not belong in git.
 */
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { gunzipSync, gzipSync } from 'node:zlib';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const TYPES = {
  '.jpg': 'image/jpeg', '.png': 'image/png', '.svg': 'image/svg+xml', '.webp': 'image/webp',
  '.mp4': 'video/mp4', '.woff2': 'font/woff2', '.wasm': 'application/wasm',
  // The built-in fit gauge: the whole slice, and the drawing of it on the front page.
  '.gz': 'application/gzip', '.bin': 'application/octet-stream',
  // The license texts: two have no ending.
  '': 'text/plain;charset=utf-8', '.md': 'text/plain;charset=utf-8',
};
const LICENSES = ['LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md'];

/** Web addresses that may stay as text. None of them is ever loaded. */
const KNOWN_TEXT = [
  { host: 'www.w3.org', why: 'XML namespace names' },
  { host: 'react.dev', why: 'text inside React error messages' },
  { host: 'github.com', why: 'the project link a person can click' },
  { host: 'drawplate.dirstein.dev', why: 'the public address printed on a share card' },
  { host: '127.0.0.1', why: 'example commands for the local cockpit' },
];

/**
 * Runs first in the page. Kept as a function so that it is linted and read as code.
 * A page opened from a folder has no server paths, so the address after `#` stands in for them.
 */
async function boot() {
  const read = (id) => JSON.parse(document.getElementById(id).textContent);
  const files = read('dp-files');
  let packed = read('dp-code');
  const url = (body, type) => URL.createObjectURL(new Blob([body], { type }));
  const bytes = (base64) => Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  const js = (source) => url(source, 'text/javascript');
  const inflate = (base64) => new Response(new Blob([bytes(base64)]).stream().pipeThrough(new DecompressionStream('gzip')));

  const assets = {};
  const asset = (name) => {
    const file = Object.hasOwn(files, name) ? files[name] : null;
    return file && (assets[name] ??= url(bytes(file.base64), file.type));
  };
  // What was packed smaller is opened before anything can ask for it. The worker opens the engine itself.
  if (packed.gzip) {
    if (typeof DecompressionStream === 'undefined') {
      document.getElementById('root').textContent =
        'This browser is too old for this copy of Drawplate. Update it, or open the file in another browser.';
      return;
    }
    packed = await inflate(packed.gzip).json();
    await Promise.all(Object.entries(files).map(async ([name, file]) => {
      if (file.gzip && name !== '/engine.wasm') assets[name] = url(await inflate(file.gzip).arrayBuffer(), file.type);
    }));
  }
  const { chunks, entry, worker } = packed;
  const local = (value) => (typeof value === 'string' && value.startsWith('/') && asset(value.split(/[?#]/)[0])) || value;

  // Pictures and video are asked for by path. Answer from this file.
  const setAttribute = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (name, value) {
    return setAttribute.call(this, name, name === 'src' || name === 'poster' ? local(value) : value);
  };
  for (const type of [HTMLImageElement, HTMLMediaElement]) {
    const src = Object.getOwnPropertyDescriptor(type.prototype, 'src');
    Object.defineProperty(type.prototype, 'src', { ...src, set(value) { src.set.call(this, local(value)); } });
  }
  const realFetch = globalThis.fetch.bind(globalThis);
  globalThis.fetch = (input, init) => {
    const target = local(typeof input === 'string' ? input : (input?.url ?? String(input)));
    if (/^(blob|data):/.test(target)) return realFetch(target, init);
    // No local server either. This is how a plain website answers, so the app shows its example.
    if (target.startsWith('/') && !target.startsWith('//')) return Promise.resolve(new Response('', { status: 404 }));
    return Promise.reject(new TypeError('This copy of Drawplate works offline.'));
  };

  const RealWorker = globalThis.Worker;
  let workerUrl;
  globalThis.Worker = class extends RealWorker {
    // On a page opened from disk, Chrome refuses a module worker and lets no worker load an address
    // the page made. So this is a classic worker with the engine and its bytes written into it.
    constructor(address) {
      if (!String(address).startsWith('/worker.js')) throw new TypeError('Unknown worker');
      const engine = files['/engine.wasm'];
      workerUrl ??= js(worker.split('__DP_WASM__').join(engine.gzip ?? engine.base64));
      super(workerUrl);
    }
  };

  const page = globalThis.location;
  const past = globalThis.history;
  const parts = () => /^(\/[^?#]*)(\?[^#]*)?(#.*)?$/.exec(page.hash.slice(1)) ?? ['', '/', '', ''];
  const at = (address) => {
    if (address == null) return undefined;
    const [, path, query = ''] = parts();
    return '#' + (address.startsWith('#') ? path + query + address : address);
  };
  const code = {
    location: {
      get pathname() { return parts()[1]; },
      get search() { return parts()[2] ?? ''; },
      get hash() { return parts()[3] ?? ''; },
      get href() { return page.href; },
      get origin() { return page.origin; },
      get protocol() { return page.protocol; },
      get host() { return page.host; },
      get hostname() { return page.hostname; },
      reload: () => page.reload(),
    },
    history: {
      get state() { return past.state; },
      pushState: (state, title, address) => past.pushState(state, title, at(address)),
      replaceState: (state, title, address) => past.replaceState(state, title, at(address)),
    },
    urls: {},
    load: (name) => import(code.urls[name]),
  };
  globalThis.__drawplateOffline = code;

  // The app handles its own links first. This catches the ones a folder address confuses.
  document.addEventListener('click', (event) => {
    const link = event.target instanceof Element && event.target.closest('a[href]');
    if (!link || event.defaultPrevented || link.hasAttribute('download')) return;
    const href = link.getAttribute('href');
    if (href.startsWith('#')) {
      event.preventDefault();
      document.getElementById(href.slice(1))?.scrollIntoView();
    } else if (href.startsWith('/') && !href.startsWith('//')) {
      event.preventDefault();
      // The license texts are in this file too, and open beside the app.
      const text = asset(href);
      if (text) return void globalThis.open(text, '_blank');
      past.pushState(null, '', at(href));
      dispatchEvent(new PopStateEvent('popstate', { state: null }));
    }
  });

  for (const [name, source] of chunks)
    code.urls[name] = js(source.replace(/__DP_CHUNK_(\d+)__/g, (_, i) => code.urls[chunks[i][0]]));
  code.load(entry);
}

/** In the worker: the engine's bytes, or an answer that unpacks them while they compile. */
function engineBytes(base64) {
  const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  if (bytes[0] !== 0x1f || bytes[1] !== 0x8b) return bytes;
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
  return new Response(stream, { headers: { 'Content-Type': 'application/wasm' } });
}

const sha = (text) =>`'sha256-${createHash('sha256').update(text).digest('base64')}'`;
/** JSON for a `<script>` data block. No `<` can end the block early. */
const block = (id, value) =>
  `<script type="application/json" id="${id}">${JSON.stringify(value).replace(/</g, '\\u003c')}</script>`;

function one(text, pattern, what) {
  const found = [...text.matchAll(new RegExp(pattern, pattern.flags.includes('g') ? pattern.flags : pattern.flags + 'g'))];
  if (found.length !== 1) throw new Error(`Expected one ${what}, found ${found.length}. The build output changed.`);
  return found[0];
}

/** The engine's JavaScript bindings, turned from a module into one constant. */
function engineAsCode(module) {
  const names = [...module.matchAll(/^export (?:async )?(?:function|class) (\w+)/gm)].map((m) => m[1]);
  const list = one(module, /^export \{([^}]*)\};?\s*$/m, 'export list');
  const listed = list[1].split(',').map((item) => item.trim()).filter(Boolean)
    .map((item) => item.split(/\s+as\s+/)).map(([from, to = from]) => `${to}:${from}`);
  const body = module
    .replace(list[0], '')
    .replace(/^export (?=(?:async )?(?:function|class) )/gm, '')
    // Only used to guess an address when none is given. The worker always gives the bytes.
    .replace(/\bimport\.meta\.url\b/g, 'undefined');
  return `const drawplateEngine=(()=>{${body}\nreturn{${[...names, ...listed].join(',')}}})();\n`;
}

/** Every address in the page that a browser would fetch, by any tag, style or script import. */
export function outsideLoads(html) {
  const markup = html.replace(/(<script\b[^>]*>)[\s\S]*?(<\/script>)/g, '$1$2').replace(/(<style\b[^>]*>)[\s\S]*?(<\/style>)/g, '$1$2');
  const styles = [...html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join('\n');
  const found = [];
  for (const [, address] of markup.matchAll(/\s(?:src|href|poster|srcset|action|data)\s*=\s*["']?([^"'\s>]+)/gi)) found.push(address);
  for (const [, address] of styles.matchAll(/url\(\s*["']?([^"')]+)/gi)) found.push(address);
  for (const [, address] of styles.matchAll(/@import\s+["']([^"']+)/gi)) found.push(address);
  return found.filter((address) => !/^(data:|blob:|#)/.test(address));
}

/**
 * A plain `cargo build` writes the builder's home folder into the engine, inside the paths of the
 * libraries it compiled. Those paths only show up in crash messages. The folder name is written out
 * with the same number of bytes, so the engine is otherwise unchanged. Other personal paths stay, and
 * are refused below.
 */
export function withoutHomeFolder(engine) {
  const home = /([/\\])(?:Users|home)[/\\][^/\\\x00-\x1f"]{1,64}(?=[/\\]\.(?:cargo|rustup)[/\\])/g;
  const text = engine.toString('latin1').replace(home, (found, slash) => (slash + 'build').padEnd(found.length, '_'));
  return Buffer.from(text, 'latin1');
}

/** Whether Node's own parser takes this text as a module. Nothing in it runs. */
function moduleProblem(code) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-parse-'));
  try {
    const file = path.join(dir, 'chunk.mjs');
    fs.writeFileSync(file, code);
    const run = spawnSync(process.execPath, ['--check', file], { encoding: 'utf8' });
    if (run.error) throw run.error;
    return run.status === 0 ? null : (/^\w*Error: .*$/m.exec(run.stderr)?.[0] ?? 'the parser gave no reason');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

/** What has to stay first in a script: a hashbang line, comments, and directives such as "use strict". */
const PROLOGUE = /^(?:#![^\r\n]*)?(?:\s+|\/\/[^\r\n]*|\/\*[\s\S]*?\*\/|(?:'(?:[^'\\\r\n]|\\.)*'|"(?:[^"\\\r\n]|\\.)*")\s*;)*/;

/**
 * Gives a script the page's own `location` and `history`, which read the address after `#`. A script
 * that already has something of its own under one of these names keeps it, because a second
 * declaration would stop the whole script. The result is parsed before it is packed.
 */
export function withOfflineAddress(name, code) {
  const used = ['location', 'history'].filter((word) => new RegExp(`\\b${word}\\b`).test(code));
  if (!used.length) return code;
  const at = PROLOGUE.exec(code)[0].length;
  const add = (words) => (words.length ? `${code.slice(0, at)}const{${words.join(',')}}=__drawplateOffline;${code.slice(at)}` : code);
  if (!moduleProblem(add(used))) return add(used);
  const free = used.filter((word) => !moduleProblem(add([word])));
  const problem = moduleProblem(add(free));
  if (problem) throw new Error(`${name} is not a script a browser can read: ${problem}`);
  return add(free);
}

export function packOffline(dist) {
  const file = (rel) => fs.readFileSync(path.join(dist, rel));
  const text = (rel) => file(rel).toString('utf8');
  const page = text('index.html');

  // Code. Static imports become numbered slots, filled in the page once each part has an address.
  const names = fs.readdirSync(path.join(dist, 'assets')).filter((n) => n.endsWith('.js')).sort();
  const source = Object.fromEntries(names.map((n) => [n, text('assets/' + n)]));
  const uses = (n) => [...source[n].matchAll(/(?:\bfrom|\bimport)\s*"\.\/([^"]+\.js)"/g)].map((m) => m[1]);
  const order = [];
  const visit = (n, trail) => {
    if (order.includes(n)) return;
    if (!source[n]) throw new Error(`${trail.at(-1)} imports ${n}, which is not in the build.`);
    if (trail.includes(n)) throw new Error(`Scripts import each other in a circle: ${[...trail, n].join(' > ')}`);
    for (const next of uses(n)) visit(next, [...trail, n]);
    order.push(n);
  };
  names.forEach((n) => visit(n, []));
  const slot = (n) => `__DP_CHUNK_${order.indexOf(n)}__`;
  const chunks = order.map((n) => {
    const code = source[n]
      .replace(/(\bfrom|\bimport)(\s*)"\.\/([^"]+\.js)"/g, (_, word, gap, to) => `${word}${gap}"${slot(to)}"`)
      .replace(/\bimport\(\s*"\.\/([^"]+\.js)"\s*\)/g, (_, to) => {
        if (!source[to]) throw new Error(`${n} loads ${to}, which is not in the build.`);
        return `__drawplateOffline.load(${JSON.stringify(to)})`;
      })
      // The styles are already in the page, so there is nothing to fetch ahead of a script.
      .replace(/__vite__mapDeps=\(i,m=__vite__mapDeps,d=\(m\.f\|\|\(m\.f=\[[^\]]*\]\)\)\)=>i\.map\(i=>d\[i\]\)/g, () => '__vite__mapDeps=()=>[]');
    if (/["'`]\.\/[^"'`]+\.js["'`]|m\.f=\[/.test(code)) throw new Error(`${n} still loads a script by its path.`);
    return [n, withOfflineAddress(n, code)];
  });

  const engine = one(text('worker.js'), /WASM_CACHE_KEY = '([^']+)'/, 'engine key')[1];
  let worker = text('worker.js');
  const load = one(worker, /await import\(`[^`]*drawplate_wasm\.js[^`]*`\)/, 'engine import')[0];
  const wasm = one(worker, /new URL\(`[^`]*drawplate_wasm_bg\.wasm[^`]*`, import\.meta\.url\)/, 'engine address')[0];
  worker = "'use strict';" + engineAsCode(text(`pkg/${engine}/drawplate_wasm.js`)) + worker
    .replace(load, () => 'drawplateEngine')
    .replace(wasm, () => `(${engineBytes})('__DP_WASM__')`);
  if (/^\s*(import|export)\b|\bimport\s*[(.]/m.test(worker)) throw new Error('The worker still loads a script, so it cannot run from disk.');

  const stored = (rel, clean = (body) => body) => {
    const type = TYPES[path.extname(rel)];
    if (!type) throw new Error(`No known type for ${rel}.`);
    const body = clean(file(rel));
    if (/\/Users\/|\/home\/[A-Za-z0-9_-]|[A-Za-z]:\\Users\\/.test(body.toString('latin1'))) {
      throw new Error(
        `A personal folder path is in ${rel}. If this is the engine, rebuild it with ` +
          'RUSTFLAGS="--remap-path-prefix=$HOME=/build" and then rebuild the web app.',
      );
    }
    return { type, base64: body.toString('base64') };
  };
  // A picture no script or style names can never be shown, so it stays out. The README and the docs use some.
  const styled = fs.readdirSync(path.join(dist, 'assets')).filter((n) => n.endsWith('.css')).map((n) => text('assets/' + n));
  const words = [page, ...Object.values(source), ...styled].join('\n');
  const every = fs.existsSync(path.join(dist, 'media')) ? fs.readdirSync(path.join(dist, 'media')).sort() : [];
  const media = every.filter((n) => words.includes('media/' + n));
  const leftOut = every.filter((n) => !media.includes(n)).map((n) => ({ name: n, bytes: file('media/' + n).length }));
  // And one a script names must be there, or the page shows a broken picture with no network to blame.
  for (const [, n] of words.matchAll(/["'`/]media\/([\w.-]+\.\w+)/g))
    if (!every.includes(n)) throw new Error(`A page shows media/${n}, which is not in the build.`);
  // The built-in slice is asked for by an address put together in the page, so its folder comes whole.
  const demo = fs.existsSync(path.join(dist, 'demo')) ? fs.readdirSync(path.join(dist, 'demo')).sort() : [];
  const files = {
    '/engine.wasm': stored(`pkg/${engine}/drawplate_wasm_bg.wasm`, withoutHomeFolder),
    ...Object.fromEntries(media.map((n) => ['/media/' + n, stored('media/' + n)])),
    ...Object.fromEntries(demo.map((n) => ['/demo/' + n, stored('demo/' + n)])),
    ...Object.fromEntries(LICENSES.filter((n) => fs.existsSync(path.join(dist, n))).map((n) => ['/' + n, stored(n)])),
  };

  // Styles. The entry's own sheet comes first, as it does in the normal build.
  const entry = one(page, /<script type="module"[^>]*src="[^"]*\/([^"/]+\.js)"><\/script>/, 'entry script')[1];
  const first = [...page.matchAll(/<link rel="stylesheet"[^>]*href="[^"]*\/([^"/]+\.css)"/g)].map((m) => m[1]);
  const sheets = fs.readdirSync(path.join(dist, 'assets')).filter((n) => n.endsWith('.css')).sort();
  const css = [...first, ...sheets.filter((n) => !first.includes(n))]
    .map((n) => text('assets/' + n))
    .join('\n')
    .replace(/url\(\s*(["']?)(?!data:|#)([^"')]+)\1\s*\)/g, (_, _quote, address) => {
      if (!address.startsWith('/') || address.startsWith('//')) throw new Error(`A style loads ${address}.`);
      const { type, base64 } = stored(address.slice(1));
      return `url(data:${type};base64,${base64})`;
    });
  if (/<\/style/i.test(css)) throw new Error('A style would end its own block.');

  const script = `(${boot})()`;
  if (/<\/script/i.test(script)) throw new Error('The start-up script would end its own block.');
  const policy = [
    "default-src 'none'", `script-src ${sha(script)} blob: 'wasm-unsafe-eval'`, `style-src ${sha(css)}`,
    'img-src data: blob:', 'media-src data: blob:', 'font-src data:', 'connect-src data: blob:', 'worker-src blob:',
    "base-uri 'none'", "form-action 'none'",
  ].join('; ');

  const icon = stored('favicon.svg');
  const title = one(page, /<title>[^<]*<\/title>/, 'title')[0];
  const about = /<meta\s+name="description"[\s\S]*?\/?>/.exec(page)?.[0] ?? '';
  const html = `<!doctype html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="${policy}">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
${about}
<link rel="icon" type="${icon.type}" href="data:${icon.type};base64,${icon.base64}">
${title}
<style>${css}</style>
</head>
<body>
<div id="root"></div>
<noscript>Drawplate needs JavaScript to check your file. Nothing is sent anywhere.</noscript>
${block('dp-code', { entry, chunks, worker })}
${block('dp-files', files)}
<script>${script}</script>
</body>
</html>
`;

  const loads = outsideLoads(html);
  if (loads.length) throw new Error(`The page would load ${loads.join(', ')}.`);
  if (/https?:|wss?:|\*/.test(policy)) throw new Error('The security policy names a web address.');
  if (/\/Users\/|\/home\/[A-Za-z0-9_-]|[A-Za-z]:\\+Users/.test(html)) throw new Error('A personal folder path is in the build.');
  const addresses = {};
  for (const [, host] of html.matchAll(/(?:https?|wss?):\/\/([a-zA-Z0-9.-]+)/g)) addresses[host] = (addresses[host] ?? 0) + 1;
  const unknown = Object.keys(addresses).filter((host) => !KNOWN_TEXT.some((k) => k.host === host));
  if (unknown.length) throw new Error(`Unexpected web address in the build: ${unknown.join(', ')}.`);
  return { html, engine, bytes: Buffer.byteLength(html), scripts: order.length, files: Object.keys(files).length, leftOut, addresses };
}

const dataBlock = (id) => new RegExp(`(<script type="application/json" id="${id}">)([\\s\\S]*?)(?=</script>)`);
/** Level 9, with no time or system name inside, so the same build always gives the same file. */
const pack = (body) => gzipSync(body, { level: 9 }).toString('base64');

/** The page as it was before `compressOffline`, worked out from the packed page alone. */
export function expandOffline(html) {
  const open = (base64) => gunzipSync(Buffer.from(base64, 'base64'));
  const put = (page, id, change) =>
    page.replace(dataBlock(id), (_, tag, text) => tag + JSON.stringify(change(JSON.parse(text))).replace(/</g, '\\u003c'));
  const code = put(html, 'dp-code', (value) => (value.gzip ? JSON.parse(open(value.gzip).toString('utf8')) : value));
  return put(code, 'dp-files', (files) => Object.fromEntries(Object.entries(files).map(([name, { type, base64, gzip }]) =>
    [name, { type, base64: gzip ? open(gzip).toString('base64') : base64 }])));
}

/**
 * The same page with its scripts, its engine and its license texts gzipped inside. Pictures and
 * video are already packed as tightly as they go, so they stay as they are. The result is opened again
 * here and has to match the page it came from, letter for letter, before anyone gets it.
 */
export function compressOffline(html) {
  const swap = (page, id, change) =>
    page.replace(dataBlock(id), (_, tag, text) => tag + JSON.stringify(change(text)).replace(/</g, '\\u003c'));
  const small = swap(
    swap(html, 'dp-code', (text) => ({ gzip: pack(JSON.stringify(JSON.parse(text))) })),
    'dp-files',
    (text) => Object.fromEntries(Object.entries(JSON.parse(text)).map(([name, { type, base64 }]) => {
      const gzip = pack(Buffer.from(base64, 'base64'));
      return [name, gzip.length < base64.length * 0.9 ? { type, gzip } : { type, base64 }];
    })),
  );
  if (expandOffline(small) !== html) throw new Error('The compressed copy does not open to the same page.');
  return small;
}

/** True when Node was asked to run this file, also when its folder was reached through a symlink. */
function startedHere() {
  try {
    return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (startedHere()) {
  const out = path.resolve(process.argv[2] ?? path.join(ROOT, 'scratch/drawplate-offline.html'));
  if (!fs.existsSync(path.join(ROOT, 'web/dist/index.html'))) {
    console.error('Build the web app first: npm --prefix web run build');
    process.exit(2);
  }
  const { html, ...report } = packOffline(path.join(ROOT, 'web/dist'));
  const small = compressOffline(html);
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, small);
  console.log(`Wrote ${path.relative(ROOT, out)}: ${Buffer.byteLength(small)} bytes, engine ${report.engine}`);
  console.log(`  ${report.bytes} bytes before compression. It opens to exactly the same page.`);
  console.log(`  ${report.scripts} scripts, ${report.files} files and the worker are inside. Loads from outside: 0.`);
  for (const { name, bytes } of report.leftOut) console.log(`  Left out, no page shows it: media/${name} (${bytes} bytes)`);
  for (const [host, count] of Object.entries(report.addresses))
    console.log(`  Text only, never loaded: ${host} (${count}), ${KNOWN_TEXT.find((k) => k.host === host).why}`);
}
