import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { known } from './drawplate';
import {
  detectedSetupDiff,
  fileSetups,
  setupForFile,
  type FileSetup,
  follow,
  KEY,
  parseStored,
  readBays,
  sameSetup,
  saveSetup,
  type Followed,
  type MyU1,
  type Stored,
} from './setupStore';
import { useU1Link } from './useU1Link';

export type { MyU1 };

export const STOCK_U1: MyU1 = { nozzleMm: 0.4, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] };

const isPolymer = (value: unknown) => typeof value === 'string' && known(value);

function read(): Stored | undefined {
  try {
    return parseStored(localStorage.getItem(KEY), isPolymer);
  } catch {
    return undefined;
  }
}

/**
 * What was last taken from the printer. Kept outside the hook, so leaving the Studio and coming back
 * changes nothing, and never stored, so live spools stay apart from your own setup.
 */
let kept: Followed | null = null;
const projects = fileSetups();
export const hasSetup = (source: object) => !!projects.get(source);
// If storage is unavailable (or another tab won the save), preserve this tab's work in memory.
let unsaved: { manual: MyU1; chosen: boolean; rev: number; other: Stored | null } | null = null;

/** `blocked` means this browser refused to store it. It still applies until the tab closes. */
export type MyU1State = 'stock' | 'edited' | 'saved' | 'blocked' | 'conflict';

