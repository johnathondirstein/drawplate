#![forbid(unsafe_code)]

//! Snapmaker U1 `Metadata/project_settings.config` JSON generator.
//! Invisibly embeds the 4-head SnapSwap survival laws, single-material prime tower brim/speed
//! lock, alternating extra walls, and 0.04 mm synchronized adaptive layer bounds.

use crate::ams_pause::{AmsZoneAssignment, ResolvedInsertPause, flush_volumes_matrix};
use crate::bambu_transpiler::holds_bambu_command;
use crate::bambu_xml::{object_overrides, raise_zero_overrides};
use crate::u1_assembly::compute_u1_survival_laws;
use drawplate_contracts::{DesignDoc, FilamentKind, ToolheadSlot};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub(crate) fn printer_id(nozzle_um: i64) -> &'static str {
    if nozzle_um == 600 {
        "Snapmaker U1 (0.6 nozzle)"
    } else {
        "Snapmaker U1 (0.4 nozzle)"
    }
}

/// True when the project was already made for a U1, so its own G-code is safe to keep.
pub(crate) fn keeps_own_gcode(ps: &Map<String, Value>) -> bool {
    let name = |key: &str| {
        ps.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    };
    name("printer_model")
        .or_else(|| name("printer_settings_id"))
        .is_some_and(crate::sliced::is_u1)
        && !holds_bambu_gcode(ps)
}

/// True when a G-code setting holds a command only a Bambu printer understands, whatever printer
/// the project names.
pub(crate) fn holds_bambu_gcode(ps: &Map<String, Value>) -> bool {
    ps.iter()
        .any(|(k, v)| k.ends_with("_gcode") && holds_bambu_command(&v.to_string()))
}

/// Turn another printer's settings into U1 settings. That printer's own G-code goes first: its start,
/// change and end code holds commands a U1 does not have. Orca then uses the U1 profile's.
/// `keep_gcode` is for a project that was already a U1 project.
pub(crate) fn claim_u1_printer(ps: &mut Map<String, Value>, nozzle_um: i64, keep_gcode: bool) {
    let text = |s: &str| Value::String(s.to_owned());
    strip_foreign_fixed_line_widths(ps, nozzle_um as f64 / 1000.0);
    ps.retain(|k, _| {
        (keep_gcode || !k.ends_with("_gcode"))
            && k != "printer_notes"
            && k != "preheat_time_sec"
            && k != "swap_time_sec"
    });
    if !keep_gcode
        || ps
            .get("machine_pause_gcode")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    {
        ps.insert("machine_pause_gcode".into(), text("PAUSE"));
    }
    let printer_id = printer_id(nozzle_um);
    let (variant, process_id) = if nozzle_um >= 500 {
        ("0.6", "0.24mm Standard @Snapmaker U1 (0.6 nozzle)")
    } else {
        ("0.4", "0.20mm Standard @Snapmaker U1 (0.4 nozzle)")
    };
    ps.insert("printer_model".into(), text("Snapmaker U1"));
    ps.insert("printer_variant".into(), text(variant));
    ps.insert("printer_settings_id".into(), text(printer_id));
    ps.insert("print_settings_id".into(), text(process_id));
    ps.insert("single_extruder_multi_material".into(), text("0"));
    ps.insert(
        "compatible_printers".into(),
        serde_json::json!([printer_id]),
    );
    ps.entry("prime_tower_width".to_owned())
        .or_insert_with(|| text("30"));
    ps.entry("filament_diameter".to_owned())
        .or_insert_with(|| serde_json::json!(["1.75", "1.75", "1.75", "1.75"]));
    ps.insert("gcode_flavor".into(), text("klipper"));
    ps.insert("toolchanger_mode".into(), text("snapswap_4head"));
    ps.insert(
        "printable_area".into(),
        serde_json::json!(["0x0", "270x0", "270x270", "0x270"]),
    );
    ps.insert("printable_height".into(), text("270"));
}

/// One print setting a tool added, removed or rewrote. `from` is empty for a setting the project
/// did not have, `to` for one that was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingChange {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

const LONG_VALUE: &str = "(long text)";

/// A setting value as a report shows it: once when every head has the same one.
fn shown(value: &Value) -> String {
    let one = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let text = match value {
        Value::Array(items) => {
            let mut all: Vec<String> = items.iter().map(one).collect();
            if all.windows(2).all(|pair| pair[0] == pair[1]) {
                all.truncate(1);
            }
            all.join(",")
        }
        other => one(other),
    };
    if text.len() > 48 || text.contains('\n') {
        LONG_VALUE.to_owned()
    } else {
        text
    }
}

