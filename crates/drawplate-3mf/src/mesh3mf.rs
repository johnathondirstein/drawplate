#![forbid(unsafe_code)]

use crate::bambu_xml::{ItemPlaces, build_item_places};
use crate::inspect_3mf_zip_binary;
pub use crate::mesh3mf_xform::PartSubtype3mf;
use crate::mesh3mf_xform::{
    BuildItem3mf, ComponentRef3mf, LeafResolver3mf, ObjectDef3mf, PartConfig3mf, XmlEvent,
    apply_3x4_scaled, attr_val, det_linear_3x4, local_xml_name, parse_transform_attr,
    scan_xml_events, unit_scale_from_str,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct MeshPart3mf {
    pub id: u32,
    pub name: String,
    pub extruder: u8,
    pub verts: Vec<[f64; 3]>,
    pub tris: Vec<[u32; 3]>,
    pub aabb_min: [f64; 3],
    pub aabb_max: [f64; 3],
    pub volume_cm3: f64,
    pub surface_area_mm2: f64,
}

/// How the slicer treats a part, and which build item and plate it belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartMeta3mf {
    /// Index of the `<item>` the part came from. Parts of one item print as one assembly.
    pub build_item: usize,
    pub subtype: PartSubtype3mf,
    /// The build item's `printable` flag.
    pub printable: bool,
    /// The part's plate, counted from zero. Plate 1 in the slicer is 0 here.
    pub plate: usize,
    /// Offset of the part's plate. Subtract it for coordinates on that plate's own bed.
    pub plate_offset_mm: [f64; 2],
}

impl Default for PartMeta3mf {
    fn default() -> Self {
        Self {
            build_item: 0,
            subtype: PartSubtype3mf::Normal,
            printable: true,
            plate: 0,
            plate_offset_mm: [0.0; 2],
        }
    }
}

impl PartMeta3mf {
    /// True when the part becomes plastic, so physical checks apply to it.
    pub fn prints(&self) -> bool {
        self.printable && self.subtype == PartSubtype3mf::Normal
    }
}

/// Every mesh on the plate. `meta[i]` describes `parts[i]`.
#[derive(Debug, Clone, Default)]
pub struct Scene3mf {
    pub parts: Vec<MeshPart3mf>,
    pub meta: Vec<PartMeta3mf>,
    /// Whole-face paint per part, 0 for inherited head, 255 for a subdivided face.
    pub triangle_paint: Vec<Vec<u8>>,
}

pub fn load_3mf_parts(path: &Path) -> Result<Vec<MeshPart3mf>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    load_3mf_parts_from_bytes(&bytes)
}

pub fn load_3mf_embedded_entry(path: &Path, entry_name: &str) -> Result<Option<Vec<u8>>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let entries = inspect_3mf_zip_binary(&bytes)?;
    let trimmed = entry_name.trim_start_matches('/');
    let with_slash = format!("/{trimmed}");
    Ok(entries
        .get(trimmed)
        .or_else(|| entries.get(&with_slash))
        .cloned())
}

mod plate_scene;
mod transform;
pub(crate) use plate_scene::{PlateScene, holds_model, load_plate_scene, plate_count};
pub use transform::{rotate_mesh_part_around_axis, translate_mesh_part};

pub fn load_3mf_parts_from_bytes(bytes: &[u8]) -> Result<Vec<MeshPart3mf>, String> {
    Ok(load_3mf_scene_from_bytes(bytes)?.parts)
}

/// Loads every mesh together with its purpose, build item and plate.
pub fn load_3mf_scene_from_bytes(bytes: &[u8]) -> Result<Scene3mf, String> {
    parse_scene(&crate::inspect_3mf_for_proof(bytes)?)
}

const ROOT_MODEL_PATH: &str = "3d/3dmodel.model";
/// The most triangles a project may hold, with every copy of a part counted.
pub const MAX_TOTAL_TRIANGLES: usize = 2_000_000;
/// Three separate points per triangle, the most a mesh without shared points needs.
pub const MAX_TOTAL_POINTS: usize = 3 * MAX_TOTAL_TRIANGLES;

