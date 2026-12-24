//! Bounded STL input. The same indexed mesh supplies the archive and its dimensions.
use crate::{
    AmsZoneAssignment, BambuConvertReport, BambuTranspileReceipt, ReleaseSupportStatus,
    SupportStatus,
    bambu_color::try_parse_filament_kind,
    build_project_settings_json,
    project_settings::{
        PLATE_TEMP_KEYS, enable_supports, pick_release_head, string_array, write_release_interface,
    },
    zip::package_3mf_zip,
};
use drawplate_contracts::{DesignDoc, PrinterProfile, ToolheadSlot, TranspiledSlotMapping};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::HashMap, fmt::Write};

/// Head loadout assumed when [`StlConvertOptions::polymers`] is not given.
const DEFAULT_POLYMERS: [&str; 4] = ["PLA", "PETG", "PLA", "TPU"];
const HEAD_COLORS: [&str; 4] = ["#1C1C1A", "#5B5A54", "#BA3A14", "#2F6B57"];

/// Options for [`convert_stl_bytes`]. Missing fields use a 0.4 mm nozzle, Head 1 and millimetres.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StlConvertOptions {
    pub nozzle_mm: Option<f64>,
    /// Material on Head 1 to Head 4. Defaults to PLA, PETG, PLA, TPU.
    pub polymers: Option<[String; 4]>,
    /// 1-based head that prints the model.
    pub target_head: Option<u8>,
    pub unit_scale: Option<f64>,
    pub enable_supports: bool,
    /// Print the support contact layers from a free head whose polymer peels off the model.
    pub zero_scar_supports: bool,
}

/// Support settings for a package whose owner asked for supports.
struct SupportPlan {
    release: Option<u8>,
    bed_c: u16,
}

const MAX_TRIANGLES: usize = 500_000;
const TOO_LARGE: &str = "This STL has too many triangles for browser preview (limit 500,000). Open it directly in Snapmaker Orca to slice it.";
const INVALID: &str = "This STL needs complete triangles with finite coordinates.";

fn count(bytes: &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(80..84)?.try_into().ok()?) as usize)
}

fn binary(bytes: &[u8]) -> bool {
    let Some(n) = count(bytes) else { return false };
    n > 0
        && n.checked_mul(50) == Some(bytes.len() - 84)
        && !std::str::from_utf8(&bytes[84..]).is_ok_and(|s| {
            let s = s.trim_start();
            ["facet normal", "endsolid"].iter().any(|key| {
                s.get(..key.len())
                    .is_some_and(|t| t.eq_ignore_ascii_case(key))
            })
        })
}

fn ascii(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}')
        .trim_start();
    if !text.get(..5)?.eq_ignore_ascii_case("solid") {
        return None;
    }
    let (mut facet, mut normal, mut vertex, mut end) = (false, false, false, false);
    for word in text[5..].split_ascii_whitespace() {
        normal |= facet && word.eq_ignore_ascii_case("normal");
        facet = word.eq_ignore_ascii_case("facet");
        vertex |= word.eq_ignore_ascii_case("vertex");
        end |= word.eq_ignore_ascii_case("endfacet") || word.eq_ignore_ascii_case("endsolid");
        if normal && vertex && end {
            return Some(text);
        }
    }
    None
}

pub fn kind(bytes: &[u8]) -> Option<&'static str> {
    if binary(bytes) {
        Some("stl_binary")
    } else {
        ascii(bytes).map(|_| "stl_ascii")
    }
}

#[derive(Default)]
struct Mesh {
    vertices: Vec<[f32; 3]>,
    faces: Vec<[u32; 3]>,
}

