import type { ConvertNozzle } from './projectNozzle.ts';
import { humanizeDetail, type ConvertInspectReport, type Tone } from './drawplate.ts';

/**
 * The developer page's one-line answer about a converted model. Fitting the plate is not enough: it
 * is green only when nothing overlaps, nothing hangs without support, the nozzle is the one the project
 * was saved for and the engine has no warnings.
 */
export function modelVerdict(
  { fidelityDiff: diff, xrayReport: xray, scarMap, releaseSupport, receipt }: ConvertInspectReport,
  stl: boolean,
  nozzle?: ConvertNozzle,
): { tone: Tone; title: string; notes: string[] } {
  const problems: string[] = [];
  if (!diff.fitsU1Bed) problems.push('it does not fit the plate');
  if (!stl && diff.sourceObjects !== diff.outputObjects) problems.push('some parts did not come across');
  if (xray?.collidingPartPairs) problems.push('some parts overlap');
  // The lines above already say these in plainer words.
  const blocking = (xray?.blockingIssues ?? []).filter((raw) => !/colliding|overlapping|outside/i.test(raw));
  if (blocking.length && !problems.length) problems.push('the model needs a fix');

  const release = releaseSupport ?? receipt.releaseSupport;
  const overhang = scarMap?.totalAreaCm2 ?? 0;
  // The engine says when a project's supports are off. A project it says nothing about is not held up.
  const status = stl ? undefined : receipt.supportStatus;
  const held = !!release?.requested || (!!status && !/supports are off/i.test(status.reason));
  const bare = overhang > 0 && !held;
  if (bare && !problems.length) problems.push('supports are off');

  const notes = [
    ...(nozzle?.warning ? [nozzle.warning] : []),
    ...blocking.map(humanizeDetail),
    ...(bare ? [`${overhang.toFixed(1)}\u00a0cm² of overhang is steep enough to need supports.`] : []),
    ...(xray ? [] : ['Drawplate could not look for overlaps and overhangs in this model.']),
    ...new Set([...receipt.polymerWarnings, ...diff.warnings].map(humanizeDetail)),
  ];
  if (problems.length) return { tone: 'warn', title: `Converted, but ${problems.join(' and ')}`, notes };
  if (notes.length) return { tone: 'warn', title: 'Converted, but check these first', notes };
  return { tone: 'pass', title: 'Converted for the U1', notes };
}
