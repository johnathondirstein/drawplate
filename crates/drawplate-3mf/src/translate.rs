#![forbid(unsafe_code)]

use crate::mesh3mf_xform::{
    XmlEvent, attr_val, local_xml_name, parse_transform_attr, scan_xml_events, unit_scale_from_str,
};
use crate::{inspect_3mf_zip_binary, write_pkzip_stored_bytes};

/// Translate build instances in the project model. Slice again after moving:
/// embedded toolpaths would be stale, so only unsliced projects are accepted.
pub fn translate_project_3mf_xy(bytes: &[u8], dx_mm: f64, dy_mm: f64) -> Result<Vec<u8>, String> {
    if !dx_mm.is_finite() || !dy_mm.is_finite() {
        return Err("Provide finite X and Y distances in mm.".into());
    }
    let mut files = inspect_3mf_zip_binary(bytes)?;
    crate::sliced::require_unsliced(files.keys())?;
    let (_, model) = files
        .iter_mut()
        .find(|(path, _)| path.eq_ignore_ascii_case("3D/3dmodel.model"))
        .ok_or("The project is missing its 3D model.")?;
    let xml = std::str::from_utf8(model).map_err(|e| e.to_string())?;
    let mut moved = String::with_capacity(xml.len());
    let mut cursor = 0;
    let mut scale = 1.0;
    scan_xml_events(xml, |stack, event| {
        let XmlEvent::Start { name, attrs, .. } = event else {
            return Ok(());
        };
        if stack.is_empty() && local_xml_name(name) == "model" {
            scale = unit_scale_from_str(attr_val(attrs, "unit"));
        }
        if !matches!(stack, [root, build] if local_xml_name(root) == "model"
            && local_xml_name(build) == "build")
            || local_xml_name(name) != "item"
        {
            return Ok(());
        }
        let raw = attr_val(attrs, "transform");
        let mut transform = parse_transform_attr(raw)?;
        transform[9] += dx_mm / scale;
        transform[10] += dy_mm / scale;
        if !transform[9].is_finite() || !transform[10].is_finite() {
            return Err("The translated position is out of range.".into());
        }
        let value = transform.map(|n| n.to_string()).join(" ");
        // The tokenizer borrows names and values directly from this XML.
        let offset = |s: &str| s.as_ptr() as usize - xml.as_ptr() as usize;
        if let Some(old) = raw {
            let start = offset(old);
            moved.push_str(&xml[cursor..start]);
            moved.push_str(&value);
            cursor = start + old.len();
        } else {
            let end = offset(name) + name.len();
            moved.push_str(&xml[cursor..end]);
            moved.push_str(&format!(r#" transform="{value}""#));
            cursor = end;
        }
        Ok(())
    })?;
    if cursor == 0 {
        return Err("The project has no build items to move.".into());
    }
    moved.push_str(&xml[cursor..]);
    *model = moved.into_bytes();
    let entries: Vec<_> = files
        .iter()
        .map(|(path, data)| (path.as_str(), data.as_slice()))
        .collect();
    Ok(write_pkzip_stored_bytes(&entries))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{generate_showcase_support_3mf, mesh3mf::load_3mf_scene_from_bytes};

    #[test]
    fn translated_u1_project_round_trips_geometry_and_preserves_payloads() {
        let original = generate_showcase_support_3mf();
        let moved = translate_project_3mf_xy(&original, -67.0, 34.0).unwrap();
        let restored = translate_project_3mf_xy(&moved, 67.0, -34.0).unwrap();
        let before = load_3mf_scene_from_bytes(&original).unwrap();
        assert!(!before.parts.is_empty());
        for (bytes, dx, dy) in [(&moved, -67.0, 34.0), (&restored, 0.0, 0.0)] {
            let after = load_3mf_scene_from_bytes(bytes).unwrap();
            assert_eq!(before.meta, after.meta);
            assert_eq!(before.parts.len(), after.parts.len());
            for (a, b) in before.parts.iter().zip(after.parts) {
                assert_eq!(a.tris, b.tris);
                assert_eq!(a.extruder, b.extruder);
                for ([x, y, z], v) in a.verts.iter().zip(b.verts) {
                    assert_eq!([x + dx, y + dy, *z], v);
                }
            }
            let mut input = inspect_3mf_zip_binary(&original).unwrap();
            let mut output = inspect_3mf_zip_binary(bytes).unwrap();
            input.remove("3D/3dmodel.model");
            output.remove("3D/3dmodel.model");
            assert_eq!(input, output);
        }
    }

    #[test]
    fn shifts_only_build_items_in_model_units() {
        let xml = r#"<model unit="inch"><resources><component transform="1 0 0 0 1 0 0 0 1 1 0 0"/></resources>
            <build><!-- <item/> --><item objectid="1"/><item objectid="2" transform='0 1 0 -1 0 0 0 0 1 3 4 5'/></build></model>"#;
        let bytes = write_pkzip_stored_bytes(&[("3D/3dmodel.model", xml.as_bytes())]);
        let moved = translate_project_3mf_xy(&bytes, 25.4, -50.8).unwrap();
        let text = &crate::inspect_3mf_zip(&moved).unwrap()["3D/3dmodel.model"];
        assert!(text.contains(r#"transform="1 0 0 0 1 0 0 0 1 1 -2 0""#));
        assert!(text.contains("transform='0 1 0 -1 0 0 0 0 1 4 2 5'"));
        assert!(text.starts_with(xml.split("<item objectid").next().unwrap()));
        assert!(translate_project_3mf_xy(&bytes, f64::NAN, 0.0).is_err());
    }
}