fn parse(bytes: &[u8]) -> Result<Mesh, String> {
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(TOO_LARGE.into());
    }
    let mut mesh = Mesh::default();
    let mut indices = HashMap::new();
    let mut add = |face: [[f32; 3]; 3]| -> Result<(), String> {
        if mesh.faces.len() >= MAX_TRIANGLES {
            return Err(TOO_LARGE.into());
        }
        if !face.iter().flatten().all(|x| x.is_finite()) {
            return Err(INVALID.into());
        }
        let keys = face.map(|v| v.map(|x| if x == 0.0 { 0 } else { x.to_bits() }));
        // CAD exports often hold a few facets with two equal corners. They cover no area, so
        // leaving them out changes nothing. Their points must not end up in the mesh either.
        if keys[0] == keys[1] || keys[0] == keys[2] || keys[1] == keys[2] {
            return Ok(());
        }
        let tri = std::array::from_fn(|i| {
            *indices.entry(keys[i]).or_insert_with(|| {
                mesh.vertices.push(face[i]);
                (mesh.vertices.len() - 1) as u32
            })
        });
        mesh.faces.push(tri);
        Ok(())
    };
    if binary(bytes) {
        if count(bytes).unwrap() > MAX_TRIANGLES {
            return Err(TOO_LARGE.into());
        }
        for record in bytes[84..].as_chunks::<50>().0 {
            let coords = record[12..48].as_chunks::<4>().0;
            add(std::array::from_fn(|i| {
                std::array::from_fn(|k| f32::from_le_bytes(coords[3 * i + k]))
            }))?;
        }
    } else if let Some(text) = ascii(bytes) {
        let mut words = text.split_ascii_whitespace();
        let mut face = [[0.0; 3]; 3];
        let mut n = 0;
        let mut open = false;
        while let Some(word) = words.next() {
            if word.eq_ignore_ascii_case("facet") {
                if open
                    || !words
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case("normal"))
                {
                    return Err(INVALID.into());
                }
                open = true;
            } else if word.eq_ignore_ascii_case("vertex") {
                if !open || n >= 3 {
                    return Err(INVALID.into());
                }
                for c in &mut face[n] {
                    *c = words.next().ok_or(INVALID)?.parse().map_err(|_| INVALID)?;
                }
                n += 1;
            } else if word.eq_ignore_ascii_case("endfacet") {
                if n != 3 {
                    return Err(INVALID.into());
                }
                add(face)?;
                n = 0;
                open = false;
            }
        }
        if open {
            return Err(INVALID.into());
        }
    } else if count(bytes).is_some_and(|n| n > MAX_TRIANGLES) && std::str::from_utf8(bytes).is_err()
    {
        return Err(TOO_LARGE.into());
    }
    if mesh.faces.is_empty() {
        return Err(INVALID.into());
    }
    Ok(mesh)
}