/// "0.6,0.6" and "0.60,0.60" say the same thing.
fn same_numbers(from: &str, to: &str) -> bool {
    let read = |text: &str| {
        text.split(',')
            .map(|n| n.trim().parse::<f64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    read(from).is_some_and(|numbers| read(to) == Some(numbers))
}

/// Every setting that differs between two project settings maps, in key order.
pub(crate) fn setting_changes(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> Vec<SettingChange> {
    let keys: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter_map(|key| {
            let (old, new) = (before.get(key), after.get(key));
            let (from, to) = (old.map(shown), new.map(shown));
            // The same value written another way, such as once per head, is not a change.
            let rewritten_alike = from
                .as_deref()
                .zip(to.as_deref())
                .is_some_and(|(a, b)| same_numbers(a, b));
            (old != new && !rewritten_alike && (from != to || from.as_deref() == Some(LONG_VALUE)))
                .then(|| SettingChange {
                    key: key.clone(),
                    from,
                    to,
                })
        })
        .collect()
}

/// "brim_type no_brim to outer_only, machine_start_gcode removed"
pub(crate) fn describe_changes<'a>(changes: impl Iterator<Item = &'a SettingChange>) -> String {
    let parts: Vec<String> = changes
        .map(|c| match (&c.from, &c.to) {
            (Some(from), Some(to)) if from != LONG_VALUE && to != LONG_VALUE => {
                format!("{} {from} to {to}", c.key)
            }
            (Some(_), Some(_)) => format!("{} rewritten", c.key),
            (Some(_), None) => format!("{} removed", c.key),
            (None, _) => c.key.clone(),
        })
        .collect();
    parts.join(", ")
}

/// Snapmaker's adhesion groups are separate from thermal qualification.
pub fn adhesion_category(label: &str) -> Option<&'static str> {
    Some(match label {
        "PLA" | "PVA" | "HIPS" => "100",
        "ABS" | "ASA" => "200",
        "PETG" | "PETG-CF" => "300",
        "PC" => "400",
        "PA" => "500",
        "TPU" | "PEBA" => "600",
        _ => return None,
    })
}

pub(crate) fn categories(heads: &[ToolheadSlot; 4]) -> Value {
    // Canonical strings preserve every valid match and repair stale or short source arrays.
    string_array(
        heads
            .iter()
            .map(|h| adhesion_category(h.filament.slicer_label()).unwrap().into()),
    )
}

/// The U1 ships with a textured PEI sheet.
pub(crate) const BED_TYPE: &str = "Textured PEI Plate";

/// Bed temperature keys for every plate type. Each also has an `_initial_layer` twin.
pub(crate) const PLATE_TEMP_KEYS: [&str; 6] = [
    "cool_plate_temp",
    "textured_cool_plate_temp",
    "supertack_plate_temp",
    "eng_plate_temp",
    "hot_plate_temp",
    "textured_plate_temp",
];

/// Per-filament arrays whose names do not start with `filament_`.
const PER_FILAMENT_KEYS: [&str; 37] = [
    "activate_air_filtration",
    "activate_chamber_temp_control",
    "additional_cooling_fan_speed",
    "adaptive_pressure_advance",
    "bridge_cooling",
    "chamber_temperature",
    "chamber_temperatures",
    "close_fan_the_first_x_layers",
    "complete_print_exhaust_fan_speed",
    "default_filament_colour",
    "during_print_exhaust_fan_speed",
    "enable_overhang_bridge_fan",
    "enable_pressure_advance",
    "fan_cooling_layer_time",
    "fan_max_speed",
    "fan_min_speed",
    "full_fan_speed_layer",
    "impact_strength_z",
    "nozzle_temperature",
    "nozzle_temperature_initial_layer",
    "nozzle_temperature_range_high",
    "nozzle_temperature_range_low",
    "overhang_fan_speed",
    "overhang_fan_threshold",
    "overhang_threshold_participating_cooling",
    "pre_start_fan_time",
    "pressure_advance",
    "reduce_fan_stop_start_freq",
    "required_nozzle_HRC",
    "slow_down_for_layer_cooling",
    "slow_down_layer_time",
    "slow_down_min_speed",
    "support_material_interface_fan_speed",
    "temperature_vitrification",
    "volumetric_speed_coefficients",
    "ironing_fan_speed",
    "internal_bridge_fan_speed",
];

/// Source tables that cannot describe four independent heads: Bambu's dual-nozzle maps, and
/// flush volumes indexed by the old slot count.
const DROPPED_KEYS: [&str; 5] = [
    "filament_map",
    "filament_map_mode",
    "filament_self_index",
    "filament_extruder_variant",
    "flush_volumes_vector",
];

/// The source filament whose settings a head takes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FilamentDonor {
    /// Zero-based source filament index.
    pub index: usize,
    /// The donor's polymer is the one loaded on this head, so its tuning applies.
    pub matched: bool,
}

/// Rebuilds every per-filament array with four entries in head order `T0..T3`.
///
/// Tuned values follow the filament. A head whose polymer differs from its donor gets nominal
/// nozzle temperatures for what it really holds, never the donor's.
pub(crate) fn permute_filament_tables(
    ps: &mut Map<String, Value>,
    source_count: usize,
    donors: &[FilamentDonor; 4],
    heads: &[ToolheadSlot; 4],
) {
    ps.retain(|key, _| !DROPPED_KEYS.contains(&key.as_str()));
    let count = source_count.max(1);
    for (key, value) in ps.iter_mut() {
        if !(key.starts_with("filament_") || PER_FILAMENT_KEYS.contains(&key.as_str())) {
            continue;
        }
        let Value::Array(source) = value else {
            continue;
        };
        let Some(first) = source.first().cloned() else {
            continue;
        };
        // Dual-nozzle projects store several variants per filament, side by side.
        let stride = (source.len() / count).max(1);
        let next: Vec<Value> = donors
            .iter()
            .map(|d| source.get(d.index * stride).unwrap_or(&first).clone())
            .collect();
        *source = next;
    }

    // Preset bookkeeping is laid out as [process, filaments.., printer].
    for key in ["inherits_group", "different_settings_to_system"] {
        let Some(Value::Array(source)) = ps.get(key).cloned() else {
            continue;
        };
        if source.len() != count + 2 {
            ps.remove(key);
            continue;
        }
        let blank = Value::String(String::new());
        let mut next = vec![source[0].clone()];
        next.extend(donors.iter().map(|d| {
            if d.matched {
                source.get(d.index + 1).unwrap_or(&blank).clone()
            } else {
                blank.clone()
            }
        }));
        next.push(blank);
        ps.insert(key.to_owned(), Value::Array(next));
    }

    let mut fallback = heads
        .each_ref()
        .map(|h| i32::from(h.filament.nozzle_nominal_c()));
    for key in ["nozzle_temperature", "nozzle_temperature_initial_layer"] {
        let source = ps
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (i, temp) in fallback.iter_mut().enumerate() {
            let (low, high) = heads[i].filament.nozzle_range_c();
            let tuned = source
                .get(i)
                .and_then(celsius)
                .filter(|_| donors[i].matched)
                .map(|t| t.clamp(i32::from(low), i32::from(high)));
            // The first pass fills the print temperature, which the first layer then inherits.
            *temp = tuned.unwrap_or(*temp);
        }
        ps.insert(
            key.to_owned(),
            string_array(fallback.iter().map(ToString::to_string)),
        );
    }

    sanitize_pressure_advance(
        ps,
        heads.each_ref().map(|h| h.filament),
        donors.iter().all(|d| d.matched),
    );

    replace_stale_presets(
        ps,
        heads.each_ref().map(|h| h.filament),
        donors.each_ref().map(|d| !d.matched),
    );
}

