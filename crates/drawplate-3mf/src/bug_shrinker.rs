//! Bug Shrinker: cuts a failing G-code file down to the few lines that still fail, with the
//! owner's names, paths and model outline removed.
//!
//! The method is delta debugging (Zeller and Hildebrandt, 2002): drop groups of lines, keep the
//! cut whenever the bug survives, and split the groups when it does not. It works from whole
//! layers down to single lines.
//!
//! Two rules keep the result honest:
//! - **Every surviving move runs as it did in the full file:** same head, start point, speed,
//!   layer, feature, coordinate modes, homing and commanded heat. A cut that would move work to
//!   another head or temperature is refused. A cut that only loses the start point, speed, layer or
//!   feature gets one short line that states it again. Without this, joining two far-apart moves
//!   would draw a line the printer never made, and the small file would show a made-up bug.
//! - **The text that gets shared is the text that was tested.** Private details are removed first,
//!   and the bug has to survive that. If it does not, the result is an error, never the raw file.
//!
//! The finished file is a test case for software. It is not meant to be printed.

use crate::my_u1_fit::{Frame, Step, Walker, bare_command, word, words};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy)]
pub struct ShrinkOptions {
    /// Upper limit on predicate runs. The best cut so far is returned when it is reached.
    pub max_predicate_calls: usize,
}

impl Default for ShrinkOptions {
    fn default() -> Self {
        Self {
            max_predicate_calls: 4_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShrinkError {
    /// The file does not show the bug, so there is nothing to preserve.
    OriginalDoesNotFail,
    /// The predicate gave two answers for the same text.
    UnstablePredicate,
    /// The bug depends on text that has to be removed. Nothing is returned, so nothing leaks.
    OnlyFailsWithPrivateText,
    /// No smaller file was found within the call limit.
    NothingToRemove,
}

impl fmt::Display for ShrinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OriginalDoesNotFail => "The file does not trigger this bug, so there is nothing to shrink.",
            Self::UnstablePredicate => "The bug check gave two different answers for the same file.",
            Self::OnlyFailsWithPrivateText => {
                "The bug disappears once names and paths are removed. Share this one by hand if you choose to."
            }
            Self::NothingToRemove => "No smaller file that still fails was found.",
        })
    }
}

impl std::error::Error for ShrinkError {}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShrinkReport {
    pub schema: &'static str,
    /// Safe to share: private text is gone and this exact text still fails.
    pub gcode: String,
    pub original_bytes: usize,
    pub shrunk_bytes: usize,
    pub original_lines: usize,
    pub shrunk_lines: usize,
    /// Original size divided by shrunk size.
    pub compression_ratio: f64,
    pub predicate_calls: usize,
    pub original_fails: bool,
    pub shrunk_fails: bool,
    /// Dropping any other single line loses the bug, changes how a move runs, or makes the file no
    /// smaller. The printer, nozzle, filament and slicer lines are always kept and not counted.
    /// `false` means the call limit was reached first.
    pub one_minimal: bool,
}

impl ShrinkReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("plain data always serializes")
    }
}

impl fmt::Display for ShrinkReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} -> {} lines, {} -> {} bytes ({:.1}x smaller) in {} checks. Original fails: {}. Shrunk fails: {}. {}",
            self.original_lines,
            self.shrunk_lines,
            self.original_bytes,
            self.shrunk_bytes,
            self.compression_ratio,
            self.predicate_calls,
            self.original_fails,
            self.shrunk_fails,
            if self.one_minimal {
                "No other line can be removed without changing how a remaining move runs."
            } else {
                "Stopped at the check limit."
            },
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Privacy
// ---------------------------------------------------------------------------------------------

