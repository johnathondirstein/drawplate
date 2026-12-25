#![forbid(unsafe_code)]

//! XML inspection and slot remapping for MakerWorld / Bambu Studio `.3mf` archives: rigid
//! plate-aware layout, `paint_color` nibble trees, part settings, and layer G-code rows.

use crate::escape_xml;
use drawplate_contracts::TranspiledSlotMapping;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Slicer plates repeat every 1.2 bed widths (a 20% gutter), row-major, rows running toward -Y.
const PLATE_PITCH: f64 = 1.2;

/// Per-object and per-part settings that hold a 1-based filament slot, where 0 means inherit.
const SLOT_KEYS: [&str; 6] = [
    "extruder",
    "wall_filament",
    "sparse_infill_filament",
    "solid_infill_filament",
    "support_filament",
    "support_interface_filament",
];

// ---------------------------------------------------------------------------------------------
// Tag scanning
// ---------------------------------------------------------------------------------------------

/// Quote-aware iterator over the byte range of every start and end tag. Comments, CDATA and
/// processing instructions are skipped.
struct Tags<'a> {
    xml: &'a str,
    pos: usize,
}

impl<'a> Tags<'a> {
    fn new(xml: &'a str) -> Self {
        Self { xml, pos: 0 }
    }
}

impl Iterator for Tags<'_> {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let start = self.pos + self.xml[self.pos..].find('<')?;
            let tail = &self.xml[start..];
            let skip_to = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
                .into_iter()
                .find(|&(open, _)| tail.starts_with(open))
                .map(|(_, close)| close);
            if let Some(close) = skip_to {
                self.pos = start + tail.find(close)? + close.len();
                continue;
            }
            let mut quote: Option<u8> = None;
            for (i, &b) in tail.as_bytes().iter().enumerate().skip(1) {
                if quote.is_some() {
                    quote = quote.filter(|&q| q != b);
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    self.pos = start + i + 1;
                    return Some((start, self.pos));
                }
            }
            return None;
        }
    }
}

/// Element name without its namespace prefix. End tags report the same name as start tags.
fn tag_name(tag: &str) -> &str {
    let body = tag.trim_start_matches('<').trim_start_matches('/');
    let end = body
        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .unwrap_or(body.len());
    body[..end].rsplit(':').next().unwrap_or("")
}

pub(crate) fn start_tags(xml: &str) -> impl Iterator<Item = (&str, &str)> {
    Tags::new(xml).filter_map(|(s, e)| {
        let tag = &xml[s..e];
        (!is_end_tag(tag)).then(|| (tag_name(tag), tag))
    })
}

fn is_end_tag(tag: &str) -> bool {
    tag.starts_with("</")
}

/// Byte range of an attribute value inside `tag`. Names match whole, so `z` never hits `top_z`.
fn attr_range(tag: &str, name: &str) -> Option<(usize, usize)> {
    let b = tag.as_bytes();
    let skip_ws = |mut p: usize| -> usize {
        while b.get(p).is_some_and(|c| c.is_ascii_whitespace()) {
            p += 1;
        }
        p
    };
    let mut p = b.iter().position(|c| c.is_ascii_whitespace())?;
    loop {
        p = skip_ws(p);
        let key_start = p;
        while b
            .get(p)
            .is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'/' | b'>'))
        {
            p += 1;
        }
        let key = &tag[key_start..p];
        p = skip_ws(p);
        if key.is_empty() || b.get(p) != Some(&b'=') {
            return None;
        }
        p = skip_ws(p + 1);
        let quote = b.get(p).copied().filter(|c| matches!(c, b'"' | b'\''))?;
        let start = p + 1;
        let end = start + b[start..].iter().position(|&c| c == quote)?;
        if key.rsplit(':').next() == Some(name) {
            return Some((start, end));
        }
        p = end + 1;
    }
}

pub(crate) fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    attr_range(tag, name).map(|(s, e)| &tag[s..e])
}

fn attr_num(tag: &str, name: &str) -> Option<f64> {
    attr(tag, name)?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn attr_slot(tag: &str, name: &str) -> Option<usize> {
    attr(tag, name)?.trim().parse::<usize>().ok()
}

fn with_attr(tag: &str, name: &str, value: &str) -> String {
    match attr_range(tag, name) {
        Some((s, e)) => format!("{}{value}{}", &tag[..s], &tag[e..]),
        None => tag.to_owned(),
    }
}

/// Copies `xml`, replacing each tag for which `edit(tag, name)` returns new text.
fn rewrite_tags(xml: &str, mut edit: impl FnMut(&str, &str) -> Option<String>) -> String {
    let mut out = String::with_capacity(xml.len() + 256);
    let mut copied = 0usize;
    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        if let Some(next) = edit(tag, tag_name(tag)) {
            out.push_str(&xml[copied..s]);
            out.push_str(&next);
            copied = e;
        }
    }
    out.push_str(&xml[copied..]);
    out
}

