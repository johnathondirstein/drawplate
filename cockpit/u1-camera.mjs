/**
 * Single-upstream camera fan-out for the Snapmaker U1 (Node built-ins only).
 *
 * However many browsers watch, the printer's webcam sees at most one request at a time: the
 * MJPEG stream or one still, never both. A still asked for while the stream is open is answered
 * with a frame of that stream. Only the three paths below are ever requested, only with GET,
 * and `node:http` never follows redirects.
 */

import { createHash, randomBytes } from 'node:crypto';
import dns from 'node:dns';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { crc32 } from './zip.mjs';

export const CAMERA_PATHS = Object.freeze({
  snapshot: '/webcam/snapshot.jpg',
  stream: '/webcam/stream.mjpg',
  screen: '/screen/snapshot',
});
const ALLOWED_PATHS = new Set(Object.values(CAMERA_PATHS));

export const MAX_FRAME_BYTES = 8 * 1024 * 1024;
export const MAX_PART_HEADER_BYTES = 8 * 1024;
const MAX_PNG_RAW_BYTES = 64 * 1024 * 1024;
const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const OUT_BOUNDARY = 'drawplate';
const LOCK_STALE_MS = 15_000;

function isJpeg(buf) {
  return buf.length > 2 && buf[0] === 0xff && buf[1] === 0xd8;
}

function cameraError(code, message, statusCode = 503) {
  return Object.assign(new Error(message), { code, statusCode });
}

/**
 * Incremental multipart/x-mixed-replace parser. Boundaries and headers may be split
 * across chunks. Parts with Content-Length are cut by length, others by boundary.
 * Throws when a part header or frame exceeds its cap.
 */
export function createMjpegParser(boundary, onFrame, caps = {}) {
  const maxFrame = caps.maxFrameBytes ?? MAX_FRAME_BYTES;
  const maxHeader = caps.maxHeaderBytes ?? MAX_PART_HEADER_BYTES;
  const delimiter = Buffer.from(`--${String(boundary).replace(/^--/, '')}`);
  let chunks = [];
  let buffered = 0;
  let state = 'boundary';
  let need = null;
  let searched = 0;

  function emit(body) {
    if (isJpeg(body)) onFrame(Buffer.from(body));
  }

  return {
    push(chunk) {
      chunks.push(chunk);
      buffered += chunk.length;
      // With a known length, wait for the whole body before joining chunks.
      if (state === 'body' && need !== null && buffered < need) return;
      let buf = chunks.length === 1 ? chunks[0] : Buffer.concat(chunks, buffered);
      for (;;) {
        if (state === 'boundary') {
          const i = buf.indexOf(delimiter);
          if (i < 0) {
            buf = buf.subarray(Math.max(0, buf.length - delimiter.length + 1));
            break;
          }
          buf = buf.subarray(i + delimiter.length);
          state = 'headers';
        } else if (state === 'headers') {
          const i = buf.indexOf('\r\n\r\n');
          if (i > maxHeader || (i < 0 && buf.length > maxHeader)) {
            throw cameraError('part-header-too-large', 'MJPEG part header exceeds cap.');
          }
          if (i < 0) break;
          const match = /^content-length:[ \t]*(\d+)[ \t]*\r?$/im.exec(buf.toString('latin1', 0, i));
          need = match && Number(match[1]) > 0 ? Number(match[1]) : null;
          if (need !== null && need > maxFrame) {
            throw cameraError('frame-too-large', 'MJPEG frame exceeds cap.');
          }
          buf = buf.subarray(i + 4);
          searched = 0;
          state = 'body';
        } else if (need !== null) {
          if (buf.length < need) break;
          emit(buf.subarray(0, need));
          buf = buf.subarray(need);
          state = 'boundary';
        } else {
          const i = buf.indexOf(delimiter, searched);
          if ((i < 0 ? buf.length - delimiter.length - 2 : i - 2) > maxFrame) {
            throw cameraError('frame-too-large', 'MJPEG frame exceeds cap.');
          }
          if (i < 0) {
            searched = Math.max(0, buf.length - delimiter.length + 1);
            break;
          }
          let body = buf.subarray(0, i);
          // Trim the CRLF (and any extra dashes) between the JPEG end marker and the boundary.
          const eoi = body.lastIndexOf(Buffer.from([0xff, 0xd9]));
          if (eoi >= 0) body = body.subarray(0, eoi + 2);
          emit(body);
          buf = buf.subarray(i);
          state = 'boundary';
        }
      }
      chunks = buf.length ? [buf] : [];
      buffered = buf.length;
    },
  };
}