const ROLES: [&str; 21] = [
    "Outer wall",
    "Inner wall",
    "Overhang wall",
    "Sparse infill",
    "Internal solid infill",
    "Top surface",
    "Bottom surface",
    "Bridge",
    "Internal Bridge",
    "Gap infill",
    "Ironing",
    "Skirt",
    "Brim",
    "Support",
    "Support interface",
    "Support transition",
    "Prime tower",
    "Custom",
    "Multiple",
    "Undefined",
    "Mixed",
];
/// Comments that mean something to a G-code reader and hold no free text.
const MARKERS: [&str; 24] = [
    "LAYER_CHANGE",
    "BEFORE_LAYER_CHANGE",
    "AFTER_LAYER_CHANGE",
    "WIPE_START",
    "WIPE_END",
    "WIPE_TOWER_START",
    "WIPE_TOWER_END",
    "HEADER_BLOCK_START",
    "HEADER_BLOCK_END",
    "EXECUTABLE_BLOCK_START",
    "EXECUTABLE_BLOCK_END",
    "CONFIG_BLOCK_START",
    "CONFIG_BLOCK_END",
    "CP TOOLCHANGE START",
    "CP TOOLCHANGE UNLOAD",
    "CP TOOLCHANGE WIPE",
    "CP TOOLCHANGE LOAD",
    "CP TOOLCHANGE END",
    "CP EMPTY GRID START",
    "CP EMPTY GRID END",
    "PAUSE_PRINT",
    "CUSTOM_GCODE",
    "COLOR_CHANGE",
    "CP WIPE TOWER FIRST LAYER BRIM START",
];
/// Settings whose value is a word from the slicer's own menus.
const WORD_SETTINGS: [&str; 14] = [
    "filament_type",
    "curr_bed_type",
    "default_bed_type",
    "support_type",
    "support_style",
    "wall_sequence",
    "seam_position",
    "sparse_infill_pattern",
    "gcode_flavor",
    "print_sequence",
    "support_interface_pattern",
    "support_base_pattern",
    "wipe_tower_wall_type",
    "filament_volume_type",
];
/// Settings whose value is a number. A setting that is not listed is dropped even when its value
/// looks harmless, because an all-digit note is a phone number.
const NUMBER_SETTINGS: [&str; 26] = [
    "speed",
    "accel",
    "jerk",
    "temp",
    "temperature",
    "temperatures",
    "height",
    "width",
    "distance",
    "diameter",
    "density",
    "angle",
    "length",
    "flow",
    "ratio",
    "layers",
    "loops",
    "spacing",
    "volume",
    "gap",
    "radius",
    "area",
    "offset",
    "advance",
    "filament",
    "tower",
];

/// True when the setting name ends in, or is about, a printing quantity.
fn is_number_setting(key: &str) -> bool {
    const PRIVATE: [&str; 14] = [
        "note", "host", "key", "user", "pass", "serial", "token", "name", "url", "ip", "phone",
        "mail", "id", "code",
    ];
    let mut words = key.split('_');
    !key.split('_').any(|w| {
        PRIVATE
            .iter()
            .any(|p| w == *p || w.strip_suffix('s') == Some(p))
    }) && (words.any(|w| NUMBER_SETTINGS.contains(&w))
            // A timelapse can build a prime tower too, so the missing-colour check needs its type.
            || ["enable_support", "enable_arc_fitting", "timelapse_type"].contains(&key))
}

/// Settings that G-code checkers need to read a file at all. They are never cut.
const ANCHORS: [&str; 3] = ["printer_model", "nozzle_diameter", "filament_type"];

/// True when two finding messages describe the same bug. Only the line numbers inside them may
/// differ, because cutting a file moves its lines. Heights, heads and positions must all match:
/// matching a finding's code alone lets a shrink slide to a different bug.
pub fn same_finding(a: &str, b: &str) -> bool {
    fn without_line_numbers(text: &str) -> String {
        let mut parts = text.split("line ");
        let mut out = parts.next().unwrap_or("").to_owned();
        for part in parts {
            out.push_str("line ");
            out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
        }
        out
    }
    without_line_numbers(a) == without_line_numbers(b)
}

/// Removes everything that could name a person, a place on disk or a model.
///
/// This works from an allow list. A comment, setting or macro argument survives only when it is
/// known to be harmless, so a new kind of private text is dropped by default. Moves are kept
/// exactly. Object names become neutral ones, applied the same way everywhere.
pub fn sanitize_metadata(gcode: &str) -> String {
    let mut names = Names::default();
    let mut out = String::with_capacity(gcode.len());
    for line in gcode.lines() {
        if let Some(clean) = clean_line(line, &mut names) {
            out.push_str(&clean);
            out.push('\n');
        }
    }
    out
}

#[derive(Default)]
struct Names(BTreeMap<String, usize>);

impl Names {
    fn stand_in(&mut self, name: &str) -> String {
        // Already neutral: leave it, so cleaning twice changes nothing.
        if name
            .strip_prefix("object_")
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'_') && !n.is_empty())
        {
            return name.to_owned();
        }
        // Orca writes `<name>_id_<n>_copy_<m>`. The numbers alone still tell objects apart.
        if let Some((head, copy)) = name.rsplit_once("_copy_")
            && let Some((_, id)) = head.rsplit_once("_id_")
            && !id.is_empty()
            && !copy.is_empty()
            && id.bytes().chain(copy.bytes()).all(|b| b.is_ascii_digit())
        {
            return format!("object_{id}_{copy}");
        }
        let next = self.0.len() + 1;
        format!("object_{}", self.0.entry(name.to_owned()).or_insert(next))
    }
}

