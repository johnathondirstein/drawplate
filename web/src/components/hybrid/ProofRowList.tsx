import type { MouseEvent } from 'react';
import {
  HARDWARE_CATCH_ROWS,
  type ComparisonTabId,
  type HardwareCatchRow,
} from '../../data/empiricalProof';
import { evidenceWords } from '../../data/evidence';
import { app, base, developers, watch } from '../Navigation';
import './hybrid.css';

function routeFor(target: 'studio' | 'watch' | 'developers', suffix = ''): string {
  const root = target === 'studio' ? app : target === 'watch' ? watch : developers;
  return root + suffix;
}

const FAILURES = HARDWARE_CATCH_ROWS.filter((row) => row.evidence);
/** Setting up is not a failure, so it sits under the list and stays quiet. */
const SETUP = HARDWARE_CATCH_ROWS.filter((row) => !row.evidence);

const hrefOf = (row: HardwareCatchRow) =>
  row.tab ? `${base}#${row.tab}` : routeFor(row.href ?? 'developers', row.queryOrHash);

const TILE_ICONS: Partial<Record<NonNullable<HardwareCatchRow['iconKind']>, string>> = {
  // A plate with one end of the print curling off it.
  brim: 'M3 20h18M3 16h10c4 0 6-2 7-6M3 12h9c3 0 4-1 5-4',
  // One head for another, and back.
  swaps: 'M4 8h15m-4-4 4 4-4 4M20 16H5m4-4-4 4 4 4',
  temp: 'M14 14.76V3.5a2.5 2.5 0 0 0-5 0v11.26a4.5 4.5 0 1 0 5 0ZM11.5 9v6',
  // Upper layers that landed to one side of the lower ones.
  shift: 'M3 20h12M3 16h12M9 12h12M9 8h12M9 4h12',
};

/** `show` opens the photo of a failure in the comparison above this list. */
export function ProofRowList({ show }: { show?: (id: ComparisonTabId) => void }) {
  function openPhoto(e: MouseEvent, row: HardwareCatchRow) {
    // Opening it in a new tab still goes by the address.
    if (!row.tab || !show || e.button || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    e.preventDefault();
    show(row.tab);
  }
  return (
    <section className="hhistory" aria-labelledby="hhistory-title">
      <h2 id="hhistory-title">Real U1 failures behind the checks</h2>
      <div className="hhistory-list">
        {FAILURES.map((row) => (
          <a key={row.id} className="hhistory-row" href={hrefOf(row)} onClick={(e) => openPhoto(e, row)}>
            <span className="hhistory-icon-tile" aria-hidden="true">
              <svg
                className="hicon-tile"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.8"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                {row.iconKind && <path d={TILE_ICONS[row.iconKind]} />}
              </svg>
              {row.thumb && (
                <img
                  className={row.thumbClass ? `hhistory-thumb ${row.thumbClass}` : 'hhistory-thumb'}
                  src={base + row.thumb}
                  alt=""
                  loading="lazy"
                  decoding="async"
                  // A photo that never arrives leaves the drawing, not a broken picture.
                  onError={(e) => {
                    e.currentTarget.hidden = true;
                  }}
                />
              )}
            </span>
            <strong className="hhistory-title">{row.title}</strong>
            <span className="hhistory-desc">
              {row.summary}
              {row.evidence && (
                <span className="hhistory-evidence">{evidenceWords(row.evidence)}</span>
              )}
            </span>
            <svg
              className="hhistory-cue"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.8"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="m9 6 6 6-6 6" />
            </svg>
          </a>
        ))}
      </div>
      <ul className="hhistory-more">
        {SETUP.map((row) => (
          <li key={row.id}>
            <a href={hrefOf(row)}>{row.title}</a>
            {row.code && <code>{row.code}</code>}
          </li>
        ))}
        <li>
          <a href={routeFor('developers', '#rules')}>
            Numbers from the saved Orca 2.4.2 test slice
          </a>
        </li>
      </ul>
    </section>
  );
}
