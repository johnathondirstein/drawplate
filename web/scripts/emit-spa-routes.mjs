import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const distDir = path.resolve(__dirname, '..', 'dist');
const indexPath = path.join(distDir, 'index.html');

if (!fs.existsSync(indexPath)) {
  throw new Error('dist/index.html missing after vite build');
}

const html = fs.readFileSync(indexPath, 'utf8');

/** The page script behind each address. The entry script asks for it only once it runs itself. */
const routes = { app: 'WorkbenchPage', developers: 'DevelopersPage', watch: 'Tools' };
/** Parts that come after the first answer. A page that names one of these would wait for it. */
const later = [
  'ToolpathViewport', 'ModelBanner', 'ModelSetupBento', 'PrintDetails', 'SupportDetail', 'BedMeshPanel', 'ShareCardButton',
];
const assets = path.join(distDir, 'assets');
const scripts = fs.readdirSync(assets).filter((name) => name.endsWith('.js'));
for (const part of later)
  if (!scripts.some((name) => name.startsWith(part + '-'))) throw new Error(`${part} is no longer a script of its own`);

/** A script and everything it cannot start without. */
function needed(name, found = new Set()) {
  if (found.has(name)) return found;
  found.add(name);
  const source = fs.readFileSync(path.join(assets, name), 'utf8');
  for (const [, next] of source.matchAll(/(?:\bfrom|\bimport)\s*"\.\/([^"]+\.js)"/g)) needed(next, found);
  return found;
}

/** The same page, with its own scripts named in it, so they all arrive in one trip. */
function pageFor(route) {
  const own = scripts.filter((name) => name.startsWith(routes[route] + '-'));
  if (own.length !== 1) throw new Error(`Expected one script for /${route}, found ${own.length}`);
  // The early script has `async` after its address, so this is the other one.
  const entry = /<script type="module"[^>]*src="([^"]*\/)[^"/]+\.js"><\/script>/.exec(html);
  if (!entry) throw new Error('No entry script in dist/index.html');
  if (!/src="[^"]*\/early-[^"/]+\.js" async>/.test(html)) throw new Error('No early script in dist/index.html');
  const list = [...needed(own[0])].filter((name) => !html.includes(entry[1] + name));
  const early = list.find((name) => later.some((part) => name.startsWith(part + '-')));
  if (early) throw new Error(`/${route} would fetch ${early} before anyone needs it`);
  const links = list.map((name) => `<link rel="modulepreload" crossorigin href="${entry[1]}${name}">`);
  return html.replace(entry[0], () => [entry[0], ...links].join('\n    '));
}

for (const route of Object.keys(routes)) {
  const dir = path.join(distDir, route);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'index.html'), pageFor(route), 'utf8');
}
fs.writeFileSync(path.join(distDir, '404.html'), html, 'utf8');
console.log(
  'Emitted SPA routes: ' + Object.keys(routes).map((r) => `dist/${r}/index.html`).join(', ') + ' and dist/404.html',
);