fn numeric(value: &str) -> bool {
    !value.is_empty()
        && value.split([',', ';', 'x', ' ']).all(|v| {
            let v = v.trim().trim_end_matches('%');
            v.is_empty() || v.parse::<f64>().is_ok_and(f64::is_finite)
        })
}

fn clean_line(line: &str, names: &mut Names) -> Option<String> {
    let line = line.trim();
    if let Some(comment) = line.strip_prefix(';') {
        return clean_comment(comment);
    }
    // Cutting lines breaks their numbers and checksums, and neither changes what a line does.
    let code = bare_command(line.split(';').next().unwrap_or(""));
    if code.is_empty() {
        return None;
    }
    let (word, args) = code.split_once(char::is_whitespace).unwrap_or((code, ""));
    let b = word.as_bytes();
    if b[0].is_ascii_alphabetic() && b.get(1).is_some_and(u8::is_ascii_digit) {
        // Messages, file names and host commands take free text.
        let number: String = word[1..].chars().take_while(char::is_ascii_digit).collect();
        if b[0].eq_ignore_ascii_case(&b'M')
            && matches!(
                number.as_str(),
                "16" | "23"
                    | "28"
                    | "30"
                    | "32"
                    | "36"
                    | "115"
                    | "117"
                    | "118"
                    | "486"
                    | "550"
                    | "552"
                    | "587"
                    | "928"
            )
        {
            return None;
        }
        let rest = &code[1 + number.len()..];
        // `M400 U1` and `G28 X Y` hold bare letters, so accept a letter with or without a number.
        let plain = rest.split_whitespace().all(|w| {
            let w = w.as_bytes();
            w[0].is_ascii_alphabetic()
                && (w.len() == 1 || words(std::str::from_utf8(w).unwrap_or("")).next().is_some())
        });
        return if plain && code.is_ascii() {
            Some(code.to_owned())
        } else {
            // Unusual text after a real command: keep the command and its numbers.
            let kept: Vec<String> = words(rest)
                .map(|(k, v)| format!("{}{v}", k as char))
                .collect();
            Some(
                format!("{}{number} {}", b[0] as char, kept.join(" "))
                    .trim_end()
                    .to_owned(),
            )
        };
    }
    let macro_name = word
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !macro_name
        || matches!(
            word,
            "RESPOND"
                | "SDCARD_PRINT_FILE"
                | "RUN_SHELL_COMMAND"
                | "SET_GCODE_VARIABLE"
                | "UPDATE_DELAYED_GCODE"
        )
    {
        return None;
    }
    let mut out = word.to_owned();
    for arg in args.split_whitespace() {
        let Some((key, value)) = arg.split_once('=') else {
            continue;
        };
        let safe_key = !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        // The outline and centre of an object are part of the owner's model.
        if !safe_key || matches!(key, "POLYGON" | "CENTER") {
            continue;
        }
        if numeric(value) {
            out.push_str(&format!(" {key}={value}"));
        } else if key == "NAME" {
            out.push_str(&format!(
                " NAME={}",
                names.stand_in(value.trim_matches('"'))
            ));
        }
    }
    Some(out)
}

