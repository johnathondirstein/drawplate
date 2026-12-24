/**
 * Peak memory of one verify in cockpit/wasm-worker.mjs. Prints the median of fresh processes.
 *
 *   node cockpit/test/measure-worker-memory.mjs [runs] [file.gcode ...] [verify] [verify-live] [verify-slice]
 *
 * It starts the worker, loads the engine, reads the file, and sends it through engine-runner.mjs the way
 * the HTTP and MCP servers do. The named checks use a made-up 50 MB plate in a sliced archive:
 * `verify-live` is against live heads and `verify-slice` is Slice & Verify. With no names and no files it
 * runs all three. MB means 1,000,000 bytes.
 */
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { slicedArchive, syntheticPlate } from './heavy-archive.mjs';

const SELF = fileURLToPath(import.meta.url);
const WORKER = path.join(path.dirname(SELF), '..', 'wasm-worker.mjs');
const LIVE_HEADS = [1, 2, 3, 4].map((head) => ({
  head, material: ['PLA', 'PETG', 'PLA', 'PLA'][head - 1], nozzleMm: 0.4, feedState: 'loaded', filamentDetected: true,
}));

async function sample(action, payload) {
  const engine = createEngineRunner({ workerPath: WORKER, keepAlive: true });
  await engine.run('version');
  const bytes = new Uint8Array(fs.readFileSync(0));
  const before = process.memoryUsage().rss;
  const { result, elapsedMs } = await engine.run(action, { bytes, ...payload }, { disposable: true });
  engine.terminate();
  const { verdict, totalLines } = result.report;
  // Darwin and Linux both give kilobytes here.
  return { before, peak: process.resourceUsage().maxRSS * 1024, elapsedMs, verdict, totalLines, receipt: result.receipt.receiptId };
}

function report(name, input, runs, action = 'verify', payload = {}) {
  const taken = Array.from({ length: runs }, () => {
    const child = spawnSync(process.execPath, [SELF, '--sample', action, JSON.stringify(payload)], { input, maxBuffer: 1e8 });
    if (child.status !== 0) throw new Error(`${name}: ${child.stderr}`);
    return JSON.parse(child.stdout);
  });
  const median = (key) => taken.map((s) => s[key]).sort((a, b) => a - b)[Math.floor(runs / 2)];
  const mb = (n) => (n / 1e6).toFixed(1);
  console.log(
    `${name}: before ${mb(median('before'))} MB, peak ${mb(median('peak'))} MB (+${mb(median('peak') - median('before'))}), ` +
      `${median('elapsedMs').toFixed(0)} ms, ${taken[0].verdict}, ${taken[0].totalLines} lines, ${taken[0].receipt}`
  );
}

if (process.argv[2] === '--sample') {
  console.log(JSON.stringify(await sample(process.argv[3], JSON.parse(process.argv[4]))));
} else {
  const [runs = '5', ...wanted] = process.argv.slice(2);
  const cases = {
    verify: {},
    'verify-live': { liveHeads: LIVE_HEADS, polymers: ['PLA', 'PETG', 'PLA', 'PLA'], nozzleMm: 0.4 },
    'verify-slice': { nozzleMm: 0.4 },
  };
  const files = wanted.filter((name) => !Object.hasOwn(cases, name));
  for (const file of files) report(path.basename(file), fs.readFileSync(file), Number(runs));
  const actions = Object.keys(cases).filter((name) => (wanted.length ? wanted.includes(name) : true));
  if (actions.length) {
    const archive = slicedArchive({ 1: syntheticPlate(50e6) });
    for (const action of actions) report(`50 MB plate, ${action}`, archive, Number(runs), action, cases[action]);
  }
}
