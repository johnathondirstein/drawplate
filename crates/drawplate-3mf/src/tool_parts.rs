//! Resource IDs are shared by the 3MF component graph and Orca's part metadata.
//! Keep the root IDs stable even on plates mixing single- and multi-head items.

use crate::{AmsZoneAssignment, derive_ams_zones, escape_xml, write_welded_object_xml};
use drawplate_contracts::{DesignDoc, MeshBuffers};
use std::fmt::Write;

pub(crate) struct ToolLayout {
    pub zones: Vec<AmsZoneAssignment>,
    // Object ID, 1-based extruder number. Empty for a single mesh.
    pub parts: Vec<(usize, u8)>,
}

impl ToolLayout {
    pub fn new(doc: &DesignDoc, mesh: &MeshBuffers, support: bool, first_id: usize) -> Self {
        let mut zones = derive_ams_zones(doc, support);
        let mut heads = Vec::new();
        if mesh.triangle_tools.len() == mesh.indices.len() / 3 {
            for &tool in &mesh.triangle_tools {
                let head = tool.min(3) + 1;
                if !heads.contains(&head) {
                    heads.push(head);
                }
            }
        }
        if !heads.is_empty() {
            // The mesh is authoritative. Include default tools even when the doc
            // names only its accent bands, and discard unused inferred tools.
            zones.retain(|z| heads.contains(&z.extruder));
            let slots = doc.printer_profile.effective_toolheads();
            // A head assigned by the mesh prints solid material, even when
            // its document zone has no feature IDs or authored height band.
            let model_range =
                [mesh.bounds_min_mm[2], mesh.bounds_max_mm[2]].map(|z| (z * 1000.).round() as i64);
            for z in &mut zones {
                if z.z_range_um.is_none() && z.feature_ids.is_empty() {
                    z.z_range_um = Some(model_range);
                }
            }
            for &head in &heads {
                if !zones.iter().any(|z| z.extruder == head) {
                    zones.push(AmsZoneAssignment {
                        extruder: head,
                        label: format!("Head {head}"),
                        color_hex: slots[usize::from(head - 1)].color_hex.clone(),
                        feature_ids: Vec::new(),
                        z_range_um: Some(model_range),
                    });
                }
            }
        }
        let parts = if heads.len() > 1 {
            (first_id..).zip(heads).collect()
        } else {
            Vec::new()
        };
        Self { zones, parts }
    }

    fn label(&self, head: u8) -> String {
        self.zones
            .iter()
            .find(|z| z.extruder == head && !z.label.trim().is_empty())
            .map_or_else(|| format!("Head {head}"), |z| z.label.clone())
    }

