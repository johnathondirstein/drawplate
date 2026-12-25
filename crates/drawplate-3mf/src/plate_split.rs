#![forbid(unsafe_code)]

//! Thermodynamic Layer-1 bed-temperature compatibility analyzer and 1-click `.3mf` plate splitter.
//!
//! Solves the multi-material Textured PEI impossibility problem discovered on live Snapmaker U1
//! hardware (e.g., PETG-CF [70..85 C] and TPU [40..65 C] have an empty intersection, so no single
//! heated bed setpoint can simultaneously hold narrow PETG-CF footprints and avoid softening TPU).
//!
//! Uses exact greedy interval stabbing (minimum clique cover of intervals on the real line) to
//! partition multi-object `.3mf` build plates into the minimum number of thermally compatible,
//! self-contained Snapmaker U1 `.3mf` archives.

use crate::bambu_transpiler::holds_bambu_command;
use crate::bambu_xml::{ModelScan, attr, map_height_range_slots, parse_project_layout, scan_model};
use crate::project_settings::{
    PLATE_TEMP_KEYS, SettingChange, apply_interface_floors, describe_changes, holds_bambu_gcode,
    keeps_own_gcode, number, read_project_settings_checked, replace_stale_presets,
    setting_changes, strip_foreign_fixed_line_widths, support_contacts,
};
use crate::zip::{inspect_3mf_zip_binary, write_pkzip_stored_bytes};
use drawplate_contracts::{FilamentKind, TranspiledSlotMapping};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const HEIGHT_RANGES: &str = "Metadata/layer_config_ranges.xml";
const LAYER_GCODE: &str = "Metadata/custom_gcode_per_layer.xml";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitPlateSummary {
    pub plate_index: usize,
    pub label: String,
    pub recommended_bed_temp_c: u16,
    pub bed_window_c: [u16; 2],
    pub heads_used: Vec<u8>,
    pub polymers_used: Vec<String>,
    pub object_count: usize,
    pub object_names: Vec<String>,
    pub enable_prime_tower: bool,
    pub primary_head: u8,
    pub arachne_and_brim_applied: bool,
    /// One bed temperature holds and does not soften every model polymer on this plate.
    pub compatible: bool,
    /// The bed window is inverted and splitting by object cannot fix it.
    pub unresolved: bool,
    /// Every project setting this plate's file adds, removes or rewrites.
    #[serde(default)]
    pub changed_settings: Vec<SettingChange>,
}

#[derive(Debug, Clone)]
pub struct SplitPlateArchive {
    pub summary: SplitPlateSummary,
    pub output_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlateSplitReport {
    pub total_objects: usize,
    pub source_window_feasible: bool,
    pub source_required_min_c: u16,
    pub source_allowed_max_c: u16,
    pub needs_split: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internally_conflicting_objects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_part_extruder_leaks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub plates: Vec<SplitPlateSummary>,
}

#[derive(Debug, Clone)]
pub struct PlateSplitResult {
    pub report: PlateSplitReport,
    pub archives: Vec<SplitPlateArchive>,
}

#[derive(Debug, Clone)]
struct BuildItemInfo {
    order: usize,
    object_id: String,
    name: String,
    raw_item_tag: String,
    heads: Vec<u8>, // 1-based 1..=4
    polymers: Vec<FilamentKind>,
    window_lo: u16,
    window_hi: u16,
    internally_conflicting: bool,
}

fn find_tag_spans(xml: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel_start) = xml[pos..].find('<') else {
            break;
        };
        let start = pos + rel_start;
        let tail = &xml[start..];
        if tail.starts_with("<!--") {
            let Some(end) = tail.find("-->") else { break };
            pos = start + end + 3;
            continue;
        }
        if tail.starts_with("<![CDATA[") {
            let Some(end) = tail.find("]]>") else { break };
            pos = start + end + 3;
            continue;
        }
        if tail.starts_with("<?") {
            let Some(end) = tail.find("?>") else { break };
            pos = start + end + 2;
            continue;
        }
        let mut quote: Option<u8> = None;
        let mut found_end = None;
        for (i, &b) in tail.as_bytes().iter().enumerate().skip(1) {
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                found_end = Some(start + i + 1);
                break;
            }
        }
        let Some(end) = found_end else { break };
        spans.push((start, end));
        pos = end;
    }
    spans
}

fn local_tag_name(tag: &str) -> &str {
    let body = tag.trim_start_matches('<').trim_start_matches('/');
    let end = body
        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .unwrap_or(body.len());
    body[..end].rsplit(':').next().unwrap_or("")
}

fn parse_object_names_from_settings(settings_xml: &str) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    let mut cur_obj: Option<String> = None;
    let mut in_part = false;
    for (s, e) in find_tag_spans(settings_xml) {
        let tag = &settings_xml[s..e];
        let is_end = tag.starts_with("</");
        let is_self = !is_end && tag.ends_with("/>");
        match local_tag_name(tag) {
            "object" => {
                if !is_end && !is_self {
                    cur_obj = attr(tag, "id").map(ToOwned::to_owned);
                    in_part = false;
                } else if is_end {
                    cur_obj = None;
                    in_part = false;
                }
            }
            "part" => {
                if !is_end && !is_self {
                    in_part = true;
                } else if is_end {
                    in_part = false;
                }
            }
            "metadata" if !is_end && !in_part => {
                if attr(tag, "key") == Some("name")
                    && let (Some(id), Some(val)) = (cur_obj.as_ref(), attr(tag, "value"))
                {
                    names.insert(id.clone(), val.to_owned());
                }
            }
            _ => {}
        }
    }
    names
}

fn parse_child_part_extruder_leaks(settings_xml: &str) -> Vec<String> {
    let mut leaks = Vec::new();
    let mut cur_obj_id: Option<String> = None;
    let mut cur_obj_name: Option<String> = None;
    let mut cur_obj_ext: Option<usize> = None;
    let mut in_part = false;
    let mut part_is_non_printing = false;
    let mut cur_part_name: Option<String> = None;
    let mut cur_part_ext: Option<usize> = None;
    let mut pending_parts: Vec<(String, usize)> = Vec::new();

    for (s, e) in find_tag_spans(settings_xml) {
        let tag = &settings_xml[s..e];
        let is_end = tag.starts_with("</");
        let is_self = !is_end && tag.ends_with("/>");
        match local_tag_name(tag) {
            "object" => {
                if !is_end && !is_self {
                    cur_obj_id = attr(tag, "id").map(ToOwned::to_owned);
                    cur_obj_name = None;
                    cur_obj_ext = None;
                    in_part = false;
                    pending_parts.clear();
                } else if is_end {
                    if let (Some(obj_id), Some(obj_ext)) = (cur_obj_id.as_deref(), cur_obj_ext) {
                        let obj_label = cur_obj_name.as_deref().unwrap_or(obj_id);
                        for (part_label, part_ext) in &pending_parts {
                            if *part_ext != obj_ext {
                                leaks.push(format!(
                                    "CHILD_PART_EXTRUDER_LEAK: object '{obj_label}' (id={obj_id}) declares Head {obj_ext}, but child part '{part_label}' overrides to Head {part_ext}."
                                ));
                            }
                        }
                    }
                    cur_obj_id = None;
                    cur_obj_name = None;
                    cur_obj_ext = None;
                    in_part = false;
                    pending_parts.clear();
                }
            }
            "part" => {
                if !is_end && !is_self {
                    in_part = true;
                    part_is_non_printing = matches!(
                        attr(tag, "subtype").unwrap_or("normal_part"),
                        "negative_part" | "support_blocker" | "support_enforcer"
                    );
                    cur_part_name = attr(tag, "id").map(|id| format!("part_{id}"));
                    cur_part_ext = None;
                } else if is_end {
                    if !part_is_non_printing && let Some(p_ext) = cur_part_ext {
                        pending_parts.push((
                            cur_part_name
                                .clone()
                                .unwrap_or_else(|| "unnamed_part".to_owned()),
                            p_ext,
                        ));
                    }
                    in_part = false;
                    part_is_non_printing = false;
                    cur_part_name = None;
                    cur_part_ext = None;
                }
            }
            "metadata" if !is_end => {
                let key = attr(tag, "key");
                let val = attr(tag, "value");
                if in_part {
                    if key == Some("name")
                        && let Some(v) = val
                    {
                        cur_part_name = Some(v.to_owned());
                    } else if key == Some("extruder")
                        && let Some(ext) = val.and_then(|v| v.trim().parse::<usize>().ok())
                        && (1..=4).contains(&ext)
                    {
                        cur_part_ext = Some(ext);
                    }
                } else if cur_obj_id.is_some() {
                    if key == Some("name")
                        && let Some(v) = val
                    {
                        cur_obj_name = Some(v.to_owned());
                    } else if key == Some("extruder")
                        && let Some(ext) = val.and_then(|v| v.trim().parse::<usize>().ok())
                        && (1..=4).contains(&ext)
                    {
                        cur_obj_ext = Some(ext);
                    }
                }
            }
            _ => {}
        }
    }
    leaks
}

struct ParsedModelStructure {
    obj_names: BTreeMap<String, String>,
    obj_children: BTreeMap<String, Vec<String>>,
    items: Vec<(String, String)>,
    build_inner: Option<(usize, usize)>,
}

fn parse_model_structure(model_xml: &str) -> ParsedModelStructure {
    let mut obj_names = BTreeMap::new();
    let mut obj_children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut items = Vec::new();
    let mut build_inner: Option<(usize, usize)> = None;
    let mut build_open_end: Option<usize> = None;
    let mut cur_obj: Option<String> = None;
    let mut open_item: Option<(String, usize)> = None;
    let mut in_build = false;

    for (s, e) in find_tag_spans(model_xml) {
        let tag = &model_xml[s..e];
        let is_end = tag.starts_with("</");
        let is_self = !is_end && tag.ends_with("/>");
        match local_tag_name(tag) {
            "object" => {
                if !is_end {
                    if let Some(id) = attr(tag, "id") {
                        if let Some(name) = attr(tag, "name") {
                            obj_names.insert(id.to_owned(), name.to_owned());
                        }
                        if !is_self {
                            cur_obj = Some(id.to_owned());
                        }
                    }
                } else {
                    cur_obj = None;
                }
            }
            "component" if !is_end => {
                if let (Some(parent), Some(child_id)) = (cur_obj.as_ref(), attr(tag, "objectid")) {
                    // Only track same-file component references for pruning closure.
                    if attr(tag, "path").is_none() {
                        obj_children
                            .entry(parent.clone())
                            .or_default()
                            .push(child_id.to_owned());
                    }
                }
            }
            "build" => {
                if !is_end && !is_self {
                    in_build = true;
                    build_open_end = Some(e);
                } else if is_end {
                    if let Some(open_end) = build_open_end {
                        build_inner = Some((open_end, s));
                    }
                    in_build = false;
                }
            }
            "item" if in_build => {
                if !is_end {
                    if let Some(id) = attr(tag, "objectid") {
                        if is_self {
                            items.push((id.to_owned(), tag.to_owned()));
                        } else {
                            open_item = Some((id.to_owned(), s));
                        }
                    }
                } else if let Some((id, start)) = open_item.take() {
                    items.push((id, model_xml[start..e].to_owned()));
                }
            }
            _ => {}
        }
    }
    ParsedModelStructure {
        obj_names,
        obj_children,
        items,
        build_inner,
    }
}

