/**
 * Starts the file checker while the page's own code is still arriving. `early.ts` calls this, so it must stay small and import nothing. `DrawplateWorkerClient` takes the worker over and hears
 * everything it already said.
 */

declare const __DRAWPLATE_ENGINE__: string;
export const engineKey = typeof __DRAWPLATE_ENGINE__ === 'string' ? __DRAWPLATE_ENGINE__ : '0.1.0-v14';

/** The client numbers its own requests from 1. */
export const EARLY_ID = 0;

/** A built-in print and its check, in one request. The settings are the ones Studio opens it with. */
export const sampleRequest = (sample: string) => ({ sample, preset: 'auto' });

const at = (path: string) => {
  const base = import.meta.env?.BASE_URL || '/';
  return `${base.endsWith('/') ? base : `${base}/`}${path}?v=${engineKey}`;
};

export function openWorker(): Worker {
  return new Worker(at('worker.js'), { type: 'module' });
}

/** The time the worker allows itself for the same thing. */
const COMPILE_MS = 30_000;

/**
 * The engine, compiled by the page. A new worker needs a while before it can ask for anything, and the
 * engine downloads and compiles in that time. Nothing when it cannot be had here, as in the offline copy.
 */
async function compileEngine(): Promise<WebAssembly.Module | undefined> {
  try {
    // A build keeps each engine in a folder of its own, see vite.config.ts.
    const folder = import.meta.env?.PROD ? `pkg/${engineKey}` : 'pkg';
    return await WebAssembly.compileStreaming(
      fetch(at(`${folder}/drawplate_wasm_bg.wasm`), { signal: AbortSignal.timeout(COMPILE_MS) }),
    );
  } catch {
    return undefined;
  }
}

export type EarlyWorker = {
  worker: Worker;
  /** The built-in print it was asked to check, under EARLY_ID. */
  sample?: string;
  /** What it said before anyone listened, oldest first. */
  heard: MessageEvent[];
};
let early: EarlyWorker | undefined;

/** Loads the engine now, and checks `sample` if one is named. */
export function startEarlyWorker(sample?: string) {
  if (early || typeof Worker === 'undefined') return;
  try {
    const worker = openWorker();
    const started: EarlyWorker = { worker, sample, heard: [] };
    worker.onmessage = (event) => void started.heard.push(event);
    // A worker that broke is not handed on. The page then starts its own and reports what goes wrong.
    worker.onerror = worker.onmessageerror = () => {
      worker.terminate();
      if (early === started) early = undefined;
    };
    // The worker knows its task from the start and gets its own half of the engine ready, while the page
    // compiles the other half. A stopped worker ignores the second message.
    worker.postMessage(
      sample
        ? { id: EARLY_ID, action: 'check_sample', payload: sampleRequest(sample), engine: 'follows' }
        : { id: EARLY_ID, action: 'init', payload: {}, engine: 'follows' },
    );
    void compileEngine().then((module) => worker.postMessage({ action: 'engine', module }));
    early = started;
  } catch {
    // The page starts its own when it needs one.
  }
}

/** Hands the worker over, once. */
export function takeEarlyWorker(): EarlyWorker | undefined {
  const taken = early;
  early = undefined;
  return taken;
}
