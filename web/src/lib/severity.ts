/**
 * Whether flow is over a head's limit is decided by the engine's findings, never by comparing the
 * raw numbers again with another tolerance. "Jam" is not a word for any of this: it is modeled flow.
 */
import { overLimit, type GcodePreviewPayload, type U1GcodeVerifyReport, type ViolationMarker } from './drawplate.ts';

export const FLOW_CODE = 'VOLUMETRIC_OVERFLOW';

export const hasFlowFinding = (report: U1GcodeVerifyReport) =>
  (report.violationCountsByCode?.[FLOW_CODE] ?? 0) > 0 || !!report.violations?.some((v) => v.code === FLOW_CODE);

export function headOverFlow(report: U1GcodeVerifyReport, markers: ViolationMarker[], head: number): boolean {
  if (markers.some((m) => m.head === head && m.code === FLOW_CODE)) return true;
  // The engine lists only some of its findings, so a head past its cap may have none listed.
  const listed = markers.filter((m) => m.code === FLOW_CODE).length;
  const total = report.violationCountsByCode?.[FLOW_CODE] ?? 0;
  return total > listed && overLimit(report.heads[head - 1].peakFlowMm3S, report.headFlowCapsMm3S[head - 1]);
}

/** One head's flow limit, or 0 when Drawplate knows none. It has none for a nozzle size it does not check. */
export const headFlowLimit = (report: U1GcodeVerifyReport, head: number): number =>
  report.advisories.some((a) => a.code === 'UNSUPPORTED_NOZZLE_DIAMETER') ? 0 : report.headFlowCapsMm3S[head - 1];

/** Whether any head this print uses has a limit to draw a line for. */
export const hasFlowLimit = (report: U1GcodeVerifyReport): boolean =>
  report.heads.some((h, i) => h.used && headFlowLimit(report, i + 1) > 0);

/** Per layer, the hardest move as a multiple of its limit, and whether the findings call that over. */
export function layerFlow({ segments: a, meta }: Pick<GcodePreviewPayload, 'segments' | 'meta'>) {
  const flow = hasFlowFinding(meta.report);
  return meta.layerZMm.map((_, l) => {
    let peak = 0;
    for (let i = meta.layerSegmentOffsets[l] * 7; i < meta.layerSegmentOffsets[l + 1] * 7; i += 7)
      if (a[i + 6] !== 1) peak = Math.max(peak, a[i + 5]);
    return { peak, over: flow && peak > 1 };
  });
}