fn filter_model_xml(
    model_xml: &str,
    kept_item_tags: &[String],
    kept_object_ids: &BTreeSet<String>,
    new_title: &str,
    build_inner: Option<(usize, usize)>,
) -> String {
    // 1. Collect byte spans of <object id="...">...</object> to remove.
    let mut remove_ranges: Vec<(usize, usize)> = Vec::new();
    let mut skip_start: Option<usize> = None;
    let mut depth = 0usize;
    for (s, e) in find_tag_spans(model_xml) {
        let tag = &model_xml[s..e];
        let is_end = tag.starts_with("</");
        let is_self = !is_end && tag.ends_with("/>");
        if local_tag_name(tag) == "object" {
            if !is_end {
                if depth == 0 {
                    let keep = attr(tag, "id").is_some_and(|id| kept_object_ids.contains(id));
                    if !keep {
                        if is_self {
                            remove_ranges.push((s, e));
                        } else {
                            skip_start = Some(s);
                            depth = 1;
                        }
                    }
                } else if !is_self {
                    depth += 1;
                }
            } else if depth > 0 {
                depth -= 1;
                if depth == 0
                    && let Some(start) = skip_start.take()
                {
                    remove_ranges.push((start, e));
                }
            }
        }
    }

    // Build replacement edits as sorted non-overlapping (start, end, replacement).
    let mut edits: Vec<(usize, usize, String)> = remove_ranges
        .into_iter()
        .map(|(s, e)| (s, e, String::new()))
        .collect();

    if let Some((b_start, b_end)) = build_inner {
        let mut replacement = String::from("\n");
        for item_tag in kept_item_tags {
            replacement.push_str("    ");
            replacement.push_str(item_tag);
            replacement.push('\n');
        }
        replacement.push_str("  ");
        edits.push((b_start, b_end, replacement));
    }

    // Update <metadata name="Title">...</metadata> if present.
    let title_marker = r#"<metadata name="Title">"#;
    if let Some(t_start) = model_xml.find(title_marker) {
        let val_start = t_start + title_marker.len();
        if let Some(rel_end) = model_xml[val_start..].find("</metadata>") {
            edits.push((val_start, val_start + rel_end, crate::escape_xml(new_title)));
        }
    }

    edits.sort_by_key(|(s, _, _)| *s);
    let mut out = String::with_capacity(model_xml.len());
    let mut cursor = 0usize;
    for (s, e, rep) in edits {
        if s < cursor {
            continue;
        }
        out.push_str(&model_xml[cursor..s]);
        out.push_str(&rep);
        cursor = e;
    }
    out.push_str(&model_xml[cursor..]);
    out
}

fn filter_model_settings_xml(settings_xml: &str, kept_top_ids: &BTreeSet<String>) -> String {
    let mut remove_ranges: Vec<(usize, usize)> = Vec::new();
    let mut skip_start: Option<usize> = None;
    let mut obj_depth = 0usize;
    let mut in_plate = false;
    let mut plate_start: Option<usize> = None;

    for (s, e) in find_tag_spans(settings_xml) {
        let tag = &settings_xml[s..e];
        let is_end = tag.starts_with("</");
        let is_self = !is_end && tag.ends_with("/>");
        match local_tag_name(tag) {
            "object" if !in_plate => {
                if !is_end {
                    if obj_depth == 0 {
                        let keep = attr(tag, "id").is_some_and(|id| kept_top_ids.contains(id));
                        if !keep {
                            if is_self {
                                remove_ranges.push((s, e));
                            } else {
                                skip_start = Some(s);
                                obj_depth = 1;
                            }
                        }
                    } else if !is_self {
                        obj_depth += 1;
                    }
                } else if obj_depth > 0 {
                    obj_depth -= 1;
                    if obj_depth == 0
                        && let Some(start) = skip_start.take()
                    {
                        remove_ranges.push((start, e));
                    }
                }
            }
            "plate" => {
                // Drop stale multi-plate instance mappings so Orca reads the clean <build> list.
                if !is_end {
                    if is_self {
                        remove_ranges.push((s, e));
                    } else {
                        in_plate = true;
                        plate_start = Some(s);
                    }
                } else if in_plate {
                    in_plate = false;
                    if let Some(start) = plate_start.take() {
                        remove_ranges.push((start, e));
                    }
                }
            }
            _ => {}
        }
    }

    remove_ranges.sort_by_key(|(s, _)| *s);
    let mut out = String::with_capacity(settings_xml.len());
    let mut cursor = 0usize;
    for (s, e) in remove_ranges {
        if s < cursor {
            continue;
        }
        out.push_str(&settings_xml[cursor..s]);
        cursor = e;
    }
    out.push_str(&settings_xml[cursor..]);
    out
}

/// The model names the machine. A preset is the owner's own label, so it only stands in for a
/// missing model. Settings that name no printer count as a U1's. Either way, G-code with Bambu
/// commands is not a U1's: the same rule [`keeps_own_gcode`] applies when converting.
fn names_u1(ps: &Map<String, Value>) -> bool {
    let name = |key: &str| {
        ps.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    };
    match name("printer_model").or_else(|| name("printer_settings_id")) {
        Some(_) => keeps_own_gcode(ps),
        None => !holds_bambu_gcode(ps),
    }
}

/// The splitter keeps every slot on the head with the same number.
fn same_heads(polymers: [FilamentKind; 4]) -> [TranspiledSlotMapping; 4] {
    std::array::from_fn(|i| TranspiledSlotMapping {
        source_slot: i as u8 + 1,
        source_material: polymers[i].slicer_label().to_owned(),
        source_hex: String::new(),
        assigned_toolhead: i as u8,
        u1_material: polymers[i].slicer_label().to_owned(),
        u1_hex: String::new(),
        delta_e00: 0.0,
        z_range_mm: [0.0; 2],
        docked_reload_at_z_mm: None,
    })
}

fn build_split_project_settings(
    mut ps: Map<String, Value>,
    polymers: [FilamentKind; 4],
    nozzle_mm: f64,
    bed_temp_c: u16,
    primary_head: u8,
    enable_prime_tower: bool,
    apply_arachne_and_brim: bool,
) -> Map<String, Value> {
    let nozzle_um = (nozzle_mm * 1000.0).round() as i64;
    let str_arr = |items: [String; 4]| Value::Array(items.into_iter().map(Value::String).collect());
    let text = |s: &str| Value::String(s.to_owned());

    if !names_u1(&ps) {
        crate::project_settings::claim_u1_printer(&mut ps, nozzle_um, false);
    } else if strip_foreign_fixed_line_widths(&mut ps, nozzle_mm) {
        crate::project_settings::claim_u1_printer(&mut ps, nozzle_um, true);
    }
    ps.insert("printer_model".into(), text("Snapmaker U1"));
    ps.insert("gcode_flavor".into(), text("klipper"));
    ps.insert("toolchanger_mode".into(), text("snapswap_4head"));
    ps.insert("curr_bed_type".into(), text("Textured PEI Plate"));
    ps.insert(
        "nozzle_diameter".into(),
        str_arr(std::array::from_fn(|_| format!("{nozzle_mm:.2}"))),
    );
    let source_caps = ps
        .get("filament_max_volumetric_speed")
        .cloned()
        .unwrap_or_default();
    let source_types = ps.get("filament_type").cloned().unwrap_or_default();
    let matched: [bool; 4] = std::array::from_fn(|i| {
        source_types[i]
            .as_str()
            .and_then(crate::bambu_color::try_parse_filament_kind)
            == Some(polymers[i])
    });
    let donors_match = matched.iter().all(|&m| m);
    // A preset made for the polymer that was swapped out says nothing about the new one.
    let stale: [bool; 4] = matched.map(|m| !m);
    replace_stale_presets(&mut ps, polymers, stale);
    for key in ["inherits_group", "different_settings_to_system"] {
        // Laid out as [process, four filaments, printer].
        match ps.get_mut(key) {
            Some(Value::Array(groups)) if groups.len() == 6 => {
                for (group, stale) in groups.iter_mut().skip(1).zip(stale) {
                    if stale {
                        *group = text("");
                    }
                }
            }
            Some(_) => {
                ps.remove(key);
            }
            None => {}
        }
    }
    let preset_ids = ps.get("filament_settings_id").cloned().unwrap_or_default();
    crate::project_settings::sanitize_pressure_advance(&mut ps, polymers, donors_match);
    ps.insert(
        "filament_type".into(),
        str_arr(polymers.map(|k| k.slicer_label().to_owned())),
    );
    ps.insert(
        "filament_density".into(),
        str_arr(polymers.map(|k| format!("{:.2}", k.density_g_cm3()))),
    );
    let single_filament_source = source_types.as_array().is_some_and(|a| a.len() == 1);
    ps.insert(
        "filament_max_volumetric_speed".into(),
        str_arr(std::array::from_fn(|i| {
            let k = polymers[i];
            let own_type = source_types[i].as_str().filter(|_| matched[i]);
            let mut cap = [preset_ids[i].as_str(), own_type]
                .into_iter()
                .flatten()
                .find_map(|name| k.named_preset_flow_limit(name, nozzle_um))
                .unwrap_or_else(|| k.max_safe_flow_mm3_s(nozzle_um));
            if k == FilamentKind::PETGCF && nozzle_um >= 550 {
                // Empirical 0.6 mm hardened-steel Arachne safety cap (avoids 16.4 mm^3/s spikes).
                cap = cap.min(12.0);
            }
            // One project-wide limit holds across heads unless the source had only a single slot
            // whose polymer was swapped out; per-slot limits apply only when the slot polymer matches.
            let source = match source_caps.as_array().map(Vec::as_slice) {
                Some([one]) if !single_filament_source || matched[i] => Some(one),
                Some(many) if matched[i] => many.get(i),
                Some(_) => None,
                None => Some(&source_caps),
            };
            if let Some(lower) = source.and_then(number).filter(|v| *v > 0.0) {
                cap = cap.min(lower);
            }
            format!("{cap}")
        })),
    );
    for key in ["nozzle_temperature", "nozzle_temperature_initial_layer"] {
        let temps = str_arr(std::array::from_fn(|i| {
            let kind = polymers[i];
            let (lo, hi) = kind.nozzle_range_c();
            let donor = ps.get(key).map(|v| if v.is_array() { &v[i] } else { v });
            donor
                .and_then(number)
                .filter(|t| matched[i] && (f64::from(lo)..=f64::from(hi)).contains(t))
                .unwrap_or_else(|| f64::from(kind.nozzle_nominal_c()))
                .to_string()
        }));
        ps.insert(key.into(), temps);
    }
    let bed_arr = str_arr(std::array::from_fn(|_| bed_temp_c.to_string()));
    for key in PLATE_TEMP_KEYS {
        ps.insert(key.to_owned(), bed_arr.clone());
        ps.insert(format!("{key}_initial_layer"), bed_arr.clone());
    }
    let tower_head = primary_head.clamp(1, 4).to_string();
    ps.insert(
        "enable_prime_tower".into(),
        text(if enable_prime_tower { "1" } else { "0" }),
    );
    ps.insert("wipe_tower_filament".into(), text(&tower_head));
    ps.insert("prime_tower_wall_extruder".into(), text(&tower_head));
    ps.insert("wipe_tower_no_sparse_layers".into(), text("0"));
    ps.remove("prime_tower_wall_type");
    ps.insert("wipe_tower_wall_type".into(), text("rib"));
    if enable_prime_tower {
        crate::project_settings::ensure_tower_brim(&mut ps);
    }
    ps.insert("ooze_prevention".into(), text("1"));
    ps.insert(
        "idle_temperature".into(),
        str_arr(polymers.map(|k| {
            let standby = (i32::from(k.nozzle_nominal_c()) + i32::from(k.standby_drop_delta_c()))
                .clamp(120, 240);
            standby.to_string()
        })),
    );
    // Always enforce Textured PEI Layer-1 adhesion & zero elephant-foot across ALL polymers.
    ps.insert("wall_generator".into(), text("arachne"));
    ps.insert("elefant_foot_compensation".into(), text("0"));
    ps.insert(
        "initial_layer_line_width".into(),
        text(if nozzle_um >= 550 { "0.72" } else { "0.50" }),
    );
    ps.insert(
        "initial_layer_print_height".into(),
        text(if nozzle_um >= 550 { "0.28" } else { "0.20" }),
    );
    ps.insert("initial_layer_speed".into(), text("20"));
    if apply_arachne_and_brim {
        ps.insert("brim_type".into(), text("outer_only"));
        ps.insert("brim_width".into(), text("4"));
        ps.insert("brim_object_gap".into(), text("0.06"));
    }

    ps
}

