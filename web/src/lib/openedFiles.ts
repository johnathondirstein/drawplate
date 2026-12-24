// The files opened in this tab. Kept free of React and the engine so it can be tested on its own.

export type OpenedEntry = {
  origin: 'user';
  name: string;
  file: File;
  /** Rises with every file opened, so no two opens can ever be mistaken for each other. */
  version: number;
  openedAt: number;
  /** What the last check of this file said. */
  checked?: { label: string; receiptId?: string };
};

/** What tells two files with one name apart: when it was opened, the answer and its receipt. */
export function openedLine({
  openedAt,
  checked,
}: Pick<OpenedEntry, 'openedAt' | 'checked'>): string {
  const at = new Date(openedAt).toLocaleTimeString([], {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
  if (!checked) return `Opened ${at}, not checked`;
  if (!checked.receiptId) return `Opened ${at}, ${checked.label}`;
  const id = checked.receiptId.replace(/^.*:/, '').slice(0, 8);
  return `Opened ${at}, ${checked.label}, receipt ${id}`;
}

/**
 * One list per tab. A `File` object is matched by identity only. Two files can share a name, a size
 * and a modified time and still hold different bytes, so metadata never merges two of them.
 */
export function createOpenedFiles(session: string) {
  const opened: OpenedEntry[] = [];

  return {
    /** Returns the history key of this file. A new `File` always gets a new entry. */
    remember(file: File): string {
      let index = opened.findIndex((entry) => entry.file === file);
      if (index < 0) {
        const version = opened.length + 1;
        index =
          opened.push({ origin: 'user', name: file.name, file, version, openedAt: Date.now() }) - 1;
      }
      return session + ':' + index;
    },
    recall(key: unknown): File | undefined {
      const [from, index] = typeof key === 'string' ? key.split(':') : [];
      return from === session ? opened[Number(index)]?.file : undefined;
    },
    list: (): OpenedEntry[] => [...opened],
    /** Kept on the entry itself, so the source on screen stays the same object. */
    note(file: File, checked: OpenedEntry['checked']) {
      const entry = opened.find((e) => e.file === file);
      if (entry) entry.checked = checked;
    },
    find: (file: File): OpenedEntry | undefined => opened.find((entry) => entry.file === file),
  };
}