/// The source application belongs in the conversion receipt. On a newly converted Bambu
/// project, retain its original label separately from the application writing the U1 project.
pub(crate) fn record_conversion_source(xml: &mut String, project: bool) -> Option<String> {
    let (start, end) = Tags::new(xml)
        .take_while(|&(a, b)| tag_name(&xml[a..b]) != "resources")
        .find(|&(a, b)| {
            let tag = &xml[a..b];
            tag_name(tag) == "metadata" && attr(tag, "name") == Some("Application")
        })?;
    let source = xml[end..].split_once('<')?.0.trim().to_owned();
    let bambu = source.strip_prefix("BambuStudio-").is_some_and(|version| {
        version
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    });
    if project && bambu {
        let (a, b) = attr_range(&xml[start..end], "name")?;
        xml.replace_range(start + a..start + b, "DrawplateSourceApplication");
        xml.insert_str(
            start,
            r#"<metadata name="Application">Drawplate</metadata>"#,
        );
    }
    Some(source)
}

// ---------------------------------------------------------------------------------------------
// Slot lookup
// ---------------------------------------------------------------------------------------------

/// 1-based U1 head for a 1-based source slot.
pub(crate) fn head_for_slot(mappings: &[TranspiledSlotMapping], slot: usize) -> Option<usize> {
    mappings
        .iter()
        .find(|m| usize::from(m.source_slot) == slot)
        .map(|m| usize::from(m.assigned_toolhead) + 1)
        .filter(|head| (1..=4).contains(head))
}

/// Head for a slot reference that usage analysis proved inert, such as an object default that
/// every part overrides. It must still name a real head.
pub(crate) fn head_or_primary(mappings: &[TranspiledSlotMapping], slot: usize) -> usize {
    head_for_slot(mappings, slot)
        .or_else(|| {
            mappings
                .first()
                .map(|m| usize::from(m.assigned_toolhead) + 1)
        })
        .unwrap_or(1)
        .clamp(1, 4)
}

// ---------------------------------------------------------------------------------------------
// Triangle paint
// ---------------------------------------------------------------------------------------------

/// Decodes one `paint_color` / `mmu_segmentation` string, maps each painted leaf through
/// `leaf`, and re-encodes it with the subdivision tree unchanged.
///
/// The hex string is stored last nibble first. In reading order each nibble is a tree node in
/// depth-first order: the low two bits count split sides (0 = leaf). A split node keeps its
/// special side in the high two bits and is followed by `sides + 1` children. A leaf keeps its
/// state in the high two bits, where 3 means "3 plus the next nibble", and 15 continues.
/// State 0 is unpainted and state N is filament slot N.
pub(crate) fn transcode_paint(
    raw: &str,
    mut leaf: impl FnMut(usize) -> Result<usize, String>,
) -> Result<String, String> {
    let truncated = || format!("paint string '{raw}' ends inside its subdivision tree");
    let mut nibbles = Vec::with_capacity(raw.len());
    for c in raw.trim().chars().rev() {
        let n = c
            .to_digit(16)
            .ok_or_else(|| format!("paint string '{raw}' is not hexadecimal"))?;
        nibbles.push(n as u8);
    }
    if nibbles.is_empty() {
        return Ok(String::new());
    }
    let mut input = nibbles.into_iter();
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    let mut pending = 1usize;
    while pending > 0 {
        let code = input.next().ok_or_else(truncated)?;
        pending -= 1;
        let sides = usize::from(code & 0b11);
        if sides != 0 {
            out.push(code);
            pending += sides + 1;
            continue;
        }
        let mut state = usize::from(code >> 2);
        if state == 3 {
            loop {
                let n = input.next().ok_or_else(truncated)?;
                state += usize::from(n);
                if n != 15 {
                    break;
                }
            }
        }
        let state = if state == 0 { 0 } else { leaf(state)? };
        if state < 3 {
            out.push((state as u8) << 2);
        } else {
            out.push(0b1100);
            let mut rest = state - 3;
            while rest >= 15 {
                out.push(15);
                rest -= 15;
            }
            out.push(rest as u8);
        }
    }
    // Slicers ignore zero padding after the tree. Anything else means it was misread.
    if input.any(|n| n != 0) {
        return Err(format!(
            "paint string '{raw}' has data after its subdivision tree"
        ));
    }
    Ok(out
        .iter()
        .rev()
        .filter_map(|&n| char::from_digit(u32::from(n), 16))
        .map(|c| c.to_ascii_uppercase())
        .collect())
}

/// Filament slots a `<triangle>` tag is painted with, 1-based.
pub(crate) fn painted_slots(tag: &str) -> Result<Vec<usize>, String> {
    let mut slots = Vec::new();
    for key in PAINT_ATTRS {
        if let Some(raw) = attr(tag, key) {
            transcode_paint(raw, |slot| {
                slots.push(slot);
                Ok(slot)
            })?;
        }
    }
    Ok(slots)
}

const PAINT_ATTRS: [&str; 2] = ["paint_color", "mmu_segmentation"];

