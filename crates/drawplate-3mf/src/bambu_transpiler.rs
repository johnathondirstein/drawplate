#![forbid(unsafe_code)]

//! Native MakerWorld / Bambu Studio -> Snapmaker U1 `.3mf` Project Transpiler (`bambu_transpiler.rs`).
//!
//! One slot-to-head mapping is solved from the filaments the project really uses. Every place
//! that names a filament slot is then rewritten through it: triangle paint, part settings,
//! height ranges, layer swaps, and all per-filament tables.

use crate::ams_pause::{AmsZoneAssignment, flush_volumes_matrix};
use crate::bambu_color::{
    SourceSlot, parse_filament_kind, solve_u1_slot_mapping, try_parse_filament_kind,
};
use crate::bambu_xml::{
    SourceBed, drop_setting_overrides, head_or_primary, map_height_range_slots, model_unit_mm,
    parse_layer_swaps, parse_project_layout, rebase_build_items, record_conversion_source,
    remap_model_settings_extruders, remap_triangle_paint, sanitize_layer_gcode_xml, scan_model,
    slot_z_usage,
};
use crate::project_settings::{
    BED_TYPE, FilamentDonor, PLATE_TEMP_KEYS, SettingChange, describe_changes, enable_supports,
    finalize_support_contacts, keeps_own_gcode, permute_filament_tables, pick_release_head,
    setting_changes, string_array, write_release_interface,
};
use crate::u1_assembly::{U1SurvivalLaws, compute_u1_survival_laws};
use crate::zip::{inspect_3mf_for_proof, write_pkzip_stored_bytes};
use drawplate_contracts::{
    DesignDoc, FilamentKind, PrinterProfile, ToolheadSlot, TranspiledSlotMapping,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const ROOT_MODEL: &str = "3D/3dmodel.model";
const MODEL_SETTINGS: &str = "Metadata/model_settings.config";
const PROJECT_SETTINGS: &str = "Metadata/project_settings.config";
const LAYER_GCODE: &str = "Metadata/custom_gcode_per_layer.xml";
const HEIGHT_RANGES: &str = "Metadata/layer_config_ranges.xml";

const UNSAFE_BAMBU_TOKENS: [&str; 9] = [
    "M1002", "M620", "M621", "G29.1", "G29.2", "M975", "M981", "M400 U1", "T1000",
];

/// True when settings text holds a command only a Bambu printer understands.
pub(crate) fn holds_bambu_command(text: &str) -> bool {
    UNSAFE_BAMBU_TOKENS.iter().any(|token| text.contains(token))
}

const DEFAULT_COLOR: &str = "#27292E";

#[derive(Debug, Clone, Default)]
pub struct BambuTranspileOptions {
    pub promote_zero_scar_support: bool,
    /// When true, preserve the source `.3mf`'s own filament polymers & colors on T0..T3
    /// instead of overwriting them with the target profile's shelf defaults.
    pub preserve_source_loadout: bool,
}

/// Options for [`convert_bambu_3mf_to_u1`]. Every field defaults to off.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BambuConvertOptions {
    /// Turn supports on even when the source project has them off.
    pub enable_supports: bool,
    /// Print the support contact layers from a free head whose polymer peels off the model.
    pub zero_scar_supports: bool,
    /// See [`BambuTranspileOptions::preserve_source_loadout`].
    pub preserve_source_loadout: bool,
}

/// What happened to a request for easy-peel supports.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseSupportStatus {
    pub requested: bool,
    pub applied: bool,
    /// 1-based head that prints the contact layers.
    pub head: Option<u8>,
    pub material: Option<String>,
    pub reason: String,
}

