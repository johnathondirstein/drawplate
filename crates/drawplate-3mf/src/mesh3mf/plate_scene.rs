#![forbid(unsafe_code)]

//! Loads the meshes of one plate, for checks that must never mistake a gap for a pass.
//!
//! [`super::load_3mf_scene_from_bytes`] skips a model file it cannot read. Here that is an error,
//! because a part that is quietly missing would look like a part without faults. Only the model
//! files this plate uses are unpacked, and never any G-code.

use super::{Models, ROOT_MODEL_PATH, Scene3mf, normalize_model_path, parse_part_config};
use crate::{
    bambu_xml::{ItemPlaces, build_item_places, start_tags},
    zip::{extract, most_unpacked, zip_entry_names},
};
use std::collections::{BTreeMap, HashMap};

const MODEL_SETTINGS: &str = "metadata/model_settings.config";
const PROJECT_SETTINGS: &str = "metadata/project_settings.config";

/// The parts of one plate, modifiers and negative volumes included. `scene.parts`,
/// `split_paint` and `mirrored` run in step.
#[derive(Debug, Default)]
pub(crate) struct PlateScene {
    pub scene: Scene3mf,
    /// Per part: triangle number and raw paint string of every face marked 255. That is a face
    /// painted in pieces, or a whole face in a filament slot above 4.
    pub split_paint: Vec<Vec<(u32, Box<str>)>>,
    /// Per part: the placement mirrors it, so corners 1 and 2 of each triangle were swapped to
    /// keep it facing outward. A paint string counts corners in the file's order, before the swap.
    pub mirrored: Vec<bool>,
    /// The name the slicer shows for each build item, by `PartMeta3mf::build_item`.
    pub item_names: BTreeMap<usize, String>,
    /// The file holds a slicer's project settings, so its heights are the ones that get sliced.
    pub is_project: bool,
}

/// The root model and both settings files, as text.
struct Root {
    model: String,
    model_settings: String,
    places: ItemPlaces,
    is_project: bool,
}

fn text(path: &str, bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| format!("{path} in the 3MF is not UTF-8 text."))
}

/// Unpacks the members whose path matches, whatever their letter case or leading slash.
fn unpack(bytes: &[u8], wanted: &[&str]) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut found = HashMap::new();
    for (name, data) in extract(bytes, |name, _| {
        wanted.contains(&normalize_model_path(name).as_str())
    })? {
        let path = normalize_model_path(&name);
        if found.insert(path, data).is_some() {
            return Err(format!("The 3MF holds {name} twice."));
        }
    }
    Ok(found)
}

fn read_root(bytes: &[u8]) -> Result<Root, String> {
    let mut files = unpack(bytes, &[ROOT_MODEL_PATH, MODEL_SETTINGS, PROJECT_SETTINGS])?;
    let mut take = |path: &str| files.remove(path).map(|data| text(path, data)).transpose();
    let model = take(ROOT_MODEL_PATH)?.ok_or("missing 3D/3dmodel.model inside 3MF")?;
    let model_settings = take(MODEL_SETTINGS)?.unwrap_or_default();
    let project_settings = take(PROJECT_SETTINGS)?.unwrap_or_default();
    let places = build_item_places(&model, &model_settings, &project_settings);
    Ok(Root {
        model,
        model_settings,
        places,
        is_project: !project_settings.trim().is_empty(),
    })
}

/// True when the archive holds a model, as opposed to a sliced file saved without its meshes.
/// It does not say that the model can be read.
pub(crate) fn holds_model(bytes: &[u8]) -> Result<bool, String> {
    let Some(root) = unpack(bytes, &[ROOT_MODEL_PATH])?.remove(ROOT_MODEL_PATH) else {
        // Model files without the root that places them are a damaged model, not a missing one.
        return Ok(zip_entry_names(bytes)?
            .iter()
            .any(|name| normalize_model_path(name).ends_with(".model")));
    };
    let root = text(ROOT_MODEL_PATH, root)?;
    Ok(start_tags(&root).any(|(tag, _)| matches!(tag, "triangle" | "component" | "item")))
}

/// How many plates a project has, at least one.
pub(crate) fn plate_count(bytes: &[u8]) -> Result<usize, String> {
    Ok(read_root(bytes)?.places.plates)
}