/// Remaps every painted leaf in a model file onto U1 heads. A leaf without a head is an error,
/// because dropping or keeping it would print the wrong colour.
pub(crate) fn remap_triangle_paint(
    xml: &str,
    mappings: &[TranspiledSlotMapping],
) -> Result<String, String> {
    let mut failure: Option<String> = None;
    let out = rewrite_tags(xml, |tag, name| {
        if name != "triangle" || failure.is_some() {
            return None;
        }
        let mut next: Option<String> = None;
        for key in PAINT_ATTRS {
            let Some(raw) = attr(tag, key) else { continue };
            let mapped = transcode_paint(raw, |slot| {
                head_for_slot(mappings, slot).ok_or_else(|| {
                    format!(
                        "painted triangles use filament slot {slot}, which has no U1 head (1..4)"
                    )
                })
            });
            match mapped {
                Ok(value) => next = Some(with_attr(next.as_deref().unwrap_or(tag), key, &value)),
                Err(e) => {
                    failure = Some(e);
                    return None;
                }
            }
        }
        next
    });
    match failure {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

// ---------------------------------------------------------------------------------------------
// Model scan
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default)]
pub(crate) struct ModelScan {
    pub objects: usize,
    pub triangles: usize,
    pub painted: usize,
    /// Raw vertex Z bounds, when the file has vertices.
    pub z: Option<[f64; 2]>,
    /// Source slots named by painted triangles.
    pub paint_slots: BTreeSet<usize>,
    /// Object IDs are local to this model file. Follow components to find each item's paint.
    pub object_paint: BTreeMap<String, BTreeSet<usize>>,
    pub components: BTreeMap<String, Vec<(Option<String>, String)>>,
    /// `objectid` of every build item, in order.
    pub item_objects: Vec<String>,
}

pub(crate) fn scan_model(xml: &str) -> Result<ModelScan, String> {
    let mut scan = ModelScan::default();
    let mut object = None;
    let mut paint = None;
    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        if is_end_tag(tag) {
            continue;
        }
        match tag_name(tag) {
            "object" => {
                scan.objects += 1;
                object = attr(tag, "id");
                paint = object.map(|id| scan.object_paint.entry(id.to_owned()).or_default());
            }
            "component" => {
                if let (Some(parent), Some(child)) = (object, attr(tag, "objectid")) {
                    let path = attr(tag, "path").map(crate::mesh3mf::normalize_model_path);
                    scan.components
                        .entry(parent.to_owned())
                        .or_default()
                        .push((path, child.to_owned()));
                }
            }
            "item" => scan
                .item_objects
                .extend(attr(tag, "objectid").map(ToOwned::to_owned)),
            "vertex" => {
                if let Some(z) = attr_num(tag, "z") {
                    let [lo, hi] = scan.z.unwrap_or([z, z]);
                    scan.z = Some([lo.min(z), hi.max(z)]);
                }
            }
            "triangle" => {
                scan.triangles += 1;
                let mut painted = false;
                for key in PAINT_ATTRS {
                    if let Some(raw) = attr(tag, key) {
                        painted = true;
                        transcode_paint(raw, |slot| {
                            scan.paint_slots.insert(slot);
                            if let Some(slots) = &mut paint {
                                slots.insert(slot);
                            }
                            Ok(slot)
                        })?;
                    }
                }
                scan.painted += usize::from(painted);
            }
            _ => {}
        }
    }
    Ok(scan)
}

// ---------------------------------------------------------------------------------------------
// Project layout (`Metadata/model_settings.config`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VolumeRole {
    Solid,
    Modifier,
    NonPrinting,
}

fn volume_role(part_tag: &str) -> VolumeRole {
    match attr(part_tag, "subtype").unwrap_or("normal_part") {
        "normal_part" => VolumeRole::Solid,
        "modifier_part" => VolumeRole::Modifier,
        _ => VolumeRole::NonPrinting,
    }
}

#[derive(Default)]
struct ObjectDraft {
    id: String,
    own: Option<usize>,
    parts: Vec<(VolumeRole, Option<usize>)>,
    extra: BTreeSet<usize>,
}

impl ObjectDraft {
    /// Slots that really extrude. A default that every solid part overrides is not used.
    fn used_slots(&self) -> (BTreeSet<usize>, bool) {
        let base = self.own.unwrap_or(1);
        let mut slots = self.extra.clone();
        let mut solids = 0usize;
        let mut uses_base = false;
        for &(role, slot) in &self.parts {
            match role {
                VolumeRole::Solid => {
                    solids += 1;
                    uses_base |= slot.is_none();
                    slots.insert(slot.unwrap_or(base));
                }
                VolumeRole::Modifier => slots.extend(slot),
                VolumeRole::NonPrinting => {}
            }
        }
        if solids == 0 {
            uses_base = true;
            slots.insert(base);
        }
        (slots, uses_base && self.own.is_none())
    }
}

