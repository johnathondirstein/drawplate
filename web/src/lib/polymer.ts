/**
 * The U1 polymer family a slicer or spool name says. Whole tokens are read, as in
 * try_parse_filament_kind in crates/drawplate-3mf/src/bambu_color.rs, so a vendor before the polymer
 * is ignored and PCTG is never read as PC. CPE counts as PETG here too.
 *
 * cockpit/u1-telemetry.mjs has the same function. web/test/audit-findings.test.mjs holds the two together.
 */
export type PolymerFamily =
  | 'PLA'
  | 'PETG'
  | 'PETG-CF'
  | 'TPU'
  | 'PEBA'
  | 'ABS'
  | 'ASA'
  | 'PA'
  | 'PC'
  | 'PVA';

/** Null for a name the U1 tables do not cover. Only PETG has a fiber grade with its own limits. */
export function polymerFamily(name: string | null | undefined): PolymerFamily | null {
  let fiber = false;
  const tokens: string[] = [];
  for (const token of String(name ?? '').toUpperCase().split(/[^A-Z0-9]+/)) {
    const grade = /^(.*?)(?:CF|GF)\d*$/.exec(token);
    if (grade) fiber = true;
    const base = grade ? grade[1] : token;
    if (base) tokens.push(base);
  }
  // A grade number may follow the polymer directly: TPU95A, PA6, PA12.
  const is = (t: string, ...names: string[]) => names.some((n) => t.startsWith(n) && /^(\d|$)/.test(t.slice(n.length)));
  const has = (...names: string[]) => tokens.some((t) => is(t, ...names));
  // Preset names also say "PA 0.02" (pressure advance), "PA settings" and "PC-look".
  // Only "0.0x" is pressure advance: "PA 0.4" is nylon for a 0.4 nozzle.
  const nylon = tokens.some((t, i) => {
    const next = tokens[i + 1] ?? '';
    if (t === 'PA')
      return (
        !(next === '0' && (tokens[i + 2] ?? '').startsWith('0')) &&
        !tokens.slice(0, i).some((before) => is(before, 'PLA', 'PETG', 'PCTG', 'ABS', 'ASA', 'TPU'))
      );
    return !(t === 'PA0' && next.startsWith('0')) && is(t, 'PA', 'PAHT', 'PPA', 'NYLON');
  });
  const base = tokens.findIndex((t) => is(t, 'PLA', 'PETG', 'PCTG'));
  const polycarbonate = tokens.slice(0, base < 0 ? tokens.length : base).some((t) => is(t, 'PC'));
  if (has('PEBA')) return 'PEBA';
  if (has('TPU', 'TPE')) return 'TPU';
  if (has('PVA', 'BVOH')) return 'PVA';
  if (nylon) return 'PA';
  if (polycarbonate) return 'PC';
  if (has('ASA')) return 'ASA';
  if (has('ABS')) return 'ABS';
  if (has('PETG', 'PCTG', 'CPE')) return fiber ? 'PETG-CF' : 'PETG';
  if (has('PLA')) return 'PLA';
  // Last, because "flex plate" is common. Alone it still means a flexible filament.
  return has('FLEX') ? 'TPU' : null;
}
