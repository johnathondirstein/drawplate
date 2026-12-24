import type { U1GcodeVerifyReport } from './drawplate';
import { deltaE00, hexToLab } from './peel.ts';
import { polymerFamily } from './polymer.ts';
import { placementOverflow } from './verdictScope.ts';
import type { BayStatus, PreflightHeadVerdict, PreflightResult, WatchStatusV2 } from './watch';

/** The parts of a check that say what a file needs on each head. */
export type PreflightReport = Pick<
  U1GcodeVerifyReport,
  'verdict' | 'heads' | 'headPolymers' | 'headNozzleMm' | 'materialSources' | 'layer1BoundsMm' | 'advisories'
>;

/** A reading older than this says nothing about what is loaded now. */
export const FRESH_MS = 5000;
/** Colors further apart than this are clearly not the same spool. */
const OTHER_COLOR = 20;

/** "Snapmaker PLA Matte" and "PLA+" are PLA. A name the U1 does not cover only matches itself. */
const family = (name: string): string => polymerFamily(name) ?? name.trim().toUpperCase();

const isNamed = (name: string | null | undefined): name is string =>
  !!name?.trim() && !/^unknown/i.test(name.trim());

/** The file itself named this filament, so it can be held against the spool. */
const fileNames = (report: PreflightReport, index: number) =>
  isNamed(report.headPolymers[index]) &&
  !['missing', 'unknown', 'default'].includes(report.materialSources?.[index] ?? 'detected');

/** Why the readings as a whole cannot be used, or an empty string. */
function unusable(status: WatchStatusV2 | null | undefined, nowMs: number): string {
  if (status?.connecting) return 'Waiting for the first reading from your U1';
  if (!status || (status.mode !== 'LIVE' && status.mode !== 'RECORDED_DEMO'))
    return 'No reading from the printer';
  if (status.mode === 'LIVE' && 'eventTime' in status &&
      !(typeof status.eventTime === 'number' && Number.isFinite(status.eventTime) && status.eventTime >= 0))
    return 'Waiting for a fresh reading from the U1';
  const age = nowMs - Date.parse(status.observedAtIso ?? '');
  return status.stale || !(age >= 0 && age <= FRESH_MS) ? 'The last reading is too old' : '';
}

/** The spools can all match while the printer itself needs attention. */
function printerHold(status: WatchStatusV2 | null | undefined): string | null {
  if (status?.state === 'error' || status?.exceptions?.length)
    return 'Check the error on your U1 screen';
  if (status?.state === 'printing' || status?.state === 'paused')
    return 'The printer is busy with a print';
  if (!status?.state || !['standby', 'idle', 'complete'].includes(status.state))
    return 'Waiting for the U1 to report it is idle';
  if (status.dockSummary?.healthy === false || status.bays?.some((b) => b.dock?.healthy === false))
    return 'Check the print heads on your U1';
  if (status.bays?.some((b) => b.dock?.invalidPin))
    return 'The U1 could not confirm the print head positions';
  return null;
}

/** What still keeps filament from reaching the nozzle, or an empty string when it is loaded. */
function notLoaded(bay: BayStatus | undefined): string {
  if (!bay) return 'The printer does not report this head';
  const state = bay.channelState?.toLowerCase();
  if (bay.feed === 'preloaded' || state === 'preload_finish')
    return 'Filament is only preloaded';
  if (bay.feed === 'empty') return 'No filament loaded';
  if (bay.feed === 'moving') return 'Filament is still loading';
  if (bay.feed === 'error') return 'The feeder reports an error';
  if (state === 'load_finish' && bay.feed === 'unknown') {
    if (bay.filamentDetectedSource === 'head_sensor' && bay.filamentDetected === false)
      return 'No filament at the sensor';
    if (bay.filamentDetectedSource !== 'head_sensor')
      return 'The sensor at the toolhead gave no reading';
  }
  if (bay.feed !== 'loaded' || (state !== 'load_finish' && state !== 'wait_insert'))
    return 'The printer does not say if this is loaded';
  if (bay.filamentDetected === false) return 'No filament at the sensor';
  // The feeder alone cannot tell us that filament has reached the toolhead.
  if (bay.filamentDetectedSource === 'feeder_sensor' || bay.filamentDetectedSource === 'unknown')
    return 'The sensor at the toolhead gave no reading';
  return bay.filamentDetected === true ? '' : 'The filament sensor gave no reading';
}

