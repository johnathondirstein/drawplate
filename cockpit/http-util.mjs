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
export async function getOk(get, url, signal, refuse) {
  const res = await get(url, { method: 'GET', redirect: 'error', signal });
  if (res.ok) return res;
  await res.body?.cancel?.();
  throw refuse(res.status);
}

/** A whole response body. Reading stops with the error `tooLarge()` gives as soon as it is over `maxBytes`. */
export async function readBody(res, maxBytes, tooLarge) {
  const chunks = [];
  let total = 0;
  for await (const chunk of res.body ?? []) {
    total += chunk.length;
    if (total > maxBytes) throw tooLarge();
    chunks.push(chunk);
  }
  return Buffer.concat(chunks, total);
}

/** A JSON body, decoded in one go, so that no character is cut where the network split it. */
export async function readJson(res, maxBytes) {
  const body = await readBody(res, maxBytes, () => httpError(502, `The answer is over ${maxBytes} bytes.`));
  return JSON.parse(new TextDecoder().decode(body));
}