#[derive(Debug, Default)]
pub(crate) struct PlateSlots {
    pub index: usize,
    pub slots: BTreeSet<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct ProjectLayout {
    pub objects: BTreeMap<String, BTreeSet<usize>>,
    pub implicit_filaments: BTreeSet<String>,
    /// Zero-based plate index for each `(object id, instance index)`.
    instances: BTreeMap<(String, usize), usize>,
    pub plate_count: usize,
    pub modifiers: usize,
}

impl ProjectLayout {
    /// Slots that extrude on each plate. `shared` holds paint, support and height-range slots,
    /// which are not tied to one plate here and so count on all of them.
    pub fn plate_slots(&self, shared: &BTreeSet<usize>) -> Vec<PlateSlots> {
        let mut plates: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (id, slots) in &self.objects {
            let mut on: BTreeSet<usize> = self
                .instances
                .iter()
                .filter(|((object, _), _)| object == id)
                .map(|(_, &plate)| plate)
                .collect();
            if on.is_empty() {
                // Without any instance list there is one plate. Otherwise this object is
                // parked off every plate, and no layer swap applies to it.
                on.insert(if self.instances.is_empty() {
                    0
                } else {
                    usize::MAX
                });
            }
            for plate in on {
                plates.entry(plate).or_default().extend(slots);
            }
        }
        if plates.is_empty() {
            plates.entry(0).or_default().insert(1);
        }
        plates
            .into_iter()
            .map(|(index, mut slots)| {
                slots.extend(shared);
                PlateSlots { index, slots }
            })
            .collect()
    }
}

pub(crate) fn parse_project_layout(xml: &str) -> ProjectLayout {
    fn close_object(out: &mut ProjectLayout, object: &mut Option<ObjectDraft>) {
        if let Some(done) = object.take() {
            let (slots, implicit) = done.used_slots();
            if implicit {
                out.implicit_filaments.insert(done.id.clone());
            }
            out.objects.insert(done.id, slots);
        }
    }

    let mut out = ProjectLayout::default();
    let mut object: Option<ObjectDraft> = None;
    let mut part: Option<(VolumeRole, Option<usize>)> = None;
    let mut plates_seen = 0usize;
    let mut plate: Option<usize> = None;
    let mut instance: Option<(Option<String>, usize)> = None;

    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        let (end, empty) = (is_end_tag(tag), tag.ends_with("/>"));
        match tag_name(tag) {
            "object" => {
                close_object(&mut out, &mut object);
                if !end && let Some(id) = attr(tag, "id") {
                    object = Some(ObjectDraft {
                        id: id.to_owned(),
                        ..ObjectDraft::default()
                    });
                    if empty {
                        close_object(&mut out, &mut object);
                    }
                }
            }
            "part" => {
                if !end {
                    let role = volume_role(tag);
                    out.modifiers += usize::from(role != VolumeRole::Solid);
                    part = Some((role, None));
                }
                if (end || empty)
                    && let (Some(done), Some(o)) = (part.take(), object.as_mut())
                {
                    o.parts.push(done);
                }
            }
            "plate" if !end => {
                plate = Some(plates_seen);
                plates_seen += 1;
            }
            "plate" => plate = None,
            "model_instance" if !end => instance = Some((None, 0)),
            "model_instance" => {
                if let (Some((Some(id), n)), Some(p)) = (instance.take(), plate) {
                    out.instances.insert((id, n), p);
                }
            }
            "metadata" if !end => {
                let (Some(key), Some(value)) = (attr(tag, "key"), attr(tag, "value")) else {
                    continue;
                };
                let number = value.trim().parse::<usize>().ok();
                if let Some((id, n)) = instance.as_mut() {
                    match key {
                        "object_id" => *id = Some(value.to_owned()),
                        "instance_id" => *n = number.unwrap_or(0),
                        _ => {}
                    }
                } else if plate.is_some() {
                    if key == "plater_id"
                        && let Some(n) = number.filter(|n| (1..=1024).contains(n))
                    {
                        plate = Some(n - 1);
                    }
                } else if let (Some(o), Some(slot)) = (object.as_mut(), number.filter(|&n| n >= 1))
                {
                    if key == "extruder" {
                        match part.as_mut() {
                            Some(p) => p.1 = Some(slot),
                            None => o.own = Some(slot),
                        }
                    } else if SLOT_KEYS.contains(&key)
                        && part.is_none_or(|p| p.0 != VolumeRole::NonPrinting)
                    {
                        o.extra.insert(slot);
                    }
                }
            }
            _ => {}
        }
    }
    close_object(&mut out, &mut object);
    let last = out.instances.values().max().map_or(0, |&p| p + 1);
    out.plate_count = plates_seen.max(last).max(1);
    out
}

/// Structural filament overrides where Snapmaker Orca requires 1..=4 (not `0`).
const ONE_BASED_PICK_KEYS: [&str; 3] = [
    "wall_filament",
    "sparse_infill_filament",
    "solid_infill_filament",
];

