#![forbid(unsafe_code)]

//! Lane A. The slicer settings this check depends on.

use super::types::{NotChecked, Settings, SettingsSource};
use crate::mesh3mf_xform::{XmlEvent, attr_val, local_xml_name, scan_xml_events};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, Read};

const KEYS: [&str; 15] = [
    "nozzle_diameter",
    "wall_generator",
    "filament_flow_ratio",
    "filament_diameter",
    "min_bead_width",
    "xy_hole_compensation",
    "xy_contour_compensation",
    "elefant_foot_compensation",
    "elefant_foot_compensation_layers",
    "spiral_mode",
    "raft_layers",
    "fuzzy_skin",
    "filament_colour",
    // Older spellings, kept in case another fork writes them.
    "elephant_foot_compensation",
    "elephant_foot_compensation_layers",
];

/// One setting: one value per filament or head, as text.
type Values = BTreeMap<&'static str, Vec<String>>;

/// Takes each setting from the archive first, then from the G-code footer. `gcode` is read only
/// when something is still missing.
pub(crate) fn read_settings(
    source: &SettingsSource<'_>,
    gcode: &mut dyn BufRead,
) -> Result<Settings, String> {
    let mut values = from_project(source.project)?;
    if KEYS[..13].iter().any(|key| !values.contains_key(key)) {
        for (key, value) in from_footer(gcode)? {
            values.entry(key).or_insert(value);
        }
    }
    let overrides = Overrides::read(source.objects.unwrap_or(""), source.plate)?;
    Ok(settle(&values, &overrides))
}

fn from_project(text: Option<&str>) -> Result<Values, String> {
    let mut out = Values::new();
    let Some(text) = text else { return Ok(out) };
    let json: Value = serde_json::from_str(text)
        .map_err(|e| format!("Cannot read the project settings of the sliced file: {e}"))?;
    let plain = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    for key in KEYS {
        match json.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Array(list)) => {
                out.insert(key, list.iter().map(plain).collect());
            }
            Some(one) => {
                out.insert(key, split(key, &plain(one)));
            }
        }
    }
    Ok(out)
}

/// Splits a value written on one line. Slicers part numbers with `,` or `;`, and colours with `;`.
fn split(key: &str, value: &str) -> Vec<String> {
    let colours = key == "filament_colour";
    value
        .split(|c: char| c == ';' || (c == ',' && !colours))
        .map(|v| v.trim().trim_matches('"').to_owned())
        .collect()
}

/// The `; key = value` lines Orca writes at the end of its G-code.
fn from_footer(gcode: &mut dyn BufRead) -> Result<Values, String> {
    let mut out = Values::new();
    let mut line = Vec::new();
    while next_line(gcode, &mut line)? {
        if !line.starts_with(b"; ") {
            continue;
        }
        let text = String::from_utf8_lossy(&line[2..]);
        let Some((key, value)) = text.split_once(" = ") else {
            continue;
        };
        if let Some(&key) = KEYS.iter().find(|&&k| k == key) {
            out.insert(key, split(key, value.trim()));
        }
    }
    Ok(out)
}

/// Longest line that is read. Settings with whole macros in them stay far below this.
pub(super) const MAX_LINE_BYTES: usize = 256 * 1024;

/// Reads the next line into `line`, its end included. False at the end of the file. A file
/// without line ends would otherwise be held in memory whole.
pub(super) fn next_line(gcode: &mut dyn BufRead, line: &mut Vec<u8>) -> Result<bool, String> {
    line.clear();
    gcode
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', line)
        .map_err(|e| format!("Cannot read the G-code: {e}"))?;
    if line.len() > MAX_LINE_BYTES {
        return Err(format!(
            "Cannot read the G-code: it has a line of more than {} KB.",
            MAX_LINE_BYTES / 1024
        ));
    }
    Ok(!line.is_empty())
}

/// What the objects on the checked plate set for themselves.
#[derive(Default)]
struct Overrides {
    /// Values by key, from objects on the plate and their parts.
    values: HashMap<String, Vec<String>>,
    /// How many objects are on the plate, and how many of them set each key.
    objects: usize,
    set_by: HashMap<String, usize>,
    /// The plate's own spiral vase switch.
    plate_spiral: Option<bool>,
}

#[derive(Default)]
struct Object {
    own: HashMap<String, String>,
    parts: Vec<(String, String)>,
}