    pub fn write_object(&self, xml: &mut String, id: usize, name: &str, mesh: &MeshBuffers) {
        if self.parts.is_empty() {
            write_welded_object_xml(xml, id, name, mesh);
            return;
        }
        for &(part, head) in &self.parts {
            let label = format!("{name} - {}", self.label(head));
            let (v, t) = crate::weld_tool_mesh(mesh, Some(head - 1));
            crate::write_mesh_xml(xml, part, &label, &v, &t);
        }
        let _ = writeln!(
            xml,
            r#"    <object id="{id}" name="{}" type="model">"#,
            escape_xml(name)
        );
        let _ = writeln!(xml, "      <components>");
        for &(part, _) in &self.parts {
            let _ = writeln!(xml, r#"        <component objectid="{part}"/>"#);
        }
        let _ = writeln!(xml, "      </components>\n    </object>");
    }

    pub fn write_parts(&self, xml: &mut String) {
        for &(part, head) in &self.parts {
            let _ = writeln!(
                xml,
                r#"    <part id="{part}" subtype="normal_part">
      <metadata key="name" value="{}"/>
      <metadata key="extruder" value="{head}"/>
    </part>"#,
                escape_xml(&self.label(head))
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_3mf_bytes, inspect_3mf_zip};
    use drawplate_contracts::{AmsColorZone, AssemblyBody};
    use std::collections::HashSet;

    // 10 x 10 frame with a 6 x 6 opening. Two connected bands and no internal faces.
    fn frame() -> MeshBuffers {
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        let mut triangle_tools = Vec::new();
        let mut quad = |a, b, c, d, tool| {
            indices.extend([a, b, c, a, c, d]);
            triangle_tools.extend([tool, tool]);
        };
        for z in [0., 1., 3.] {
            for [x, y] in [
                [0., 0.],
                [10., 0.],
                [10., 10.],
                [0., 10.],
                [2., 2.],
                [8., 2.],
                [8., 8.],
                [2., 8.],
            ] {
                positions.extend([x, y, z]);
            }
        }
        for i in 0..4 {
            let j = (i + 1) % 4;
            quad(i, i + 4, j + 4, j, 3);
            quad(i + 16, j + 16, j + 20, i + 20, 1);
            for (offset, tool) in [(0, 3), (8, 1)] {
                let (a, b) = (i + offset, j + offset);
                quad(a, b, b + 8, a + 8, tool);
                quad(b + 4, a + 4, a + 12, b + 12, tool);
            }
        }
        MeshBuffers {
            positions,
            indices,
            triangle_tools,
            normals: Vec::new(),
            overhang_class: Vec::new(),
            z_shear_risk: Vec::new(),
            wall_thickness_um: Vec::new(),
            face_ids: Vec::new(),
            bounds_min_mm: [0.; 3],
            bounds_max_mm: [10., 10., 3.],
            volume_mm3: 192.,
            estimated_grams: 0.25,
            estimated_minutes: 1,
            watertight: true,
        }
    }

    // Check the actual archived vertices, including any new scan-line points.
    fn closed_volume(xml: &str) -> f64 {
        let mut edges = HashSet::new();
        let mut points = Vec::<[f64; 3]>::new();
        let mut volume = 0.;
        for line in xml.lines() {
            let mut values = line.split('"').skip(1).step_by(2);
            if line.contains("<vertex ") {
                points.push(std::array::from_fn(|_| {
                    values.next().unwrap().parse().unwrap()
                }));
            } else if line.contains("<triangle ") {
                let [a, b, c]: [usize; 3] =
                    std::array::from_fn(|_| values.next().unwrap().parse().unwrap());
                for (i, j) in [(a, b), (b, c), (c, a)] {
                    assert_ne!(i, j);
                    assert!(edges.insert((i, j)));
                }
                let [p, q, r] = [points[a], points[b], points[c]];
                for (i, coord) in p.iter().enumerate() {
                    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                    volume += coord * (q[j] * r[k] - r[j] * q[k]) / 6.;
                }
            }
        }
        assert!(edges.iter().all(|&(a, b)| edges.contains(&(b, a))));
        volume
    }

    #[test]
    fn closed_head_volumes_and_zero_tower_survive_single_and_split_archives() {
        let mut doc = DesignDoc::empty();
        doc.zero_prime_tower = true;
        doc.bodies.push(AssemblyBody {
            id: "body".into(),
            name: "Frame".into(),
            features: vec![],
            orient_top_down: false,
            offset_xy_um: [0; 2],
            ams_zones: [
                (4, "Black", "#000000", [0, 1000]),
                (2, "Red", "#FF0000", [1000, 3000]),
            ]
            .map(|(extruder, label, color, range)| AmsColorZone {
                extruder,
                label: label.into(),
                color_hex: color.into(),
                feature_ids: vec![],
                z_range_um: Some(range),
            })
            .to_vec(),
        });
        let single = build_3mf_bytes(&doc, &frame(), false, None);
        for (bytes, n) in [(single, 1)] {
            let files = inspect_3mf_zip(&bytes).unwrap();
            let model = &files["3D/3dmodel.model"];
            let settings = &files["Metadata/model_settings.config"];
            let project: serde_json::Value =
                serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
            assert_eq!(project["enable_prime_tower"], "0");
            assert_eq!(project["flush_into_infill"], "1");
            assert_eq!(project["flush_into_support"], "1");
            assert_eq!(
                project["drawplate_ams_zones"][1]["zRangeUm"],
                serde_json::json!([1000, 3000])
            );
            assert_eq!(project["filament_colour"][1], "#FF0000");
            assert_eq!(model.matches("<components>").count(), n);
            assert_eq!(settings.matches("<part ").count(), 2 * n);
            assert_eq!(model.matches("<mesh>").count(), 2 * n);
            for (index, xml) in model.split("<mesh>").skip(1).enumerate() {
                let id = n + 1 + index;
                let (extruder, volume) = if index % 2 == 0 { (4, 64.) } else { (2, 128.) };
                assert!(model.contains(&format!(r#"<component objectid="{id}"/>"#)));
                let part = settings
                    .split_once(&format!(r#"<part id="{id}""#))
                    .unwrap()
                    .1
                    .split_once("</part>")
                    .unwrap()
                    .0;
                assert!(
                    part.contains(&format!(r#"<metadata key="extruder" value="{extruder}"/>"#))
                );
                assert!(
                    (closed_volume(xml.split_once("</mesh>").unwrap().0) - volume).abs() < 1e-6
                );
            }
            if n == 2 {
                assert_eq!(settings.matches("<plate>").count(), 2);
                assert!(model.contains("459.0000 135.0000 0"));
            }
        }
    }
}