/** The picture and the preflight must agree about whether the nozzle has filament. */
export function displayedFeed(bay?: BayStatus): BayStatus['feed'] {
  if (!bay || (bay.feed === 'loaded' && notLoaded(bay))) return 'unknown';
  if (bay.feed === 'empty' && bay.filamentDetected) return 'unknown';
  return bay.feed;
}

/** Only a continuous, unchanged loaded reading may keep a person's confirmation. */
export function spoolKey(bay: BayStatus | undefined): string | undefined {
  if (!bay || displayedFeed(bay) !== 'loaded') return undefined;
  return JSON.stringify([
    bay.material, bay.materialSource, bay.colorHex, bay.nozzleMm, bay.nozzleSource,
    bay.channelState, bay.filamentDetectedSource, bay.disableAuto, bay.rfid?.present,
    bay.rfid?.ghostRfid, bay.rfid?.sku,
  ]);
}

export function stillConfirmed(
  saved: Readonly<Record<number, string>>,
  bays?: readonly BayStatus[],
): Record<number, string> {
  const kept: Record<number, string> = {};
  for (const bay of bays ?? []) {
    const key = saved[bay.head];
    if (key && key === spoolKey(bay)) kept[bay.head] = key;
  }
  return kept;
}

/** The size at this head, unless it is only kept from an earlier reply or never said. */
const confirmedNozzle = (bay: BayStatus): number | null =>
  bay.nozzleSource === 'stale-cache' || bay.nozzleSource === 'unknown' ? null : bay.nozzleMm;

/** How the live monitor should connect to the cockpit camera hub (idle hubs wake on first stream). */
export function cameraDisplayMode(
  camera: WatchStatusV2['camera'],
): 'unsupported' | 'offline' | 'stills' | 'stream' {
  if (!camera || camera.state === 'unsupported') return 'unsupported';
  if (camera.state === 'offline') return 'offline';
  return camera.source === 'stills' ? 'stills' : 'stream';
}

/** Whether Peel Lab can request an on-demand snapshot from the connected printer. */
export function canCaptureCamera(camera: WatchStatusV2['camera']): boolean {
  return !!camera && camera.state !== 'unsupported' && camera.state !== 'offline';
}

/**
 * Is the right filament really at the nozzle on every head this file uses?
 *
 * The printer reports `preload_finish` when filament has only been pulled into the bay. A print
 * started then can stop for runout, so only `load_finish` with filament at the sensor counts. What
 * the printer cannot say, a person has to confirm. What is clearly wrong cannot be confirmed away.
 *
 * `confirmed` lists the heads, 1 to 4, that the person has looked at.
 */
