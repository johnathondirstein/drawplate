#![forbid(unsafe_code)]

//! Independent physical plates, each with one build item per rigid piece.
//! Model coordinates follow Snapmaker Orca's row-major, 20% gutter layout.
use crate::{
    build_project_settings_json, derive_ams_zones, escape_xml, write_model_provenance_metadata,
    write_welded_object_xml, zip::package_3mf_zip,
};
use drawplate_contracts::{DesignDoc, MeshBuffers};
use std::fmt::Write;

pub struct PlatePart {
    pub name: String,
    pub head: u8,
    pub mesh: MeshBuffers,
}
pub struct AssemblyPlate {
    pub name: String,
    pub parts: Vec<PlatePart>,
    pub support: bool,
}

pub fn build_assembly_project(
    doc: &DesignDoc,
    plates: &[AssemblyPlate],
) -> Result<Vec<u8>, String> {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
"#,
    );
    write_model_provenance_metadata(&mut xml, &doc.title, doc, true);
    xml.push_str("  <resources>\n");
    let mut build = String::new();
    let mut settings = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<config>\n");
    let mut layout = String::new();
    let cols = (plates.len() as f64).sqrt().ceil() as usize;
    let bed = doc.printer_profile.bed_um.map(|u| u as f64 / 1000.0);
    let mut id = 0;
    for (i, plate) in plates.iter().enumerate() {
        let tx = bed[0] * (0.5 + 1.2 * (i % cols) as f64);
        let ty = bed[1] * (0.5 - 1.2 * (i / cols) as f64);
        let _ = writeln!(
            layout,
            r#"  <plate>
    <metadata key="plater_id" value="{}"/>
    <metadata key="plater_name" value="{}"/>"#,
            i + 1,
            escape_xml(&plate.name)
        );
        for part in &plate.parts {
            // Reserve the back-right 64 mm square on EVERY plate. The four-head
            // 30 mm rib tower with an 8 mm brim reaches 8.1 mm left and front,
            // 51.1 mm right and 50.5 mm back. Allow 2 mm extra part clearance.
            let m = &part.mesh;
            let clear = m.indices.as_chunks::<3>().0.iter().all(|tri| {
                (0..2).any(|axis| {
                    tri.iter().all(|&i| {
                        m.positions[i as usize * 3 + axis] as f64 <= bed[axis] / 2. - 64. + 1e-5
                    })
                })
            });
            if !clear {
                return Err(format!(
                    "Leave room for the purge tower on plate {}.",
                    i + 1
                ));
            }
            id += 1;
            write_welded_object_xml(&mut xml, id, &part.name, &part.mesh);
            let _ = writeln!(
                build,
                r#"    <item objectid="{id}" transform="1 0 0 0 1 0 0 0 1 {tx:.4} {ty:.4} 0"/>"#
            );
            let _ = writeln!(
                settings,
                r#"  <object id="{id}">
    <metadata key="name" value="{}"/>
    <metadata key="extruder" value="{}"/>
    <metadata key="wall_loops" value="{}"/>
    <metadata key="sparse_infill_density" value="{}%"/>
    <metadata key="enable_support" value="{}"/>
  </object>"#,
                escape_xml(&part.name),
                part.head,
                doc.wall_loops,
                doc.infill_pct,
                u8::from(plate.support)
            );
            let _ = writeln!(
                layout,
                r#"    <model_instance>
      <metadata key="object_id" value="{id}"/>
      <metadata key="instance_id" value="0"/>
      <metadata key="identify_id" value="{id}"/>
    </model_instance>"#
            );
        }
        layout.push_str("  </plate>\n");
    }
    let _ = writeln!(
        xml,
        "  </resources>\n  <build>\n{build}  </build>\n</model>"
    );
    let _ = writeln!(settings, "{layout}</config>");
    let support = plates.iter().any(|p| p.support);
    let zones = derive_ams_zones(doc, support);
    let project = build_project_settings_json(doc, support, &zones, &[]);
    let mut config: serde_json::Value =
        serde_json::from_str(&project).map_err(|e| e.to_string())?;
    config["prime_tower_width"] = "30".into();
    config["prime_tower_brim_width"] = "8".into();
    for (axis, key) in ["wipe_tower_x", "wipe_tower_y"].iter().enumerate() {
        config[*key] = serde_json::json!(vec![format!("{:.3}", bed[axis] - 52.); plates.len()]);
    }
    Ok(package_3mf_zip(&xml, &settings, &config.to_string(), None))
}
