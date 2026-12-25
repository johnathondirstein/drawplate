//! Asked vs. Got: compares what a project asked for with what the sliced G-code really does.
//!
//! A slicer can exit successfully and still drop a head, switch the plate type or heat the bed for
//! a filament that never touches it. The three public reports behind the first checks:
//! - <https://github.com/Snapmaker/OrcaSlicer/issues/1124> a head silently disappears
//! - <https://github.com/Snapmaker/OrcaSlicer/issues/1258> the chosen plate type is ignored
//! - <https://github.com/Snapmaker/OrcaSlicer/issues/1073> a later or unused filament heats the bed
//!
//! "Got" is always measured from the moves and heater commands. The settings the slicer saved in
//! the file are only used to say *where* a value changed.

use crate::bambu_xml::{attr, painted_slots, start_tags};
use crate::mesh3mf_xform::{XmlEvent, attr_val, local_xml_name, scan_xml_events};
use crate::my_u1_fit::{Step, Walker, config_lines, word};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Severity {
    /// Likely to spoil the print or the part.
    Error,
    Warning,
    /// A setting changed, but no effect on the print was measured.
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DriftItem {
    pub field: String,
    pub asked: String,
    pub got: String,
    pub severity: Severity,
    /// Where each side was read, as `asked -> got`.
    pub source: String,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotChecked {
    pub field: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftReport {
    pub schema: &'static str,
    pub plate: Option<u32>,
    /// Zero-based heads asked for by part settings, painting and color changes. `None` when the
    /// file does not say.
    pub heads_requested: Option<Vec<u32>>,
    /// Zero-based heads that put filament down after the start sequence.
    pub heads_extruding: Vec<u32>,
    pub items: Vec<DriftItem>,
    pub matched: Vec<String>,
    pub not_checked: Vec<NotChecked>,
}

impl DriftReport {
    pub fn item(&self, field: &str) -> Option<&DriftItem> {
        self.items.iter().find(|i| i.field == field)
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(|i| i.severity == Severity::Error)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("plain data always serializes")
    }
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/// Setting values split into list entries. `"0.20"` and `"0.2"` compare equal.
#[derive(Debug, Clone, Default)]
struct Settings {
    values: BTreeMap<String, Vec<String>>,
    /// Read from the G-code footer, which shortens some per-filament lists to their first entry.
    from_footer: bool,
}

fn number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn same(a: &str, b: &str) -> bool {
    match (number(a), number(b)) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-6,
        _ => a.eq_ignore_ascii_case(b),
    }
}

fn split(value: &str) -> impl Iterator<Item = String> + '_ {
    value
        .split([',', ';'])
        .map(|s| s.trim().trim_matches('"').to_owned())
}

impl Settings {
    fn from_json(raw: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(raw).map_err(|_| "Project settings are not UTF-8.")?;
        let json: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("Cannot read project settings: {e}"))?;
        let map = json
            .as_object()
            .ok_or("Project settings must be a JSON object.")?;
        let plain = |v: &Value| match v {
            Value::String(s) => s.trim().to_owned(),
            Value::Bool(b) => u8::from(*b).to_string(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        let values = map
            .iter()
            .map(|(k, v)| {
                let list = match v {
                    Value::Array(a) => a.iter().map(plain).collect(),
                    one => vec![plain(one)],
                };
                (k.clone(), list)
            })
            .collect();
        Ok(Self {
            values,
            from_footer: false,
        })
    }

    fn from_footer(gcode: &str) -> Self {
        // Only the block the slicer writes at the end holds settings.
        let start = gcode.rfind("; CONFIG_BLOCK_START").unwrap_or(0);
        let values = config_lines(&gcode[start..])
            .into_iter()
            .map(|(k, v)| {
                let list = if k.ends_with("gcode") {
                    vec![v]
                } else {
                    split(&v).collect()
                };
                (k, list)
            })
            .collect();
        Self {
            values,
            from_footer: true,
        }
    }

    fn list(&self, key: &str) -> Option<&[String]> {
        self.values
            .get(key)
            .map(Vec::as_slice)
            .filter(|v| v.iter().any(|s| !s.is_empty()))
    }

    fn first(&self, key: &str) -> Option<&str> {
        self.list(key)?.first().map(String::as_str)
    }

    fn slot(&self, key: &str, head: u32) -> Option<&str> {
        let list = self.list(key)?;
        if let [one] = list {
            let filaments = self.list("filament_type").map_or(1, <[_]>::len);
            // A shortened footer list only speaks for the first filament.
            return (!self.from_footer || filaments <= 1 || head == 0).then_some(one.as_str());
        }
        list.get(head as usize).map(String::as_str)
    }

    /// Speed settings can hold one value per nozzle flow type. Picks the one this head uses.
    fn flow_variant(&self, key: &str, head: u32) -> Option<&str> {
        let list = self.list(key)?;
        if list.len() == 1 {
            return list.first().map(String::as_str);
        }
        let kind = self
            .slot("filament_volume_type", head)
            .or_else(|| self.slot("nozzle_volume_type", head))
            .unwrap_or("standard")
            .to_ascii_lowercase()
            .replace(' ', "_");
        let at = self
            .list("process_flow_support")
            .and_then(|names| names.iter().position(|n| n.eq_ignore_ascii_case(&kind)))
            .unwrap_or(0);
        list.get(at).or_else(|| list.first()).map(String::as_str)
    }
}

/// The request side: a project `.3mf`, or a loose settings file.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    settings: Settings,
    part_heads: Option<BTreeSet<u32>>,
    /// Heads asked for by color painting or by a color change at a layer.
    extra_heads: BTreeSet<u32>,
    /// Painting or color changes exist, but which heads they need could not be worked out.
    extra_unread: Option<String>,
    plate_bed_type: Option<String>,
    /// Settings that some object or height range overrides, so no single value was asked for.
    per_object: BTreeSet<String>,
}

impl Asked {
    pub fn from_settings_json(json: &str) -> Result<Self, String> {
        Ok(Self {
            settings: Settings::from_json(json.as_bytes())?,
            ..Self::default()
        })
    }

    /// Zero-based heads the printing parts are assigned to.
    #[must_use]
    pub fn with_part_heads(mut self, heads: impl IntoIterator<Item = u32>) -> Self {
        self.part_heads = Some(heads.into_iter().collect());
        self
    }

    /// Reads a project or a sliced archive. `plate` limits the heads to the parts on that plate.
    pub fn from_archive(bytes: &[u8], plate: Option<u32>) -> Result<Self, String> {
        let files = crate::zip::extract(bytes, |name, _| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "metadata/project_settings.config"
                    | "metadata/model_settings.config"
                    | "3d/3dmodel.model"
                    | "metadata/layer_heights_profile.txt"
                    | "metadata/layer_config_ranges.xml"
                    | "metadata/custom_gcode_per_layer.xml"
            )
        })?;
        let find = |want: &str| {
            files
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(want))
                .map(|(_, b)| b.as_slice())
        };
        let mut out = Self::default();
        if let Some(raw) = find("Metadata/project_settings.config") {
            out.settings = Settings::from_json(raw)?;
        }
        if find("Metadata/layer_heights_profile.txt").is_some()
            || find("Metadata/layer_config_ranges.xml").is_some()
        {
            out.per_object.insert("layer_height".into());
        }
        let utf8 =
            |raw| std::str::from_utf8(raw).map_err(|_| "Archive metadata is not UTF-8.".to_owned());
        let root = find("3D/3dmodel.model")
            .map(utf8)
            .transpose()?
            .unwrap_or("");
        let hidden = unprintable_objects(root);
        let mut on_plate = None;
        if let Some(raw) = find("Metadata/model_settings.config") {
            on_plate = out.read_model_settings(utf8(raw)?, plate, &hidden)?;
        }
        if let Some(raw) = find("Metadata/custom_gcode_per_layer.xml") {
            out.extra_heads
                .extend(layer_color_changes(utf8(raw)?, plate));
        }
        match painted_heads(bytes, root, &hidden, on_plate.as_ref()) {
            Ok(heads) => out.extra_heads.extend(heads),
            Err(e) => out.extra_unread = Some(e),
        }
        Ok(out)
    }

    /// Returns the objects on the plate when the file lists them.
    fn read_model_settings(
        &mut self,
        xml: &str,
        plate: Option<u32>,
        hidden: &BTreeSet<u32>,
    ) -> Result<Option<BTreeSet<u32>>, String> {
        #[derive(Default)]
        struct Object {
            extruder: Option<u32>,
            /// `(prints, extruder)` for each part.
            parts: Vec<(bool, Option<u32>)>,
            overrides: BTreeSet<String>,
        }
        #[derive(Default)]
        struct PlateRow {
            number: Option<u32>,
            bed: Option<String>,
            objects: BTreeSet<u32>,
        }
        let mut objects: BTreeMap<u32, Object> = BTreeMap::new();
        let mut plates: Vec<PlateRow> = Vec::new();
        let mut current = 0u32;
        scan_xml_events(xml, |stack, event| {
            let XmlEvent::Start { name, attrs, .. } = event else {
                return Ok(());
            };
            match local_xml_name(name) {
                "object" => {
                    current = attr_val(attrs, "id")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    objects.entry(current).or_default();
                }
                "part" => {
                    let kind = attr_val(attrs, "subtype").unwrap_or("normal_part");
                    objects
                        .entry(current)
                        .or_default()
                        .parts
                        .push((kind == "normal_part", None));
                }
                "plate" => plates.push(PlateRow::default()),
                "metadata" => {
                    let (Some(key), Some(value)) =
                        (attr_val(attrs, "key"), attr_val(attrs, "value"))
                    else {
                        return Ok(());
                    };
                    match stack.last().map(|s| local_xml_name(s)) {
                        Some(owner @ ("object" | "part")) => {
                            let object = objects.entry(current).or_default();
                            if key == "extruder" {
                                let head = value.trim().parse::<u32>().ok().filter(|n| *n > 0);
                                if owner == "object" {
                                    object.extruder = head;
                                } else if let Some(part) = object.parts.last_mut() {
                                    part.1 = head;
                                }
                            } else {
                                object.overrides.insert(key.to_owned());
                            }
                        }
                        Some("plate") => {
                            if let Some(row) = plates.last_mut() {
                                match key {
                                    "plater_id" => row.number = value.trim().parse().ok(),
                                    "bed_type" | "curr_bed_type" if !value.trim().is_empty() => {
                                        row.bed = Some(value.trim().to_owned())
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some("model_instance") if key == "object_id" => {
                            if let (Some(row), Ok(id)) = (plates.last_mut(), value.trim().parse()) {
                                row.objects.insert(id);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
        let row = plates.iter().find(|p| plate.is_none() || p.number == plate);
        self.plate_bed_type = row.and_then(|r| r.bed.clone());
        // Without instance rows on several plates there is no telling which part goes where.
        let on_plate = row.map(|r| &r.objects).filter(|o| !o.is_empty());
        if on_plate.is_none() && plates.len() > 1 {
            // Any painting cannot be tied to this plate either.
            return Ok(Some(BTreeSet::new()));
        }
        let mut heads = BTreeSet::new();
        for (id, object) in &objects {
            if hidden.contains(id) || on_plate.is_some_and(|o| !o.contains(id)) {
                continue;
            }
            self.per_object.extend(object.overrides.iter().cloned());
            let default = object.extruder.unwrap_or(1);
            if object.parts.is_empty() {
                heads.insert(default - 1);
            }
            for (_, own) in object.parts.iter().filter(|(prints, _)| *prints) {
                heads.insert(own.unwrap_or(default) - 1);
            }
        }
        self.part_heads = Some(heads).filter(|h| !h.is_empty());
        Ok(on_plate.cloned())
    }
}

/// Heads named by color changes at a layer, for this plate.
fn layer_color_changes(xml: &str, plate: Option<u32>) -> BTreeSet<u32> {
    let mut current = None;
    let mut out = BTreeSet::new();
    for (name, tag) in start_tags(xml) {
        match name {
            "plate_info" => current = attr(tag, "id").and_then(|v| v.parse::<u32>().ok()),
            "layer" => {
                let swaps =
                    attr(tag, "type") == Some("2") || attr(tag, "gcode") == Some("tool_change");
                let here = plate.is_none() || current.is_none() || current == plate;
                if let Some(slot) = attr(tag, "extruder")
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|n| swaps && here && *n > 0)
                {
                    out.insert(slot - 1);
                }
            }
            _ => {}
        }
    }
    out
}

/// Heads painted onto the objects of one plate. Orca keeps each mesh either in the main model or
/// in its own file that a component points at.
fn painted_heads(
    bytes: &[u8],
    root: &str,
    hidden: &BTreeSet<u32>,
    on_plate: Option<&BTreeSet<u32>>,
) -> Result<BTreeSet<u32>, String> {
    let collect = |xml: &str, wanted: &dyn Fn(u32) -> bool| -> Result<BTreeSet<u32>, String> {
        let (mut object, mut out) = (0, BTreeSet::new());
        for (name, tag) in start_tags(xml) {
            if name == "object" {
                object = attr(tag, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            } else if name == "triangle" && wanted(object) {
                out.extend(painted_slots(tag)?.into_iter().map(|slot| slot as u32 - 1));
            }
        }
        Ok(out)
    };
    let printing = |id: u32| !hidden.contains(&id) && on_plate.is_none_or(|o| o.contains(&id));
    // A build object may be made of others in the same file, so follow components first.
    let (mut object, mut inner, mut paths) = (0, BTreeSet::new(), BTreeSet::new());
    for (name, tag) in start_tags(root) {
        if name == "object" {
            object = attr(tag, "id")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0);
        } else if name == "component" && printing(object) {
            match attr(tag, "path") {
                Some(path) => {
                    paths.insert(path.trim_start_matches('/').to_ascii_lowercase());
                }
                None => inner.extend(attr(tag, "objectid").and_then(|v| v.parse::<u32>().ok())),
            }
        }
    }
    let mut out = collect(root, &|id| printing(id) || inner.contains(&id))?;
    let meshes = crate::zip::extract(bytes, |name, _| paths.contains(&name.to_ascii_lowercase()))?;
    if meshes.len() < paths.len() {
        return Err("a part's mesh file is missing".into());
    }
    for raw in meshes.values() {
        out.extend(collect(
            std::str::from_utf8(raw).map_err(|_| "a mesh file is not UTF-8")?,
            &|_| true,
        )?);
    }
    Ok(out)
}

fn unprintable_objects(xml: &str) -> BTreeSet<u32> {
    start_tags(xml)
        .filter(|(name, tag)| *name == "item" && attr(tag, "printable") == Some("0"))
        .filter_map(|(_, tag)| attr(tag, "objectid")?.parse().ok())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// What the G-code does
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Peak {
    value: f64,
    line: usize,
    feature: String,
}

impl Peak {
    fn raise(&mut self, value: f64, line: usize, feature: &str) {
        if value > self.value {
            *self = Self {
                value,
                line,
                feature: feature.to_owned(),
            };
        }
    }
}

#[derive(Debug, Default)]
struct Observed {
    /// Filament per head and feature, in millimetres, after the start sequence.
    fed: BTreeMap<u32, BTreeMap<String, f64>>,
    /// Lowest zero-based layer that each head prints on.
    first_layer_of: BTreeMap<u32, u32>,
    /// Peak speed by feature, first layer or later, and head.
    speed: BTreeMap<(String, bool, u32), Peak>,
    flow_mm3_s: BTreeMap<u32, Peak>,
    /// Hottest bed setting at the moment a head first prints on the bed.
    bed_first: Option<(f64, usize)>,
    bed_later: Option<(f64, usize)>,
    nozzle_first: BTreeMap<u32, (f64, usize)>,
    layer_z: Vec<f64>,
    tower_blocks: usize,
}

/// Filament used to test or purge rather than to build the plate.
const START: &str = "Custom";
const TOWER: &str = "Prime tower";
const NOT_PART: [&str; 7] = [
    START,
    TOWER,
    "Support",
    "Support interface",
    "Support transition",
    "Skirt",
    "Brim",
];
/// Moves shorter than this carry too much rounding to give an honest speed or flow.
const MIN_MEASURED_MM: f64 = 1.0;

fn observe(gcode: &str, filament_area_mm2: f64) -> Observed {
    let mut out = Observed::default();
    let mut walker = Walker::default();
    let mut bed: Option<(f64, usize)> = None;
    let mut pending_later_bed: Option<(f64, usize)> = None;
    let mut nozzle: BTreeMap<u32, (f64, usize)> = BTreeMap::new();
    for (index, line) in gcode.lines().enumerate() {
        let line_no = index + 1;
        match walker.step(line) {
            Step::Comment(c) => {
                if let Some(z) = c.strip_prefix("Z:").and_then(number) {
                    out.layer_z.push(z);
                }
                out.tower_blocks += usize::from(c.trim() == "WIPE_TOWER_START");
            }
            Step::Command { word: w, args } => {
                let Some(target) = word(args, b'S').filter(|s| *s > 0.0) else {
                    continue;
                };
                match w.as_ref() {
                    "M140" | "M190" => {
                        bed = Some((target, line_no));
                        if walker.layer.is_some()
                            && pending_later_bed.is_none_or(|(b, _)| target > b)
                        {
                            pending_later_bed = bed;
                        }
                    }
                    "M104" | "M109" => {
                        if let Some(head) = word(args, b'T').map(|t| t as u32).or(walker.tool) {
                            nozzle.insert(head, (target, line_no));
                        }
                    }
                    _ => {}
                }
            }
            Step::Move(m) => {
                let (Some(layer), Some(head)) = (walker.layer, walker.tool) else {
                    continue;
                };
                if !m.deposits() || walker.feature == START {
                    continue;
                }
                let feature = walker.feature.as_str();
                *out.fed
                    .entry(head)
                    .or_default()
                    .entry(feature.to_owned())
                    .or_default() += m.e_mm;
                let lowest = out.first_layer_of.entry(head).or_insert(u32::MAX);
                let lands = layer == 0 && *lowest > 0;
                *lowest = layer.min(*lowest);
                if layer == 0 {
                    // Inter-object bed heat placed before Object 2's `;Z:` belongs to its Layer 1.
                    pending_later_bed = None;
                    // Object by object, a later head can start on a bed that was heated for it.
                    if let Some((now, _)) = bed
                        && out.bed_first.is_none_or(|(b, _)| lands && now > b)
                    {
                        out.bed_first = bed;
                    }
                    if let Some(t) = nozzle.get(&head) {
                        out.nozzle_first.entry(head).or_insert(*t);
                    }
                } else if let Some(b) = pending_later_bed.take()
                    && out.bed_later.is_none_or(|(prev, _)| b.0 > prev)
                {
                    out.bed_later = Some(b);
                }
                if let (Some(path), Some(feed)) = (
                    m.path_mm.filter(|p| *p >= MIN_MEASURED_MM),
                    walker.feed_mm_s,
                ) {
                    out.speed
                        .entry((feature.to_owned(), layer == 0, head))
                        .or_default()
                        .raise(feed, line_no, feature);
                    if feature != TOWER {
                        let flow = m.e_mm * filament_area_mm2 * feed / path;
                        out.flow_mm3_s
                            .entry(head)
                            .or_default()
                            .raise(flow, line_no, feature);
                    }
                }
            }
            Step::Tool | Step::Blank => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The comparison
// ---------------------------------------------------------------------------------------------

/// Compares a request with loose G-code. Anything the request leaves out is taken from the
/// settings the slicer saved at the end of the file. `Asked::default()` checks the file alone.
pub fn compare_project_to_gcode(asked: &Asked, gcode: &str) -> DriftReport {
    compare(asked, Settings::from_footer(gcode), gcode, None)
}

/// Compares every plate of a sliced archive. Pass the original project as well to catch settings
/// that changed before slicing; the archive alone only knows the values the slicer ended up with.
pub fn compare_sliced_archive(
    sliced: &[u8],
    project: Option<&[u8]>,
) -> Result<Vec<DriftReport>, String> {
    let plates = crate::sliced::inspect(sliced)?.plates;
    let mut out = Vec::with_capacity(plates.len());
    for plate in &plates {
        let own = Asked::from_archive(sliced, Some(plate.index))?;
        let mut asked = match project {
            Some(bytes) => Asked::from_archive(bytes, Some(plate.index))?,
            None => own.clone(),
        };
        if asked.part_heads.is_none() {
            asked.part_heads = own.part_heads;
        }
        asked.per_object.extend(own.per_object);
        let raw = crate::sliced::extract_plate(sliced, &plate.entry_name)?;
        let gcode = std::str::from_utf8(&raw).map_err(|_| "The plate is not UTF-8 G-code.")?;
        let snapshot = if own.settings.values.is_empty() {
            Settings::from_footer(gcode)
        } else {
            own.settings
        };
        out.push(compare(&asked, snapshot, gcode, Some(plate.index)));
    }
    Ok(out)
}

struct Run<'a> {
    asked: &'a Asked,
    /// The settings the slicer saved with its output.
    snapshot: Settings,
    /// The settings written at the end of the G-code itself.
    footer: BTreeMap<String, String>,
    seen: Observed,
    out: DriftReport,
}

fn head_name(head: u32) -> String {
    format!("T{head}")
}

fn heads(list: impl IntoIterator<Item = u32>) -> String {
    let names: Vec<String> = list.into_iter().map(head_name).collect();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

fn trim(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The temperature setting that belongs to a plate type.
fn bed_key(plate: &str) -> Option<&'static str> {
    Some(match plate.trim().to_ascii_lowercase().as_str() {
        "cool plate" | "smooth cool plate" => "cool_plate_temp",
        "textured cool plate" => "textured_cool_plate_temp",
        "engineering plate" => "eng_plate_temp",
        "high temp plate" | "smooth pei plate" | "smooth pei plate / high temp plate" => {
            "hot_plate_temp"
        }
        "textured pei plate" => "textured_plate_temp",
        "supertack plate" | "cool plate (supertack)" => "supertack_plate_temp",
        _ => return None,
    })
}

fn compare(asked: &Asked, snapshot: Settings, gcode: &str, plate: Option<u32>) -> DriftReport {
    let diameter = snapshot
        .first("filament_diameter")
        .and_then(number)
        .unwrap_or(1.75);
    let seen = observe(gcode, std::f64::consts::PI * diameter * diameter / 4.0);
    let out = DriftReport {
        schema: "drawplate.asked-vs-got/v1",
        plate,
        heads_requested: asked
            .part_heads
            .as_ref()
            .map(|h| h.union(&asked.extra_heads).copied().collect()),
        heads_extruding: seen.fed.keys().copied().collect(),
        items: vec![],
        matched: vec![],
        not_checked: vec![],
    };
    let footer = config_lines(&gcode[gcode.rfind("; CONFIG_BLOCK_START").unwrap_or(0)..]);
    let mut run = Run {
        asked,
        snapshot,
        footer,
        seen,
        out,
    };
    if run.seen.fed.is_empty() {
        run.unknown(
            "moves",
            "no printing moves with a layer and a head were found",
        );
    } else {
        run.heads();
        run.support_routing();
        run.prime_tower();
        run.bed();
        run.nozzle_temperature();
        run.layer_heights();
        run.speeds();
        run.flow();
    }
    run.nozzle_sizes();
    run.settings_sweep();
    run.out.items.sort_by_key(|i| i.severity);
    run.out
}

impl Run<'_> {
    /// The requested value, from the project if it has one and otherwise from the slicer's copy.
    fn want<'s>(
        &'s self,
        pick: impl Fn(&'s Settings) -> Option<&'s str>,
    ) -> Option<(&'s str, &'static str)> {
        pick(&self.asked.settings)
            .map(|v| (v, "project settings"))
            .or_else(|| pick(&self.snapshot).map(|v| (v, "sliced file settings")))
    }

    fn want_number(
        &self,
        pick: impl for<'s> Fn(&'s Settings) -> Option<&'s str>,
    ) -> Option<(f64, &'static str)> {
        let (value, from) = self.want(pick)?;
        Some((number(value)?, from))
    }

    fn on(&self, key: &str) -> Option<bool> {
        self.want(|s| s.first(key))
            .map(|(v, _)| !matches!(v, "0" | "false"))
    }

    fn matched(&mut self, field: &str) {
        self.out.matched.push(field.to_owned());
    }

    fn unknown(&mut self, field: &str, why: &str) {
        self.out.not_checked.push(NotChecked {
            field: field.to_owned(),
            why: why.to_owned(),
        });
    }

    fn drift(
        &mut self,
        field: &str,
        asked: String,
        got: String,
        severity: Severity,
        source: &str,
        explanation: String,
    ) {
        self.out.items.push(DriftItem {
            field: field.to_owned(),
            asked,
            got,
            severity,
            source: source.to_owned(),
            explanation,
        });
    }

    /// Says whether a value changed before slicing or while the moves were written.
    fn blame(&self, key: &str) -> String {
        let (Some(a), Some(b)) = (self.asked.settings.list(key), self.snapshot.list(key)) else {
            return "The moves do not follow the saved setting.".into();
        };
        if lists_agree(a, b, self.snapshot.from_footer) {
            "The slicer kept the setting, but the moves do not follow it.".into()
        } else {
            format!(
                "The sliced file's own settings already say {}, so the value changed before the moves were written. \
                 A preset loaded at slice time does this.",
                b.join(", ")
            )
        }
    }

    // #1124
    fn heads(&mut self) {
        let Some(parts) = self.asked.part_heads.clone() else {
            self.unknown("heads", "the file does not say which head each part uses");
            return;
        };
        let want: BTreeSet<u32> = parts.union(&self.asked.extra_heads).copied().collect();
        let got: BTreeSet<u32> = self
            .seen
            .fed
            .iter()
            .filter(|(_, features)| features.keys().any(|f| !NOT_PART.contains(&f.as_str())))
            .map(|(head, _)| *head)
            .collect();
        let missing: Vec<u32> = want.difference(&got).copied().collect();
        if missing.is_empty() {
            match self.asked.extra_unread.clone() {
                Some(why) => self.unknown(
                    "heads",
                    &format!(
                        "every part's own head prints, but painted colors could not be read ({why})"
                    ),
                ),
                None => self.matched("heads"),
            }
            return;
        }
        // A whole part on the wrong head is certain. A painted spot can also be too small to print.
        let (severity, lost) = if missing.iter().any(|h| parts.contains(h)) {
            (Severity::Error, "Those parts come out in another filament.")
        } else {
            (
                Severity::Warning,
                "It was asked for by painting or a color change. Either it was dropped or the spot is too small to print.",
            )
        };
        let tower = if self.seen.tower_blocks > 0 && self.seen.fed.len() == 1 {
            " The file still builds a prime tower for a head swap that never happens."
        } else {
            ""
        };
        self.drift(
            "heads",
            heads(want),
            heads(got),
            severity,
            "part assignments -> extruding moves",
            format!(
                "{} should print part of this plate but never puts filament down on it. {lost}{tower}",
                heads(missing)
            ),
        );
    }

    fn support_routing(&mut self) {
        for (key, feature) in [
            ("support_filament", "Support"),
            ("support_interface_filament", "Support interface"),
        ] {
            let got: BTreeSet<u32> = self
                .seen
                .fed
                .iter()
                .filter(|(_, f)| f.contains_key(feature))
                .map(|(h, _)| *h)
                .collect();
            if got.is_empty() || self.asked.per_object.contains(key) {
                continue;
            }
            // Slot 0 means "whatever is loaded", so nothing specific was asked for.
            let Some((slot, from)) = self
                .want_number(|s| s.first(key))
                .filter(|(n, _)| *n >= 1.0)
            else {
                continue;
            };
            let want = slot as u32 - 1;
            if got.iter().all(|h| *h == want) {
                self.matched(key);
                continue;
            }
            let severity = if got.contains(&want) {
                Severity::Warning
            } else {
                Severity::Error
            };
            let why = self.blame(key);
            self.drift(
                key,
                head_name(want),
                heads(got),
                severity,
                &format!("{from} -> extruding moves"),
                format!("{feature} is printed by a different head than requested. {why}"),
            );
        }
        let supports = self
            .seen
            .fed
            .values()
            .any(|f| f.keys().any(|k| k.starts_with("Support")));
        if supports
            && self.on("enable_support") == Some(false)
            && !self.asked.per_object.contains("enable_support")
        {
            self.drift(
                "enable_support",
                "off".into(),
                "support printed".into(),
                Severity::Warning,
                "settings -> extruding moves",
                "Support was switched off, but the file prints some.".into(),
            );
        }
    }

    fn prime_tower(&mut self) {
        const KEY: &str = "enable_prime_tower";
        let printed = self.seen.fed.values().any(|f| f.contains_key(TOWER));
        let many = self.seen.fed.len() > 1;
        // Smooth timelapse parks over a tower even with one head.
        let timelapse = self
            .want(|s| s.first("timelapse_type"))
            .is_some_and(|(v, _)| v == "1");
        match self.on(KEY) {
            Some(true) if many && !printed => {
                // Orca saves the tower as on, then leaves it out of a print that runs object by object.
                let by_object = self
                    .want(|s| s.first("print_sequence"))
                    .is_some_and(|(v, _)| v.eq_ignore_ascii_case("by object"));
                let why = if by_object {
                    " Printing one object at a time turns the tower off."
                } else {
                    ""
                };
                self.drift(
                    KEY,
                    "on".into(),
                    "no tower printed".into(),
                    Severity::Warning,
                    "settings -> extruding moves",
                    format!("Several heads print, but nothing primes them after a swap.{why}"),
                );
            }
            Some(false) if printed => self.drift(
                KEY,
                "off".into(),
                "tower printed".into(),
                Severity::Warning,
                "settings -> extruding moves",
                format!("The file prints a prime tower anyway. {}", self.blame(KEY)),
            ),
            Some(true)
                if printed
                    && !many
                    && !timelapse
                    && self.out.items.iter().all(|i| i.field != "heads") =>
            {
                self.drift(KEY, "a tower for head swaps".into(), "a tower but only one head".into(), Severity::Warning,
                    "sliced file settings -> extruding moves",
                    "The slicer planned head swaps, then wrote a file with none. Check that every color is there.".into());
            }
            Some(_) => self.matched(KEY),
            None => self.unknown(KEY, "no such setting in either file"),
        }
    }

    // #1258 and #1073
    fn bed(&mut self) {
        let global = self
            .want(|s| s.first("curr_bed_type"))
            .map(|(v, from)| (v.to_owned(), from));
        let emitted = self
            .footer
            .get("curr_bed_type")
            .filter(|v| !v.is_empty())
            .cloned();
        let override_type = self.asked.plate_bed_type.clone();
        if let (Some((want, from)), Some(got)) = (&global, &emitted) {
            if want.eq_ignore_ascii_case(got) {
                self.matched("plate_type");
            } else {
                let why = match &override_type {
                    Some(own) if own.eq_ignore_ascii_case(got) => format!(
                        "This plate carries its own hidden plate type, {own}, and that beats the one you picked."
                    ),
                    _ => self.blame("curr_bed_type"),
                };
                self.drift(
                    "plate_type",
                    want.clone(),
                    got.clone(),
                    Severity::Error,
                    &format!("{from} -> G-code settings"),
                    format!("The file was sliced for a different build plate. {why}"),
                );
            }
        } else {
            self.unknown("plate_type", "the plate type is missing on one side");
        }
        let Some(key) = global
            .as_ref()
            .map(|(p, _)| p)
            .or(emitted.as_ref())
            .and_then(|p| bed_key(p))
        else {
            self.unknown(
                "bed_temperature",
                "the plate type has no known temperature setting",
            );
            return;
        };
        let on_first: Vec<u32> = self
            .seen
            .first_layer_of
            .iter()
            .filter(|(_, l)| **l == 0)
            .map(|(h, _)| *h)
            .collect();
        let all: Vec<u32> = self.seen.first_layer_of.keys().copied().collect();
        self.bed_layer(
            "bed_temperature_first_layer",
            &format!("{key}_initial_layer"),
            &on_first,
            self.seen.bed_first,
        );
        if self.seen.bed_later.is_some() {
            self.bed_layer(
                "bed_temperature_later_layers",
                key,
                &all,
                self.seen.bed_later,
            );
        }
    }

    fn bed_layer(&mut self, field: &str, key: &str, on_bed: &[u32], got: Option<(f64, usize)>) {
        let Some((got, line)) = got else {
            self.unknown(
                field,
                "the file never sets a bed temperature before printing",
            );
            return;
        };
        let temps: Option<Vec<(u32, f64)>> = on_bed
            .iter()
            .map(|h| Some((*h, self.want_number(|s| s.slot(key, *h))?.0)))
            .collect();
        // Zero means the filament is not meant for this plate, which is a different problem.
        let Some(temps) = temps.filter(|t| !t.is_empty() && t.iter().all(|(_, c)| *c > 0.0)) else {
            self.unknown(
                field,
                "a filament on this layer has no temperature for this plate type",
            );
            return;
        };
        let want = temps.iter().map(|(_, t)| *t).fold(0.0, f64::max);
        if (got - want).abs() <= 0.5 {
            self.matched(field);
            return;
        }
        let culprit = (0..crate::my_u1_fit::HEADS as u32)
            .filter(|h| !on_bed.contains(h))
            .find_map(|h| {
                let temp = self.want_number(|s| s.slot(key, h))?.0;
                ((temp - got).abs() <= 0.5).then_some(h)
            });
        let why = match culprit {
            Some(h) => {
                let material = self
                    .want(|s| s.slot("filament_type", h))
                    .map_or("", |(m, _)| m)
                    .to_owned();
                match self.seen.first_layer_of.get(&h) {
                    Some(layer) => format!(
                        "{} ({material}) asks for {} C, but it first prints on layer {}.",
                        head_name(h),
                        trim(got),
                        layer + 1
                    ),
                    None => format!(
                        "{} ({material}) asks for {} C, but it never prints in this file.",
                        head_name(h),
                        trim(got)
                    ),
                }
            }
            None => self.blame(key),
        };
        let severity = if got > want {
            Severity::Error
        } else {
            Severity::Warning
        };
        let direction = if got > want { "hotter" } else { "cooler" };
        self.drift(
            field,
            format!("{} C", trim(want)),
            format!("{} C", trim(got)),
            severity,
            &format!("{key} -> line {line}"),
            format!(
                "The bed runs {direction} than {} needs. {why}",
                heads(on_bed.iter().copied())
            ),
        );
    }

    fn nozzle_temperature(&mut self) {
        const KEY: &str = "nozzle_temperature_initial_layer";
        for (head, (got, line)) in self.seen.nozzle_first.clone() {
            let field = format!("{KEY}[{}]", head_name(head));
            let Some((want, from)) = self.want_number(|s| s.slot(KEY, head)) else {
                self.unknown(&field, "no temperature for this head in the settings");
                continue;
            };
            if (want - got).abs() <= 0.5 {
                self.matched(&field);
            } else {
                let why = self.blame(KEY);
                self.drift(
                    &field,
                    format!("{} C", trim(want)),
                    format!("{} C", trim(got)),
                    Severity::Warning,
                    &format!("{from} -> line {line}"),
                    format!("The first layer starts at a different nozzle temperature. {why}"),
                );
            }
        }
    }

    fn layer_heights(&mut self) {
        let z = &self.seen.layer_z;
        let raft = self
            .want_number(|s| s.first("raft_layers"))
            .is_some_and(|(n, _)| n > 0.0);
        let first = z.first().copied();
        let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
        // A step down is the start of the next object, not a layer.
        for pair in z.windows(2).filter(|pair| pair[1] > pair[0]) {
            *counts
                .entry(((pair[1] - pair[0]) * 1000.0).round() as i64)
                .or_default() += 1;
        }
        let usual = counts
            .iter()
            .max_by_key(|(_, n)| **n)
            .map(|(h, _)| *h as f64 / 1000.0);
        for (key, got) in [
            ("initial_layer_print_height", first.filter(|_| !raft)),
            ("layer_height", usual),
        ] {
            if self.asked.per_object.contains(key) {
                self.unknown(key, "some part or height range sets its own value");
                continue;
            }
            let (Some(got), Some((want, from))) = (got, self.want_number(|s| s.first(key))) else {
                self.unknown(key, "missing in the settings or in the layers");
                continue;
            };
            if (want - got).abs() <= 0.0051 {
                self.matched(key);
            } else {
                let why = self.blame(key);
                self.drift(
                    key,
                    format!("{} mm", trim(want)),
                    format!("{} mm", trim(got)),
                    Severity::Warning,
                    &format!("{from} -> layer heights"),
                    format!("The layers are not the height you asked for. {why}"),
                );
            }
        }
    }

    /// Speeds only drift upward. Cooling and flow limits slow moves down on purpose.
    fn speeds(&mut self) {
        const LATER: [(&str, &str); 10] = [
            ("Outer wall", "outer_wall_speed"),
            ("Inner wall", "inner_wall_speed"),
            ("Sparse infill", "sparse_infill_speed"),
            ("Internal solid infill", "internal_solid_infill_speed"),
            ("Top surface", "top_surface_speed"),
            ("Gap infill", "gap_infill_speed"),
            ("Support", "support_speed"),
            ("Support interface", "support_interface_speed"),
            ("Bridge", "bridge_speed"),
            ("Internal Bridge", "internal_bridge_speed"),
        ];
        let mut checks: Vec<(&str, bool, &str)> =
            LATER.iter().map(|(f, k)| (*f, false, *k)).collect();
        checks.extend([
            ("Outer wall", true, "initial_layer_speed"),
            ("Inner wall", true, "initial_layer_speed"),
            ("Bottom surface", true, "initial_layer_infill_speed"),
            ("Overhang wall", false, "overhang_speed"),
        ]);
        let mut worst: BTreeMap<&str, (f64, Peak, &'static str)> = BTreeMap::new();
        let mut fine: BTreeSet<&str> = BTreeSet::new();
        for (feature, first, key) in checks {
            let peaks: Vec<(u32, Peak)> = self
                .seen
                .speed
                .iter()
                .filter(|((f, l, _), _)| f == feature && *l == first)
                .map(|((_, _, h), p)| (*h, p.clone()))
                .collect();
            if peaks.is_empty() || self.asked.per_object.contains(key) {
                continue;
            }
            for (head, peak) in peaks {
                let Some((want, from)) = self.speed_limit(key, head) else {
                    continue;
                };
                if peak.value <= want * 1.01 + 0.5 {
                    fine.insert(key);
                } else if worst.get(key).is_none_or(|(_, p, _)| peak.value > p.value) {
                    worst.insert(key, (want, peak, from));
                }
            }
        }
        for key in fine.iter().filter(|k| !worst.contains_key(*k)) {
            self.matched(key);
        }
        for (key, (want, peak, from)) in worst {
            let why = self.blame(key);
            self.drift(
                key,
                format!("{} mm/s", trim(want)),
                format!("{} mm/s", trim(peak.value)),
                Severity::Warning,
                &format!("{from} -> line {}", peak.line),
                format!("{} prints faster than you asked. {why}", peak.feature),
            );
        }
    }

    fn speed_limit(&self, key: &str, head: u32) -> Option<(f64, &'static str)> {
        let plain = |k: &'static str| self.want_number(|s| s.flow_variant(k, head));
        match key {
            // The label covers steep walls at several set speeds, so the fastest one is the limit.
            "overhang_speed" => {
                let steps = [
                    "overhang_1_4_speed",
                    "overhang_2_4_speed",
                    "overhang_3_4_speed",
                    "overhang_4_4_speed",
                ];
                let mut limit = plain("bridge_speed")?;
                for step in steps {
                    match plain(step) {
                        Some((v, _)) if v > 0.0 => limit.0 = limit.0.max(v),
                        // Zero means "do not slow down here".
                        _ => {
                            limit.0 = limit
                                .0
                                .max(plain("outer_wall_speed")?.0)
                                .max(plain("inner_wall_speed")?.0)
                        }
                    }
                }
                Some(limit)
            }
            "internal_bridge_speed" => {
                let (text, from) = self.want(|s| s.flow_variant("internal_bridge_speed", head))?;
                match text.strip_suffix('%') {
                    Some(pct) => Some((plain("bridge_speed")?.0 * number(pct)? / 100.0, from)),
                    None => Some((number(text)?, from)),
                }
            }
            _ => self
                .want_number(|s| s.flow_variant(key, head))
                .filter(|(v, _)| *v > 0.0),
        }
    }

    fn flow(&mut self) {
        const KEY: &str = "filament_max_volumetric_speed";
        for (head, peak) in self.seen.flow_mm3_s.clone() {
            let field = format!("{KEY}[{}]", head_name(head));
            let Some((want, from)) = self
                .want_number(|s| s.slot(KEY, head))
                .filter(|(v, _)| *v > 0.0)
            else {
                self.unknown(&field, "no flow limit for this head in the settings");
                continue;
            };
            if peak.value <= want * 1.05 {
                self.matched(&field);
            } else {
                let why = self.blame(KEY);
                self.drift(
                    &field,
                    format!("{} mm3/s", trim(want)),
                    format!("{} mm3/s", trim(peak.value)),
                    Severity::Warning,
                    &format!("{from} -> line {}", peak.line),
                    format!(
                        "{} pushes more plastic than this filament's limit. {why}",
                        peak.feature
                    ),
                );
            }
        }
    }

    fn nozzle_sizes(&mut self) {
        const KEY: &str = "nozzle_diameter";
        let footer = self.footer.get(KEY).map(|v| split(v).collect::<Vec<_>>());
        let (Some(got), Some(want)) = (footer, self.asked.settings.list(KEY).map(<[_]>::to_vec))
        else {
            self.unknown(KEY, "nozzle sizes are missing on one side");
            return;
        };
        if lists_agree(&want, &got, false) {
            self.matched(KEY);
        } else {
            self.drift(
                KEY,
                want.join(", "),
                got.join(", "),
                Severity::Error,
                "project settings -> G-code settings",
                "The file was sliced for different nozzles.".into(),
            );
        }
    }

    /// Every other setting both files name. Nothing was measured for these, so they stay `INFO`.
    fn settings_sweep(&mut self) {
        let mut found = Vec::new();
        for (key, asked) in &self.asked.settings.values {
            let Some(got) = self.snapshot.values.get(key) else {
                continue;
            };
            let reported = self
                .out
                .items
                .iter()
                .any(|i| i.field == *key || i.field.starts_with(&format!("{key}[")))
                || matches!(key.as_str(), "curr_bed_type" | "nozzle_diameter");
            if reported || is_cosmetic(key) || lists_agree(asked, got, self.snapshot.from_footer) {
                continue;
            }
            found.push((key.clone(), short(asked), short(got)));
        }
        for (key, asked, got) in found {
            self.drift(&key, asked, got, Severity::Info, "project settings -> sliced file settings",
                "The slicer saved a different value than the project holds. A preset loaded at slice time, or a value the \
                 slicer does not accept, does this.".into());
        }
    }
}

fn short(list: &[String]) -> String {
    let same = list.windows(2).all(|w| w[0] == w[1]);
    let text = if same {
        list.first().cloned().unwrap_or_default()
    } else {
        list.join(", ")
    };
    if text.chars().count() > 80 {
        text.chars().take(77).collect::<String>() + "..."
    } else {
        text
    }
}

/// Labels, colours and scripts. They change without changing the printed part.
fn is_cosmetic(key: &str) -> bool {
    const PARTS: [&str; 17] = [
        "colour",
        "color",
        "settings_id",
        "inherits",
        "compatible",
        "gcode",
        "different_settings",
        "name",
        "version",
        "notes",
        "thumbnail",
        "host",
        "url",
        "default_",
        "drawplate",
        "wipe_tower_x",
        "wipe_tower_y",
    ];
    let key = key.to_ascii_lowercase();
    key == "from" || key == "filament_ids" || PARTS.iter().any(|p| key.contains(p))
}

/// One value stands for a list of identical ones. A shortened footer list is compared on its
/// first entry only.
fn lists_agree(a: &[String], b: &[String], shortened: bool) -> bool {
    match (a, b) {
        ([], _) | (_, []) => a.iter().chain(b).all(|v| v.is_empty()),
        // Per-head lists grow or shrink with the machine. All the same value is still the same.
        _ if a.iter().chain(b).all(|v| same(v, &a[0])) => true,
        ([one], many) | (many, [one]) if !(shortened && b.len() == 1 && a.len() > 1) => {
            many.iter().all(|v| same(one, v))
        }
        _ if shortened && b.len() == 1 => same(&a[0], &b[0]),
        _ => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn values_compare_by_meaning() {
        assert!(lists_agree(&owned(&["0.20"]), &owned(&["0.2"]), false));
        assert!(lists_agree(
            &owned(&["0.6"]),
            &owned(&["0.6", "0.60"]),
            false
        ));
        assert!(!lists_agree(&owned(&["18", "14"]), &owned(&["18"]), false));
        assert!(lists_agree(&owned(&["18", "14"]), &owned(&["18"]), true));
        assert!(!lists_agree(
            &owned(&["0.28"]),
            &owned(&["0.32", "0.32"]),
            false
        ));
        assert!(!lists_agree(&owned(&["45"]), &owned(&["80"]), true));
    }

    #[test]
    fn a_shortened_footer_list_speaks_only_for_the_first_head() {
        let s = Settings::from_footer(
            "; CONFIG_BLOCK_START\n; filament_type = PLA;PETG\n; nozzle_temperature = 215\n; hot_plate_temp = 65,80\n",
        );
        assert_eq!(s.slot("nozzle_temperature", 0), Some("215"));
        assert_eq!(s.slot("nozzle_temperature", 1), None);
        assert_eq!(s.slot("hot_plate_temp", 1), Some("80"));
    }

    /// Two objects printed one after the other: the first on T0, the second on T1. `heat` runs
    /// before the second one starts.
    fn by_object(layers: usize, heat: &str) -> String {
        let mut g = String::from("G28\nM190 S65\nM104 T0 S220\nM104 T1 S240\nG90\nM83\n");
        for head in 0..2 {
            g += &format!("T{head}\n");
            for i in 1..=layers {
                let z = 0.2 * i as f64;
                let (start, speed) = if i == 1 { (heat, 3000) } else { ("", 6000) };
                let start = if head == 1 { start } else { "" };
                g += &format!(
                    ";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n{start}G1 Z{z:.1} F600\n;TYPE:Outer wall\nG1 X100 Y100 F9000\nG1 X140 Y100 E1 F{speed}\n"
                );
            }
        }
        g + "; CONFIG_BLOCK_START\n; curr_bed_type = Textured PEI Plate\n; filament_type = PLA;PETG\n\
            ; print_sequence = by object\n; layer_height = 0.2\n; initial_layer_print_height = 0.2\n\
            ; initial_layer_speed = 50\n; textured_plate_temp = 65,80\n; textured_plate_temp_initial_layer = 65,80\n\
            ; nozzle_temperature_initial_layer = 220,240\n; CONFIG_BLOCK_END\n"
    }

    /// ENGINE-P1-7: the second object stands on the bed too, however many layers came before it.
    #[test]
    fn each_object_printed_in_turn_has_a_first_layer_of_its_own() {
        let seen = observe(&by_object(5, ""), 2.405);
        assert_eq!(seen.first_layer_of, BTreeMap::from([(0, 0), (1, 0)]));
        assert_eq!(seen.nozzle_first[&1].0, 240.0);
        for head in [0, 1] {
            let peak = |first: bool| seen.speed[&("Outer wall".to_owned(), first, head)].value;
            assert_eq!((peak(true), peak(false)), (50.0, 100.0));
        }

        // T1 needs 80 C under its first layer, and the bed stays at 65 C.
        let report = compare_project_to_gcode(&Asked::default(), &by_object(5, ""));
        let bed = report.item("bed_temperature_first_layer").unwrap();
        assert_eq!((bed.asked.as_str(), bed.got.as_str()), ("80 C", "65 C"));
        // Heated in time for T1, that is what was asked for.
        for layers in [1, 5] {
            let report =
                compare_project_to_gcode(&Asked::default(), &by_object(layers, "M190 S80\n"));
            for field in [
                "bed_temperature_first_layer",
                "initial_layer_print_height",
                "nozzle_temperature_initial_layer[T1]",
            ] {
                assert!(
                    report.matched.contains(&field.to_owned()),
                    "{field}: {}",
                    report.to_json()
                );
            }
            // The step back down to the bed is not a layer height.
            assert!(report.item("layer_height").is_none());
        }

        // Pre-object M190 S80 emitted BEFORE Object 2's `;LAYER_CHANGE` / `;Z:` must not pollute
        // `bed_temperature_later_layers` when later layers cool down to 70 C.
        let mut pre_heat = by_object(3, "").replace(
            "textured_plate_temp = 65,80",
            "textured_plate_temp = 65,70",
        );
        pre_heat = pre_heat.replace("T1\n;LAYER_CHANGE\n;Z:0.2", "T1\nM190 S80\n;LAYER_CHANGE\n;Z:0.2");
        if let Some(pos) = pre_heat.rfind(";Z:0.4\n;HEIGHT:0.2\n") {
            pre_heat.insert_str(pos + ";Z:0.4\n;HEIGHT:0.2\n".len(), "M140 S70\n");
        }
        let report = compare_project_to_gcode(&Asked::default(), &pre_heat);
        assert!(
            report.item("bed_temperature_later_layers").is_none(),
            "inter-object Layer-1 heat must not trigger later-layer drift: {}",
            report.to_json()
        );
    }

    #[test]
    fn a_head_that_starts_higher_up_still_counts_from_its_lowest_layer() {
        // T1 first prints on layer 2 of the first object, then starts the second one.
        let swap = ";LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\n";
        let gcode = by_object(3, "").replacen(
            swap,
            &format!("{swap}T1\nG1 X10 Y10\nG1 X20 Y10 E1 F3000\nT0\n"),
            1,
        );
        let seen = observe(&gcode, 2.405);
        assert_eq!(seen.first_layer_of[&1], 0);
    }

    #[test]
    fn high_flow_heads_use_their_own_speed() {
        let s = Settings::from_json(
            br#"{"outer_wall_speed":["200","500"],"process_flow_support":["standard","high_flow"],
            "filament_volume_type":["standard","high_flow"]}"#,
        )
        .unwrap();
        assert_eq!(s.flow_variant("outer_wall_speed", 0), Some("200"));
        assert_eq!(s.flow_variant("outer_wall_speed", 1), Some("500"));
    }
}
