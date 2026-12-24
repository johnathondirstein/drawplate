import { useEffect, useMemo, useRef, useState } from 'react';
import { isUpdateRequired, studioWorker } from '../../lib/drawplate';
import { canRelocateTower } from '../../lib/towerCheck';
import type { TowerMove as Move } from '../../lib/towerSurgeon';
import type { Check } from '../CheckMode';
import { download } from '../Inspector';
import type { SurgeonPreviewCard } from './SurgeonPreviewCard';
import type { FixedCopy } from './TechnicalDrawer';

type State =
  | { at: 'idle' | 'working' | 'changed' | 'update' | 'failed' }
  | { at: 'done'; move: Move; Card: typeof SurgeonPreviewCard; saved?: string };

const TROUBLE = {
  changed: 'The file on your disk is not the one checked here. Open it again, then move the tower.',
  update: 'The checker changed. Reload Drawplate, then open your file again.',
  failed: 'The move could not be finished and checked, so there is no copy to save. Your file was not changed.',
};

/**
 * One quiet offer under a print that passed with a note about its prime tower. The code that moves the
 * tower and the card that shows it are fetched on the press, so they cost nobody else anything.
 * Draw it with the receipt as its key: another plate or setting starts over.
 */
export function TowerMove({ check, copy }: { check: Check; copy: FixedCopy }) {
  const { original, source, plate, custom, exampleBytes } = check;
  const [state, set] = useState<State>({ at: 'idle' });
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  const file = useMemo<Blob | undefined>(
    () => source?.file ?? (exampleBytes && new Blob([exampleBytes as BlobPart])),
    [source, exampleBytes],
  );
  // A copy holds the settings in the file, so one that was checked with other settings gets no offer.
  if (!original || !file || custom || !canRelocateTower(original.meta.report)) return null;

  const { receiptId } = original.receipt;
  async function run(from: Blob) {
    set({ at: 'working' });
    let next: State;
    try {
      const [{ moveTower }, { SurgeonPreviewCard: Card }] = await Promise.all([
        import('../../lib/towerSurgeon'),
        import('./SurgeonPreviewCard'),
      ]);
      const move = await moveTower({ file: from, entryName: plate?.entryName, receiptId, worker: studioWorker });
      next = move === 'changed' ? { at: 'changed' } : { at: 'done', move, Card };
    } catch (error) {
      next = { at: isUpdateRequired(error) ? 'update' : 'failed' };
    }
    if (here.current) set(next);
  }

  const { at } = state;
  const done = state.at === 'done' ? state : undefined;
  const ready = done?.move.copy;
  function save() {
    if (!done || !ready) return;
    const name = copy.stem.replace(/-fixed$/, '') + '-tower-moved' + ready.ending;
    const type = ready.ending === '.gcode' ? 'text/plain' : 'model/3mf';
    download(new Blob([ready.bytes as BlobPart], { type }), name);
    set({ ...done, saved: name });
  }

  return (
    <section className="row" aria-labelledby="tower-title">
      <div className="row-head">
        <h2 id="tower-title">Move the prime tower</h2>
        <p>
          Drawplate can move the tower in a separate copy of this file and check that copy again. Your
          original stays as it is.
        </p>
      </div>
      <div className="stack">
        {!done && (
          <div className="actions">
            <button type="button" className="btn btn-raised" disabled={at === 'working'} onClick={() => void run(file)}>
              {at === 'working' ? 'Moving and checking' : at === 'failed' ? 'Try again' : 'Move prime tower'}
            </button>
          </div>
        )}
        {(at === 'changed' || at === 'update' || at === 'failed') && <p role="alert">{TROUBLE[at]}</p>}
        {done && (
          <done.Card move={done.move}>
            {done.move.outside && (
              <p role="alert">
                The first layer still reaches {done.move.outside}, so there is no copy to save. Move the
                model in Snapmaker Orca and slice it again.
              </p>
            )}
            {ready && (
              <div className="stack tight">
                <div className="actions">
                  {source?.file && (
                    <button type="button" className="btn btn-raised" onClick={save}>
                      {done.saved ? 'Save again' : 'Save moved copy'}
                    </button>
                  )}
                </div>
                {!source?.file && <p>This is a demo, so the copy is not saved. Nobody has printed it yet.</p>}
                {ready.plainOnly && (
                  <p>The .gcode.3mf could not be packed again, so this copy is plain .gcode with the same moves.</p>
                )}
                {check.plateNumber && !ready.plainOnly && (
                  <p>Only Plate {check.plateNumber} changes in this copy. Every other plate stays as it was.</p>
                )}
                {done.saved && (
                  <p role="status">
                    Download requested: <span className="mono">{done.saved}</span>. Start it from a USB drive
                    on your U1, or upload it in Snapmaker Orca's Device tab. Do not slice it again, because
                    that puts the tower back.
                  </p>
                )}
              </div>
            )}
          </done.Card>
        )}
      </div>
    </section>
  );
}