/// Resolve support selectors once per object. A selector of 0 follows the model.
fn support_heads(
    project: &Value,
    settings_xml: Option<&str>,
    top_ids: &BTreeSet<String>,
) -> Result<BTreeMap<String, BTreeSet<u8>>, String> {
    const KEYS: [&str; 3] = [
        "enable_support",
        "support_filament",
        "support_interface_filament",
    ];
    let project_value = |key: &str| {
        project
            .get(key)
            .map(|v| v.as_str().map_or_else(|| v.to_string(), ToOwned::to_owned))
    };
    let defaults = KEYS.map(project_value);

    let mut objects: BTreeMap<&str, [Option<String>; 3]> = top_ids
        .iter()
        .map(|id| (id.as_str(), defaults.clone()))
        .collect();
    let mut current: Option<&str> = None;
    let mut in_part = false;
    let xml = settings_xml.unwrap_or("");
    for (s, e) in find_tag_spans(xml) {
        let tag = &xml[s..e];
        let opens = !tag.starts_with("</") && !tag.ends_with("/>");
        match local_tag_name(tag) {
            "object" => {
                current = if opens { attr(tag, "id") } else { None };
                in_part = false;
            }
            "part" => in_part = opens,
            "metadata" if !in_part => {
                if let Some(slot) =
                    attr(tag, "key").and_then(|key| KEYS.iter().position(|k| *k == key))
                    && let Some(object) = current.and_then(|id| objects.get_mut(id))
                    && let Some(value) = attr(tag, "value")
                {
                    object[slot] = Some(value.to_owned());
                }
            }
            _ => {}
        }
    }

    objects
        .into_iter()
        .map(|(id, [on, body, interface])| {
            let mut heads = BTreeSet::new();
            if on
                .as_deref()
                .is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true"))
            {
                for raw in [body, interface].into_iter().flatten() {
                    let head = raw
                        .trim()
                        .parse::<u8>()
                        .ok()
                        .filter(|&h| h <= 4)
                        .ok_or_else(|| format!("Invalid U1 support filament slot '{raw}'."))?;
                    if head > 0 {
                        heads.insert(head);
                    }
                }
            }
            Ok((id.to_owned(), heads))
        })
        .collect()
}

fn collect_transitive_objects(
    roots: &[String],
    children: &BTreeMap<String, Vec<String>>,
) -> BTreeSet<String> {
    let mut kept = BTreeSet::new();
    let mut stack: Vec<String> = roots.to_vec();
    while let Some(id) = stack.pop() {
        if kept.insert(id.clone())
            && let Some(kids) = children.get(&id)
        {
            stack.extend(kids.iter().cloned());
        }
    }
    kept
}

// A component may live in a different .model file with overlapping object IDs.
fn object_paint_slots<'a>(
    scans: &'a BTreeMap<String, ModelScan>,
    root: &'a str,
    object: &'a str,
) -> BTreeSet<usize> {
    let mut slots = BTreeSet::new();
    let mut pending = vec![(root, object)];
    let mut seen = BTreeSet::new();
    while let Some((path, id)) = pending.pop() {
        if !seen.insert((path, id)) {
            continue;
        }
        let Some(scan) = scans.get(path) else {
            continue;
        };
        if let Some(paint) = scan.object_paint.get(id) {
            slots.extend(paint);
        }
        if let Some(children) = scan.components.get(id) {
            for (file, child) in children {
                pending.push((file.as_deref().unwrap_or(path), child));
            }
        }
    }
    slots
}

fn height_range_slots(xml: &str) -> BTreeMap<String, BTreeSet<usize>> {
    let mut result = BTreeMap::new();
    let mut object = None;
    for (s, e) in find_tag_spans(xml) {
        let tag = &xml[s..e];
        if local_tag_name(tag) != "object" {
            continue;
        }
        if !tag.starts_with("</") {
            object = attr(tag, "id").map(|id| (id, e));
        } else if let Some((id, start)) = object.take() {
            let slots = result.entry(id.to_owned()).or_insert_with(BTreeSet::new);
            map_height_range_slots(&xml[start..s], |slot| {
                slots.insert(slot);
                slot
            });
        }
    }
    result
}

/// Use the project nozzle when the caller has not supplied an override. Foreign fixed-mm line
/// widths are stripped during split settings synthesis so 0.4 mm MakerWorld/U1 projects split
/// cleanly for a 0.6 mm U1.
pub fn split_nozzle_mm(bytes: &[u8], requested: Option<f64>) -> Result<f64, String> {
    let project = read_project_settings_checked(bytes)?;
    if let Some(mm) = requested {
        return validate_nozzle(mm);
    }
    let Some(project) = project else {
        return Ok(0.6);
    };
    let Some(nozzles) = project.get("nozzle_diameter") else {
        return Ok(0.6);
    };
    let mut found = None;
    for v in nozzles
        .as_array()
        .map_or(std::slice::from_ref(nozzles), Vec::as_slice)
    {
        let mm = validate_nozzle(number(v).ok_or("Invalid source nozzle diameter.")?)?;
        if found.is_some_and(|prev| prev != mm) {
            return Err("Mixed nozzle diameters cannot be split into a single U1 profile.".into());
        }
        found = Some(mm);
    }
    Ok(found.unwrap_or(0.6))
}

fn validate_nozzle(mm: f64) -> Result<f64, String> {
    [0.4, 0.6]
        .into_iter()
        .find(|d| (mm - d).abs() < 0.01)
        .ok_or_else(|| format!("Unsupported nozzle diameter {mm:.2} mm. Choose 0.40 or 0.60 mm."))
}

/// Detect the 4-head polymer loadout declared inside a `.3mf` archive's
/// `Metadata/project_settings.config` (`filament_type`), falling back per-slot to
/// `[PLA, PETG, PLA, TPU]` when absent or unreadable.
pub fn detect_polymers_from_3mf(input_bytes: &[u8]) -> [FilamentKind; 4] {
    let mut out = [
        FilamentKind::PLA,
        FilamentKind::PETG,
        FilamentKind::PLA,
        FilamentKind::TPU,
    ];
    let Ok(entries) = inspect_3mf_zip_binary(input_bytes) else {
        return out;
    };
    let Some(proj_bytes) = entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Metadata/project_settings.config"))
        .map(|(_, v)| v)
    else {
        return out;
    };
    let Ok(proj_str) = std::str::from_utf8(proj_bytes) else {
        return out;
    };
    let Ok(val) = serde_json::from_str::<Value>(proj_str.trim_start_matches('\u{feff}')) else {
        return out;
    };
    if let Some(arr) = val.get("filament_type").and_then(Value::as_array) {
        for (i, entry) in arr.iter().take(4).enumerate() {
            if let Some(s) = entry.as_str()
                && let Some(kind) = crate::bambu_color::try_parse_filament_kind(s)
            {
                out[i] = kind;
            }
        }
    }
    out
}

