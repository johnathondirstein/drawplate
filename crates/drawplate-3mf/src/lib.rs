#![forbid(unsafe_code)]
#![recursion_limit = "256"]

//! Spec-compliant `.3mf` PKZIP container writer, safe-Rust DEFLATE reader,
//! Bambu/AMS-to-Snapmaker-U1 4-head transpiler, and U1 survival-law metadata engine.

pub mod ams_pause;
pub mod asked_vs_got;
pub mod assembly;
pub mod bambu_color;
pub mod bambu_transpiler;
pub mod bambu_xml;
pub mod bug_shrinker;
pub mod fit_check;
pub mod inflate;
pub mod mesh3mf;
pub mod mesh3mf_xform;
pub mod my_u1_fit;
pub mod passport;
pub mod peel_test;
pub mod plate_split;
pub mod ripcord;
pub mod sliced;
pub mod stl;
pub use stl::generate_showcase_support_3mf;
mod insert_park;
pub use insert_park::{insert_park, needs_park};
mod project_settings;
pub use project_settings::{
    SettingChange, adhesion_category, convert_nozzle_mm, project_u1_nozzle_mm,
};
mod tool_caps;
mod tool_parts;
mod translate;
pub use translate::translate_project_3mf_xy;
pub mod u1_assembly;
mod zip;

pub use ams_pause::{
    AmsZoneAssignment, ResolvedInsertPause, build_custom_gcode_per_layer_xml, derive_ams_zones,
    detect_insert_pauses, flush_volumes_matrix, normalize_pause_gcode_for_printer,
};
pub use bambu_transpiler::{
    BambuConvertOptions, BambuConvertReport, BambuTranspileOptions, BambuTranspileReceipt,
    ReleaseSupportStatus, SupportStatus, convert_bambu_3mf_to_u1, transpile_bambu_3mf_to_u1,
};
pub use peel_test::{build_peel_test_pair, build_peel_test_stl};
pub use plate_split::{
    PlateSplitReport, PlateSplitResult, SplitPlateArchive, SplitPlateSummary,
    detect_polymers_from_3mf, split_3mf_by_bed_temp,
};
pub use stl::{StlConvertOptions, convert_stl_bytes};
pub use u1_assembly::{
    MultiBodyVolumePart, U1SurvivalLaws, build_multibody_3mf_bytes, compute_u1_survival_laws,
};
pub use zip::{
    EntryReader, crc32_ieee, fits_in_browser, fits_in_one_check, inspect_3mf_for_proof,
    inspect_3mf_zip, inspect_3mf_zip_binary, write_pkzip_stored_bytes, zip_entry_names,
};

use drawplate_contracts::{DesignDoc, MeshBuffers};
pub(crate) use project_settings::build_project_settings_json;
use std::collections::HashMap;
use std::fmt::Write;
use tool_parts::ToolLayout;
use zip::package_3mf_zip;

pub fn build_3mf_bytes(
    doc: &DesignDoc,
    mesh: &MeshBuffers,
    enable_support: bool,
    part_name: Option<&str>,
) -> Vec<u8> {
    let name = part_name
        .filter(|s| !s.is_empty())
        .or_else(|| (!doc.title.is_empty()).then_some(doc.title.as_str()))
        .unwrap_or("Drawplate Functional Part");

    let layout = ToolLayout::new(doc, mesh, enable_support, 2);
    let zones = &layout.zones;
    let park = insert_park(doc.printer_profile.bed_um, [(mesh, [0.; 2])]);
    let pauses = ams_pause::at_park(doc, park);
    let primary_ext = zones.first().map_or(1, |z| z.extruder.clamp(1, 4));
    let custom_gcode = ams_pause::custom_gcode_for_plates(
        &[&pauses],
        zones.len() > 1 || enable_support,
        primary_ext,
    );
    let model_xml = build_3dmodel_xml(name, doc, mesh, &layout);
    let model_settings = build_model_settings_xml(name, doc, enable_support, &layout, &pauses);
    let project_settings = build_project_settings_json(doc, enable_support, zones, &pauses);
    package_3mf_zip(
        &model_xml,
        &model_settings,
        &project_settings,
        custom_gcode.as_deref(),
    )
}

pub(crate) fn resolve_part_name<'a>(name: &'a str, doc: &'a DesignDoc) -> &'a str {
    if !name.is_empty() {
        name
    } else if !doc.title.is_empty() {
        doc.title.as_str()
    } else {
        "Drawplate Functional Part"
    }
}

