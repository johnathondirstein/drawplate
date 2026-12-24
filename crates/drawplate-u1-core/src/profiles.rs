#![forbid(unsafe_code)]

//! Authoritative per-head Snapmaker U1 nozzle and polymer limits shared with
//! `drawplate-contracts::FilamentKind`, plus optional G-code header auto-detection.

use crate::extra_tools::ExtraTools;
use crate::file_settings::FileSettings;
use crate::gcode_verify::{U1GcodeVerifyPolicy, U1HeadVerifySpec};
use drawplate_3mf::sliced::PlateInfo;
use drawplate_contracts::{FilamentKind, NozzleMaterial, PrinterProfile, ToolheadSlot};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialLimit {
    pub polymer: &'static str,
    pub density_g_cm3: f64,
    pub stock_04_flow_mm3_s: f64,
    pub hardened_06_flow_mm3_s: f64,
    pub max_bed_temp_c: f64,
}

fn limit_from_kind(kind: FilamentKind) -> MaterialLimit {
    MaterialLimit {
        polymer: kind.slicer_label(),
        density_g_cm3: kind.density_g_cm3(),
        stock_04_flow_mm3_s: kind.max_safe_flow_mm3_s(400),
        hardened_06_flow_mm3_s: kind.max_safe_flow_mm3_s(600),
        max_bed_temp_c: f64::from(kind.bed_softening_ceiling_c()),
    }
}

pub fn parse_polymer_kind(name: &str) -> Option<FilamentKind> {
    drawplate_3mf::bambu_color::try_parse_filament_kind(name)
}

/// The flow limit of a material a person named, by the same rules as [`build_custom_policy`]: a
/// preset or grade name has its own limit, and a plain material name takes the file's preset only
/// where Snapmaker publishes one preset for that material. `None` for a material nobody knows.
pub fn typed_flow_limit(typed: &str, nozzle_um: u32, file_preset: Option<&str>) -> Option<f64> {
    let kind = parse_polymer_kind(typed)?;
    let own = kind
        .named_preset_flow_limit(typed, nozzle_um.into())
        .or_else(|| {
            let preset = file_preset.filter(|preset| {
                typed.trim().eq_ignore_ascii_case(kind.slicer_label())
                    && kind.is_sole_stock_preset(preset)
            })?;
            kind.named_preset_flow_limit(preset, nozzle_um.into())
        });
    Some(own.unwrap_or_else(|| kind.max_safe_flow_mm3_s(nozzle_um.into())))
}

/// True when a typed material names a grade or preset ("TPU 90A", "PLA Silk") that the file's
/// preset does not. A plain material name says nothing about the grade.
pub(crate) fn names_another_grade(typed: &str, file_preset: &str) -> bool {
    let plain = parse_polymer_kind(typed)
        .is_some_and(|kind| typed.trim().eq_ignore_ascii_case(kind.slicer_label()));
    let base = |name: &str| {
        let id = name.to_ascii_uppercase().replace([' ', '-', '_'], "");
        let id = id.split(['@', '(']).next().unwrap_or_default();
        id.strip_prefix("SNAPMAKER")
            .or_else(|| id.strip_prefix("GENERIC"))
            .unwrap_or(id)
            .to_owned()
    };
    !plain && base(typed) != base(file_preset)
}

/// PCTG takes a hotter bed than PETG, which it is otherwise read as.
pub(crate) fn is_pctg(name: &str) -> bool {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word.eq_ignore_ascii_case("PCTG"))
}