/// Loads the meshes on one plate. `plate` counts from zero, like `PartMeta3mf::plate`.
///
/// `PartMeta3mf::build_item` stays the item's number in the whole project. Coordinates still
/// include the plate offset.
pub(crate) fn load_plate_scene(bytes: &[u8], plate: usize) -> Result<PlateScene, String> {
    let Root {
        model,
        model_settings,
        places,
        is_project,
    } = read_root(bytes)?;
    let shown = plate + 1;
    if plate >= places.plates {
        let plates = places.plates;
        return Err(format!(
            "The model has no plate {shown}. Its plates are 1 to {plates}."
        ));
    }
    let (config, whole) = parse_part_config(&model_settings);
    whole.map_err(|e| format!("Cannot read the part settings of the model: {e}"))?;
    drop(model_settings);

    let mut models = Models::default();
    let build_items = models.read_root(&model, true)?;
    drop(model);
    if build_items.len() != places.items.len() {
        return Err("Cannot tell which plate each part of the model is on.".to_owned());
    }
    let here: Vec<_> = build_items
        .iter()
        .zip(&places.items)
        .filter(|&(_, &(on, _))| on == plate)
        .map(|(item, _)| item)
        .collect();
    if here.is_empty() {
        return Err(format!("Plate {shown} of the model holds no parts."));
    }

    let mut unpacked = 0usize;
    while let Some(path) = models.unread_file(&here) {
        let data = unpack(bytes, &[&path])?
            .remove(&path)
            .ok_or_else(|| format!("The model file {path} is missing. Plate {shown} needs it."))?;
        unpacked = unpacked.saturating_add(data.len());
        if unpacked > most_unpacked(bytes.len()) {
            return Err("The model is too large to check here.".to_owned());
        }
        models
            .read(&path, &text(&path, data)?, true)
            .map_err(|e| format!("Cannot read the model file {path}: {e}"))?;
    }

    let placed = models.place(&build_items, &config, &places, Some(plate))?;
    let item_names = placed
        .scene
        .meta
        .iter()
        .filter_map(|meta| {
            let id = build_items[meta.build_item].object_id;
            Some((meta.build_item, config.object_name.get(&id)?.clone()))
        })
        .collect();
    Ok(PlateScene {
        scene: placed.scene,
        split_paint: placed.split_paint,
        mirrored: placed.mirrored,
        item_names,
        is_project,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh3mf::{PartSubtype3mf, load_3mf_scene_from_bytes};
    use crate::write_pkzip_stored_bytes;

    /// One solid tetrahedron. `paint` goes on its second face.
    fn object(id: u32, paint: &str) -> String {
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/><vertex x="0" y="0" z="10"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"{paint}/><triangle v1="1" v2="2" v3="3"/><triangle v1="2" v2="0" v3="3"/></triangles></mesh></object>"#
        )
    }

    fn model(resources: &str, build: &str) -> String {
        format!(
            r#"<model unit="millimeter"><resources>{resources}</resources><build>{build}</build></model>"#
        )
    }

    fn item(id: u32, x: f64, y: f64) -> String {
        format!(r#"<item objectid="{id}" transform="1 0 0 0 1 0 0 0 1 {x} {y} 0"/>"#)
    }

    /// Objects 2 and 4 hold their meshes in files of their own, one on each of two plates.
    fn two_plates() -> String {
        let shell = |id: u32| {
            format!(
                r#"<object id="{id}" type="model"><components><component p:path="/3D/Objects/o{id}.model" objectid="1"/></components></object>"#
            )
        };
        model(
            &(shell(2) + &shell(4)),
            &(item(2, 135.0, 135.0) + &item(4, 459.0, 135.0)),
        )
    }

    const LISTED: &str = r#"<config><object id="2"><metadata key="name" value="Base &amp; lid"/><part id="1" subtype="normal_part"><metadata key="name" value="inner"/></part></object><object id="4"><part id="1" subtype="negative_part"/></object><plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="2"/><metadata key="instance_id" value="0"/></model_instance></plate><plate><metadata key="plater_id" value="2"/><model_instance><metadata key="object_id" value="4"/><metadata key="instance_id" value="0"/></model_instance></plate></config>"#;
    /// Real files leave the lists empty, and then the position decides.
    const UNLISTED: &str = r#"<config><plate><metadata key="plater_id" value="1"/></plate><plate><metadata key="plater_id" value="2"/></plate></config>"#;

    fn archive(root: &str, settings: &str, more: &[(&str, &str)]) -> Vec<u8> {
        let mut files = vec![
            ("3D/3dmodel.model", root.as_bytes()),
            ("Metadata/model_settings.config", settings.as_bytes()),
            (
                "Metadata/project_settings.config",
                br#"{"printer_model":"Snapmaker U1"}"#.as_slice(),
            ),
        ];
        files.extend(more.iter().map(|&(name, text)| (name, text.as_bytes())));
        write_pkzip_stored_bytes(&files)
    }

    #[test]
    fn each_plate_gets_its_own_parts_with_or_without_a_parts_list() {
        let part = model(&object(1, ""), "");
        for settings in [LISTED, UNLISTED] {
            let bytes = archive(
                &two_plates(),
                settings,
                &[
                    ("3D/Objects/o2.model", &part),
                    ("3D/Objects/o4.model", &part),
                ],
            );
            assert_eq!(plate_count(&bytes).unwrap(), 2);
            assert!(holds_model(&bytes).unwrap());
            for (plate, x) in [(0, 0.0), (1, 324.0)] {
                let got = load_plate_scene(&bytes, plate).unwrap();
                assert_eq!(got.scene.parts.len(), 1, "{settings}");
                let meta = got.scene.meta[0];
                assert_eq!((meta.plate, meta.build_item), (plate, plate));
                assert_eq!(meta.plate_offset_mm, [x, 0.0]);
                assert_eq!(got.scene.parts[0].aabb_min, [135.0 + x, 135.0, 0.0]);
            }
            let all = load_3mf_scene_from_bytes(&bytes).unwrap();
            assert_eq!([all.meta[0].plate, all.meta[1].plate], [0, 1]);
            let err = load_plate_scene(&bytes, 2).unwrap_err();
            assert!(err.contains("no plate 3"), "{err}");
        }
    }

    #[test]
    fn names_and_purpose_come_from_the_part_settings() {
        let part = model(&object(1, ""), "");
        let bytes = archive(
            &two_plates(),
            LISTED,
            &[
                ("3D/Objects/o2.model", &part),
                ("3D/Objects/o4.model", &part),
            ],
        );
        let first = load_plate_scene(&bytes, 0).unwrap();
        assert_eq!(first.item_names[&0], "Base & lid");
        let second = load_plate_scene(&bytes, 1).unwrap();
        assert!(second.item_names.is_empty());
        assert_eq!(second.scene.meta[0].subtype, PartSubtype3mf::Negative);

        let damaged = LISTED.replace("</config>", "");
        let bytes = archive(&two_plates(), &damaged, &[("3D/Objects/o2.model", &part)]);
        let err = load_plate_scene(&bytes, 0).unwrap_err();
        assert!(err.contains("part settings"), "{err}");
    }

    #[test]
    fn a_missing_model_file_is_an_error_on_the_plate_that_needs_it() {
        let part = model(&object(1, ""), "");
        let bytes = archive(
            &two_plates(),
            LISTED,
            &[("3D/Objects/o4.model", part.as_str())],
        );
        let err = load_plate_scene(&bytes, 0).unwrap_err();
        assert!(
            err.contains("3d/objects/o2.model") && err.contains("missing"),
            "{err}"
        );
        assert_eq!(load_plate_scene(&bytes, 1).unwrap().scene.parts.len(), 1);
    }

    /// The first object is whole and the file breaks off after it. The usual loader keeps that
    /// object and says nothing.
    #[test]
    fn a_model_file_that_breaks_off_is_an_error_on_the_plate_that_needs_it() {
        let part = model(&object(1, ""), "");
        let broken = part.replace("</resources>", r#"<object id="7"><mesh>"#);
        let bytes = archive(
            &two_plates(),
            LISTED,
            &[
                ("3D/Objects/o2.model", &broken),
                ("3D/Objects/o4.model", &part),
            ],
        );
        assert_eq!(load_3mf_scene_from_bytes(&bytes).unwrap().parts.len(), 2);
        let err = load_plate_scene(&bytes, 0).unwrap_err();
        assert!(err.contains("3d/objects/o2.model"), "{err}");
        assert_eq!(load_plate_scene(&bytes, 1).unwrap().scene.parts.len(), 1);
    }

    #[test]
    fn an_empty_plate_is_an_error() {
        let bytes = archive(
            &model(&object(2, ""), &item(2, 135.0, 135.0)),
            UNLISTED,
            &[],
        );
        assert_eq!(load_plate_scene(&bytes, 0).unwrap().scene.parts.len(), 1);
        let err = load_plate_scene(&bytes, 1).unwrap_err();
        assert!(err.contains("holds no parts"), "{err}");
    }

    #[test]
    fn a_file_sliced_without_its_meshes_holds_no_model() {
        let bare = archive(&model("", ""), "<config/>", &[]);
        assert!(!holds_model(&bare).unwrap());
        let gcode_only = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", b"G28")]);
        assert!(!holds_model(&gcode_only).unwrap());
        let no_root = write_pkzip_stored_bytes(&[("3D/Objects/o2.model", b"<model/>")]);
        assert!(holds_model(&no_root).unwrap());
        assert!(load_plate_scene(&no_root, 0).is_err());
    }

    #[test]
    fn paint_strings_are_kept_with_their_face_and_corner_order() {
        let painted = object(2, r#" paint_color="8421C""#)
            + &object(3, r#" mmu_segmentation="2C""#)
            + &object(5, r#" paint_color="8""#);
        let mirrored =
            r#"<item objectid="3" transform="-1 0 0 0 1 0 0 0 1 50 50 0" printable="0"/>"#;
        let build = item(2, 100.0, 100.0) + mirrored + &item(5, 150.0, 150.0);
        let bytes = archive(&model(&painted, &build), "<config/>", &[]);
        let got = load_plate_scene(&bytes, 0).unwrap();
        assert_eq!(got.split_paint[0], [(1, "8421C".into())]);
        assert_eq!(got.split_paint[1], [(1, "2C".into())]);
        assert!(got.split_paint[2].is_empty());
        assert_eq!(
            got.scene.triangle_paint,
            [[0, 255, 0, 0], [0, 255, 0, 0], [0, 2, 0, 0]]
        );
        assert_eq!(got.mirrored, [false, true, false]);
        assert_eq!(got.scene.parts[0].tris[1], [0, 1, 3]);
        assert_eq!(got.scene.parts[1].tris[1], [0, 3, 1]);
        let printable: Vec<bool> = got.scene.meta.iter().map(|m| m.printable).collect();
        assert_eq!(printable, [true, false, true]);
    }
}
