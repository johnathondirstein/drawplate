import assert from 'node:assert/strict';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';
import { solveHeads } from '../src/lib/headSolver.ts';
import { findResidue } from '../src/lib/peel.ts';
import { moveTower } from '../src/lib/towerSurgeon.ts';

const root = new URL('../', import.meta.url);
const WEB = fileURLToPath(root);

let vite;
before(async () => {
  const { createServer } = await import('vite');
  vite = await createServer({
    root: WEB,
    appType: 'custom',
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
});
after(async () => {
  await vite?.close();
});

test('solveHeads handles partial live arrays (< 4 heads) and JSON null temp/nozzle fields on RFID spools', () => {
  const reqs = [
    {
      toolIndex: 0,
      used: true,
      material: 'PLA',
      nozzleMm: null,
      firstLayerTempC: null,
      minTempC: 210,
      maxTempC: null,
    },
  ];
  const live = [
    {
      head: 2,
      filamentDetected: true,
      feedState: 'loaded',
      disableAuto: false,
      material: 'PLA',
      subType: 'Matte',
      nozzleMm: 0.4,
      rfidPresent: true,
      rfidHotendMinC: 190,
      rfidHotendMaxC: 230,
    },
  ];
  const solved = solveHeads(reqs, live);
  assert.equal(solved.feasibleCount > 0, true, 'must find Head 2 without throwing or coercing null < 190');
  assert.match(solved.summary, /Swap T0 and T1/);
});

test('later() does not poison future loads after a transient dynamic-import failure', async () => {
  const { later } = await vite.ssrLoadModule('/src/lib/later.tsx');
  const Fallback = () => null;
  const Loaded = () => null;
  let attempts = 0;
  const LazyPart = later(async () => {
    attempts += 1;
    if (attempts === 1) throw new Error('Wi-Fi dropped mid-navigation');
    return Loaded;
  }, Fallback);

  const first = await LazyPart.load();
  assert.equal(first, Fallback, 'first load falls back cleanly without throwing');
  const second = await LazyPart.load();
  assert.equal(second, Loaded, 'subsequent load retries and recovers instead of staying stuck on Fallback');
  assert.equal(attempts, 2);
});

test('findResidue enforces inset >= 1 on tiny < 20 px crops without out-of-bounds indexing', () => {
  const width = 8;
  const height = 8;
  const data = new Uint8ClampedArray(width * height * 4);
  for (let i = 0; i < width * height; i += 1) {
    data[i * 4] = 240;
    data[i * 4 + 1] = 110;
    data[i * 4 + 2] = 20;
    data[i * 4 + 3] = 255;
  }
  const res = findResidue({ width, height, data }, '#FF6A00');
  assert.equal(res.mask.length, width * height);
  // Border pixels must remain 0 because inset >= 1.
  for (let x = 0; x < width; x += 1) {
    assert.equal(res.mask[x], 0);
    assert.equal(res.mask[(height - 1) * width + x], 0);
  }
});

test('moveTower forwards caller CheckOptions (such as allowFullBed) so receiptId matches', async () => {
  const engine = await import('../public/pkg/drawplate_wasm.js');
  engine.initSync({ module: fs.readFileSync(new URL('public/pkg/drawplate_wasm_bg.wasm', root)) });
  const gcode = new Uint8Array(gunzipSync(fs.readFileSync(new URL('public/demo/fit-gauge.gcode.gz', root))));

  const previewWithOpts = (bytes, opts) => {
    const p = engine.extract_gcode_preview_bytes(bytes, JSON.stringify(opts));
    try {
      return {
        meta: JSON.parse(p.metadataJson()),
        receipt: JSON.parse(p.receiptJson()),
      };
    } finally {
      p.free();
    }
  };
  const customOpts = { preset: 'auto', allowFullBed: true };
  const initial = previewWithOpts(gcode, customOpts);
  const worker = {
    inspectSliced: async () => { throw new Error('loose gcode'); },
    extractPlate: async () => gcode,
    previewGcode: async (bytes, opts) => previewWithOpts(bytes, opts),
  };

  // Without forwarding options, policySha256 differs and moveTower returns 'changed'.
  const mismatched = await moveTower({
    file: new Blob([gcode]),
    receiptId: initial.receipt.receiptId,
    worker,
  });
  assert.equal(mismatched, 'changed');

  // Forwarding options matches receiptId and completes verified tower relocation.
  const matched = await moveTower({
    file: new Blob([gcode]),
    receiptId: initial.receipt.receiptId,
    worker,
    options: customOpts,
  });
  assert.notEqual(matched, 'changed');
  assert.equal(matched.proof?.ok, true);
});

test('HeroPlate stops shadow animation at t === 1, ToolpathViewport syncs model.update on tower changes, and PAIR_ON_WINDOWS fails closed on Set-Location', async () => {
  const heroSrc = fs.readFileSync(new URL('src/components/landing/HeroPlate.tsx', root), 'utf8');
  assert.match(heroSrc, /if\s*\(\s*t\s*===\s*1\s*\)\s*rig\.animate\s*=\s*undefined;/);

  const viewportSrc = fs.readFileSync(new URL('src/components/ToolpathViewport.tsx', root), 'utf8');
  assert.match(viewportSrc, /\},\s*\[v,\s*overlay,\s*flat,\s*slate,\s*tower\]\);/);
  assert.match(
    viewportSrc,
    /if\s*\(\s*!targetScreen\s*\)\s*\{\s*tag\.current\?\.setAttribute\('visibility',\s*'hidden'\);\s*if\s*\(\s*s\s*<\s*1\s*\)\s*rafId\s*=\s*requestAnimationFrame/,
  );

  const bayRackSrc = fs.readFileSync(new URL('src/components/watch/BayRack.tsx', root), 'utf8');
  assert.match(bayRackSrc, /Nozzle sizes and spool tags from one real U1/);

  const supportSrc = fs.readFileSync(new URL('src/components/studio/SupportDetail.tsx', root), 'utf8');
  assert.match(supportSrc, /dialog\[open\],\s*\.popover-card/);

  const { PAIR_ON_WINDOWS } = await import('../src/lib/basics.ts');
  assert.match(PAIR_ON_WINDOWS, /Set-Location -ErrorAction Stop/);
});
