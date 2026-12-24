import type { MyU1 } from '../../lib/myU1';
import { later } from '../../lib/later';
import { reviewCheck, type Check } from '../CheckMode';
import { OrcaFixSheet } from './OrcaFixSheet';
import {
  AttentionCard,
  PatchProof,
  StudioUtility,
  type FixedCopy,
  type UtilityPanel,
} from './TechnicalDrawer';
import { TowerMove } from './TowerMove';

const PlanCard = later(() => import('./PrintReceiptCard').then((m) => m.PlanCard));

/** Everything about a print that comes after its answer and its plate, down to the end of the page. */
export function PrintDetails({
  check,
  copy,
  myU1,
  showPlate,
  lead,
  open,
  set,
  cardFor,
}: {
  check: Check;
  copy: FixedCopy;
  myU1: MyU1;
  showPlate: () => void;
  lead: boolean;
  open?: UtilityPanel;
  set: (next?: UtilityPanel) => void;
  /** The file name to put on a card to keep. Only for the visitor's own print, cleared to start. */
  cardFor?: string;
}) {
  const { report } = reviewCheck(check);
  return (
    <>
      <PatchProof check={check} copy={copy} />
      <TowerMove key={check.original?.receipt.receiptId} check={check} copy={copy} />
      <OrcaFixSheet check={check} />
      <AttentionCard check={check} showPlate={showPlate} />
      <StudioUtility
        check={check}
        copy={copy}
        myU1={myU1}
        showPlate={showPlate}
        lead={lead}
        open={open}
        set={set}
      />
      {cardFor && report && <PlanCard report={report} name={cardFor} />}
    </>
  );
}