pub(crate) fn normalize_model_path(raw: &str) -> String {
    raw.trim().trim_start_matches('/').to_ascii_lowercase()
}

pub(crate) fn parse_scene(
    entries: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<Scene3mf, String> {
    let model_bytes = entries
        .iter()
        .find(|(k, _)| normalize_model_path(k) == ROOT_MODEL_PATH)
        .map(|(_, v)| v)
        .ok_or_else(|| "missing 3D/3dmodel.model inside 3MF".to_string())?;
    let model_xml =
        std::str::from_utf8(model_bytes).map_err(|e| format!("3dmodel UTF-8 error: {e}"))?;

    let metadata = |name: &str| {
        entries
            .iter()
            .find(|(k, _)| normalize_model_path(k) == name)
            .and_then(|(_, v)| std::str::from_utf8(v).ok())
            .unwrap_or("")
    };
    let model_settings = metadata("metadata/model_settings.config");
    // What was read before a damaged spot still counts here. `load_plate_scene` refuses it.
    let (config, _) = parse_part_config(model_settings);
    let places = build_item_places(
        model_xml,
        model_settings,
        metadata("metadata/project_settings.config"),
    );

    let mut extra_models = HashMap::<String, &str>::new();
    for (k, v) in entries {
        let norm = normalize_model_path(k);
        if norm != ROOT_MODEL_PATH
            && norm.ends_with(".model")
            && let Ok(xml) = std::str::from_utf8(v)
        {
            extra_models.insert(norm, xml);
        }
    }

    parse_3dmodel_objects(model_xml, &extra_models, &config, &places)
}

/// The settings, and whether they could be read to the end.
fn parse_part_config(xml: &str) -> (PartConfig3mf, Result<(), String>) {
    let mut out = PartConfig3mf::default();
    let mut cur_obj_id: Option<u32> = None;
    let mut cur_part_id: Option<u32> = None;
    let whole = scan_xml_events(xml, |path, ev| {
        match ev {
            XmlEvent::Start { name, attrs, .. } => {
                let lname = local_xml_name(name);
                if lname == "object" {
                    cur_obj_id = attr_val(attrs, "id").and_then(|v| v.parse::<u32>().ok());
                } else if lname == "part" && path.iter().any(|&p| local_xml_name(p) == "object") {
                    cur_part_id = attr_val(attrs, "id").and_then(|v| v.parse::<u32>().ok());
                    if let (Some(oid), Some(pid)) = (cur_obj_id, cur_part_id)
                        && let Some(subtype) = attr_val(attrs, "subtype")
                    {
                        out.part_subtype
                            .insert((oid, pid), PartSubtype3mf::from_config(subtype));
                    }
                } else if lname == "metadata"
                    && attr_val(attrs, "key") == Some("name")
                    && cur_part_id.is_none()
                    && let (Some(oid), Some(name)) = (cur_obj_id, attr_val(attrs, "value"))
                {
                    out.object_name
                        .entry(oid)
                        .or_insert_with(|| unescape_xml(name));
                } else if lname == "metadata"
                    && attr_val(attrs, "key") == Some("extruder")
                    && let Some(oid) = cur_obj_id
                    // Slot 0 means "inherit", so it is the same as no entry.
                    && let Some(ext) = attr_val(attrs, "value")
                        .and_then(|v| v.parse::<u8>().ok())
                        .filter(|&v| v >= 1)
                {
                    if let Some(pid) = cur_part_id {
                        out.part_ext.insert((oid, pid), ext.min(4));
                    } else {
                        out.object_ext.entry(oid).or_insert(ext.min(4));
                    }
                }
            }
            XmlEvent::End { name } => {
                let lname = local_xml_name(name);
                if lname == "part" {
                    cur_part_id = None;
                } else if lname == "object" {
                    cur_obj_id = None;
                }
            }
        }
        Ok(())
    });
    (out, whole)
}

/// Reads one model file. An error can leave its earlier objects in `objs`, so a caller that
/// carries on after one must not treat the file as read.
fn parse_model_resources_into(
    model_path: &str,
    xml: &str,
    objs: &mut HashMap<(String, u32), ObjectDef3mf>,
    require_build: bool,
    keep_split_paint: bool,
) -> Result<(f64, Vec<BuildItem3mf>), String> {
    let mut unit_scale = 1.0_f64;
    let mut root_seen = false;
    let mut build_count = 0usize;
    let mut seen_object_ids = HashSet::<u32>::new();
    let mut build_items = Vec::<BuildItem3mf>::new();
    let mut cur_obj: Option<ObjectDef3mf> = None;

    scan_xml_events(xml, |path, ev| {
        match ev {
            XmlEvent::Start {
                name,
                attrs,
                self_closing,
            } => {
                let lname = local_xml_name(name);
                if path.is_empty() {
                    if lname != "model" {
                        return Err(format!("expected <model> root element, found <{name}>"));
                    }
                    if root_seen {
                        return Err(format!("duplicate root <model> element in {model_path}"));
                    }
                    root_seen = true;
                    unit_scale = unit_scale_from_str(attr_val(attrs, "unit"));
                } else if path.len() == 1 && local_xml_name(path[0]) == "model" && lname == "build"
                {
                    build_count += 1;
                    if build_count > 1 {
                        return Err(format!("duplicate <build> element in {model_path}"));
                    }
                    if require_build && self_closing {
                        return Err("3MF <build/> contains zero <item> entries".to_string());
                    }
                } else if path.len() == 2
                    && local_xml_name(path[0]) == "model"
                    && local_xml_name(path[1]) == "build"
                    && lname == "item"
                {
                    let oid_raw = attr_val(attrs, "objectid")
                        .ok_or_else(|| "3MF <item> missing objectid".to_string())?;
                    let oid = oid_raw
                        .parse::<u32>()
                        .map_err(|_| format!("invalid 3MF <item> objectid '{oid_raw}'"))?;
                    build_items.push(BuildItem3mf {
                        object_id: oid,
                        transform: parse_transform_attr(attr_val(attrs, "transform"))?,
                        printable: !matches!(attr_val(attrs, "printable"), Some("0" | "false")),
                    });
                } else if path.len() == 2
                    && local_xml_name(path[0]) == "model"
                    && local_xml_name(path[1]) == "resources"
                    && lname == "object"
                {
                    let oid = attr_val(attrs, "id")
                        .and_then(|s| s.parse::<u32>().ok())
                        .ok_or_else(|| "3MF <object> missing valid id".to_string())?;
                    if !seen_object_ids.insert(oid) {
                        return Err(format!("duplicate <object id='{oid}'> in {model_path}"));
                    }
                    let raw_name = attr_val(attrs, "name").unwrap_or("Part");
                    cur_obj = Some(ObjectDef3mf {
                        id: oid,
                        name: unescape_xml(raw_name),
                        verts: Vec::new(),
                        tris: Vec::new(),
                        tri_ext: None,
                        triangle_paint: Vec::new(),
                        split_paint: Vec::new(),
                        components: Vec::new(),
                        is_model: attr_val(attrs, "type").is_none_or(|t| t == "model"),
                    });
                } else if path.len() == 5
                    && local_xml_name(path[2]) == "object"
                    && local_xml_name(path[3]) == "mesh"
                    && local_xml_name(path[4]) == "vertices"
                    && lname == "vertex"
                    && let Some(obj) = cur_obj.as_mut()
                {
                    let x = attr_val(attrs, "x")
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite());
                    let y = attr_val(attrs, "y")
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite());
                    let z = attr_val(attrs, "z")
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite());
                    match (x, y, z) {
                        (Some(x), Some(y), Some(z)) => obj.verts.push([x, y, z]),
                        _ => {
                            return Err(format!(
                                "malformed <vertex> coordinates in object {}",
                                obj.id
                            ));
                        }
                    }
                } else if path.len() == 5
                    && local_xml_name(path[2]) == "object"
                    && local_xml_name(path[3]) == "mesh"
                    && local_xml_name(path[4]) == "triangles"
                    && lname == "triangle"
                    && let Some(obj) = cur_obj.as_mut()
                {
                    let v1 = attr_val(attrs, "v1").and_then(|v| v.parse::<u32>().ok());
                    let v2 = attr_val(attrs, "v2").and_then(|v| v.parse::<u32>().ok());
                    let v3 = attr_val(attrs, "v3").and_then(|v| v.parse::<u32>().ok());
                    let (Some(v1), Some(v2), Some(v3)) = (v1, v2, v3) else {
                        return Err(format!("malformed <triangle> indices in object {}", obj.id));
                    };
                    if let Some(p1_raw) = attr_val(attrs, "p1") {
                        let p1 = p1_raw.parse::<u32>().map_err(|_| {
                            format!("malformed <triangle> p1 attribute in object {}", obj.id)
                        })?;
                        if obj.tri_ext.is_none() {
                            obj.tri_ext = Some(p1.saturating_add(1).min(4) as u8);
                        }
                    }
                    let paint = attr_val(attrs, "paint_color")
                        .or_else(|| attr_val(attrs, "mmu_segmentation"));
                    // Output from the U1 paint transcoder uses reversed hexadecimal nibbles.
                    let paint = paint.unwrap_or("").trim();
                    let head = match paint {
                        "" | "0" => 0,
                        "4" => 1,
                        "8" => 2,
                        "0C" | "0c" => 3,
                        "1C" | "1c" => 4,
                        _ => u8::MAX,
                    };
                    if keep_split_paint && head == u8::MAX {
                        obj.split_paint.push((obj.tris.len() as u32, paint.into()));
                    }
                    obj.triangle_paint.push(head);
                    obj.tris.push([v1, v2, v3]);
                } else if path.len() == 4
                    && local_xml_name(path[2]) == "object"
                    && local_xml_name(path[3]) == "components"
                    && lname == "component"
                    && let Some(obj) = cur_obj.as_mut()
                {
                    let oid_raw = attr_val(attrs, "objectid")
                        .ok_or_else(|| "3MF <component> missing objectid".to_string())?;
                    let oid = oid_raw
                        .parse::<u32>()
                        .map_err(|_| format!("invalid 3MF <component> objectid '{oid_raw}'"))?;
                    let ext_path = attrs
                        .iter()
                        .find(|&&(k, _)| local_xml_name(k) == "path")
                        .map(|&(_, v)| normalize_model_path(v));
                    obj.components.push(ComponentRef3mf {
                        object_id: oid,
                        path: ext_path,
                        transform: parse_transform_attr(attr_val(attrs, "transform"))?,
                    });
                }
            }
            XmlEvent::End { name } => {
                if local_xml_name(name) == "object"
                    && path.len() == 2
                    && local_xml_name(path[1]) == "resources"
                    && let Some(obj) = cur_obj.take()
                {
                    let nv = obj.verts.len();
                    if obj.tris.iter().any(|&[a, b, c]| {
                        (a as usize) >= nv || (b as usize) >= nv || (c as usize) >= nv
                    }) {
                        return Err(format!(
                            "triangle vertex index out of range in object {}",
                            obj.id
                        ));
                    }
                    if (!obj.verts.is_empty() && !obj.tris.is_empty()) || !obj.components.is_empty()
                    {
                        objs.insert((model_path.to_owned(), obj.id), obj);
                    }
                }
            }
        }
        Ok(())
    })?;

    if !root_seen {
        return Err(format!("missing <model> element in {model_path}"));
    }
    if require_build && build_count == 0 {
        return Err("missing required <build> element in 3D/3dmodel.model".to_string());
    }
    if require_build && build_items.is_empty() {
        return Err("3MF <build> contains zero valid <item> entries".to_string());
    }
    Ok((unit_scale, build_items))
}

