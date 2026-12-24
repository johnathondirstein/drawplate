/**
 * What was left out of the last drop. It is kept outside any page, because opening the first file
 * often changes the page before anyone could read about the others.
 */

/** Null when everything dropped is being opened. */
export function ignoredNote(names: string[]): string | null {
  const [first, ...rest] = names;
  if (!rest.length) return null;
  const listed = rest.slice(0, 3).join(', ') + (rest.length > 3 ? ' and more' : '');
  return `Only ${first} was opened. ${rest.length} other ${rest.length === 1 ? 'file was' : 'files were'} ignored: ${listed}. Drop one file at a time.`;
}

let note: string | null = null;
const watchers = new Set<() => void>();

export function setDropNote(next: string | null) {
  note = next;
  for (const watcher of watchers) watcher();
}

export const readDropNote = () => note;

export function watchDropNote(watcher: () => void) {
  watchers.add(watcher);
  return () => void watchers.delete(watcher);
}
