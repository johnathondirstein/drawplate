import type { GcodePreviewPayload, SupportCrossing, SupportLayerEvidence, U1GcodeVerifyReport } from './drawplate';

export type Contact = {
  at: SupportCrossing;
  roof: boolean;
  body: boolean;
  model: string;
  support: string;
  title: string;
  note: string;
  /** What to change in Snapmaker Orca, only when this file gives a reason to. */
  fix?: string;
};

/** A material in this file, never inferred from an idle head, a live spool or a fallback. */
function named(r: U1GcodeVerifyReport, head: number) {
  const i = head - 1;
  if (!r.heads[i]?.used || !['detected', 'archive'].includes(r.materialSources?.[i] ?? '')) return;
  const name = r.headPolymers[i];
  const declared = r.fileDeclaredPolymers?.[i];
  if (name && (!declared || declared === name)) return name;
}

function contact(
  r: U1GcodeVerifyReport, evidence: SupportLayerEvidence,
  at: SupportCrossing | null, roof: boolean, body: boolean,
): Contact[] {
  if (!at) return [];
  const model = named(r, at.modelHead);
  const support = named(r, at.supportHead);
  if (!model || !support) return [];
  const same = model === support;
  const label = body ? 'support' : 'interface';
  const title = roof
    ? `${support} ${label} under this ${model} bridge`
    : `${support} ${label} on this ${model} surface`;
  let note = same ? 'The same material meets here. Removing the support could leave marks.' :
    'These paths use different materials. Check the fit on a small print first.';
  if (!same && [model, support].every((m) => ['PETG', 'PLA'].includes(m))) {
    note = roof ? 'The two plastics can separate more easily. A small test can show how the underside will look.' :
      'This is where the support starts on the part. Check that it stays put as the support grows.';
  }
  return [{ at, roof, body, model, support, title, note, fix: change(r, evidence, at, model, support, roof) }];
}

const SLICE_AGAIN = 'slice again and open the new file here';
const TRY_PETG = `set Top interface layers above 0, choose PETG for Support/raft interface, then ${SLICE_AGAIN}.`;

/** An Orca change is only offered for what the file's own settings and lines show is missing. */
function change(r: U1GcodeVerifyReport, e: SupportLayerEvidence, at: SupportCrossing, model: string, support: string, roof: boolean) {
  if (e.settingsConflict)
    return `The file lists conflicting support settings. Check Process > Support in Snapmaker Orca, then ${SLICE_AGAIN}.`;
  // No top interface was asked for, so nothing was sliced to sit under a bridge.
  const noRoof = e.topLayers === 0 && !e.underBridge;
  const already = e.underBridge && named(r, e.underBridge.supportHead) === 'PETG';
  if (roof && model === 'PLA' && support === 'PLA' && !already) {
    const petg = r.featureExtrusion?.heads.find((h) => h.supportInterfaceMm3 > 0 && named(r, h.head) === 'PETG');
    const top = e.topLayers ?? 0;
    // The settings already ask for it, so choosing it again would change nothing.
    if (petg && top > 0)
      return `This file already prints PETG support interface on Head ${petg.head} and asks for ${top} top interface layer${top === 1 ? '' : 's'}, but the path matched here is PLA. In Snapmaker Orca's Preview, check around layer ${at.supportLayer} whether PETG interface reaches under this bridge.`;
    const base = e.aboveSurface;
    const low = base && named(r, base.supportHead) === 'PETG' ? `PETG is at the support base on layer ${base.supportLayer}. ` : '';
    return noRoof
      ? `${low}Top interface layers is 0 in this file. To try PETG under this bridge, ${TRY_PETG}`
      : `${low}To try PETG under this bridge, choose PETG for Support/raft interface in Snapmaker Orca, then ${SLICE_AGAIN}.`;
  }
  if (!roof && noRoof && model === 'PLA')
    return `Top interface layers is 0 in this file, so it asks for no interface under bridges. To put PETG under PLA bridges, ${TRY_PETG}`;
}