fn parse_3dmodel_objects(
    xml: &str,
    extra_models: &HashMap<String, &str>,
    config: &PartConfig3mf,
    places: &ItemPlaces,
) -> Result<Scene3mf, String> {
    let mut models = Models::default();
    let build_items = models.read_root(xml, false)?;
    for (path, sub_xml) in extra_models {
        // A file this project may not even use must not stop the others from loading.
        let _ = models.read(path, sub_xml, false);
    }
    Ok(models.place(&build_items, config, places, None)?.scene)
}

/// Every object read so far, by model file and id, with the unit of each file.
#[derive(Default)]
struct Models {
    objs: HashMap<(String, u32), ObjectDef3mf>,
    scales: HashMap<String, f64>,
}

impl Models {
    fn read_root(&mut self, xml: &str, keep_split: bool) -> Result<Vec<BuildItem3mf>, String> {
        let (scale, items) =
            parse_model_resources_into(ROOT_MODEL_PATH, xml, &mut self.objs, true, keep_split)?;
        self.scales.insert(ROOT_MODEL_PATH.to_owned(), scale);
        Ok(items)
    }

    fn read(&mut self, path: &str, xml: &str, keep_split: bool) -> Result<(), String> {
        let (scale, _) = parse_model_resources_into(path, xml, &mut self.objs, false, keep_split)?;
        self.scales.insert(path.to_owned(), scale);
        Ok(())
    }

