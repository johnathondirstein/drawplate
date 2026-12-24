import type { GcodePreviewPayload } from '../../lib/drawplate';

/** The moves of one print. The engine sends seven numbers for each, and a 1 in the last is a travel. */
export type Sliced = Pick<GcodePreviewPayload, 'segments'> & {
  meta: Pick<GcodePreviewPayload['meta'], 'layerZMm' | 'layerSegmentOffsets'>;
};

/** What the plate shows: every move before `to`, with the ones from `from` still under the head. */
export type Moment = {
  layer: number;
  /** 1 to 4, or 0 when no head is printing. */
  head: number;
  from: number;
  to: number;
  /** How far along the print it is, from 0 to 100. */
  at: number;
};

const isTravel = (a: Float32Array, move: number) => a[move * 7 + 6] === 1;

/**
 * The print in the order it is made: nothing yet, then one moment for each stretch a head prints on a
 * layer, then the finished print. The heads come from the file itself, so what the page says is
 * printing is always what the plate shows growing.
 */
export function momentsOf({ segments: a, meta }: Sliced): Moment[] {
  const { layerZMm, layerSegmentOffsets: offsets } = meta;
  const total = layerZMm.length;
  const moments: Moment[] = [{ layer: 0, head: 0, from: 0, to: 0, at: 0 }];
  for (let l = 0; l < total; l++) {
    const runs: Moment[] = [];
    for (let i = offsets[l]; i < offsets[l + 1]; i++) {
      if (isTravel(a, i)) continue;
      const head = a[i * 7 + 4] + 1;
      const last = runs.at(-1);
      if (last?.head === head) last.to = i + 1;
      else runs.push({ layer: l + 1, head, from: i, to: i + 1, at: 0 });
    }
    runs.forEach((run, n) => (run.at = (100 * (l + (n + 0.5) / runs.length)) / total));
    moments.push(...runs);
  }
  const end = offsets[total] ?? 0;
  if (total) moments.push({ layer: total, head: 0, from: end, to: end, at: 100 });
  return moments;
}

/** The layers where a head joins that did not print on the one before. Each is one mark on the line. */
export function joins(moments: Moment[]): { layer: number; head: number; at: number }[] {
  const heads = new Map<number, Set<number>>();
  for (const { layer, head } of moments)
    if (head) heads.set(layer, (heads.get(layer) ?? new Set()).add(head));
  return moments.filter(({ layer, head }) => head && layer > 1 && !heads.get(layer - 1)?.has(head));
}

/** A layer a real printer reports, whole, with the last move of the head it names. */
export function momentAt({ segments: a, meta }: Sliced, layer: number, head: number): Moment {
  const total = meta.layerZMm.length;
  const top = Math.max(0, Math.min(layer, total));
  const to = meta.layerSegmentOffsets[top] ?? 0;
  const from = top ? meta.layerSegmentOffsets[top - 1] : 0;
  let prints = false;
  for (let i = from; i < to && !prints; i++) prints = !isTravel(a, i) && a[i * 7 + 4] === head - 1;
  return { layer: top, head: prints ? head : 0, from, to, at: total ? (100 * top) / total : 0 };
}
