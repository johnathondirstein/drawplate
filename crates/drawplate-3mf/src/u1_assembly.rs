#![forbid(unsafe_code)]

//! Spec-compliant Snapmaker Orca / U1 multi-body `<components>` `.3mf` assembly builder
//! and the **3 Laws of U1 Multi-Material Survival**:
//! 1. Bed Thermal Floor Law (reconciles PEI bed temp below lowest base-contact softening ceiling).
//! 2. Homogeneous Ribbed Prime Tower Law (locks prime tower wall/rib to primary structural extruder).
//! 3. Standby Ooze & Hydrolysis Guard + `T3` Zero-Scar `0.0 mm` Support Interface physics.

use crate::ams_pause::{
    AmsZoneAssignment, ResolvedInsertPause, custom_gcode_for_plates, flush_volumes_matrix,
    format_pause_layers_csv,
};
use crate::zip::package_3mf_zip;
use crate::{
    escape_xml, resolve_part_name, write_model_provenance_metadata, write_welded_object_xml,
};
use drawplate_contracts::{DesignDoc, FeatureOp, FilamentKind, MeshBuffers, NozzleMaterial};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Debug, Clone)]
pub struct MultiBodyVolumePart {
    pub extruder: u8,
    pub label: String,
    pub color_hex: String,
    pub filament: FilamentKind,
    pub mesh: MeshBuffers,
    pub z_range_mm: [f64; 2],
    pub sparse_infill_density_pct: Option<u8>,
    pub sparse_infill_pattern: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct U1SurvivalLaws {
    pub reconciled_bed_temp_c: u16,
    pub primary_structural_extruder: u8,
    pub prime_tower_wall_type: String,
    pub zero_scar_support_extruder: Option<u8>,
    pub support_top_z_distance_mm: f64,
    pub support_interface_spacing_mm: f64,
    pub support_interface_temp_c: Option<u16>,
    pub idle_standby_temps_c: [u16; 4],
    pub preheat_lead_time_sec: u16,
}

/// Computes the 3 Laws of U1 Multi-Material Survival from `DesignDoc` + active zones.
pub fn compute_u1_survival_laws(
    doc: &DesignDoc,
    zones: &[AmsZoneAssignment],
    enable_support: bool,
) -> U1SurvivalLaws {
    let slots = doc.printer_profile.effective_toolheads();
    let primary_ext = zones.first().map_or(1, |z| z.extruder.clamp(1, 4));
    let primary_mat = slots[(primary_ext - 1) as usize].filament;

    // Law 1: Bed Thermal Floor Law: take primary structural target, clamped strictly
    // below the lowest softening ceiling among all active base-contact structural slots!
    let mut target_bed = primary_mat.bed_target_c();
    let mut ceiling_bed = primary_mat.bed_softening_ceiling_c();
    for z in zones {
        // A release-only head has no model region touching the bed. Law 1b
        // accounts for its polymer only when Law 3 actually selects it.
        if z.extruder != primary_ext && z.z_range_um.is_none() && z.feature_ids.is_empty() {
            continue;
        }
        let idx = (z.extruder.clamp(1, 4) - 1) as usize;
        let mat = slots[idx].filament;
        ceiling_bed = ceiling_bed.min(mat.bed_softening_ceiling_c());
        target_bed = target_bed.max(mat.bed_target_c());
    }
    let mut reconciled_bed_temp_c = target_bed.min(ceiling_bed);

    // Law 3a: Standby Ooze & Hydrolysis Guard per toolhead T0..T3 (PETG drops at least -40 C to stop drips)
    let mut idle_standby_temps_c = [0u16; 4];
    for (i, slot) in slots.iter().enumerate() {
        let nom = slot.filament.nozzle_nominal_c() as i32;
        let mut drop = slot.filament.standby_drop_delta_c() as i32;
        if matches!(slot.filament, FilamentKind::PETG | FilamentKind::PETGCF) {
            drop = drop.min(-40);
        }
        idle_standby_temps_c[i] = (nom + drop).clamp(130, 240) as u16;
    }

    // Law 3b: Zero-Scar T3 Immiscible / Soluble Support Interface Promotion
    let mut zero_scar_ext: Option<u8> = None;
    let mut interface_temp_c: Option<u16> = None;
    if enable_support && doc.zero_scar_support != Some(false) {
        let explicit = doc.zero_scar_support == Some(true);
        let requested = doc
            .ams_zones
            .iter()
            .find(|z| z.feature_ids.is_empty() && z.z_range_um.is_none())
            .map(|z| z.extruder as usize);
        for cand_idx in [3usize, 2, 1, 0] {
            let s = &slots[cand_idx];
            let pair = matches!(
                (primary_mat, s.filament),
                (FilamentKind::PLA, FilamentKind::PETG) | (FilamentKind::PETG, FilamentKind::PLA)
            );
            // A global zero gap can weld the roof to a second model part
            // made from the interface polymer, including on another plate.
            // The active zones are the authority: a transpiled project has no doc zones.
            let used_as_model = zones.iter().any(|z| {
                (z.z_range_um.is_some() || z.feature_ids.iter().any(|id| !supported_prism(doc, id)))
                    && slots[(z.extruder.clamp(1, 4) - 1) as usize].filament == s.filament
            });
            if used_as_model {
                continue;
            }
            if explicit && (!pair || requested.is_some_and(|n| n != cand_idx + 1)) {
                continue;
            }
            if slots[(primary_ext - 1) as usize].loaded
                && s.loaded
                && s.filament.is_zero_scar_support_for(primary_mat)
            {
                zero_scar_ext = Some((cand_idx + 1) as u8);
                // Drop interface nozzle temp by 8 C for slow 45 mm/s interface extrusion to stop oozing
                interface_temp_c = Some(s.filament.nozzle_nominal_c().saturating_sub(8));
                break;
            }
        }
    }

    // Law 1b: The verifier enforces the PLA ceiling even on a release-only head.
    // PETG below its adhesion floor still needs the verifier's adhesion advisory.
    if matches!(primary_mat, FilamentKind::PETG | FilamentKind::PETGCF)
        && zero_scar_ext
            .is_some_and(|ext| slots[usize::from(ext - 1)].filament == FilamentKind::PLA)
    {
        reconciled_bed_temp_c =
            reconciled_bed_temp_c.min(FilamentKind::PLA.bed_softening_ceiling_c());
    }

    U1SurvivalLaws {
        reconciled_bed_temp_c,
        primary_structural_extruder: primary_ext,
        prime_tower_wall_type: "rib".to_owned(),
        zero_scar_support_extruder: zero_scar_ext,
        support_top_z_distance_mm: if zero_scar_ext.is_some() { 0.0 } else { 0.2 },
        support_interface_spacing_mm: if zero_scar_ext.is_some() { 0.0 } else { 0.2 },
        support_interface_temp_c: interface_temp_c,
        idle_standby_temps_c,
        preheat_lead_time_sec: 12,
    }
}

/// Builds a spec-compliant Snapmaker Orca multi-volume `<components>` `.3mf` archive where each
/// material role (`T0..T3`) is an independent 0.1 µm-welded 2-manifold `<object>` referenced by
/// a top-level assembly `<object>` with per-`<part>` `extruder` metadata in `model_settings.config`.
pub fn build_multibody_3mf_bytes(
    doc: &DesignDoc,
    part_name: Option<&str>,
    parts: &[MultiBodyVolumePart],
    enable_support: bool,
) -> Vec<u8> {
    build_multibody_with_layers(doc, part_name, parts, enable_support, false)
}

fn reconcile_toolheads(
    doc: &DesignDoc,
    parts: &[MultiBodyVolumePart],
    enable_support: bool,
) -> DesignDoc {
    // Reconcile each MultiBodyVolumePart's declared filament and color into the effective
    // toolhead slots so thermal/bed/standby/release-interface laws honor part filaments
    // rather than silently falling back to printer_profile.toolheads defaults.
    let mut effective_doc = doc.clone();
    let mut slots = effective_doc.printer_profile.effective_toolheads();
    if doc.printer_profile.toolheads.is_none() {
        for slot in &mut slots {
            slot.loaded = slot.index == 3 && enable_support && doc.zero_scar_support != Some(false);
        }
    }
    for part in parts {
        let idx = (part.extruder.clamp(1, 4) - 1) as usize;
        let slot = &mut slots[idx];
        if slot.filament != part.filament {
            slot.filament_settings_id = None;
        }
        slot.filament = part.filament;
        slot.max_volumetric_flow_mm3_s = part.filament.max_safe_flow_mm3_s(slot.nozzle_diameter_um);
        if part.filament.is_abrasive() {
            slot.nozzle_material = NozzleMaterial::HardenedSteel;
        }
        slot.loaded = true;
        if !part.color_hex.trim().is_empty() {
            slot.color_hex = part.color_hex.clone();
        }
    }
    effective_doc.printer_profile.filament = parts[0].filament;
    effective_doc.printer_profile.toolheads = Some(slots);
    effective_doc
}

pub(crate) fn build_multibody_with_layers(
    doc: &DesignDoc,
    part_name: Option<&str>,
    parts: &[MultiBodyVolumePart],
    enable_support: bool,
    fixed: bool,
) -> Vec<u8> {
    let name = resolve_part_name(part_name.unwrap_or(""), doc);
    if parts.is_empty() {
        let empty_mesh = MeshBuffers {
            triangle_tools: Vec::new(),
            positions: Vec::new(),
            normals: Vec::new(),
            indices: Vec::new(),
            overhang_class: Vec::new(),
            z_shear_risk: Vec::new(),
            wall_thickness_um: Vec::new(),
            face_ids: Vec::new(),
            bounds_min_mm: [0.0; 3],
            bounds_max_mm: [0.0; 3],
            volume_mm3: 0.0,
            estimated_grams: 0.0,
            estimated_minutes: 1,
            watertight: false,
        };
        return crate::build_3mf_bytes(doc, &empty_mesh, enable_support, Some(name));
    }

    let effective_doc = reconcile_toolheads(doc, parts, enable_support);
    let doc = &effective_doc;

    let bed_cx = (doc.printer_profile.bed_um[0] as f64 / 1000.0) * 0.5;
    let bed_cy = (doc.printer_profile.bed_um[1] as f64 / 1000.0) * 0.5;
    let all_watertight = parts.iter().all(|p| p.mesh.watertight);
    let assembly_id = parts.len() + 1;

    let mut model_xml = String::with_capacity(2048 + parts.len() * 1024);
    let _ = writeln!(model_xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        model_xml,
        r#"<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">"#
    );
    write_model_provenance_metadata(&mut model_xml, name, doc, all_watertight);
    let _ = writeln!(model_xml, r#"  <resources>"#);
    for (idx, part) in parts.iter().enumerate() {
        let sub_name = format!("{name} - {}", part.label);
        write_welded_object_xml(&mut model_xml, idx + 1, &sub_name, &part.mesh);
    }
    let _ = writeln!(
        model_xml,
        r#"    <object id="{assembly_id}" name="{}" type="model">"#,
        escape_xml(name)
    );
    let _ = writeln!(model_xml, r#"      <components>"#);
    for idx in 0..parts.len() {
        let _ = writeln!(
            model_xml,
            r#"        <component objectid="{}" transform="1 0 0 0 1 0 0 0 1 0 0 0"/>"#,
            idx + 1
        );
    }
    let _ = writeln!(model_xml, r#"      </components>"#);
    let _ = writeln!(model_xml, r#"    </object>"#);
    let _ = writeln!(model_xml, r#"  </resources>"#);
    let _ = writeln!(model_xml, r#"  <build>"#);
    let _ = writeln!(
        model_xml,
        r#"    <item objectid="{assembly_id}" transform="1 0 0 0 1 0 0 0 1 {bed_cx:.4} {bed_cy:.4} 0"/>"#
    );
    let _ = writeln!(model_xml, r#"  </build>"#);
    let _ = writeln!(model_xml, r#"</model>"#);

    let zones: Vec<AmsZoneAssignment> = parts
        .iter()
        .map(|p| AmsZoneAssignment {
            extruder: p.extruder.clamp(1, 4),
            label: p.label.clone(),
            color_hex: p.color_hex.clone(),
            feature_ids: Vec::new(),
            z_range_um: Some(p.z_range_mm.map(|z| (z * 1000.0).round() as i64)),
        })
        .collect();
    let park = crate::insert_park(
        doc.printer_profile.bed_um,
        parts.iter().map(|p| (&p.mesh, [0.; 2])),
    );
    let pauses: Vec<ResolvedInsertPause> = crate::ams_pause::at_park(doc, park);
    let adaptive = u8::from(!fixed && pauses.is_empty());
    let primary_ext = zones[0].extruder;
    let sup = if enable_support { "1" } else { "0" };
    let flush_csv = flush_volumes_matrix(&zones).join(",");
    let pause_csv = format_pause_layers_csv(&pauses);
    let pause_gcode = crate::ams_pause::pause_gcode(&pauses);

    let mut model_settings = String::with_capacity(2048);
    let _ = writeln!(model_settings, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(model_settings, r#"<config>"#);
    let _ = writeln!(
        model_settings,
        r#"  <object id="{assembly_id}">
    <metadata key="name" value="{name_esc}"/>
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
    <metadata key="drawplate_pause_layers" value="{pause_csv}"/>
    <metadata key="DrawplatePauseGcode" value="{pause_esc}"/>"#,
        name_esc = escape_xml(name),
        walls = doc.wall_loops,
        infill = doc.infill_pct,
        pause_esc = escape_xml(&pause_gcode).replace('\n', "&#10;"),
    );
    for (idx, part) in parts.iter().enumerate() {
        let ext = part.extruder.clamp(1, 4);
        let _ = writeln!(
            model_settings,
            r#"    <part id="{}" subtype="normal_part">
      <metadata key="name" value="{}"/>
      <metadata key="extruder" value="{ext}"/>"#,
            idx + 1,
            escape_xml(&part.label)
        );
        if let Some(pct) = part.sparse_infill_density_pct {
            let _ = writeln!(
                model_settings,
                r#"      <metadata key="sparse_infill_density" value="{}%"/>"#,
                pct.min(100)
            );
        }
        if let Some(pattern) = part
            .sparse_infill_pattern
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = writeln!(
                model_settings,
                r#"      <metadata key="sparse_infill_pattern" value="{}"/>"#,
                escape_xml(pattern)
            );
        }
        let _ = writeln!(model_settings, r#"    </part>"#);
    }
    let _ = writeln!(model_settings, r#"  </object>"#);
    let _ = writeln!(model_settings, r#"  <plate>"#);
    let _ = writeln!(
        model_settings,
        r#"    <metadata key="plater_id" value="1"/>"#
    );
    let _ = writeln!(
        model_settings,
        r#"    <model_instance>
      <metadata key="object_id" value="{assembly_id}"/>
      <metadata key="instance_id" value="0"/>
    </model_instance>"#
    );
    let _ = writeln!(model_settings, r#"  </plate>"#);
    let _ = writeln!(model_settings, r#"</config>"#);

    let custom_gcode =
        custom_gcode_for_plates(&[&pauses], parts.len() > 1 || enable_support, primary_ext);
    let project_settings = crate::build_project_settings_json(doc, enable_support, &zones, &pauses);
    let project_settings = if fixed {
        let mut settings: serde_json::Value =
            serde_json::from_str(&project_settings).expect("generated project");
        settings["printer_model"] = "Snapmaker U1".into();
        settings["adaptive_layer_height"] = "0".into();
        settings["initial_layer_print_height"] = settings["layer_height"].clone();
        settings.to_string()
    } else {
        project_settings
    };
    package_3mf_zip(
        &model_xml,
        &model_settings,
        &project_settings,
        custom_gcode.as_deref(),
    )
}

/// A flat colour witness on a solid plinth needs no support beneath it.
/// All other interface-colour solids conservatively keep a normal gap.
fn supported_prism(doc: &DesignDoc, id: &str) -> bool {
    let Some(FeatureOp::PrimitiveBox {
        w_um,
        d_um,
        offset_um: [x, y, z],
        ..
    }) = doc.features.iter().find(|f| f.id() == id)
    else {
        return false;
    };
    if *z == 0 {
        return true;
    }
    let (w, d) = (doc.resolve_dim(w_um), doc.resolve_dim(d_um));
    doc.features.iter().any(|base| {
        let FeatureOp::PrimitiveBox {
            w_um,
            d_um,
            h_um,
            offset_um: [bx, by, bz],
            boolean,
            corner_radius_um,
            ..
        } = base
        else {
            return false;
        };
        let r = corner_radius_um.as_ref().map_or(0, |v| doc.resolve_dim(v));
        !matches!(boolean, drawplate_contracts::ExtrudeBoolean::Cut)
            && *bz == 0
            && doc.resolve_dim(h_um) == *z
            && (x - bx).abs() * 2 + w + 2 * r <= doc.resolve_dim(w_um)
            && (y - by).abs() * 2 + d + 2 * r <= doc.resolve_dim(d_um)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect_3mf_zip;

    fn tet_mesh() -> MeshBuffers {
        MeshBuffers {
            triangle_tools: Vec::new(),
            positions: vec![
                0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0,
            ],
            normals: vec![0.0; 12],
            indices: vec![0, 2, 1, 0, 1, 3, 1, 2, 3, 2, 0, 3],
            overhang_class: vec![0; 12],
            z_shear_risk: vec![0.0; 12],
            wall_thickness_um: vec![2400; 12],
            face_ids: vec!["top".to_owned(); 4],
            bounds_min_mm: [0.0; 3],
            bounds_max_mm: [10.0; 3],
            volume_mm3: 166.6,
            estimated_grams: 0.3,
            estimated_minutes: 2,
            watertight: true,
        }
    }

    #[test]
    fn multibody_3mf_emits_components_assembly_per_part_extruders_and_3_survival_laws() {
        let doc = DesignDoc::empty();
        let parts = vec![
            MultiBodyVolumePart {
                extruder: 1,
                label: "T0 Structural PLA Core".to_owned(),
                color_hex: "#181A1F".to_owned(),
                filament: FilamentKind::PLA,
                mesh: tet_mesh(),
                z_range_mm: [2.4, 12.0],
                sparse_infill_density_pct: None,
                sparse_infill_pattern: None,
            },
            MultiBodyVolumePart {
                extruder: 3,
                label: "T2 Interlocked TPU Base".to_owned(),
                color_hex: "#1F2328".to_owned(),
                filament: FilamentKind::TPU,
                mesh: tet_mesh(),
                z_range_mm: [0.0, 4.0],
                sparse_infill_density_pct: Some(100),
                sparse_infill_pattern: Some("rectilinear".to_owned()),
            },
        ];

        let bytes = build_multibody_3mf_bytes(&doc, Some("Co-Printed Mount"), &parts, true);
        let files = inspect_3mf_zip(&bytes).expect("valid multibody 3mf");
        let model_xml = files.get("3D/3dmodel.model").unwrap();
        assert!(model_xml.contains("<components>"));
        assert!(model_xml.contains(r#"<component objectid="1""#));
        assert!(model_xml.contains(r#"<component objectid="2""#));
        assert!(model_xml.contains(r#"<item objectid="3""#));

        let ms = files.get("Metadata/model_settings.config").unwrap();
        // CRP-T02: no file may state a swap time nobody measured.
        for file in files.values() {
            assert!(!file.contains("swap_time_sec"));
        }
        assert!(ms.contains(r#"<part id="1" subtype="normal_part">"#));
        assert!(ms.contains(r#"<metadata key="extruder" value="1"/>"#));
        assert!(ms.contains(r#"<part id="2" subtype="normal_part">"#));
        assert!(ms.contains(r#"<metadata key="extruder" value="3"/>"#));
        assert!(ms.contains(r#"<metadata key="sparse_infill_density" value="100%"/>"#));
        assert!(ms.contains(r#"<metadata key="sparse_infill_pattern" value="rectilinear"/>"#));

        let ps: serde_json::Value =
            serde_json::from_str(files.get("Metadata/project_settings.config").unwrap()).unwrap();
        assert_eq!(ps["ironing_type"], "no ironing");
        assert_eq!(ps["seam_slope_type"], "none");
        for key in [
            "ironing_",
            "override_filament_scarf_seam_setting",
            "seam_slope_",
        ] {
            assert!(!ms.contains(key));
        }
        // Law 1: PLA touches bed -> locked to 60C even though T3 support is PETG (75C)!
        assert_eq!(ps["hot_plate_temp"], "60");
        // Law 2: Homogeneous Ribbed Prime Tower locked to primary structural extruder "1" + 8 mm brim
        assert_eq!(ps["wipe_tower_filament"], "1");
        assert_eq!(ps["prime_tower_wall_extruder"], "1");
        assert_eq!(ps["prime_tower_brim_width"], "8");
        assert_eq!(ps["wipe_tower_max_speed"], "30");
        assert_eq!(ps["wipe_tower_wall_type"], "rib");
        assert_eq!(ps["alternate_extra_wall"], "1");
        assert_eq!(ps["adaptive_layer_height"], "1");
        // Law 3: Zero-Scar T3 PETG support interface promoted automatically!
        assert_eq!(ps["support_interface_filament"], "4");
        assert_eq!(ps["support_top_z_distance"], "0");
        assert_eq!(ps["support_interface_spacing"], "0");
        assert_eq!(ps["support_filament"], "1");
    }

    #[test]
    fn zero_gap_interface_is_refused_when_its_polymer_also_prints_model_regions() {
        let doc = DesignDoc::empty();
        let zone = |extruder: u8, z_range_um| AmsZoneAssignment {
            extruder,
            label: format!("H{extruder}"),
            color_hex: "#181A1F".to_owned(),
            feature_ids: Vec::new(),
            z_range_um,
        };
        // The default loadout holds PLA on heads 1 and 2 and PETG on head 4.
        let pla_only = [zone(1, Some([0, 10_000]))];
        assert_eq!(
            compute_u1_survival_laws(&doc, &pla_only, true).zero_scar_support_extruder,
            Some(4)
        );
        let with_petg = [zone(1, Some([0, 10_000])), zone(4, Some([0, 10_000]))];
        let laws = compute_u1_survival_laws(&doc, &with_petg, true);
        assert_eq!(laws.zero_scar_support_extruder, None);
        assert_eq!(laws.support_top_z_distance_mm, 0.2);
        // A head that only prints support is not a model region.
        let support_only = [zone(1, Some([0, 10_000])), zone(4, None)];
        assert_eq!(
            compute_u1_survival_laws(&doc, &support_only, true).zero_scar_support_extruder,
            Some(4)
        );
    }

    #[test]
    fn only_selected_pla_support_changes_petg_bed_target() {
        let mut doc = DesignDoc::empty();
        doc.printer_profile.filament = FilamentKind::PETG;
        let mut zones = crate::derive_ams_zones(&doc, true);
        let mut release = zones[0].clone();
        release.extruder = 4;
        zones.push(release);
        let active = compute_u1_survival_laws(&doc, &zones, true);
        assert_eq!(active.zero_scar_support_extruder, Some(4));
        assert_eq!(active.reconciled_bed_temp_c, 65);
        let settings = crate::build_project_settings_json(&doc, true, &zones, &[]);
        let ps: serde_json::Value = serde_json::from_str(&settings).unwrap();
        assert_eq!(ps["textured_plate_temp"], "65");
        assert_eq!(ps["textured_plate_temp_initial_layer"], "65");
        doc.zero_scar_support = Some(false);
        let off = compute_u1_survival_laws(&doc, &zones, true);
        assert_eq!(off.zero_scar_support_extruder, None);
        assert_eq!(off.reconciled_bed_temp_c, 75);
        zones[1].z_range_um = Some([0, 1000]);
        assert_eq!(
            compute_u1_survival_laws(&doc, &zones, true).reconciled_bed_temp_c,
            FilamentKind::PLA.bed_softening_ceiling_c()
        );
    }

    #[test]
    fn changed_material_resets_preset_flow_and_nozzle_and_keeps_all_pauses() {
        let mut doc = DesignDoc::empty();
        let mut slots = doc.printer_profile.effective_toolheads();
        slots[1].filament_settings_id = Some("custom PLA".into());
        slots[1].nozzle_diameter_um = 600;
        slots[2].loaded = false;
        doc.printer_profile.toolheads = Some(slots);
        for (kind, z) in [("pcb", 1000), ("magnet", 2000)] {
            doc.insert_pauses
                .push(drawplate_contracts::HardwareInsertPause {
                    hardware: None,
                    id: kind.into(),
                    insert_kind: kind.into(),
                    pause_z_um: z,
                    gcode: "PAUSE".into(),
                    note: String::new(),
                });
        }
        let mut mesh = tet_mesh();
        mesh.triangle_tools = vec![1; 4];
        let single = crate::build_3mf_bytes(&doc, &mesh, false, None);
        let parts = [MultiBodyVolumePart {
            extruder: 2,
            label: "Bracket".into(),
            color_hex: String::new(),
            filament: FilamentKind::PETGCF,
            mesh,
            z_range_mm: [0., 10.],
            sparse_infill_density_pct: None,
            sparse_infill_pattern: None,
        }];
        let effective = reconcile_toolheads(&doc, &parts, false);
        let heads = effective.printer_profile.effective_toolheads();
        assert_eq!(heads[1].nozzle_material, NozzleMaterial::HardenedSteel);
        assert_eq!(heads[1].filament_settings_id, None);
        assert!(heads[3].loaded);
        let multi = build_multibody_3mf_bytes(&doc, None, &parts, false);
        for bytes in [single, multi] {
            let files = inspect_3mf_zip(&bytes).unwrap();
            let custom = &files["Metadata/custom_gcode_per_layer.xml"];
            assert_eq!(custom.matches(r#"type="4" extruder="2""#).count(), 2);
            let ms = &files["Metadata/model_settings.config"];
            assert_eq!(ms.matches("&#10;PAUSE&#10;").count(), 2);
            let ps: serde_json::Value =
                serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
            let code = ps["DrawplatePauseGcode"].as_str().unwrap();
            assert_eq!(code.matches("\nPAUSE\n").count(), 2);
            assert!(code.contains("G0 Z6.") && code.contains("G0 Z8."));
            assert_eq!(ps["seam_slope_type"], "contour");
            if ps["filament_type"][1] == "PLA" {
                assert_eq!(ps["filament_settings_id"][1], "custom PLA");
            } else {
                assert_eq!(
                    ps["filament_max_volumetric_speed"][1],
                    FilamentKind::PETGCF.max_safe_flow_mm3_s(600).to_string()
                );
                assert_ne!(ps["filament_settings_id"][1], "custom PLA");
            }
        }
    }

    #[test]
    fn single_part_export_and_part_filament_overrides_are_respected() {
        let doc = DesignDoc::empty(); // Default toolheads are PLA on T0, PLA on T1, TPU on T2, PETG on T3
        let parts = vec![MultiBodyVolumePart {
            extruder: 2,
            label: "Clear Light Pipe".to_owned(),
            color_hex: "#FFFFFF".to_owned(),
            filament: FilamentKind::PETG,
            mesh: tet_mesh(),
            z_range_mm: [0.0, 10.0],
            sparse_infill_density_pct: Some(100),
            sparse_infill_pattern: Some("rectilinear".to_owned()),
        }];

        let bytes = build_multibody_3mf_bytes(&doc, Some("Beacon Lens"), &parts, false);
        let files = inspect_3mf_zip(&bytes).expect("valid single-part multibody 3mf");
        let ms = files.get("Metadata/model_settings.config").unwrap();
        assert!(ms.contains(r#"<metadata key="extruder" value="2"/>"#));
        assert!(ms.contains(r#"<metadata key="sparse_infill_density" value="100%"/>"#));
        assert!(ms.contains(r#"<metadata key="sparse_infill_pattern" value="rectilinear"/>"#));

        let ps: serde_json::Value =
            serde_json::from_str(files.get("Metadata/project_settings.config").unwrap()).unwrap();
        // Part 1 declared PETG on Head 2 (index 1) -> must override default PLA in project_settings!
        assert_eq!(ps["filament_type"][1], "PETG");
        assert_eq!(ps["hot_plate_temp"], "75");
    }
}
