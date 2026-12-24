/**
 * What went wrong between this page and the printer, and when the built-in example
 * may stand in. It never does so because one request failed.
 */

/** What the first health request found. */
export type Health =
  /** A Drawplate server answered. */
  | 'cockpit'
  /** Something answered, and it is not one. A static copy of this site has no server to wait for. */
  | 'absent'
  /** Nothing answered. A local server is expected, so keep trying. */
  | 'unreachable';

/** `response` is null when the request itself failed or timed out. */
export function classifyHealth(response: { status: number; body?: unknown } | null): Health {
  if (!response) return 'unreachable';
  const { status, body } = response;
  if (status >= 500 || status === 408 || status === 429) return 'unreachable';
  const health = body as { service?: unknown; readOnly?: unknown } | null | undefined;
  return status < 300 && health?.service === 'drawplate-cockpit' && health.readOnly
    ? 'cockpit'
    : 'absent';
}

export type Trouble = 'host_unreachable' | 'printer_unreachable' | 'user_disconnected' | 'access_denied' | 'stale_reading';

/** These GETs read the home computer's cache. They never make the printer poll faster. */
export const FIRST_READING_POLL_MS = 400;
export const FIRST_READING_MS = 8000;

/** Only a newly opened file may take the first available setup. An existing one stays put. */
export function setupAtOpen(
  source: object | undefined,
  locked: object | undefined,
  link: { autoSync: boolean; initializing: boolean; busy: boolean; badgeState: string },
) {
  if (!source) return 'closed';
  if (source === locked) return 'locked';
  if (link.autoSync && (link.initializing || link.busy || link.badgeState === 'connecting'))
    return 'waiting';
  return 'take';
}

/** A cached "connecting" response cannot keep a spinner going forever. */
export function firstReadingWindow() {
  let since: number | undefined;
  return (pending: boolean | undefined, now = performance.now()) => {
    if (!pending) {
      since = undefined;
      return false;
    }
    since ??= now;
    return now - since < FIRST_READING_MS;
  };
}

/** Includes the reply body. Never repeat a user action when a reply is lost. */
export async function cockpitPost<T>(
  url: string,
  body: string | Uint8Array<ArrayBuffer>,
  deadline: AbortSignal,
) {
  const res = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': typeof body === 'string' ? 'application/json' : 'application/octet-stream' },
    body,
    signal: deadline,
  });
  const json = (await res.json()) as T;
  deadline.throwIfAborted();
  return { res, json };
}

/** Both timestamps come from the home computer. A phone's wall clock can be hours off. */
export function readingAgeMs(observedAtIso: string | undefined, headers: Headers): number | null {
  const observed = Date.parse(observedAtIso ?? '');
  if (!Number.isFinite(observed)) return null;
  const explicit = headers.get('X-Drawplate-Reading-Age-Ms');
  if (explicit !== null) {
    const age = Number(explicit);
    return explicit.trim() && Number.isSafeInteger(age) && age >= 0 ? age : null;
  }
  // Older servers have only an HTTP Date, rounded down to the whole second.
  const sent = Date.parse(headers.get('Date') ?? '');
  return Number.isFinite(sent) && observed < sent + 1000 ? Math.max(0, sent - observed) : null;
}

/** `hostAnswering` is false when the last request to the Drawplate computer failed. */
export function troubleOf(
  status: { mode?: string; stale?: boolean; disconnectedByUser?: boolean; connectionIssue?: string } | null | undefined,
  hostAnswering: boolean,
): Trouble | null {
  if (!hostAnswering) return 'host_unreachable';
  if (status?.disconnectedByUser) return 'user_disconnected';
  if (status?.connectionIssue === 'access_denied' || status?.connectionIssue === 'stale_reading')
    return status.connectionIssue;
  return status?.mode === 'DISCONNECTED' || status?.stale ? 'printer_unreachable' : null;
}

export const TROUBLE_WORDS: Record<Trouble, string> = {
  host_unreachable:
    "We can't reach the computer that runs Drawplate. Check that it is on and on this network. Drawplate tries again every few seconds.",
  printer_unreachable:
    'Drawplate is running, but it cannot reach your U1. Check that the printer is on. Drawplate tries again every few seconds.',
  access_denied:
    'Your U1 refused the connection. Check that this computer has permission to read the printer.',
  stale_reading:
    'Waiting for an update from your U1. Drawplate will check again automatically.',
  user_disconnected:
    'You disconnected Drawplate from your U1. It will not try again until you choose Reconnect.',
};

/** "Last reading at 14:02:11", or that there has been none. */
export function lastReadWords(at: number | null | undefined, now = Date.now()): string {
  if (!at) return 'No reading from your U1 yet.';
  const then = new Date(at);
  const clock = then.toLocaleTimeString([], {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
  return new Date(now).toDateString() === then.toDateString()
    ? `Last reading at ${clock}.`
    : `Last reading on ${then.toLocaleDateString()} at ${clock}.`;
}

/**
 * Tells one print from another with the same file name. A new run starts when the name or size
 * changes, the print time or progress goes back, or a print that had ended is printing again.
 */
export type Run = { name: string; size: number | null; printS: number | null; progress: number | null; state: string };

export const runOf = (status: {
  jobName?: string;
  state?: string;
  progressPct?: number | null;
  job?: { sizeBytes: number | null; printS: number | null } | null;
}): Run => ({
  name: status.jobName ?? '',
  size: status.job?.sizeBytes ?? null,
  printS: status.job?.printS ?? null,
  progress: status.progressPct ?? null,
  state: status.state ?? '',
});

const ENDED = ['complete', 'cancelled', 'canceled', 'error'];

export function sameRun(before: Run, after: Run): boolean {
  if (before.name !== after.name) return false;
  if (before.size !== null && after.size !== null && before.size !== after.size) return false;
  if (before.printS !== null && after.printS !== null && after.printS < before.printS - 0.01)
    return false;
  if (before.progress !== null && after.progress !== null && after.progress < before.progress - 1)
    return false;
  return !(ENDED.includes(before.state) && after.state === 'printing');
}
