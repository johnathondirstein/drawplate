//! What the file says about itself. Orca writes these settings after the moves, so they are read
//! before the replay starts.

use super::super::{U1GcodeVerifyPolicy, parse_filament_used_header};
use crate::extra_tools::ExtraTools;
use crate::profiles::{is_pctg, listed_for, parse_polymer_kind};
use drawplate_contracts::FilamentKind;

#[derive(Debug, Clone, Copy)]
pub(in super::super) struct Declared {
    /// `; filament used [g]` is above zero, per tool as the slicer numbers them.
    pub(in super::super) used: [bool; 4],
    /// `; filament used [mm]`, all filaments together. `None` when the file does not say.
    pub(in super::super) used_mm: Option<f64>,
    /// `filament used [mm]` gives no number (`nil`) for this tool. `used_mm` then only holds if the
    /// tool never prints.
    pub(in super::super) used_mm_missing: [bool; 4],
    /// The same list per tool, when the file has one list and no filament above T3.
    pub(in super::super) used_mm_by_tool: [Option<f64>; 4],
    /// `layer_height` and `initial_layer_print_height`. Where the file says two things, the smaller.
    pub(in super::super) layer_height_mm: Option<f64>,
    pub(in super::super) first_layer_height_mm: Option<f64>,
    /// The flow limit to apply, per physical head.
    pub(in super::super) flow_caps: [f64; 4],
    /// The prime tower is on and the timelapse mode is not the one that needs a tower itself.
    pub(in super::super) tower_means_two_filaments: bool,
    /// Drawplate's usual limit for a head whose own limit the file does not give. `flow_caps` then
    /// holds the highest limit Snapmaker publishes for the material.
    pub(in super::super) usual_cap: [Option<f64>; 4],
    /// The file's own limit, where it is higher than the one for the material the user chose.
    outranked: [Option<f64>; 4],
    /// `retract_restart_extra`, per tool: filament the slicer adds on purpose when it undoes a
    /// retraction. A filament's own `filament_retract_restart_extra` replaces the printer's value.
    /// 0 when the file does not say.
    pub(in super::super) restart_extra_mm: [f64; 4],
    /// Flow multipliers (`M221`) written in the file's own custom G-code settings, per tool. One in
    /// `filament_start_gcode` counts for that filament alone. 0 marks an empty place. The slicer's
    /// filament total leaves them out.
    flow_factors: [[f64; 8]; 4],
    /// The widest gap the slicer leaves on purpose between a raft or support and the part.
    pub(in super::super) support_gap_mm: f64,
    /// `detect_overhang_wall` is on, so the slicer labels the walls that cross open air.
    pub(in super::super) labels_overhangs: bool,
    /// `enable_pressure_advance` is 0, per tool.
    pub(in super::super) pa_off: [bool; 4],
    pub(in super::super) pctg: [bool; 4],
    pub(in super::super) extra: ExtraTools,
}

/// Highest limit in Snapmaker's own standard-flow U1 profiles (Orca 2.4.3). `None` where a
/// declared value must never raise the limit: soft filaments buckle, and PVA burns.
fn published_ceiling(kind: FilamentKind, nozzle_um: u32) -> Option<f64> {
    let wide = nozzle_um >= 550;
    match kind {
        FilamentKind::PLA => Some(22.0),
        FilamentKind::PETG => Some(20.0),
        FilamentKind::ABS | FilamentKind::ASA => Some(if wide { 18.0 } else { 15.0 }),
        FilamentKind::PC => Some(16.0),
        FilamentKind::PA => Some(12.0),
        FilamentKind::PETGCF | FilamentKind::TPU | FilamentKind::PEBA | FilamentKind::PVA => None,
    }
}

/// Filled and foaming grades flow worse than the plain polymer they are named after.
fn is_plain_grade(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    !name.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        w.ends_with("CF")
            || w.ends_with("GF")
            || matches!(w, "LW" | "WOOD" | "FOAM" | "FOAMING")
            || w.contains("AERO")
    })
}