/// Remaps every filament slot in `model_settings.config`.
/// `0` stays valid on `extruder`, `support_filament`, and `support_interface_filament`, while
/// `wall_filament`, `sparse_infill_filament`, and `solid_infill_filament` remap `0` to the
/// enclosing part/object's own mapped head (falling back to filament 1's head).
pub(crate) fn remap_model_settings_extruders(
    xml: &str,
    mappings: &[TranspiledSlotMapping],
) -> String {
    // Pre-pass: record each object's and part's declared extruder regardless of tag order.
    let mut object_extruders: Vec<Option<usize>> = Vec::new();
    let mut part_extruders: Vec<Option<usize>> = Vec::new();
    let mut cur_obj: Option<usize> = None;
    let mut cur_part: Option<usize> = None;
    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        let end = is_end_tag(tag);
        let empty = !end && tag.ends_with("/>");
        match tag_name(tag) {
            "object" => {
                if !end && !empty {
                    cur_obj = Some(object_extruders.len());
                    object_extruders.push(None);
                } else if end {
                    cur_obj = None;
                    cur_part = None;
                }
            }
            "part" => {
                if !end && !empty {
                    cur_part = Some(part_extruders.len());
                    part_extruders.push(None);
                } else if end {
                    cur_part = None;
                }
            }
            "metadata" if !end && attr(tag, "key") == Some("extruder") => {
                if let Some(slot) = attr_slot(tag, "value").filter(|&n| n >= 1) {
                    if let Some(pi) = cur_part {
                        part_extruders[pi] = Some(slot);
                    } else if let Some(oi) = cur_obj {
                        object_extruders[oi] = Some(slot);
                    }
                }
            }
            _ => {}
        }
    }

    let mut non_printing = false;
    let mut obj_idx = 0usize;
    let mut part_idx = 0usize;
    let mut active_obj: Option<usize> = None;
    let mut active_part: Option<usize> = None;
    rewrite_tags(xml, |tag, name| {
        let end = is_end_tag(tag);
        let empty = !end && tag.ends_with("/>");
        if name == "object" {
            if !end && !empty {
                active_obj = Some(obj_idx);
                obj_idx += 1;
            } else if end {
                active_obj = None;
                active_part = None;
            }
            return None;
        }
        if name == "part" {
            if !end && !empty {
                active_part = Some(part_idx);
                part_idx += 1;
                non_printing = volume_role(tag) == VolumeRole::NonPrinting;
            } else if end {
                active_part = None;
                non_printing = false;
            }
            return None;
        }
        if name != "metadata" || end {
            return None;
        }
        let key = attr(tag, "key")?;
        if key.starts_with("filament_map") && empty {
            // Bambu dual-nozzle assignment. It has no meaning on four independent heads.
            return Some(String::new());
        }
        if !SLOT_KEYS.contains(&key) {
            return None;
        }
        let raw_slot = attr_slot(tag, "value")?;
        let head = if raw_slot == 0 {
            if !ONE_BASED_PICK_KEYS.contains(&key) {
                return None;
            }
            let inherited = active_part
                .and_then(|pi| part_extruders[pi])
                .or_else(|| active_obj.and_then(|oi| object_extruders[oi]))
                .unwrap_or(1);
            head_or_primary(mappings, inherited)
        } else if non_printing && head_for_slot(mappings, raw_slot).is_none() {
            0
        } else {
            head_or_primary(mappings, raw_slot)
        };
        Some(with_attr(tag, "value", &head.to_string()))
    })
}

/// Removes per-object and per-part overrides of `keys`, so the project value applies.
pub(crate) fn drop_setting_overrides(xml: &str, keys: &[&str]) -> String {
    rewrite_tags(xml, |tag, name| {
        (name == "metadata"
            && tag.ends_with("/>")
            && attr(tag, "key").is_some_and(|key| keys.contains(&key)))
        .then(String::new)
    })
}

/// The settings each object in `model_settings.config` overrides, without those of its parts.
pub(crate) fn object_overrides(xml: &str) -> Vec<BTreeMap<&str, &str>> {
    let mut objects: Vec<BTreeMap<&str, &str>> = Vec::new();
    let (mut in_object, mut in_part) = (false, false);
    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        let opens = !is_end_tag(tag) && !tag.ends_with("/>");
        match tag_name(tag) {
            "object" => {
                (in_object, in_part) = (opens, false);
                if opens {
                    objects.push(BTreeMap::new());
                }
            }
            "part" => in_part = opens,
            "metadata" if in_object && !in_part => {
                if let (Some(object), Some(key), Some(value)) =
                    (objects.last_mut(), attr(tag, "key"), attr(tag, "value"))
                {
                    object.insert(key, value);
                }
            }
            _ => {}
        }
    }
    objects
}

/// Replaces every per-object or per-part value of `keys` that is zero or less.
pub(crate) fn raise_zero_overrides(xml: &str, keys: &[&str], value: &str) -> String {
    rewrite_tags(xml, |tag, name| {
        (name == "metadata"
            && !is_end_tag(tag)
            && attr(tag, "key").is_some_and(|key| keys.contains(&key))
            && attr_num(tag, "value").is_some_and(|n| n <= 0.0))
        .then(|| with_attr(tag, "value", value))
    })
}

/// Visits slot values in `layer_config_ranges.xml` (`<option opt_key="extruder">2</option>`).
pub(crate) fn map_height_range_slots(xml: &str, mut map: impl FnMut(usize) -> usize) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut copied = 0usize;
    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        if tag_name(tag) != "option"
            || is_end_tag(tag)
            || !attr(tag, "opt_key").is_some_and(|k| SLOT_KEYS.contains(&k))
        {
            continue;
        }
        let text_end = xml[e..].find('<').map_or(xml.len(), |i| e + i);
        if let Some(slot) = xml[e..text_end]
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|&n| n >= 1)
        {
            out.push_str(&xml[copied..e]);
            out.push_str(&map(slot).to_string());
            copied = text_end;
        }
    }
    out.push_str(&xml[copied..]);
    out
}

// ---------------------------------------------------------------------------------------------
// Rigid plate layout
// ---------------------------------------------------------------------------------------------

/// Source printable area in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SourceBed {
    pub size: [f64; 2],
    pub center: [f64; 2],
}

impl SourceBed {
    fn sized(w: f64, h: f64) -> Self {
        Self {
            size: [w, h],
            center: [w * 0.5, h * 0.5],
        }
    }