/** `projectOpen` holds every setting still, so a file is never changed behind your back. */
export function useMyU1({ source, projectOpen }: { source?: object; projectOpen: boolean }) {
  const file = projectOpen ? source : undefined;
  const link = useU1Link();
  const [stored] = useState(read);
  const [manual, setManual] = useState<MyU1>(
    unsaved?.manual ?? (stored ? { nozzleMm: stored.nozzleMm, polymers: stored.polymers } : STOCK_U1),
  );
  const [nozzleChosen, setNozzleChosen] = useState(unsaved?.chosen ?? stored?.nozzleChosen ?? false);
  const [state, mark] = useState<MyU1State>(
    unsaved ? (unsaved.other ? 'conflict' : 'blocked') : stored ? 'saved' : 'stock',
  );
  const [theirs, setTheirs] = useState<Stored | null>(unsaved?.other ?? null);
  const [followed, setFollowedState] = useState<Followed | null>(kept);
  const [pausedReason, setPausedReason] = useState<string | null>(null);
  const [undoSnapshot, setUndoSnapshot] = useState<FileSetup | null>(null);
  /** The stored revision this tab has seen. It only writes over that one. */
  const rev = useRef(unsaved?.rev ?? stored?.rev ?? 0);

  const setFollowed = useCallback((next: Followed | null) => {
    kept = next;
    setFollowedState(next);
  }, []);

  // Each discrete selection writes once. There is no delayed save to race a later conflict decision.
  function setOwn(next: MyU1, chosen: boolean) {
    setManual(next);
    setNozzleChosen(chosen);
    let result: ReturnType<typeof saveSetup>;
    try {
      result = saveSetup(localStorage, next, chosen, rev.current, isPolymer);
    } catch {
      result = { kind: 'blocked' };
    }
    const other = result.kind === 'conflict' ? result.theirs : null;
    if (result.kind === 'saved') rev.current = result.rev;
    unsaved = result.kind === 'saved' ? null : { manual: next, chosen, rev: rev.current, other };
    setTheirs(other);
    mark(result.kind);
  }

  useEffect(() => {
    function other(e: StorageEvent) {
      if (e.key !== KEY) return;
      const next = parseStored(e.newValue, isPolymer);
      if (!next || next.rev <= rev.current) return;
      if (sameSetup(next, manual) && next.nozzleChosen === nozzleChosen) {
        rev.current = next.rev;
      } else if (!projectOpen && !unsaved) {
        rev.current = next.rev;
        setManual({ nozzleMm: next.nozzleMm, polymers: next.polymers });
        setNozzleChosen(next.nozzleChosen);
        setTheirs(null);
        // What was laid over the old setup would hide this one, as in `useTheirs`.
        setFollowed(null);
        mark('saved');
      } else {
        unsaved = { manual, chosen: nozzleChosen, rev: rev.current, other: next };
        setTheirs(next);
        mark('conflict');
      }
    }
    window.addEventListener('storage', other);
    return () => window.removeEventListener('storage', other);
  }, [manual, projectOpen, nozzleChosen, setFollowed]);

  // What the four heads report now, or null when the printer is not answering.
  const fresh =
    link.badgeState === 'live' || link.badgeState === 'paused' ? readBays(link.bays) : null;
  // Each poll builds new arrays. Only a change in what they say counts.
  const readingKey = JSON.stringify(fresh);
  const reading = useMemo(() => fresh, [readingKey]);

  const using = link.autoSync ? followed : null;
  const current: FileSetup = {
    setup: using ?? manual,
    origin: using ? 'printer' : state === 'stock' ? 'stock' : 'manual',
    nozzleSet: nozzleChosen || Boolean(using?.fromPrinter),
  };
  // "take" lets the first complete poll settle. Lock before the first conversion can start.
  const selection = file
    ? projects.get(file) ?? setupForFile(current, link.autoSync ? reading : null)
    : current;
  useLayoutEffect(() => {
    if (file) projects.open(file, selection);
  }, [file, selection]);
  const { setup, origin, nozzleSet } = selection;
  const usingPrinter = origin === 'printer';

  // With no file open, My U1 keeps up with the printer. A missed poll changes nothing.
  useEffect(() => {
    if (projectOpen || !link.autoSync) return;
    const fromPrinter = followed?.fromPrinter ?? false;
    const next = follow(setup, reading, { nozzleChosen, fromPrinter });
    if (!next) return;
    if (followed && sameSetup(next, followed) && next.fromPrinter === followed.fromPrinter) return;
    setFollowed(next);
  }, [projectOpen, link.autoSync, reading, nozzleChosen, followed, setup, setFollowed]);

  const detected = useMemo(() => detectedSetupDiff(setup, reading), [setup, reading]);
  const synced = Boolean(link.autoSync && usingPrinter && reading && !detected);
  const connecting = link.initializing || link.badgeState === 'connecting';
  const lastReading = usingPrinter && !reading;
  const setupLabel = connecting
    ? null
    : synced ? 'From your U1'
    : lastReading ? 'Last U1 reading'
    : detected || usingPrinter ? 'Check setup'
    : state === 'stock' ? 'Default setup'
    : 'Your setup';

  function edit(next: Partial<MyU1>) {
    const base = setup;
    const merged: MyU1 = { nozzleMm: base.nozzleMm, polymers: base.polymers, ...next };
    const chosen = !!next.nozzleMm || nozzleSet;
    if (link.autoSync && (using || reading)) {
      let reason = 'Sync paused because you edited your setup.';
      if (next.polymers) {
        const changedIdx = next.polymers.findIndex((p, idx) => p !== base.polymers[idx]);
        if (changedIdx >= 0) reason = `Sync paused because you changed Head ${changedIdx + 1}.`;
      } else if (next.nozzleMm && next.nozzleMm !== base.nozzleMm) {
        reason = `Sync paused because you picked ${next.nozzleMm} mm nozzles.`;
      }
      setPausedReason(reason);
      setUndoSnapshot(null);
      link.setAutoSync(false);
    }
    if (file) projects.replace(file, { setup: merged, origin: 'manual', nozzleSet: chosen });
    setFollowed(null);
    setOwn(merged, chosen);
  }

  /** Takes what the printer reports, because you asked for it. */
  const take = useCallback(
    (apply: Partial<MyU1>) => {
      setUndoSnapshot(selection);
      setPausedReason(null);
      const next = { nozzleMm: setup.nozzleMm, polymers: setup.polymers, ...apply };
      const reported = apply.nozzleMm !== undefined && apply.nozzleMm === reading?.nozzleMm;
      if (file) projects.replace(file, {
        setup: next,
        origin: reading?.polymers.every(Boolean) ? 'printer' : 'partial',
        nozzleSet: reported || nozzleSet,
      });
      setFollowed({ ...next, fromPrinter: reported || (usingPrinter && nozzleSet) });
      link.setAutoSync(true);
    },
    [file, selection, setup, reading, nozzleSet, usingPrinter, setFollowed, link],
  );

  const resync = useCallback(() => {
    const next = follow(setup, reading, { nozzleChosen: false, fromPrinter: false });
    if (next) take({ ...(next.fromPrinter ? { nozzleMm: next.nozzleMm } : {}), polymers: next.polymers });
  }, [setup, reading, take]);

  function undoResync() {
    if (!undoSnapshot) return;
    link.setAutoSync(false);
    if (file) projects.replace(file, undoSnapshot);
    setFollowed(null);
    setUndoSnapshot(null);
  }

  const useTheirs = useCallback(() => {
    if (!theirs) return;
    rev.current = theirs.rev;
    unsaved = null;
    if (file) projects.replace(file, { setup: theirs, origin: 'manual', nozzleSet: theirs.nozzleChosen });
    setFollowed(null);
    setManual({ nozzleMm: theirs.nozzleMm, polymers: theirs.polymers });
    setNozzleChosen(theirs.nozzleChosen);
    setTheirs(null);
    mark('saved');
  }, [file, theirs, setFollowed]);

  function keepMine() {
    if (!theirs) return;
    rev.current = theirs.rev;
    setOwn(manual, nozzleChosen);
  }

  return {
    setup,
    state,
    edit,
    connecting,
    setupLabel,
    usingPrinter,
    origin,
    synced,
    /** What is in use came from the printer, which is not answering now. */
    lastReading,
    /** A printer or your own choice set the nozzle, so it wins over what a file says. */
    nozzleSet,
    justSynced: synced && link.justConnected,
    bayColors: (link.badgeState === 'live' && link.bays.length === 4
      ? link.bays.map((b) => b.colorHex ?? null)
      : [null, null, null, null]) as (string | null)[],
    mixedNozzles: reading?.mixedNozzles ?? false,
    /** What the printer reports, to compare with any other settings. */
    reading,
    detected,
    take,
    canResync: !link.autoSync && Boolean(reading?.polymers.every(Boolean)),
    pausedReason,
    resync,
    undoResync: undoSnapshot ? undoResync : undefined,
    /** A different setup that another tab saved, waiting for your answer. */
    conflict: theirs ? { theirs, useTheirs, keepMine } : null,
  };
}

export type MyU1Store = ReturnType<typeof useMyU1>;