/// The flow multipliers a custom G-code setting sets, near enough to 1 to be tuning. The value is
/// quoted, and its line breaks are written as `\\n`.
fn flow_factors_in(setting: &str) -> impl Iterator<Item = f64> {
    const TUNING: std::ops::RangeInclusive<f64> = 0.8..=1.2;
    setting
        .split("\\n")
        .flat_map(|line| line.split('"'))
        .filter_map(|command| {
            let command = command.trim_start().to_ascii_uppercase();
            let percent = command
                .strip_prefix("M221")?
                .trim_start()
                .strip_prefix('S')?;
            let end = percent
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(percent.len());
            percent[..end]
                .parse::<f64>()
                .ok()
                .map(|p| p / 100.0)
                .filter(|f| TUNING.contains(f))
        })
}

/// The sum of a `filament used [mm]` list, and the tools it gives no number for. `nil` and an empty
/// place mean no number. Any other unreadable text makes the whole list worthless.
fn total_mm(value: &str) -> (Option<f64>, [bool; 4]) {
    let mut missing = [false; 4];
    let mut total = None;
    for (tool, mm) in value.split(',').map(str::trim).enumerate() {
        if mm.is_empty() || mm.eq_ignore_ascii_case("nil") {
            let Some(slot) = missing.get_mut(tool) else {
                return (None, missing);
            };
            *slot = true;
        } else if let Some(mm) = mm.parse::<f64>().ok().filter(|mm| mm.is_finite()) {
            total = Some(total.unwrap_or(0.0) + mm);
        } else {
            return (None, missing);
        }
    }
    (total, missing)
}

/// The numbers of a `filament used [mm]` list, one per tool. Empty when it lists more than four.
fn mm_by_tool(value: &str) -> [Option<f64>; 4] {
    let mut by_tool = [None; 4];
    for (tool, mm) in value.split(',').enumerate() {
        let Some(slot) = by_tool.get_mut(tool) else {
            return [None; 4];
        };
        *slot = mm.trim().parse().ok().filter(|mm: &f64| mm.is_finite());
    }
    by_tool
}

fn add_flow_factors(known: &mut [f64; 8], setting: &str) {
    for factor in flow_factors_in(setting) {
        if !known.contains(&factor)
            && let Some(free) = known.iter_mut().find(|f| **f == 0.0)
        {
            *free = factor;
        }
    }
}

impl Declared {
    /// The file's own settings ask for this flow multiplier while `tool` prints.
    pub(in super::super) fn sets_flow_factor(&self, tool: usize, factor: f64) -> bool {
        factor != 1.0
            && self
                .flow_factors
                .get(tool)
                .is_some_and(|known| known.contains(&factor))
    }

    /// The layer height the settings give for this layer.
    pub(in super::super) fn height_of_layer(&self, layer: usize) -> Option<f64> {
        let (first, rest) = (self.first_layer_height_mm, self.layer_height_mm);
        if layer <= 1 {
            first.or(rest)
        } else {
            rest.or(first)
        }
    }

    pub(super) fn policy_only(policy: &U1GcodeVerifyPolicy) -> Self {
        Self {
            used: [false; 4],
            used_mm: None,
            used_mm_missing: [false; 4],
            used_mm_by_tool: [None; 4],
            layer_height_mm: None,
            first_layer_height_mm: None,
            flow_caps: policy.heads.map(|h| h.qualified_flow_mm3_s),
            tower_means_two_filaments: false,
            usual_cap: [None; 4],
            outranked: [None; 4],
            restart_extra_mm: [0.0; 4],
            flow_factors: [[0.0; 8]; 4],
            support_gap_mm: 0.0,
            labels_overhangs: false,
            pa_off: [false; 4],
            pctg: [false; 4],
            extra: ExtraTools::default(),
        }
    }

    /// Why the file's own limit does not count, to follow an overflow message. Empty when it does.
    pub(in super::super) fn outranked_note(
        &self,
        head: usize,
        policy: &U1GcodeVerifyPolicy,
    ) -> String {
        let Some(own) = self.outranked[head] else {
            return String::new();
        };
        let chosen = if policy.policy_source == "preset" {
            "profile"
        } else {
            "material"
        };
        format!(
            " This file allows {own:.2}, but the {chosen} you chose allows {:.2} for {}. Your choice is a ceiling the file cannot raise.",
            self.flow_caps[head], policy.head_polymers[head]
        )
    }

