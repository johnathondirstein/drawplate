/**
 * The words on the prime tower card, as plain functions a test can call without a browser. The surgeon
 * and its second reader write for a log. Nothing they write reaches the page as it is.
 */
import type { RegionKind, RelocateResult } from './u1Surgeon.ts';
import type { InvariantReport } from './u1SurgeonVerify.ts';

export type CardRepair = Omit<RelocateResult, 'bytes'>;

/** Said on every card that shows a move. No one has printed a moved tower yet. */
export const HONESTY_NOTE =
  "Software-proven geometry move — not yet physically print-tested. Check the moved prime tower in Snapmaker Orca's preview before printing.";

type CheckKey = 'I1' | 'I2' | 'I3' | 'I4' | 'I5';
const CHECKS: readonly { key: CheckKey; name: string; passed: string }[] = [
  { key: 'I1', name: 'Your parts are unchanged', passed: 'Every line your parts are printed with is the same in both files.' },
  { key: 'I2', name: 'Filament amounts are unchanged', passed: 'Each head pushes out the same amount of filament in both files.' },
  { key: 'I3', name: 'The tower is clear of your parts', passed: 'It keeps at least 6 mm away from them, and all of it is inside its new area.' },
  { key: 'I4', name: 'The file check finds nothing new', passed: 'Drawplate checked the moved copy again. No problem or note was added.' },
  { key: 'I5', name: 'The tower moved in one piece', passed: 'Every line of the tower shifted by the same distance.' },
];

export type ProofState = 'passed' | 'failed' | 'unchecked';
export const PROOF_WORD: Record<ProofState, string> = {
  passed: 'Passed',
  failed: 'Failed',
  unchecked: 'Not checked',
};
export type ProofRow = { name: string; state: ProofState; detail: string };

/** Without a second reading, every check is listed as not checked. */
export function proofRows(proof: InvariantReport | null): ProofRow[] {
  return CHECKS.map(({ key, name, passed }) => {
    const state: ProofState = proof?.[key].ok
      ? 'passed'
      : !proof || (key === 'I4' && !proof.engine.ran)
        ? 'unchecked'
        : 'failed';
    const detail = { passed, failed: 'This check did not pass.', unchecked: 'This check did not run.' }[state];
    return { name, state, detail };
  });
}

/** Whether the file check has this note about the tower, before and after the move. */
function note(proof: InvariantReport | null, code: 'PRIME_TOWER_PAST_EDGE' | 'PRIME_TOWER_OUTSIDE_MESH') {
  const had = (proof?.engine.before?.advisoryCountsByCode?.[code] ?? 0) > 0;
  const has = (proof?.engine.after?.advisoryCountsByCode?.[code] ?? 0) > 0;
  return { cleared: had && !has, stays: has };
}

export type Tone = 'safe' | 'warn' | 'fault' | 'quiet';

/**
 * The word at the top of the card. "Repaired" is said only when the tower moved, all five checks
 * passed, and neither the surgeon nor the file check still has something to say about its place.
 */
export function cardHeadline(repair: CardRepair, proof: InvariantReport | null): { word: string; tone: Tone } {
  if (repair.status === 'fail-closed') return { word: 'Not repaired', tone: 'warn' };
  if (repair.status === 'not-needed') return { word: 'Not moved', tone: 'quiet' };
  if (!repair.towerBoxAfter) return { word: 'The move is not complete', tone: 'fault' };
  if (!proof) return { word: 'Moved, not checked', tone: 'warn' };
  const states = proofRows(proof).map((row) => row.state);
  if (states.includes('failed')) return { word: 'Moved, but a check failed', tone: 'fault' };
  if (states.includes('unchecked') || !proof.ok) return { word: 'Moved, not fully checked', tone: 'warn' };
  const left = note(proof, 'PRIME_TOWER_OUTSIDE_MESH').stays || note(proof, 'PRIME_TOWER_PAST_EDGE').stays;
  if (repair.partial || left) return { word: 'Partly repaired', tone: 'warn' };
  return { word: 'Repaired', tone: 'safe' };
}

/** A length for reading. A real distance is never rounded down to nothing. */
export function mm(value: number): string {
  if (!Number.isFinite(value)) return 'not known';
  if (value > 0 && value < 0.1) return 'under 0.1\u00a0mm';
  return `${Number(value.toFixed(1))}\u00a0mm`;
}

/** "10.6 mm left and 14.8 mm toward the front" */
export function moveWords({ dxMm, dyMm }: Pick<CardRepair, 'dxMm' | 'dyMm'>): string {
  const ways = [
    dxMm && `${mm(Math.abs(dxMm))} ${dxMm < 0 ? 'left' : 'right'}`,
    dyMm && `${mm(Math.abs(dyMm))} toward the ${dyMm < 0 ? 'front' : 'back'}`,
  ];
  return ways.filter(Boolean).join(' and ');
}