impl ReleaseSupportStatus {
    /// Outcome of a request. `active` is the head the written settings really use.
    pub(crate) fn requested(
        supports_on: bool,
        pick: &Result<u8, String>,
        active: Option<u8>,
        heads: &[ToolheadSlot; 4],
    ) -> Self {
        let material = active.map(|head| {
            heads[usize::from(head - 1)]
                .filament
                .slicer_label()
                .to_owned()
        });
        let reason = match (active, &material, pick) {
            (Some(head), Some(material), _) => {
                format!("Head {head} prints the support contact layers in {material}.")
            }
            _ if !supports_on => "Supports are off in this project.".to_owned(),
            (_, _, Err(reason)) => reason.clone(),
            _ => "Easy-peel settings could not be written to this project.".to_owned(),
        };
        Self {
            requested: true,
            applied: active.is_some(),
            head: active,
            material,
            reason,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportStatus {
    pub eligible: bool,
    pub active: bool,
    pub interface_extruder: Option<u8>,
    pub reason: String,
}

impl SupportStatus {
    pub(crate) fn new(enabled: bool, candidate: Option<u8>, active: Option<u8>) -> Self {
        let reason = if !enabled {
            "Supports are off in this project."
        } else if candidate.is_none() {
            "No compatible support material is free of model use."
        } else if active.is_some() {
            "Clean-release supports are active."
        } else {
            "A compatible head is available for clean-release supports."
        };
        Self {
            eligible: candidate.is_some(),
            active: active.is_some(),
            interface_extruder: active,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BambuTranspileReceipt {
    #[serde(skip)]
    pub auto_centered: bool,
    pub support_status: SupportStatus,
    /// Present only when easy-peel supports were requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_support: Option<ReleaseSupportStatus>,
    #[serde(skip_serializing)]
    pub output_bytes: Vec<u8>,
    pub source_slicer: String,
    pub plate_count: usize,
    pub object_count: usize,
    pub triangle_count: usize,
    pub preserved_paint_triangles: usize,
    pub preserved_modifiers: usize,
    pub stripped_gcode_tokens: Vec<String>,
    /// The project's own G-code settings that are not in the converted file.
    pub removed_gcode_settings: Vec<String>,
    /// Every project setting the conversion added, removed or rewrote.
    pub changed_settings: Vec<SettingChange>,
    pub mapped_slots: Vec<TranspiledSlotMapping>,
    /// A project with ambiguous part assignments needs manual review before slicing.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub assumed_object_filaments: bool,
    pub polymer_warnings: Vec<String>,
    pub reconciled_bed_temp_c: u16,
    pub summary: String,
}

/// One report type serves both the `.3mf` and the STL path.
pub type BambuConvertReport = BambuTranspileReceipt;

/// Per-object support settings that would override what the owner just asked for.
const SUPPORT_OVERRIDE_KEYS: [&str; 9] = [
    "support_filament",
    "support_interface_filament",
    "support_top_z_distance",
    "support_bottom_z_distance",
    "support_interface_top_layers",
    "support_interface_bottom_layers",
    "support_interface_spacing",
    "support_bottom_interface_spacing",
    "independent_support_layer_height",
];

/// Compute one translation in world millimetres, including nested component transforms.
fn plain_translation(archive: &BTreeMap<String, Vec<u8>>) -> Result<Option<[f64; 3]>, String> {
    let scene = crate::mesh3mf::parse_scene(archive)?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for part in scene.parts {
        for k in 0..3 {
            lo[k] = lo[k].min(part.aabb_min[k]);
            hi[k] = hi[k].max(part.aabb_max[k]);
        }
    }
    let center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
    let fits = (0..3).all(|k| hi[k] - lo[k] <= 270.0);
    let off_bed = (0..2).any(|k| lo[k] < 0.0 || hi[k] > 270.0) || lo[2] < -0.5;
    let near_origin = center.iter().all(|v| v.abs() <= 10.0);
    Ok(
        (fits && (off_bed || near_origin)).then_some([
            135.0 - center[0],
            135.0 - center[1],
            -lo[2],
        ]),
    )
}

/// Height of the tallest printed build item in millimetres, after file units and every transform.
/// `lift` is the Z shift this conversion adds to every item. `None` when the meshes cannot be
/// placed, so the caller falls back to raw vertices.
fn placed_height_mm(archive: &BTreeMap<String, Vec<u8>>, lift: f64) -> Option<f64> {
    let scene = crate::mesh3mf::parse_scene(archive).ok()?;
    let mut items = BTreeMap::<usize, [f64; 2]>::new();
    for (part, meta) in scene
        .parts
        .iter()
        .zip(&scene.meta)
        .filter(|(_, meta)| meta.prints())
    {
        let [lo, hi] = items
            .entry(meta.build_item)
            .or_insert([f64::INFINITY, f64::NEG_INFINITY]);
        *lo = lo.min(part.aabb_min[2]);
        *hi = hi.max(part.aabb_max[2]);
    }
    items
        .into_values()
        .map(|[lo, hi]| (hi + lift).max(hi - lo))
        .reduce(f64::max)
}

/// Gives every `Metadata/` entry its usual spelling. Part names ignore ASCII case, so an exact
/// lookup would miss `metadata/project_settings.config` and copy its commands to the output.
pub(crate) fn canonicalize_metadata(archive: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    const FOLDER: &str = "Metadata/";
    let mut out = BTreeMap::new();
    for (name, data) in std::mem::take(archive) {
        let canonical = [
            ROOT_MODEL,
            PROJECT_SETTINGS,
            MODEL_SETTINGS,
            LAYER_GCODE,
            HEIGHT_RANGES,
        ]
        .into_iter()
            .find(|known| known.eq_ignore_ascii_case(&name))
            .map(str::to_owned)
            .or_else(|| {
                let (folder, file) = name.split_at_checked(FOLDER.len())?;
                folder
                    .eq_ignore_ascii_case(FOLDER)
                    .then(|| format!("{FOLDER}{file}"))
            })
            .unwrap_or(name);
        if out.contains_key(&canonical) {
            return Err(format!(
                "This archive holds '{canonical}' twice, in different upper and lower case."
            ));
        }
        out.insert(canonical, data);
    }
    *archive = out;
    Ok(())
}

/// Transpiles any Bambu Studio / MakerWorld `.3mf` archive into a clean, native Snapmaker U1 `.3mf`.
///
/// Fails instead of guessing when paint is unreadable, a used filament has no U1 equivalent, or
/// more filaments are needed at one height than the U1 has heads.
pub fn transpile_bambu_3mf_to_u1(
    raw_3mf_bytes: &[u8],
    u1_profile: &PrinterProfile,
    opts: &BambuTranspileOptions,
) -> Result<BambuTranspileReceipt, String> {
    convert_bambu_3mf_to_u1(
        raw_3mf_bytes,
        u1_profile,
        &BambuConvertOptions {
            enable_supports: false,
            zero_scar_supports: opts.promote_zero_scar_support,
            preserve_source_loadout: opts.preserve_source_loadout,
        },
    )
}

/// Same conversion as [`transpile_bambu_3mf_to_u1`], and it can also turn supports on.
pub fn convert_bambu_3mf_to_u1(
    raw_3mf_bytes: &[u8],
    u1_profile: &PrinterProfile,
    opts: &BambuConvertOptions,
) -> Result<BambuConvertReport, String> {
    let mut archive = inspect_3mf_for_proof(raw_3mf_bytes)?;
    canonicalize_metadata(&mut archive)?;
    if !archive.contains_key(ROOT_MODEL) {
        return Err("Invalid .3mf archive: missing 3D/3dmodel.model".to_owned());
    }
    archive.retain(|name, _| {
        let lower = name.to_lowercase();
        !(lower.ends_with(".gcode") || lower.ends_with(".gcode.md5"))
    });
    crate::sliced::strip_post_process(&mut archive)?;

    let plain = !archive.contains_key(PROJECT_SETTINGS);
    let translation = if plain {
        plain_translation(&archive)?
    } else {
        None
    };
    let raw_ps = read_text(&archive, PROJECT_SETTINGS)?.unwrap_or_default();
    let raw_layers = read_text(&archive, LAYER_GCODE)?.unwrap_or_default();
    let mut raw_model_settings = read_text(&archive, MODEL_SETTINGS)?;
    let raw_ranges = read_text(&archive, HEIGHT_RANGES)?;
    let ps_json = raw_ps.trim_start_matches('\u{feff}').trim();
    let mut ps: Map<String, Value> = if ps_json.is_empty() {
        Map::new()
    } else {
        serde_json::from_str(ps_json)
            .map_err(|e| format!("{PROJECT_SETTINGS} is not valid JSON: {e}"))?
    };
    let source_settings = ps.clone();
    let stripped_gcode_tokens: Vec<String> = UNSAFE_BAMBU_TOKENS
        .iter()
        .filter(|&&tok| raw_ps.contains(tok) || raw_layers.contains(tok))
        .map(|&s| s.to_owned())
        .collect();

    let source_support = is_enabled(ps.get("enable_support"));
    let wants_support = source_support || opts.enable_supports;
    if opts.enable_supports
        && let Some(xml) = raw_model_settings.as_mut()
    {
        *xml = drop_setting_overrides(xml, &SUPPORT_OVERRIDE_KEYS);
        // With supports on in the source, an object that opts out was left out on purpose.
        if !source_support {
            *xml = drop_setting_overrides(xml, &["enable_support", "support_type"]);
        }
    }

    // Pass 1: read everything that names a filament slot.
    let mut layout = parse_project_layout(raw_model_settings.as_deref().unwrap_or(""));
    let mut implicit_filament = false;
    let mut multiple_items = false;
    let mut source_slicer = if plain { "3MF" } else { "BambuStudio" }.to_owned();
    let (mut object_count, mut triangle_count, mut painted_count) = (0usize, 0usize, 0usize);
    let mut paint_slots = BTreeSet::new();
    let placed_height = placed_height_mm(&archive, translation.map_or(0.0, |t| t[2]));
    let mut model_height = placed_height.unwrap_or(0.0).max(1.0);
    let mut models: Vec<(String, String)> = Vec::new();
    let model_keys: Vec<String> = archive
        .keys()
        .filter(|k| k.to_lowercase().ends_with(".model"))
        .cloned()
        .collect();
    for key in model_keys {
        let mut xml = read_text(&archive, &key)?.unwrap_or_default();
        let scan = scan_model(&xml).map_err(|e| format!("{key}: {e}"))?;
        object_count += scan.objects;
        triangle_count += scan.triangles;
        painted_count += scan.painted;
        paint_slots.extend(scan.paint_slots);
        if let (None, Some([lo, hi])) = (placed_height, scan.z) {
            model_height = model_height.max(hi.max(hi - lo) * model_unit_mm(&xml));
        }
        if key == ROOT_MODEL {
            if let Some(app) = record_conversion_source(&mut xml, !plain) {
                source_slicer = app;
            }
            // An object without settings prints with filament 1.
            multiple_items = scan.item_objects.len() > 1;
            for id in scan.item_objects {
                implicit_filament |=
                    !layout.objects.contains_key(&id) || layout.implicit_filaments.contains(&id);
                layout
                    .objects
                    .entry(id)
                    .or_insert_with(|| BTreeSet::from([1]));
            }
        }
        models.push((key, xml));
    }

    let mut region_slots = paint_slots.clone();
    if let Some(xml) = &raw_ranges {
        map_height_range_slots(xml, |slot| {
            region_slots.insert(slot);
            slot
        });
    }
    // Selectors left behind in a project with supports off print nothing and take no head.
    let support_slots: BTreeSet<usize> = ["support_filament", "support_interface_filament"]
        .iter()
        .filter(|_| source_support)
        .filter_map(|key| slot_value(ps.get(*key)))
        .collect();
    let swaps = parse_layer_swaps(&raw_layers);
    let model_slots: BTreeSet<usize> = layout
        .objects
        .values()
        .flatten()
        .copied()
        .chain(region_slots.iter().copied())
        .chain(swaps.iter().map(|s| s.slot))
        .collect();

    // The same slots without the ones that only an object's support selectors name.
    let structural_slots: BTreeSet<usize> = {
        let bare = raw_model_settings
            .as_deref()
            .map_or_else(String::new, |xml| {
                drop_setting_overrides(xml, &["support_filament", "support_interface_filament"])
            });
        let parsed = parse_project_layout(&bare);
        layout
            .objects
            .keys()
            .flat_map(|id| {
                parsed
                    .objects
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| BTreeSet::from([1]))
            })
            .chain(region_slots.iter().copied())
            .chain(swaps.iter().map(|s| s.slot))
            .collect()
    };

    // A slot that keeps its head for the whole print must outlast the last layer swap, even
    // when a build transform makes the part taller than its raw vertices suggest.
    let max_z = swaps.iter().fold(model_height, |z, s| z.max(s.z + 0.4));
    let shared: BTreeSet<usize> = region_slots.union(&support_slots).copied().collect();
    let plates = layout.plate_slots(&shared);
    let usage = slot_z_usage(&plates, &swaps, max_z);

    let source_materials = json_str_vec(&ps, "filament_type");
    let color_key = if ps.contains_key("filament_colour") {
        "filament_colour"
    } else {
        "extruder_colour"
    };
    let source_colors = json_str_vec(&ps, color_key);
    let source_count = source_materials
        .len()
        .max(source_colors.len())
        .max(json_str_vec(&ps, "filament_settings_id").len());

    let source_color = |slot: usize| {
        source_colors
            .get(slot - 1)
            .filter(|c| !c.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| DEFAULT_COLOR.to_owned())
    };

    let mut warnings = Vec::new();
    // A plain model and a single declared filament both have an unambiguous default.
    let assumed_object_filaments = !plain
        && implicit_filament
        && (source_count > 1 || (multiple_items && source_materials.is_empty()));
    if assumed_object_filaments {
        warnings.push(if source_materials.is_empty() {
            "This project has no filament list and some parts have no assignment. Drawplate assumed PLA. Check each part’s color and material in Snapmaker Orca."
        } else {
            "This project has no filament assignments for some parts. Drawplate used the first filament for those parts. Check the colors and materials in Snapmaker Orca."
        }.to_owned());
    }
    let mut source_slots = Vec::with_capacity(usage.len());
    for (&slot, &z_range_mm) in &usage {
        let declared = source_materials
            .get(slot - 1)
            .filter(|m| !m.trim().is_empty());
        if declared.is_none() && !source_materials.is_empty() {
            warnings.push(format!(
                "Filament slot {slot} is used but the project does not declare it. PLA is assumed."
            ));
        }
        let material = declared.cloned().unwrap_or_else(|| "PLA".to_owned());
        if try_parse_filament_kind(&material).is_none() {
            return Err(format!(
                "Filament slot {slot} uses '{material}', which has no Snapmaker U1 temperature \
                 data here. Choose a supported polymer for that slot and convert again."
            ));
        }
        source_slots.push(SourceSlot {
            slot: u8::try_from(slot)
                .map_err(|_| format!("Filament slot {slot} is out of range"))?,
            material,
            color_hex: source_color(slot),
            z_range_mm,
        });
    }

    let mut profile = u1_profile.clone();
    let mut solver_profile = profile.clone();
    if opts.preserve_source_loadout {
        let mut heads = profile.effective_toolheads();
        let free = load_source_filaments(&mut heads, &source_slots);
        // The solver sees only the used spools, so a spare that looks alike cannot take over.
        let mut used = heads.clone();
        for (head, free) in used.iter_mut().zip(free) {
            head.loaded &= !free;
        }
        if free.contains(&false) {
            solver_profile.toolheads = Some(used);
        }
        for (slot, head) in (1usize..)
            .zip(&mut heads)
            .filter(|(slot, _)| free[slot - 1])
        {
            if let Some(kind) = source_materials
                .get(slot - 1)
                .and_then(|m| try_parse_filament_kind(m))
            {
                load_spool(head, kind, source_color(slot));
            }
        }
        profile.toolheads = Some(heads);
    }
    let mut heads = profile.effective_toolheads();
    let mut mapped_slots = solve_u1_slot_mapping(&source_slots, &solver_profile)?;
    // A user-provided polymer list has no spool colors. Carry the authored colors
    // through the assignment instead of exporting the profile's display defaults.
    if !opts.preserve_source_loadout && u1_profile.toolheads.is_some() {
        let mut assigned = [false; 4];
        for mapping in &mut mapped_slots {
            let h = usize::from(mapping.assigned_toolhead);
            if mapping.docked_reload_at_z_mm.is_some() {
                continue;
            }
            if !assigned[h]
                && source_colors
                    .get(usize::from(mapping.source_slot) - 1)
                    .is_some_and(|color| !color.trim().is_empty())
            {
                heads[h].color_hex.clone_from(&mapping.source_hex);
                assigned[h] = true;
            }
            if assigned[h] {
                mapping.u1_hex.clone_from(&heads[h].color_hex);
                mapping.delta_e00 =
                    crate::bambu_color::delta_e00_hex(&mapping.source_hex, &mapping.u1_hex);
            }
        }
    }
    profile.toolheads = Some(heads.clone());
    warnings.extend(mapping_warnings(&mapped_slots));
    warnings.extend(bed_window_warnings(&mapped_slots, &structural_slots));

    // Pass 2: rewrite every one of those places through the same mapping.
    let bed = SourceBed::from_settings(&ps);
    let target = [
        (u1_profile.bed_um[0] as f64 / 1000.0).max(200.0),
        (u1_profile.bed_um[1] as f64 / 1000.0).max(200.0),
    ];
    for (key, mut xml) in models {
        if painted_count > 0 {
            xml = remap_triangle_paint(&xml, &mapped_slots).map_err(|e| format!("{key}: {e}"))?;
        }
        if key == ROOT_MODEL {
            xml = rebase_build_items(
                &xml,
                &layout,
                bed,
                target,
                plain.then_some(translation.unwrap_or_default()),
            );
        }
        archive.insert(key, xml.into_bytes());
    }
    if let Some(xml) = &raw_model_settings {
        let next = remap_model_settings_extruders(xml, &mapped_slots);
        archive.insert(MODEL_SETTINGS.to_owned(), next.into_bytes());
    } else if head_or_primary(&mapped_slots, 1) != 1 {
        let head = head_or_primary(&mapped_slots, 1);
        let mut config = String::from("<config>");
        for id in layout.objects.keys() {
            config.push_str(&format!(
                r#"<object id="{}"><metadata key="extruder" value="{head}"/></object>"#,
                crate::escape_xml(id)
            ));
        }
        config.push_str("</config>");
        archive.insert(MODEL_SETTINGS.into(), config.into_bytes());
    }
    if let Some(xml) = &raw_ranges {
        let next = map_height_range_slots(xml, |slot| head_or_primary(&mapped_slots, slot));
        archive.insert(HEIGHT_RANGES.to_owned(), next.into_bytes());
    }
    if !raw_layers.is_empty() {
        let next = sanitize_layer_gcode_xml(&raw_layers, &mapped_slots);
        archive.insert(LAYER_GCODE.to_owned(), next.into_bytes());
    }

    let mut zones: Vec<AmsZoneAssignment> = mapped_slots
        .iter()
        .map(|m| AmsZoneAssignment {
            extruder: m.assigned_toolhead + 1,
            label: format!("T{} {}", m.assigned_toolhead, m.u1_material),
            color_hex: m.u1_hex.clone(),
            feature_ids: Vec::new(),
            // A height range marks model regions. A support-only filament has none, so it
            // cannot weld to a zero-gap interface of its own polymer.
            z_range_um: model_slots
                .contains(&usize::from(m.source_slot))
                .then(|| m.z_range_mm.map(|z| (z * 1000.0).round() as i64)),
        })
        .collect();
    // Support-only slots must never become the primary structural material.
    zones.sort_by_key(|zone| zone.z_range_um.is_none());
    let mut synth_doc = DesignDoc::empty();
    synth_doc.printer_profile = profile;
    if let Some(zone) = zones.first() {
        synth_doc.printer_profile.filament = heads[usize::from(zone.extruder - 1)].filament;
    }
    // Same order as `zones`, so the first model head is the primary structural one.
    let model_heads: Vec<(u8, FilamentKind)> = mapped_slots
        .iter()
        .filter(|m| model_slots.contains(&usize::from(m.source_slot)))
        .map(|m| (m.assigned_toolhead + 1, parse_filament_kind(&m.u1_material)))
        .collect();
    let pick = pick_release_head(&heads, &model_heads);
    let candidate = pick.as_ref().ok().copied().filter(|_| wants_support);
    let mut laws = compute_u1_survival_laws(&synth_doc, &zones, false);
    if let Some(head) = candidate.filter(|_| opts.zero_scar_supports) {
        laws.zero_scar_support_extruder = Some(head);
        // The release polymer stands on the bed too, so it must not soften there.
        let ceiling = heads[usize::from(head - 1)]
            .filament
            .bed_softening_ceiling_c();
        laws.reconciled_bed_temp_c = laws.reconciled_bed_temp_c.min(ceiling);
    }

    let needs_swaps =
        painted_count > 0 || !swaps.is_empty() || plates.iter().any(|p| p.slots.len() > 1);
    patch_u1_project_settings(
        &mut ps,
        &U1SettingsPatch {
            heads: &heads,
            donors: filament_donors(
                &mapped_slots,
                &heads,
                &source_materials,
                opts.preserve_source_loadout,
            ),
            source_count,
            mapped_slots: &mapped_slots,
            zones: &zones,
            laws: &laws,
            wants_support,
            needs_swaps,
            shift: bed.shift_to(target, 0, 1),
        },
    );
    if opts.enable_supports {
        enable_supports(
            &mut ps,
            source_support,
            laws.primary_structural_extruder,
            laws.zero_scar_support_extruder,
        );
    }
    // The settings are final now, so check them as written instead of trusting the plan above.
    let structural_heads: Vec<u8> = mapped_slots
        .iter()
        .filter(|m| structural_slots.contains(&usize::from(m.source_slot)))
        .map(|m| m.assigned_toolhead + 1)
        .collect();
    let mut final_model_settings = read_text(&archive, MODEL_SETTINGS)?;
    let conflict = finalize_support_contacts(
        &mut ps,
        &mut final_model_settings,
        &heads,
        &structural_heads,
        laws.zero_scar_support_extruder.is_some(),
    );
    let (mut pick, mut candidate) = (pick, candidate);
    if let Some(reason) = conflict {
        if let Some(xml) = final_model_settings {
            archive.insert(MODEL_SETTINGS.to_owned(), xml.into_bytes());
        }
        if laws.zero_scar_support_extruder.take().is_some() {
            pick = Err(reason.clone());
            candidate = None;
        }
        warnings.push(reason);
    }
    let active = candidate.filter(|&head| {
        slot_value(ps.get("support_interface_filament")) == Some(head.into())
            && ps
                .get("support_top_z_distance")
                .is_some_and(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()) == Some(0.0))
            && (!ps.contains_key("support_interface_top_layers")
                || slot_value(ps.get("support_interface_top_layers")).is_some())
            && (!ps.contains_key("enable_support_interface")
                || is_enabled(ps.get("enable_support_interface")))
    });
    let support_status = SupportStatus::new(wants_support, candidate, active);
    let release_support = opts
        .zero_scar_supports
        .then(|| ReleaseSupportStatus::requested(wants_support, &pick, active, &heads));
    let changed_settings = setting_changes(&source_settings, &ps);
    let holds_gcode = |value: &Value| match value {
        Value::Array(items) => items
            .iter()
            .any(|v| v.as_str().is_none_or(|s| !s.trim().is_empty())),
        other => other.as_str().is_none_or(|s| !s.trim().is_empty()),
    };
    let own_gcode: Vec<(&String, &Value)> = source_settings
        .iter()
        .filter(|(k, v)| k.ends_with("_gcode") && holds_gcode(v))
        .collect();
    let removed_gcode_settings: Vec<String> = own_gcode
        .iter()
        .filter(|(k, _)| !ps.contains_key(*k))
        .map(|(k, _)| (*k).clone())
        .collect();
    let mut gcode_note = String::new();
    if !removed_gcode_settings.is_empty() {
        let count = removed_gcode_settings.len();
        let plural = if count == 1 { "" } else { "s" };
        gcode_note = format!(
            ", removed {count} G-code setting{plural} ({})",
            removed_gcode_settings.join(", ")
        );
    } else if keeps_own_gcode(&source_settings) && !own_gcode.is_empty() {
        gcode_note = ", kept the U1 G-code already in the project".to_owned();
    }
    let other: Vec<&SettingChange> = changed_settings
        .iter()
        .filter(|c| !removed_gcode_settings.contains(&c.key))
        .collect();
    let other_changes = other.len();
    let change_list = if other.is_empty() {
        String::new()
    } else {
        format!(" ({})", describe_changes(other.into_iter()))
    };
    archive.insert(
        PROJECT_SETTINGS.to_owned(),
        serde_json::to_string(&ps)
            .map_err(|e| e.to_string())?
            .into_bytes(),
    );

    let reloads = mapped_slots
        .iter()
        .filter(|m| m.docked_reload_at_z_mm.is_some())
        .count();
    let summary = format!(
        "Converted {} ({} plate, {} objects, {} tris, {} painted) -> Snapmaker U1 ({} slots mapped, {} Bambu commands stripped{gcode_note}, {other_changes} print settings set or changed{change_list}, bed {}°C{}{}{})",
        source_slicer,
        layout.plate_count,
        object_count,
        triangle_count,
        painted_count,
        mapped_slots.len(),
        stripped_gcode_tokens.len(),
        laws.reconciled_bed_temp_c,
        laws.zero_scar_support_extruder
            .map_or_else(String::new, |ext| format!(
                ", T{} 0mm zero-scar support",
                ext - 1
            )),
        if reloads > 0 {
            format!(", {reloads} head reload pause(s)")
        } else {
            String::new()
        },
        if warnings.is_empty() {
            String::new()
        } else {
            format!(", {} warning(s)", warnings.len())
        },
    );

    let entries: Vec<(&str, &[u8])> = archive
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let output_bytes = write_pkzip_stored_bytes(&entries);

    Ok(BambuTranspileReceipt {
        support_status,
        release_support,
        auto_centered: translation.is_some(),
        output_bytes,
        source_slicer,
        plate_count: layout.plate_count,
        object_count,
        triangle_count,
        preserved_paint_triangles: painted_count,
        preserved_modifiers: layout.modifiers,
        stripped_gcode_tokens,
        removed_gcode_settings,
        changed_settings,
        mapped_slots,
        assumed_object_filaments,
        polymer_warnings: warnings,
        reconciled_bed_temp_c: laws.reconciled_bed_temp_c,
        summary,
    })
}

fn read_text(archive: &BTreeMap<String, Vec<u8>>, name: &str) -> Result<Option<String>, String> {
    archive
        .get(name)
        .map(|bytes| {
            String::from_utf8(bytes.clone()).map_err(|_| format!("{name} is not UTF-8 text"))
        })
        .transpose()
}

fn json_str_vec(map: &Map<String, Value>, key: &str) -> Vec<String> {
    match map.get(key) {
        // Keep unreadable entries as blanks so later slots do not slide down.
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

fn is_enabled(value: Option<&Value>) -> bool {
    match value {
        Some(Value::String(v)) => v == "1" || v.eq_ignore_ascii_case("true"),
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

/// True when a numeric setting is absent, negative (Bambu `-1` auto), or non-numeric.
fn is_negative_setting(value: Option<&Value>) -> bool {
    match value {
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .is_ok_and(|n| !n.is_finite() || n < 0.0),
        Some(Value::Number(n)) => n.as_f64().is_none_or(|v| !v.is_finite() || v < 0.0),
        _ => false,
    }
}

/// A 1-based filament slot stored as a JSON string or number. `0` means default.
fn slot_value(value: Option<&Value>) -> Option<usize> {
    let slot = match value? {
        Value::String(s) => s.trim().parse::<usize>().ok()?,
        Value::Number(n) => usize::try_from(n.as_u64()?).ok()?,
        _ => return None,
    };
    (slot >= 1).then_some(slot)
}

fn load_spool(head: &mut ToolheadSlot, kind: FilamentKind, color_hex: String) {
    head.filament = kind;
    head.filament_settings_id = None;
    head.color_hex = color_hex;
    head.max_volumetric_flow_mm3_s = kind.max_safe_flow_mm3_s(head.nozzle_diameter_um);
    head.loaded = true;
}

/// Puts the used source filaments on the heads. Slots 1..4 keep their own number and others
/// take the free heads in print order. Returns which heads are still free.
fn load_source_filaments(heads: &mut [ToolheadSlot; 4], slots: &[SourceSlot]) -> [bool; 4] {
    let mut order: Vec<&SourceSlot> = slots.iter().collect();
    order.sort_by(|a, b| {
        a.z_range_mm[0]
            .total_cmp(&b.z_range_mm[0])
            .then(a.slot.cmp(&b.slot))
    });
    order.truncate(heads.len());
    let (own, moved): (Vec<&SourceSlot>, Vec<&SourceSlot>) =
        order.into_iter().partition(|s| usize::from(s.slot) <= 4);
    let mut free = [true; 4];
    for slot in own.into_iter().chain(moved) {
        let wanted = usize::from(slot.slot) - 1;
        let Some(h) = (wanted < 4)
            .then_some(wanted)
            .or_else(|| free.iter().position(|&f| f))
        else {
            continue;
        };
        free[h] = false;
        load_spool(
            &mut heads[h],
            parse_filament_kind(&slot.material),
            slot.color_hex.clone(),
        );
    }
    free
}

fn mapping_warnings(mapped: &[TranspiledSlotMapping]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, m) in mapped.iter().enumerate() {
        let head = m.assigned_toolhead + 1;
        let (source, loaded) = (
            parse_filament_kind(&m.source_material),
            parse_filament_kind(&m.u1_material),
        );
        if source != loaded {
            out.push(format!(
                "Slot {} ({}) mapped to Head {head} ({}): polymer mismatch. Load {} on Head {head} or select a matching loadout.",
                m.source_slot,
                source.slicer_label(),
                loaded.slicer_label(),
                source.slicer_label(),
            ));
        }
        if let Some(z) = m.docked_reload_at_z_mm {
            out.push(format!(
                "Head {head} needs a manual reload at Z {z:.2} mm. The print pauses there: load {} {} (source slot {}), purge, then resume. Restore the original filament before printing again.",
                m.u1_material, m.source_hex, m.source_slot,
            ));
        } else if let Some(other) = mapped[..i].iter().find(|o| {
            o.assigned_toolhead == m.assigned_toolhead && o.docked_reload_at_z_mm.is_none()
        }) {
            out.push(format!(
                "Slots {} and {} hold the same polymer in nearly the same color and share Head {head}.",
                other.source_slot, m.source_slot,
            ));
        }
    }
    out
}

/// Uses the same bed limits as `split`. A filament that only prints supports does not have to
/// stick to the bed, but the bed must still not soften it.
fn bed_window_warnings(
    mapped: &[TranspiledSlotMapping],
    structural_slots: &BTreeSet<usize>,
) -> Vec<String> {
    let mut kinds = BTreeMap::<FilamentKind, bool>::new();
    for m in mapped {
        *kinds
            .entry(parse_filament_kind(&m.u1_material))
            .or_default() |= structural_slots.contains(&usize::from(m.source_slot));
    }
    let kinds: Vec<(FilamentKind, bool)> = kinds.into_iter().collect();
    let mut out = Vec::new();
    for (i, &(a, a_model)) in kinds.iter().enumerate() {
        for &(b, b_model) in &kinds[i + 1..] {
            let ((a0, a1), (b0, b1)) = (a.bed_window_c(), b.bed_window_c());
            if (a_model && a0 > b1) || (b_model && b0 > a1) {
                out.push(format!(
                    "{} (bed {a0} to {a1} °C) and {} (bed {b0} to {b1} °C) have no shared bed temperature. The cooler limit is used, so the hotter polymer may lift. Print them separately.",
                    a.slicer_label(),
                    b.slicer_label(),
                ));
            }
        }
    }
    out
}

/// Chooses whose tuning each head inherits: the filament mapped to it, else its own source slot
/// when the source loadout is kept, else any source filament of the same polymer, else an
/// unmatched stand-in.
fn filament_donors(
    mapped: &[TranspiledSlotMapping],
    heads: &[ToolheadSlot; 4],
    source_materials: &[String],
    keep_own_slot: bool,
) -> [FilamentDonor; 4] {
    std::array::from_fn(|h| {
        let holds_same_polymer = |i: usize| {
            source_materials
                .get(i)
                .is_some_and(|m| try_parse_filament_kind(m) == Some(heads[h].filament))
        };
        let own = mapped
            .iter()
            .filter(|m| usize::from(m.assigned_toolhead) == h && m.docked_reload_at_z_mm.is_none())
            .min_by(|a, b| a.z_range_mm[0].total_cmp(&b.z_range_mm[0]))
            .or(mapped.first())
            .map_or(0, |m| usize::from(m.source_slot).saturating_sub(1));
        let assigned_here = mapped.iter().any(|m| {
            usize::from(m.assigned_toolhead) == h && usize::from(m.source_slot) == own + 1
        });
        if assigned_here && holds_same_polymer(own) {
            return FilamentDonor {
                index: own,
                matched: true,
            };
        }
        let own_slot = keep_own_slot
            .then_some(h)
            .filter(|&i| holds_same_polymer(i));
        match own_slot.or_else(|| (0..source_materials.len()).find(|&i| holds_same_polymer(i))) {
            Some(index) => FilamentDonor {
                index,
                matched: true,
            },
            None => FilamentDonor {
                index: own,
                matched: false,
            },
        }
    })
}

struct U1SettingsPatch<'a> {
    heads: &'a [ToolheadSlot; 4],
    donors: [FilamentDonor; 4],
    source_count: usize,
    mapped_slots: &'a [TranspiledSlotMapping],
    zones: &'a [AmsZoneAssignment],
    laws: &'a U1SurvivalLaws,
    wants_support: bool,
    needs_swaps: bool,
    /// Rigid plate shift, which also moves the prime tower.
    shift: [f64; 2],
}

fn patch_u1_project_settings(ps: &mut Map<String, Value>, patch: &U1SettingsPatch<'_>) {
    let (heads, laws) = (patch.heads, patch.laws);
    let text = |s: &str| Value::String(s.to_owned());
    let per_head = |f: &dyn Fn(&ToolheadSlot) -> String| string_array(heads.iter().map(f));

    let keep_gcode = keeps_own_gcode(ps);
    crate::project_settings::claim_u1_printer(ps, heads[0].nozzle_diameter_um, keep_gcode);

    let flows = string_array(heads.iter().zip(patch.donors).map(|(h, donor)| {
        let mut cap = h.max_volumetric_flow_mm3_s;
        if donor.matched {
            let mut matched_named_preset = false;
            if let Some(name) = ps
                .get("filament_settings_id")
                .and_then(|v| v.get(donor.index))
                .and_then(Value::as_str)
                && let Some(preset_cap) = h
                    .filament
                    .named_preset_flow_limit(name, h.nozzle_diameter_um)
            {
                cap = preset_cap;
                matched_named_preset = true;
            }
            if !matched_named_preset
                && let Some(name) = ps
                    .get("filament_type")
                    .and_then(|v| v.get(donor.index))
                    .and_then(Value::as_str)
            {
                let preset_cap = h.filament.preset_flow_limit(name, h.nozzle_diameter_um);
                cap = if h.filament == FilamentKind::TPU
                    && FilamentKind::is_high_flow_tpu_preset(name)
                {
                    cap.max(preset_cap)
                } else {
                    cap.min(preset_cap)
                };
            }
            if let Some(values) = ps
                .get("filament_max_volumetric_speed")
                .and_then(Value::as_array)
            {
                let stride = (values.len() / patch.source_count.max(1)).max(1);
                for v in values.iter().skip(donor.index * stride).take(stride) {
                    if let Some(limit) = v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
                        && limit.is_finite()
                        && limit > 0.0
                    {
                        cap = cap.min(limit);
                    }
                }
            }
        }
        if h.filament_settings_id.is_some() {
            cap = cap.min(h.max_volumetric_flow_mm3_s);
        }
        cap.to_string()
    }));
    permute_filament_tables(ps, patch.source_count, &patch.donors, heads);
    ps.insert(
        "nozzle_diameter".into(),
        per_head(&|h| format!("{:.2}", h.nozzle_diameter_um as f64 / 1000.0)),
    );
    if heads.iter().any(|head| head.filament_settings_id.is_some()) {
        let ids = ps.get("filament_settings_id");
        let names = string_array(heads.iter().enumerate().map(|(i, head)| {
            head.filament_settings_id
                .clone()
                .or_else(|| Some(ids?.get(i)?.as_str()?.to_owned()))
                .unwrap_or_else(|| format!("Generic {}", head.filament.slicer_label()))
        }));
        ps.insert("filament_settings_id".into(), names);
    }
    ps.insert(
        "filament_type".into(),
        per_head(&|h| h.filament.slicer_label().to_owned()),
    );
    ps.insert("filament_colour".into(), per_head(&|h| h.color_hex.clone()));
    ps.insert("extruder_colour".into(), per_head(&|h| h.color_hex.clone()));
    ps.insert("filament_max_volumetric_speed".into(), flows);
    ps.insert(
        "filament_adhesiveness_category".into(),
        crate::project_settings::categories(heads),
    );
    ps.insert(
        "filament_density".into(),
        per_head(&|h| format!("{:.2}", h.filament.density_g_cm3())),
    );
    ps.insert("flush_multiplier".into(), text("0.15"));
    ps.insert(
        "flush_volumes_matrix".into(),
        string_array(flush_volumes_matrix(patch.zones)),
    );

    let bed = per_head(&|_| laws.reconciled_bed_temp_c.to_string());
    ps.insert("curr_bed_type".into(), text(BED_TYPE));
    for key in PLATE_TEMP_KEYS {
        ps.insert(key.to_owned(), bed.clone());
        ps.insert(format!("{key}_initial_layer"), bed.clone());
    }

    for (key, delta) in [
        ("wipe_tower_x", patch.shift[0]),
        ("wipe_tower_y", patch.shift[1]),
    ] {
        if let Some(value) = ps.get_mut(key) {
            shift_coordinate(value, delta);
        }
    }
    let needs_tower = patch.needs_swaps || laws.zero_scar_support_extruder.is_some();
    let tower_head = laws.primary_structural_extruder.to_string();
    ps.insert(
        "enable_prime_tower".into(),
        text(if needs_tower { "1" } else { "0" }),
    );
    ps.insert("wipe_tower_filament".into(), text(&tower_head));
    // Pin prime_tower_wall_extruder alongside wipe_tower_filament so Snapmaker Orca 2.4.3
    // does not inherit a different slot for the prime tower shell on 3- or 4-head plates.
    ps.insert("prime_tower_wall_extruder".into(), text(&tower_head));
    // Sparse prime towers can drop the toolhead into the part on U1 (Snapmaker/OrcaSlicer#966).
    ps.insert("wipe_tower_no_sparse_layers".into(), text("0"));
    if ps.get("prime_tower_brim_width").is_none()
        || is_negative_setting(ps.get("prime_tower_brim_width"))
    {
        ps.insert(
            "prime_tower_brim_width".into(),
            text(if needs_tower { "8" } else { "3" }),
        );
    }
    if is_negative_setting(ps.get("tree_support_wall_count")) {
        ps.insert("tree_support_wall_count".into(), text("0"));
    }
    ps.remove("prime_tower_wall_type");
    ps.insert("wipe_tower_wall_type".into(), text("rib"));
    ps.insert("elefant_foot_compensation".into(), text("0"));
    if needs_tower {
        crate::project_settings::ensure_tower_brim(ps);
    }
    ps.insert("ooze_prevention".into(), text("1"));
    ps.insert(
        "idle_temperature".into(),
        string_array(laws.idle_standby_temps_c.iter().map(ToString::to_string)),
    );

    // Snapmaker Orca requires 1..=4 for structural filament selectors ("0" is rejected).
    for key in [
        "wall_filament",
        "sparse_infill_filament",
        "solid_infill_filament",
    ] {
        if let Some(raw) = ps.get(key) {
            let slot = slot_value(Some(raw)).unwrap_or(1);
            ps.insert(
                key.into(),
                text(&head_or_primary(patch.mapped_slots, slot).to_string()),
            );
        }
    }
    // Support filament selectors keep "0" (default / inherit) valid when present.
    for key in ["support_filament", "support_interface_filament"] {
        if let Some(slot) = slot_value(ps.get(key)) {
            ps.insert(
                key.into(),
                text(&head_or_primary(patch.mapped_slots, slot).to_string()),
            );
        }
    }

    if !patch.wants_support {
        ps.insert("enable_support".into(), text("0"));
        for key in [
            "support_interface_filament",
            "support_filament",
            "support_top_z_distance",
            "support_bottom_z_distance",
        ] {
            ps.remove(key);
        }
        return;
    }
    ps.insert("enable_support".into(), text("1"));
    if let Some(ext) = laws.zero_scar_support_extruder {
        // Only the contact layers use the release polymer. The support body stays as authored.
        write_release_interface(ps, ext, heads);
    }
}

/// Moves a coordinate stored as a string, a number, or one entry per plate.
fn shift_coordinate(value: &mut Value, delta: f64) {
    match value {
        Value::Array(entries) => entries.iter_mut().for_each(|v| shift_coordinate(v, delta)),
        Value::String(s) => {
            if let Ok(at) = s.trim().parse::<f64>() {
                *s = format!("{:.3}", at + delta);
            }
        }
        Value::Number(n) => {
            if let Some(at) = n.as_f64() {
                *value = serde_json::json!(at + delta);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "bambu_transpiler_tests.rs"]
mod tests;
