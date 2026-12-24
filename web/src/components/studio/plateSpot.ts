import type { GcodePreviewPayload, U1GcodeVerifyReport } from '../../lib/drawplate';

/** minX, minY, maxX, maxY in the plate's own mm. */
export type Area = readonly [number, number, number, number];

/** The reading that is pinned to one place on the plate, and stays there however the plate is turned. */
export type Spot = {
  /** x, y and height in mm. */
  at: readonly [number, number, number];
  /** Large, with its unit. Left out when nothing has been measured. */
  value?: number;
  unit?: string;
  digits?: number;
  note: string;
  /** The line the value is held against. On a change, the words follow the number across it. */
  limit?: number;
  tone: 'fault' | 'safe' | 'plain';
};

/** The prime tower and the box the printer probes, for a print whose tower stands partly outside it. */
export type Tower = { box: Area; probed: Area };

const CODE = 'PRIME_TOWER_OUTSIDE_MESH';

/** Read from the engine's own note. Without both boxes nothing is drawn, so nothing is guessed. */
export function towerOf(report: U1GcodeVerifyReport): Tower | undefined {
  const { layer1TowerBoundsMm: box } = report as { layer1TowerBoundsMm?: number[] | null };
  const said = report.advisories.find((a) => a.code === CODE)?.detail ?? '';
  const found = /X=\[(-?[\d.]+)\.\.(-?[\d.]+)\] Y=\[(-?[\d.]+)\.\.(-?[\d.]+)\]/.exec(said);
  if (!box || box.length !== 4 || !found) return undefined;
  const [left, right, front, back] = found.slice(1).map(Number);
  return { box: box as unknown as Area, probed: [left, front, right, back] };
}

export const shifted = ([a, b, c, d]: Area, dx: number, dy: number): Area => [a + dx, b + dy, c + dx, d + dy];

/** Flag 1 in the engine's segments, see toolpath.ts. That file draws in 3D, and the first answer never waits for it. */
const isTravel = (a: Float32Array, i: number) => a[i + 6] === 1;

/** Whether the middle of a printed move is on the tower and outside the probed box. No part can be there. */
export function isOutside(a: Float32Array, i: number, { box, probed }: Tower) {
  const x = (a[i] + a[i + 2]) / 2,
    y = (a[i + 1] + a[i + 3]) / 2;
  return (
    x >= box[0] && x <= box[2] && y >= box[1] && y <= box[3] &&
    (x < probed[0] || y < probed[1] || x > probed[2] || y > probed[3])
  );
}

/** The spot on the tower that reaches furthest past the probed box, on the sides where it does. */
export function farCorner({ segments: a, meta }: GcodePreviewPayload, box: Area, from: Tower): Spot['at'] {
  const past = [from.probed[0] - from.box[0], from.probed[1] - from.box[1], from.box[2] - from.probed[2], from.box[3] - from.probed[3]];
  const sides = past.map((n) => (n > 0 ? 1 : 0));
  let best: Spot['at'] = [box[2], box[3], 0],
    most = -Infinity;
  meta.layerZMm.forEach((z, l) => {
    for (let i = meta.layerSegmentOffsets[l] * 7; i < meta.layerSegmentOffsets[l + 1] * 7; i += 7) {
      const [x, y] = [a[i + 2], a[i + 3]];
      if (isTravel(a, i) || x < box[0] || x > box[2] || y < box[1] || y > box[3]) continue;
      const reach = -x * sides[0] - y * sides[1] + x * sides[2] + y * sides[3];
      if (reach > most) [best, most] = [[x, y, z], reach];
    }
  });
  return best;
}
