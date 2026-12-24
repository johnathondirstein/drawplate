/**
 * What a verdict covers, beyond the lines of the file: where Layer 1 sits on the plate, what was
 * chosen by hand in place of what the file says, and a slice check that did not pass.
 */
import type { U1GcodeVerifyReport } from './drawplate.ts';
import type { SliceVerifyResponse } from './useU1Link.ts';

/** The evenly heated middle of the U1 plate, in mm: min X, min Y, max X, max Y. */
export const HEATED_CORE = [22, 24, 248, 248] as const;

/** How far Layer 1 reaches past the heated middle, in words. Null when it is inside. */
export function placementOverflow(
  report: Pick<U1GcodeVerifyReport, 'layer1BoundsMm' | 'advisories'>,
): string | null {
  const bounds = report.layer1BoundsMm;
  const past = bounds
    ? (
        [
          [HEATED_CORE[0] - bounds[0], 'left'],
          [HEATED_CORE[1] - bounds[1], 'front'],
          [bounds[2] - HEATED_CORE[2], 'right'],
          [bounds[3] - HEATED_CORE[3], 'back'],
        ] as const
      )
        .filter(([mm]) => mm > 0)
        .map(([mm, side]) => `${Math.ceil(mm * 10 - 1e-6) / 10} mm past the ${side}`)
    : [];
  if (past.length) return past.join(' and ');
  return report.advisories?.some((a) => a.code === 'COLD_CORE_INTRUSION')
    ? 'past the edge of the heated area'
    : null;
}

/** Whether the file itself names a nozzle size. The engine assumes one when it does not. */
export function namesNozzle(gcode: Uint8Array): boolean {
  const text = new TextDecoder();
  const ends =
    text.decode(gcode.subarray(0, 262144)) + '\n' + text.decode(gcode.subarray(-524288));
  return /^[ \t]*;[ \t]*nozzle_diameter[ \t]*[=:][^\r\n]*\d/im.test(ends);
}

/** What the file says on its own: a check run without the choices made by hand. */
export type Declared = { report: U1GcodeVerifyReport; nozzle: boolean };

const stated = (report: U1GcodeVerifyReport, head: number): string | undefined => {
  const source = report.materialSources?.[head];
  return source === undefined || source === 'detected' || source === 'user-confirmed'
    ? report.headPolymers[head]
    : undefined;
};

/** A name for each head where what was checked is not what the file says. */
export function overrideNote(report: U1GcodeVerifyReport, declared?: Declared): string | null {
  const materials = new Map<string, number[]>();
  const nozzles = new Map<string, number[]>();
  const fileNozzle = report.fileDeclaredNozzleMm;
  report.heads.forEach((head, i) => {
    if (!head.used) return;
    const was =
      report.fileDeclaredPolymers?.[i] ?? (declared ? stated(declared.report, i) : undefined);
    const now = report.appliedPolymers?.[i] ?? report.headPolymers[i];
    if (was && now && was !== now) {
      const key = `${now}, file declares ${was}`;
      materials.set(key, [...(materials.get(key) ?? []), i + 1]);
    }
    const wasMm =
      (Array.isArray(fileNozzle) ? fileNozzle[i] : fileNozzle) ??
      (declared?.nozzle ? declared.report.headNozzleMm[i] : undefined);
    const nowMm = report.headNozzleMm[i];
    if (wasMm && nowMm && wasMm !== nowMm) {
      const key = `${nowMm} mm nozzle, file declares ${wasMm} mm`;
      nozzles.set(key, [...(nozzles.get(key) ?? []), i + 1]);
    }
  });
  const lines = [...materials, ...nozzles].map(([what, heads]) => {
    const where = `${heads.length === 1 ? 'Head' : 'Heads'} ${heads.join(' and ')}`;
    const [now, was] = what.split(', ');
    return `${where} checked as ${now}, ${was}.`;
  });
  return lines.length ? `Checked with your choice. ${lines.join(' ')}` : null;
}

/** A sliced file is only passed when the bed mesh did not say otherwise. */
export const slicePassed = (result: SliceVerifyResponse) =>
  result.verdict === 'PASS' && result.bedMeshCheck?.ok !== false && !result.setupIssue &&
  !result.effectiveSettingsAudit?.blocking?.length;

const printSettings: Record<string, string> = {
  layerHeight: 'layer height',
  firstLayerHeight: 'first layer height',
  topShellLayers: 'top shell layers',
  supportInterfaceSpeed: 'support interface speed',
  supportInterfaceTopLayers: 'top interface layers',
  supportInterfaceBottomLayers: 'bottom interface layers',
  supportInterfaceFilament: 'support interface filament',
  supportTopZDistance: 'top support gap',
  supportBottomZDistance: 'bottom support gap',
  supportInterfacePattern: 'support contact pattern',
  supportInterfaceSpacing: 'top contact line spacing',
  supportBottomInterfaceSpacing: 'bottom contact line spacing',
  supportInterfaceLoopPattern: 'support contact loops',
  supportAngle: 'support direction',
  enableSupport: 'supports',
  enableSupportInterface: 'support contact layers',
  enablePrimeTower: 'the prime tower',
  primeTowerBrimWidth: 'prime tower brim width',
  filamentMapping: 'filament assignments',
  printSequence: 'print sequence',
  nozzleDiameter: 'nozzle diameter',
  printerNozzle: 'the printer nozzle',
  printableArea: 'the printable area',
  heatingBeforeExtrusion: 'heating before printing',
};

/** The first reason a finished slice did not pass. */
export function sliceReason(result: SliceVerifyResponse): string {
  const blocker = result.placementBlockers?.[0];
  if (blocker) return blocker.message;
  const problem = result.report?.violations?.[0];
  if (problem) return `Check the sliced file${problem.line > 0 ? ' at line ' + problem.line : ''} before printing.`;
  if (result.bedMeshCheck?.ok === false)
    return 'Layer 1 extends outside the safe PEI or bed mesh zone';
  if (result.setupIssue) return result.setupIssue;
  const drift = result.effectiveSettingsAudit?.blocking;
  if (drift?.includes('currBedType'))
    return "Orca's output is not set up for the U1's Textured PEI Plate. Check the plate type in Snapmaker Orca";
  if (drift?.length) {
    const names = [...new Set(drift.map((key) => printSettings[key] ?? 'the print profile'))];
    return `Check ${names.join(', ')} in Snapmaker Orca. The exported file has different or missing settings.`;
  }
  return 'Review this plate in Snapmaker Orca and export it again.';
}

/** Why the page may not call this project ready after its last slice check. Null when it may. */
export function sliceHold(
  state: { phase: 'done'; result: SliceVerifyResponse } | { phase: 'error'; message: string },
): string | null {
  if (state.phase === 'error') return `The check stopped. ${state.message}`;
  return slicePassed(state.result) ? null : sliceReason(state.result);
}

/** Held outside the page, so leaving a file and coming back does not forget a failed check. */
const holds = new Map<string, string>();

/** Records how one finished slice check ended. A passing one lifts the hold. */
export function recordSlice(key: string, reason: string | null) {
  if (reason === null) holds.delete(key);
  else holds.set(key, reason);
}

export const heldSlice = (key: string): string | null => holds.get(key) ?? null;