/// Presets and limits of an unrelated polymer must not stay attached to a head. `stale` marks the
/// heads whose polymer is not the one their settings were made for.
pub(crate) fn replace_stale_presets(
    ps: &mut Map<String, Value>,
    polymers: [FilamentKind; 4],
    stale: [bool; 4],
) {
    type SlotOverride = (&'static str, fn(FilamentKind) -> String);
    let overrides: [SlotOverride; 5] = [
        ("filament_settings_id", |k| {
            format!("Generic {}", k.slicer_label())
        }),
        ("filament_vendor", |_| "Generic".to_owned()),
        ("filament_ids", |_| String::new()),
        ("nozzle_temperature_range_low", |k| {
            (k.nozzle_nominal_c() - 25).to_string()
        }),
        ("nozzle_temperature_range_high", |k| {
            (k.nozzle_nominal_c() + 25).to_string()
        }),
    ];
    for (key, generic) in overrides {
        if let Some(Value::Array(values)) = ps.get_mut(key) {
            for ((value, stale), kind) in values.iter_mut().zip(stale).zip(polymers) {
                if stale {
                    *value = Value::String(generic(kind));
                }
            }
        }
    }
}

/// Pressure advance is calibrated per filament. Keep the table and its switches together.
pub(crate) fn sanitize_pressure_advance(
    ps: &mut Map<String, Value>,
    polymers: [FilamentKind; 4],
    donors_match: bool,
) {
    let Some(pa) = ps.get("pressure_advance") else {
        return;
    };
    let valid = donors_match
        && pa.as_array().is_some_and(|values| {
            values.len() == polymers.len()
                && values.iter().zip(polymers).all(|(v, kind)| {
                    let limit = if kind.is_elastomer() { 0.4 } else { 0.08 };
                    v.as_f64()
                        .or_else(|| v.as_str()?.parse().ok())
                        .is_some_and(|k| (0.0..limit).contains(&k))
                })
        });
    if !valid {
        for key in [
            "pressure_advance",
            "enable_pressure_advance",
            "adaptive_pressure_advance",
        ] {
            ps.remove(key);
        }
    }
}

fn celsius(value: &Value) -> Option<i32> {
    let t = match value {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        other => other.as_f64()?,
    };
    (t.is_finite() && (0.0..=500.0).contains(&t)).then_some(t.round() as i32)
}

pub(crate) fn string_array(values: impl IntoIterator<Item = String>) -> Value {
    Value::Array(values.into_iter().map(Value::String).collect())
}

/// Finds the first head that no model part uses and whose polymer peels off the model.
///
/// `models` lists every `(1-based head, polymer)` that prints model regions, primary first.
/// The error is a sentence for the owner that says what to load, or why nothing can work.
pub(crate) fn pick_release_head(
    heads: &[ToolheadSlot; 4],
    models: &[(u8, FilamentKind)],
) -> Result<u8, String> {
    use FilamentKind::{PETG, PETGCF, PLA, PVA};
    let Some(&(_, primary)) = models.first() else {
        return Err("This project has no printable model parts.".to_owned());
    };
    let free: Vec<(u8, &ToolheadSlot)> = (1u8..)
        .zip(heads)
        .filter(|(head, _)| models.iter().all(|(used, _)| used != head))
        .collect();
    let (Some((first, _)), Some((last, _))) = (free.first(), free.last()) else {
        return Err("All four heads are already in use by this model.".to_owned());
    };
    let preferred =
        |k: FilamentKind| matches!((primary, k), (PLA, PETG | PETGCF | PVA) | (PETG, PLA));
    let compatible = |k: FilamentKind| preferred(k) || k.is_zero_scar_support_for(primary);
    // A zero gap welds the interface to any model part it bonds with, on every plate.
    let separates = |k: FilamentKind| {
        models
            .iter()
            .all(|&(_, m)| k.requires_mechanical_interlock(m))
    };
    let find = |accepts: &dyn Fn(FilamentKind) -> bool| {
        free.iter()
            .find(|(_, s)| s.loaded && separates(s.filament) && accepts(s.filament))
            .map(|&(head, _)| head)
    };
    if let Some(head) = find(&preferred).or_else(|| find(&compatible)) {
        return Ok(head);
    }
    let model = primary.slicer_label();
    let Some(load) = [PETG, PLA, PVA]
        .into_iter()
        .find(|&k| compatible(k) && separates(k))
    else {
        return Err(format!("Easy-peel supports are not available for {model}."));
    };
    let example = if first == last {
        format!("Head {first}")
    } else {
        format!("Head {first} or Head {last}")
    };
    Err(format!(
        "Load {} on an unused head (for example {example}) for easy-peel supports on {model}.",
        load.slicer_label()
    ))
}

/// PETG spool tags set `HOTEND_MIN_TEMP` to 240 C, including for slow contact layers.
fn interface_floor_c(kind: FilamentKind) -> u16 {
    if matches!(kind, FilamentKind::PETG | FilamentKind::PETGCF) {
        240
    } else {
        0
    }
}

fn interface_temp_c(kind: FilamentKind) -> u16 {
    kind.nozzle_nominal_c()
        .saturating_sub(8)
        .max(interface_floor_c(kind))
}

/// Hands only the support contact layers to `head`, touching the model with no gap.
pub(crate) fn write_release_interface(
    ps: &mut Map<String, Value>,
    head: u8,
    heads: &[ToolheadSlot; 4],
) {
    if setting_number(ps, "support_interface_top_layers").is_none_or(|n| n < 1.0) {
        ps.insert("support_interface_top_layers".into(), "3".into());
    }
    // Without bottom contact layers, a support standing on the model would weld to it.
    if setting_number(ps, "support_interface_bottom_layers").is_none_or(|n| n == 0.0) {
        ps.insert("support_interface_bottom_layers".into(), "2".into());
    }
    let interface = head.to_string();
    for (key, value) in [
        ("enable_support_interface", "1"),
        ("DrawplatePeelInterface", "explicit"),
        ("support_interface_filament", interface.as_str()),
        ("support_top_z_distance", "0"),
        ("support_bottom_z_distance", "0"),
        ("support_interface_spacing", "0"),
        ("support_bottom_interface_spacing", "0"),
        ("independent_support_layer_height", "0"),
    ] {
        ps.insert(key.into(), value.into());
    }
    // Slightly cooler than nominal, because slow interface lines ooze.
    let index = usize::from(head.saturating_sub(1)).min(3);
    set_interface_temperatures(ps, index, interface_temp_c(heads[index].filament), false);
}

fn set_interface_temperatures(
    ps: &mut Map<String, Value>,
    index: usize,
    temp: u16,
    floor_only: bool,
) {
    for key in ["nozzle_temperature", "nozzle_temperature_initial_layer"] {
        if let Some(slot) = ps
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .and_then(|temps| temps.get_mut(index))
            && (!floor_only || number(slot).is_some_and(|t| t < f64::from(temp)))
        {
            *slot = temp.to_string().into();
        }
    }
}

/// Turns supports on because the owner asked for them. With a `release` head the support body
/// prints in the model filament, and [`write_release_interface`] must run first. Otherwise body
/// and interface both follow the model.
pub(crate) fn enable_supports(
    ps: &mut Map<String, Value>,
    source_enabled: bool,
    model_head: u8,
    release: Option<u8>,
) {
    let style = ps.get("support_type").and_then(Value::as_str).unwrap_or("");
    // Manual styles print nothing without painted enforcers, so a project that had supports
    // off cannot rely on one.
    let keep_style = matches!(style, "normal(auto)" | "tree(auto)")
        || (source_enabled && matches!(style, "normal(manual)" | "tree(manual)"));
    if !keep_style {
        ps.insert("support_type".into(), "normal(auto)".into());
    }
    if !setting_number(ps, "support_threshold_angle").is_some_and(|a| (0.0..=90.0).contains(&a)) {
        ps.insert("support_threshold_angle".into(), "45".into());
    }
    let model = model_head.to_string();
    let mut set = |key: &str, value: &str| {
        ps.insert(key.to_owned(), value.into());
    };
    set("enable_support", "1");
    set("enable_support_interface", "1");
    if release.is_some() {
        // `write_release_interface` has already set up the contact layers.
        set("support_filament", &model);
        set("support_interface_top_layers", "2");
        set("enable_prime_tower", "1");
        // Pin BOTH wipe_tower_filament and prime_tower_wall_extruder to the model head so
        // Snapmaker Orca 2.4.3 cannot pull an unrelated polymer into the prime tower outer wall.
        set("wipe_tower_filament", &model);
        set("prime_tower_wall_extruder", &model);
        // PLA and PETG bond weakly on the prime tower; match the 8 mm multi-head brim
        // used by the project generator so the tower stays anchored through the full print.
        set("wipe_tower_no_sparse_layers", "0");
        set("wipe_tower_wall_type", "rib");
        set("elefant_foot_compensation", "0");
        ensure_tower_brim(ps);
        return;
    }
    set("support_filament", "0");
    set("support_interface_filament", "0");
    // The same polymer at zero gap fuses to the part.
    for key in ["support_top_z_distance", "support_bottom_z_distance"] {
        if setting_number(ps, key).is_none_or(|gap| gap <= 0.0) {
            ps.insert(key.into(), "0.2".into());
        }
    }
    if ps.contains_key("DrawplatePeelInterface") {
        ps.insert("DrawplatePeelInterface".into(), "off".into());
    }
}

/// Selectors that print model walls or infill, with their plain names.
const STRUCTURAL_SELECTORS: [(&str, &str); 3] = [
    ("wall_filament", "wall filament"),
    ("sparse_infill_filament", "sparse infill filament"),
    ("solid_infill_filament", "solid infill filament"),
];

const GAPS: [&str; 2] = ["support_top_z_distance", "support_bottom_z_distance"];

/// Resolve zero-gap contacts and release interfaces, including object overrides.
pub(crate) fn support_contacts(
    ps: &Map<String, Value>,
    model_settings: Option<&str>,
    primary: u8,
) -> (Vec<u8>, [bool; 4]) {
    // Heads that touch the model at zero gap, for the project and for every object's own settings.
    let mut contacts: Vec<u8> = Vec::new();
    let mut interfaces = [false; 4];
    let explicit = ps
        .get("DrawplatePeelInterface")
        .is_some_and(|v| v == "explicit");
    let mut scopes = object_overrides(model_settings.unwrap_or(""));
    scopes.push(Default::default());
    for scope in &scopes {
        let number = |key: &str| match scope.get(key) {
            Some(value) => value.trim().parse::<f64>().ok(),
            None => setting_number(ps, key),
        };
        if number("enable_support") != Some(1.0) {
            continue;
        }
        for (gap, layers) in GAPS.into_iter().zip([
            "support_interface_top_layers",
            "support_interface_bottom_layers",
        ]) {
            // Without interface layers the support body is what touches the model.
            let bare =
                number(layers) == Some(0.0) || number("enable_support_interface") == Some(0.0);
            let selector = if bare {
                "support_filament"
            } else {
                "support_interface_filament"
            };
            // A selector that is 0 or absent prints with whichever model head is active.
            let head = number(selector).filter(|n| (1.0..=4.0).contains(n));
            let touching = number(gap).is_some_and(|mm| mm <= 0.0);
            if !bare
                && (touching || explicit)
                && let Some(n) = head
            {
                interfaces[n as usize - 1] = true;
            }
            if touching {
                contacts.push(head.map_or(primary, |n| n as u8));
            }
        }
    }
    (contacts, interfaces)
}

/// Authored interfaces bypass write_release_interface. Keep any warmer donor tuning.
pub(crate) fn apply_interface_floors(
    ps: &mut Map<String, Value>,
    polymers: [FilamentKind; 4],
    interfaces: [bool; 4],
) {
    for (index, active) in interfaces.into_iter().enumerate() {
        let floor = interface_floor_c(polymers[index]);
        if active && floor > 0 {
            set_interface_temperatures(ps, index, floor, true);
        }
    }
}

/// Last check on the settings exactly as they will be exported. A support contact layer that
/// touches the model at zero gap must not bond to anything the model is printed in.
/// Apply the temperature floor to the release heads that survive this check.
///
/// `model_heads` lists the heads that print model regions, primary first. `released` is true
/// when Drawplate chose the contact head itself. On a conflict only zero gaps are raised,
/// in the project and in object overrides, and the reason is returned for the owner.
pub(crate) fn finalize_support_contacts(
    ps: &mut Map<String, Value>,
    model_settings: &mut Option<String>,
    heads: &[ToolheadSlot; 4],
    model_heads: &[u8],
    released: bool,
) -> Option<String> {
    let primary = *model_heads.first()?;
    let (contacts, interfaces) = support_contacts(ps, model_settings.as_deref(), primary);

    let polymer = |head: u8| heads[usize::from(head.clamp(1, 4) - 1)].filament;
    let welds = |a: u8, b: u8| a == b || !polymer(a).requires_mechanical_interlock(polymer(b));
    let structural: Vec<(u8, &str)> = STRUCTURAL_SELECTORS
        .iter()
        .filter_map(|&(key, name)| {
            let head = setting_number(ps, key).filter(|n| (1.0..=4.0).contains(n))?;
            Some((head as u8, name))
        })
        .filter(|(head, _)| !model_heads.contains(head))
        .collect();
    let Some(reason) = contacts.iter().find_map(|&contact| {
        let material = polymer(contact).slicer_label();
        let index = usize::from(contact - 1);
        let slot = |key: &str| ps.get(key).and_then(|values| values.get(index));
        // A dedicated support spool can be listed as PLA even when its formulation differs.
        let dedicated = slot("filament_is_support").is_some_and(|v| v == true || number(v) == Some(1.0))
            || slot("filament_settings_id").and_then(Value::as_str)
                .is_some_and(|s| s.to_ascii_lowercase().contains("support for"));
        if dedicated && (model_heads.iter().any(|&head| welds(contact, head))
            || structural.iter().any(|&(head, _)| welds(contact, head)))
        {
            return Some(format!(
                "Head {contact} is marked as support material and listed as {material}. Check the spool and its recommended gap in Snapmaker Orca."
            ));
        }
        if let Some(&head) = model_heads.iter().find(|&&head| welds(contact, head)) {
            return Some(format!(
                "Head {contact} ({material}) would print support contact layers at zero gap against model parts in {} on Head {head}, and they would fuse.",
                polymer(head).slicer_label(),
            ));
        }
        structural.iter().find(|&&(head, _)| welds(contact, head)).map(|(head, name)| {
            format!(
                "The project's {name} is set to Head {head}, which would fuse to the zero-gap support contact layers from Head {contact} ({material})."
            )
        })
    }) else {
        apply_interface_floors(ps, heads.each_ref().map(|head| head.filament), interfaces);
        return None;
    };

    for key in GAPS {
        if setting_number(ps, key).is_some_and(|mm| mm <= 0.0) {
            ps.insert(key.into(), "0.2".into());
        }
    }
    if let Some(xml) = model_settings.as_mut() {
        *xml = raise_zero_overrides(xml, &GAPS, "0.2");
    }
    if ps.contains_key("DrawplatePeelInterface") {
        ps.insert("DrawplatePeelInterface".into(), "off".into());
    }
    if released {
        // Undo the release interface: the contact layers follow the model again, with gaps
        // between their lines so they can still be broken off.
        ps.insert("support_interface_filament".into(), "0".into());
        ps.insert("support_interface_spacing".into(), "0.5".into());
        ps.insert("support_bottom_interface_spacing".into(), "0.5".into());
    }
    Some(format!("{reason} Zero support gaps were raised to 0.2 mm."))
}

/// A finite numeric setting, stored as a JSON string or number.
pub(crate) fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| n.is_finite())
}