    /// Reads `printable_area`, then falls back to the printer model, then to the 256 mm bed
    /// shared by the X1, P1 and A1 families.
    pub fn from_settings(ps: &Map<String, Value>) -> Self {
        if let Some(Value::Array(corners)) = ps.get("printable_area") {
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            for (x, y) in corners
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|c| c.split_once('x'))
            {
                if let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) {
                    lo = [lo[0].min(x), lo[1].min(y)];
                    hi = [hi[0].max(x), hi[1].max(y)];
                }
            }
            let size = [hi[0] - lo[0], hi[1] - lo[1]];
            if size.iter().all(|v| v.is_finite() && *v >= 50.0) {
                return Self {
                    size,
                    center: [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5],
                };
            }
        }
        let model = ps
            .get("printer_model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase()
            .replace('_', " ");
        if model.contains("snapmaker u1") {
            Self::sized(270.0, 270.0)
        } else if model.contains("a1 mini") {
            Self::sized(180.0, 180.0)
        } else if model.contains(" h2") {
            Self::sized(350.0, 320.0)
        } else {
            Self::sized(256.0, 256.0)
        }
    }

    /// Rigid move from a source plate to the same plate on a `target` sized bed.
    pub fn shift_to(&self, target: [f64; 2], plate: usize, plate_count: usize) -> [f64; 2] {
        let from = plate_offset(self.size, plate, plate_count);
        let to = plate_offset(target, plate, plate_count);
        std::array::from_fn(|k| (target[k] * 0.5 + to[k]) - (self.center[k] + from[k]))
    }
}

fn plate_columns(plate_count: usize) -> usize {
    ((plate_count.max(1) as f64).sqrt().ceil() as usize).max(1)
}

fn plate_offset(bed: [f64; 2], plate: usize, plate_count: usize) -> [f64; 2] {
    let cols = plate_columns(plate_count);
    [
        bed[0] * PLATE_PITCH * (plate % cols) as f64,
        -bed[1] * PLATE_PITCH * (plate / cols) as f64,
    ]
}

pub(crate) fn model_unit_mm(xml: &str) -> f64 {
    let unit = Tags::new(xml)
        .map(|(s, e)| &xml[s..e])
        .find(|tag| tag_name(tag) == "model")
        .and_then(|tag| attr(tag, "unit"));
    match unit {
        Some("micron") => 0.001,
        Some("centimeter") => 10.0,
        Some("meter") => 1000.0,
        Some("inch") => 25.4,
        Some("foot") => 304.8,
        _ => 1.0,
    }
}

/// Zero-based plate of every build item. The instance list decides; an item it does not name
/// is placed by position.
fn item_plates(xml: &str, layout: &ProjectLayout, bed: SourceBed) -> Vec<usize> {
    let count = layout.plate_count.max(1);
    let (unit, cols) = (model_unit_mm(xml), plate_columns(count));
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut out = Vec::new();
    for (s, e) in Tags::new(xml) {
        let tag = &xml[s..e];
        if tag_name(tag) != "item" || is_end_tag(tag) {
            continue;
        }
        let id = attr(tag, "objectid").unwrap_or("");
        let n = seen.entry(id).or_insert(0);
        let listed = layout.instances.get(&(id.to_owned(), *n)).copied();
        *n += 1;
        out.push(listed.unwrap_or_else(|| {
            if count == 1 {
                return 0;
            }
            let at = |k: usize| {
                attr(tag, "transform")
                    .and_then(|t| t.split_whitespace().nth(9 + k))
                    .and_then(|t| t.parse::<f64>().ok())
                    .unwrap_or(0.0)
                    * unit
            };
            // Half a gutter of slack on each side of the bed.
            let slack = [bed.size[0] * 0.1, bed.size[1] * 0.1];
            let left = bed.center[0] - bed.size[0] * 0.5 - slack[0];
            let back = bed.center[1] + bed.size[1] * 0.5 + slack[1];
            let col = ((at(0) - left) / (bed.size[0] * PLATE_PITCH))
                .floor()
                .max(0.0) as usize;
            let row = ((back - at(1)) / (bed.size[1] * PLATE_PITCH))
                .floor()
                .max(0.0) as usize;
            (row.min(count) * cols + col.min(cols - 1)).min(count - 1)
        }));
    }
    out
}

/// Moves each plate as one rigid body from the source bed to the U1 bed. All items on a plate
/// get the same shift, so spacing between parts never changes.
pub(crate) fn rebase_build_items(
    xml: &str,
    layout: &ProjectLayout,
    bed: SourceBed,
    target: [f64; 2],
    plain_shift: Option<[f64; 3]>,
) -> String {
    let unit = model_unit_mm(xml);
    let mut plates = item_plates(xml, layout, bed).into_iter();
    rewrite_tags(xml, |tag, name| {
        if name != "item" || is_end_tag(tag) {
            return None;
        }
        let shift = plain_shift.unwrap_or_else(|| {
            let [x, y] = bed.shift_to(target, plates.next().unwrap_or(0), layout.plate_count);
            [x, y, 0.0]
        });
        if shift.iter().all(|d| d.abs() < 1e-6) {
            return None;
        }
        let [dx, dy, dz] = shift.map(|d| d / unit);
        let Some(raw) = attr(tag, "transform") else {
            let body = tag.trim_end_matches('>').trim_end_matches('/').trim_end();
            let close = if tag.ends_with("/>") { "/>" } else { ">" };
            let offset = if plain_shift.is_some() {
                format!("{dx} {dy} {dz}")
            } else {
                format!("{dx:.4} {dy:.4} 0")
            };
            return Some(format!(
                r#"{body} transform="1 0 0 0 1 0 0 0 1 {offset}"{close}"#
            ));
        };
        // Keep the original rotation and scale.
        let mut terms: Vec<String> = raw.split_whitespace().map(ToOwned::to_owned).collect();
        if terms.len() != 12 {
            return None;
        }
        let x = terms[9].parse::<f64>().ok()?;
        let y = terms[10].parse::<f64>().ok()?;
        if plain_shift.is_some() {
            for (term, delta) in terms[9..].iter_mut().zip([dx, dy, dz]) {
                *term = (term.parse::<f64>().ok()? + delta).to_string();
            }
        } else {
            terms[9] = format!("{:.4}", x + dx);
            terms[10] = format!("{:.4}", y + dy);
        }
        Some(with_attr(tag, "transform", &terms.join(" ")))
    })
}

