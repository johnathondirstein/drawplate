/**
 * Read-only views of the printer status for other devices: desk totem, WLED, Home Assistant,
 * SVG badges and the SSE event stream. Everything here is derived from a status the server already
 * has, so no client of these views can ever cause a printer request.
 * Zero npm dependencies (Node.js 20+ built-ins only).
 */
import { createHash } from 'node:crypto';
import { ACTIVE_STATES } from './u1-telemetry.mjs';

export const EVENTS_SCHEMA = 'drawplate.events/v1';
export const TOTEM_SCHEMA = 'drawplate.totem/v1';
export const MAX_SSE_CLIENTS = 8;
export const MAX_SSE_CLIENTS_PER_PEER = 3;
export const EVENT_TOPICS = ['status', 'layer', 'swap', 'sentinel', 'job'];
export const BADGE_KINDS = ['status', 'heads', 'sentinel'];

const RING_SIZE = 50;
const SAFE_PEEL_BED_C = 32;
const PEEL_STATES = new Set(['complete', 'standby', 'idle']);
const UNKNOWN_RGB = [200, 200, 200];
const VERMILION = [200, 67, 18];

const finite = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const whole = (v) => (finite(v) === null ? null : Math.round(v));
/** Printable ASCII only, so a small display can show it and the payload size stays bounded. */
const label = (v, max) => String(v ?? '').replace(/[^\x20-\x7e]/g, '').slice(0, max);

export function parseRgb(hex) {
  const match = /^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(String(hex ?? '').trim());
  return match ? match.slice(1).map((pair) => parseInt(pair, 16)) : UNKNOWN_RGB;
}

/**
 * How the run ended, once it has. It outranks the pre-flight answer given before the print, so a
 * passing pre-flight never stands in for a failed or partial audit.
 */
export function runOutcome(sentinel) {
  if (!sentinel || sentinel.enabled === false) return null;
  return ['VERIFIED', 'FAILED', 'INCOMPLETE', 'CANCELLED', 'ERROR'].includes(sentinel.finalOutcome)
    ? sentinel.finalOutcome
    : null;
}

/** States that only mean "nothing wrong so far" while the printer is being read. */
const FINE_SO_FAR = ['idle', 'checking', 'pass'];

/** The pre-flight state, overruled by a run that failed or could not be fully audited. */
function shownState(sentinel, online) {
  const outcome = runOutcome(sentinel);
  if (outcome === 'FAILED') return 'fail';
  if (outcome === 'INCOMPLETE' && sentinel.state !== 'fail') return 'warn';
  if (!online && outcome === null && FINE_SO_FAR.includes(sentinel?.state)) return 'unavailable';
  return sentinel?.state ?? null;
}

/**
 * `ok` means that nothing is wrong so far, not that the file was verified. `unknown` means that
 * nobody is looking: the check broke, Sentinel is paused or not there, or the printer is out of
 * reach. What was already wrong stays wrong then.
 */
export function sentinelLevel(sentinel, online = true) {
  const outcome = runOutcome(sentinel);
  if (sentinel?.state === 'fail' || sentinel?.registrationAlert || outcome === 'FAILED') return 'stop';
  if (sentinel?.state === 'warn' || outcome === 'INCOMPLETE' || outcome === 'ERROR') return 'warn';
  return online && FINE_SO_FAR.includes(sentinel?.state) ? 'ok' : 'unknown';
}

const isOnline = (status) => status.mode !== 'DISCONNECTED' && !status.stale;
/** The made-up print of --demo. Every view of it says so, and a live printer's views do not change. */
const isDemo = (status) => status.mode === 'RECORDED_DEMO';

/** A bed that is cold only because it has just started to heat is not safe to peel from. */
function isSafeToPeel(status) {
  const bed = finite(status.bedTempC);
  const heating = (finite(status.bedTargetC) ?? 0) !== 0;
  return isOnline(status) && PEEL_STATES.has(status.state) && bed !== null && bed < SAFE_PEEL_BED_C && !heating;
}