// A single model object, with a real Orca extruder assignment even if multiple heads carry PLA.
fn package(
    mesh: Mesh,
    name: &str,
    profile: &PrinterProfile,
    head: u8,
    height: f64,
    bridge: bool,
    supports: Option<&SupportPlan>,
) -> Vec<u8> {
    let mut xml = String::with_capacity(mesh.vertices.len() * 48 + mesh.faces.len() * 48 + 512);
    write!(xml,r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">Drawplate</metadata><resources><object id="1" name="{name}" type="model"><mesh><vertices>"#).unwrap();
    for [x, y, z] in mesh.vertices {
        write!(xml, r#"<vertex x="{x}" y="{y}" z="{z}"/>"#).unwrap();
    }
    xml.push_str("</vertices><triangles>");
    for [a, b, c] in mesh.faces {
        write!(xml, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#).unwrap();
    }
    xml.push_str(
        r#"</triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#,
    );
    let config = format!(
        r#"<config><object id="1"><metadata key="name" value="{name}"/><metadata key="extruder" value="{head}"/></object></config>"#
    );
    let mut doc = DesignDoc::empty();
    doc.printer_profile = profile.clone();
    doc.printer_profile.toolheads = Some(profile.effective_toolheads());
    let slot = &profile.effective_toolheads()[usize::from(head - 1)];
    doc.printer_profile.filament = slot.filament;
    doc.zero_scar_support = Some(false);
    let zone = AmsZoneAssignment {
        extruder: head,
        label: name.into(),
        color_hex: slot.color_hex.clone(),
        feature_ids: vec![],
        z_range_um: Some([0, (height * 1000.0).round() as i64]),
    };
    let mut settings = build_project_settings_json(&doc, bridge, &[zone], &[]);
    if bridge {
        let mut ps: serde_json::Value = serde_json::from_str(&settings).unwrap();
        ps["support_interface_filament"] = "4".into();
        ps["enable_prime_tower"] = "1".into();
        settings = ps.to_string();
    }
    if let Some(plan) = supports {
        let mut ps: Map<String, Value> = serde_json::from_str(&settings).unwrap();
        if let Some(release) = plan.release {
            write_release_interface(&mut ps, release, &profile.effective_toolheads());
        }
        enable_supports(&mut ps, false, head, plan.release);
        let bed = string_array((0..4).map(|_| plan.bed_c.to_string()));
        for key in PLATE_TEMP_KEYS {
            ps.insert(key.to_owned(), bed.clone());
            ps.insert(format!("{key}_initial_layer"), bed.clone());
        }
        settings = Value::Object(ps).to_string();
    }
    package_3mf_zip(&xml, &config, &settings, None)
}

/// Builds the U1 profile for a nozzle size and a four-head material list.
fn loadout_profile(nozzle_mm: f64, polymers: [&str; 4]) -> Result<PrinterProfile, String> {
    let nozzle_um = if (nozzle_mm - 0.4).abs() < 0.01 {
        400
    } else if (nozzle_mm - 0.6).abs() < 0.01 {
        600
    } else {
        return Err(format!(
            "Unsupported nozzle diameter {nozzle_mm:.2} mm. Choose 0.40 mm or 0.60 mm."
        ));
    };
    let mut heads: Vec<ToolheadSlot> = Vec::with_capacity(4);
    for (index, name) in (0u8..).zip(polymers) {
        let kind = try_parse_filament_kind(name)
            .ok_or_else(|| format!("Unknown material '{name}' for Head {}.", index + 1))?;
        let [mut slot, ..] = PrinterProfile::default_u1_toolheads(kind, nozzle_um, 0, 0);
        slot.index = index;
        slot.color_hex = HEAD_COLORS[usize::from(index)].to_owned();
        slot.max_volumetric_flow_mm3_s = kind.preset_flow_limit(name, nozzle_um);
        slot.filament_settings_id = kind
            .named_preset_flow_limit(name, nozzle_um)
            .map(|_| name.trim().to_owned());
        heads.push(slot);
    }
    let mut profile = PrinterProfile::snapmaker_u1();
    profile.nozzle_um = nozzle_um;
    profile.filament = heads[0].filament;
    profile.toolheads = heads.try_into().ok();
    Ok(profile)
}

/// Converts an STL to a centered U1 project, with optional supports.
///
/// The flag is true when the part is so small that the file may not be in millimetres.
pub fn convert_stl_bytes(
    bytes: &[u8],
    opts: &StlConvertOptions,
) -> Result<(BambuConvertReport, bool), String> {
    let polymers = match &opts.polymers {
        Some(names) => names.each_ref().map(String::as_str),
        None => DEFAULT_POLYMERS,
    };
    let profile = loadout_profile(opts.nozzle_mm.unwrap_or(0.4), polymers)?;
    prepare_with_supports(
        bytes,
        &profile,
        opts.target_head.unwrap_or(1),
        opts.unit_scale.unwrap_or(1.0),
        opts.enable_supports,
        opts.zero_scar_supports,
    )
}

/// Centers an STL on the U1 bed with supports off.
pub fn prepare(
    bytes: &[u8],
    profile: &PrinterProfile,
    head: u8,
    scale: f64,
) -> Result<(BambuTranspileReceipt, bool), String> {
    prepare_with_supports(bytes, profile, head, scale, false, false)
}

/// Same as [`prepare`], and it can also turn on normal or easy-peel supports.
pub fn prepare_with_supports(
    bytes: &[u8],
    profile: &PrinterProfile,
    head: u8,
    scale: f64,
    enable_supports: bool,
    zero_scar_supports: bool,
) -> Result<(BambuConvertReport, bool), String> {
    if !(1..=4).contains(&head) {
        return Err("Choose a head from 1 to 4.".into());
    }
    if !scale.is_finite() || scale <= 0.0 {
        return Err("Choose a positive unit scale.".into());
    }
    let mut mesh = parse(bytes)?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for v in &mesh.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k] as f64);
            hi[k] = hi[k].max(v[k] as f64);
        }
    }
    let size: [f64; 3] = std::array::from_fn(|k| (hi[k] - lo[k]) * scale);
    let origin = [135.0 - size[0] * 0.5, 135.0 - size[1] * 0.5, 0.0];
    for v in &mut mesh.vertices {
        for k in 0..3 {
            v[k] = ((v[k] as f64 - lo[k]) * scale + origin[k]) as f32;
            if !v[k].is_finite() {
                return Err(INVALID.into());
            }
        }
    }
    let triangle_count = mesh.faces.len();
    let heads = profile.effective_toolheads();
    let slot = &heads[usize::from(head - 1)];
    let material = slot.filament.slicer_label();
    let pick = pick_release_head(&heads, &[(head, slot.filament)]);
    let candidate = pick.as_ref().ok().copied().filter(|_| enable_supports);
    let release = candidate.filter(|_| zero_scar_supports);
    let mut bed_c = slot
        .filament
        .bed_target_c()
        .min(slot.filament.bed_softening_ceiling_c());
    if let Some(h) = release {
        // The release polymer stands on the bed too, so it must not soften there.
        bed_c = bed_c.min(heads[usize::from(h - 1)].filament.bed_softening_ceiling_c());
    }
    let plan = enable_supports.then_some(SupportPlan { release, bed_c });
    let output_bytes = package(
        mesh,
        "STL model",
        profile,
        head,
        size[2],
        false,
        plan.as_ref(),
    );
    let mapping = TranspiledSlotMapping {
        source_slot: 1,
        source_material: material.into(),
        source_hex: slot.color_hex.clone(),
        assigned_toolhead: head - 1,
        u1_material: material.into(),
        u1_hex: slot.color_hex.clone(),
        delta_e00: 0.0,
        z_range_mm: [0.0, size[2]],
        docked_reload_at_z_mm: None,
    };
    Ok((
        BambuTranspileReceipt {
            auto_centered: true,
            support_status: SupportStatus::new(enable_supports, candidate, release),
            release_support: zero_scar_supports
                .then(|| ReleaseSupportStatus::requested(enable_supports, &pick, release, &heads)),
            output_bytes,
            source_slicer: "STL".into(),
            plate_count: 1,
            object_count: 1,
            triangle_count,
            preserved_paint_triangles: 0,
            preserved_modifiers: 0,
            stripped_gcode_tokens: vec![],
            removed_gcode_settings: vec![],
            changed_settings: vec![],
            mapped_slots: vec![mapping],
            assumed_object_filaments: false,
            polymer_warnings: vec![],
            reconciled_bed_temp_c: bed_c,
            summary: format!("Centered STL on the U1 bed for Head {head} ({material})."),
        },
        size.iter().all(|d| *d < 10.0),
    ))
}

