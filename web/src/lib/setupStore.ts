/**
 * The rules behind My U1, free of React so they can be tested: what is stored and by which tab, what
 * the printer reports, and what may change without being asked. A project's settings never change
 * because a poll failed, came back partial or disagreed.
 */
import { polymerFamily } from './polymer.ts';
import { displayedFeed } from './preflight.ts';
import type { BayStatus } from './watch.ts';

export type Nozzle = 0.4 | 0.6;
/** The printer on your desk: one nozzle size and the filament on each of the four heads. */
export type MyU1 = { nozzleMm: Nozzle; polymers: string[] };

export const KEY = 'drawplate.myU1.v1';

/** `nozzleChosen` is false when only the filaments were ever edited. `rev` rises with each save. */
export type Stored = MyU1 & { nozzleChosen: boolean; rev: number; updatedAt: number };

const nozzle = (mm: unknown): Nozzle | null => (mm === 0.4 || mm === 0.6 ? mm : null);

export function parseStored(
  raw: string | null,
  isPolymer: (value: unknown) => boolean,
): Stored | undefined {
  try {
    const saved = JSON.parse(raw ?? 'null') as Partial<Stored> | null;
    const { nozzleMm, polymers } = saved ?? {};
    if (nozzleMm !== 0.4 && nozzleMm !== 0.6) return undefined;
    if (!Array.isArray(polymers) || polymers.length !== 4 || !polymers.every(isPolymer))
      return undefined;
    return {
      nozzleMm,
      polymers,
      // Setups saved before this was recorded always count as chosen.
      nozzleChosen: saved?.nozzleChosen !== false,
      rev: Number.isSafeInteger(saved?.rev) ? saved!.rev! : 0,
      updatedAt: Number(saved?.updatedAt) || 0,
    };
  } catch {
    return undefined;
  }
}

export const sameSetup = (a: MyU1, b: MyU1) =>
  a.nozzleMm === b.nozzleMm && a.polymers.every((p, i) => p === b.polymers[i]);

export type Saved =
  | { kind: 'saved'; rev: number }
  /** Another tab stored something else after this one last read. Nothing was written. */
  | { kind: 'conflict'; theirs: Stored }
  | { kind: 'blocked' };

/** Writes only over the revision this tab has seen. */
export function saveSetup(
  storage: Pick<Storage, 'getItem' | 'setItem'>,
  setup: MyU1,
  nozzleChosen: boolean,
  seenRev: number,
  isPolymer: (value: unknown) => boolean,
  now = Date.now(),
): Saved {
  try {
    const current = parseStored(storage.getItem(KEY), isPolymer);
    const same = !!current && sameSetup(current, setup);
    if (current && current.rev > seenRev && !same) return { kind: 'conflict', theirs: current };
    // Saving what is already there would only look like a change to the other tabs.
    if (current && same && current.nozzleChosen === nozzleChosen)
      return { kind: 'saved', rev: current.rev };
    const rev = Math.max(seenRev, current?.rev ?? 0) + 1;
    storage.setItem(KEY, JSON.stringify({ ...setup, nozzleChosen, rev, updatedAt: now }));
    return { kind: 'saved', rev };
  } catch {
    return { kind: 'blocked' };
  }
}

/** What the four heads report right now. A size that is kept or guessed counts as not reported. */
export type Reading = {
  polymers: (string | null)[];
  nozzles: (Nozzle | null)[];
  /** Set only when all four heads report the same size. */
  nozzleMm: Nozzle | null;
  mixedNozzles: boolean;
};

export function readBays(bays: readonly BayStatus[]): Reading | null {
  if (bays.length !== 4 || bays.some((bay, index) => bay?.head !== index + 1)) return null;
  const polymers = bays.map((b) =>
    displayedFeed(b) === 'loaded' && (b.materialSource === 'rfid' || b.materialSource === 'manual')
      ? polymerFamily(b.material)
      : null,
  );
  const nozzles = bays.map((b) =>
    b.nozzleSource === 'stale-cache' || b.nozzleSource === 'unknown' ? null : nozzle(b.nozzleMm),
  );
  const sizes = new Set(nozzles.filter((n) => n !== null));
  return {
    polymers,
    nozzles,
    nozzleMm: sizes.size === 1 && nozzles.every((n) => n !== null) ? nozzles[0] : null,
    mixedNozzles: sizes.size > 1,
  };
}

/** A setup taken from the printer. `fromPrinter` says the nozzle size came from it too. */
export type Followed = MyU1 & { fromPrinter: boolean };

/**
 * The printer's reading laid over what is in use. What the printer does not say stays as it was, and
 * a nozzle size chosen by hand is never replaced without being asked.
 */