/** While the printer is out of reach, its last readings are not shown as if they were current. */
export function buildTotem(status, sentinel) {
  const online = isOnline(status);
  const live = online ? status : {};
  return {
    schema: TOTEM_SCHEMA,
    ...(isDemo(status) ? { demo: true } : {}),
    online,
    state: label(online ? status.state : 'disconnected', 16),
    pct: Math.floor(finite(live.progressPct) ?? 0),
    layer: whole(live.layer) ?? 0,
    totalLayers: whole(live.totalLayers) ?? 0,
    bedC: whole(live.bedTempC),
    cavityC: whole(live.cavityTempC),
    safePeel: isSafeToPeel(status),
    sentinel: sentinelLevel(sentinel, online),
    active: whole(live.activeHead) ?? 0,
    heads: [0, 1, 2, 3].map((idx) => {
      const [bay, head] = [status.bays?.[idx], status.heads?.[idx]];
      return {
        id: idx + 1,
        rgb: parseRgb(bay?.colorHex ?? head?.colorHex),
        mat: label(bay?.material, 16),
        t: online ? whole(head?.tempC) : null,
        tgt: online ? whole(head?.targetC) : null,
      };
    }),
  };
}

/** WLED JSON API state: one segment per head. A Sentinel stop takes over segment 0 and blinks. */
export function buildWled(totem) {
  const seg = totem.heads.map((head) => ({
    id: head.id - 1,
    on: true,
    bri: head.id === totem.active ? 255 : 40,
    col: [head.rgb],
    fx: 0,
  }));
  if (totem.sentinel === 'stop') seg[0] = { ...seg[0], bri: 255, col: [VERMILION], fx: 1 };
  return { ...(totem.demo ? { demo: true } : {}), on: totem.online, bri: totem.state === 'printing' ? 210 : 90, seg };
}

/** One flat object, so every Home Assistant sensor is a plain `value_json.<key>`. */
export function buildHomeAssistant(status, sentinel) {
  const online = isOnline(status);
  const live = online ? status : {};
  const flat = {
    state: online ? status.state : 'disconnected',
    online,
    mode: status.mode,
    job_name: live.jobName || null,
    progress_pct: finite(live.progressPct),
    layer: finite(live.layer),
    total_layers: finite(live.totalLayers),
    bed_temp_c: finite(live.bedTempC),
    bed_target_c: finite(live.bedTargetC),
    cavity_temp_c: finite(live.cavityTempC),
    safe_to_peel: isSafeToPeel(status),
    active_head: finite(live.activeHead),
    sentinel_state: shownState(sentinel, online),
    sentinel_outcome: runOutcome(sentinel),
    sentinel_coverage_truncated: Boolean(sentinel?.coverageTruncated),
    corexy_drift_mm: finite(live.corexy?.driftMm),
    dock_healthy: live.dockSummary?.healthy ?? null,
  };
  for (let n = 1; n <= 4; n += 1) {
    const [head, bay] = [live.heads?.[n - 1], live.bays?.[n - 1]];
    flat[`head_${n}_temp_c`] = finite(head?.tempC);
    flat[`head_${n}_target_c`] = finite(head?.targetC);
    flat[`head_${n}_material`] = bay?.material ?? null;
    flat[`head_${n}_color`] = bay?.colorHex ?? null;
    flat[`head_${n}_feed`] = bay?.feed ?? null;
    flat[`head_${n}_error_count`] = finite(bay?.counters?.errorCount);
  }
  return flat;
}

