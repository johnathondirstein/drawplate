import type { SlicedPlate } from '../../lib/drawplate';
import { plateLabel, plateNumber, plateSummary, type PlateOutcome } from '../../lib/plateChecks';
import { Chevron, Segments } from '../Inspector';

export { plateNumber };

/** Which plate of a sliced archive is being checked. */
export function PlatePicker({
  plates,
  plate,
  choose,
  marks,
}: {
  plates: SlicedPlate[];
  plate: SlicedPlate;
  choose: (plate: SlicedPlate) => void;
  marks: ReadonlyMap<string, PlateOutcome>;
}) {
  const names = plates.map((p) => 'Plate ' + plateNumber(p));
  const name = 'Plate ' + plateNumber(plate);
  const pick = (next: string) => choose(plates[names.indexOf(next)]);
  return (
    <div className="stack tight">
      {plates.length <= 4 && new Set(names).size === plates.length ? (
        <Segments label="Which plate to check" items={names} value={name} set={pick} />
      ) : (
        <label className="field">
          Which plate to check
          <span className="select-wrap">
            <select value={plate.entryName} onChange={(e) => choose(plates[e.target.selectedIndex])}>
              {plates.map((p) => (
                <option key={p.entryName} value={p.entryName}>{plateLabel(p, marks)}</option>
              ))}
            </select>
            <Chevron />
          </span>
        </label>
      )}
      <p className="small" role="status">{plateSummary(plates, marks)}</p>
    </div>
  );
}
