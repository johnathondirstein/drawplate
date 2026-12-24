import { ORCA_PEEL_PROOF } from '../../data/orcaProof';
import { shortId } from '../Inspector';

const { slicer, primeTowerBrimMm, receiptRuleset, partB } = ORCA_PEEL_PROOF;

const FACTS = [
  {
    value: partB.head2SupportInterfaceMm3.toFixed(1),
    unit: 'mm³',
    text: 'Head 2 PETG in the support interface',
  },
  {
    value: partB.head2ModelMm3.toFixed(1),
    unit: 'mm³',
    text: 'Head 2 PETG in the model',
  },
  {
    value: partB.primeTowerPlaSharePct.toFixed(1),
    unit: '%',
    text: `of the prime tower is PLA (${primeTowerBrimMm} mm brim)`,
  },
];

/**
 * A real slice of the overhang part, read back by the engine. It is a record, not a live result, and
 * it only speaks for the toolpaths, so it says both.
 */
export function OrcaProof({ title }: { title: string }) {
  return (
    <section className="slice-proof" aria-label={title}>
      <div className="slice-proof-head">
        <h3>{title}</h3>
        <p>
          <span>Saved result, older check rules (ruleset {receiptRuleset})</span>
          <code title={partB.receiptId}>{shortId(partB.receiptId)}</code>
        </p>
      </div>
      <ul className="slice-proof-facts">
        {FACTS.map(({ value, unit, text }) => (
          <li key={text}>
            <strong className="reading">
              {value}
              <span className="reading-unit">{'\u00a0' + unit}</span>
            </strong>
            <span>{text}</span>
          </li>
        ))}
      </ul>
      <p className="muted">
        Verified in {slicer.replace('Snapmaker ', '')} sliced G-code of this same part, with
        easy-peel on and a 0.6&nbsp;mm nozzle: <code>{partB.file}</code>,{' '}
        {partB.totalLines.toLocaleString('en')} lines. A separate live print used different slice
        settings (0.24&nbsp;mm, 100 layers, 10 head swaps). Its sliced file is not in the project.
      </p>
    </section>
  );
}