export function follow(
  inUse: MyU1,
  reading: Reading | null,
  { nozzleChosen, fromPrinter }: { nozzleChosen: boolean; fromPrinter: boolean },
): Followed | null {
  if (!reading || !reading.polymers.every((p): p is string => !!p)) return null;
  const takes = reading.nozzleMm !== null && (!nozzleChosen || reading.nozzleMm === inUse.nozzleMm);
  return {
    polymers: reading.polymers as string[],
    nozzleMm: takes ? reading.nozzleMm! : inUse.nozzleMm,
    fromPrinter: takes || fromPrinter,
  };
}

export type SetupDiff = {
  /** One sentence for each thing the printer reports that is not what is in use. */
  lines: string[];
  /** What confirming would change. Null when there is nothing the printer says clearly enough. */
  apply: Partial<MyU1> | null;
};

export function detectedSetupDiff(inUse: MyU1, reading: Reading | null): SetupDiff | null {
  if (!reading) return null;
  const lines: string[] = [];
  const apply: Partial<MyU1> = {};
  const sizes = reading.nozzles.map((n) => (n === null ? 'unknown' : `${n}`));
  if (reading.mixedNozzles)
    lines.push(
      `The U1 reports different nozzle sizes on Heads 1 to 4: ${sizes.join(', ')} mm. ${inUse.nozzleMm} mm stays in use.`,
    );
  else if (reading.nozzleMm === null) {
    const heads = reading.nozzles.flatMap((n, i) => (n === null ? [i + 1] : []));
    lines.push(
      `The U1 did not report the nozzle size on ${heads.length === 1 ? 'Head' : 'Heads'} ${heads.join(', ')}. ${inUse.nozzleMm} mm stays in use.`,
    );
  } else if (reading.nozzleMm !== inUse.nozzleMm) {
    lines.push(`The U1 reports ${reading.nozzleMm} mm nozzles. ${inUse.nozzleMm} mm is in use.`);
    apply.nozzleMm = reading.nozzleMm;
  }
  const polymers = inUse.polymers.map((mine, i) => reading.polymers[i] ?? mine);
  polymers.forEach((theirs, i) => {
    if (reading.polymers[i] === null)
      lines.push(`Check Head ${i + 1}. The U1 could not confirm which filament is loaded.`);
    else if (theirs !== inUse.polymers[i])
      lines.push(`Head ${i + 1}: the U1 reports ${theirs}. ${inUse.polymers[i]} is in use.`);
  });
  if (polymers.some((p, i) => p !== inUse.polymers[i])) apply.polymers = polymers;
  return lines.length ? { lines, apply: Object.keys(apply).length ? apply : null } : null;
}

/** A short ID for exactly these bytes, so two exports with one name can be told apart. */
export function contentId(bytes: Uint8Array): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) hash = Math.imul(hash ^ bytes[i], 0x01000193);
  return (hash >>> 0).toString(16).padStart(8, '0').slice(0, 6);
}

/**
 * The name an exported project is saved under: what it was set up for, and which bytes it is. The
 * worker already knows the ID of what it made, so the page passes that instead of the bytes.
 */
export const exportName = (stem: string, nozzleMm: number, content: Uint8Array | string) =>
  `${stem}-U1-${nozzleMm}mm-${typeof content === 'string' ? content : contentId(content)}.3mf`;

/** Settings stay with the open file even when switching screens or pausing live sync. */
export type FileSetup = {
  setup: MyU1;
  nozzleSet: boolean;
  origin: 'printer' | 'manual' | 'stock' | 'partial';
};

/** An empty spool does not invalidate four independently reported nozzle sizes. */
export function setupForFile(base: FileSetup, reading: Reading | null): FileSetup {
  if (!reading || reading.polymers.every(Boolean)) return base;
  return {
    origin: 'partial',
    setup: {
      nozzleMm: base.nozzleSet ? base.setup.nozzleMm : reading.nozzleMm ?? base.setup.nozzleMm,
      polymers: reading.polymers.map((spool, i) => spool ?? base.setup.polymers[i]),
    },
    nozzleSet: base.nozzleSet || reading.nozzleMm !== null,
  };
}

export function fileSetups() {
  const files = new WeakMap<object, FileSetup>();
  function replace(source: object, value: FileSetup) {
    const { nozzleMm, polymers } = value.setup;
    const copy = { ...value, setup: { nozzleMm, polymers: [...polymers] } };
    files.set(source, copy);
    return copy;
  }
  return {
    get: (source: object) => files.get(source),
    open: (source: object, value: FileSetup) => files.get(source) ?? replace(source, value),
    replace,
  };
}