fn setting_number(ps: &Map<String, Value>, key: &str) -> Option<f64> {
    ps.get(key).and_then(number)
}

/// The project settings of a `.3mf`, or `None` when it has no `Metadata/project_settings.config`.
/// Returns an error if the archive or JSON is damaged.
pub(crate) fn read_project_settings_checked(bytes: &[u8]) -> Result<Option<Value>, String> {
    let entries = crate::zip::extract(bytes, |name, _| {
        name.eq_ignore_ascii_case("Metadata/project_settings.config")
    })?;
    let Some(raw) = entries.values().next() else {
        return Ok(None);
    };
    serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw))
        .map(Some)
        .map_err(|_| "Cannot read project nozzle settings.".to_owned())
}

/// The nozzle sizes a project names, each once, smallest first.
fn nozzle_sizes(settings: &Value) -> Vec<f64> {
    let mut sizes: Vec<f64> = match &settings["nozzle_diameter"] {
        Value::Array(list) => list.iter().filter_map(number).collect(),
        one => number(one).into_iter().collect(),
    };
    sizes.retain(|mm| *mm > 0.0);
    sizes.sort_by(f64::total_cmp);
    sizes.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    sizes
}

fn has_fixed_mm_width(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(|item| number(item).is_some_and(|mm| mm > 0.0)),
        one => number(one).is_some_and(|mm| mm > 0.0),
    }
}

