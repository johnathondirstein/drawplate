import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const web = fileURLToPath(new URL('../web/', import.meta.url));

const ENGINE_FILES = ['drawplate_wasm.js', 'drawplate_wasm_bg.wasm'];
const hasEngine = (dir) => ENGINE_FILES.every((name) => fs.existsSync(path.join(dir, name)));

const ENGINE_BUILD = [
  'cargo build --locked --target wasm32-unknown-unknown --profile wasm-release -p drawplate-wasm',
  'wasm-bindgen --target web --out-dir web/public/pkg target/wasm32-unknown-unknown/wasm-release/drawplate_wasm.wasm',
];
const APP_BUILD = '(cd web && npm ci && npm run build)';

/** What to build and how, in plain words. Names no folder on this computer. */
function buildHelp(what, commands) {
  return `${what}. From the drawplate folder, run these, then try again (README.md, Quick Start):\n${commands
    .map((command) => `  ${command}`)
    .join('\n')}`;
}

export const ENGINE_MISSING = buildHelp('The Drawplate engine is not built yet', ENGINE_BUILD);

/** Why the cockpit cannot serve anything useful from this copy yet, or null when it can. */
export function missingBuild() {
  const engine = !hasEngine(engineDirectory());
  const app = !fs.existsSync(path.join(web, 'dist', 'index.html'));
  if (engine && app) return buildHelp('The engine and the web app are not built yet', [...ENGINE_BUILD, APP_BUILD]);
  if (engine) return ENGINE_MISSING;
  return app ? buildHelp('The web app is not built yet', [APP_BUILD]) : null;
}

// An installed browser bundle and the local API must use the same engine.
// In a source checkout the current build lives in public/pkg. A web/pkg
// directory left over from an earlier release must never shadow it.
export function engineDirectory() {
  const bundled = fs.existsSync(path.join(web, 'dist', 'index.html'));
  const paths = bundled ? ['dist/pkg', 'public/pkg', 'pkg'] : ['public/pkg', 'pkg', 'dist/pkg'];
  return paths.map(dir => path.join(web, dir)).find(hasEngine) ?? path.join(web, 'pkg');
}