pub(crate) fn write_welded_object_xml(
    xml: &mut String,
    object_id: usize,
    part_name: &str,
    mesh: &MeshBuffers,
) {
    let (vertices, triangles) = weld_mesh(mesh);
    write_mesh_xml(xml, object_id, part_name, &vertices, &triangles);
}

fn weld_mesh(mesh: &MeshBuffers) -> (Vec<[i64; 3]>, Vec<[u32; 3]>) {
    weld_tool_mesh(mesh, None)
}

fn weld_tool_mesh(mesh: &MeshBuffers, tool: Option<u8>) -> (Vec<[i64; 3]>, Vec<[u32; 3]>) {
    let mut vert_map: HashMap<[i64; 3], u32> = HashMap::new();
    let mut unique_verts = Vec::new();
    let mut welded_tris: Vec<[u32; 3]> = Vec::with_capacity(mesh.indices.len() / 3);

    for (index, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        if tool.is_some_and(|t| t != mesh.triangle_tools[index].min(3)) {
            continue;
        }
        let mut vi = [0u32; 3];
        let mut valid_tri = true;
        for k in 0..3 {
            let base = (tri[k] as usize).saturating_mul(3);
            if base + 2 >= mesh.positions.len() {
                valid_tri = false;
                break;
            }
            let p = [
                mesh.positions[base],
                mesh.positions[base + 1],
                mesh.positions[base + 2],
            ];
            if !p.iter().all(|v| v.is_finite()) {
                valid_tri = false;
                break;
            }
            let q = [
                (p[0] as f64 * 10_000.0).round() as i64,
                (p[1] as f64 * 10_000.0).round() as i64,
                (p[2] as f64 * 10_000.0).round() as i64,
            ];
            let next_idx = unique_verts.len() as u32;
            vi[k] = *vert_map.entry(q).or_insert_with(|| {
                unique_verts.push(q);
                next_idx
            });
        }
        if valid_tri && vi[0] != vi[1] && vi[1] != vi[2] && vi[2] != vi[0] {
            welded_tris.push(vi);
        }
    }

    if tool.is_some() {
        let mut mm: Vec<[f32; 3]> = unique_verts
            .iter()
            .map(|q| q.map(|u| (u as f64 / 10_000.0) as f32))
            .collect();
        tool_caps::cap_horizontal_seams(&mut mm, &mut welded_tris);
        unique_verts = mm
            .iter()
            .map(|p| p.map(|v| (v as f64 * 10_000.0).round() as i64))
            .collect();
    }
    (unique_verts, welded_tris)
}