fn clean_comment(comment: &str) -> Option<String> {
    let text = comment.trim();
    if MARKERS.contains(&text) {
        return Some(format!(";{comment}").trim_end().to_owned());
    }
    if let Some(role) = text.strip_prefix("TYPE:") {
        return Some(format!(
            ";TYPE:{}",
            if ROLES.contains(&role) {
                role
            } else {
                "Undefined"
            }
        ));
    }
    for tag in ["Z:", "HEIGHT:", "WIDTH:"] {
        if let Some(value) = text.strip_prefix(tag) {
            return numeric(value).then(|| format!(";{tag}{value}"));
        }
    }
    for (tag, lead) in [
        ("total layer number:", "; "),
        ("max_z_height:", "; "),
        ("toolchange #", "; "),
        ("layer num/total_layer_count:", "; "),
    ] {
        if let Some(value) = text.strip_prefix(tag) {
            return numeric(&value.replace('/', " ")).then(|| format!("{lead}{text}"));
        }
    }
    for tag in ["printing object ", "stop printing object "] {
        if let Some(rest) = text.strip_prefix(tag) {
            let (head, copy) = rest.rsplit_once(" copy ")?;
            let (_, id) = head.rsplit_once(" id:")?;
            if ![id, copy]
                .iter()
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                return None;
            }
            return Some(format!("; {tag}object_{id}_{copy} id:{id} copy {copy}"));
        }
    }
    if let Some(maker) = text.strip_prefix("generated by ") {
        // Keep the slicer and version. The timestamp says when the owner was at the computer.
        let maker = maker.split(" on ").next().unwrap_or("");
        let version = maker.rsplit(' ').next().unwrap_or("");
        let known = [
            "Snapmaker Orca ",
            "OrcaSlicer ",
            "BambuStudio ",
            "PrusaSlicer ",
        ]
        .iter()
        .any(|k| maker.starts_with(k));
        let plain = version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
        return (known && plain && maker.split(' ').count() <= 3)
            .then(|| format!("; generated by {maker}"));
    }
    // A bare number is the layer height note firmware reads after BEFORE_LAYER_CHANGE.
    if numeric(text) && !text.contains([' ', 'x']) {
        return Some(format!(";{text}"));
    }
    let (key, value) = text.split_once(" = ")?;
    let is_usage = [
        "filament used [",
        "total filament used [",
        "total filament change",
        "total layers count",
    ]
    .iter()
    .any(|k| key.starts_with(k));
    let is_key = key
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    let safe = if is_usage || (is_key && is_number_setting(key) && numeric(value)) {
        true
    } else if key == "printer_model" {
        value.starts_with("Snapmaker ")
            && value.len() <= 24
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b' ')
    } else {
        WORD_SETTINGS.contains(&key)
            && value.len() <= 120
            && value.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b' ' | b'_' | b'-' | b'+' | b'(' | b')' | b';' | b',' | b'/'
                    )
            })
            && !value.starts_with('/')
    };
    (safe && (numeric(value) || !is_usage)).then(|| format!("; {key} = {value}"))
}

// ---------------------------------------------------------------------------------------------
// Reduction
// ---------------------------------------------------------------------------------------------

/// State a cut may never change for a surviving move.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Modal {
    head: Option<u32>,
    frame: Frame,
    /// X, Y and Z have been homed.
    homed: [bool; 3],
    /// Commanded heat for the active head and the bed, in tenths of a degree.
    nozzle: Option<i64>,
    bed: Option<i64>,
}

/// Everything a line inherits from the lines above it.
#[derive(Debug, Clone, Copy)]
struct Context<'a> {
    modal: Modal,
    pos: [Option<f64>; 3],
    e_pos: f64,
    feed_mm_s: Option<f64>,
    /// Layer number in the full file, so two layers never merge into one.
    layer: Option<u32>,
    z_note: &'a str,
    feature: &'a str,
}

struct Tracker<'a> {
    walker: Walker,
    homed: [bool; 3],
    bed: Option<i64>,
    nozzles: BTreeMap<u32, i64>,
    layer: Option<u32>,
    z_note: &'a str,
    feature: &'a str,
}

/// What a line needs in place before it runs.
#[derive(Clone, Copy)]
struct Needs<'a> {
    before: Context<'a>,
    /// `None` for a head swap, which only needs its layer and feature.
    motion: Option<Motion>,
}

#[derive(Clone, Copy)]
struct Motion {
    start_point: bool,
    e_position: bool,
    speed: bool,
}

impl<'a> Tracker<'a> {
    fn new() -> Self {
        Self {
            walker: Walker::default(),
            homed: [false; 3],
            bed: None,
            nozzles: BTreeMap::new(),
            layer: None,
            z_note: "",
            feature: "",
        }
    }