/// Analyze a `.3mf` plate's Layer-1 Textured PEI bed-temperature compatibility for the given
/// 4-head polymer loadout and partition it into the minimum number of thermally valid `.3mf` plates.
pub fn split_3mf_by_bed_temp(
    input_bytes: &[u8],
    polymers: [FilamentKind; 4],
    nozzle_mm: f64,
) -> Result<PlateSplitResult, String> {
    let nozzle_mm = validate_nozzle(nozzle_mm)?;
    let mut entries = inspect_3mf_zip_binary(input_bytes)?;
    crate::bambu_transpiler::canonicalize_metadata(&mut entries)?;
    crate::sliced::require_unsliced(entries.keys())?;
    crate::sliced::strip_post_process(&mut entries)?;
    let model_key = entries
        .keys()
        .find(|k| k.eq_ignore_ascii_case("3D/3dmodel.model"))
        .cloned()
        .ok_or_else(|| "Archive is missing 3D/3dmodel.model.".to_owned())?;
    let model_xml = std::str::from_utf8(&entries[&model_key])
        .map_err(|_| "3D/3dmodel.model is not valid UTF-8.".to_owned())?;

    let settings_key = entries
        .keys()
        .find(|k| k.eq_ignore_ascii_case("Metadata/model_settings.config"))
        .cloned();
    let settings_xml = match settings_key.as_ref() {
        Some(k) => Some(
            std::str::from_utf8(&entries[k])
                .map_err(|_| "Metadata/model_settings.config is not valid UTF-8.".to_owned())?,
        ),
        None => None,
    };

    let proj_key = entries
        .keys()
        .find(|k| k.eq_ignore_ascii_case("Metadata/project_settings.config"))
        .cloned();
    let proj_json = match proj_key.as_ref() {
        Some(k) => Some(
            std::str::from_utf8(&entries[k])
                .map_err(|_| "Metadata/project_settings.config is not valid UTF-8.".to_owned())?,
        ),
        None => None,
    };

    let project: Value = proj_json
        .map(|raw| serde_json::from_str(raw.trim_start_matches('\u{feff}')))
        .transpose()
        .map_err(|_| "Invalid project settings.")?
        .unwrap_or_default();
    let validate_slot = |slot: usize| -> Result<(), String> {
        if !(1..=4).contains(&slot) {
            return Err(format!(
                "Filament slot {slot} has no corresponding U1 head."
            ));
        }
        if let Some(name) = project["filament_type"][slot - 1].as_str()
            && crate::bambu_color::try_parse_filament_kind(name).is_none()
        {
            return Err(format!("Unknown material '{name}' in used slot {slot}."));
        }
        Ok(())
    };
    // Support selectors are only active when enabled and do not set the model adhesion floor.
    let layout = settings_xml
        .map(|xml| {
            parse_project_layout(&crate::bambu_xml::drop_setting_overrides(
                xml,
                &["support_filament", "support_interface_filament"],
            ))
        })
        .unwrap_or_default();
    for key in [
        "wall_filament",
        "sparse_infill_filament",
        "solid_infill_filament",
    ] {
        if let Some(slot) = project.get(key).and_then(number).filter(|v| *v > 0.0) {
            validate_slot(slot as usize)?;
        }
    }
    let mut scans = BTreeMap::new();
    for (path, data) in &entries {
        if path.to_ascii_lowercase().ends_with(".model") {
            let model = std::str::from_utf8(data).map_err(|_| "Invalid model XML.")?;
            let scan = scan_model(model)?;
            for &slot in &scan.paint_slots {
                validate_slot(slot)?;
            }
            scans.insert(crate::mesh3mf::normalize_model_path(path), scan);
        }
    }
    let ranges = entries
        .iter()
        .find(|(path, _)| path.eq_ignore_ascii_case(HEIGHT_RANGES))
        .map(|(_, data)| std::str::from_utf8(data).map_err(|_| "Invalid layer range XML."))
        .transpose()?;
    let range_slots = ranges.map(height_range_slots).unwrap_or_default();
    let settings_names = settings_xml
        .map(parse_object_names_from_settings)
        .unwrap_or_default();
    let child_part_extruder_leaks = settings_xml
        .map(parse_child_part_extruder_leaks)
        .unwrap_or_default();
    let ParsedModelStructure {
        obj_names: model_names,
        obj_children,
        items: raw_items,
        build_inner,
    } = parse_model_structure(model_xml);

    if raw_items.is_empty() {
        return Err(
            "3D/3dmodel.model has no <build><item> objects to analyze or split.".to_owned(),
        );
    }

    let ids = raw_items.iter().map(|(id, _)| id.clone()).collect();
    let support_by_object = support_heads(&project, settings_xml, &ids)?;
    let root = crate::mesh3mf::normalize_model_path(&model_key);
    let mut items: Vec<BuildItemInfo> = Vec::with_capacity(raw_items.len());
    for (order, (object_id, raw_item_tag)) in raw_items.into_iter().enumerate() {
        let mut head_set: BTreeSet<u8> = BTreeSet::new();
        if let Some(slots) = layout.objects.get(&object_id) {
            for &s in slots {
                validate_slot(s)?;
                head_set.insert(s as u8);
            }
        }
        if head_set.is_empty() {
            head_set.insert(1);
        }
        let mut extra = object_paint_slots(&scans, &root, &object_id);
        if let Some(slots) = range_slots.get(&object_id) {
            extra.extend(slots);
        }
        for slot in extra {
            validate_slot(slot)?;
            head_set.insert(slot as u8);
        }
        let heads: Vec<u8> = head_set.into_iter().collect();

        let mut poly_set: BTreeSet<FilamentKind> = BTreeSet::new();
        let mut lo = 0u16;
        let mut hi = 100u16;
        for &h in &heads {
            let kind = polymers[(h - 1) as usize];
            poly_set.insert(kind);
            let (k_lo, k_hi) = kind.bed_window_c();
            lo = lo.max(k_lo);
            hi = hi.min(k_hi.min(100));
        }
        for &slot in &support_by_object[&object_id] {
            validate_slot(usize::from(slot))?;
            hi = hi.min(polymers[usize::from(slot - 1)].bed_softening_ceiling_c());
        }
        let name = settings_names
            .get(&object_id)
            .or_else(|| model_names.get(&object_id))
            .cloned()
            .unwrap_or_else(|| format!("object_{object_id}"));
        items.push(BuildItemInfo {
            order,
            object_id,
            name,
            raw_item_tag,
            heads,
            polymers: poly_set.into_iter().collect(),
            window_lo: lo,
            window_hi: hi,
            internally_conflicting: lo > hi,
        });
    }

    let total_objects = items.len();
    let mut source_req_min = 0u16;
    let mut source_allow_max = 100u16;
    let mut internally_conflicting_objects = Vec::new();
    for item in &items {
        source_req_min = source_req_min.max(item.window_lo);
        source_allow_max = source_allow_max.min(item.window_hi);
        if item.internally_conflicting {
            internally_conflicting_objects.push(item.name.clone());
        }
    }
    let source_window_feasible =
        source_req_min <= source_allow_max && internally_conflicting_objects.is_empty();

    // Greedy interval-stabbing partition on compatible objects (optimal minimum clique cover).
    let mut compatible: Vec<BuildItemInfo> = items
        .iter()
        .filter(|i| !i.internally_conflicting)
        .cloned()
        .collect();
    compatible.sort_by_key(|i| (i.window_hi, i.window_lo, i.order));

    let mut groups: Vec<Vec<BuildItemInfo>> = Vec::new();
    let mut remaining = compatible;
    while !remaining.is_empty() {
        let stab_hi = remaining[0].window_hi;
        let mut group = Vec::new();
        let mut next_remaining = Vec::new();
        for item in remaining {
            if item.window_lo <= stab_hi {
                group.push(item);
            } else {
                next_remaining.push(item);
            }
        }
        group.sort_by_key(|i| i.order);
        groups.push(group);
        remaining = next_remaining;
    }

    // Internally conflicting single objects cannot be split by object boundaries; isolate them
    // into a separate group so nothing is dropped and the conflict stays explicit.
    let conflicting_items: Vec<BuildItemInfo> = items
        .iter()
        .filter(|i| i.internally_conflicting)
        .cloned()
        .collect();
    if !conflicting_items.is_empty() {
        groups.push(conflicting_items);
    }

    // Order higher-temperature structural plates first (e.g., 75 C PETG-CF/PETG -> Plate 1,
    // 50 C TPU -> Plate 2) for natural operator workflow.
    let group_bed_temp = |g: &[BuildItemInfo]| -> (u16, u16, u16) {
        let g_lo = g.iter().map(|i| i.window_lo).max().unwrap_or(50);
        let g_hi = g.iter().map(|i| i.window_hi).min().unwrap_or(65);
        let max_target = g
            .iter()
            .flat_map(|i| i.polymers.iter())
            .map(|p| p.bed_target_c())
            .max()
            .unwrap_or(60);
        let rec = if g_lo <= g_hi {
            max_target.clamp(g_lo, g_hi)
        } else {
            g_hi
        };
        (rec, g_lo, g_hi)
    };
    groups.sort_by(|a, b| {
        let (ta, _, _) = group_bed_temp(a);
        let (tb, _, _) = group_bed_temp(b);
        tb.cmp(&ta)
    });

    let repartitioned = groups.len() > 1;
    let needs_split = repartitioned || !source_window_feasible;
    let mut warnings = Vec::new();
    if repartitioned
        && entries
            .keys()
            .any(|path| path.eq_ignore_ascii_case(LAYER_GCODE))
    {
        warnings.push(
            "Splitting the plate removed hardware insert pauses and other layer commands from custom_gcode_per_layer.xml. You must reassign them on each plate before printing.".into(),
        );
    }
    let conflict_summary = if !source_window_feasible {
        let mut poly_windows: BTreeMap<String, (u16, u16)> = BTreeMap::new();
        for item in &items {
            for &p in &item.polymers {
                let (lo, hi) = p.bed_window_c();
                poly_windows.insert(p.slicer_label().to_owned(), (lo, hi.min(100)));
            }
        }
        let desc: Vec<String> = poly_windows
            .iter()
            .map(|(name, (lo, hi))| format!("{name} ({lo} to {hi} C)"))
            .collect();
        let unresolved = groups
            .iter()
            .filter(|g| {
                let (_, lo, hi) = group_bed_temp(g);
                lo > hi
            })
            .count();
        let outcome = if unresolved == 0 {
            format!("Split into {} compatible plate(s).", groups.len())
        } else {
            format!(
                "{} compatible plate(s) and {unresolved} unresolved plate(s). An unresolved plate holds objects that mix these polymers, so no single bed temperature suits it. Change those materials or separate their parts.",
                groups.len() - unresolved
            )
        };
        Some(format!(
            "Disjoint Textured PEI bed windows ({}): required floor {} C > softening limit {} C. {outcome}",
            desc.join(" vs "),
            source_req_min,
            source_allow_max,
        ))
    } else {
        None
    };

    let mut archives = Vec::with_capacity(groups.len());
    let mut summaries = Vec::with_capacity(groups.len());

    for (idx, group) in groups.into_iter().enumerate() {
        let plate_index = idx + 1;
        let (rec_bed, g_lo, g_hi) = group_bed_temp(&group);

        let mut head_counts: BTreeMap<u8, usize> = BTreeMap::new();
        let mut poly_set: BTreeSet<String> = BTreeSet::new();
        let mut has_petg = false;
        let mut top_ids: BTreeSet<String> = BTreeSet::new();
        let mut top_id_list: Vec<String> = Vec::new();
        let mut item_tags: Vec<String> = Vec::new();
        let mut object_names: Vec<String> = Vec::new();

        for item in &group {
            top_ids.insert(item.object_id.clone());
            top_id_list.push(item.object_id.clone());
            item_tags.push(item.raw_item_tag.clone());
            object_names.push(item.name.clone());
            for &h in &item.heads {
                *head_counts.entry(h).or_insert(0) += 1;
            }
            for &p in &item.polymers {
                poly_set.insert(p.slicer_label().to_owned());
                if matches!(p, FilamentKind::PETG | FilamentKind::PETGCF) {
                    has_petg = true;
                }
            }
        }

        // Model parts choose the primary head. Supports also constrain the bed ceiling.
        let primary_head = head_counts
            .iter()
            .max_by_key(|&(&head, &count)| (count, std::cmp::Reverse(head)))
            .map_or(1, |(&head, _)| head);
        // Supports swap heads too, so they count toward the prime tower.
        let mut used: BTreeSet<u8> = head_counts.keys().copied().collect();
        for &head in top_ids.iter().flat_map(|id| &support_by_object[id]) {
            used.insert(head);
            poly_set.insert(polymers[usize::from(head - 1)].slicer_label().to_owned());
        }
        let heads_used: Vec<u8> = used.into_iter().collect();
        let enable_prime_tower = heads_used.len() > 1;
        let polymers_used: Vec<String> = poly_set.into_iter().collect();
        let compatible = g_lo <= g_hi;
        let label = format!(
            "Plate {} ({}{})",
            plate_index,
            polymers_used.join(" + "),
            if compatible {
                format!(" @ {rec_bed} C")
            } else {
                ", no shared bed temperature".to_owned()
            }
        );

        let kept_model_objects = collect_transitive_objects(&top_id_list, &obj_children);
        let filtered_model = filter_model_xml(
            model_xml,
            &item_tags,
            &kept_model_objects,
            &label,
            build_inner,
        );
        let filtered_settings = settings_xml.map(|xml| filter_model_settings_xml(xml, &top_ids));
        let mut updated_proj = build_split_project_settings(
            project.as_object().cloned().unwrap_or_default(),
            polymers,
            nozzle_mm,
            rec_bed,
            primary_head,
            enable_prime_tower,
            has_petg,
        );
        let (_, interfaces) =
            support_contacts(&updated_proj, filtered_settings.as_deref(), primary_head);
        apply_interface_floors(&mut updated_proj, polymers, interfaces);

        let source_settings = project.as_object().cloned().unwrap_or_default();
        let changed_settings = setting_changes(&source_settings, &updated_proj);
        // A project with no settings of its own has nothing that could change under it.
        if changed_settings.iter().any(|c| c.from.is_some()) {
            let (added, rewritten): (Vec<_>, Vec<_>) =
                changed_settings.iter().partition(|c| c.from.is_none());
            let mut note = format!(
                "Plate {plate_index}: split changed {} of your print settings: {}.",
                rewritten.len(),
                describe_changes(rewritten.iter().copied()),
            );
            if !added.is_empty() {
                note.push_str(&format!(
                    " It also added {} setting{}: {}.",
                    added.len(),
                    if added.len() == 1 { "" } else { "s" },
                    describe_changes(added.iter().copied()),
                ));
            }
            warnings.push(note);
        }

        let mut out_files: BTreeMap<String, Vec<u8>> = entries.clone();
        // Repartitioning invalidates plate-level pause targets. Height ranges
        // are object-specific and can safely follow the retained objects.
        out_files.retain(|path, _| {
            !(path.eq_ignore_ascii_case(HEIGHT_RANGES)
                || (repartitioned && path.eq_ignore_ascii_case(LAYER_GCODE)))
        });
        // As convert does for every project: another printer's commands go, wherever they stand.
        for (path, data) in out_files
            .iter_mut()
            .filter(|(path, _)| path.eq_ignore_ascii_case(LAYER_GCODE))
        {
            let xml =
                std::str::from_utf8(data).map_err(|_| format!("'{path}' is not valid UTF-8."))?;
            let note = "Split removed Bambu-only commands from the layer G-code in custom_gcode_per_layer.xml.";
            if holds_bambu_command(xml) && !warnings.iter().any(|w| w == note) {
                warnings.push(note.to_owned());
            }
            *data =
                crate::bambu_xml::sanitize_layer_gcode_xml(xml, &same_heads(polymers)).into_bytes();
        }
        if let Some(xml) = ranges
            && kept_model_objects
                .iter()
                .any(|id| range_slots.contains_key(id))
        {
            let filtered = filter_model_settings_xml(xml, &kept_model_objects);
            out_files.insert(HEIGHT_RANGES.into(), filtered.into_bytes());
        }
        out_files.insert(model_key.clone(), filtered_model.into_bytes());
        if let (Some(k), Some(xml)) = (settings_key.as_ref(), filtered_settings) {
            out_files.insert(k.clone(), xml.into_bytes());
        }
        let target_proj_key = proj_key
            .clone()
            .unwrap_or_else(|| "Metadata/project_settings.config".to_owned());
        out_files.insert(
            target_proj_key,
            serde_json::to_vec_pretty(&updated_proj).map_err(|e| e.to_string())?,
        );

        let zip_pairs: Vec<(&str, &[u8])> = out_files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        let output_bytes = write_pkzip_stored_bytes(&zip_pairs);

        let summary = SplitPlateSummary {
            plate_index,
            label,
            recommended_bed_temp_c: rec_bed,
            bed_window_c: [g_lo, g_hi],
            heads_used,
            polymers_used,
            object_count: group.len(),
            object_names,
            enable_prime_tower,
            primary_head,
            arachne_and_brim_applied: has_petg,
            compatible,
            unresolved: !compatible,
            changed_settings,
        };
        summaries.push(summary.clone());
        archives.push(SplitPlateArchive {
            summary,
            output_bytes,
        });
    }

    Ok(PlateSplitResult {
        report: PlateSplitReport {
            total_objects,
            source_window_feasible,
            source_required_min_c: source_req_min,
            source_allowed_max_c: source_allow_max,
            needs_split,
            conflict_summary,
            internally_conflicting_objects,
            child_part_extruder_leaks,
            warnings,
            plates: summaries,
        },
        archives,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect_3mf_zip;

    fn cube_object(id: usize, name: &str, x0: f64) -> String {
        let x1 = x0 + 15.0;
        format!(
            r#"    <object id="{id}" type="model" name="{name}">
      <mesh>
        <vertices>
          <vertex x="{x0}" y="10" z="0"/><vertex x="{x1}" y="10" z="0"/>
          <vertex x="{x1}" y="25" z="0"/><vertex x="{x0}" y="25" z="0"/>
          <vertex x="{x0}" y="10" z="10"/><vertex x="{x1}" y="10" z="10"/>
          <vertex x="{x1}" y="25" z="10"/><vertex x="{x0}" y="25" z="10"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/>
          <triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
          <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/>
          <triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
          <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/>
          <triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
        </triangles>
      </mesh>
    </object>"#
        )
    }

    fn build_mixed_plate_3mf() -> Vec<u8> {
        let model = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <metadata name="Title">Mixed PETG-CF + PETG + TPU Plate</metadata>
  <resources>
{}
{}
{}
  </resources>
  <build>
    <item objectid="2"/>
    <item objectid="3"/>
    <item objectid="4"/>
  </build>
</model>"#,
            cube_object(2, "top_deck", 10.0),
            cube_object(3, "spool_flange", 40.0),
            cube_object(4, "rubber_foot", 70.0),
        );
        let settings = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <object id="2"><metadata key="name" value="top_deck"/><metadata key="extruder" value="1"/></object>
  <object id="3"><metadata key="name" value="spool_flange"/><metadata key="extruder" value="2"/></object>
  <object id="4"><metadata key="name" value="rubber_foot"/><metadata key="extruder" value="4"/></object>
</config>"#;
        let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;
        write_pkzip_stored_bytes(&[
            ("[Content_Types].xml", ct.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("3D/3dmodel.model", model.as_bytes()),
            ("Metadata/model_settings.config", settings.as_bytes()),
        ])
    }

    #[test]
    fn split_tracks_paint_and_ranges_per_object_and_discards_plate_pauses() {
        let model = format!(
            r#"<model><resources>
            <object id="1"><components><component p:path="/3D/Objects/sub.model" objectid="2"/></components></object>
            {} {}
            </resources><build><item objectid="1"/><item objectid="2"/><item objectid="3"/></build></model>"#,
            cube_object(2, "range", 40.),
            cube_object(3, "plain", 80.)
        );
        let painted = cube_object(2, "painted", 10.).replacen(
            "<triangle ",
            r#"<triangle paint_color="1C" "#,
            1,
        );
        let sub = format!("<model><resources>{painted}</resources></model>");
        let ranges = br#"<objects>
            <object id="2"><range min_z="0" max_z="2"><option opt_key="extruder">3</option></range></object>
            <object id="9"><range min_z="0" max_z="2"><option opt_key="extruder">2</option></range></object>
            </objects>"#;
        let project = serde_json::json!({
            "filament_type": ["PETG", "PETG", "TPU", "PLA"],
            "nozzle_temperature": ["247", "900", 222, 219],
            "nozzle_temperature_initial_layer": [251, 260, 100, 218]
        });
        let bytes = write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", model.as_bytes()),
            ("3D/Objects/sub.model", sub.as_bytes()),
            (
                "Metadata/project_settings.config",
                project.to_string().as_bytes(),
            ),
            (HEIGHT_RANGES, ranges),
            (
                LAYER_GCODE,
                b"<custom_gcodes_per_layer><plate><layer/></plate></custom_gcodes_per_layer>",
            ),
        ]);
        let kinds = [
            FilamentKind::PETG,
            FilamentKind::PETG,
            FilamentKind::TPU,
            FilamentKind::TPU,
        ];
        let result = split_3mf_by_bed_temp(&bytes, kinds, 0.4).unwrap();
        assert_eq!(result.report.internally_conflicting_objects.len(), 2);
        assert_eq!(result.archives.len(), 2);
        let receipt = serde_json::to_value(&result.report).unwrap();
        let warning = receipt["warnings"][0].as_str().unwrap();
        assert!(
            warning.contains("custom_gcode_per_layer.xml") && warning.contains("reassign"),
            "{warning}"
        );
        for plate in result.archives {
            let files = inspect_3mf_zip(&plate.output_bytes).unwrap();
            assert!(!files.contains_key(LAYER_GCODE));
            if plate.summary.unresolved {
                assert_eq!(plate.summary.heads_used, [1, 3, 4]);
                assert!(files[HEIGHT_RANGES].contains(r#"<object id="2""#));
                assert!(!files[HEIGHT_RANGES].contains(r#"<object id="9""#));
            } else {
                assert_eq!(plate.summary.heads_used, [1]);
                assert_eq!(plate.summary.object_names, ["plain"]);
                assert!(!files.contains_key(HEIGHT_RANGES));
            }
            let ps: Value =
                serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
            assert_eq!(
                ps["nozzle_temperature"],
                serde_json::json!(["247", "245", "222", "228"])
            );
            assert_eq!(
                ps["nozzle_temperature_initial_layer"],
                serde_json::json!(["251", "260", "228", "228"])
            );
            for key in ["textured_cool_plate_temp", "supertack_plate_temp"] {
                assert_eq!(ps[key], ps["textured_plate_temp"]);
                assert_eq!(
                    ps[format!("{key}_initial_layer")],
                    ps["textured_plate_temp"]
                );
            }
        }
    }

    #[test]
    fn split_only_preserves_pressure_advance_for_matched_in_range_donors() {
        let kinds = [
            FilamentKind::PETGCF,
            FilamentKind::PLA,
            FilamentKind::PLA,
            FilamentKind::TPU,
        ];
        let mut files = inspect_3mf_zip_binary(&build_mixed_plate_3mf()).unwrap();
        for (material, pa, keep) in [
            ("PLA", "0.400", false),
            ("PLA", "0.080", false),
            ("TPU", "0.030", false),
            ("PLA", "0.030", true),
        ] {
            let project = serde_json::json!({
                "filament_type": ["PETG-CF", material, "PLA", "TPU"],
                "pressure_advance": [0.025, pa, "0.020", "0.200"],
                "enable_pressure_advance": ["1", "1", "1", "1"],
                "adaptive_pressure_advance": ["0", "1", "0", "0"]
            });
            files.insert(
                "Metadata/project_settings.config".into(),
                project.to_string().into_bytes(),
            );
            let entries: Vec<_> = files
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_slice()))
                .collect();
            let input = write_pkzip_stored_bytes(&entries);
            let result = split_3mf_by_bed_temp(&input, kinds, 0.6).unwrap();
            assert_eq!(result.archives.len(), 2);
            for plate in result.archives {
                let output = inspect_3mf_zip(&plate.output_bytes).unwrap();
                let ps: Value =
                    serde_json::from_str(&output["Metadata/project_settings.config"]).unwrap();
                for key in [
                    "pressure_advance",
                    "enable_pressure_advance",
                    "adaptive_pressure_advance",
                ] {
                    assert_eq!(
                        ps.get(key),
                        keep.then_some(&project[key]),
                        "{key} for {material} {pa}"
                    );
                }
            }
        }
    }

    #[test]
    fn split_preserves_limits_and_accounts_for_the_interface_head() {
        let project = serde_json::json!({
            "nozzle_diameter": ["0.40"], "filament_type": ["PETG", "PLA", "PVA", "PCTG"],
            "enable_support": "1", "support_interface_filament": "2",
            "filament_max_volumetric_speed": ["5.25","999","NaN","0"], "prime_tower_brim_width":"2"
        });
        let make = |slot: usize, project: &Value| {
            let settings = format!(
                r#"<config><object id="1"><metadata key="extruder" value="{slot}"/></object></config>"#
            );
            write_pkzip_stored_bytes(&[
                ("3D/3dmodel.model", br#"<model><resources><object id="1"/></resources><build><item objectid="1"/></build></model>"#),
                ("Metadata/model_settings.config", settings.as_bytes()),
                ("Metadata/project_settings.config", project.to_string().as_bytes())
            ])
        };
        let bytes = make(1, &project);
        let kinds = detect_polymers_from_3mf(&bytes);
        assert_eq!(
            kinds,
            [
                FilamentKind::PETG,
                FilamentKind::PLA,
                FilamentKind::PVA,
                FilamentKind::PETG
            ]
        );
        let mm = split_nozzle_mm(&bytes, None).unwrap();
        assert_eq!(mm, 0.4);
        assert_eq!(split_nozzle_mm(&bytes, Some(0.6)).unwrap(), 0.6);
        let result = split_3mf_by_bed_temp(&bytes, kinds, mm).unwrap();
        let plate = &result.archives[0];
        assert_eq!(plate.summary.recommended_bed_temp_c, 65);
        assert_eq!(plate.summary.bed_window_c, [70, 65]);
        assert!(plate.summary.unresolved);
        let files = inspect_3mf_zip(&plate.output_bytes).unwrap();
        let ps: Value = serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps["nozzle_diameter"][0], "0.40");
        assert_eq!(ps["filament_max_volumetric_speed"][0], "5.25");
        assert_eq!(ps["textured_plate_temp"][0], "65");
        assert_eq!(ps["wipe_tower_wall_type"], "rib");
        assert_eq!(ps["prime_tower_brim_width"], "8");
        assert_eq!(ps["elefant_foot_compensation"], "0");
        for bad in [f64::NAN, f64::INFINITY] {
            assert!(split_3mf_by_bed_temp(&bytes, kinds, bad).is_err());
        }
        assert!(split_3mf_by_bed_temp(&make(5, &project), kinds, mm).is_err());
        for invalid in [
            serde_json::json!({"filament_type":["Mystery"]}),
            serde_json::json!({"enable_support":"1","support_interface_filament":"5"}),
        ] {
            assert!(split_3mf_by_bed_temp(&make(1, &invalid), kinds, mm).is_err());
        }
        assert!(
            split_nozzle_mm(
                &make(1, &serde_json::json!({"nozzle_diameter":["NaN"]})),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn geometry_edits_reject_embedded_toolpaths() {
        let bytes = write_pkzip_stored_bytes(&[
            (
                "3D/3dmodel.model",
                br#"<model><build><item objectid="1"/></build></model>"#,
            ),
            ("Metadata/plate_2.gcode", b"G28"),
        ]);
        assert!(
            crate::translate_project_3mf_xy(&bytes, 1.0, 2.0)
                .unwrap_err()
                .contains("unsliced")
        );
        assert!(
            split_3mf_by_bed_temp(&bytes, [FilamentKind::PLA; 4], 0.6)
                .unwrap_err()
                .contains("unsliced")
        );
    }

    fn mixed_plate_with(project: &Value) -> Vec<u8> {
        let mut files = inspect_3mf_zip_binary(&build_mixed_plate_3mf()).unwrap();
        files.insert(
            "Metadata/project_settings.config".into(),
            project.to_string().into_bytes(),
        );
        let entries: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        write_pkzip_stored_bytes(&entries)
    }

    /// ENGINE-P1-10: other polymers on the heads take neither the old presets nor their flow, and
    /// the project's single flow limit holds for every head.
    #[test]
    fn other_polymers_drop_old_presets_and_keep_the_single_flow_limit() {
        use FilamentKind::{PLA, TPU};
        let split = |cap: &str| -> Value {
            let project = serde_json::json!({
                "printer_model": "Snapmaker U1", "nozzle_diameter": ["0.4", "0.4", "0.4", "0.4"],
                "filament_type": ["PLA", "PLA", "PLA", "TPU"],
                "filament_settings_id": [
                    "Snapmaker TPU 95A HF @Snapmaker U1", "Snapmaker PLA SnapSpeed @Snapmaker U1",
                    "Snapmaker PLA Silk @Snapmaker U1", "Snapmaker TPU 95A HF @Snapmaker U1"
                ],
                "filament_vendor": ["Snapmaker", "Snapmaker", "Snapmaker", "Snapmaker"],
                "inherits_group": ["process", "one", "two", "three", "four", "printer"],
                "filament_max_volumetric_speed": [cap]
            });
            let bytes = mixed_plate_with(&project);
            let result = split_3mf_by_bed_temp(&bytes, [TPU, TPU, PLA, TPU], 0.4).unwrap();
            let files = inspect_3mf_zip(&result.archives[0].output_bytes).unwrap();
            serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap()
        };

        let ps = split("21");
        assert_eq!(
            ps["filament_settings_id"],
            serde_json::json!([
                "Generic TPU",
                "Generic TPU",
                "Snapmaker PLA Silk @Snapmaker U1",
                "Snapmaker TPU 95A HF @Snapmaker U1"
            ])
        );
        assert_eq!(
            ps["filament_vendor"],
            serde_json::json!(["Generic", "Generic", "Snapmaker", "Snapmaker"])
        );
        assert_eq!(
            ps["inherits_group"],
            serde_json::json!(["process", "", "", "three", "four", "printer"])
        );
        // The high-flow name on Head 1 was not made for what is loaded there now.
        assert_eq!(
            ps["filament_max_volumetric_speed"],
            serde_json::json!(["3.2", "3.2", "10", "9"])
        );
        assert_eq!(
            split("2.5")["filament_max_volumetric_speed"],
            serde_json::json!(["2.5", "2.5", "2.5", "2.5"])
        );
    }

    /// ENGINE-P1-6: CLI convert refuses foreign fixed-mm line widths (including array & mixed-nozzle),
    /// while split allows the nozzle override and strips foreign fixed-mm line widths cleanly.
    #[test]
    fn cli_convert_refuses_foreign_line_widths_while_split_strips_them_and_strips_post_process() {
        let with = |key: &str, width: Value, nozzles: Value| {
            let mut project = serde_json::json!({
                "printer_model": "Snapmaker U1",
                "nozzle_diameter": nozzles,
                "filament_type": ["TPU"],
                "filament_settings_id": ["Snapmaker TPU 95A @Snapmaker U1", "Snapmaker TPU 95A HF @Snapmaker U1", "PLA", "PLA"],
                "filament_max_volumetric_speed": ["3.2", "18", "12", "18"],
                "post_process": ["evil_hook.sh"],
            });
            project[key] = width;
            mixed_plate_with(&project)
        };
        let fixed = with(
            "outer_wall_line_width",
            "0.42".into(),
            serde_json::json!(["0.4", "0.4", "0.4", "0.4"]),
        );
        let error = crate::convert_nozzle_mm(&fixed, Some(0.6)).unwrap_err();
        assert!(
            error.contains("0.4 mm nozzle") && error.contains("line widths"),
            "{error}"
        );
        assert!(crate::convert_nozzle_mm(&fixed, Some(0.8)).is_err());

        // Array-valued line widths on a 0.4 mm project cannot bypass `convert_nozzle_mm`,
        // and mixed nozzles converted/split to one size strip ambiguous fixed-mm widths.
        let array_widths = with(
            "outer_wall_line_width",
            serde_json::json!(["0.42", "0.42"]),
            serde_json::json!(["0.4", "0.4"]),
        );
        assert!(crate::convert_nozzle_mm(&array_widths, Some(0.6)).is_err());
        let mixed = with(
            "outer_wall_line_width",
            serde_json::json!(["0.42", "0.62"]),
            serde_json::json!(["0.4", "0.6"]),
        );
        assert_eq!(crate::convert_nozzle_mm(&mixed, Some(0.4)), Ok(0.4));
        let mixed_split = split_3mf_by_bed_temp(&mixed, [FilamentKind::PLA; 4], 0.4).unwrap();
        let mixed_ps: Value = serde_json::from_str(
            &inspect_3mf_zip(&mixed_split.archives[0].output_bytes).unwrap()
                ["Metadata/project_settings.config"],
        )
        .unwrap();
        assert!(mixed_ps.get("outer_wall_line_width").is_none(), "{mixed_ps}");

        // Split accepts 0.6 mm, strips foreign `outer_wall_line_width` + `post_process`,
        // clears stale HF TPU preset on slot 2, and does not clamp swapped-in PLA on slot 1 to 3.2!
        assert_eq!(split_nozzle_mm(&fixed, Some(0.6)), Ok(0.6));
        let res = split_3mf_by_bed_temp(&fixed, [FilamentKind::PLA; 4], 0.6).unwrap();
        let out = inspect_3mf_zip(&res.archives[0].output_bytes).unwrap();
        let ps: Value = serde_json::from_str(&out["Metadata/project_settings.config"]).unwrap();
        assert!(ps.get("outer_wall_line_width").is_none(), "{ps}");
        assert!(ps.get("post_process").is_none(), "{ps}");
        assert_eq!(ps["initial_layer_line_width"], "0.72");
        assert_eq!(ps["printer_variant"], "0.6");
        assert_eq!(ps["filament_settings_id"][1], "Generic PLA");
        assert_eq!(ps["filament_max_volumetric_speed"][0], "18");

        for own in [None, Some(0.4)] {
            assert_eq!(split_nozzle_mm(&fixed, own), Ok(0.4));
            assert_eq!(crate::convert_nozzle_mm(&fixed, own), Ok(0.4));
        }
        for width in ["105%", "0"] {
            let relative = with(
                "line_width",
                width.into(),
                serde_json::json!(["0.4", "0.4", "0.4", "0.4"]),
            );
            assert_eq!(split_nozzle_mm(&relative, Some(0.6)), Ok(0.6), "{width}");
            let res = split_3mf_by_bed_temp(&relative, [FilamentKind::PLA; 4], 0.6).unwrap();
            let out = inspect_3mf_zip(&res.archives[0].output_bytes).unwrap();
            let ps: Value = serde_json::from_str(&out["Metadata/project_settings.config"]).unwrap();
            assert_eq!(ps["line_width"], width);
        }
    }

    /// TOOL-6: every setting split rewrites is reported, with its old and new value.
    #[test]
    fn split_names_every_print_setting_it_changes() {
        let source: Value = serde_json::json!({
            "printer_model": "Snapmaker U1", "nozzle_diameter": ["0.4", "0.4", "0.4", "0.4"], "wall_generator": "classic", "brim_type": "no_brim",
            "initial_layer_speed": "35", "initial_layer_print_height": "0.3", "layer_height": "0.24",
            "filament_type": ["PETG", "PLA", "PLA", "PLA"], "textured_plate_temp": ["70", "70", "70", "70"],
        });
        let mut entries = crate::inspect_3mf_for_proof(&build_mixed_plate_3mf()).unwrap();
        entries.insert(
            "Metadata/project_settings.config".into(),
            source.to_string().into_bytes(),
        );
        let pairs: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        let polymers = [
            FilamentKind::PETG,
            FilamentKind::PLA,
            FilamentKind::PLA,
            FilamentKind::PLA,
        ];
        let res = split_3mf_by_bed_temp(&write_pkzip_stored_bytes(&pairs), polymers, 0.4).unwrap();

        for plate in &res.archives {
            let files = inspect_3mf_zip(&plate.output_bytes).unwrap();
            let written: Value =
                serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
            let changes = &plate.summary.changed_settings;
            let note = res
                .report
                .warnings
                .iter()
                .find(|w| w.starts_with(&format!("Plate {}:", plate.summary.plate_index)))
                .unwrap_or_else(|| panic!("{:?}", res.report.warnings));
            for (key, old) in source.as_object().unwrap() {
                let new = &written[key.as_str()];
                // A value repeated for every head reads the same as before.
                if new == old || key == "nozzle_diameter" {
                    assert!(
                        changes.iter().all(|c| &c.key != key),
                        "{key} did not change"
                    );
                } else {
                    assert!(
                        changes.iter().any(|c| &c.key == key),
                        "{key} changed silently: {old} to {new}"
                    );
                    assert!(note.contains(key.as_str()), "{key} missing from: {note}");
                }
            }
            for said in [
                "wall_generator classic to arachne",
                "initial_layer_speed 35 to 20",
            ] {
                assert!(note.contains(said), "{note}");
            }
            assert!(!note.contains("layer_height 0.24"), "{note}");
            // "0.4" rewritten as "0.40" is not a change.
            assert!(!note.contains("nozzle_diameter"), "{note}");
            // Settings the project never had are named too.
            assert!(note.contains("wipe_tower_wall_type"), "{note}");
        }
    }

    #[test]
    fn splits_petgcf_petg_tpu_plate_into_75c_and_50c_self_contained_3mfs() {
        let input = build_mixed_plate_3mf();
        let res = split_3mf_by_bed_temp(
            &input,
            [
                FilamentKind::PETGCF,
                FilamentKind::PETG,
                FilamentKind::PLA,
                FilamentKind::TPU,
            ],
            0.6,
        )
        .expect("split succeeds");

        assert!(!res.report.source_window_feasible);
        assert!(res.report.needs_split);
        assert!(res.report.warnings.is_empty());
        assert_eq!(res.report.source_required_min_c, 70);
        assert_eq!(res.report.source_allowed_max_c, 65);
        assert_eq!(res.archives.len(), 2);

        // Plate 1: PETG-CF + PETG @ 75 C with Arachne + brim + prime tower pinned to Head 1
        let p1 = &res.archives[0];
        assert_eq!(p1.summary.recommended_bed_temp_c, 75);
        assert_eq!(p1.summary.object_count, 2);
        assert_eq!(p1.summary.heads_used, vec![1, 2]);
        assert!(p1.summary.enable_prime_tower);
        assert!(p1.summary.arachne_and_brim_applied);
        let z1 = inspect_3mf_zip(&p1.output_bytes).expect("plate 1 valid zip");
        let ps1: Value = serde_json::from_str(&z1["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps1["textured_plate_temp"][0], "75");
        assert_eq!(ps1["wipe_tower_filament"], "1");
        assert_eq!(ps1["prime_tower_wall_extruder"], "1");
        assert_eq!(ps1["wall_generator"], "arachne");
        assert!(z1["3D/3dmodel.model"].contains(r#"objectid="2""#));
        assert!(z1["3D/3dmodel.model"].contains(r#"objectid="3""#));
        assert!(!z1["3D/3dmodel.model"].contains(r#"objectid="4""#));

        // Plate 2: TPU @ 50 C with zero prime tower needed (single head)
        let p2 = &res.archives[1];
        assert_eq!(p2.summary.recommended_bed_temp_c, 50);
        assert_eq!(p2.summary.object_count, 1);
        assert_eq!(p2.summary.heads_used, vec![4]);
        assert!(!p2.summary.enable_prime_tower);
        let z2 = inspect_3mf_zip(&p2.output_bytes).expect("plate 2 valid zip");
        let ps2: Value = serde_json::from_str(&z2["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps2["textured_plate_temp"][0], "50");
        assert_eq!(ps2["enable_prime_tower"], "0");
        assert!(z2["3D/3dmodel.model"].contains(r#"objectid="4""#));
        assert!(!z2["3D/3dmodel.model"].contains(r#"objectid="2""#));
    }

    #[test]
    fn single_output_preserves_layer_pauses_even_with_an_unresolved_bed_window() {
        let pauses = br#"<custom_gcodes_per_layer><plate><layer top_z="2" gcode="PAUSE"/></plate></custom_gcodes_per_layer>"#;
        let input = write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", br#"<model><resources><object id="1"/></resources><build><item objectid="1"/></build></model>"#),
            ("Metadata/project_settings.config", br#"{"enable_support":"1","support_interface_filament":"2"}"#),
            (LAYER_GCODE, pauses),
        ]);
        for model in [FilamentKind::PLA, FilamentKind::PETG] {
            let kinds = [
                model,
                FilamentKind::PLA,
                FilamentKind::PLA,
                FilamentKind::TPU,
            ];
            let result = split_3mf_by_bed_temp(&input, kinds, 0.4).unwrap();
            assert_eq!(result.archives.len(), 1);
            assert_eq!(
                result.archives[0].summary.unresolved,
                model == FilamentKind::PETG
            );
            let files = inspect_3mf_zip_binary(&result.archives[0].output_bytes).unwrap();
            assert_eq!(files[LAYER_GCODE], pauses);
            assert!(
                serde_json::to_value(result.report)
                    .unwrap()
                    .get("warnings")
                    .is_none()
            );
        }
    }

    #[test]
    fn thermal_split_applies_interface_floor_on_both_outputs_only_to_release_head() {
        let project = serde_json::json!({
            "filament_type": ["PETG-CF", "PETG", "PETG", "TPU"],
            "enable_support": "1", "support_interface_filament": "3", "support_top_z_distance": "0",
            "nozzle_temperature": [260, 237, 239.9, 228],
            "nozzle_temperature_initial_layer": [260, 237, 249, 228]
        });
        let mut files = inspect_3mf_zip_binary(&build_mixed_plate_3mf()).unwrap();
        files.insert(
            "Metadata/project_settings.config".into(),
            project.to_string().into_bytes(),
        );
        let entries: Vec<_> = files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        let input = write_pkzip_stored_bytes(&entries);
        let result = split_3mf_by_bed_temp(&input, detect_polymers_from_3mf(&input), 0.6).unwrap();
        assert_eq!(result.archives.len(), 2);
        for plate in result.archives {
            let files = inspect_3mf_zip(&plate.output_bytes).unwrap();
            let ps: Value =
                serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
            assert_eq!(ps["nozzle_temperature"][1], "237");
            assert_eq!(ps["nozzle_temperature"][2], "240");
            assert_eq!(ps["nozzle_temperature_initial_layer"][2], "249");
        }
    }

    #[test]
    fn f03_splitting_keeps_the_prime_tower_for_a_support_interface_head() {
        let input = include_bytes!("../../../fixtures/peel_test/peel_test_B_petg_release.3mf");
        let res = split_3mf_by_bed_temp(input, detect_polymers_from_3mf(input), 0.6).unwrap();
        assert_eq!(res.archives.len(), 1);
        let plate = &res.archives[0];
        assert_eq!(plate.summary.heads_used, [1, 2]);
        assert_eq!(plate.summary.primary_head, 1);
        assert!(plate.summary.enable_prime_tower);
        assert!(plate.summary.compatible && !plate.summary.unresolved);
        let files = inspect_3mf_zip(&plate.output_bytes).unwrap();
        let ps: Value = serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps["support_interface_filament"], "2");
        for key in ["nozzle_temperature", "nozzle_temperature_initial_layer"] {
            assert_eq!(ps[key][1], "240", "{key}");
        }
        assert_eq!(ps["enable_prime_tower"], "1");
        assert_eq!(ps["wipe_tower_filament"], "1");
    }

    #[test]
    fn f03_support_heads_follow_object_settings_and_ignore_supports_that_are_off() {
        let ids = BTreeSet::from(["2".to_owned()]);
        let xml = r#"<config><object id="2"><metadata key="support_filament" value="3"/></object><object id="4"><metadata key="support_filament" value="1"/></object></config>"#;
        let on =
            r#"{"enable_support":"1","support_filament":"0","support_interface_filament":"2"}"#;
        let active = |raw: Option<&str>, xml: Option<&str>| {
            let project = raw
                .map(|s| serde_json::from_str(s).unwrap())
                .unwrap_or_default();
            support_heads(&project, xml, &ids).unwrap()["2"].clone()
        };
        assert_eq!(active(Some(on), Some(xml)), BTreeSet::from([2, 3]));
        assert_eq!(active(Some(on), None), BTreeSet::from([2]));
        let off = on.replace(r#""enable_support":"1""#, r#""enable_support":"0""#);
        assert!(active(Some(&off), Some(xml)).is_empty());
        assert!(active(None, None).is_empty());
    }

    /// Split and convert share one rule for another printer's commands in a U1-named project.
    #[test]
    fn a_u1_named_project_with_bambu_commands_loses_them_and_says_so() {
        for (start, kept) in [
            ("M1002 gcode_claim_action : 2\nG28", false),
            ("PRINT_START\nG28", true),
        ] {
            let mut files = inspect_3mf_zip_binary(&build_mixed_plate_3mf()).unwrap();
            let project = serde_json::json!({
                "printer_model": "Snapmaker U1", "machine_start_gcode": start,
                "filament_type": ["PETG-CF", "PETG", "PLA", "TPU"]
            });
            files.insert(
                "Metadata/project_settings.config".into(),
                project.to_string().into_bytes(),
            );
            let entries: Vec<(&str, &[u8])> = files
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_slice()))
                .collect();
            let input = write_pkzip_stored_bytes(&entries);
            let result =
                split_3mf_by_bed_temp(&input, detect_polymers_from_3mf(&input), 0.4).unwrap();
            assert_eq!(
                crate::project_settings::keeps_own_gcode(project.as_object().unwrap()),
                kept
            );
            for plate in &result.archives {
                let out = inspect_3mf_zip(&plate.output_bytes).unwrap();
                let ps: Value =
                    serde_json::from_str(&out["Metadata/project_settings.config"]).unwrap();
                assert_eq!(
                    ps.get("machine_start_gcode").and_then(Value::as_str),
                    kept.then_some(start),
                    "{ps}"
                );
            }
            let told = result
                .report
                .warnings
                .iter()
                .any(|w| w.contains("machine_start_gcode removed"));
            assert_eq!(told, !kept, "{:?}", result.report.warnings);
        }

        // The same command in the layer G-code goes too, in a project whose settings are clean.
        for (command, kept) in [
            ("M1002 gcode_claim_action : 2", false),
            ("M117 layer 5", true),
        ] {
            let mut files = inspect_3mf_zip_binary(&build_mixed_plate_3mf()).unwrap();
            let project = serde_json::json!({"printer_model": "Snapmaker U1", "filament_type": ["PLA", "PLA", "PLA", "PLA"]});
            files.insert(
                "Metadata/project_settings.config".into(),
                project.to_string().into_bytes(),
            );
            let xml = format!(
                r#"<custom_gcodes_per_layer><plate><plate_info id="1"/><layer top_z="1.0" type="4" extruder="1" color="" extra="{command}" gcode="{command}"/></plate></custom_gcodes_per_layer>"#
            );
            files.insert(
                "Metadata/custom_gcode_per_layer.xml".into(),
                xml.into_bytes(),
            );
            let entries: Vec<(&str, &[u8])> = files
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_slice()))
                .collect();
            let input = write_pkzip_stored_bytes(&entries);
            let result = split_3mf_by_bed_temp(&input, [FilamentKind::PLA; 4], 0.4).unwrap();
            assert_eq!(result.archives.len(), 1);
            let out = inspect_3mf_zip(&result.archives[0].output_bytes).unwrap();
            assert_eq!(
                out["Metadata/custom_gcode_per_layer.xml"].contains(command),
                kept,
                "{command}"
            );
            let told = result
                .report
                .warnings
                .iter()
                .any(|w| w.contains("layer G-code"));
            assert_eq!(told, !kept, "{:?}", result.report.warnings);
        }
    }

    #[test]
    fn f04_inverted_bed_window_is_never_reported_as_compatible() {
        let input = include_bytes!("../../../fixtures/ripcord/test_plate_abcd_d12.3mf");
        let res = split_3mf_by_bed_temp(input, detect_polymers_from_3mf(input), 0.6).unwrap();
        for plate in &res.report.plates {
            let [lo, hi] = plate.bed_window_c;
            assert_eq!(plate.compatible, lo <= hi, "{plate:?}");
            assert_eq!(plate.unresolved, lo > hi, "{plate:?}");
        }
        let bad = res
            .report
            .plates
            .iter()
            .find(|p| p.bed_window_c == [70, 65])
            .unwrap();
        assert!(
            bad.label.contains("no shared bed temperature"),
            "{}",
            bad.label
        );
        assert!(!res.report.source_window_feasible);
        let summary = res.report.conflict_summary.as_deref().unwrap();
        assert!(summary.contains("1 unresolved plate(s)"), "{summary}");
        let json = serde_json::to_value(bad).unwrap();
        assert_eq!(
            (&json["compatible"], &json["unresolved"]),
            (&false.into(), &true.into())
        );
    }

    #[test]
    fn compatible_pla_and_tpu_plate_does_not_split() {
        let input = build_mixed_plate_3mf();
        let res = split_3mf_by_bed_temp(
            &input,
            [
                FilamentKind::PLA,
                FilamentKind::PLA,
                FilamentKind::PLA,
                FilamentKind::TPU,
            ],
            0.6,
        )
        .expect("compatible plate");
        assert!(res.report.source_window_feasible);
        assert!(!res.report.needs_split);
        assert_eq!(res.archives.len(), 1);
        assert_eq!(res.archives[0].summary.recommended_bed_temp_c, 60);
        assert_eq!(res.archives[0].summary.object_count, 3);
    }

    #[test]
    fn detect_polymers_from_3mf_reads_project_settings_filament_type() {
        let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter"><resources><object id="2" type="model"><mesh/></object></resources><build><item objectid="2"/></build></model>"#;
        let ps = r#"{"filament_type":["PLA","PLA","PLA","PLA"]}"#;
        let archive = write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", model.as_bytes()),
            ("Metadata/project_settings.config", ps.as_bytes()),
        ]);
        let detected = detect_polymers_from_3mf(&archive);
        assert_eq!(detected, [FilamentKind::PLA; 4]);
    }

    #[test]
    fn non_self_closing_item_tags_stay_balanced_after_split() {
        let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter">
  <resources>
    <object id="2" type="model" name="petg_part"><mesh/></object>
    <object id="3" type="model" name="tpu_part"><mesh/></object>
  </resources>
  <build>
    <item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 0 0"><metadatagroup><metadata name="tag">p1</metadata></metadatagroup></item>
    <item objectid="3" transform="1 0 0 0 1 0 0 0 1 50 0 0"><metadatagroup><metadata name="tag">p2</metadata></metadatagroup></item>
  </build>
</model>"#;
        let settings = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <object id="2"><metadata key="extruder" value="1"/></object>
  <object id="3"><metadata key="extruder" value="4"/></object>
</config>"#;
        let archive = write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", model.as_bytes()),
            ("Metadata/model_settings.config", settings.as_bytes()),
        ]);
        let res = split_3mf_by_bed_temp(
            &archive,
            [
                FilamentKind::PETGCF,
                FilamentKind::PETG,
                FilamentKind::PLA,
                FilamentKind::TPU,
            ],
            0.6,
        )
        .expect("split non-self-closing items");
        assert_eq!(res.archives.len(), 2);
        let z1 = inspect_3mf_zip(&res.archives[0].output_bytes).unwrap();
        let m1 = &z1["3D/3dmodel.model"];
        assert!(m1.contains(r#"<item objectid="2""#));
        assert!(m1.contains("</item>"));
        assert!(!m1.contains(r#"objectid="3""#));
    }

    #[test]
    fn p0_2_flags_child_part_extruder_leak_when_part_overrides_parent_head() {
        let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter">
  <resources>
    <object id="2" type="model" name="toolhead_1"><mesh/></object>
  </resources>
  <build><item objectid="2"/></build>
</model>"#;
        let settings = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <object id="2">
    <metadata key="name" value="toolhead_1"/>
    <metadata key="extruder" value="1"/>
    <part id="1" subtype="normal_part">
      <metadata key="name" value="toolhead__charcoal"/>
      <metadata key="extruder" value="1"/>
    </part>
    <part id="2" subtype="normal_part">
      <metadata key="name" value="toolhead__orange"/>
      <metadata key="extruder" value="2"/>
    </part>
  </object>
</config>"#;
        let archive = write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", model.as_bytes()),
            ("Metadata/model_settings.config", settings.as_bytes()),
        ]);
        let res = split_3mf_by_bed_temp(
            &archive,
            [
                FilamentKind::PETGCF,
                FilamentKind::PETG,
                FilamentKind::PLA,
                FilamentKind::TPU,
            ],
            0.6,
        )
        .expect("split succeeds");
        assert_eq!(res.report.child_part_extruder_leaks.len(), 1);
        assert!(res.report.child_part_extruder_leaks[0].contains("toolhead__orange"));
        assert!(res.report.child_part_extruder_leaks[0].contains("Head 2"));
    }
}
