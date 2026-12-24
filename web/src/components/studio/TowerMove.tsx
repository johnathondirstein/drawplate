import type { Check } from '../CheckMode';
import type { FixedCopy } from './TechnicalDrawer';
import type { TowerWork } from './useTowerMove';

/**
 * What a move of the prime tower did, and how it was checked. The answer at the top starts it, so there
 * is nothing here before that. A demo has no file to save.
 */
export function TowerMove({ check, copy, tower }: { check: Check; copy: FixedCopy; tower: TowerWork }) {
  const { source } = check;
  const { done, offered } = tower;
  if (!offered || !done) return null;
  const { copy: ready, outside } = done.move;
  const save = () => tower.save(copy);
  return (
    <section className="idea" aria-labelledby="tower-title">
      <h2 id="tower-title">What moving the tower changed</h2>
      <done.Card move={done.move}>
        {outside && (
          <p role="alert">
            The first layer still reaches {outside}, so there is no copy to save. Move the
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
    </section>
  );
}
