import { useId, useState } from 'react';
import {
  cardCaveats,
  cardDetails,
  cardFileName,
  cardLead,
  cardMarkdown,
  cardStats,
  cardStatus,
  cardSvg,
  cardSwapBill,
  cardText,
  cardTitle,
  SWAP_BILL_TITLE,
  type CardFact,
  cardFromSlice,
  type ReceiptCardData,
} from '../../lib/receiptCard';
import type { U1GcodeVerifyReport } from '../../lib/drawplate';
import { siteAddress } from '../../lib/siteAddress';
import { download } from '../Inspector';
import './print-receipt.css';

/** The card for a sliced file, before it is printed. */
export const PlanCard = ({ report, name }: { report: U1GcodeVerifyReport; name: string }) => (
  <PrintReceiptCard data={cardFromSlice(report, name)} />
);

/**
 * One print as a card its owner can keep or post. It is made in this tab and sent nowhere.
 * Build `data` with `cardFromLive`, `cardFromAudit` or `cardFromSlice`.
 */
export function PrintReceiptCard({ data }: { data: ReceiptCardData | null }) {
  const id = useId();
  const [said, say] = useState('');
  /** Words to copy by hand, for a page that may not use the clipboard. */
  const [byHand, setByHand] = useState('');
  if (!data) return null;

  const { tone, label, warning } = cardStatus(data);
  const bill = cardSwapBill(data);
  const caveats = cardCaveats(data);
  // Before a print nothing has been measured. A row that only says so is left out.
  const known = (facts: CardFact[]) =>
    data.provenance === 'slicer-estimate' ? facts.filter((f) => !f.missing) : facts;

  async function copy(words: string, done: string) {
    try {
      await navigator.clipboard.writeText(words);
      setByHand('');
      say(done);
    } catch {
      setByHand(words);
      say('This page may not copy for you. Select the words below and copy them.');
    }
  }

  function save(card: ReceiptCardData) {
    const svg = cardSvg(card, { site: siteAddress() });
    download(new Blob([svg], { type: 'image/svg+xml' }), cardFileName(card));
    say('Card saved to your downloads.');
  }

  return (
    <section className="receipt-card" aria-labelledby={id}>
      <header className="receipt-head">
        <div className="receipt-names">
          <p className="muted small">{cardLead(data)}</p>
          <h3 id={id}>{cardTitle(data)}</h3>
          <p className="receipt-source">{data.sourceLabel}</p>
        </div>
        <span className="status-pill" data-tone={tone}>
          {label}
        </span>
      </header>

      {warning && (
        <p className="receipt-warning" data-tone={tone}>
          {warning}
        </p>
      )}

      <dl className="receipt-stats">
        {known(cardStats(data)).map(({ label: name, value, missing }) => (
          <div key={name}>
            <dt>{name}</dt>
            <dd data-missing={missing || undefined}>{value}</dd>
          </div>
        ))}
      </dl>

      <dl className="receipt-details">
        {known(cardDetails(data)).map(({ label: name, value, missing }) => (
          <div key={name}>
            <dt>{name}</dt>
            <dd data-missing={missing || undefined}>{value}</dd>
          </div>
        ))}
      </dl>

      {bill && (
        <div className="receipt-bill">
          <h4>{SWAP_BILL_TITLE}</h4>
          {bill.headline && <p>{bill.headline}</p>}
          {bill.lines.length > 0 && (
            <ul>
              {bill.lines.map((line, i) => (
                <li key={i}>{line}</li>
              ))}
            </ul>
          )}
        </div>
      )}

      <div className="receipt-notes">
        {caveats.length > 0 && (
          <ul>
            {caveats.map((line, i) => (
              <li key={i}>{line}</li>
            ))}
          </ul>
        )}
        <p>{data.provenanceNote}</p>
      </div>

      <div className="receipt-share">
        <div className="actions">
          <button
            type="button"
            className="btn btn-raised"
            onClick={() => copy(cardText(data), 'Summary copied.')}
          >
            Copy summary
          </button>
          <button
            type="button"
            className="btn btn-raised"
            onClick={() => copy(cardMarkdown(data), 'Forum post copied.')}
          >
            Copy forum post
          </button>
          <button type="button" className="btn btn-raised" onClick={() => save(data)}>
            Save as image
          </button>
        </div>
        <p className="receipt-said" role="status">
          {said}
        </p>
        {byHand && (
          <textarea
            className="receipt-by-hand"
            aria-label="Words to copy"
            readOnly
            rows={8}
            value={byHand}
            onFocus={(e) => e.target.select()}
          />
        )}
      </div>
    </section>
  );
}
