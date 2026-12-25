// macOS can spend five seconds looking up a U1's .local name even when the
// IPv4 answer is available immediately. Race name lookups, never printer GETs.
import { lookup as systemLookup } from 'node:dns/promises';
import http from 'node:http';
import { isIP } from 'node:net';
import { Readable } from 'node:stream';

// A connect still unanswered after this long is hung. Anything sooner is a caller changing its mind.
const HUNG_CONNECT_MS = 2500;

export function localPrinterLookup(hostname, {
  platform = process.platform, resolve = systemLookup, delay = 150, recoveryDelay = 1500,
  now = () => performance.now(),
} = {}) {
  if (platform !== 'darwin' || !/\.local\.?$/i.test(hostname)) return undefined;
  const pending = new Map();
  let preferred = 4;
  let failed;
  function addresses(family) {
    if (!pending.has(family)) {
      const request = resolve(hostname, { family, all: true })
        .finally(() => pending.delete(family));
      pending.set(family, request);
    }
    return pending.get(family);
  }

  function lookup(host, options, done) {
    if (host.toLowerCase() !== hostname.toLowerCase()) return done(new Error('Unexpected printer name'));
    const first = failed ? (failed === 4 ? 6 : 4) : preferred;
    const other = first === 4 ? 6 : 4;
    let timer, startOther;
    const fallback = new Promise((resolve) => {
      startOther = () => {
        if (!timer) return;
        clearTimeout(timer);
        timer = undefined;
        resolve(addresses(other));
      };
      // After a failed connection, let the other family resolve even if
      // the unusable address is much quicker to look up.
      timer = setTimeout(startOther, failed ? recoveryDelay : delay);
    });
    // An empty answer is a failed one: it must not win the race with nothing to connect to.
    const found = (rows) => {
      if (!rows?.length) throw new Error('No address');
      return rows;
    };
    const primary = addresses(first).then(found).catch((error) => {
      startOther();
      throw error;
    });
    Promise.any([primary, fallback.then(found)]).then((rows) => {
      preferred = rows[0].family;
      if (options.all) done(null, rows);
      else done(null, rows[0].address, rows[0].family);
    }, () => done(new Error('Printer name unavailable'))).finally(() => {
      clearTimeout(timer);
      timer = undefined;
    });
  }
  // Observe the address actually attempted. A slow lookup, a cancelled
  // request or a broken response body says nothing about reachability.
  lookup.track = (req) => {
    req.once('socket', (socket) => {
      if (!socket.connecting) return;
      const onError = (err) => {
        const family = isIP(err.address || err.errors?.[0]?.address || '');
        if (family) failed = family;
      };
      // A silent hang ends in our own timeout, whose error names no address. So note what
      // this socket was given to try, and when. A slow lookup does not start the clock.
      let tried;
      const onLookup = (err, address, family) => {
        if (!err) tried = { family, at: now() };
      };
      const onClose = () => {
        if (tried && now() - tried.at >= HUNG_CONNECT_MS) failed = tried.family;
      };
      socket.once('error', onError);
      socket.on('lookup', onLookup);
      socket.once('close', onClose);
      socket.once('connect', () => {
        socket.off('error', onError);
        socket.off('lookup', onLookup);
        socket.off('close', onClose);
        failed = undefined;
      });
    });
  };
  return lookup;
}

/** Keep the original Host, signal and byte stream. Node HTTP follows no redirects. */
export function printerReader(lookup) {
  if (!lookup) return fetch;
  return async (url, { method, redirect, signal }) => {
    const target = new URL(url);
    if (method !== 'GET' || redirect !== 'error' || target.protocol !== 'http:' ||
        !/^\/(?:printer\/objects\/query$|server\/files\/(?:list$|gcodes\/.+))/.test(target.pathname))
      throw new Error('Unexpected printer request');
    return new Promise((resolve, reject) => {
      const fail = () => reject(signal?.aborted ? signal.reason : new Error('Printer did not answer'));
      const req = http.request(target, { method: 'GET', lookup, signal }, (incoming) => {
        const status = incoming.statusCode;
        if (status < 200 || (status >= 300 && status < 400) || status > 599) {
          incoming.destroy();
          return fail();
        }
        if (status === 204 || status === 205 || status >= 400) {
          incoming.destroy();
          return resolve(new Response(null, { status }));
        }
        const length = incoming.headers['content-length'];
        // Readable.toWeb otherwise counts chunks, not bytes, against its high-water mark.
        const body = Readable.toWeb(incoming, {
          strategy: { highWaterMark: 65536, size: (chunk) => chunk.byteLength },
        });
        resolve(new Response(body, { status, headers: length ? { 'content-length': length } : {} }));
      });
      lookup.track(req);
      req.on('error', fail);
      req.end();
    });
  };
}

/**
 * Bounded circular buffer of recent Moonraker GET round-trip durations (in ms).
 * Reports p50 and p95 latency locally with zero external telemetry.
 */
export function createLatencyRing(capacity = 64) {
  const limit = Math.max(1, Math.trunc(capacity));
  const ring = new Float64Array(limit);
  let count = 0;
  let head = 0;
  let lastMs = null;

  return {
    record(durationMs) {
      if (!Number.isFinite(durationMs) || durationMs < 0) return;
      const ms = Math.round(durationMs);
      ring[head] = ms;
      head = (head + 1) % limit;
      if (count < limit) count += 1;
      lastMs = ms;
    },
    clear() {
      count = 0;
      head = 0;
      lastMs = null;
    },
    summary() {
      if (count === 0) return null;
      const sorted = Array.from(ring.subarray(0, count)).sort((a, b) => a - b);
      const quantile = (q) => sorted[Math.min(count - 1, Math.max(0, Math.ceil(q * count) - 1))];
      return {
        samples: count,
        lastMs,
        p50Ms: quantile(0.5),
        p95Ms: quantile(0.95),
      };
    },
  };
}
