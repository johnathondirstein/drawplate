/**
 * Runs engine requests in one worker thread and replaces the worker when it fails.
 * Shared by the HTTP server and the MCP server. Zero npm dependencies.
 *
 * The worker gets one request at a time, and the others wait here. A request that runs out of time
 * therefore fails alone: nothing behind it was sent yet, so nothing has to be sent again. Its clock
 * starts when its turn comes.
 *
 * Rules that keep a crash from hanging or breaking a later request:
 * - Every waiting request is settled before the failed worker is torn down.
 * - Events count only while they come from the current worker generation, so a late `exit` from
 *   an old worker can never clear the one that replaced it.
 *
 * The engine's memory never shrinks, so a worker that a large file made big is let go once it has
 * been idle for a while. The next request starts a new one.
 */
import { Worker } from 'node:worker_threads';

const TRAP = /RuntimeError|unreachable|out of bounds/i;
/** Above what an ordinary plate of a few MB needs, so everyday checks keep their warm worker. */
const RECYCLE_ABOVE_BYTES = 32 * 1024 * 1024;

function engineError(message, statusCode) {
  return Object.assign(new Error(message), { statusCode });
}

/** The buffers in `payload` that one view covers completely. Pooled ones are shared, so they are copied. */
function ownedBuffers(payload) {
  const whole = Object.values(payload).filter(
    (v) => v instanceof Uint8Array && v.buffer instanceof ArrayBuffer && v.byteLength > 0 && v.byteLength === v.buffer.byteLength
  );
  return [...new Set(whole.map((v) => v.buffer))];
}

export function createEngineRunner({
  workerPath,
  timeoutMs = 30_000,
  timeoutMessage = 'Engine request timed out.',
  keepAlive = false,
  createWorker = () => new Worker(workerPath),
  recycleAboveBytes = RECYCLE_ABOVE_BYTES,
  recycleIdleMs = 5000,
} = {}) {
  let current = null;
  let generation = 0;
  let seq = 0;
  /** Everything not answered yet, oldest first. */
  const pending = new Map();
  /** The id the worker has, or null when it is idle. */
  let sentId = null;
  let clock = null;
  let recycle = null;

  function settle(id) {
    const entry = pending.get(id);
    if (!entry) return null;
    pending.delete(id);
    entry.signal?.removeEventListener('abort', entry.cancel);
    if (sentId === id) {
      sentId = null;
      clearTimeout(clock);
    }
    return entry;
  }

  function dropWorker() {
    const dropped = current;
    current = null;
    clearTimeout(recycle);
    dropped?.worker.terminate();
  }

  function reset(err) {
    for (const id of [...pending.keys()]) settle(id).reject(err);
    dropWorker();
  }

  /** Hands the oldest waiting request to the worker, when the worker has nothing to do. */
  function sendNext() {
    while (sentId === null && pending.size) {
      const [[id, entry]] = pending;
      try {
        current ??= start();
      } catch (err) {
        reset(err);
        return;
      }
      const { action, payload, disposable } = entry;
      // Not kept while the worker has it: a large input would be held twice.
      entry.payload = null;
      sentId = id;
      clock = setTimeout(() => expire(id), timeoutMs);
      try {
        current.worker.postMessage({ id, action, payload }, disposable ? ownedBuffers(payload) : []);
      } catch (err) {
        settle(id)?.reject(err);
      }
    }
    scheduleRecycle();
  }

  /**
   * Lets a big worker go once it has had nothing to do for a while. A timer callback and a new request
   * never overlap: the request either cancels the timer here, or finds no worker and starts a new one.
   */
  function scheduleRecycle() {
    clearTimeout(recycle);
    if (sentId !== null || !current?.big) return;
    recycle = setTimeout(dropWorker, recycleIdleMs);
    recycle.unref();
  }

  /** Only a new worker gets rid of a request that never ends. The ones behind it did nothing wrong. */
  function expire(id) {
    settle(id).reject(engineError(timeoutMessage, 504));
    dropWorker();
    sendNext();
  }

  function start() {
    const mine = { worker: createWorker(), generation: (generation += 1), big: false };
    const isCurrent = () => current?.generation === mine.generation;
    if (!keepAlive) mine.worker.unref?.();
    mine.worker.on('message', (msg) => {
      if (!isCurrent()) return;
      mine.big = msg.engineBytes > recycleAboveBytes;
      const entry = settle(msg.id);
      if (msg.ok) {
        entry?.resolve({ result: msg.result, elapsedMs: msg.elapsedMs });
      } else {
        const trapped = TRAP.test(String(msg.error || ''));
        const err = engineError(msg.error || 'Engine worker failure', trapped ? 500 : 400);
        entry?.reject(err);
        // A trapped WASM instance may hold broken memory, so the next request gets a new one.
        if (trapped) {
          reset(err);
          return;
        }
      }
      sendNext();
    });
    mine.worker.on('error', (cause) => {
      if (!isCurrent()) return;
      const err = cause instanceof Error ? cause : new Error(String(cause));
      reset(Object.assign(err, { statusCode: 500 }));
    });
    mine.worker.on('exit', (code) => {
      if (isCurrent()) reset(engineError(`Engine worker exited (${code})`, 500));
    });
    return mine;
  }

  /**
   * `disposable` promises that the caller never reads the byte arrays in `payload` again, so they are
   * moved to the worker instead of copied. `signal` takes a request out of the line. One the worker
   * already has runs to its end.
   */
  function run(action, payload = {}, { disposable = false, signal = null } = {}) {
    return new Promise((resolve, reject) => {
      const id = ++seq;
      const cancel = () => {
        if (id !== sentId) settle(id)?.reject(engineError('The request was cancelled.', 499));
      };
      if (signal?.aborted) {
        reject(engineError('The request was cancelled.', 499));
        return;
      }
      signal?.addEventListener('abort', cancel, { once: true });
      pending.set(id, { resolve, reject, action, payload, disposable, signal, cancel });
      sendNext();
    });
  }

  return {
    run,
    terminate: () => reset(engineError('Server closed.', 503)),
    pendingCount: () => pending.size,
    generation: () => current?.generation ?? null,
  };
}