const XML_ENTITIES = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&apos;' };
/** Drops characters XML 1.0 cannot carry at all, then escapes the rest. */
const escapeXml = (v) =>
  String(v ?? '')
    .toWellFormed()
    .replace(/[^\t\n\r\x20-\ud7ff\ue000-\ufffd\u{10000}-\u{10ffff}]/gu, '')
    .replace(/[&<>"']/g, (c) => XML_ENTITIES[c]);

const GREY = '#6B6B70';
const GREEN = '#2F7D4F';
const AMBER = '#96650A';
const RED = '#C84312';
const textWidth = (text) => Math.ceil(text.length * 8.1) + 12;

function badge(name, title, valueWidth, color, value) {
  const nameWidth = textWidth(name);
  const width = nameWidth + valueWidth;
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="20" role="img" aria-label="${escapeXml(title)}">` +
    `<title>${escapeXml(title)}</title>` +
    `<rect width="${width}" height="20" rx="3" fill="#3A3A3F"/>` +
    `<path d="M${nameWidth} 0h${valueWidth - 3}a3 3 0 0 1 3 3v14a3 3 0 0 1-3 3h-${valueWidth - 3}z" fill="${color}"/>` +
    '<g fill="#fff" font-family="Verdana,Geneva,DejaVu Sans,sans-serif" font-size="13">' +
    `<text x="6" y="14.5">${escapeXml(name)}</text>${value(nameWidth)}</g></svg>`
  );
}

function textBadge(name, text, color) {
  return badge(name, `${name}: ${text}`, textWidth(text), color, (x) => `<text x="${x + 6}" y="14.5">${escapeXml(text)}</text>`);
}

/** Shields-style badge. Uses attributes only, because the server's CSP blocks inline styles. */
export function buildBadge(kind, status, sentinel) {
  const totem = buildTotem(status, sentinel);
  if (kind === 'status') {
    const text = ACTIVE_STATES.has(totem.state) ? `${totem.state} ${totem.pct}%` : totem.state;
    let color = GREY;
    if (totem.state === 'error') color = RED;
    else if (totem.state === 'paused') color = AMBER;
    else if (totem.state === 'printing' || totem.state === 'complete') color = GREEN;
    return textBadge(totem.demo ? 'Demo U1' : 'Snapmaker U1', text, color);
  }
  if (kind === 'sentinel') {
    const outcome = runOutcome(sentinel);
    const text = outcome?.toLowerCase() ?? (totem.sentinel === 'stop' ? 'STOP' : label(shownState(sentinel, totem.online) ?? 'unknown', 16));
    const good = outcome ? outcome === 'VERIFIED' : totem.online && sentinel?.state === 'pass';
    const color = { stop: RED, warn: AMBER }[totem.sentinel] ?? (good ? GREEN : GREY);
    return textBadge(totem.demo ? 'Demo sentinel' : 'sentinel', text, color);
  }
  const names = totem.heads.map((head, idx) => {
    const material = [...String(status.bays?.[idx]?.material ?? 'unknown')].slice(0, 40).join('');
    return `Head ${head.id}: ${material}${head.id === totem.active ? ' (active)' : ''}`;
  });
  const title = `${totem.demo ? 'Demo data. ' : ''}${names.join(', ')}`;
  return badge(totem.demo ? 'Demo heads' : 'U1 heads', title, 92, '#ECECEE', (x) =>
    totem.heads
      .map((head, idx) => {
        const cx = x + 13 + idx * 22;
        const hex = `#${head.rgb.map((c) => c.toString(16).padStart(2, '0')).join('').toUpperCase()}`;
        const ring = head.id === totem.active ? `<circle cx="${cx}" cy="10" r="8.5" fill="none" stroke="${RED}" stroke-width="2"/>` : '';
        return `<g><title>${escapeXml(names[idx])}</title><circle cx="${cx}" cy="10" r="6" fill="${hex}" stroke="${GREY}"/>${ring}</g>`;
      })
      .join('')
  );
}

export const etagOf = (body) => `"${createHash('sha256').update(body).digest('base64url').slice(0, 22)}"`;