/// Removes positive fixed-mm `*_line_width` overrides when the source project was saved for a
/// different nozzle diameter (or mixed diameters), leaving `"0"` and `"%"` relative widths intact
/// so Snapmaker Orca uses the target U1 process profile's standard widths. Returns `true` when the
/// source project declared a foreign nozzle diameter.
pub(crate) fn strip_foreign_fixed_line_widths(
    ps: &mut Map<String, Value>,
    target_nozzle_mm: f64,
) -> bool {
    let sizes = match ps.get("nozzle_diameter") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(number)
            .filter(|&mm| mm > 0.0)
            .collect::<Vec<_>>(),
        Some(one) => number(one).filter(|&mm| mm > 0.0).into_iter().collect(),
        None => Vec::new(),
    };
    if sizes.is_empty() || sizes.iter().all(|&mm| (mm - target_nozzle_mm).abs() < 0.01) {
        return false;
    }
    ps.retain(|key, value| !(key.ends_with("line_width") && has_fixed_mm_width(value)));
    true
}

/// "0.4 mm and 0.6 mm"
fn size_names(sizes: &[f64]) -> String {
    let names: Vec<String> = sizes.iter().map(|mm| format!("{mm} mm")).collect();
    names.join(" and ")
}

/// Line widths in millimetres are right only for the nozzle they were chosen for. On the CLI
/// `convert` command, requesting another nozzle size is refused explicitly; `0` or `%` widths pass.
pub(crate) fn refuse_foreign_line_widths(
    settings: &Value,
    want: f64,
    rewritten: &[&str],
) -> Result<(), String> {
    let sizes = nozzle_sizes(settings);
    let fixed_widths = settings.as_object().is_some_and(|all| {
        all.iter().any(|(key, value)| {
            key.ends_with("line_width")
                && !rewritten.contains(&key.as_str())
                && has_fixed_mm_width(value)
        })
    });
    if !fixed_widths || sizes.is_empty() || sizes.iter().any(|mm| (mm - want).abs() < 0.01) {
        return Ok(());
    }
    Err(format!(
        "This project is set up for a {} nozzle, with line widths in millimetres that only suit it. Drawplate does not rescale line widths, so it will not make a {want} mm project from it. Nothing was written. Change the nozzle in your slicer first, or keep the nozzle size the project has.",
        size_names(&sizes)
    ))
}