    /// A model file that these build items use and that was not read yet.
    fn unread_file(&self, items: &[&BuildItem3mf]) -> Option<String> {
        let mut seen = HashSet::new();
        let mut next: Vec<(String, u32)> = items
            .iter()
            .map(|item| (ROOT_MODEL_PATH.to_owned(), item.object_id))
            .collect();
        while let Some(key) = next.pop() {
            if !self.scales.contains_key(&key.0) {
                return Some(key.0);
            }
            if let Some(obj) = self.objs.get(&key) {
                for c in &obj.components {
                    let path = c.path.as_ref().unwrap_or(&key.0).clone();
                    if seen.insert((path.clone(), c.object_id)) {
                        next.push((path, c.object_id));
                    }
                }
            }
        }
        None
    }

    /// Puts the build items on their plates. With `only`, leaves out every other plate.
    fn place(
        &self,
        build_items: &[BuildItem3mf],
        config: &PartConfig3mf,
        places: &ItemPlaces,
        only: Option<usize>,
    ) -> Result<Placed, String> {
        let place_of = |item: usize| places.items.get(item).copied().unwrap_or_default();
        let mut resolver = LeafResolver3mf::new(ROOT_MODEL_PATH, &self.objs, config);
        for (index, item) in build_items.iter().enumerate() {
            if only.is_none_or(|plate| plate == place_of(index).0) {
                resolver.add_item(index, item)?;
            }
        }

        const MAX_TOTAL_PAINT_BYTES: usize = 32 * 1024 * 1024;
        let obj_paint_bytes: HashMap<(String, u32), usize> = self
            .objs
            .iter()
            .map(|(k, o)| {
                let bytes = o
                    .split_paint
                    .iter()
                    .fold(0usize, |acc, (_, s)| acc.saturating_add(s.len()));
                (k.clone(), bytes)
            })
            .collect();
        let mut total_tris = 0usize;
        let mut total_points = 0usize;
        let mut total_paint_bytes = 0usize;
        let mut out = Placed::default();
        for leaf in resolver.into_leaves() {
            let xform = leaf.transform;
            let key = (leaf.model_path, leaf.object_id);
            let Some(o) = self.objs.get(&key) else {
                continue;
            };
            total_tris = total_tris.saturating_add(o.tris.len());
            if total_tris > MAX_TOTAL_TRIANGLES {
                return Err(format!(
                    "3MF total expanded triangles exceeded safety cap of {MAX_TOTAL_TRIANGLES}"
                ));
            }
            // Every copy of a part gets its own points, used by a triangle or not.
            total_points = total_points.saturating_add(o.verts.len());
            if total_points > MAX_TOTAL_POINTS {
                return Err(format!(
                    "3MF total expanded points exceeded safety cap of {MAX_TOTAL_POINTS}"
                ));
            }
            total_paint_bytes =
                total_paint_bytes.saturating_add(obj_paint_bytes.get(&key).copied().unwrap_or(0));
            if total_paint_bytes > MAX_TOTAL_PAINT_BYTES {
                return Err(format!(
                    "3MF total expanded paint data exceeded safety cap of {MAX_TOTAL_PAINT_BYTES} bytes"
                ));
            }
            let unit_scale = self
                .scales
                .get(&key.0)
                .or_else(|| self.scales.get(ROOT_MODEL_PATH))
                .copied()
                .unwrap_or(1.0);
            let verts: Vec<[f64; 3]> = o
                .verts
                .iter()
                .map(|&v| apply_3x4_scaled(v, xform, unit_scale))
                .collect();
            let mut tris = o.tris.clone();
            let mirrored = det_linear_3x4(xform) < 0.0;
            if mirrored {
                for t in &mut tris {
                    t.swap(1, 2);
                }
            }
            let (aabb_min, aabb_max) = compute_aabb(&verts);
            let (volume_cm3, surface_area_mm2) = mesh_vol_area(&verts, &tris);
            let (plate, plate_offset_mm) = place_of(leaf.build_item);
            out.scene.meta.push(PartMeta3mf {
                build_item: leaf.build_item,
                subtype: leaf.subtype,
                printable: build_items[leaf.build_item].printable,
                plate,
                plate_offset_mm,
            });
            out.scene.triangle_paint.push(o.triangle_paint.clone());
            out.split_paint.push(o.split_paint.clone());
            out.mirrored.push(mirrored);
            out.scene.parts.push(MeshPart3mf {
                id: leaf.object_id,
                name: leaf.name,
                extruder: leaf.extruder.unwrap_or(1).clamp(1, 4),
                verts,
                tris,
                aabb_min,
                aabb_max,
                volume_cm3,
                surface_area_mm2,
            });
        }

        if out.scene.parts.is_empty() {
            return Err("no mesh objects found in 3D/3dmodel.model".to_string());
        }
        Ok(out)
    }
}

