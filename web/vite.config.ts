import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { SITE_URL } from './src/lib/basics.ts';

// All three built entry points refer to the same actual worker, bindings and
// verifier bytes. A new engine cannot reuse a previous build's module URL.
const loaders = ['worker.js', 'sdk/drawplate.js'];
const runtime = ['pkg/drawplate_wasm.js', 'pkg/drawplate_wasm_bg.wasm'];
const api = '0.1.0-v14';
function engineBuild() {
  const hash = createHash('sha256');
  for (const file of [...loaders, ...runtime]) {
    hash.update(readFileSync(new URL('./public/' + file, import.meta.url)));
  }
  return api + '-' + hash.digest('hex').slice(0, 16);
}

export default defineConfig(({ command }) => {
  // Where a built page says it lives, for the links it puts on a share card.
  if (command === 'build') process.env.VITE_PUBLIC_SITE_URL ||= SITE_URL;
  const key = command === 'build' ? engineBuild() : api;
  return {
    base: process.env.VITE_BASE || '/',
    define: { __DRAWPLATE_ENGINE__: JSON.stringify(key) },
    plugins: [react(), tailwindcss(), {
      name: 'drawplate-engine-version',
      apply: 'build',
      writeBundle({ dir }) {
        if (!dir || key !== engineBuild()) throw new Error('Verifier changed during build');
        // Query strings alone can request a newer binary through old bindings
        // after a deployment. Keep the direct /pkg API and pin both loaders to
        // one immutable pair. If retired, the old download fails closed.
        mkdirSync(resolve(dir, 'pkg', key), { recursive: true });
        for (const name of runtime) {
          const original = resolve(dir, name);
          if (!readFileSync(original).equals(readFileSync(new URL('./public/' + name, import.meta.url))))
            throw new Error('Verifier changed while copying ' + name);
          copyFileSync(original, resolve(dir, name.replace('pkg/', 'pkg/' + key + '/')));
        }
        for (const name of loaders) {
          const file = resolve(dir, name);
          const source = readFileSync(file, 'utf8');
          const declaration = `const WASM_CACHE_KEY = '${api}';`;
          if (!source.includes(declaration)) throw new Error(`Mismatched engine loader in ${name}`);
          if (runtime.some((path) => !source.includes('/' + path)))
            throw new Error('Missing verifier runtime in ' + name);
          writeFileSync(file, source
            .replace(declaration, `const WASM_CACHE_KEY = '${key}';`)
            .replaceAll('/pkg/drawplate_wasm', '/pkg/' + key + '/drawplate_wasm'));
        }
      },
    }, {
      // Every page asks for early.ts first. `async` lets it run the moment it arrives, before the page's
      // other scripts. It stands last in the tag, because scripts/build-offline.mjs takes the one script
      // tag that ends in its address for the entry.
      name: 'drawplate-early',
      apply: 'build',
      transformIndexHtml: {
        order: 'post',
        handler(html, { bundle }) {
          const early = Object.values(bundle ?? {}).find((part) => part.type === 'chunk' && part.isEntry && part.name === 'early');
          const icon = '<link rel="icon"';
          if (!early || !html.includes(icon)) throw new Error('No place for the early script');
          const src = (process.env.VITE_BASE || '/') + early.fileName;
          return html.replace(icon, () => `<script type="module" crossorigin src="${src}" async></script>\n    ${icon}`);
        },
      },
    }],
    build: {
      target: 'es2022',
      sourcemap: false,
      rollupOptions: {
        input: {
          index: fileURLToPath(new URL('./index.html', import.meta.url)),
          early: fileURLToPath(new URL('./src/early.ts', import.meta.url)),
        },
        output: {
          manualChunks(id) {
            if (/node_modules\/(react|react-dom|scheduler)\//.test(id)) return 'react-vendor';
          },
        },
      },
    },
    worker: {
      format: 'es',
    },
  };
});