fn validate_u1_nozzle_mm(mm: f64) -> Result<f64, String> {
    [0.4, 0.6]
        .into_iter()
        .find(|d| (mm - d).abs() < 0.01)
        .ok_or_else(|| format!("Unsupported nozzle diameter {mm:.2} mm. Choose 0.40 or 0.60 mm."))
}

/// Returns the project's single U1 nozzle size (`0.4` or `0.6`) when unambiguous, else `0.4` so
/// Web/WASM callers without `nozzleMm` keep `0.6 mm` U1 projects on `0.6 mm` while still converting
/// non-U1 (`0.2 mm` / `0.8 mm` / dual-nozzle) MakerWorld archives cleanly to `0.4 mm`.
pub fn project_u1_nozzle_mm(project: &[u8]) -> f64 {
    let Ok(Some(settings)) = read_project_settings_checked(project) else {
        return 0.4;
    };
    match nozzle_sizes(&settings).as_slice() {
        &[own] if (own - 0.6).abs() < 0.01 => 0.6,
        _ => 0.4,
    }
}

/// The nozzle to convert a project for on the CLI. With no size asked for, the project keeps its own.
pub fn convert_nozzle_mm(project: &[u8], requested: Option<f64>) -> Result<f64, String> {
    let settings = read_project_settings_checked(project)?.unwrap_or_default();
    if let Some(want) = requested {
        let want = validate_u1_nozzle_mm(want)?;
        refuse_foreign_line_widths(&settings, want, &[])?;
        return Ok(want);
    }
    let sizes = nozzle_sizes(&settings);
    let named = size_names(&sizes);
    match sizes.as_slice() {
        [] => Ok(0.4),
        &[own] => [0.4, 0.6]
            .into_iter()
            .find(|mm| (own - mm).abs() < 0.01)
            .ok_or_else(|| {
                format!(
                    "This project is set up for a {named} nozzle, and Drawplate converts for 0.4 or 0.6 mm only. Nothing was written. Change the nozzle in your slicer first."
                )
            }),
        _ => Err(format!(
            "This project uses {named} nozzles, and convert writes one size. Nothing was written. Choose 0.4 or 0.6 mm."
        )),
    }
}