export function evaluatePreflight(
  report: PreflightReport,
  fileColors: readonly (string | null)[],
  status: WatchStatusV2 | null | undefined,
  confirmed: readonly number[],
  nowMs: number,
  scope?: { plate?: number; plates: number },
): PreflightResult {
  const blind = unusable(status, nowMs);
  const plate = scope && scope.plates > 1 && scope.plate !== undefined ? `Plate ${scope.plate}` : null;
  const subject = plate ?? 'File';

  function look(index: number): PreflightHeadVerdict {
    const head = index + 1;
    const used = !!report.heads[index]?.used;
    const expectedMaterial = used && fileNames(report, index) ? report.headPolymers[index] : null;
    const expectedNozzleMm = used ? (report.headNozzleMm[index] ?? null) : null;
    const expectedColorHex = used ? (fileColors[index] ?? null) : null;
    const answer = (
      tone: PreflightHeadVerdict['tone'],
      headline: string,
      needsUserConfirm = false,
      confirmedByUser = false,
    ): PreflightHeadVerdict => ({
      head,
      used,
      tone,
      headline,
      needsUserConfirm,
      expectedMaterial,
      expectedNozzleMm,
      expectedColorHex,
      confirmedByUser,
    });

    if (!used) return answer('skip', plate ? `Not used on ${plate}` : 'Not used in this file');
    if (blind) return answer('hold', blind);
    const bay = status?.bays?.find((b) => b.head === head);
    const missing = notLoaded(bay);
    if (!bay || missing) return answer('hold', missing);

    const nozzleMm = confirmedNozzle(bay);
    if (
      expectedNozzleMm !== null &&
      nozzleMm !== null &&
      Math.abs(expectedNozzleMm - nozzleMm) > 0.01
    )
      return answer('hold', `${subject} needs a ${expectedNozzleMm} mm nozzle, this is ${nozzleMm} mm`);

    const loaded = isNamed(bay.material) && bay.materialSource !== 'unknown' ? bay.material : null;
    if (expectedMaterial && loaded && family(expectedMaterial) !== family(loaded))
      return answer('hold', `${subject} needs ${expectedMaterial}, ${loaded} is loaded`);

    const open = [
      !loaded || !expectedMaterial ? 'filament' : '',
      expectedNozzleMm === null || nozzleMm === null ? 'nozzle' : '',
    ].filter(Boolean);
    if (open.length) {
      return confirmed.includes(head)
        ? answer('go', `You confirmed the ${open.join(' and ')}`, true, true)
        : answer('hold', `Check the ${open.join(' and ')} yourself`, true);
    }

    const want = expectedColorHex ? hexToLab(expectedColorHex) : undefined,
      have = bay.colorHex ? hexToLab(bay.colorHex) : undefined;
    if (want && have && deltaE00(want, have) > OTHER_COLOR)
      return answer('note', 'Loaded, in a different color');
    return answer('go', 'Loaded to the nozzle');
  }

  const heads: PreflightResult['heads'] = [look(0), look(1), look(2), look(3)];
  const used = heads.filter((h) => h.used);
  const held = heads.filter((h) => h.tone === 'hold');

  const jobHoldReason = !used.length
    ? plate ? 'No print moves on this plate' : 'This file does not print with any head'
    : report.verdict === 'FAIL' || report.verdict === 'INVALID'
      ? plate ? 'Drawplate found a problem on this plate' : 'Drawplate found a problem in this file'
      : report.verdict !== 'PASS'
        ? plate ? 'The plate is not fully checked' : 'The file is not fully checked'
        : placementOverflow(report)
          ? 'Move the model into the heated area'
          : blind || printerHold(status);
  const go = !jobHoldReason && !held.length;

  let headline: string;
  if (jobHoldReason) headline = jobHoldReason;
  else if (held.length === 1) headline = `Head ${held[0].head} is not ready`;
  else if (held.length) headline = `Heads ${listed(held.map((h) => h.head))} are not ready`;
  else headline = 'Loaded for this file';
  if (plate && scope?.plate !== undefined) {
    const where = scope.plate <= scope.plates ? `${plate} of ${scope.plates}` : `${plate} (${scope.plates} plates in the file)`;
    if (!go) headline = `${where}. ${headline}`;
    else if (used.some((h) => h.tone === 'note' || h.confirmedByUser))
      headline = `Filaments loaded for ${where.toLowerCase()}`;
    else headline = `Filaments match ${where.toLowerCase()}`;
  }
  return { go, headline, jobHoldReason, heads };
}

/** "2 and 4", or "1, 2 and 4". */
function listed(heads: number[]) {
  return heads.slice(0, -1).join(', ') + ' and ' + heads[heads.length - 1];
}

/**
 * The spool colors a slicer wrote into its G-code, one for each head. With more than four filaments
 * the list no longer says which head gets which, so nothing is returned.
 */
export function fileColorsFrom(gcode: string): (string | null)[] {
  const line =
    /^;\s*filament_colou?r\s*[=:]\s*(.+)$/im.exec(gcode) ??
    /^;\s*extruder_colou?r\s*[=:]\s*(.+)$/im.exec(gcode);
  const colors = line?.[1].split(/[;,]/).map((c) => c.trim().replace(/^"|"$/g, '')) ?? [];
  if (colors.length > 4) return [null, null, null, null];
  return [0, 1, 2, 3].map((i) => (/^#[0-9a-f]{6}/i.test(colors[i] ?? '') ? colors[i].slice(0, 7) : null));
}
