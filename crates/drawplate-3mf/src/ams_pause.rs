//! Snapmaker U1 4-toolhead (T0-T3) SnapSwap zone assignment, near-zero purge optimization,
//! and Klipper-native ferromagnetic-safe hardware insert / magnet `PAUSE` G-code generation.

#![forbid(unsafe_code)]
use drawplate_contracts::{DesignDoc, Microns};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmsZoneAssignment {
    pub extruder: u8,
    pub label: String,
    pub color_hex: String,
    #[serde(default)]
    pub feature_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_range_um: Option<[Microns; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedInsertPause {
    pub id: String,
    pub insert_kind: String,
    pub pause_z_mm: f64,
    pub layer_num: u32,
    pub gcode: String,
    pub note: String,
}

/// Hand off a U1 insert to Klipper after motion completes. A magnet
/// needs more vertical separation from the steel nozzle than a washer.
/// The printer must be supervised and the park path qualified before use.
pub fn normalize_pause_gcode_for_printer(
    raw_gcode: &str,
    printer_id: &str,
    insert_kind: &str,
) -> String {
    guarded_pause(raw_gcode, printer_id, insert_kind, Some([262, 262]))
}

fn guarded_pause(
    raw_gcode: &str,
    printer_id: &str,
    insert_kind: &str,
    park: Option<[u16; 2]>,
) -> String {
    let trimmed = raw_gcode.trim();
    if printer_id == "bambu_p3c" {
        if trimmed.is_empty() || trimmed == "PAUSE" {
            return "M400 U1".to_owned();
        }
        return trimmed.to_owned();
    }

    // A hardware pause is a typed operation, not an arbitrary G-code channel.
    // Every hardware insert pause (magnet, washer, steel, PCB, NFC, nut, bearing)
    // lifts clear of the cavity and parks away before pausing.
    let kind = insert_kind.to_ascii_lowercase();
    let hop = if kind.contains("magnet") { 8 } else { 6 };
    let travel = park
        .map(|[x, y]| format!("G0 X{x}.000 Y{y}.000 F9000 ; park away from insert\n"))
        .unwrap_or_default();
    let guard =
        format!("SAVE_GCODE_STATE NAME=drawplate_insert\nG91\nG0 Z{hop}.000 F900\nG90\n{travel}");
    format!("{guard}M400\nPAUSE\nRESTORE_GCODE_STATE NAME=drawplate_insert MOVE=1")
}

pub fn derive_ams_zones(doc: &DesignDoc, _enable_support: bool) -> Vec<AmsZoneAssignment> {
    if !doc.ams_zones.is_empty() || doc.bodies.iter().any(|b| !b.ams_zones.is_empty()) {
        return doc
            .ams_zones
            .iter()
            .chain(doc.bodies.iter().flat_map(|body| &body.ams_zones))
            .map(|z| {
                let ext = z.extruder.clamp(1, 4);
                let color = if z.color_hex.trim().is_empty() {
                    default_slot_color(ext).to_owned()
                } else {
                    z.color_hex.clone()
                };
                AmsZoneAssignment {
                    extruder: ext,
                    label: z.label.clone(),
                    color_hex: color,
                    feature_ids: z.feature_ids.clone(),
                    z_range_um: z.z_range_um,
                }
            })
            .collect();
    }

    vec![AmsZoneAssignment {
        extruder: 1,
        label: "T0 Rigid Structural Core".to_owned(),
        color_hex: default_slot_color(1).to_owned(),
        feature_ids: Vec::new(),
        z_range_um: None,
    }]
}

pub fn flush_volumes_matrix(zones: &[AmsZoneAssignment]) -> Vec<String> {
    let mut active = [false; 4];
    for z in zones {
        active[(z.extruder.clamp(1, 4) - 1) as usize] = true;
    }
    let mut matrix = Vec::with_capacity(16);
    for r in 0..4 {
        for c in 0..4 {
            let val = if r == c || !active[r] || !active[c] {
                "0"
            } else {
                "15"
            };
            matrix.push(val.to_owned());
        }
    }
    matrix
}

/// Only authored pockets can schedule a pause. A part name, an open bore
/// or an unrelated cut carries no information about a closing roof.
pub fn detect_insert_pauses(doc: &DesignDoc) -> Vec<ResolvedInsertPause> {
    at_park(doc, crate::insert_park(doc.printer_profile.bed_um, []))
}

pub(crate) fn at_park(doc: &DesignDoc, park: Option<[u16; 2]>) -> Vec<ResolvedInsertPause> {
    let h = doc.printer_profile.layer_height_um.max(50);
    let mut pauses = vec![];
    for p in &doc.insert_pauses {
        let z = p.pause_z_um.max(h);
        let layer = 1 + (z - 1) / h;
        pauses.push(ResolvedInsertPause {
            id: p.id.clone(),
            insert_kind: p.insert_kind.clone(),
            pause_z_mm: (layer * h) as f64 / 1000.0,
            layer_num: layer as u32,
            gcode: guarded_pause(&p.gcode, &doc.printer_profile.id, &p.insert_kind, park),
            note: p.note.clone(),
        });
    }
    group_pauses(pauses)
}

/// One stop per layer, retaining every instruction and the strongest park.
pub(crate) fn group_pauses(mut pauses: Vec<ResolvedInsertPause>) -> Vec<ResolvedInsertPause> {
    pauses.sort_by_key(|p| p.layer_num);
    let mut out: Vec<ResolvedInsertPause> = vec![];
    for p in pauses {
        if let Some(prev) = out.last_mut().filter(|a| a.layer_num == p.layer_num) {
            prev.note = format!("{} / {}", prev.note, p.note);
            prev.id = format!("{},{}", prev.id, p.id);
            prev.insert_kind = format!("{},{}", prev.insert_kind, p.insert_kind);
            if p.gcode.contains("G0 Z8.")
                || (!prev.gcode.contains("G0 Z") && p.gcode.contains("G0 Z"))
            {
                prev.gcode = p.gcode;
            }
        } else {
            out.push(p);
        }
    }
    out
}

pub fn build_custom_gcode_per_layer_xml(
    pauses: &[ResolvedInsertPause],
    multi_extruder: bool,
) -> Option<String> {
    custom_gcode_for_plates(&[pauses], multi_extruder, 1)
}

pub(crate) fn custom_gcode_for_plates(
    plates: &[impl AsRef<[ResolvedInsertPause]>],
    multi_extruder: bool,
    primary_ext: u8,
) -> Option<String> {
    if plates.iter().all(|p| p.as_ref().is_empty()) {
        return None;
    }
    let mode = if multi_extruder {
        "MultiExtruder"
    } else {
        "SingleExtruder"
    };
    let mut xml = String::with_capacity(512);
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="utf-8"?>"#);
    let _ = writeln!(xml, r#"<custom_gcodes_per_layer>"#);
    for (index, pauses) in plates.iter().enumerate() {
        let _ = writeln!(xml, r#" <plate>"#);
        let _ = writeln!(xml, r#"  <plate_info id="{}"/>"#, index + 1);
        for p in pauses.as_ref() {
            // Snapmaker Orca reads Type::Custom (4) from "extra". Type 1
            // substitutes the machine profile pause and would lose the guard.
            let code = crate::escape_xml(&p.gcode).replace('\n', "&#10;");
            let _ = writeln!(
                xml,
                r#"  <layer top_z="{:.3}" type="4" extruder="{primary_ext}" color="" extra="{code}" gcode="{code}" layer_num="{}" insert_kind="{}" note="{}"/>"#,
                p.pause_z_mm,
                p.layer_num,
                crate::escape_xml(&p.insert_kind),
                crate::escape_xml(&p.note),
            );
        }
        let _ = writeln!(xml, r#"  <mode value="{mode}"/>"#);
        let _ = writeln!(xml, r#" </plate>"#);
    }
    let _ = writeln!(xml, r#"</custom_gcodes_per_layer>"#);
    Some(xml)
}

pub fn format_zones_summary(zones: &[AmsZoneAssignment]) -> String {
    zones
        .iter()
        .map(|z| format!("{}:{}", z.extruder, z.label))
        .collect::<Vec<_>>()
        .join(";")
}

pub(crate) fn pause_gcode(pauses: &[ResolvedInsertPause]) -> String {
    pauses
        .iter()
        .map(|p| p.gcode.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn format_pause_layers_csv(pauses: &[ResolvedInsertPause]) -> String {
    pauses
        .iter()
        .map(|p| p.layer_num.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

pub fn merge_plate_zones(zones: Vec<AmsZoneAssignment>) -> Vec<AmsZoneAssignment> {
    let mut seen = std::collections::BTreeSet::new();
    zones
        .into_iter()
        .filter(|z| seen.insert((z.extruder, z.z_range_um)))
        .collect()
}

fn default_slot_color(extruder: u8) -> &'static str {
    match extruder {
        1 => "#181A1F",
        2 => "#10B981",
        3 => "#F59E0B",
        _ => "#3B82F6",
    }
}

#[cfg(test)]
mod tests {
    use crate::{build_3mf_bytes, inspect_3mf_zip};
    use drawplate_contracts::{
        AmsColorZone, DesignDoc, DimRef, ExtrudeBoolean, FeatureOp, HardwareInsertPause, LoadRole,
        MeshBuffers,
    };

    #[test]
    fn transpile_m400_u1_to_klipper_ferromagnetic_safe_pause_on_snapmaker_u1() {
        let mut doc = DesignDoc::empty();
        doc.title = "MagSafe 6x2 Magnet Dock".to_owned();
        doc.ams_zones = vec![
            AmsColorZone {
                extruder: 1,
                label: "Body Charcoal".to_owned(),
                color_hex: "#181A1F".to_owned(),
                feature_ids: vec!["base".to_owned()],
                z_range_um: None,
            },
            AmsColorZone {
                extruder: 2,
                label: "Accent Emerald".to_owned(),
                color_hex: "#10B981".to_owned(),
                feature_ids: vec!["trim".to_owned()],
                z_range_um: None,
            },
        ];
        doc.insert_pauses = vec![HardwareInsertPause {
            hardware: None,
            id: "magnet_pause".to_owned(),
            insert_kind: "magnet_6x2".to_owned(),
            pause_z_um: 2_400,
            gcode: "M400 U1".to_owned(),
            note: "Drop 6x2mm magnet before roof closes".to_owned(),
        }];
        doc.features.push(FeatureOp::PrimitiveBox {
            top_plane_tilt_mdeg: None,
            dome_chamfer_levels: None,
            id: "base".to_owned(),
            w_um: DimRef::Um(20_000),
            d_um: DimRef::Um(20_000),
            h_um: DimRef::Um(4_000),
            role: LoadRole::EnclosureWall,
            offset_um: [0, 0, 0],
            boolean: ExtrudeBoolean::New,
            corner_radius_um: None,
        });
        let mesh = MeshBuffers {
            triangle_tools: Vec::new(),
            positions: vec![0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0],
            normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            indices: vec![0, 1, 2],
            overhang_class: vec![0; 3],
            z_shear_risk: vec![0.0; 3],
            wall_thickness_um: vec![2400; 3],
            face_ids: vec!["top".to_owned()],
            bounds_min_mm: [0.0, 0.0, 0.0],
            bounds_max_mm: [10.0, 10.0, 4.0],
            volume_mm3: 100.0,
            estimated_grams: 1.0,
            estimated_minutes: 5,
            watertight: true,
        };
        let files =
            inspect_3mf_zip(&build_3mf_bytes(&doc, &mesh, false, None)).expect("valid 3mf zip");
        let custom = files
            .get("Metadata/custom_gcode_per_layer.xml")
            .expect("pause xml present");
        assert!(
            custom.contains("<custom_gcodes_per_layer>") && custom.contains(r#"layer_num="12""#)
        );
        assert!(
            !custom.contains("M400 U1"),
            "Klipper target must never emit Bambu M400 U1"
        );
        assert!(custom.contains("PAUSE") && custom.contains("X262.000 Y262.000"));
        assert!(custom.contains(r#"<layer top_z="2.400" type="4" extruder="1" color="" extra=""#));
        assert!(custom.contains("G0 Z8.000") && custom.contains("M400&#10;PAUSE"));
        assert!(!custom.contains("<code_at_layer"));

        let ms = files.get("Metadata/model_settings.config").unwrap();
        assert!(!ms.contains("M400 U1"));
        let ps: serde_json::Value =
            serde_json::from_str(files.get("Metadata/project_settings.config").unwrap()).unwrap();
        assert!(
            ps["DrawplatePauseGcode"]
                .as_str()
                .unwrap()
                .contains("PAUSE")
        );
        assert!(
            !ps["DrawplatePauseGcode"]
                .as_str()
                .unwrap()
                .contains("M400 U1")
        );
    }

    #[test]
    fn only_authored_magnet_pauses_and_ignores_open_hardware_boss() {
        let mut doc = DesignDoc::empty();
        doc.title = "Squat Rack Magnet Caddy".to_owned();
        assert!(super::detect_insert_pauses(&doc).is_empty());
        doc.insert_pauses.push(HardwareInsertPause {
            hardware: None,
            id: "caddy".into(),
            insert_kind: "magnet_6x2".into(),
            pause_z_um: 2_400,
            gcode: "M400".into(),
            note: "Seat the magnet".into(),
        });
        let pauses = super::detect_insert_pauses(&doc);
        assert_eq!(pauses.len(), 1);
        assert!(pauses[0].gcode.contains("PAUSE") && !pauses[0].gcode.contains("M400 U1"));
        assert_eq!(pauses[0].layer_num, 12);

        let mut boss_doc = DesignDoc::empty();
        boss_doc.features.push(FeatureOp::HardwareBoss {
            id: "m3_boss".to_owned(),
            standard: drawplate_contracts::HardwareStandard::M3,
            bore_um: DimRef::Um(4_100),
            outer_dia_um: DimRef::Um(7_600),
            depth_um: DimRef::Um(6_000),
            offset_um: [0, 0, 0],
        });
        assert!(super::detect_insert_pauses(&boss_doc).is_empty());
    }

    #[test]
    fn microns_round_up_and_same_layer_inserts_share_one_guarded_stop() {
        let mut doc = DesignDoc::empty();
        doc.printer_profile.layer_height_um = 160;
        for (z, kind) in [
            (2240, "nfc_25mm"),
            (2081, "n52_magnet_10x3"),
            (2241, "steel_washer"),
        ] {
            doc.insert_pauses.push(HardwareInsertPause {
                hardware: None,
                id: kind.into(),
                insert_kind: kind.into(),
                pause_z_um: z,
                note: format!("Seat {kind} & check"),
                gcode: "M400".into(),
            });
        }
        let stops = super::detect_insert_pauses(&doc);
        assert_eq!(super::format_pause_layers_csv(&stops), "14,15");
        assert_eq!(stops[0].pause_z_mm, 2.24);
        assert!(stops[0].note.contains("nfc") && stops[0].note.contains("magnet"));
        assert!(stops[0].gcode.contains("G0 Z8.000"));
        assert!(stops[1].gcode.contains("G0 Z6.000"));
        assert!(stops.iter().all(|p| p.gcode.contains("M400\nPAUSE")));
        let xml = super::build_custom_gcode_per_layer_xml(&stops, true).unwrap();
        assert_eq!(xml.matches("<layer ").count(), 2);
        assert!(xml.contains("&amp; check") && xml.contains("top_z=\"2.400\""));
    }

    #[test]
    fn pcb_and_nfc_inserts_lift_and_park_on_u1() {
        for kind in ["pcb_esp32", "nfc_25mm", "m3_brass_nut", "bearing"] {
            let mut doc = DesignDoc::empty();
            assert!(!crate::needs_park(&doc));
            doc.insert_pauses.push(HardwareInsertPause {
                hardware: None,
                id: kind.into(),
                insert_kind: kind.into(),
                pause_z_um: 1200,
                note: String::new(),
                gcode: "PAUSE".into(),
            });
            assert!(crate::needs_park(&doc));
            doc.printer_profile.id = "bambu_p3c".into();
            assert!(!crate::needs_park(&doc));
            let gcode = super::normalize_pause_gcode_for_printer("PAUSE", "snapmaker_u1", kind);
            assert!(
                gcode.contains("SAVE_GCODE_STATE NAME=drawplate_insert"),
                "{kind}: {gcode}"
            );
            assert!(gcode.contains("G0 Z6.000 F900"), "{kind}: {gcode}");
            assert!(
                gcode.contains("G0 X262.000 Y262.000 F9000"),
                "{kind}: {gcode}"
            );
            assert!(
                gcode.contains("M400\nPAUSE\nRESTORE_GCODE_STATE NAME=drawplate_insert MOVE=1"),
                "{kind}: {gcode}"
            );
        }
    }

    #[test]
    fn title_words_never_silently_add_extra_heads() {
        let mut doc = DesignDoc::empty();
        doc.title = "Phone Case Key Ring Gauge Stand".to_owned();
        let zones = super::derive_ams_zones(&doc, false);
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].extruder, 1);

        let zones_with_sup = super::derive_ams_zones(&doc, true);
        assert_eq!(zones_with_sup, zones);
        let laws = crate::compute_u1_survival_laws(&doc, &zones_with_sup, true);
        assert_eq!(laws.zero_scar_support_extruder, Some(4));
        doc.zero_scar_support = Some(false);
        let laws = crate::compute_u1_survival_laws(&doc, &zones_with_sup, true);
        assert_eq!(laws.zero_scar_support_extruder, None);
    }
}
