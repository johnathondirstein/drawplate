/** What may be said about the head error counters. A counter nobody sent is not a zero. */

type Counts = readonly (number | null)[];

/** The first reading of each counter, which later ones are compared with. */
export const errorBase = (base: Counts, counts: Counts): (number | null)[] =>
  counts.map((now, i) => base[i] ?? now);

export function errorWords(live: boolean, counts: Counts, base: Counts): string {
  if (!live) return 'No new errors in the captured run.';
  const fresh = counts.reduce<number>((sum, now, i) => {
    const was = base[i];
    return sum + (now != null && was != null ? Math.max(0, now - was) : 0);
  }, 0);
  const silent = counts.flatMap((now, i) => (now == null ? [i + 1] : []));
  const seen = fresh
    ? `${fresh} new ${fresh === 1 ? 'error' : 'errors'} since this page opened.`
    : '';
  if (silent.length === counts.length) return 'Error count unavailable.';
  if (silent.length)
    return `${seen}${seen ? ' ' : ''}Error count unavailable on ${silent.length === 1 ? 'Head' : 'Heads'} ${silent.join(', ')}.`;
  return seen || 'No new errors since this page opened.';
}
