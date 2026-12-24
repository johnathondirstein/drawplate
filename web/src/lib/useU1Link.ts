import {
  createContext,
  createElement,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { flushSync } from 'react-dom';
import { onPublicSite } from './basics';
import { cockpitPost, FIRST_READING_MS, FIRST_READING_POLL_MS, firstReadingWindow, troubleOf, type Trouble } from './printerLink';
import type { BayStatus } from './watch';

export type BedMeshBounds = {
  min: [number, number];
  max: [number, number];
  profileName: string;
};

export type OrcaBridgeStatus = {
  available: boolean;
  binaryPath: string | null;
  /** Every Orca install found, and why the selected one is used. Absent from older servers. */
  candidates?: { path: string; version: string | null; selected: boolean }[];
  selectionSource?: 'env' | 'default' | 'none';
  paired: boolean;
  enabled: boolean;
  sentinelEnabled: boolean;
  sliceBusy: boolean;
  disabledBy: 'demo' | 'cli' | 'user' | null;
};

export type SentinelTopViolation = {
  line: number;
  code: string;
  detail: string;
};

export type SentinelStatus = {
  enabled: boolean;
  state: 'idle' | 'checking' | 'pass' | 'warn' | 'fail' | 'paused' | 'error';
  filename: string | null;
  receiptId: string | null;
  verdict: string | null;
  violationCount: number | null;
  topViolation: SentinelTopViolation | null;
  bedMeshOk: boolean | null;
  /** Whether the loaded spools can print this file. Null when they could not be compared. */
  headContractOk?: boolean | null;
  registrationAlert?: {
    code: string;
    reason: string;
    action: string;
    detail?: string;
  } | null;
  checkedAt: string | null;
  timing: 'before-layer-1' | 'late' | 'unknown' | null;
  sealedReceipt: {
    schema: string;
    verdict: string;
    chainSha256: string;
    passed: boolean;
  } | null;
  error: string | null;
  disabledBy?: string | null;
  auditing?: boolean;
  /* How the run ended and what was lost on the way. Absent from older servers. */
  finalOutcome?: string | null;
  coverageTruncated?: boolean;
  capturedRows?: number | null;
  omittedRows?: number | null;
  firstOmittedAt?: string | number | null;
  continuityConfirmed?: boolean | null;
  connectionGap?: boolean;
  /** Joined after the print started, so nothing was checked before Layer 1. */
  coldAttached?: boolean;
};

export type LinkApiPayload = {
  ok: boolean;
  demoMode: boolean;
  u1HostConfigured: boolean;
  u1Connected: boolean;
  connecting?: boolean;
  mode: 'LIVE' | 'RECORDED_DEMO' | 'DISCONNECTED';
  stale: boolean;
  observedAtIso?: string;
  readingAgeMs?: number | null;
  connectionIssue?: 'access_denied' | 'stale_reading';
  state: string;
  jobName: string;
  /** Null when the printer does not say. */
  layer: number | null;
  totalLayers: number | null;
  bays: BayStatus[];
  bedMesh: BedMeshBounds | null;
  orca: OrcaBridgeStatus;
  sentinel: SentinelStatus;
};

export type SliceVerifyResponse = {
  ok: boolean;
  verdict: 'PASS' | 'FAIL' | 'INCOMPLETE' | 'INVALID';
  receipt?: { receiptId: string; schema: string };
  report?: {
    verdict: string;
    totalViolationCount: number;
    violations?: { line: number; code: string; detail: string }[];
  };
  bedMeshCheck?: {
    ok: boolean | null;
    reason: string;
  };
  patched: boolean;
  output3mfBase64: string | null;
  /** Opens the checked file from the bridge's own copy, without sending it back. */
  checkedRefId?: string | null;
  checkedScope?: 'all_plates' | 'single_plate';
  plateCount?: number | null;
  placementBlockers?: { plate: number; message: string }[];
  effectiveSettingsAudit?: { blocking?: string[]; drift?: string[] };
  setupIssue?: string;
  elapsedMs: number;
  error?: string;
};

export type LinkBadgeState = 'connecting' | 'live' | 'paused' | 'off' | 'demo' | 'offline' | 'none';

const SYNC_KEY = 'drawplate.u1sync.v1';
const POLL_MS = 2000;
const FRESH_MS = 5000;
// Leave room for the bridge's own work and for the response. A tower move can require two slices.
const UPDATE_MS = 8_000;
const OPEN_MS = 45_000;
const RETRY_MS = 105_000;
const SLICE_MS = 255_000;

/** A suspended tab can wake before its expiration timers fire. Invalidate before the first frame
 * and restart a read. An offline event is a hint to recheck, not proof the LAN is unavailable. */
export function useConnectionWake(invalidate: () => void) {
  const [cycle, restart] = useState(0);
  useEffect(() => {
    const changed = () => flushSync(() => {
      invalidate();
      restart((n) => n + 1);
    });
    document.addEventListener('visibilitychange', changed);
    document.addEventListener('resume', changed);
    window.addEventListener('offline', changed);
    window.addEventListener('online', changed);
    return () => {
      document.removeEventListener('visibilitychange', changed);
      document.removeEventListener('resume', changed);
      window.removeEventListener('offline', changed);
      window.removeEventListener('online', changed);
    };
  }, [invalidate]);
  return cycle;
}

function readAutoSync(): boolean {
  try {
    const raw = localStorage.getItem(SYNC_KEY);
    return raw === null ? true : raw === '1';
  } catch {
    return true;
  }
}

function writeAutoSync(next: boolean) {
  try {
    localStorage.setItem(SYNC_KEY, next ? '1' : '0');
  } catch {
    // Storage may be unavailable in private browsing.
  }
}

const DEFAULT_ORCA: OrcaBridgeStatus = {
  available: false,
  binaryPath: null,
  paired: false,
  enabled: false,
  sentinelEnabled: false,
  sliceBusy: false,
  disabledBy: 'demo',
};

const DEFAULT_SENTINEL: SentinelStatus = {
  enabled: false,
  state: 'paused',
  filename: null,
  receiptId: null,
  verdict: null,
  violationCount: null,
  topViolation: null,
  bedMeshOk: null,
  checkedAt: null,
  timing: null,
  sealedReceipt: null,
  error: null,
  disabledBy: 'demo',
};

export type U1LinkValue = {
  /** Waiting for a current setup on first load or wake. Never invalidates an open model. */
  initializing: boolean;
  hasServer: boolean;
  isLoopback: boolean;
  badgeState: LinkBadgeState;
  trouble: Trouble | null;
  justConnected: boolean;
  clearJustConnected: () => void;
  demoMode: boolean;
  u1HostConfigured: boolean;
  u1Connected: boolean;
  mode: 'LIVE' | 'RECORDED_DEMO' | 'DISCONNECTED' | 'NONE';
  stale: boolean;
  lastReadAt: number | null;
  bays: BayStatus[];
  bedMesh: BedMeshBounds | null;
  orca: OrcaBridgeStatus;
  sentinel: SentinelStatus;
  autoSync: boolean;
  busy: boolean;
  error: string | null;
  setAutoSync: (next: boolean) => void;
  setU1Connected: (next: boolean) => Promise<void>;
  setSentinelEnabled: (next: boolean) => Promise<void>;
  setOrcaEnabled: (next: boolean) => Promise<void>;
  /** Reads the current job from the printer again and checks it again. It only reads. */
  retrySentinel: () => Promise<{ ok: boolean; error?: string }>;
  openInOrca: (
    bytes: Uint8Array,
    name: string,
    ref?: string | null,
    signal?: AbortSignal,
  ) => Promise<{ ok: boolean; filename?: string; error?: string }>;
  sliceAndVerify: (
    bytes: Uint8Array,
    opts?: { autoPatch?: boolean; nozzleMm?: number; polymers?: string[]; inferredMaterials?: 'live' | 'archive' },
    signal?: AbortSignal,
  ) => Promise<SliceVerifyResponse>;
  refresh: () => Promise<void>;
};

const NOOP_ASYNC = async () => undefined;

const DEFAULT_LINK: U1LinkValue = {
  initializing: false,
  hasServer: false,
  isLoopback: false,
  badgeState: 'none',
  trouble: null,
  justConnected: false,
  clearJustConnected: () => undefined,
  demoMode: false,
  u1HostConfigured: false,
  u1Connected: false,
  mode: 'NONE',
  stale: true,
  lastReadAt: null,
  bays: [],
  bedMesh: null,
  orca: DEFAULT_ORCA,
  sentinel: DEFAULT_SENTINEL,
  autoSync: true,
  busy: false,
  error: null,
  setAutoSync: () => undefined,
  setU1Connected: NOOP_ASYNC,
  setSentinelEnabled: NOOP_ASYNC,
  setOrcaEnabled: NOOP_ASYNC,
  retrySentinel: async () => ({ ok: false, error: 'Local server not connected.' }),
  openInOrca: async () => ({ ok: false, error: 'Local server not connected.' }),
  sliceAndVerify: async () => {
    throw new Error('Local server not connected.');
  },
  refresh: NOOP_ASYNC,
};

const U1LinkContext = createContext<U1LinkValue>(DEFAULT_LINK);

export function U1LinkProvider({ children }: { children: ReactNode }) {
  const [initializing, setInitializing] = useState(true);
  const [hasServer, setHasServer] = useState(false);
  // A static site never answers this route. Once it has answered, missing routes are an outage.
  const foundServer = useRef(false);
  const [data, setData] = useState<LinkApiPayload | null>(null);
  const [lastReadAt, setLastReadAt] = useState<number | null>(null);
  const [missedPolls, setMissedPolls] = useState(0);
  const [autoSync, setAutoSyncState] = useState<boolean>(readAutoSync);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [justConnected, setJustConnected] = useState(false);
  const [expired, setExpired] = useState(false);
  const cycle = useConnectionWake(useCallback(() => {
    setExpired(true);
    setInitializing(true);
  }, []));
  const prevBadgeRef = useRef<LinkBadgeState>('none');
  const pending = useRef(false);
  const firstRead = useMemo(firstReadingWindow, []);
  const revision = useRef(0);
  const updating = useRef(false);
  const checking = useRef(false);
  const opening = useRef(false);

  const isLoopback = useMemo(() => {
    if (typeof window === 'undefined') return false;
    const h = window.location.hostname;
    return h === '127.0.0.1' || h === 'localhost' || h === '[::1]';
  }, []);

  const setAutoSync = useCallback((next: boolean) => {
    setAutoSyncState(next);
    writeAutoSync(next);
  }, []);

  // A successful request to the home computer does not mean it has just seen the printer.
  const receive = useCallback((reply: LinkApiPayload) => {
    pending.current = firstRead(reply.connecting);
    if (!reply.u1Connected || reply.demoMode || reply.connectionIssue === 'access_denied')
      setInitializing(false);
    if (reply.connecting) {
      setData({ ...reply, connecting: pending.current, stale: true });
      setExpired(true);
      return;
    }
    setData(reply);
    if (reply.mode !== 'LIVE' || reply.stale) return;
    // Older versions of the link route did not send a reading age.
    const age = reply.readingAgeMs === undefined ? 0 : reply.readingAgeMs;
    const fresh = age !== null && Number.isFinite(age) && age >= 0 && age <= FRESH_MS;
    setExpired(!fresh);
    if (fresh) {
      setInitializing(false);
      setLastReadAt(Date.now() - age);
    }
  }, [firstRead]);

  useEffect(() => {
    if (data?.mode !== 'LIVE' || data.stale) return;
    const remaining = FRESH_MS - (data.readingAgeMs ?? 0);
    const timer = window.setTimeout(() => setExpired(true), Math.max(0, remaining + 1));
    return () => clearTimeout(timer);
  }, [data]);

  const pollOnce = useCallback(async (signal?: AbortSignal, manual = false) => {
    if (typeof window === 'undefined' || onPublicSite()) {
      return false;
    }
    // An older response must not bring back a disconnected printer or a previous job.
    if (updating.current) return true;
    const request = ++revision.current;
    const superseded = () => signal?.aborted || request !== revision.current;
    const started = performance.now();
    try {
      const res = await fetch('/v1/link', {
        cache: 'no-store',
        signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(3000)]) : AbortSignal.timeout(3000),
      });
      if (superseded()) return true;
      if (!foundServer.current && (res.status === 404 || res.status === 405)) return false;
      if (res.status === 401) {
        setInitializing(false);
        pending.current = false;
        foundServer.current = true;
        setHasServer(true);
        setMissedPolls((n) => n + 1);
        return true;
      }
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = (await res.json().catch((error) => {
        // Static hosts may return the HTML home page for unknown paths.
        if (error instanceof SyntaxError) return null;
        throw error;
      })) as LinkApiPayload | null;
      if (superseded()) return true;
      if (!json || json.ok !== true || !json.orca || !json.sentinel) {
        if (!foundServer.current) return false;
        throw new Error('No link reading');
      }
      foundServer.current = true;
      setHasServer(true);
      if (typeof json.readingAgeMs === 'number')
        json.readingAgeMs += Math.ceil(performance.now() - started);
      receive(json);
      setMissedPolls(0);
      if (manual) setError(null);
      return true;
    } catch {
      if (superseded()) return true;
      pending.current = false;
      if (manual) setError('Drawplate could not refresh the connection. Check your network and try again.');
      setMissedPolls((n) => n + 1);
      return true;
    }
  }, [receive]);

  useEffect(() => {
    let closed = false;
    let timer = 0;
    const controller = new AbortController();
    // One missed poll, particularly on wake, is not a reason to freeze old spool settings.
    const deadline = window.setTimeout(() => setInitializing(false), FIRST_READING_MS);

    async function loop() {
      const keepGoing = await pollOnce(controller.signal);
      if (closed) return;
      if (!keepGoing) {
        setInitializing(false);
        return;
      }
      timer = window.setTimeout(loop, pending.current ? FIRST_READING_POLL_MS : POLL_MS);
    }
    void loop();
    return () => {
      closed = true;
      revision.current++;
      controller.abort();
      clearTimeout(timer);
      clearTimeout(deadline);
    };
  }, [pollOnce, cycle]);

  const badgeState: LinkBadgeState = useMemo(() => {
    // A server that never answered is still being asked, so it is not the same as none.
    if (!data) return missedPolls >= 2 ? 'offline' : 'none';
    if (!hasServer) return 'none';
    if (data.demoMode) return 'demo';
    if (missedPolls > 0) return 'offline';
    if (!data.u1Connected) return 'off';
    if (data.connecting) return 'connecting';
    if (data.mode === 'DISCONNECTED' || data.stale || expired) return 'offline';
    if (data.mode === 'LIVE') return autoSync ? 'live' : 'paused';
    return 'offline';
  }, [hasServer, data, expired, missedPolls, autoSync]);

  /** Which part of the way to the printer is down, when one is. */
  const trouble: Trouble | null =
    badgeState === 'off'
      ? 'user_disconnected'
      : badgeState !== 'offline'
        ? null
        : troubleOf(data, !missedPolls) ?? 'stale_reading';

  useEffect(() => {
    const prev = prevBadgeRef.current;
    if (badgeState === 'live' && prev !== 'live') {
      setJustConnected(true);
    }
    prevBadgeRef.current = badgeState;
  }, [badgeState]);

  const clearJustConnected = useCallback(() => setJustConnected(false), []);

  const postLink = useCallback(async (patch: Record<string, boolean>) => {
    if (updating.current) return;
    updating.current = true;
    ++revision.current;
    setBusy(true);
    setError(null);
    try {
      const { res, json } = await cockpitPost<LinkApiPayload>(
        '/v1/link', JSON.stringify(patch), AbortSignal.timeout(UPDATE_MS),
      );
      if (!res.ok || !json?.ok || !json.orca || !json.sentinel) {
        setError(res.status === 401
          ? 'Enter your Drawplate PIN and try again.'
          : 'The setting did not change. Check the connection and try again.');
        return;
      }
      receive(json);
      setMissedPolls(0);
    } catch {
      setError('No reply from Drawplate. Check the switch before you try again.');
    } finally {
      updating.current = false;
      setBusy(false);
    }
  }, [receive]);

  const setU1Connected = useCallback((next: boolean) => postLink({ u1Connected: next }), [postLink]);
  const setSentinelEnabled = useCallback(
    (next: boolean) => postLink({ sentinelEnabled: next }),
    [postLink],
  );
  const setOrcaEnabled = useCallback((next: boolean) => postLink({ orcaEnabled: next }), [postLink]);

  const retrySentinel = useCallback(async () => {
    if (checking.current) return { ok: false, error: 'Drawplate is already checking this print.' };
    checking.current = true;
    const startedAt = revision.current;
    try {
      const res = await fetch('/v1/sentinel/retry', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
        signal: AbortSignal.timeout(RETRY_MS),
      });
      const json = (await res.json()) as LinkApiPayload & { error?: string };
      if (!res.ok || !json?.ok || !json.sentinel || !json.orca) {
        return { ok: false, error: json?.error || 'Check the connection to your U1 and try again.' };
      }
      if (!updating.current && startedAt === revision.current) {
        ++revision.current;
        receive(json);
      } else void pollOnce();
      if (json.sentinel.state === 'error')
        return { ok: false, error: 'The live file could not be checked. Check the connection and try again.' };
      return { ok: true };
    } catch {
      return { ok: false, error: 'No result yet. Look for a new reading before checking again.' };
    } finally {
      checking.current = false;
    }
  }, [receive, pollOnce]);

  const openInOrca = useCallback(async (
    bytes: Uint8Array,
    name: string,
    ref?: string | null,
    signal?: AbortSignal,
  ) => {
    if (opening.current) return { ok: false, error: 'Snapmaker Orca is already opening a file.' };
    opening.current = true;
    try {
      const timeout = AbortSignal.timeout(OPEN_MS);
      const deadline = signal ? AbortSignal.any([timeout, signal]) : timeout;
      const post = (qs: string, body: Uint8Array<ArrayBuffer>) =>
        cockpitPost<{ ok?: boolean; filename?: string; error?: string }>(
          `/v1/orca/open?${qs}`, body, deadline,
        );
      const named = `name=${encodeURIComponent(name)}`;
      let sent = ref ? await post(`${named}&ref=${encodeURIComponent(ref)}`, new Uint8Array()) : null;
      // Only a definite missing reference warrants sending the file instead. Never retry a timeout.
      if (!sent || sent.res.status === 404 || sent.res.status === 410)
        sent = await post(named, bytes.slice());
      const { res, json } = sent;
      if (!res.ok || !json?.ok)
        return { ok: false, error: 'Save the file and open it in Snapmaker Orca.' };
      return { ok: true, filename: json.filename };
    } catch {
      return { ok: false, error: 'No reply from Drawplate. Check Snapmaker Orca before opening the file again.' };
    } finally {
      opening.current = false;
    }
  }, []);

  const sliceAndVerify = useCallback(
    async (
      bytes: Uint8Array,
      opts: { autoPatch?: boolean; nozzleMm?: number; polymers?: string[]; inferredMaterials?: 'live' | 'archive' } = {},
      signal?: AbortSignal,
    ): Promise<SliceVerifyResponse> => {
      const qs = new URLSearchParams();
      if (opts.autoPatch) qs.set('autoPatch', '1');
      if (opts.nozzleMm) qs.set('nozzle', String(opts.nozzleMm));
      if (opts.polymers?.length === 4) {
        qs.set('polymers', opts.polymers.join(','));
        if (opts.inferredMaterials) qs.set('inferredMaterials', opts.inferredMaterials);
      }
      const url = '/v1/orca/slice-verify' + (qs.toString() ? `?${qs.toString()}` : '');
      const timeout = AbortSignal.timeout(SLICE_MS);
      const deadline = signal ? AbortSignal.any([timeout, signal]) : timeout;
      const { res, json } = await cockpitPost<SliceVerifyResponse>(url, bytes.slice(), deadline)
        .catch(() => {
          if (signal?.aborted) throw signal.reason;
          throw new Error('No result came back. Check your connection and try again.');
        });
      if (!res.ok || !json?.ok || !['PASS', 'FAIL', 'INCOMPLETE', 'INVALID'].includes(json.verdict)) {
        throw new Error(res.status === 409
          ? 'Check whether Snapmaker Orca is busy, then try again.'
          : 'Check the project in Snapmaker Orca and try again.');
      }
      return json;
    },
    [],
  );

  const value = useMemo<U1LinkValue>(
    () => ({
      initializing,
      hasServer,
      isLoopback,
      badgeState,
      trouble,
      justConnected,
      clearJustConnected,
      demoMode: data?.demoMode ?? false,
      u1HostConfigured: data?.u1HostConfigured ?? false,
      u1Connected: data?.u1Connected ?? false,
      mode: data?.mode ?? 'NONE',
      stale: badgeState === 'connecting' || badgeState === 'offline' || (data?.stale ?? true),
      lastReadAt,
      bays: data?.bays ?? [],
      bedMesh: data?.bedMesh ?? null,
      orca: data?.orca ?? DEFAULT_ORCA,
      // A cached PASS is not a live check. Never hide a stop or a completed receipt.
      sentinel: (badgeState === 'connecting' || badgeState === 'offline' || badgeState === 'off') &&
        data && !data.sentinel.sealedReceipt && data.sentinel.bedMeshOk !== false &&
        data.sentinel.registrationAlert?.action !== 'CANCEL_DO_NOT_RESUME' &&
        (data.sentinel.state === 'pass' || data.sentinel.state === 'checking')
          ? { ...data.sentinel, state: 'idle' as const } : data?.sentinel ?? DEFAULT_SENTINEL,
      autoSync,
      busy,
      error,
      setAutoSync,
      setU1Connected,
      setSentinelEnabled,
      setOrcaEnabled,
      retrySentinel,
      openInOrca,
      sliceAndVerify,
      refresh: async () => {
        await pollOnce(undefined, true);
      },
    }),
    [
      initializing,
      hasServer,
      isLoopback,
      badgeState,
      trouble,
      justConnected,
      clearJustConnected,
      data,
      lastReadAt,
      autoSync,
      busy,
      error,
      setAutoSync,
      setU1Connected,
      setSentinelEnabled,
      setOrcaEnabled,
      retrySentinel,
      openInOrca,
      sliceAndVerify,
      pollOnce,
    ],
  );

  return createElement(U1LinkContext.Provider, { value }, children);
}

export function useU1Link() {
  return useContext(U1LinkContext);
}