pub(crate) fn ensure_tower_brim(ps: &mut Map<String, Value>) {
    if setting_number(ps, "prime_tower_brim_width").is_none_or(|w| w < 8.0) {
        ps.insert("prime_tower_brim_width".into(), "8".into());
    }
}

pub(crate) fn build_project_settings_json(
    doc: &DesignDoc,
    enable_support: bool,
    zones: &[AmsZoneAssignment],
    pauses: &[ResolvedInsertPause],
) -> String {
    let sup = if enable_support { "1" } else { "0" };
    let flush_matrix = flush_volumes_matrix(zones);
    let slots = doc.printer_profile.effective_toolheads();
    let laws = compute_u1_survival_laws(doc, zones, enable_support);

    let colors: Vec<String> = slots
        .iter()
        .map(|slot| {
            // Generated fallback labels must never repaint a configured slot.
            let requested = doc
                .ams_zones
                .iter()
                .chain(doc.bodies.iter().flat_map(|b| &b.ams_zones))
                .find(|z| z.extruder == slot.index + 1 && !z.color_hex.is_empty());
            requested.map_or_else(|| slot.color_hex.clone(), |z| z.color_hex.clone())
        })
        .collect();
    let nozzle_dias: Vec<String> = slots
        .iter()
        .map(|s| format!("{:.2}", s.nozzle_diameter_um as f64 / 1000.0))
        .collect();
    let fil_types: Vec<&str> = slots.iter().map(|s| s.filament.slicer_label()).collect();
    let max_flows: Vec<String> = slots
        .iter()
        .map(|s| s.max_volumetric_flow_mm3_s.to_string())
        .collect();
    let idle_temps: Vec<String> = laws
        .idle_standby_temps_c
        .iter()
        .map(ToString::to_string)
        .collect();
    let nozzle_temps: Vec<String> = slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if laws.zero_scar_support_extruder == Some((i + 1) as u8) {
                laws.support_interface_temp_c
                    .map_or_else(
                        || s.filament.nozzle_nominal_c(),
                        |_| interface_temp_c(s.filament),
                    )
                    .to_string()
            } else {
                s.filament.nozzle_nominal_c().to_string()
            }
        })
        .collect();

    let zone_json: Vec<serde_json::Value> = zones
        .iter()
        .map(|z| {
            let mut zone = serde_json::json!({
                "extruder": z.extruder,
                "label": z.label,
                "colorHex": z.color_hex
            });
            if let Some(range) = z.z_range_um {
                zone["zRangeUm"] = serde_json::json!(range);
            }
            zone
        })
        .collect();
    let pause_json: Vec<serde_json::Value> = pauses
        .iter()
        .map(|p| {
            serde_json::json!({
                "layer": p.layer_num,
                "z_mm": p.pause_z_mm,
                "gcode": p.gcode,
                "insertKind": p.insert_kind,
                "note": p.note
            })
        })
        .collect();

    let pause_gcode = crate::ams_pause::pause_gcode(pauses);
    let bed_str = laws.reconciled_bed_temp_c.to_string();
    let sup_ext = laws.zero_scar_support_extruder.unwrap_or(0).to_string();
    let top_z_str = if laws.zero_scar_support_extruder.is_some() {
        "0"
    } else {
        "0.2"
    };
    let multi_head_active = zones
        .iter()
        .any(|z| z.extruder != laws.primary_structural_extruder)
        || laws.zero_scar_support_extruder.is_some();
    let primary_ext_str = laws.primary_structural_extruder.to_string();

    let max_nozzle_mm = slots
        .iter()
        .map(|s| s.nozzle_diameter_um as f64 / 1000.0)
        .fold(0.4_f64, f64::max);
    let min_lh_str = format!("{:.2}", (max_nozzle_mm * 0.20).clamp(0.08, 0.20));
    let max_lh_str = format!("{:.2}", (max_nozzle_mm * 0.70).clamp(0.28, 0.48));
    let has_tpu = slots.iter().any(|s| s.loaded && s.filament.is_elastomer());
    let seam_slope_type = if has_tpu { "none" } else { "contour" };

    let mut settings = serde_json::json!({
        "filament_adhesiveness_category": categories(&slots),
        "printer_model": if doc.printer_profile.id == "snapmaker_u1" {
            "Snapmaker U1"
        } else {
            doc.printer_profile.id.as_str()
        },
        "gcode_flavor": if doc.printer_profile.id == "bambu_p3c" { "marlin" } else { "klipper" },
        "toolchanger_mode": "snapswap_4head",
        "single_extruder_multi_material": "0",
        "nozzle_diameter": nozzle_dias,
        "layer_height": format!("{:.2}", doc.printer_profile.layer_height_um as f64 / 1000.0),
        "adaptive_layer_height": if pauses.is_empty() { "1" } else { "0" },
        "min_layer_height": min_lh_str,
        "max_layer_height": max_lh_str,
        "layer_step_quantum": "0.04",
        "wall_loops": doc.wall_loops.to_string(),
        "wall_sequence": "inner-outer-inner wall",
        "alternate_extra_wall": "1",
        "sparse_infill_density": format!("{}%", doc.infill_pct),
        "sparse_infill_pattern": "gyroid",
        "ironing_type": "no ironing",
        "ironing_flow": "10%",
        "override_filament_scarf_seam_setting": "1",
        "seam_slope_type": seam_slope_type,
        "seam_slope_conditional": "1",
        "seam_slope_start_height": "10%",
        "seam_slope_min_length": "15",
        "seam_slope_steps": "10",
        "seam_slope_gap": "0%",
        "timelapse_type": "0",
        "enable_support": sup,
        "enable_support_interface": if laws.zero_scar_support_extruder.is_some() { "1" } else { sup },
        "support_filament": if enable_support { primary_ext_str.as_str() } else { "0" },
        "support_interface_filament": sup_ext,
        "support_top_z_distance": top_z_str,
        "support_bottom_z_distance": top_z_str,
        "support_interface_top_layers": if laws.zero_scar_support_extruder.is_some() { "3" } else { "2" },
        "support_interface_speed": "45",
        "hot_plate_temp": bed_str,
        "textured_plate_temp": bed_str,
        "eng_plate_temp": bed_str,
        "enable_prime_tower": if multi_head_active && !doc.zero_prime_tower { "1" } else { "0" },
        "wipe_tower_filament": primary_ext_str,
        "prime_tower_wall_extruder": primary_ext_str,
        "wipe_tower_wall_type": laws.prime_tower_wall_type,
        "prime_tower_width": "30",
        "prime_tower_brim_width": if multi_head_active || laws.zero_scar_support_extruder.is_some() { "8" } else { "3" },
        "wipe_tower_max_speed": "30",
        "ooze_prevention": "1",
        "idle_temperature": idle_temps,
        "nozzle_temperature": nozzle_temps,
        "filament_max_volumetric_speed": max_flows,
        "elefant_foot_compensation": "0",
        "filament_type": fil_types,
        "extruder_colour": colors,
        "filament_colour": colors,
        "flush_multiplier": "0.15",
        "flush_volumes_matrix": flush_matrix,
        "drawplate_ams_zones": zone_json,
        "drawplate_flush_advisory": "SnapSwap 4-toolhead (T0-T3) near-zero purge multiplier 0.15",
        "drawplate_pause_layers": pause_json,
        "DrawplatePauseGcode": pause_gcode,
        "DrawplatePeelInterface": match doc.zero_scar_support {
            Some(true) => "explicit", Some(false) => "off", None => "auto",
        },
    });
    if doc.printer_profile.id == "snapmaker_u1" {
        let nozzle_um = slots[0].nozzle_diameter_um;
        let variant = format!("{:.1}", nozzle_um as f64 / 1000.0);
        // Only bind a preset when its diameter matches the exported nozzle.
        if matches!(nozzle_um, 400 | 600) {
            let id = printer_id(nozzle_um);
            let process_id = if nozzle_um == 600 {
                "0.24mm Standard @Snapmaker U1 (0.6 nozzle)"
            } else {
                "0.20mm Standard @Snapmaker U1 (0.4 nozzle)"
            };
            settings["printer_settings_id"] = id.into();
            settings["print_settings_id"] = process_id.into();
            settings["compatible_printers"] = serde_json::json!([id]);
            let fil_ids: Vec<String> = slots
                .iter()
                .map(|s| {
                    s.filament_settings_id.clone().unwrap_or_else(|| {
                        format!("Generic {} @U1 {variant} nozzle", s.filament.slicer_label())
                    })
                })
                .collect();
            settings["filament_settings_id"] = serde_json::json!(fil_ids);
        }
        let densities: Vec<String> = slots
            .iter()
            .map(|s| format!("{:.2}", s.filament.density_g_cm3()))
            .collect();
        settings["printer_variant"] = variant.into();
        settings["filament_density"] = serde_json::json!(densities);
        settings["filament_diameter"] = serde_json::json!(["1.75", "1.75", "1.75", "1.75"]);
    }
    // Every plate type carries the same bed temperature, so the slicer's bed choice cannot
    // bypass the reconciled value.
    settings["curr_bed_type"] = BED_TYPE.into();
    for key in PLATE_TEMP_KEYS {
        settings[key] = bed_str.as_str().into();
        settings[format!("{key}_initial_layer")] = bed_str.as_str().into();
    }
    settings["nozzle_temperature_initial_layer"] = settings["nozzle_temperature"].clone();
    if laws.zero_scar_support_extruder.is_some() {
        settings["support_interface_spacing"] = "0".into();
        settings["support_bottom_interface_spacing"] = "0".into();
    }
    if doc.zero_prime_tower {
        settings["flush_into_infill"] = "1".into();
        settings["flush_into_support"] = "1".into();
    }
    settings.to_string()
}