pub fn resolve_material_limit(name: &str) -> MaterialLimit {
    let Some(kind) = parse_polymer_kind(name) else {
        return MaterialLimit {
            polymer: "Unknown",
            density_g_cm3: 0.0,
            stock_04_flow_mm3_s: 0.0,
            hardened_06_flow_mm3_s: 0.0,
            max_bed_temp_c: 100.0,
        };
    };
    MaterialLimit {
        // Snapmaker's own PCTG profile heats every plate to 100 C. It is read as PETG otherwise.
        max_bed_temp_c: if is_pctg(name) {
            100.0
        } else {
            f64::from(kind.bed_softening_ceiling_c())
        },
        stock_04_flow_mm3_s: kind.preset_flow_limit(name, 400),
        hardened_06_flow_mm3_s: kind.preset_flow_limit(name, 600),
        ..limit_from_kind(kind)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum U1ProfilePreset {
    /// Detect nozzle diameter and per-head polymers from slicer G-code headers, leaving absent materials unverified.
    Auto,
    /// Stock Snapmaker U1 shipping configuration: 4 × 0.4 mm nozzles (PLA).
    U1Stock04,
    /// Upgraded Snapmaker U1 hardened-steel configuration: 4 × 0.6 mm nozzles (PLA / PETG / PLA / TPU).
    U1Hardened06,
    /// Multi-material 0.6 mm hardened-steel setup: H1 PETG-CF, H2 PETG, H3 PLA, H4 TPU 95A.
    U1Mixed06,
    /// Multi-material 0.4 mm stock setup: H1 PLA, H2 PETG, H3 PLA, H4 TPU 95A.
    U1Mixed04,
}

impl U1ProfilePreset {
    pub fn from_name(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "u1-0.4-stock" | "0.4" | "stock-0.4" | "u1-stock-04" => Ok(Self::U1Stock04),
            "u1-0.6-hardened" | "0.6" | "hardened-0.6" | "u1-hardened-06" => Ok(Self::U1Hardened06),
            "u1-0.6-mixed" | "mixed-0.6" | "u1-mixed-06" => Ok(Self::U1Mixed06),
            "u1-0.4-mixed" | "mixed-0.4" | "u1-mixed-04" => Ok(Self::U1Mixed04),
            other => Err(format!(
                "Unknown profile '{other}'. Supported: auto, u1-0.4-stock, u1-0.6-hardened, u1-0.4-mixed, u1-0.6-mixed."
            )),
        }
    }
}

/// Build an explicit per-head verification policy for any 4-head nozzle + polymer array.
/// Note: `max_bed_temp_c` is enforced per actually-used head inside `verify_u1_gcode` so an
/// unused PLA/TPU bay does not falsely reject a single-head PETG/ABS/ASA print.
pub fn build_custom_policy(
    nozzle_mm: f64,
    polymers: [&str; 4],
    require_non_empty_deposition: bool,
) -> Result<U1GcodeVerifyPolicy, String> {
    let diameter_um = if (nozzle_mm - 0.4).abs() < 0.01 {
        400
    } else if (nozzle_mm - 0.6).abs() < 0.01 {
        600
    } else {
        return Err(format!(
            "Unsupported nozzle diameter {nozzle_mm:.2} mm. Qualified Snapmaker U1 nozzles are 0.40 mm and 0.60 mm."
        ));
    };
    let is_06 = diameter_um == 600;
    let mut head_polymers: [String; 4] = Default::default();
    let mut heads = [U1HeadVerifySpec::default_04(); 4];
    let mut family_only = [false; 4];
    for i in 0..4 {
        if parse_polymer_kind(polymers[i]).is_none() {
            return Err(format!(
                "Unknown polymer '{}' for Head {}. Supported: PLA, PETG, PETG-CF, TPU, PEBA, ABS, ASA, PA, PC, PVA.",
                polymers[i],
                i + 1
            ));
        }
        let lim = resolve_material_limit(polymers[i]);
        head_polymers[i] = lim.polymer.to_owned();
        family_only[i] = polymers[i].trim().eq_ignore_ascii_case(lim.polymer);
        heads[i] = U1HeadVerifySpec {
            diameter_um: Some(diameter_um),
            raw_diameter_mm: Some(f64::from(diameter_um) / 1000.0),
            raw_diameter_min_mm: None,
            raw_diameter_max_mm: None,
            qualified_flow_mm3_s: if is_06 {
                lim.hardened_06_flow_mm3_s
            } else {
                lim.stock_04_flow_mm3_s
            },
            density_g_cm3: lim.density_g_cm3,
            max_bed_temp_c: lim.max_bed_temp_c,
        };
    }
    Ok(U1GcodeVerifyPolicy {
        heads,
        head_polymers,
        family_only,
        policy_source: "custom".into(),
        nozzle_source: "override",
        require_non_empty_deposition,
        detected_from_headers: false,
        ..U1GcodeVerifyPolicy::default()
    })
}

pub fn preset_policy(preset: U1ProfilePreset) -> U1GcodeVerifyPolicy {
    let mut policy = match preset {
        U1ProfilePreset::Auto => {
            let mut auto = auto_policy_from_gcode("");
            auto.policy_source = "auto-default".into();
            return auto;
        }
        U1ProfilePreset::U1Stock04 => {
            build_custom_policy(0.4, ["PLA", "PLA", "PLA", "PLA"], true).expect("valid preset")
        }
        U1ProfilePreset::U1Hardened06 => {
            build_custom_policy(0.6, ["PLA", "PETG", "PLA", "TPU"], true).expect("valid preset")
        }
        U1ProfilePreset::U1Mixed06 => {
            build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).expect("valid preset")
        }
        U1ProfilePreset::U1Mixed04 => {
            build_custom_policy(0.4, ["PLA", "PETG", "PLA", "TPU"], true).expect("valid preset")
        }
    };
    policy.policy_source = "preset".into();
    policy
}