/** Every location comes from a pair of actual extrusion lines. One pair cannot clear a whole roof. */
export function supportReview(r: U1GcodeVerifyReport) {
  const f = r.featureExtrusion;
  if (!f || r.overrideActive || r.incompleteCoverage || r.verdict !== 'PASS' ||
      r.advisories.some((a) => a.code === 'MATERIAL_HEADER_CONFLICT')) return;
  const e = f.supportLayers;
  if (!e) return;
  const spots = [
    ...contact(r, e, e.underBridge, true, false),
    ...contact(r, e, e.bodyUnderBridge, true, true),
    ...contact(r, e, e.aboveSurface, false, false),
    ...contact(r, e, e.bodyAboveSurface, false, true),
  ];
  const unnamed: number[] = [];
  const uses = f.heads.flatMap(h => {
    const material = named(r, h.head);
    if (!material) {
      if (h.supportBodyMm3 > 0 || h.supportInterfaceMm3 > 0) unnamed.push(h.head);
      return [];
    }
    const roles: string[] = [];
    if (h.modelMm3 > 0) roles.push('part');
    if (h.supportBodyMm3 > 0) roles.push('support body');
    if (h.supportInterfaceMm3 > 0) roles.push('support interface');
    if (h.primeTowerMm3 > 0) roles.push('prime tower');
    if (h.otherMm3 > 0) roles.push('other paths');
    if (!roles.length) return [];
    const ranges = e.interfaceByHead[h.head - 1] ?? [];
    const layers = ranges.map(([start, end]) => start === end ? String(start) : `${start}–${end}`);
    return [{ material, head: h.head, roles, layers }];
  });
  if (!spots.length && !f.heads.some(h => h.supportInterfaceMm3 > 0 || h.supportBodyMm3 > 0) &&
      !uses.some(u => u.roles.includes('prime tower') && u.material === 'PETG')) return;
  return { spots, uses, unnamed, evidence: e };
}

export type SupportReview = NonNullable<ReturnType<typeof supportReview>>;

// Project a 12 mm square from the actual preview, with the two source lines always included.
// Clip in the plane first so faraway points from a long bridge cannot affect the SVG bounds.
type XY = [number, number];
export function detailPaths(data: GcodePreviewPayload, spot: Contact, modelSide: boolean) {
  const { at } = spot;
  const n = modelSide ? at.modelLayer : at.supportLayer;
  const [x, y] = at.xyMm;
  const { meta, segments: a } = data;
  const end = Math.min(a.length, 7 * meta.layerSegmentOffsets[n]);
  const start = 7 * meta.layerSegmentOffsets[n - 1];
  const project = (u: number, v: number) =>
    `${((u - v) * 16).toFixed(1)} ${((u + v) * 6).toFixed(1)}`;
  function line(x0: number, y0: number, x1: number, y1: number) {
    const u = x0 - x, v = y0 - y, du = x1 - x0, dv = y1 - y0;
    let lo = 0, hi = 1;
    function clip(p: number, d: number) {
      if (!d) return Math.abs(p) <= 6;
      const left = (-6 - p) / d, right = (6 - p) / d;
      lo = Math.max(lo, Math.min(left, right));
      hi = Math.min(hi, Math.max(left, right));
      return hi > lo;
    }
    if (!clip(u, du) || !clip(v, dv)) return '';
    return `M${project(u + du * lo, v + dv * lo)}L${project(u + du * hi, v + dv * hi)}`;
  }
  const [from, to]: XY[] = modelSide ? at.modelPathMm : at.supportPathMm;
  const focus = line(...from, ...to);
  let nearby = '', count = 0;
  // The preview can record a layer's height from before its Z move, so the layer is confirmed
  // by finding the crossing's own line in it. Without that line, nothing around it is drawn.
  const same = (i: number) =>
    [...from, ...to].every((value, k) => Math.abs(a[i + k] - value) < 0.001);
  let found = false;
  for (let i = start; i + 6 < end && !found; i += 7) found = a[i + 6] !== 1 && same(i);
  if (found) {
    for (let i = start; i + 6 < end && count < 2000; i += 7) {
      if (a[i + 6] === 1) continue;
      const part = line(a[i], a[i + 1], a[i + 2], a[i + 3]);
      if (part) { nearby += part; count++; }
    }
  }
  return { focus, nearby, sampled: count >= 2000 || meta.decimated };
}