    fn context(&self) -> Context<'a> {
        let modal = Modal {
            head: self.walker.tool,
            frame: self.walker.frame,
            homed: self.homed,
            nozzle: self.walker.tool.and_then(|h| self.nozzles.get(&h).copied()),
            bed: self.bed,
        };
        Context {
            modal,
            pos: self.walker.pos,
            e_pos: self.walker.e_pos,
            feed_mm_s: self.walker.feed_mm_s,
            layer: self.layer,
            z_note: self.z_note,
            feature: self.feature,
        }
    }

    /// Follows one line. `layer` is the number a layer marker has in the full file.
    fn step(&mut self, line: &'a str, layer: Option<u32>) -> Option<Motion> {
        match self.walker.step(line) {
            Step::Move(m) => {
                let args = line.split(';').next().unwrap_or("");
                let has = |key: u8| {
                    words(args.trim_start_matches(|c: char| !c.is_whitespace()))
                        .any(|(k, _)| k == key)
                };
                return Some(Motion {
                    start_point: m.names_xy || m.e_mm > 0.0 || self.walker.frame.relative,
                    e_position: has(b'E')
                        && !self.walker.frame.relative
                        && !self.walker.frame.relative_e,
                    speed: !has(b'F'),
                });
            }
            Step::Command { word: w, args } => {
                let target = word(args, b'S').map(|s| (s * 10.0).round() as i64);
                match w.as_ref() {
                    "G28" => {
                        let named =
                            |axis: &str| args.split_whitespace().any(|a| a.starts_with(axis));
                        let axes = ["X", "Y", "Z"].map(named);
                        let all = axes == [false; 3];
                        for (homed, axis) in self.homed.iter_mut().zip(axes) {
                            *homed |= all || axis;
                        }
                    }
                    "M140" | "M190" => self.bed = target.or(self.bed),
                    "M104" | "M109" => {
                        if let (Some(t), Some(head)) = (
                            target,
                            word(args, b'T').map(|t| t as u32).or(self.walker.tool),
                        ) {
                            self.nozzles.insert(head, t);
                        }
                    }
                    _ => {}
                }
            }
            Step::Comment(text) => {
                let text = text.trim();
                if text == "LAYER_CHANGE" {
                    self.layer = layer;
                    self.z_note = "";
                } else if let Some(z) = text.strip_prefix("Z:") {
                    self.z_note = z;
                } else if let Some(feature) = text.strip_prefix("TYPE:") {
                    self.feature = feature;
                }
            }
            Step::Tool | Step::Blank => {}
        }
        None
    }
}

/// Coordinates to 0.00001 mm without trailing zeros or float noise.
fn coordinate(value: f64) -> String {
    let text = format!("{value:.5}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.to_owned()
    }
}

/// A line that changes state for the lines after it.
fn sets_state(line: &str) -> bool {
    match Walker::default().step(line) {
        Step::Tool => true,
        Step::Command { word: w, .. } => {
            matches!(
                w.as_ref(),
                "G90"
                    | "G91"
                    | "G92"
                    | "G28"
                    | "M82"
                    | "M83"
                    | "M140"
                    | "M190"
                    | "M104"
                    | "M109"
                    | "SET_GCODE_OFFSET"
            )
        }
        _ => false,
    }
}

fn is_anchor(line: &str) -> bool {
    let Some(text) = line.strip_prefix(';').map(str::trim) else {
        return false;
    };
    text.starts_with("generated by ")
        || text
            .split_once(" = ")
            .is_some_and(|(key, _)| ANCHORS.contains(&key))
}

/// Puts a move back where it started in the full file, at the speed it had there.
fn restate(out: &mut String, tracker: &mut Tracker<'_>, want: &Context<'_>, motion: Motion) {
    let frame = want.modal.frame;
    let mut line = String::new();
    if motion.start_point {
        for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
            if let Some(p) = want.pos[axis]
                && tracker.walker.pos[axis].is_none_or(|have| (have - p).abs() > 1e-6)
            {
                line.push_str(&format!(" {name}{}", coordinate(p - frame.origin[axis])));
                tracker.walker.pos[axis] = Some(p);
            }
        }
    }
    if let Some(feed) = want
        .feed_mm_s
        .filter(|f| motion.speed && tracker.walker.feed_mm_s != Some(*f))
    {
        line.push_str(&format!(" F{}", coordinate(feed * 60.0)));
        tracker.walker.feed_mm_s = Some(feed);
    }
    if !line.is_empty() {
        let (open, close) = if frame.relative {
            ("G90\n", "G91\n")
        } else {
            ("", "")
        };
        out.push_str(&format!("{open}G1{line}\n{close}"));
    }
    if motion.e_position && (tracker.walker.e_pos - want.e_pos).abs() > 1e-9 {
        out.push_str(&format!("G92 E{}\n", coordinate(want.e_pos)));
        tracker.walker.e_pos = want.e_pos;
    }
}

struct Search<'a, P: Fn(&str) -> bool> {
    lines: Vec<&'a str>,
    needs: Vec<Option<Needs<'a>>>,
    /// Layer number of each layer marker.
    layers: Vec<Option<u32>>,
    keep: Vec<bool>,
    text: String,
    fails: P,
    calls: usize,
    limit: usize,
}