function pngChunk(type, data) {
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, 'latin1');
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

function paeth(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  return pb <= pc ? b : c;
}

function unfilterRow(filter, row, prev, bpp) {
  const out = Buffer.from(row);
  if (filter === 0) return out;
  if (filter > 4) throw cameraError('bad-png', 'Unknown PNG filter type.', 502);
  for (let i = 0; i < out.length; i += 1) {
    const left = i >= bpp ? out[i - bpp] : 0;
    const up = prev[i];
    const upLeft = i >= bpp ? prev[i - bpp] : 0;
    const add =
      filter === 1 ? left : filter === 2 ? up : filter === 3 ? (left + up) >> 1 : paeth(left, up, upLeft);
    out[i] = (out[i] + add) & 0xff;
  }
  return out;
}

/**
 * Remove the top `pct` percent (rounded up to whole rows) of a PNG. Fails closed:
 * anything it cannot crop (interlaced, truncated, unknown) throws instead of passing
 * the original through. Text and other ancillary chunks are dropped.
 */
export function cropPngTop(png, pct) {
  const bad = (why) => cameraError('bad-png', `Cannot mask screen PNG: ${why}.`, 502);
  if (png.length < 33 || !png.subarray(0, 8).equals(PNG_SIGNATURE)) throw bad('bad signature');
  let ihdr = null;
  const idat = [];
  const keep = [];
  let ended = false;
  for (let off = 8; off + 12 <= png.length && !ended; ) {
    const len = png.readUInt32BE(off);
    if (len > png.length - off - 12) throw bad('truncated chunk');
    const type = png.toString('latin1', off + 4, off + 8);
    const data = png.subarray(off + 8, off + 8 + len);
    if (type === 'IHDR') ihdr = Buffer.from(data);
    else if (type === 'IDAT') idat.push(data);
    else if (type === 'PLTE' || type === 'tRNS') keep.push(pngChunk(type, data));
    else if (type === 'IEND') ended = true;
    off += 12 + len;
  }
  if (!ihdr || ihdr.length !== 13 || !idat.length || !ended) throw bad('missing chunks');
  const width = ihdr.readUInt32BE(0);
  const height = ihdr.readUInt32BE(4);
  const depth = ihdr[8];
  const channels = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 }[ihdr[9]];
  if (!channels || ![1, 2, 4, 8, 16].includes(depth)) throw bad('unsupported pixel format');
  if (ihdr[10] !== 0 || ihdr[11] !== 0 || ihdr[12] !== 0) throw bad('interlaced or unknown encoding');
  const rowBytes = Math.ceil((width * channels * depth) / 8);
  const stride = rowBytes + 1;
  if (!width || !height || stride * height > MAX_PNG_RAW_BYTES) throw bad('dimensions out of range');
  let raw;
  try {
    raw = zlib.inflateSync(Buffer.concat(idat), { maxOutputLength: stride * height });
  } catch {
    throw bad('corrupt image data');
  }
  if (raw.length !== stride * height) throw bad('short image data');

  const clamped = Math.min(50, Math.max(0, Number(pct) || 0));
  const drop = Math.min(height - 1, Math.ceil((height * clamped) / 100));
  const bpp = Math.max(1, Math.ceil((channels * depth) / 8));
  let prev = Buffer.alloc(rowBytes);
  for (let y = 0; y <= drop; y += 1) {
    prev = unfilterRow(raw[y * stride], raw.subarray(y * stride + 1, (y + 1) * stride), prev, bpp);
  }
  // The first kept row may have referenced a removed row, so store it unfiltered. Later
  // rows reference pixels that are unchanged, so their filtered bytes stay valid.
  const cropped = Buffer.from(raw.subarray(drop * stride));
  cropped[0] = 0;
  prev.copy(cropped, 1);
  const head = Buffer.from(ihdr);
  head.writeUInt32BE(height - drop, 4);
  return Buffer.concat([
    PNG_SIGNATURE,
    pngChunk('IHDR', head),
    ...keep,
    pngChunk('IDAT', zlib.deflateSync(cropped)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

/** Consecutive-failure tracker with exponential backoff and a single-probe circuit breaker. */
function createHealth({ backoffMs, threshold, cooldownMs }) {
  let failures = 0;
  let nextAt = 0;
  let probing = false;
  return {
    mayAttempt: () => Date.now() >= nextAt && !(failures >= threshold && probing),
    attempt() {
      if (!this.mayAttempt()) return false;
      probing = true;
      return true;
    },
    success() {
      failures = 0;
      nextAt = 0;
      probing = false;
    },
    fail() {
      failures += 1;
      probing = false;
      const base = backoffMs[Math.min(failures, backoffMs.length) - 1];
      const delay = failures >= threshold ? cooldownMs : base * (0.8 + Math.random() * 0.4);
      nextAt = Date.now() + delay;
    },
    release() {
      probing = false;
    },
    get failures() {
      return failures;
    },
    isOpen: () => failures >= threshold,
  };
}

function pidAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === 'EPERM';
  }
}

/** Advisory cross-process lock, so two Drawplates on one computer never use the webcam together. */
function createWebcamLock(file) {
  const token = randomBytes(12).toString('hex');
  let held = false;
  let touchedAt = 0;
  let confirmedAt = 0;
  let warned = false;

  function isStale() {
    try {
      if (Date.now() - fs.statSync(file).mtimeMs > LOCK_STALE_MS) return true;
      const owner = JSON.parse(fs.readFileSync(file, 'utf8'));
      return !pidAlive(owner.pid);
    } catch {
      return false;
    }
  }

  return {
    acquire() {
      if (held) return true;
      for (let tries = 0; tries < 2; tries += 1) {
        try {
          fs.writeFileSync(file, JSON.stringify({ pid: process.pid, token }), { flag: 'wx', mode: 0o600 });
          held = true;
          touchedAt = confirmedAt = Date.now();
          return true;
        } catch (err) {
          if (err.code !== 'EEXIST') {
            // An unwritable temp directory must not disable the camera. This process still opens one
            // request at a time, but it cannot see another Drawplate, so it says so once.
            if (!warned) {
              warned = true;
              console.warn(`Camera lock file not written (${err.code}). Run only one Drawplate for this printer.`);
            }
            return true;
          }
          let staleMtime = 0;
          try {
            const st = fs.statSync(file);
            staleMtime = st.mtimeMs;
            let stale = Date.now() - staleMtime > LOCK_STALE_MS;
            if (!stale) {
              const owner = JSON.parse(fs.readFileSync(file, 'utf8'));
              stale = !pidAlive(owner.pid);
            }
            if (!stale) return false;
          } catch {
            continue;
          }
          const takeover = `${file}.takeover`;
          let wroteTakeover = false;
          try {
            try {
              const tst = fs.statSync(takeover);
              let takeoverStale = Date.now() - tst.mtimeMs > LOCK_STALE_MS;
              if (!takeoverStale) {
                const towner = JSON.parse(fs.readFileSync(takeover, 'utf8'));
                takeoverStale = !pidAlive(towner.pid);
              }
              if (takeoverStale) fs.rmSync(takeover, { force: true });
            } catch {}
            fs.writeFileSync(takeover, JSON.stringify({ pid: process.pid, token }), { flag: 'wx', mode: 0o600 });
            wroteTakeover = true;
            const cur = fs.statSync(file);
            if (cur.mtimeMs !== staleMtime || !isStale()) return false;
            if (JSON.parse(fs.readFileSync(takeover, 'utf8')).token !== token) return false;
            fs.renameSync(takeover, file);
            wroteTakeover = false;
            held = true;
            touchedAt = confirmedAt = Date.now();
            return true;
          } catch {
            if (!warned && wroteTakeover) {
              warned = true;
              console.warn(`Stale camera lock could not be replaced (${file}). Treating webcam as busy.`);
            }
            return false;
          } finally {
            if (wroteTakeover) {
              try {
                if (JSON.parse(fs.readFileSync(takeover, 'utf8')).token === token) {
                  fs.rmSync(takeover, { force: true });
                }
              } catch {}
            }
          }
        }
      }
      return false;
    },
    /** Keep the lock fresh. True when another owner has taken it, so our stream must close. */
    touch() {
      if (!held || Date.now() - touchedAt < 2000) return false;
      touchedAt = Date.now();
      try {
        // Read first: after a sleep or a long stall the file may be someone else's by now.
        if (JSON.parse(fs.readFileSync(file, 'utf8')).token === token) {
          fs.utimesSync(file, new Date(), new Date());
          confirmedAt = Date.now();
          return false;
        }
      } catch (err) {
        // A missing file is taken again if still free. Transient Windows lock contention retries while fresh.
        if (err.code === 'ENOENT') {
          held = false;
          return !this.acquire();
        }
        if (
          (err.code === 'EBUSY' || err.code === 'EPERM' || err.code === 'EACCES') &&
          Date.now() - confirmedAt < 10_000
        ) {
          return false;
        }
      }
      held = false;
      return true;
    },
    activeElsewhere() {
      return !held && fs.existsSync(file) && !isStale();
    },
    release() {
      if (!held) return;
      held = false;
      try {
        if (JSON.parse(fs.readFileSync(file, 'utf8')).token === token) fs.rmSync(file, { force: true });
      } catch {
        // Already gone.
      }
    },
  };
}

export function createCameraHub({
  host,
  lookup,
  port = 80,
  ttlMs = 1000,
  screenTtlMs = 3000,
  screenMaskPct = 12,
  isHealthy = () => true,
  isCalm = () => false,
  lockDir,
  idleCloseMs = 3000,
  stallTimeoutMs = 10_000,
  viewerStallMs = 15_000,
  requestTimeoutMs = 5000,
  calmIntervalMs = 2000,
  stillsIntervalMs = 1000,
  tickMs = 200,
  backoffMs = [1000, 2000, 4000, 8000, 16_000, 30_000],
  breakerThreshold = 5,
  breakerCooldownMs = 60_000,
  maxViewers = 12,
} = {}) {
  const hostName = String(host || '').replace(/^\[|\]$/g, '');
  if (!hostName || !/^[A-Za-z0-9.\-:]+$/.test(hostName) || hostName.includes('..')) {
    throw new Error('createCameraHub: invalid printer host.');
  }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('createCameraHub: invalid camera port.');
  }

  function normalizeIpOrLoopback(raw) {
    const clean = String(raw || '').replace(/^\[|\]$/g, '').replace(/\.$/, '').toLowerCase().replace(/^::ffff:/, '');
    if (clean === 'localhost' || clean === '127.0.0.1' || clean === '::1') return '127.0.0.1';
    return net.isIP(clean) !== 0 ? clean : null;
  }

  function makeLockForTarget(canonicalHost) {
    const key = createHash('sha256').update(`${canonicalHost}:${port}`).digest('hex').slice(0, 16);
    return createWebcamLock(path.join(lockDir || os.tmpdir(), `drawplate-camera-${key}.lock`));
  }

  const syncCanonical = normalizeIpOrLoopback(hostName);
  let lock = syncCanonical ? makeLockForTarget(syncCanonical) : null;
  let resolvingLock = null;

  function ensureLock() {
    if (lock) return Promise.resolve(lock);
    if (resolvingLock) return resolvingLock;
    const resolver = typeof lookup === 'function' ? lookup : dns.lookup;
    const dnsHost = hostName.replace(/\.$/, '');
    resolvingLock = new Promise((resolve) => {
      let settled = false;
      const finish = (canonical) => {
        if (settled) return;
        settled = true;
        if (!lock) lock = makeLockForTarget(canonical);
        resolvingLock = null;
        resolve(lock);
        if (!stopped && !paused && viewers.size) reconcile();
      };
      try {
        resolver(dnsHost, { all: true }, (err, result) => {
          if (err || !result) {
            finish(dnsHost.toLowerCase());
            return;
          }
          const list = Array.isArray(result) ? result : [{ address: result, family: net.isIP(String(result)) || 4 }];
          const preferred = list.find((a) => a && a.family === 4) || list[0];
          const norm = preferred?.address ? normalizeIpOrLoopback(preferred.address) : null;
          finish(norm || dnsHost.toLowerCase());
        });
      } catch {
        finish(dnsHost.toLowerCase());
      }
    });
    return resolvingLock;
  }
  const healthConfig = { backoffMs, threshold: breakerThreshold, cooldownMs: breakerCooldownMs };
  const streamHealth = createHealth(healthConfig);
  const stillHealth = createHealth(healthConfig);

  const viewers = new Set();
  const waiters = new Set();
  const requests = new Set();
  /** Open requests to the webcam: the stream or one still, never two. */
  const webcam = new Set();
  let busyElsewhere = false;
  let latest = null;
  let stream = null;
  let streamUnsupported = false;
  let stillUnsupported = false;
  let stopped = false;
  let paused = false;
  // Goes up on every disconnect, so an answer from before it cannot count afterwards.
  let session = 0;
  let tickTimer = null;
  let idleTimer = null;
  let stillsTimer = null;
  let stillsBusy = false;
  let stillsEveryMs = 0;
  let pullInFlight = null;
  let shortChain = Promise.resolve();
  let screenCache = null;
  let screenFailure = null;
  let screenInFlight = null;

  const calm = () => Boolean(isCalm());
  const freshForMs = () => (calm() ? Math.max(ttlMs, calmIntervalMs) : ttlMs);
  const frameAge = () => (latest ? Date.now() - latest.at : null);

  function request(pathName) {
    if (!ALLOWED_PATHS.has(pathName)) throw new Error('Path is not allowlisted.');
    const req = http.request({ host: hostName, port, path: pathName, method: 'GET', agent: false, lookup });
    lookup?.track?.(req);
    requests.add(req);
    if (pathName !== CAMERA_PATHS.screen) webcam.add(req);
    req.on('close', () => {
      requests.delete(req);
      webcam.delete(req);
    });
    return req;
  }

  function getOnce(pathName) {
    return new Promise((resolve, reject) => {
      const req = request(pathName);
      let settled = false;
      const done = (err, body) => {
        if (settled) return;
        settled = true;
        clearTimeout(deadline);
        if (err) {
          req.destroy();
          reject(err);
        } else {
          resolve(body);
        }
      };
      const deadline = setTimeout(() => done(cameraError('timeout', 'Camera request timed out.')), requestTimeoutMs);
      req.on('error', () => done(cameraError('unreachable', 'Camera is unreachable.')));
      req.on('close', () => done(cameraError('closed', 'Camera request closed.')));
      req.on('response', (res) => {
        if (res.statusCode !== 200) {
          res.resume();
          done(
            Object.assign(cameraError('upstream-status', `Camera answered HTTP ${res.statusCode}.`, 502), {
              upstreamStatus: res.statusCode,
            })
          );
          return;
        }
        const parts = [];
        let total = 0;
        res.on('data', (c) => {
          total += c.length;
          if (total > MAX_FRAME_BYTES) done(cameraError('frame-too-large', 'Camera image exceeds cap.', 502));
          else parts.push(c);
        });
        res.on('error', () => done(cameraError('unreachable', 'Camera response failed.')));
        res.on('end', () => done(null, Buffer.concat(parts)));
      });
      req.end();
    });
  }

  function assertOpen(since = session) {
    if (stopped) throw cameraError('stopped', 'Camera hub stopped.');
    if (paused || since !== session) throw cameraError('disconnected', 'Camera is disconnected.');
  }

  /** At most one short GET is in flight at a time. */
  function runShort(fn) {
    const since = session;
    const run = shortChain.then(() => {
      assertOpen(since);
      return fn();
    });
    shortChain = run.catch(() => {});
    return run;
  }

  function frameResult() {
    return { jpeg: latest.jpeg, at: latest.at, source: latest.source };
  }

  function writeFrame(viewer, part) {
    if (viewer.blocked || viewer.res.destroyed || viewer.res.writableEnded) return;
    // Never queue: a slow viewer misses frames until its socket drains.
    if (viewer.res.write(part) === false) {
      viewer.blocked = true;
      // One that takes nothing at all is gone, and must not hold the printer's stream open.
      viewer.stall = setTimeout(() => {
        removeViewer(viewer);
        viewer.res.destroy();
      }, viewerStallMs);
      viewer.stall.unref?.();
      viewer.res.once('drain', () => {
        clearTimeout(viewer.stall);
        viewer.blocked = false;
      });
    }
  }

  function framePart(jpeg) {
    return Buffer.concat([
      Buffer.from(`--${OUT_BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: ${jpeg.length}\r\n\r\n`),
      jpeg,
      Buffer.from('\r\n'),
    ]);
  }

  function acceptFrame(jpeg, source) {
    latest = { jpeg, at: Date.now(), source };
    for (const waiter of [...waiters]) waiter(frameResult());
    if (viewers.size) {
      const part = framePart(jpeg);
      for (const viewer of viewers) writeFrame(viewer, part);
    }
  }

  function nextStreamFrame() {
    return new Promise((resolve) => {
      const waiter = (value) => {
        clearTimeout(timer);
        waiters.delete(waiter);
        resolve(value);
      };
      const timer = setTimeout(() => waiter(null), requestTimeoutMs);
      waiters.add(waiter);
    });
  }

  /** Waits until this process has no webcam request open and no other Drawplate has one. */
  async function takeWebcam(since) {
    if (!lock) {
      await ensureLock();
      assertOpen(since);
    }
    const deadline = Date.now() + Math.min(1000, requestTimeoutMs);
    for (;;) {
      if (!webcam.size) {
        busyElsewhere = !lock.acquire();
        if (!busyElsewhere) return;
      }
      if (Date.now() >= deadline) {
        throw busyElsewhere
          ? cameraError('camera-in-use', 'Another Drawplate on this computer is using the camera.')
          : cameraError('camera-busy', 'The last camera request has not closed yet.');
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
      assertOpen(since);
    }
  }

  /** Only called while no stream is open, and `reconcile` opens none until this has finished. */
  function pullStill() {
    if (!pullInFlight) {
      const since = session;
      const pull = runShort(async () => {
        if (!isHealthy()) throw cameraError('unhealthy', 'Printer is not reachable.');
        if (!stillHealth.mayAttempt()) throw cameraError('backoff', 'Camera is backing off after errors.');
        await takeWebcam(since);
        stillHealth.attempt();
        try {
          const body = await getOnce(CAMERA_PATHS.snapshot);
          assertOpen(since);
          if (!isJpeg(body)) throw cameraError('not-jpeg', 'Camera did not return a JPEG.', 502);
          stillHealth.success();
          stillUnsupported = false;
          acceptFrame(body, 'stills');
          return frameResult();
        } catch (err) {
          // A request cut off by a disconnect says nothing about the camera.
          assertOpen(since);
          if (err.upstreamStatus === 404) stillUnsupported = true;
          stillHealth.fail();
          throw err;
        }
      }).finally(() => {
        // After a disconnect the lock may already belong to a newer request.
        if (pullInFlight !== pull) return;
        pullInFlight = null;
        lock?.release();
      });
      pullInFlight = pull;
    }
    return pullInFlight;
  }

  async function snapshot() {
    assertOpen();
    if (latest && frameAge() <= freshForMs()) return frameResult();
    // An open stream delivers the frame, also while it is connecting or has paused.
    while (stream) {
      const waitedFor = stream;
      const frame = await nextStreamFrame();
      assertOpen();
      if (frame) return frame;
      // It has gone quiet. It closes first, so a still is never asked for beside it.
      if (stream === waitedFor) closeStream(true);
    }
    return pullStill();
  }

  function closeStream(failed) {
    const current = stream;
    if (!current) return;
    stream = null;
    clearTimeout(current.stall);
    current.req.destroy();
    if (failed) streamHealth.fail();
    else streamHealth.release();
    for (const waiter of [...waiters]) waiter(null);
    lock.release();
  }

  function startStream() {
    if (!isHealthy() || !streamHealth.attempt()) return false;
    const current = { req: request(CAMERA_PATHS.stream), gotFrame: false, stall: null };
    stream = current;
    const fail = () => {
      if (stream === current) closeStream(true);
    };
    const armStall = () => {
      clearTimeout(current.stall);
      current.stall = setTimeout(fail, stallTimeoutMs);
    };
    const unsupported = () => {
      streamUnsupported = true;
      closeStream(false);
      reconcile();
    };
    armStall();
    current.req.on('error', fail);
    current.req.on('response', (res) => {
      if (stream !== current) return;
      if (res.statusCode === 404) return unsupported();
      if (res.statusCode !== 200) return fail();
      const type = String(res.headers['content-type'] || '');
      const boundary = /boundary="?([^";,\s]+)"?/i.exec(type);
      if (!/^multipart\//i.test(type) || !boundary) return unsupported();
      const parser = createMjpegParser(boundary[1], (jpeg) => {
        if (stream !== current) return;
        current.gotFrame = true;
        streamHealth.success();
        armStall();
        acceptFrame(jpeg, 'stream');
      });
      res.on('data', (chunk) => {
        if (stream !== current) return;
        try {
          parser.push(chunk);
        } catch {
          fail();
        }
      });
      res.on('error', fail);
      res.on('close', fail);
    });
    current.req.end();
    return true;
  }

  function stopStills() {
    clearTimeout(stillsTimer);
    stillsTimer = null;
    stillsEveryMs = 0;
  }

  function scheduleStill(delay) {
    stillsTimer = setTimeout(async () => {
      stillsTimer = null;
      if (stopped || !viewers.size || !stillsEveryMs) return;
      // Another caller may already have refreshed (and broadcast) the frame.
      const age = frameAge();
      if (age !== null && latest.source === 'stills' && age < stillsEveryMs * 0.9) {
        scheduleStill(stillsEveryMs - age);
        return;
      }
      stillsBusy = true;
      const startedAt = Date.now();
      await pullStill().catch(() => {});
      stillsBusy = false;
      if (!stopped && viewers.size && stillsEveryMs && !stillsTimer) {
        scheduleStill(Math.max(0, stillsEveryMs - (Date.now() - startedAt)));
      }
    }, delay);
  }

  function ensureStills(everyMs) {
    stillsEveryMs = everyMs;
    if (!stillsTimer && !stillsBusy) scheduleStill(0);
  }

  function reconcile() {
    if (stopped || paused) return;
    if (!lock) {
      ensureLock();
      return;
    }
    // Another Drawplate has the printer's stream now. Ours closes before anything else.
    if (lock.touch()) closeStream(false);
    if (calm()) {
      closeStream(false);
      if (viewers.size) ensureStills(calmIntervalMs);
      return;
    }
    if (!viewers.size) return;
    if (streamUnsupported) {
      ensureStills(stillsIntervalMs);
      return;
    }
    if (stream) return;
    if (!streamHealth.mayAttempt() || !isHealthy()) {
      stopStills();
      return;
    }
    // No more stills once a stream is due, or they would keep taking its place.
    stopStills();
    // A still is on its way, or the last request is closing. The next tick tries again.
    if (pullInFlight || webcam.size) return;
    busyElsewhere = !lock.acquire();
    // The other Drawplate has the webcam, and a still from here would be a second request to it.
    if (busyElsewhere) return;
    if (!startStream()) lock.release();
  }

  function goIdle() {
    idleTimer = null;
    if (viewers.size) return;
    clearInterval(tickTimer);
    tickTimer = null;
    stopStills();
    closeStream(false);
    if (!pullInFlight) lock?.release();
    busyElsewhere = false;
    streamUnsupported = false;
  }

  function removeViewer(viewer) {
    clearTimeout(viewer.stall);
    if (!viewers.delete(viewer) || viewers.size || stopped) return;
    clearTimeout(idleTimer);
    idleTimer = setTimeout(goIdle, idleCloseMs);
    idleTimer.unref?.();
  }

  function addViewer(_req, res) {
    if (stopped || paused || viewers.size >= maxViewers) {
      const error = paused ? 'Camera is disconnected.' : 'Camera viewer limit reached.';
      res.writeHead(503, { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store' });
      res.end(JSON.stringify({ ok: false, error }));
      return false;
    }
    res.writeHead(200, {
      'Content-Type': `multipart/x-mixed-replace; boundary=${OUT_BOUNDARY}`,
      'Cache-Control': 'no-store',
      Connection: 'close',
    });
    res.flushHeaders?.();
    const viewer = { res, blocked: false, stall: null };
    viewers.add(viewer);
    res.on('close', () => removeViewer(viewer));
    res.on('error', () => removeViewer(viewer));
    clearTimeout(idleTimer);
    idleTimer = null;
    if (!tickTimer) {
      tickTimer = setInterval(reconcile, tickMs);
      tickTimer.unref?.();
    }
    if (latest && frameAge() <= freshForMs()) writeFrame(viewer, framePart(latest.jpeg));
    reconcile();
    return true;
  }

  async function screen() {
    assertOpen();
    if (screenCache && Date.now() - screenCache.at < screenTtlMs) return screenCache;
    if (screenFailure && Date.now() - screenFailure.at < screenTtlMs) throw screenFailure.error;
    if (!screenInFlight) {
      const since = session;
      const grab = runShort(async () => {
        if (!isHealthy()) throw cameraError('unhealthy', 'Printer is not reachable.');
        try {
          const body = await getOnce(CAMERA_PATHS.screen);
          assertOpen(since);
          let result;
          if (body.subarray(0, 8).equals(PNG_SIGNATURE)) {
            result = { body: cropPngTop(body, screenMaskPct), contentType: 'image/png', mask: 'server' };
          } else if (isJpeg(body)) {
            // No JPEG codec without dependencies: the browser must apply the mask.
            result = { body, contentType: 'image/jpeg', mask: 'client' };
          } else {
            throw cameraError('bad-screen', 'Screen capture is neither PNG nor JPEG.', 502);
          }
          screenCache = { ...result, at: Date.now() };
          return screenCache;
        } catch (err) {
          assertOpen(since);
          if (err.upstreamStatus === 404) err.statusCode = 404;
          screenFailure = { at: Date.now(), error: err };
          throw err;
        }
      }).finally(() => {
        if (screenInFlight === grab) screenInFlight = null;
      });
      screenInFlight = grab;
    }
    return screenInFlight;
  }

  function state() {
    const age = frameAge();
    const fresh = age !== null && age <= Math.max(freshForMs(), stillsIntervalMs) * 2;
    let health = 'idle';
    if (fresh) health = 'live';
    else if (streamHealth.isOpen() || stillHealth.isOpen()) health = 'offline';
    else if (stillUnsupported) health = 'unsupported';
    else if (streamHealth.failures || stillHealth.failures) health = 'retrying';
    return {
      state: health,
      source: fresh ? latest.source : stream?.gotFrame ? 'stream' : 'none',
      viewers: viewers.size,
      frameAgeMs: age,
      calm: calm(),
      // Only there when it is so. Another Drawplate on this computer has the webcam.
      ...((busyElsewhere && !viewers.size && !lock?.activeElsewhere() ? (busyElsewhere = false) : busyElsewhere)
        ? { busyElsewhere: true }
        : {}),
    };
  }

  /** Drop every upstream request, viewer and cached image. */
  function release() {
    session += 1;
    clearInterval(tickTimer);
    tickTimer = null;
    clearTimeout(idleTimer);
    idleTimer = null;
    stopStills();
    closeStream(false);
    for (const req of requests) req.destroy();
    for (const waiter of [...waiters]) waiter(null);
    for (const { res, stall } of viewers) {
      clearTimeout(stall);
      if (res.destroy) res.destroy();
      else res.end();
    }
    viewers.clear();
    lock?.release();
    latest = null;
    screenCache = null;
    screenFailure = null;
    pullInFlight = null;
    screenInFlight = null;
  }

  /** Leave the printer's camera alone until `reconnect()`. */
  function disconnect() {
    if (stopped || paused) return;
    paused = true;
    release();
  }

  /** Undo `disconnect()`. Old failures do not delay the first new request. */
  function reconnect() {
    if (stopped || !paused) return;
    paused = false;
    streamUnsupported = false;
    stillUnsupported = false;
    streamHealth.success();
    stillHealth.success();
  }

  /** Shut down for good. */
  function stop() {
    if (stopped) return;
    stopped = true;
    release();
  }

  return { snapshot, screen, addViewer, state, disconnect, reconnect, stop };
}
