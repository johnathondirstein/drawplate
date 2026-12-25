import { useEffect, useMemo, useRef, useState } from 'react';
import { TOWER } from '../../data/measured';
import { isUpdateRequired, studioWorker, type GcodePreviewPayload } from '../../lib/drawplate';
import { GAUGE } from '../../lib/gauge';
import { canRelocateTower } from '../../lib/towerCheck';
import type { TowerMove as Move } from '../../lib/towerSurgeon';
import type { Check } from '../CheckMode';
import { download } from '../Inspector';
import { farCorner, shifted, towerOf, type Spot, type Tower } from './plateSpot';
import type { SurgeonPreviewCard } from './SurgeonPreviewCard';
import type { FixedCopy } from './TechnicalDrawer';

type Done = {
  at: 'done';
  move: Move;
  Card: typeof SurgeonPreviewCard;
  /** The word for how it went, and what was done. Both come from the card's own words. */
  word: string;
  lead: string[];
  /** "10.6 mm left and 14.8 mm toward the front" */
  way: string;
  /** The moved copy as the engine reads it. Only there when every check passed. */
  data?: GcodePreviewPayload;
  saved?: string;
};
type State = { at: 'idle' | 'working' | 'changed' | 'update' | 'failed' } | Done;

/** Said beside the answer once the demo's tower has moved. */
export const DEMO_COPY = 'This is a demo, so the copy is not saved. Nobody has printed it yet.';

export const TROUBLE = {
  changed: 'The file on your disk is not the one checked here. Open it again, then move the tower.',
  update: 'The checker changed. Reload Drawplate, then open your file again.',
  failed: 'The move could not be finished and checked, so there is no copy to save. Your file was not changed.',
};

/**
 * One move of the prime tower, shared by the answer, the plate and the proof under them. The code that
 * moves it and the card that shows it are fetched on the press, so they cost nobody else anything.
 */
export function useTowerMove(check: Check) {
  const { original, source, plate, custom, exampleBytes, ticket } = check;
  const [kept, keep] = useState<{ ticket: object; state: State }>();
  const [showing, show] = useState(false);
  // Another file, plate or setting starts over.
  const state: State = kept?.ticket === ticket ? kept.state : { at: 'idle' };
  const latest = useRef<object>(undefined);
  useEffect(() => {
    latest.current = ticket;
    show(false);
    return () => {
      latest.current = undefined;
    };
  }, [ticket]);
  const file = useMemo<Blob | undefined>(
    () => source?.file ?? (exampleBytes && new Blob([exampleBytes as BlobPart])),
    [source, exampleBytes],
  );
  // A copy holds the settings in the file, so one that was checked with other settings gets no offer.
  const offered = !!original && !!file && !custom && canRelocateTower(original.meta.report);
  const done = state.at === 'done' ? state : undefined;
  const data = done?.data;

  /** The tower as it stands in each copy, and the one reading about it. */
  const drawn = useMemo(() => {
    const before = original && offered ? towerOf(original.meta.report) : undefined;
    if (!before) return undefined;
    const gauge = source?.sample === GAUGE.sample;
    // The published distance is the one for the whole width of a line. Another file has none until it is moved.
    const past = gauge ? TOWER.outsideProbedAreaMm : done?.move.repair.trigger.meshOverhangMm;
    const spot: Spot = {
      at: farCorner(original!, before.box, before),
      ...(past ? { value: past, unit: 'mm', digits: 1 } : {}),
      note: past ? 'past the probed area' : 'Outside the probed area',
      tone: 'fault',
    };
    const { dxMm = 0, dyMm = 0, meshOverhangAfterMm = 0 } = done?.move.repair ?? {};
    const after: Tower = { box: shifted(before.box, dxMm, dyMm), probed: before.probed };
    return {
      before: { tower: before, spot },
      after: data && {
        tower: after,
        spot: {
          at: farCorner(data, after.box, before),
          value: meshOverhangAfterMm,
          unit: 'mm',
          digits: 1,
          note: 'past the probed area',
          tone: meshOverhangAfterMm > 0 ? 'fault' : 'safe',
        } satisfies Spot,
      },
    };
  }, [original, offered, source, done, data]);

  async function run() {
    if (!original || !file || state.at === 'working') return;
    const from = ticket;
    const set = (next: State) => latest.current === from && keep({ ticket: from, state: next });
    set({ at: 'working' });
    try {
      const [{ moveTower }, { SurgeonPreviewCard: Card }, { cardHeadline, cardLead, moveWords }] = await Promise.all([
        import('../../lib/towerSurgeon'),
        import('./SurgeonPreviewCard'),
        import('../../lib/surgeonCardModel'),
      ]);
      const entryName = plate?.entryName;
      const move = await moveTower({
        file, entryName, receiptId: original.receipt.receiptId, worker: studioWorker, options: check.used,
      });
      if (latest.current !== from) return;
      if (move === 'changed') return set({ at: 'changed' });
      const next: Done = {
        at: 'done', move, Card,
        word: cardHeadline(move.repair, move.proof).word,
        lead: cardLead(move.repair, move.proof),
        way: moveWords(move.repair),
      };
      if (move.copy) {
        // What goes on the plate is the copy itself, read back by the engine, not a drawing of the move.
        const { bytes, ending } = move.copy;
        const gcode = ending === '.gcode.3mf' && entryName
          ? await studioWorker.extractPlate(new Blob([bytes as BlobPart]), entryName)
          : bytes;
        next.data = await studioWorker.previewGcode(gcode.slice(), check.used ?? { preset: 'auto' });
      }
      if (latest.current !== from) return;
      set(next);
      show(!!next.data);
    } catch (error) {
      // The browser refuses to read a file that was saved again since it was opened.
      const resaved = error instanceof DOMException && error.name === 'NotReadableError';
      set({ at: isUpdateRequired(error) ? 'update' : resaved ? 'changed' : 'failed' });
    }
  }

  return {
    offered,
    state,
    done,
    /** The moved copy is on the plate. */
    showing: showing && !!data,
    show,
    run,
    data,
    drawn,
    save({ stem }: Pick<FixedCopy, 'stem'>) {
      const ready = done?.move.copy;
      if (!ready || !source?.file) return;
      const name = stem.replace(/-fixed$/, '') + '-tower-moved' + ready.ending;
      const type = ready.ending === '.gcode' ? 'text/plain' : 'model/3mf';
      download(new Blob([ready.bytes as BlobPart], { type }), name);
      keep({ ticket, state: { ...done, saved: name } });
    },
  };
}
export type TowerWork = ReturnType<typeof useTowerMove>;