/// The plate under every build item, in `<item>` order.
#[derive(Debug, Default)]
pub(crate) struct ItemPlaces {
    /// Zero-based plate and the plate's offset in millimetres.
    pub items: Vec<(usize, [f64; 2])>,
    /// Plates in the project, at least one.
    pub plates: usize,
}

/// Finds each build item's plate. The project's own instance list decides, and position stands
/// in for an item it does not name.
pub(crate) fn build_item_places(
    model_xml: &str,
    model_settings: &str,
    project_settings: &str,
) -> ItemPlaces {
    let ps: Map<String, Value> = serde_json::from_str(project_settings).unwrap_or_default();
    let bed = SourceBed::from_settings(&ps);
    let layout = parse_project_layout(model_settings);
    ItemPlaces {
        items: item_plates(model_xml, &layout, bed)
            .into_iter()
            .map(|plate| (plate, plate_offset(bed.size, plate, layout.plate_count)))
            .collect(),
        plates: layout.plate_count,
    }
}

/// Millimetre offset of the plate under each build item, in `<item>` order. Subtract it to get
/// coordinates local to that plate. Single-plate projects are all zero.
pub fn build_item_plate_offsets_mm(
    model_xml: &str,
    model_settings: &str,
    project_settings: &str,
) -> Vec<[f64; 2]> {
    build_item_places(model_xml, model_settings, project_settings)
        .items
        .into_iter()
        .map(|(_, offset)| offset)
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Layer rows (`Metadata/custom_gcode_per_layer.xml`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LayerSwap {
    pub plate: usize,
    pub z: f64,
    pub slot: usize,
}

/// Follows `<plate>` and `<plate_info id>` through the layer file.
#[derive(Default)]
struct PlateCursor {
    seen: usize,
    current: usize,
}

impl PlateCursor {
    fn visit(&mut self, tag: &str, name: &str) {
        if is_end_tag(tag) {
            return;
        }
        if name == "plate" {
            self.current = self.seen;
            self.seen += 1;
        } else if name == "plate_info"
            && let Some(n) = attr_slot(tag, "id").filter(|&n| n >= 1)
        {
            self.current = n - 1;
        }
    }
}

fn row_z(tag: &str) -> Option<f64> {
    ["top_z", "z", "print_z"]
        .iter()
        .find_map(|key| attr_num(tag, key))
        .or_else(|| attr_num(tag, "layer_num").map(|n| n * 0.2))
}

fn gcode_lines(code: &str) -> impl Iterator<Item = &str> {
    code.split("&#10;").flat_map(|chunk| chunk.split('\n'))
}

/// Leading digits after `prefix`, using every digit: `S10` is ten and `S0A` is zero.
fn digits_after(word: &str, prefix: char) -> Option<usize> {
    let rest = word.strip_prefix(prefix)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// 1-based source slot selected by a G-code line (`M620 S<n>` or `T<n>`). `S255` unloads.
fn selected_slot(line: &str) -> Option<usize> {
    let code = line.split(';').next().unwrap_or("").to_ascii_uppercase();
    let mut words = code.split_whitespace();
    let first = words.next()?;
    let index = if first == "M620" {
        words.find_map(|w| digits_after(w, 'S'))?
    } else {
        first.strip_prefix('T')?.parse().ok()?
    };
    (index < 64).then_some(index + 1)
}

/// The source slot a layer row switches to, or `None` for pauses, colour prompts and custom
/// code that selects no filament.
fn row_swap_slot(tag: &str) -> Option<usize> {
    let kind = attr(tag, "type").unwrap_or("").trim().to_ascii_lowercase();
    let code = attr(tag, "gcode")
        .filter(|c| !c.trim().is_empty())
        .or_else(|| attr(tag, "extra"))
        .unwrap_or("");
    let by_attr = attr_slot(tag, "extruder").filter(|&n| n >= 1);
    let by_code = gcode_lines(code).find_map(selected_slot);
    match kind.as_str() {
        "2" | "toolchange" | "tool_change" => by_attr.or(by_code),
        "0" | "1" | "3" | "pause" | "pauseprint" | "color_change" | "colorchange" | "template" => {
            None
        }
        "" if by_code.is_some() || matches!(code.trim(), "" | "tool_change") => by_attr.or(by_code),
        _ => by_code,
    }
}

pub(crate) fn parse_layer_swaps(layer_xml: &str) -> Vec<LayerSwap> {
    let mut cursor = PlateCursor::default();
    let mut out = Vec::new();
    for (s, e) in Tags::new(layer_xml) {
        let tag = &layer_xml[s..e];
        cursor.visit(tag, tag_name(tag));
        if let (false, Some(z)) = (is_end_tag(tag), row_z(tag))
            && let Some(slot) = row_swap_slot(tag)
        {
            out.push(LayerSwap {
                plate: cursor.current,
                z,
                slot,
            });
        }
    }
    out.sort_by(|a, b| a.plate.cmp(&b.plate).then(a.z.total_cmp(&b.z)));
    out
}

/// Height span of every used source slot, joined over all plates.
///
/// On a plate with one base slot, layer swaps recolour everything above them, so the base ends
/// at the first swap. With several base slots nothing proves any of them idle, and each keeps
/// the full height.
pub(crate) fn slot_z_usage(
    plates: &[PlateSlots],
    swaps: &[LayerSwap],
    max_z: f64,
) -> BTreeMap<usize, [f64; 2]> {
    fn extend(out: &mut BTreeMap<usize, [f64; 2]>, slot: usize, z0: f64, z1: f64) {
        let span = out.entry(slot).or_insert([z0, z1]);
        *span = [span[0].min(z0), span[1].max(z1)];
    }
    let mut out = BTreeMap::new();
    for plate in plates {
        let first_swap = swaps.iter().find(|s| s.plate == plate.index).map(|s| s.z);
        let end = first_swap
            .filter(|_| plate.slots.len() == 1)
            .unwrap_or(max_z);
        for &slot in &plate.slots {
            extend(&mut out, slot, 0.0, end);
        }
    }
    for (i, swap) in swaps.iter().enumerate() {
        let end = swaps
            .get(i + 1)
            .filter(|n| n.plate == swap.plate)
            .map_or(max_z, |n| n.z);
        extend(&mut out, swap.slot, swap.z, end);
    }
    out
}

const STRIPPED: &str = "; stripped_bambu_macro";

/// Rewrites one line by its whole command word, so `M620.1` cannot pass as something else.
fn scrub_line(line: &str, mappings: &[TranspiledSlotMapping]) -> String {
    let code = line.split(';').next().unwrap_or("").to_ascii_uppercase();
    let mut words = code.split_whitespace();
    let Some(first) = words.next() else {
        return line.to_owned();
    };
    let family = first.split('.').next().unwrap_or(first);
    let is_tool = first
        .strip_prefix('T')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if first == "M400" && words.next() == Some("U1") {
        "PAUSE".to_owned()
    } else if first == "M620" || is_tool {
        selected_slot(line)
            .and_then(|slot| head_for_slot(mappings, slot))
            .map_or_else(|| STRIPPED.to_owned(), |head| format!("T{}", head - 1))
    } else if matches!(family, "M620" | "M621" | "M1002" | "M975" | "M981")
        || matches!(first, "G29.1" | "G29.2")
    {
        STRIPPED.to_owned()
    } else {
        line.to_owned()
    }
}

fn scrub_gcode(code: &str, mappings: &[TranspiledSlotMapping]) -> String {
    code.replace("&#xA;", "&#10;")
        .replace("&#xa;", "&#10;")
        .split("&#10;")
        .map(|chunk| {
            chunk
                .split('\n')
                .map(|l| scrub_line(l, mappings))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("&#10;")
}

/// Pause row for a head that must be reloaded before `z`. Type 4 is slicer custom G-code, which
/// keeps the text as written instead of swapping in the printer profile's own pause.
fn reload_row(element: &str, z: f64, m: &TranspiledSlotMapping) -> String {
    let head = m.assigned_toolhead + 1;
    let code = format!(
        "; RELOAD HEAD {head} (T{}): load {} {} (source slot {}), purge it, then resume\nM400\nPAUSE",
        m.assigned_toolhead, m.u1_material, m.source_hex, m.source_slot
    );
    let code = escape_xml(&code).replace('\n', "&#10;");
    format!(
        r#"<{element} top_z="{z:.3}" type="4" extruder="{head}" color="{}" extra="{code}" gcode="{code}"/>"#,
        escape_xml(&m.source_hex)
    )
}

/// Rewrites the layer file for U1 heads: remaps `extruder`, scrubs Bambu-only commands, and puts
/// a real pause ahead of the first use of any filament that needs a head reload on that plate.
/// Plain G-code text without markup is scrubbed line by line.
pub fn sanitize_layer_gcode_xml(xml: &str, mappings: &[TranspiledSlotMapping]) -> String {
    if !xml.contains('<') {
        return scrub_gcode(xml, mappings);
    }
    let mut cursor = PlateCursor::default();
    let mut reloaded: BTreeSet<(usize, usize)> = BTreeSet::new();
    rewrite_tags(xml, |tag, name| {
        cursor.visit(tag, name);
        if is_end_tag(tag) {
            return None;
        }
        let mut next = tag.to_owned();
        for key in ["gcode", "extra"] {
            if let Some(code) = attr(&next, key).map(|c| scrub_gcode(c, mappings)) {
                next = with_attr(&next, key, &code);
            }
        }
        if let Some(slot) = attr_slot(tag, "extruder").filter(|&n| n >= 1) {
            next = with_attr(
                &next,
                "extruder",
                &head_or_primary(mappings, slot).to_string(),
            );
        }
        if let (Some(z), Some(slot)) = (row_z(tag), row_swap_slot(tag))
            && let Some(m) = mappings
                .iter()
                .find(|m| usize::from(m.source_slot) == slot && m.docked_reload_at_z_mm.is_some())
            && reloaded.insert((cursor.current, slot))
        {
            next = format!("{}\n  {next}", reload_row(name, z, m));
        }
        (next != tag).then_some(next)
    })
}