impl<'a, P: Fn(&str) -> bool> Search<'a, P> {
    fn new(lines: Vec<&'a str>, fails: P, calls: usize, limit: usize) -> Self {
        let mut tracker = Tracker::new();
        let mut needs = Vec::with_capacity(lines.len());
        let mut layers = Vec::with_capacity(lines.len());
        let mut next = 0;
        for line in &lines {
            let marker = line
                .strip_prefix(';')
                .is_some_and(|t| t.trim() == "LAYER_CHANGE")
                .then(|| {
                    next += 1;
                    next
                });
            layers.push(marker);
            let before = tracker.context();
            let swaps = tracker.walker.tool;
            let motion = tracker.step(line, marker);
            let is_swap = motion.is_none()
                && line.starts_with('T')
                && (tracker.walker.tool != swaps || swaps.is_some());
            needs.push((motion.is_some() || is_swap).then_some(Needs { before, motion }));
        }
        let text = lines.iter().flat_map(|l| [*l, "\n"]).collect();
        Self {
            keep: vec![true; lines.len()],
            lines,
            needs,
            layers,
            text,
            fails,
            calls,
            limit,
        }
    }

    /// Writes the kept lines, stating again whatever a kept line lost. `None` when a move would
    /// run on another head, in another mode or at another temperature.
    fn render(&self, keep: &[bool]) -> Option<String> {
        let mut out = String::with_capacity(self.text.len());
        let mut tracker = Tracker::new();
        for (i, line) in self.lines.iter().enumerate().filter(|(i, _)| keep[*i]) {
            if let Some(Needs { before, motion }) = self.needs[i] {
                if motion.is_some() && tracker.context().modal != before.modal {
                    return None;
                }
                if tracker.layer != before.layer {
                    out.push_str(";LAYER_CHANGE\n");
                    tracker.layer = before.layer;
                    tracker.z_note = "";
                }
                if tracker.z_note != before.z_note {
                    out.push_str(&format!(";Z:{}\n", before.z_note));
                    tracker.z_note = before.z_note;
                }
                if tracker.feature != before.feature {
                    out.push_str(&format!(";TYPE:{}\n", before.feature));
                    tracker.feature = before.feature;
                }
                if let Some(motion) = motion {
                    restate(&mut out, &mut tracker, &before, motion);
                }
            }
            out.push_str(line);
            out.push('\n');
            tracker.step(line, self.layers[i]);
        }
        Some(out)
    }

    /// Tries to drop `cut`. Keeps the smaller file when the bug survives.
    fn drop(&mut self, cut: impl IntoIterator<Item = usize>) -> bool {
        if self.calls >= self.limit {
            return false;
        }
        let mut keep = self.keep.clone();
        for i in cut {
            keep[i] = false;
        }
        let Some(text) = self.render(&keep).filter(|t| t.len() < self.text.len()) else {
            return false;
        };
        self.calls += 1;
        let ok = (self.fails)(&text);
        if ok {
            self.keep = keep;
            self.text = text;
        }
        ok
    }

    /// Delta debugging over groups of lines: halve, try without each piece, then go finer.
    /// Returns whether anything was removed.
    fn reduce(&mut self, mut groups: Vec<Vec<usize>>) -> bool {
        groups.retain(|g| !g.is_empty());
        let mut any = false;
        let mut size = groups.len().div_ceil(2);
        while size > 0 && !groups.is_empty() && self.calls < self.limit {
            let mut left = Vec::with_capacity(groups.len());
            // Later lines depend on earlier ones, so cutting from the end succeeds more often.
            for piece in groups.rchunks(size) {
                if self.drop(piece.iter().flatten().copied()) {
                    any = true;
                } else {
                    left.extend(piece.iter().rev().cloned());
                }
            }
            left.reverse();
            groups = left;
            size = if size == 1 {
                0
            } else {
                size.div_ceil(2).min(groups.len().max(1))
            };
        }
        any
    }

    /// Splits the kept lines wherever `starts` is true, leaving out lines `skip` protects.
    fn sections(
        &self,
        starts: impl Fn(&str) -> bool,
        skip: impl Fn(&str) -> bool,
    ) -> Vec<Vec<usize>> {
        let mut out = vec![Vec::new()];
        for (i, line) in self.lines.iter().enumerate().filter(|(i, _)| self.keep[*i]) {
            if starts(line) {
                out.push(Vec::new());
            }
            if !skip(line) {
                out.last_mut().expect("starts with one group").push(i);
            }
        }
        out
    }
}