/// Extrude a closed U-shaped profile, leaving a 60 mm unsupported span under the roof.
pub fn generate_showcase_support_3mf() -> Vec<u8> {
    let outline = [
        [95., 0.],
        [105., 0.],
        [105., 30.],
        [165., 30.],
        [165., 0.],
        [175., 0.],
        [175., 36.],
        [95., 36.],
    ];
    let mut mesh = Mesh::default();
    for y in [123., 147.] {
        mesh.vertices.extend(outline.map(|[x, z]| [x, y, z]));
    }
    for [a, b, c] in [
        [0, 1, 2],
        [0, 2, 7],
        [7, 2, 3],
        [7, 3, 6],
        [3, 4, 5],
        [3, 5, 6],
    ] {
        mesh.faces.extend([[a, b, c], [a + 8, c + 8, b + 8]]);
    }
    for i in 0..8 {
        let j = (i + 1) % 8;
        mesh.faces.extend([[i, i + 8, j + 8], [i, j + 8, j]]);
    }
    package(
        mesh,
        "PLA support bridge",
        &PrinterProfile::snapmaker_u1(),
        1,
        36.,
        true,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_counts_nonfinite_coordinates_and_invalid_options() {
        let mut input = vec![0; 134];
        input[80] = 1;
        input[96..100].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(parse(&input).is_err());
        assert!(parse(b"solid\nendsolid").is_err());
        assert!(parse(b"solid test\nfacet normal 0 0 1\nvertex 0 0 0\nendfacet").is_err());
        let profile = PrinterProfile::snapmaker_u1();
        for (h, s) in [(0, 1.), (5, 1.), (1, 0.), (1, f64::INFINITY)] {
            assert!(prepare(&input, &profile, h, s).is_err());
        }
        input.resize(84 + 50 * (MAX_TRIANGLES + 1), 0);
        input[80..84].copy_from_slice(&500_001u32.to_le_bytes());
        assert_eq!(parse(&input).err().unwrap(), TOO_LARGE);
        input.resize(64 * 1024 * 1024 + 1, 0);
        assert_eq!(parse(&input).err().unwrap(), TOO_LARGE);
    }

    fn easy_peel(polymers: [&str; 4]) -> (BambuConvertReport, Value) {
        let opts = StlConvertOptions {
            polymers: Some(polymers.map(str::to_owned)),
            enable_supports: true,
            zero_scar_supports: true,
            ..Default::default()
        };
        let (report, _) = convert_stl_bytes(&crate::build_peel_test_stl(), &opts).unwrap();
        let files = crate::inspect_3mf_zip(&report.output_bytes).unwrap();
        let ps = serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
        (report, ps)
    }

    #[test]
    fn easy_peel_archive_preserves_named_preset_caps() {
        let names = [
            "Snapmaker PLA Matte",
            "Snapmaker PETG HF",
            "Snapmaker TPU 95A HF",
            "Generic TPU 95A HF",
        ];
        let (_, ps) = easy_peel(names);
        assert_eq!(ps["filament_settings_id"], serde_json::json!(names));
        assert_eq!(ps["wipe_tower_wall_type"], "rib");
        assert_eq!(ps["elefant_foot_compensation"], "0");
        assert_eq!(ps["prime_tower_brim_width"], "8");
        let mm = ps["nozzle_diameter"][0]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        for (i, name) in names.iter().enumerate() {
            let kind = try_parse_filament_kind(name).unwrap();
            assert_eq!(
                ps["filament_max_volumetric_speed"][i],
                kind.preset_flow_limit(name, (mm * 1000.0) as i64)
                    .to_string()
            );
        }
    }

    #[test]
    fn easy_peel_uses_the_first_free_head_that_holds_a_release_polymer() {
        for (polymers, head, bed) in [
            (["PLA", "PETG", "PLA", "TPU"], 2u8, "60"),
            (["PLA", "PLA", "PLA", "PETG"], 4, "60"),
            (["PLA", "TPU", "PETG-CF", "PETG"], 3, "60"),
            (["PETG", "TPU", "PLA", "PLA"], 3, "65"),
        ] {
            let (report, ps) = easy_peel(polymers);
            let status = report.release_support.unwrap();
            assert!(
                status.requested && status.applied,
                "{polymers:?}: {}",
                status.reason
            );
            assert_eq!(status.head, Some(head));
            assert_eq!(
                status.material.as_deref(),
                Some(polymers[usize::from(head - 1)])
            );
            assert_eq!(report.support_status.interface_extruder, Some(head));
            assert_eq!(ps["support_interface_filament"], head.to_string());
            for (key, value) in [
                ("enable_support", "1"),
                ("support_type", "normal(auto)"),
                ("support_threshold_angle", "45"),
                ("support_filament", "1"),
                ("support_top_z_distance", "0"),
                ("support_bottom_z_distance", "0"),
                ("support_interface_top_layers", "2"),
                ("support_interface_spacing", "0"),
                ("independent_support_layer_height", "0"),
                ("enable_prime_tower", "1"),
                ("wipe_tower_filament", "1"),
                ("prime_tower_wall_extruder", "1"),
                ("prime_tower_brim_width", "8"),
                ("wipe_tower_no_sparse_layers", "0"),
            ] {
                assert_eq!(ps[key], value, "{key}");
            }
            assert_eq!(ps["filament_type"], serde_json::json!(polymers));
            assert_eq!(
                ps["hot_plate_temp"],
                serde_json::json!([bed, bed, bed, bed])
            );
            for key in [
                "nozzle_temperature",
                "nozzle_temperature_initial_layer",
                "filament_colour",
            ] {
                assert_eq!(ps[key].as_array().unwrap().len(), 4, "{key}");
            }
        }
    }

    #[test]
    fn without_a_release_polymer_supports_stay_normal_and_the_report_says_why() {
        let (report, ps) = easy_peel(["PLA"; 4]);
        let status = report.release_support.unwrap();
        assert!(status.requested && !status.applied);
        assert_eq!((status.head, status.material), (None, None));
        assert_eq!(
            status.reason,
            "Load PETG on an unused head (for example Head 2 or Head 4) for easy-peel supports on PLA."
        );
        assert_eq!(ps["enable_support"], "1");
        assert_eq!(ps["support_filament"], "0");
        assert_eq!(ps["support_interface_filament"], "0");
        assert_eq!(ps["support_top_z_distance"], "0.2");
        assert_eq!(ps["enable_prime_tower"], "0");
    }

    #[test]
    fn stl_options_default_to_supports_off_and_reject_bad_loadouts() {
        let opts: StlConvertOptions = serde_json::from_str("{}").unwrap();
        assert!(!opts.enable_supports && !opts.zero_scar_supports);
        let stl = crate::build_peel_test_stl();
        let (report, small) = convert_stl_bytes(&stl, &opts).unwrap();
        assert!(!small && report.release_support.is_none());
        let files = crate::inspect_3mf_zip(&report.output_bytes).unwrap();
        let ps: Value = serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps["enable_support"], "0");
        assert_eq!(ps["filament_type"], serde_json::json!(DEFAULT_POLYMERS));
        let bad = StlConvertOptions {
            nozzle_mm: Some(0.8),
            ..Default::default()
        };
        assert!(
            convert_stl_bytes(&stl, &bad)
                .unwrap_err()
                .contains("0.80 mm")
        );
        let bad = StlConvertOptions {
            polymers: Some(["PLA", "WOOD?", "PLA", "TPU"].map(str::to_owned)),
            ..Default::default()
        };
        assert!(
            convert_stl_bytes(&stl, &bad)
                .unwrap_err()
                .contains("Head 2")
        );
    }

    #[test]
    fn binary_size_collision_with_text_after_header_is_not_binary() {
        let mut bytes = vec![b' '; 134];
        bytes[80..84].copy_from_slice(&1u32.to_le_bytes());
        bytes[84..96].copy_from_slice(b"facet normal");
        assert!(!binary(&bytes));
    }
}