impl Overrides {
    fn read(xml: &str, plate: Option<u32>) -> Result<Self, String> {
        let mut out = Self::default();
        if xml.trim().is_empty() {
            return Ok(out);
        }
        let mut objects = BTreeMap::<u32, Object>::new();
        let mut listed = BTreeSet::new();
        let (mut object, mut in_part, mut in_instance) = (None, false, false);
        // The plate being read: its number, its objects and its spiral switch.
        let mut here: (Option<u32>, Vec<u32>, Option<bool>) = Default::default();
        scan_xml_events(xml, |_, event| {
            match event {
                XmlEvent::Start { name, attrs, .. } => match local_xml_name(name) {
                    "object" => object = attr_val(attrs, "id").and_then(|v| v.parse().ok()),
                    "part" => in_part = true,
                    "plate" => here = Default::default(),
                    "model_instance" => in_instance = true,
                    "metadata" => {
                        let (Some(key), Some(value)) =
                            (attr_val(attrs, "key"), attr_val(attrs, "value"))
                        else {
                            return Ok(());
                        };
                        match (object, key) {
                            (Some(id), _) => {
                                let object: &mut Object = objects.entry(id).or_default();
                                if in_part {
                                    object.parts.push((key.to_owned(), value.to_owned()));
                                } else {
                                    object.own.insert(key.to_owned(), value.to_owned());
                                }
                            }
                            (None, "plater_id") => here.0 = value.parse().ok(),
                            (None, "object_id") if in_instance => {
                                here.1.extend(value.parse::<u32>().ok());
                            }
                            (None, "spiral_mode") => here.2 = Some(on(value)),
                            _ => {}
                        }
                    }
                    _ => {}
                },
                XmlEvent::End { name } => match local_xml_name(name) {
                    "object" => object = None,
                    "part" => in_part = false,
                    "model_instance" => in_instance = false,
                    "plate" if here.0.is_some() && here.0 == plate => {
                        listed.extend(here.1.drain(..));
                        out.plate_spiral = here.2;
                    }
                    _ => {}
                },
            }
            Ok(())
        })
        .map_err(|e| format!("Cannot read the part settings of the sliced file: {e}"))?;

        // Many real files list nothing on a plate. Then any object may be on it.
        if !listed.is_empty() {
            objects.retain(|id, _| listed.contains(id));
        }
        out.objects = objects.len();
        for object in objects.into_values() {
            for key in object.own.keys() {
                *out.set_by.entry(key.clone()).or_default() += 1;
            }
            for (key, value) in object.own.into_iter().chain(object.parts) {
                out.values.entry(key).or_default().push(value);
            }
        }
        Ok(out)
    }

    /// Every value of a setting that applies somewhere on the plate.
    fn all<'a>(&'a self, values: &'a Values, key: &str) -> Vec<&'a str> {
        let mut out: Vec<&str> = self
            .values
            .get(key)
            .map(|v| v.iter().map(String::as_str).collect())
            .unwrap_or_default();
        // The whole-file value still counts unless every object sets its own.
        if self.objects == 0 || self.set_by.get(key).copied().unwrap_or(0) < self.objects {
            out.extend(values.get(key).and_then(|v| v.first()).map(String::as_str));
        }
        out
    }
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn on(value: &str) -> bool {
    !matches!(value.trim(), "" | "0" | "false" | "none" | "disabled_fuzzy")
}

fn settle(values: &Values, overrides: &Overrides) -> Settings {
    let numbers = |key: &str| -> Vec<f64> {
        values
            .get(key)
            .map(|v| v.iter().filter_map(|t| number(t)).collect())
            .unwrap_or_default()
    };
    // Per filament lists keep their places, so a value that is not a number stays as 0.
    let per_filament = |key: &str| -> Vec<f64> {
        values
            .get(key)
            .map(|v| v.iter().map(|t| number(t).unwrap_or(0.0)).collect())
            .unwrap_or_default()
    };
    let seen = |key: &str| -> Vec<f64> {
        overrides
            .all(values, key)
            .iter()
            .filter_map(|t| number(t))
            .collect()
    };
    let largest = |key: &str| seen(key).into_iter().fold(0.0, f64::max);
    // The value furthest from zero. Of two equally far, the one that makes things tighter.
    let strongest = |key: &str, tighter: f64| {
        seen(key).into_iter().fold(0.0_f64, |best, v| {
            if v.abs() > best.abs() || (v.abs() == best.abs() && v * tighter > 0.0) {
                v
            } else {
                best
            }
        })
    };
    let spelled = |ours: &'static str, other: &'static str| {
        if values.contains_key(ours) || overrides.values.contains_key(ours) {
            ours
        } else {
            other
        }
    };
    let foot = spelled("elefant_foot_compensation", "elephant_foot_compensation");
    let foot_layers = spelled(
        "elefant_foot_compensation_layers",
        "elephant_foot_compensation_layers",
    );

    let generators: BTreeSet<bool> = overrides
        .all(values, "wall_generator")
        .iter()
        .map(|v| v.trim() == "arachne")
        .collect();
    let nozzle_mm = numbers("nozzle_diameter");
    let bead = values
        .get("min_bead_width")
        .and_then(|v| v.first())
        .and_then(|t| match t.trim().strip_suffix('%') {
            Some(percent) => Some(number(percent)? / 100.0 * nozzle_mm.first()?),
            None => number(t),
        });
    let mut out = Settings {
        arachne: (generators.len() == 1).then(|| generators.contains(&true)),
        flow_ratio: per_filament("filament_flow_ratio"),
        filament_diameter: per_filament("filament_diameter"),
        min_bead_width_mm: bead,
        nozzle_mm,
        hole_compensation: strongest("xy_hole_compensation", -1.0),
        contour_compensation: strongest("xy_contour_compensation", 1.0),
        elephant_foot: largest(foot),
        elephant_foot_layers: largest(foot_layers) as usize,
        spiral: overrides.plate_spiral.unwrap_or_else(|| {
            values
                .get("spiral_mode")
                .and_then(|v| v.first())
                .is_some_and(|v| on(v))
        }) || overrides
            .values
            .get("spiral_mode")
            .is_some_and(|v| v.iter().any(|v| on(v))),
        raft_layers: largest("raft_layers") as usize,
        fuzzy_skin: overrides.all(values, "fuzzy_skin").iter().any(|v| on(v)),
        colours: values.get("filament_colour").cloned().unwrap_or_default(),
        notes: Vec::new(),
    };
    for (list, what, why) in [
        (
            &out.flow_ratio,
            "The flow setting",
            "this file does not give it, so plastic amounts assume 1.00.",
        ),
        (
            &out.filament_diameter,
            "The filament thickness",
            "this file does not give the diameter, so 1.75 mm is assumed.",
        ),
    ] {
        if !list.iter().any(|&v| v > 0.0) {
            out.notes.push(NotChecked::new(what, why));
        }
    }
    out
}
