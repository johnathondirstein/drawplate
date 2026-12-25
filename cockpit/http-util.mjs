/** Errors with a status, time limits and bounded reads, shared by the cockpit modules. No dependencies. */

/** An error that a route answers with `statusCode`, and with `code` when the route names its errors. */
export const httpError = (statusCode, message, code) =>
  Object.assign(new Error(message), { statusCode, ...(code ? { code } : {}) });

/** The same, for modules where every error has a code. */
export const codedError = (statusCode, code, message) => httpError(statusCode, message, code);

/** An abort controller that also fires after `ms`. Call `clear` as soon as the work is over. */
export function deadline(ms) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), ms);
  return { controller, signal: controller.signal, clear: () => clearTimeout(timer) };
}

/**
 * One GET that follows no redirect. An answer other than 2xx ends in the error `refuse(status)` gives.
 * Its body is let go of first: unread, it would keep its connection to the printer open.
 */
const BODY_SIGNAL = Symbol('drawplate.bodySignal');

export async function getOk(get, url, signal, refuse) {
  const res = await get(url, { method: 'GET', redirect: 'error', signal });
  if (res.ok) {
    if (signal) res[BODY_SIGNAL] = signal;
    return res;
  }
  await res.body?.cancel?.()?.catch?.(() => {});
  throw refuse(res.status);
}

/** A whole response body. Reading stops with the error `tooLarge()` gives as soon as it is over `maxBytes`. */
export async function readBody(res, maxBytes, tooLarge) {
  if (!res.body) return Buffer.alloc(0);
  const signal = res[BODY_SIGNAL];
  if (signal?.aborted) throw signal.reason ?? new Error('Aborted');
  const reader = res.body.getReader();
  const chunks = [];
  let total = 0;
  let onAbort = null;
  const aborted = signal
    ? new Promise((_, reject) => {
        onAbort = () => reject(signal.reason ?? new Error('Aborted'));
        signal.addEventListener('abort', onAbort, { once: true });
      })
    : null;
  try {
    for (;;) {
      const { done, value } = aborted ? await Promise.race([reader.read(), aborted]) : await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) throw tooLarge();
      chunks.push(value);
    }
    return Buffer.concat(chunks, total);
  } finally {
    if (signal && onAbort) signal.removeEventListener('abort', onAbort);
    reader.cancel().catch(() => {});
  }
}

/** A JSON body, decoded in one go, so that no character is cut where the network split it. */
export async function readJson(res, maxBytes) {
  const body = await readBody(res, maxBytes, () => httpError(502, `The answer is over ${maxBytes} bytes.`));
  return JSON.parse(new TextDecoder().decode(body));
}