/// Parts with the paint detail that only [`load_plate_scene`] passes on. All lists run in step.
#[derive(Default)]
struct Placed {
    scene: Scene3mf,
    split_paint: Vec<Vec<(u32, Box<str>)>>,
    mirrored: Vec<bool>,
}

/// `&amp;` goes last. Otherwise `&amp;lt;` would be decoded twice, into `<`.
fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[test]
fn names_are_unescaped_exactly_once() {
    assert_eq!(unescape_xml("A &amp; B &lt;1&gt;"), "A & B <1>");
    assert_eq!(unescape_xml("&amp;lt;"), "&lt;");
}

fn compute_aabb(verts: &[[f64; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut mn = [f64::INFINITY; 3];
    let mut mx = [f64::NEG_INFINITY; 3];
    for v in verts {
        for k in 0..3 {
            mn[k] = mn[k].min(v[k]);
            mx[k] = mx[k].max(v[k]);
        }
    }
    (mn, mx)
}

fn mesh_vol_area(verts: &[[f64; 3]], tris: &[[u32; 3]]) -> (f64, f64) {
    let mut vol6 = 0.0_f64;
    let mut area2 = 0.0_f64;
    let nv = verts.len();
    for &[i0, i1, i2] in tris {
        if (i0 as usize) >= nv || (i1 as usize) >= nv || (i2 as usize) >= nv {
            continue;
        }
        let a = verts[i0 as usize];
        let b = verts[i1 as usize];
        let c = verts[i2 as usize];
        let cx = b[1] * c[2] - b[2] * c[1];
        let cy = b[2] * c[0] - b[0] * c[2];
        let cz = b[0] * c[1] - b[1] * c[0];
        vol6 += a[0] * cx + a[1] * cy + a[2] * cz;
        let ux = b[0] - a[0];
        let uy = b[1] - a[1];
        let uz = b[2] - a[2];
        let vx = c[0] - a[0];
        let vy = c[1] - a[1];
        let vz = c[2] - a[2];
        let nx = uy * vz - uz * vy;
        let ny = uz * vx - ux * vz;
        let nz = ux * vy - uy * vx;
        area2 += (nx * nx + ny * ny + nz * nz).sqrt();
    }
    ((vol6 / 6.0).abs() / 1000.0, 0.5 * area2)
}