fn write_mesh_xml(
    xml: &mut String,
    object_id: usize,
    part_name: &str,
    unique_verts: &[[i64; 3]],
    welded_tris: &[[u32; 3]],
) {
    let _ = writeln!(
        xml,
        r#"    <object id="{}" name="{}" type="model">"#,
        object_id,
        escape_xml(part_name)
    );
    let _ = writeln!(xml, r#"      <mesh>"#);
    let _ = writeln!(xml, r#"        <vertices>"#);
    for q in unique_verts {
        let v = q.map(|u| u as f64 / 10_000.0);
        let _ = writeln!(
            xml,
            r#"          <vertex x="{:.4}" y="{:.4}" z="{:.4}"/>"#,
            v[0], v[1], v[2]
        );
    }
    let _ = writeln!(xml, r#"        </vertices>"#);
    let _ = writeln!(xml, r#"        <triangles>"#);
    for t in welded_tris {
        let _ = writeln!(
            xml,
            r#"          <triangle v1="{}" v2="{}" v3="{}"/>"#,
            t[0], t[1], t[2]
        );
    }
    let _ = writeln!(xml, r#"        </triangles>"#);
    let _ = writeln!(xml, r#"      </mesh>"#);
    let _ = writeln!(xml, r#"    </object>"#);
}

pub(crate) fn write_model_provenance_metadata(
    xml: &mut String,
    title: &str,
    doc: &DesignDoc,
    watertight: bool,
) {
    let _ = writeln!(
        xml,
        r#"  <metadata name="Title">{}</metadata>"#,
        escape_xml(title)
    );
    let _ = writeln!(
        xml,
        r#"  <metadata name="Application">Drawplate for Snapmaker U1</metadata>"#
    );
    let _ = writeln!(
        xml,
        r#"  <metadata name="DrawplateVersion">0.1.0</metadata>"#
    );
    let _ = writeln!(
        xml,
        r#"  <metadata name="PrinterProfile">{}</metadata>"#,
        escape_xml(&doc.printer_profile.id)
    );
    let _ = writeln!(
        xml,
        r#"  <metadata name="ClearanceOffsetUm">{}</metadata>"#,
        doc.printer_profile.clearance_offset_um
    );
    let _ = writeln!(
        xml,
        r#"  <metadata name="Watertight">{}</metadata>"#,
        if watertight { "true" } else { "false" }
    );
}

pub(crate) fn build_3dmodel_xml(
    part_name: &str,
    doc: &DesignDoc,
    mesh: &MeshBuffers,
    layout: &ToolLayout,
) -> String {
    let mut xml = String::with_capacity(1024 + mesh.indices.len() * 24);
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">"#
    );
    write_model_provenance_metadata(&mut xml, part_name, doc, mesh.watertight);
    let _ = writeln!(xml, r#"  <resources>"#);
    layout.write_object(&mut xml, 1, part_name, mesh);
    let _ = writeln!(xml, r#"  </resources>"#);
    let _ = writeln!(xml, r#"  <build>"#);
    if mesh.bounds_min_mm[0] >= 0.0 && mesh.bounds_min_mm[1] >= 0.0 && doc.insert_pauses.is_empty()
    {
        let _ = writeln!(xml, r#"    <item objectid="1"/>"#);
    } else {
        let [w, d, _] = doc.printer_profile.bed_um;
        let _ = writeln!(
            xml,
            r#"    <item objectid="1" transform="1 0 0 0 1 0 0 0 1 {:.4} {:.4} 0"/>"#,
            w as f64 / 2000.,
            d as f64 / 2000.
        );
    }
    let _ = writeln!(xml, r#"  </build>"#);
    let _ = writeln!(xml, r#"</model>"#);
    xml
}

pub(crate) fn write_object_settings_xml(
    out: &mut String,
    object_id: usize,
    part_name: &str,
    doc: &DesignDoc,
    enable_support: bool,
    layout: &ToolLayout,
    pauses: &[ResolvedInsertPause],
) {
    start_object_settings(
        out,
        object_id,
        part_name,
        doc,
        enable_support,
        &layout.zones,
        pauses,
    );
    layout.write_parts(out);
    out.push_str("  </object>\n");
}

fn start_object_settings(
    out: &mut String,
    object_id: usize,
    part_name: &str,
    doc: &DesignDoc,
    enable_support: bool,
    zones: &[AmsZoneAssignment],
    pauses: &[ResolvedInsertPause],
) {
    let adaptive = u8::from(pauses.is_empty());
    let sup = if enable_support { "1" } else { "0" };
    let primary_ext = zones.first().map_or(1, |z| z.extruder.clamp(1, 4));
    let zones_attr = ams_pause::format_zones_summary(zones);
    let flush_csv = flush_volumes_matrix(zones).join(",");
    let pause_csv = ams_pause::format_pause_layers_csv(pauses);
    let pause_gcode = crate::ams_pause::pause_gcode(pauses);
    let _ = writeln!(
        out,
        r#"  <object id="{object_id}">
    <metadata key="name" value="{name}"/>
    <metadata key="extruder" value="{primary_ext}"/>
    <metadata key="wall_loops" value="{walls}"/>
    <metadata key="wall_sequence" value="inner-outer-inner wall"/>
    <metadata key="alternate_extra_wall" value="1"/>
    <metadata key="adaptive_layer_height" value="{adaptive}"/>
    <metadata key="sparse_infill_density" value="{infill}%"/>
    <metadata key="sparse_infill_pattern" value="gyroid"/>
    <metadata key="timelapse_type" value="0"/>
    <metadata key="enable_support" value="{sup}"/>
    <metadata key="elefant_foot_compensation" value="0"/>
    <metadata key="toolchanger_mode" value="snapswap_4head"/>
    <metadata key="flush_multiplier" value="0.15"/>
    <metadata key="flush_volumes_matrix" value="{flush_csv}"/>
    <metadata key="drawplate_ams_zones" value="{zones_attr}"/>
    <metadata key="drawplate_pause_layers" value="{pause_csv}"/>
    <metadata key="DrawplatePauseGcode" value="{pause_gcode}"/>"#,
        name = escape_xml(part_name),
        walls = doc.wall_loops,
        infill = doc.infill_pct,
        sup = sup,
        zones_attr = escape_xml(&zones_attr),
        pause_gcode = escape_xml(&pause_gcode).replace('\n', "&#10;")
    );
}

fn build_model_settings_xml(
    part_name: &str,
    doc: &DesignDoc,
    enable_support: bool,
    layout: &ToolLayout,
    pauses: &[ResolvedInsertPause],
) -> String {
    let mut out = String::with_capacity(1024);
    let _ = writeln!(out, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(out, r#"<config>"#);
    write_object_settings_xml(&mut out, 1, part_name, doc, enable_support, layout, pauses);
    out.push_str(
        r#"  <plate>
    <metadata key="plater_id" value="1"/>
    <model_instance>
      <metadata key="object_id" value="1"/>
      <metadata key="instance_id" value="0"/>
    </model_instance>
  </plate>
</config>
"#,
    );
    out
}

pub(crate) fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c < '\u{20}' && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeds_snapmaker_u1_snapswap_metadata_and_survival_laws_in_3mf_zip() {
        let doc = DesignDoc::empty();
        let mesh = MeshBuffers {
            triangle_tools: Vec::new(),
            positions: vec![0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0],
            normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            indices: vec![0, 1, 2],
            overhang_class: vec![0],
            z_shear_risk: vec![0.0],
            wall_thickness_um: vec![2400],
            face_ids: vec!["top".to_owned()],
            bounds_min_mm: [0.0, 0.0, 0.0],
            bounds_max_mm: [10.0, 10.0, 0.0],
            volume_mm3: 1.0,
            estimated_grams: 0.1,
            estimated_minutes: 1,
            watertight: true,
        };

        let bytes = build_3mf_bytes(&doc, &mesh, false, Some("Survival Law Metadata Test"));
        let files = inspect_3mf_zip(&bytes).expect("valid 3mf pkzip");
        let ps: serde_json::Value = serde_json::from_str(
            files
                .get("Metadata/project_settings.config")
                .expect("project_settings.config present"),
        )
        .expect("valid project_settings json");
        assert_eq!(ps["printer_model"], "Snapmaker U1");
        assert_eq!(ps["gcode_flavor"], "klipper");
        assert_eq!(ps["toolchanger_mode"], "snapswap_4head");
        assert_eq!(ps["hot_plate_temp"], "60");
        assert_eq!(ps["wipe_tower_wall_type"], "rib");
        assert_eq!(ps["ooze_prevention"], "1");
        assert_eq!(ps["drawplate_ams_zones"][0]["extruder"], 1);
        assert!(ps["drawplate_flush_advisory"].is_string());
        let ms = &files["Metadata/model_settings.config"];
        assert!(ms.contains(r#"key="drawplate_ams_zones""#));
        // CRP-T02: a head change takes as long as the printer takes. No file may state a guess.
        for file in files.values() {
            assert!(!file.contains("swap_time_sec"));
        }
        assert!(ms.contains(r#"key="plater_id" value="1""#));
        assert!(ms.contains("<model_instance>") && ms.contains(r#"key="object_id" value="1""#));
        assert!(ms.contains(r#"key="instance_id" value="0""#));
        assert!(files["3D/3dmodel.model"].contains(r#"<item objectid="1"/>"#));
        for key in [
            "ironing_",
            "override_filament_scarf_seam_setting",
            "seam_slope_",
        ] {
            assert!(!ms.contains(key));
        }

        for axis in [0, 1] {
            let mut centered = mesh.clone();
            for v in centered.positions.as_chunks_mut::<3>().0 {
                v[axis] -= 5.;
            }
            centered.bounds_min_mm[axis] -= 5.;
            centered.bounds_max_mm[axis] -= 5.;
            let bytes = build_3mf_bytes(&doc, &centered, false, None);
            let scene = mesh3mf::load_3mf_scene_from_bytes(&bytes).unwrap();
            assert_eq!(scene.parts[0].aabb_min[axis], 130.);
            assert_eq!(scene.parts[0].aabb_max[axis], 140.);
            assert_eq!(scene.parts[0].aabb_min[1 - axis], 135.);
        }
    }
}
