import type { MyU1 } from '../../lib/myU1';
import { later } from '../../lib/later';
import { reviewNotes } from '../../lib/plateChecks';
import { reviewCheck, type Check } from '../CheckMode';
import { count } from '../Inspector';
import { OrcaFixSheet } from './OrcaFixSheet';
import {
  AttentionCard,
  PatchProof,
  StudioUtility,
  type FixedCopy,
  type UtilityPanel,
} from './TechnicalDrawer';
import { TowerMove } from './TowerMove';
import type { TowerWork } from './useTowerMove';
import { NextInOrca } from './WhatDrawplateDid';

const PlanCard = later(() => import('./PrintReceiptCard').then((m) => m.PlanCard));

/** The notes after the one the answer already gave. They are about the copy that is on the plate. */
function MoreNotes({ check, tower }: { check: Check; tower: TowerWork }) {
  const { report, repaired, unreadable } = reviewCheck(check);
  if (!report || unreadable) return null;
  const shown = tower.showing
    ? tower.data!.meta.report
    : check.previewing && repaired
      ? repaired.afterReport
      : report;
  if (shown.verdict !== 'PASS') return null;
  // An answer about the tower says it in its own few words, so then every note is listed here in full.
  const all = tower.offered;
  const rest = reviewNotes(shown).slice(all ? 0 : 1);
  if (!rest.length) return null;
  return (
    <section className="idea" aria-labelledby="notes-title">
      <h2 id="notes-title">{count(rest.length, all ? 'note' : 'more note')} on this file</h2>
      <ul className="note-list">
        {rest.map((text) => <li key={text}>{text}</li>)}
      </ul>
    </section>
  );
}

/** Everything about a print that comes after its answer, its plate and its heads, one idea at a time. */
export function PrintDetails({
  check,
  copy,
  tower,
  myU1,
  showPlate,
  lead,
  open,
  set,
  cardFor,
  checkLoaded,
}: {
  check: Check;
  copy: FixedCopy;
  tower: TowerWork;
  myU1: MyU1;
  showPlate: () => void;
  lead: boolean;
  open?: UtilityPanel;
  set: (next?: UtilityPanel) => void;
  /** The file name to put on a card to keep. Only for the visitor's own print, cleared to start. */
  cardFor?: string;
  checkLoaded: () => void;
}) {
  const { report } = reviewCheck(check);
  return (
    <>
      <AttentionCard check={check} showPlate={showPlate} />
      <PatchProof check={check} copy={copy} />
      <TowerMove check={check} copy={copy} tower={tower} />
      <MoreNotes check={check} tower={tower} />
      <OrcaFixSheet check={check} />
      {/* With the tower moved, the way to print is the one for that copy, right above. */}
      {!tower.showing && (
        <NextInOrca
          check={check}
          // Everywhere else the answer has this button already.
          checkLoaded={tower.offered && check.source?.origin === 'example' ? checkLoaded : undefined}
        />
      )}
      {cardFor && report && (
        <div className="idea">
          <PlanCard report={report} name={cardFor} />
        </div>
      )}
      <StudioUtility
        check={check}
        copy={copy}
        myU1={myU1}
        showPlate={showPlate}
        lead={lead}
        open={open}
        set={set}
      />
    </>
  );
}