fn headers(gcode: &str) -> impl Iterator<Item = (String, &str)> {
    let text = gcode.trim_start_matches('\u{feff}');
    text.match_indices(';').filter_map(move |(i, _)| {
        // Candidate comments only. Reject inline comments or subsequent
        // semicolons. Preserve the exact Unicode whitespace rules of trim_start.
        if !text[..i]
            .chars()
            .rev()
            .take_while(|&c| c != '\n')
            .all(char::is_whitespace)
        {
            return None;
        }
        let tail = &text[i + 1..];
        let body = tail.split_once('\n').map_or(tail, |(line, _)| line);
        let (key, value) = body.split_once(['=', ':'])?;
        Some((key.trim().to_ascii_lowercase(), value.trim()))
    })
}

pub(crate) fn fields(value: &str) -> impl Iterator<Item = &str> {
    all_fields(value).take(4)
}

/// One value per filament the slicer knows, which can be more than the U1 has heads.
pub fn all_fields(value: &str) -> impl Iterator<Item = &str> {
    raw_fields(value).map(|s| s.trim().trim_matches('"').trim())
}

/// [`all_fields`] with each value still as the file writes it, quotes included.
pub(crate) fn raw_fields(value: &str) -> impl Iterator<Item = &str> {
    // Filament preset names may themselves contain a comma or semicolon.
    // Orca quotes those names. Only separators outside quotes advance a tool.
    let mut quoted = false;
    let mut escape = false;
    value.split(move |ch: char| {
        if escape {
            escape = false;
        } else if quoted && ch == '\\' {
            escape = true;
        } else if ch == '"' {
            quoted = !quoted;
        }
        !quoted && matches!(ch, ',' | ';')
    })
}

/// A number from one per-filament list for the filament in `slot`.
/// A command-line slice can write one value for every filament (Snapmaker/OrcaSlicer#1068).
/// It is only known to be right for the first one.
pub(crate) fn listed_for(list: &[&str], extra: &ExtraTools, slot: usize) -> Option<f64> {
    let only_for_the_first = list.len() == 1 && extra.tool_in(slot) > 0;
    list.get(slot)
        .filter(|_| !only_for_the_first)?
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
}

/// The flow limits the G-code does not give for its own filaments but its archive does.
/// Where both give one and they differ, the archive describes another slice, so none of it counts.
fn archive_flow_limits(
    gcode: &str,
    archive: Option<&PlateInfo>,
    head_of: &[usize; 4],
) -> Vec<Option<f64>> {
    let Some(archive) = archive.filter(|a| a.flow_limits_mm3_s.iter().any(Option::is_some)) else {
        return Vec::new();
    };
    let extra = ExtraTools::read(gcode, head_of);
    let lists: Vec<_> = headers(gcode)
        .filter(|(key, _)| key == "filament_max_volumetric_speed")
        .map(|(_, value)| extra.list(value))
        .collect();
    let mut gaps = Vec::new();
    for slot in 0..4 {
        let own = archive
            .flow_limits_mm3_s
            .get(extra.tool_in(slot))
            .copied()
            .flatten();
        let mut in_gcode = lists
            .iter()
            .filter_map(|list| listed_for(list, &extra, slot))
            .filter(|v| *v > 0.0)
            .peekable();
        if in_gcode.peek().is_none() {
            gaps.push(own);
        } else if own.is_some_and(|own| in_gcode.any(|v| (v - own).abs() > 1e-6)) {
            return Vec::new();
        } else {
            gaps.push(None);
        }
    }
    if gaps.iter().all(Option::is_none) {
        Vec::new()
    } else {
        gaps
    }
}

