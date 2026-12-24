import { VIOLATION_LABELS } from '../lib/drawplate';
import { Disclosure } from './Inspector';
import { RepoLink } from './Navigation';
import { PhoneFold } from './PhoneFold';

type Limits = [
  name: string,
  flow04: number,
  flow06: number,
  nozzleFrom: number,
  nozzleTo: number,
  bed: number,
];

/**
 * The engine's own numbers, copied from FilamentKind in crates/drawplate-contracts/src/lib.rs,
 * which profiles.rs reads. Change them there first, then here.
 */
const POLYMER_LIMITS: Limits[] = [
  ['PLA', 15, 18, 185, 245, 65],
  ['PETG', 12, 14, 220, 270, 85],
  ['PETG-CF', 12, 14, 230, 280, 85],
  ['TPU', 3.5, 4.2, 200, 255, 65],
  ['PEBA', 4.5, 5.5, 210, 265, 100],
  ['ABS', 13, 15, 230, 280, 105],
  ['ASA', 13, 15, 235, 285, 105],
  ['PA', 11, 13, 240, 300, 105],
  ['PC', 11, 13, 255, 300, 110],
  ['PVA', 7, 8, 180, 240, 70],
];

/** The safe melt flow for one filament in mm³/s. Unknown filaments have no number. */
export function flowCapFor(polymer: string, nozzleMm: number): number | undefined {
  const limits = POLYMER_LIMITS.find(([name]) => name === polymer);
  return limits?.[nozzleMm === 0.6 ? 2 : 1];
}

/** The U1 heated bed stops here, whatever the filament could take. */
const U1_BED_MAX = 100;

// Named TPU presets carry their own flow limits. See preset_flow_limit in crates/drawplate-contracts/src/lib.rs.
const GENERIC_TPU: Limits = ['Generic TPU 90A', 3.2, 3.2, 200, 255, 65];
const HF_TPU: Limits = ['Snapmaker TPU 95A HF', 9, 12, 200, 255, 65];
const EVERYDAY: Limits[] = [
  ...['PLA', 'PETG', 'TPU'].map((name) => POLYMER_LIMITS.find((l) => l[0] === name)!),
  GENERIC_TPU,
  HF_TPU,
];
const ENGINEERING = POLYMER_LIMITS.filter((limits) => !EVERYDAY.includes(limits));

/** The flow and heat rules that fail a file. The rest fold away. */
const MAIN_CODES = [
  'VOLUMETRIC_OVERFLOW',
  'IMPOSSIBLE_BED_WINDOW',
  'COLD_EXTRUSION',
  'EXCESSIVE_TEMPERATURE',
  'BED_TEMP_DROP',
];
/** The engine only ever reports these as notes. A file can pass with them. */
const NOTE_CODES = [
  'PHANTOM_MULTI_EXTRUDER_VOLUME',
  'EXCESSIVE_SWAP_BUDGET',
  'COLD_CORE_INTRUSION',
  'WEAK_PEI_SQUISH',
  'ELEPHANT_FOOT_BRIM_DETACH',
  'MANY_SMALL_PARTS_NO_BRIM',
  'PRIME_TOWER_OUTSIDE_MESH',
  'PRIME_TOWER_PAST_EDGE',
];
const MORE_CODES = Object.keys(VIOLATION_LABELS).filter(
  (code) => !MAIN_CODES.includes(code) && !NOTE_CODES.includes(code),
);

function Codes({ codes }: { codes: string[] }) {
  return (
    <ul className="codes">
      {codes.map((code) => (
        <li key={code}>
          <strong>{VIOLATION_LABELS[code]}</strong>
          <code className="muted">{code}</code>
        </li>
      ))}
    </ul>
  );
}

function LimitsTable({ label, rows }: { label: string; rows: Limits[] }) {
  return (
    <div className="table-frame" tabIndex={0} role="group" aria-label={label}>
      <table className="data limits-table">
        <colgroup>
          <col className="col-name" />
          <col className="col-flow" />
          <col className="col-flow" />
          <col className="col-nozzle" />
          <col className="col-bed" />
        </colgroup>
        <thead>
          <tr>
            <th scope="col">Filament</th>
            <th scope="col">Flow, 0.4 mm</th>
            <th scope="col">Flow, 0.6 mm</th>
            <th scope="col">Nozzle range</th>
            <th scope="col">Hottest bed</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(([name, flow04, flow06, from, to, bed]) => (
            <tr key={name}>
              <th scope="row">{name}</th>
              <td>{flow04} mm³/s</td>
              <td>{flow06} mm³/s</td>
              <td>
                {from} to {to} °C
              </td>
              <td>{bed > U1_BED_MAX ? `${U1_BED_MAX} °C (U1 max)` : `${bed} °C`}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function EngineRules() {
  return (
    <section className="sheet rules-grid" id="rules">
      <div className="stack">
        <div className="stack tight">
          <h2>Rules and limits</h2>
          <p className="muted">
            Every check is a fixed rule with a fixed number, so the same file never gets a different
            answer on a different day.
          </p>
        </div>
        <h3 className="sr-only">What it looks for</h3>
        <PhoneFold label="Show what it looks for" section="rules">
          <Codes codes={MAIN_CODES} />
          <p className="muted">These are notes. A file can still pass with them.</p>
          <Codes codes={NOTE_CODES} />
          <p className="small muted">
            The live Watch monitor also latches toolhead detach exceptions on your U1 and warns you to
            cancel (not resume) whenever a measured recovery shift exceeds 0.50 mm.
          </p>
          <Disclosure label={`Show ${MORE_CODES.length} more codes`}>
            <Codes codes={MORE_CODES} />
          </Disclosure>
        </PhoneFold>
      </div>
      <div className="stack">
        <h3 className="sr-only">Limits for each filament</h3>
        <PhoneFold label="Show the limits for each filament" section="rules">
          <LimitsTable label="Limits for everyday filaments" rows={EVERYDAY} />
          <div className="rules-more">
            <Disclosure label={`Show ${ENGINEERING.length} engineering filaments`}>
              <LimitsTable label="Limits for engineering filaments" rows={ENGINEERING} />
            </Disclosure>
            <RepoLink className="btn btn-raised" path="/blob/main/crates/drawplate-contracts/src/lib.rs">
              Rules on GitHub
            </RepoLink>
          </div>
          <p className="small muted">
            Official Snapmaker Orca @U1 filament presets (such as PLA Matte, PETG HF, TPU 95A HF, and
            TPU 90A) use their published caps. A lower max volumetric speed in the file always wins.
          </p>
        </PhoneFold>
      </div>
    </section>
  );
}