/** Where the tower went, after "into". */
export const REGION_NAME: Record<RegionKind, string> = {
  mesh: 'the area the U1 probes',
  core: 'the evenly heated middle of the plate',
  wide: 'a clear spot on the plate',
};

/** What was done and what is left, under the headline. */
export function cardLead(repair: CardRepair, proof: InvariantReport | null): string[] {
  if (repair.status === 'not-needed')
    return ['Drawplate found no move that would help. Your file was not changed.'];
  if (repair.status === 'fail-closed') return [refusal(repair.reason), 'Your file was not changed.'];
  if (!repair.towerBoxAfter) return ['Drawplate could not tell where the tower went, so there is no copy to save.'];

  const said = [`The prime tower moved ${moveWords(repair)}${repair.region ? `, into ${REGION_NAME[repair.region]}` : ''}.`];
  if (!proof?.ok) return [...said, 'Not every check passed, so there is no copy to save.'];
  said[0] += ' No part moved.';
  if (note(proof, 'PRIME_TOWER_PAST_EDGE').cleared) said.push('It no longer reaches past the back edge of the plate.');
  const mesh = note(proof, 'PRIME_TOWER_OUTSIDE_MESH');
  if (repair.meshOverhangAfterMm > 0)
    said.push(
      `Part of its first layer is still up to ${mm(repair.meshOverhangAfterMm)} outside the area the U1 probes${
        repair.meshBoxTooSmall ? ', because the tower is bigger than that area' : ''
      }. That note stays, and the tower can still come loose there. To clear it, have the start G-code probe the full bed.`,
    );
  else if (mesh.stays) said.push('The file check still says the tower starts outside the area the U1 probes.');
  return said;
}

/** Why no move was made, in words for the page. */
export function refusal(reason: string | null): string {
  const why = reason ?? '';
  if (/larger than the probed area/.test(why))
    return 'The tower is bigger than the area the U1 probes, so no move can fit it inside. Have the start G-code probe the full bed instead.';
  if (/no collision-free/.test(why))
    return 'There is no free spot that keeps the tower 6 mm away from your parts. Make room on the plate in Snapmaker Orca, then slice again.';
  if (/cannot be told apart|separate places|not tower-owned/.test(why))
    return 'Drawplate cannot tell the tower from what prints next to it. Move the tower in Snapmaker Orca, then slice again.';
  if (/taller printed part|safe lift/.test(why))
    return 'After the move, the nozzle could hit a taller part on its way to the tower. Move the tower in Snapmaker Orca, then slice again.';
  if (/^un(readable|supported) G-code/.test(why))
    return 'This file has moves Drawplate cannot shift safely. Move the tower in Snapmaker Orca, then slice again.';
  return 'Drawplate found no move it can prove is safe. Move the tower in Snapmaker Orca, then slice again.';
}

/** What a finished move does not promise. */
export function limits(repair: CardRepair): string[] {
  if (repair.status !== 'repaired') return [];
  const said: string[] = [];
  if (repair.region === 'mesh')
    said.push('Drawplate takes the probed area to be the box around your parts. Nobody has measured whether the U1 probes every corner of it.');
  const travel = repair.caveats.map((c) => /travel without extrusion still reaches ([\d.]+) mm/.exec(c)?.[1]).find(Boolean);
  if (travel) said.push(`Between tower lines, the nozzle still travels up to ${mm(Number(travel))} outside that area without printing.`);
  said.push('Notes the slicer wrote into the file still give the old tower position.');
  return said;
}

export type Fact = { name: string; value: string };

/** The few numbers worth reading. The gap is the smaller of the two readings, rounded down. */
export function cardFacts(repair: CardRepair, proof: InvariantReport | null): Fact[] {
  const { trigger } = repair;
  const moved = repair.status === 'repaired' && !!repair.towerBoxAfter;
  const facts: Fact[] = [];
  const change = (name: string, before: number, after: number | undefined) => {
    if (before > 0)
      facts.push({ name, value: moved && after !== undefined ? `${mm(before)} before, ${after > 0 ? mm(after) : 'none'} now` : mm(before) });
  };
  if (moved) {
    facts.push({ name: 'Moved', value: moveWords(repair) });
    const gap = Math.min(repair.clearanceMm, proof?.measured.clearanceMm ?? Infinity);
    if (Number.isFinite(gap)) facts.push({ name: 'Gap to the nearest part', value: `at least ${mm(Math.floor(gap * 10) / 10)}` });
  }
  // Every area the tower can move into lies inside the plate, and the third check proves it is in there.
  change('Past the plate edge', trigger.pastEnvelopeMm, proof?.I3.ok ? 0 : undefined);
  if (trigger.adaptiveMesh) change('Outside the probed area', trigger.meshOverhangMm, repair.meshOverhangAfterMm);
  return facts;
}