    pub(in super::super) fn read(gcode: &str, policy: &U1GcodeVerifyPolicy) -> Self {
        let mut found = Self::policy_only(policy);
        let extra = ExtraTools::read(gcode, &policy.logical_to_physical_map);
        found.extra = extra;
        let mut pa_switches: Vec<Vec<&str>> = Vec::new();
        let mut restart_extras: Vec<Vec<&str>> = Vec::new();
        let mut filament_extras: Vec<Vec<&str>> = Vec::new();
        let (mut types, mut presets): (Vec<&str>, Vec<&str>) = Default::default();
        let mut limits: Vec<Vec<&str>> = Vec::new();
        let (mut tower, mut timelapse, mut overhangs) = (None, None, None);
        let mut totals_mm: Vec<Option<f64>> = Vec::new();
        for line in gcode.lines() {
            let line = line.trim_start_matches('\u{feff}').trim();
            let Some((key, value)) = line
                .strip_prefix(';')
                .and_then(|s| s.split_once(['=', ':']))
            else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            // The firmware reads grams, and skips the prime of a head that uses none.
            if key.eq_ignore_ascii_case("filament used [g]") {
                if let Some(used) = parse_filament_used_header(line, &extra) {
                    for (head, used) in found.used.iter_mut().zip(used) {
                        *head |= used;
                    }
                }
            } else if key.eq_ignore_ascii_case("filament used [mm]") {
                let (total, missing) = total_mm(value);
                let by_tool = mm_by_tool(value);
                found.used_mm_by_tool = if totals_mm.is_empty() || found.used_mm_by_tool == by_tool {
                    by_tool
                } else {
                    [None; 4]
                };
                totals_mm.push(total);
                for (known, missing) in found.used_mm_missing.iter_mut().zip(missing) {
                    *known |= missing;
                }
            } else if key.eq_ignore_ascii_case("layer_height")
                || key.eq_ignore_ascii_case("initial_layer_print_height")
            {
                let slot = if key.eq_ignore_ascii_case("layer_height") {
                    &mut found.layer_height_mm
                } else {
                    &mut found.first_layer_height_mm
                };
                if let Ok(mm) = value.parse::<f64>()
                    && (0.01..=0.6).contains(&mm)
                {
                    *slot = Some(slot.map_or(mm, |known| known.min(mm)));
                }
            } else if key.eq_ignore_ascii_case("filament_max_volumetric_speed") {
                limits.push(extra.list(value));
            } else if key.eq_ignore_ascii_case("filament_type") {
                types = extra.list(value);
            } else if key.eq_ignore_ascii_case("filament_settings_id") {
                presets = extra.list(value);
            } else if key.eq_ignore_ascii_case("enable_pressure_advance") {
                pa_switches.push(extra.list(value));
            } else if key.eq_ignore_ascii_case("retract_restart_extra") {
                restart_extras.push(extra.list(value));
            } else if key.eq_ignore_ascii_case("filament_retract_restart_extra") {
                filament_extras.push(extra.list(value));
            } else if key.eq_ignore_ascii_case("raft_contact_distance")
                || key.eq_ignore_ascii_case("support_top_z_distance")
            {
                let gap = value
                    .parse()
                    .ok()
                    .filter(|mm: &f64| mm.is_finite())
                    .unwrap_or(0.0);
                found.support_gap_mm = found.support_gap_mm.max(gap);
            } else if key.to_ascii_lowercase().ends_with("_gcode") {
                let per_filament = if key.to_ascii_lowercase().starts_with("filament_") {
                    extra.list(value)
                } else {
                    Vec::new()
                };
                for (tool, known) in found.flow_factors.iter_mut().enumerate() {
                    // A single entry is all the file says, so it counts for every tool.
                    let setting = if per_filament.len() > 1 {
                        per_filament.get(tool).copied().unwrap_or_default()
                    } else {
                        value
                    };
                    add_flow_factors(known, setting);
                }
            } else if key.eq_ignore_ascii_case("enable_prime_tower") {
                tower = Some(tower.unwrap_or(true) && value == "1");
            } else if key.eq_ignore_ascii_case("detect_overhang_wall") {
                overhangs = Some(overhangs.unwrap_or(true) && value == "1");
            } else if key.eq_ignore_ascii_case("timelapse_type") {
                timelapse = Some(timelapse.unwrap_or(true) && value == "0");
            }
        }
        // Two different totals leave nothing to compare with.
        found.used_mm = totals_mm
            .first()
            .copied()
            .flatten()
            .filter(|_| totals_mm.windows(2).all(|w| w[0] == w[1]));
        let own = |list: &[&str], tool: usize| listed_for(list, &extra, tool);
        for tool in 0..4 {
            let mut switches = pa_switches.iter().map(|list| own(list, tool)).peekable();
            found.pa_off[tool] = switches.peek().is_some() && switches.all(|v| v == Some(0.0));
            // Where the file says two things, the smaller one is certain.
            let least = |lists: &[Vec<&str>]| {
                lists
                    .iter()
                    .map(|list| own(list, tool).map(|mm| mm.max(0.0)))
                    .reduce(|a, b| Some(a?.min(b?)))
                    .flatten()
            };
            // `nil` means the filament leaves the printer's value alone.
            found.restart_extra_mm[tool] = least(&filament_extras)
                .or_else(|| least(&restart_extras))
                .unwrap_or(0.0);
            found.pctg[tool] = types.get(tool).is_some_and(|name| is_pctg(name));
        }
        found.labels_overhangs = overhangs == Some(true);
        found.tower_means_two_filaments = tower == Some(true) && timelapse == Some(true);

        let limit = |tool: usize| {
            let in_archive = policy
                .archive_flow_limits_mm3_s
                .get(tool)
                .copied()
                .flatten();
            limits
                .iter()
                .filter_map(|list| own(list, tool))
                .chain(in_archive)
                .filter(|v| *v > 0.0)
                .fold(f64::INFINITY, f64::min)
        };
        // Limits the user confirmed are ceilings. Only limits read from this file may rise.
        if policy.policy_source != "headers" {
            if matches!(policy.policy_source.as_str(), "custom" | "preset") {
                for (tool, &head) in policy.logical_to_physical_map.iter().enumerate() {
                    let declared = limit(tool);
                    if let Some(&cap) = found.flow_caps.get(head)
                        && declared.is_finite()
                        && cap > 0.0
                        && declared > cap
                    {
                        found.outranked[head] = Some(declared);
                    }
                }
            }
            return found;
        }
        for (tool, &head) in policy.logical_to_physical_map.iter().enumerate() {
            let Some(spec) = policy.heads.get(head) else {
                continue;
            };
            let (Some(kind), Some(nozzle_um)) = (
                parse_polymer_kind(&policy.head_polymers[head]),
                spec.diameter_um,
            ) else {
                continue;
            };
            let Some(ceiling) = published_ceiling(kind, nozzle_um) else {
                continue;
            };
            let names = [&types, &presets].map(|list| list.get(tool).copied().unwrap_or_default());
            if names.iter().any(|n| {
                !is_plain_grade(n) || kind.named_preset_flow_limit(n, nozzle_um.into()).is_some()
            }) {
                continue;
            }
            let declared = limit(tool);
            // A value above anything Snapmaker publishes is not evidence, so it changes nothing.
            if declared > spec.qualified_flow_mm3_s && declared <= ceiling {
                found.flow_caps[head] = declared;
            }
            // The file has limits, just not this one. Below the published ceiling nothing shows
            // that a faster move is wrong, so it becomes missing evidence instead of a failure.
            if declared.is_infinite()
                && !limits.is_empty()
                && types.len() > tool
                && ceiling > spec.qualified_flow_mm3_s
            {
                found.usual_cap[head] = Some(spec.qualified_flow_mm3_s);
                found.flow_caps[head] = ceiling;
            }
        }
        found
    }
}