/// G-code from an archive with every flow limit its archive knows written into it, so that a copy
/// saved as a loose file is checked the same way. Unchanged when the G-code leaves nothing out.
pub fn gcode_with_archive_limits(gcode: &str, archive: &PlateInfo) -> String {
    const KEY: &str = "filament_max_volumetric_speed";
    if archive_flow_limits(gcode, Some(archive), &[0, 1, 2, 3]).is_empty() {
        return gcode.to_owned();
    }
    // The archive agrees with every limit the G-code gives, so its list can stand for both.
    let all: Vec<String> = archive
        .flow_limits_mm3_s
        .iter()
        .map(|v| v.map_or("nil".into(), |v| v.to_string()))
        .collect();
    let full = format!("; {KEY} = {}", all.join(","));
    let is_limit = |line: &str| headers(line).next().is_some_and(|(key, _)| key == KEY);
    if !gcode.lines().any(is_limit) {
        return format!("{}\n{full}\n", gcode.trim_end_matches('\n'));
    }
    gcode
        .split_inclusive('\n')
        .map(|line| {
            if is_limit(line) {
                format!("{full}\n")
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// [`gcode_with_archive_limits`] with the materials and nozzles as well, where the G-code names
/// none. This is all that a check reads from the archive, so the text alone gets the same answer.
/// Lines are only replaced or added at the end, so the line numbers before them stay right.
pub fn gcode_with_archive_settings(gcode: &str, archive: &PlateInfo) -> String {
    let states = |keys: &[&str]| {
        headers(gcode).any(|(key, value)| {
            keys.contains(&key.as_str()) && fields(value).any(|v| !v.is_empty())
        })
    };
    let mut lines = Vec::new();
    if archive.polymers.iter().any(|p| !p.trim().is_empty())
        && !states(&["filament_type", "filament_settings_id"])
    {
        let names: Vec<String> = archive
            .polymers
            .iter()
            .map(|p| format!("\"{}\"", p.replace(['"', '\\', '\r', '\n'], "")))
            .collect();
        lines.push(format!("; filament_type = {}", names.join(";")));
    }
    if !archive.nozzles_mm.is_empty() && !states(&["nozzle_diameter"]) {
        let sizes: Vec<String> = archive.nozzles_mm.iter().map(f64::to_string).collect();
        lines.push(format!("; nozzle_diameter = {}", sizes.join(",")));
    }
    let mut text = gcode_with_archive_limits(gcode, archive);
    for line in lines {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        text.push('\n');
    }
    text
}

/// Orca writes the global support switch after the moves. Read it during
/// the existing full settings pass so geometry never depends on its location.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct SupportSetting {
    pub enabled: Option<bool>,
    pub conflict: bool,
    /// Performance hint only. A true value selects the original complete grid.
    pub prefer_grid: bool,
}

impl SupportSetting {
    fn record(&mut self, value: &str) {
        let value = value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(value);
        let parsed = match value.to_ascii_lowercase().as_str() {
            "0" | "false" => false,
            "1" | "true" => true,
            _ => {
                self.conflict = true;
                return;
            }
        };
        if self.enabled.is_some_and(|old| old != parsed) {
            self.conflict = true;
        }
        self.enabled = Some(parsed);
    }
}

/// Also runs for explicit profiles and direct replay callers.
/// Official named Snapmaker `@U1` presets (from `filament_settings_id`, e.g.
/// `Snapmaker PLA Matte`, `Snapmaker PETG HF`, `Snapmaker TPU 95A HF`, `Snapmaker TPU 90A`)
/// apply their verified Snapmaker Orca 2.4.3 volumetric ceiling without being clobbered
/// by a later generic `filament_type` line; explicit `filament_max_volumetric_speed`
/// headers always tighten (never raise) the resulting cap regardless of header order.
/// When a file declares multiple distinct head polymers (`filament_type` list)
/// and `filament_max_volumetric_speed` has only a single scalar entry, it applies
/// only to slot 0 rather than capping unrelated higher-flow heads.
///
/// Only a policy detected from the headers may take a higher cap from them. When the user
/// picked the materials, their caps are ceilings: a comment can lower a cap, never raise it.
/// To print high-flow TPU at its own cap, pick `TPU 95A HF` for that head.
///
/// A material typed by its plain name takes the file's preset limit only where Snapmaker publishes
/// one preset for that material, because the typed name can then mean nothing else.
///
/// A named preset is a stock loadout, not a look at the spools. Where the file names another
/// material, the stricter limits of the two apply.
pub(crate) fn apply_flow_headers(
    file: &FileSettings,
    policy: &mut U1GcodeVerifyPolicy,
) -> SupportSetting {
    let gcode = file.text();
    let mut support = SupportSetting::default();
    let mut ceilings = policy.heads.map(|h| h.qualified_flow_mm3_s);
    let extra = ExtraTools::read(gcode, &policy.logical_to_physical_map);
    let is_preset = policy.policy_source == "preset";
    // `[filament_type, name of the filament preset]` of each head, where it names a material.
    let mut in_file: [[Option<(FilamentKind, MaterialLimit)>; 2]; 4] = Default::default();
    let mut explicit_caps: [Option<f64>; 4] = [None; 4];
    let mut named_preset_heads: [bool; 4] = [false; 4];
    // Stop only the existence check early. Caps below still include every
    // duplicate, including values in the footer after the last move.
    let multi_polymer_header = headers(gcode)
        .any(|(key, value)| key == "filament_type" && fields(value).nth(1).is_some());
    for (key, value) in headers(gcode) {
        if key == "print_sequence" && value.eq_ignore_ascii_case("by object") {
            support.prefer_grid = true;
        }
        if key == "enable_support" {
            support.record(value);
            continue;
        }
        if !matches!(
            key.as_str(),
            "filament_max_volumetric_speed" | "filament_settings_id" | "filament_type"
        ) {
            continue;
        }
        let values = extra.list(value);
        for (i, &physical) in policy.logical_to_physical_map.iter().enumerate() {
            let Some(head) = policy.heads.get_mut(physical) else {
                continue;
            };
            let idx = if values.len() == 1 {
                if key == "filament_max_volumetric_speed"
                    && multi_polymer_header
                    && extra.tool_in(i) > 0
                {
                    continue;
                }
                0
            } else {
                i
            };
            let Some(&name) = values.get(idx) else {
                continue;
            };
            if key == "filament_max_volumetric_speed" {
                if let Some(cap) = name
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                {
                    explicit_caps[physical] = Some(match explicit_caps[physical] {
                        Some(prev) => prev.min(cap),
                        None => cap,
                    });
                }
                continue;
            }
            if let Some(kind) = parse_polymer_kind(name) {
                in_file[physical][usize::from(key == "filament_settings_id")] =
                    Some((kind, resolve_material_limit(name)));
            }
            if let (Some(name_kind), Some(head_kind)) = (
                parse_polymer_kind(name),
                parse_polymer_kind(&policy.head_polymers[physical]),
            ) && name_kind == head_kind
            {
                let nozzle_um: i64 = head.diameter_um.unwrap_or(400).into();
                if let Some(cap) = head_kind.named_preset_flow_limit(name, nozzle_um) {
                    if key == "filament_settings_id" {
                        if policy.policy_source == "custom"
                            && policy.family_only[physical]
                            && head_kind.is_sole_stock_preset(name)
                        {
                            ceilings[physical] = ceilings[physical].max(cap);
                        }
                        named_preset_heads[physical] = true;
                        head.qualified_flow_mm3_s = cap;
                    } else if !named_preset_heads[physical] {
                        let old = head.qualified_flow_mm3_s;
                        head.qualified_flow_mm3_s = if old == 0.0 {
                            cap
                        } else if head_kind == FilamentKind::TPU
                            && FilamentKind::is_high_flow_tpu_preset(name)
                        {
                            old.max(cap)
                        } else {
                            old.min(cap)
                        };
                    }
                }
            }
        }
    }
    for (&physical, &limit) in policy
        .logical_to_physical_map
        .iter()
        .zip(&policy.archive_flow_limits_mm3_s)
    {
        if let (Some(cap), Some(slot)) = (limit, explicit_caps.get_mut(physical)) {
            *slot = Some(slot.map_or(cap, |prev| prev.min(cap)));
        }
    }
    for (physical, explicit) in explicit_caps.into_iter().enumerate() {
        if let (Some(cap), Some(head)) = (explicit, policy.heads.get_mut(physical)) {
            let old = head.qualified_flow_mm3_s;
            head.qualified_flow_mm3_s = if old == 0.0 { cap } else { old.min(cap) };
        }
    }
    // A name such as "Support for PLA" says what it supports, so the plain type goes first.
    for ((head, chosen), [by_type, by_name]) in policy
        .heads
        .iter_mut()
        .zip(&policy.head_polymers)
        .zip(in_file)
    {
        if let Some((kind, file)) = by_type.or(by_name)
            && is_preset
            && Some(kind) != parse_polymer_kind(chosen)
        {
            let wide = head.diameter_um.is_some_and(|um| um >= 550);
            let flow = if wide {
                file.hardened_06_flow_mm3_s
            } else {
                file.stock_04_flow_mm3_s
            };
            head.qualified_flow_mm3_s = head.qualified_flow_mm3_s.min(flow);
            head.max_bed_temp_c = head.max_bed_temp_c.min(file.max_bed_temp_c);
        }
    }
    if policy.policy_source != "headers" {
        for (head, ceiling) in policy.heads.iter_mut().zip(ceilings) {
            if ceiling > 0.0 {
                head.qualified_flow_mm3_s = head.qualified_flow_mm3_s.min(ceiling);
            }
        }
    }
    if support.conflict {
        support.enabled = None;
    }
    // A file dominated by overhang walls with supports off is likely to rasterize
    // most paths already. Avoid repeating that rasterization on a late descent.
    // Missing, unusual or misleading role comments can only affect which path runs.
    support.prefer_grid |=
        support.enabled == Some(false) && file.overhang_bytes > file.file_bytes / 2;
    support
}

/// The one place where a file's own flow limits reach a policy: the G-code first, then its archive.
fn apply_file_limits(
    file: &FileSettings,
    archive: Option<&PlateInfo>,
    policy: &mut U1GcodeVerifyPolicy,
) {
    policy.archive_flow_limits_mm3_s =
        archive_flow_limits(file.text(), archive, &policy.logical_to_physical_map);
    apply_flow_headers(file, policy);
}

pub fn auto_policy_from_gcode(gcode: &str) -> U1GcodeVerifyPolicy {
    detect(&FileSettings::read(gcode), None, None)
}

/// Reads each value from the first place that states it: the caller, the G-code headers, then the
/// archive around the G-code. A value nobody states stays missing and is never filled in.
pub(crate) fn detect(
    file: &FileSettings,
    nozzle: Option<f64>,
    archive: Option<&PlateInfo>,
) -> U1GcodeVerifyPolicy {
    let gcode = file.text();
    let mut policy = U1GcodeVerifyPolicy {
        require_non_empty_deposition: true,
        ..Default::default()
    };
    let extra = ExtraTools::read(gcode, &policy.logical_to_physical_map);
    let mut types = Vec::new();
    let mut ids = Vec::new();
    let mut densities = Vec::new();
    let mut diameters = Vec::new();
    for (key, value) in headers(gcode) {
        let dest = match key.as_str() {
            "filament_type" => &mut types,
            "filament_settings_id" => &mut ids,
            "filament_density" => &mut densities,
            "nozzle_diameter" => &mut diameters,
            _ => continue,
        };
        if dest.is_empty() {
            dest.extend(extra.list(value));
            // An all-blank list supplies nothing. A gap in a partial list
            // must keep its position so later heads never shift down.
            if dest.iter().all(|item| item.is_empty()) {
                dest.clear();
                continue;
            }
        }
        policy.detected_from_headers = true;
    }
    let mut materials_from_archive = false;
    let mut archive_nozzles: &[f64] = &[];
    if let Some(archive) = archive {
        archive_nozzles = &archive.nozzles_mm;
        if types.is_empty() && ids.is_empty() {
            types.extend(archive.polymers.iter().take(4).map(String::as_str));
            materials_from_archive = !types.is_empty();
        }
    }
    policy.nozzle_source = if nozzle.is_some() {
        "override"
    } else if !diameters.is_empty() {
        "headers"
    } else if !archive_nozzles.is_empty() {
        "archive"
    } else {
        "missing"
    };
    for (i, head) in policy.heads.iter_mut().enumerate() {
        let number = |values: &[&str]| {
            values
                .get(if values.len() == 1 { 0 } else { i })
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
        };
        let d = match policy.nozzle_source {
            "override" => nozzle,
            "headers" => number(&diameters),
            _ => archive_nozzles
                .get(if archive_nozzles.len() == 1 { 0 } else { i })
                .copied(),
        };
        let um = d.map(|d| (d * 1000.0).round() as u32);
        head.diameter_um = um;
        head.raw_diameter_mm = d;
        let raw = types
            .get(i)
            .filter(|v| !v.is_empty())
            .or_else(|| ids.get(i))
            .copied()
            .unwrap_or("");
        let lim = resolve_material_limit(raw);
        policy.head_polymers[i] = match parse_polymer_kind(raw) {
            Some(kind) => kind.slicer_label().into(),
            None if raw.is_empty() => "Missing".into(),
            None => raw.to_owned(),
        };
        // With no nozzle size the check is INCOMPLETE. The 0.4 mm limits only fill in the numbers.
        head.qualified_flow_mm3_s = if um.is_some_and(|um| um >= 550) {
            lim.hardened_06_flow_mm3_s
        } else {
            lim.stock_04_flow_mm3_s
        };
        head.max_bed_temp_c = lim.max_bed_temp_c;
        head.density_g_cm3 = number(&densities)
            .filter(|v| (0.5..=3.0).contains(v))
            .unwrap_or(lim.density_g_cm3);
    }
    policy.policy_source = if materials_from_archive {
        "archive"
    } else if policy.detected_from_headers {
        "headers"
    } else {
        "auto-missing"
    }
    .into();
    apply_file_limits(file, archive, &mut policy);
    policy
}

/// Resolve verification policy uniformly for CLI, WASM, and HTTP API callers.
/// - Explicit `nozzle_mm` or `polymers` builds a strict custom policy (no silent fallbacks).
/// - `preset = Some("auto")` or all-`None` scans the G-code comments with `auto_policy_from_gcode`.
/// - Otherwise resolves the named preset strictly.
pub fn resolve_policy_for_gcode(
    gcode: &str,
    preset: Option<&str>,
    nozzle_mm: Option<f64>,
    polymers: Option<[&str; 4]>,
) -> Result<U1GcodeVerifyPolicy, String> {
    resolve_policy_for_plate(gcode, preset, nozzle_mm, polymers, None)
}

/// [`resolve_policy_for_gcode`] for G-code taken from a sliced archive, whose own settings fill in
/// what the G-code headers leave out. The CLI and WASM both resolve through here.
pub fn resolve_policy_for_plate(
    gcode: &str,
    preset: Option<&str>,
    nozzle_mm: Option<f64>,
    polymers: Option<[&str; 4]>,
    archive: Option<&PlateInfo>,
) -> Result<U1GcodeVerifyPolicy, String> {
    let file = FileSettings::read(gcode);
    resolve_from_settings(&file, preset, nozzle_mm, polymers, archive)
}

pub(crate) fn resolve_from_settings(
    file: &FileSettings,
    preset: Option<&str>,
    nozzle_mm: Option<f64>,
    polymers: Option<[&str; 4]>,
    archive: Option<&PlateInfo>,
) -> Result<U1GcodeVerifyPolicy, String> {
    if nozzle_mm.is_some() && preset.is_some_and(|s| !s.trim().is_empty()) {
        return Err("Choose either a preset or a custom nozzle diameter.".into());
    }
    if nozzle_mm.is_some() || polymers.is_some() {
        let nz = nozzle_mm.ok_or_else(|| {
            "Specify nozzle diameter (0.4 or 0.6 mm) when setting custom polymers.".to_owned()
        })?;
        let Some(polys) = polymers else {
            let profile = build_u1_printer_profile(nz, None)?;
            return Ok(detect(
                file,
                Some(profile.nozzle_um as f64 / 1000.0),
                archive,
            ));
        };
        let mut policy = build_custom_policy(nz, polys, true)?;
        apply_file_limits(file, archive, &mut policy);
        return Ok(policy);
    }
    match preset.map(str::trim) {
        None | Some("") | Some("auto") | Some("AUTO") => Ok(detect(file, None, archive)),
        Some(name) => {
            let p = U1ProfilePreset::from_name(name)?;
            if p == U1ProfilePreset::Auto {
                Ok(detect(file, None, archive))
            } else {
                let mut policy = preset_policy(p);
                apply_file_limits(file, archive, &mut policy);
                Ok(policy)
            }
        }
    }
}

/// Build a validated Snapmaker U1 `PrinterProfile` for `.3mf` conversion with strict
/// `0.4` / `0.6` mm nozzle validation and optional per-head polymer loadout.
pub fn build_u1_printer_profile(
    nozzle_mm: f64,
    polymers: Option<[&str; 4]>,
) -> Result<PrinterProfile, String> {
    let nozzle_um = if (nozzle_mm - 0.4).abs() < 0.01 {
        400
    } else if (nozzle_mm - 0.6).abs() < 0.01 {
        600
    } else {
        return Err(format!(
            "Unsupported nozzle diameter {nozzle_mm:.2} mm. Qualified Snapmaker U1 nozzles are 0.40 mm and 0.60 mm."
        ));
    };

    let mut profile = PrinterProfile::snapmaker_u1();
    profile.nozzle_um = nozzle_um;

    if let Some(poly_names) = polymers {
        let mut kinds = [FilamentKind::PLA; 4];
        for i in 0..4 {
            kinds[i] = parse_polymer_kind(poly_names[i]).ok_or_else(|| {
                format!(
                    "Unknown polymer '{}' for Head {}. Supported: PLA, PETG, PETG-CF, TPU, PEBA, ABS, ASA, PA, PC, PVA.",
                    poly_names[i],
                    i + 1
                )
            })?;
        }
        profile.filament = kinds[0];
        let defaults = PrinterProfile::default_u1_toolheads(kinds[0], nozzle_um, 0, 0);
        let default_colors = ["#1C1C1A", "#5B5A54", "#BA3A14", "#2F6B57"];
        let slots: [ToolheadSlot; 4] = std::array::from_fn(|i| {
            let mat = kinds[i];
            let nozzle_material = if nozzle_um >= 600 || mat.is_abrasive() {
                NozzleMaterial::HardenedSteel
            } else {
                NozzleMaterial::StainlessSteel
            };
            ToolheadSlot {
                index: i as u8,
                loaded: true,
                filament: mat,
                filament_settings_id: mat
                    .named_preset_flow_limit(poly_names[i], nozzle_um)
                    .map(|_| poly_names[i].trim().to_owned()),
                color_hex: defaults[i]
                    .color_hex
                    .clone()
                    .chars()
                    .next()
                    .map(|_| default_colors[i].to_owned())
                    .unwrap_or_else(|| default_colors[i].to_owned()),
                nozzle_diameter_um: nozzle_um,
                nozzle_material,
                max_volumetric_flow_mm3_s: mat.preset_flow_limit(poly_names[i], nozzle_um),
                xy_shrinkage_ppm: 0,
                hole_offset_um: 0,
                inter_tool_offset_um: [0, 0, 0],
                remaining_grams: Some(750),
            }
        });
        profile.toolheads = Some(slots);
    }

    Ok(profile)
}

#[test]
fn firmware_caps_follow_named_profiles_through_slicer_headers() {
    for (name, cap) in [
        ("PLA Aero", 6.0),
        ("Snapmaker PLA Aero", 6.0),
        ("PA-CF", 8.0),
        ("Snapmaker PA6-CF", 8.0),
        ("Generic PA-GF", 8.0),
        ("Snapmaker PLA Starlight", 22.0),
        ("Generic TPU 95A HF", 10.5),
        ("Generic TPU", 3.2),
        ("Snapmaker TPU 95A HF", 12.0),
        ("Snapmaker PLA Matte", 20.0),
        ("Snapmaker PETG HF", 20.0),
    ] {
        let profile = build_u1_printer_profile(0.6, Some([name; 4])).unwrap();
        let head = &profile.effective_toolheads()[0];
        assert_eq!(head.filament_settings_id.as_deref(), Some(name));
        assert_eq!(head.max_volumetric_flow_mm3_s, cap, "{name}");
        let code = format!(
            "; nozzle_diameter = 0.6\n; filament_type = {}\n; filament_settings_id = {name} @Snapmaker U1\n",
            head.filament.slicer_label()
        );
        let policy = auto_policy_from_gcode(&code);
        assert_eq!(policy.heads[0].qualified_flow_mm3_s, cap, "{name}");
    }
    // PLA Starlight at Snapmaker's own 22 mm3/s passes. Well above it still fails.
    for (flow, passes) in [(22.0, true), (26.0, false)] {
        let feed = flow * 60.0 * 40.0 / (2.405_281_875 * 1.6);
        let code = format!(
            "; nozzle_diameter = 0.6\n; filament_type = PLA\n; filament_settings_id = \"Snapmaker PLA Starlight @U1 0.6 nozzle\"\nG28\nG90\nM83\nT0\nM109 S220\nG1 X60 Y60 Z0.2 F9000\nG1 X100 E1.6 F{feed:.3}\n"
        );
        let report = crate::verify_u1_gcode(&code, &auto_policy_from_gcode(&code));
        assert_eq!(
            !report
                .violation_counts_by_code
                .contains_key("VOLUMETRIC_OVERFLOW"),
            passes,
            "{flow}: {:?}",
            report.violations
        );
    }
}

#[test]
fn fast_header_scan_keeps_indented_headers_and_late_tightening_caps() {
    let gcode = "\u{feff}; nozzle_diameter = 0.6,0.6\r\nG1 X12.5\n\u{2009}; FiLaMeNt_TyPe = PLA;PETG\n\
        ; filament_max_volumetric_speed = 2.5\nG1 X2 Y3\n\u{b}; filament_max_volumetric_speed = 2.1;3.1";
    let policy = auto_policy_from_gcode(gcode);
    assert_eq!(policy.head_polymers[1], "PETG");
    assert_eq!(policy.heads[0].qualified_flow_mm3_s, 2.1);
    assert_eq!(policy.heads[1].qualified_flow_mm3_s, 3.1);
}