/// [`shrink_with`] using the default limits.
pub fn shrink(gcode: &str, fails: impl Fn(&str) -> bool) -> Result<ShrinkReport, ShrinkError> {
    shrink_with(gcode, fails, ShrinkOptions::default())
}

/// Finds a small, shareable file for which `fails` is still true.
///
/// `fails` must give the same answer every time for the same text, for example "this checker
/// still reports finding X". Make it as narrow as the bug: a loose check shrinks to a different bug.
pub fn shrink_with(
    gcode: &str,
    fails: impl Fn(&str) -> bool,
    options: ShrinkOptions,
) -> Result<ShrinkReport, ShrinkError> {
    if !fails(gcode) {
        return Err(ShrinkError::OriginalDoesNotFail);
    }
    if !fails(gcode) {
        return Err(ShrinkError::UnstablePredicate);
    }
    let clean = sanitize_metadata(gcode);
    if !fails(&clean) {
        return Err(ShrinkError::OnlyFailsWithPrivateText);
    }
    let lines: Vec<&str> = clean.lines().collect();
    let mut search = Search::new(lines, fails, 3, options.max_predicate_calls);

    let object =
        |l: &str| l.starts_with("EXCLUDE_OBJECT_START") || l.starts_with("; printing object ");
    let guarded = |l: &str| is_anchor(l) || sets_state(l);
    search.reduce(search.sections(
        |l| l.trim_start_matches([';', ' ']) == "LAYER_CHANGE",
        guarded,
    ));
    search.reduce(search.sections(object, guarded));
    search.reduce(search.sections(|l| l.starts_with(";TYPE:"), guarded));
    // Single lines last, now including head swaps and heat that nothing depends on any more.
    // Removing one line can free another, so repeat until a full pass removes nothing.
    let mut one_minimal = false;
    while search.calls < search.limit {
        let singles = search.sections(|_| true, is_anchor);
        if !search.reduce(singles) {
            one_minimal = search.calls < search.limit;
            break;
        }
    }
    let shrunk = std::mem::take(&mut search.text);
    let shrunk_fails = (search.fails)(&shrunk);
    if !shrunk_fails {
        return Err(ShrinkError::UnstablePredicate);
    }
    if shrunk.len() >= gcode.len() {
        return Err(ShrinkError::NothingToRemove);
    }
    Ok(ShrinkReport {
        schema: "drawplate.bug-shrinker/v1",
        original_bytes: gcode.len(),
        shrunk_bytes: shrunk.len(),
        original_lines: gcode.lines().count(),
        shrunk_lines: shrunk.lines().count(),
        compression_ratio: gcode.len() as f64 / shrunk.len().max(1) as f64,
        predicate_calls: search.calls + 1,
        original_fails: true,
        shrunk_fails,
        one_minimal,
        gcode: shrunk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_text_is_dropped_and_moves_are_untouched() {
        let raw = "; generated by Snapmaker Orca 2.4.3 on 2026-12-23 at 17:47:28\n\
            ; thumbnail begin 48x48 868\n; iVBORw0KGgoAAAANSUhEUg==\n; thumbnail end\n\
            ; printer_notes = call Jane on 555 0100\n; filament_notes = 555 0100\n; printhost_apikey = 123456789\n\
            ; user_number = 5550100\n; jobcard = 5550100\n; outer_wall_speed = 200,500\n; filename_format = {input_filename_base}\n\
            ; post_process = /home/jane/run.sh\n; filament_settings_id = \"Jane's PLA\"\n\
            ; filament_type = PLA;PETG\n; nozzle_diameter = 0.4,0.6\n; printer_model = Jane's U1\n\
            EXCLUDE_OBJECT_DEFINE NAME=Janes_ring_id_0_copy_1 CENTER=135,135 POLYGON=[[1,2],[3,4]]\n\
            ; printing object Jane's ring id:0 copy 1\nEXCLUDE_OBJECT_START NAME=Janes_ring_id_0_copy_1\n\
            M117 Printing Jane's ring\nSET_X FILE=/home/jane/a.gcode SPEED=5\n\
            G1 X1.5 Y2 E.05 ; Jane's wall\nM104 S200 T1\n;TYPE:Janes wall\n";
        let clean = sanitize_metadata(raw);
        assert!(!clean.to_lowercase().contains("jane"), "{clean}");
        for gone in [
            "/home", "iVBOR", "POLYGON", "CENTER", "17:47", "555", "123456",
        ] {
            assert!(!clean.contains(gone), "{gone}: {clean}");
        }
        for kept in [
            "; generated by Snapmaker Orca 2.4.3\n",
            "; filament_type = PLA;PETG\n",
            "; nozzle_diameter = 0.4,0.6\n",
            "EXCLUDE_OBJECT_START NAME=object_0_1\n",
            "; outer_wall_speed = 200,500\n",
            "; printing object object_0_1 id:0 copy 1\n",
            "SET_X SPEED=5\n",
            "G1 X1.5 Y2 E.05\n",
            "M104 S200 T1\n",
            ";TYPE:Undefined\n",
        ] {
            assert!(clean.contains(kept), "{kept}: {clean}");
        }
        assert_eq!(
            sanitize_metadata(&clean),
            clean,
            "cleaning twice changes nothing"
        );
    }

    #[test]
    fn a_cut_may_not_move_work_to_another_head_or_heat() {
        let gcode = "G28\nG90\nM83\nT0\nM104 T0 S200\nM104 T1 S240\nG1 X1 Y1 E1\nT1\nG1 X9 Y9 E1\n";
        let report = shrink(gcode, |g| g.contains("X9 Y9")).unwrap();
        // The bug line needs homing, modes, its own head and that head's heat. Nothing from T0.
        assert_eq!(report.gcode, "G28\nM83\nM104 T1 S240\nT1\nG1 X9 Y9 E1\n");
        assert!(report.one_minimal);
    }

    #[test]
    fn a_kept_move_still_starts_where_it_did() {
        let run = |g: &str, bug: &str| shrink(g, |t| t.contains(bug)).unwrap().gcode;
        // The line to X9 started at X5 Y5 on layer 2, at 50 mm/s, as an outer wall.
        let relative = "G28\nM83\n;LAYER_CHANGE\n;Z:0.2\nG1 Z0.2 F600\nG1 X1 Y1\n;LAYER_CHANGE\n;Z:0.4\n;TYPE:Outer wall\n\
            G1 Z0.4\nG1 X3 Y3 E1 F3000\nG1 X5 Y5 E1\nG1 X9 Y5 E1\nG1 X20 Y20 E1\n";
        assert_eq!(
            run(relative, "X9 Y5 E1"),
            "G28\nM83\n;LAYER_CHANGE\n;Z:0.4\n;TYPE:Outer wall\nG1 X5 Y5 Z0.4 F3000\nG1 X9 Y5 E1\n"
        );
        // With absolute extrusion the same cut must not turn 1 mm of filament into 3 mm.
        assert_eq!(
            run(
                "G28\nM82\nG1 X1 Y1 E1\nG1 X2 Y1 E2\nG1 X3 Y1 E3\nG1 X4 Y1 E4\n",
                "X3 Y1"
            ),
            "G28\nG1 X2 Y1\nG92 E2\nG1 X3 Y1 E3\n"
        );
        // A relative hop needs its base height.
        assert_eq!(
            run("G28\nG1 X1 Y1 Z7.5\nG1 X2 Y2\nG91\nG1 Z1.5\nG90\n", "Z1.5"),
            "G28\nG91\nG90\nG1 X2 Y2 Z7.5\nG91\nG1 Z1.5\n"
        );
    }

    #[test]
    fn refuses_instead_of_guessing() {
        assert_eq!(
            shrink("G1 X1\n", |_| false),
            Err(ShrinkError::OriginalDoesNotFail)
        );
        assert_eq!(
            shrink("; owner = Jane\nG1 X1\n", |g| g.contains("Jane")),
            Err(ShrinkError::OnlyFailsWithPrivateText)
        );
        let flips = std::cell::Cell::new(false);
        assert_eq!(
            shrink("G1 X1\n", |_| !flips.replace(true)),
            Err(ShrinkError::UnstablePredicate)
        );
        assert_eq!(
            shrink("G1 X1\n", |g| g.contains("G1 X1")),
            Err(ShrinkError::NothingToRemove)
        );
    }

    #[test]
    fn the_call_limit_is_respected_and_reported() {
        let gcode: String = (0..500).map(|i| format!("G1 X{i} Y{i}\n")).collect();
        let calls = std::cell::Cell::new(0);
        let fails = |g: &str| {
            calls.set(calls.get() + 1);
            g.lines().count() >= 100
        };
        let report = shrink_with(
            &gcode,
            fails,
            ShrinkOptions {
                max_predicate_calls: 20,
            },
        )
        .unwrap();
        assert!(!report.one_minimal && report.shrunk_fails);
        assert_eq!(calls.get(), report.predicate_calls);
        assert!(calls.get() <= 21);
    }
}