export function etagMatches(ifNoneMatch, etag) {
  return String(ifNoneMatch ?? '')
    .split(',')
    .some((tag) => tag.trim() === '*' || tag.trim().replace(/^W\//, '') === etag);
}

const topicOf = (type) => type.split('.')[0];

/** Parses `?topics=status,layer`. Null when a name is unknown. */
export function parseTopics(raw) {
  if (raw === null) return new Set(EVENT_TOPICS);
  const topics = raw.split(',').map((s) => s.trim()).filter(Boolean);
  return topics.length > 0 && topics.every((t) => EVENT_TOPICS.includes(t)) ? new Set(topics) : null;
}

/**
 * Turns successive statuses into typed events and fans them out over SSE.
 *
 * `observe` is called after each poll and each Sentinel change, with or without listeners, so a
 * client that reconnects can catch up. The ring holds the last 50 events but only the newest
 * `status`, because each status replaces the one before it.
 */
export function createEventHub({
  getState,
  keepAliveMs = 15_000,
  stallMs = 60_000,
  maxClients = MAX_SSE_CLIENTS,
  maxPerPeer = MAX_SSE_CLIENTS_PER_PEER,
  // Starting from the clock keeps ids rising across a server restart.
  firstId = Date.now(),
} = {}) {
  const clients = new Set();
  let ring = [];
  let lastId = firstId;
  let prev = null;
  let peelPending = false;
  let keepAlive = null;
  let demo = false;

  function push(type, payload) {
    // An EventSource client never sees the greeting comment, so each event carries the label.
    const data = demo ? { demo: true, ...payload } : payload;
    lastId += 1;
    if (type === 'status') ring = ring.filter((e) => e.type !== 'status');
    ring.push({ id: lastId, type, json: JSON.stringify(data) });
    if (ring.length > RING_SIZE) ring.shift();
  }

  const frame = ({ type, json }, id) => `id: ${id}\nevent: ${type}\ndata: ${json}\n\n`;

  /**
   * True while this client has not taken what it was sent. One that takes nothing for `stallMs` is
   * gone, asleep or stuck. It would hold one of the few places for good, so it is let go. A live
   * EventSource connects again by itself and catches up.
   */
  function isBehind(client) {
    if (!client.res.writableNeedDrain) return false;
    if (!client.stalled) {
      client.stalled = setTimeout(() => client.res.destroy(), stallMs);
      client.stalled.unref();
    }
    return true;
  }

  function caughtUp(client) {
    clearTimeout(client.stalled);
    client.stalled = null;
  }

  /** Send what this client has not seen. A slow client skips frames and resumes on `drain`. */
  function pump(client) {
    for (const event of ring) {
      if (event.id <= client.sentId) continue;
      if (isBehind(client)) return;
      if (client.topics.has(topicOf(event.type))) client.res.write(frame(event, event.id));
      client.sentId = event.id;
    }
  }

  function snapshot() {
    const { status, sentinel } = getState();
    demo = isDemo(status);
    const swaps = status.swaps;
    return {
      totem: buildTotem(status, sentinel),
      job: status.jobName || null,
      swapCount: swaps?.count ?? 0,
      swapEvents: swaps?.events ?? [],
      sentinel,
    };
  }

  function sentinelAlert(next) {
    const level = next.totem.sentinel;
    if (level !== 'warn' && level !== 'stop') return null;
    const { registrationAlert, topViolation, bedMeshCheck, filename, state } = next.sentinel;
    const outcome = runOutcome(next.sentinel);
    const audit = outcome === 'FAILED' || outcome === 'INCOMPLETE' ? `RUN_AUDIT_${outcome}` : null;
    const code = registrationAlert?.code ?? audit ?? topViolation?.code ?? bedMeshCheck?.reason ?? null;
    return {
      level,
      state,
      code,
      reason: registrationAlert?.reason ?? null,
      detail: registrationAlert?.detail ?? topViolation?.detail ?? null,
      action: registrationAlert?.action ?? null,
      job: filename ?? null,
    };
  }

  function jobMilestone(from, to, sameJob) {
    if (to === 'printing' && !sameJob) return 'started';
    if (from === to) return null;
    if (to === 'printing') return from === 'paused' ? 'resumed' : 'started';
    return { paused: 'paused', complete: 'complete', cancelled: 'cancelled', error: 'error' }[to] ?? null;
  }

  function observe() {
    const next = snapshot();
    const { totem, job } = next;
    const alert = sentinelAlert(next);
    next.alertKey = alert && JSON.stringify([alert.level, alert.code, alert.reason, alert.job]);
    const first = prev === null;
    const before = prev ?? next;
    prev = next;

    if (first || JSON.stringify(totem) !== JSON.stringify(before.totem)) push('status', totem);
    // The first look sets the baseline. An alert that is already active still has to go out.
    if (alert && (first || next.alertKey !== before.alertKey)) push('sentinel.alert', alert);
    if (ACTIVE_STATES.has(totem.state)) peelPending = true;

    // Losing and regaining the printer is not a change in the print.
    const reference = first ? null : before.totem.online ? before : before.lastOnline;
    if (!totem.online) {
      next.lastOnline = reference;
      pumpAll();
      return;
    }
    if (!reference) {
      // A finished print is still cooling down, so its safe_to_peel is yet to come.
      if (totem.state === 'complete' && !totem.safePeel) peelPending = true;
    } else {
      const sameJob = reference.job === job;
      const milestone = jobMilestone(reference.totem.state, totem.state, sameJob);
      if (milestone) push('job.milestone', { milestone, job, layer: totem.layer, totalLayers: totem.totalLayers });
      if (ACTIVE_STATES.has(totem.state) && totem.layer > 0 && !(sameJob && totem.layer === reference.totem.layer)) {
        push('layer.changed', { layer: totem.layer, totalLayers: totem.totalLayers, pct: totem.pct, job });
      }
      const seen = sameJob && next.swapCount >= reference.swapCount ? reference.swapCount : 0;
      const fresh = next.swapCount - seen;
      for (const swap of fresh > 0 ? next.swapEvents.slice(-fresh) : []) push('swap.completed', { ...swap, job });
    }
    if (totem.safePeel && peelPending) {
      peelPending = false;
      push('job.milestone', { milestone: 'safe_to_peel', job, bedC: totem.bedC });
    }
    pumpAll();
  }

  function pumpAll() {
    for (const client of clients) pump(client);
  }

  function ping() {
    for (const client of clients) if (!isBehind(client)) client.res.write(': ping\n\n');
  }

  /** Why this peer cannot connect right now, or null. */
  function refusal(peer) {
    if (clients.size >= maxClients) return `All ${maxClients} event streams are in use.`;
    if ([...clients].filter((c) => c.peer === peer).length >= maxPerPeer) {
      return `This device already has ${maxPerPeer} event streams open.`;
    }
    return null;
  }

  /** Attach a response whose headers were already written. */
  function add(res, { peer, topics, lastEventId = null, greeting = '' }) {
    // A new client starts from now. A returning one gets what it missed, or everything that is left
    // when its id is not one of ours.
    const start = lastEventId ?? lastId;
    const client = { res, peer, topics, sentId: start <= lastId ? start : 0, stalled: null };
    const status = ring.find((e) => e.type === 'status');
    clients.add(client);
    res.on('drain', () => {
      caughtUp(client);
      pump(client);
    });
    res.on('close', () => {
      caughtUp(client);
      clients.delete(client);
      if (clients.size === 0) {
        clearInterval(keepAlive);
        keepAlive = null;
      }
    });
    if (!keepAlive) {
      keepAlive = setInterval(ping, keepAliveMs);
      keepAlive.unref();
    }
    res.write(`: ${EVENTS_SCHEMA} ${greeting}\nretry: 5000\n\n`);
    // Every connection opens with the current status. The pump sends it if it is still unseen.
    if (topics.has('status') && status && status.id <= client.sentId) res.write(frame(status, client.sentId));
    pump(client);
  }

  function close() {
    clearInterval(keepAlive);
    keepAlive = null;
    const open = [...clients];
    clients.clear();
    for (const client of open) {
      caughtUp(client);
      client.res.end();
    }
  }

  return { observe, add, refusal, close, clientCount: () => clients.size };
}
