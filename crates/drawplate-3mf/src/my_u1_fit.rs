//! "Will it run on *my* U1?" Checks one sliced file against one machine's measured head offsets,
//! axis travel and installed nozzles.
//!
//! The firmware adds the active head's X/Y offset to every commanded position, then refuses a
//! move that leaves the axis travel. Two healthy-looking printers can therefore disagree about
//! the same file: <https://github.com/Snapmaker/OrcaSlicer/issues/1143>.
//!
//! Nothing here is guessed. An offset, limit or nozzle nobody supplied stays unknown, and an
//! unknown never turns into a pass.

use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeMap;

/// The U1 carries four physical heads, T0 to T3.
pub const HEADS: usize = 4;
/// Matches the tolerance the firmware uses when it compares nozzle sizes.
const NOZZLE_EPS_MM: f64 = 0.001;
/// How far below the spool tag's first-layer temperature a file may start before it is mentioned.
/// The head check in `drawplate-u1-core` has the same number as `FIRST_LAYER_SLACK_C`.
const FIRST_LAYER_SLACK_C: f64 = 5.0;
/// Absorbs float noise only. The firmware itself refuses anything past the limit.
const REACH_EPS_MM: f64 = 1e-6;

// ---------------------------------------------------------------------------------------------
// Shared G-code walker. `asked_vs_got` and `bug_shrinker` read files through it too.
// ---------------------------------------------------------------------------------------------

/// One commanded move. Coordinates are what the file asks for, before any head offset.
#[derive(Debug, Clone, Default)]
pub(crate) struct Move {
    /// Lowest and highest X and Y the path touches, arcs included. `None` when the file has not
    /// said where the axis is.
    pub span: [Option<(f64, f64)>; 2],
    /// Net filament pushed, in millimetres. Negative on a retraction.
    pub e_mm: f64,
    /// XY path length when both ends are known.
    pub path_mm: Option<f64>,
    /// The line names X or Y, or is an arc.
    pub names_xy: bool,
    /// A relative or radius move from an unknown place. Its reach cannot be worked out.
    pub unresolved: bool,
}

impl Move {
    /// Filament goes down while the head travels, as opposed to an un-retraction in place.
    pub fn deposits(&self) -> bool {
        self.e_mm > 0.0 && self.names_xy && self.path_mm.is_none_or(|l| l > 0.0)
    }
}

pub(crate) enum Step<'a> {
    Move(Move),
    /// A `T<n>` line, with or without parameters: the only thing that swaps the active head.
    Tool,
    /// `word` is in the plain form, so `M0104` arrives as `M104`.
    Command {
        word: Cow<'a, str>,
        args: &'a str,
    },
    Comment(&'a str),
    Blank,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Frame {
    pub relative: bool,
    pub relative_e: bool,
    /// Added to absolute coordinates: `G92` plus `SET_GCODE_OFFSET`.
    pub origin: [f64; 3],
    /// The `SET_GCODE_OFFSET` part alone. A new offset replaces this part and leaves `G92` as it
    /// was, and homing leaves only this part.
    pub gcode_offset: [f64; 3],
}

/// Follows modal state line by line. X, Y and Z start unknown, and go unknown again after homing,
/// a head swap or a motion macro, so no reach is ever invented from an assumed start point.
#[derive(Clone)]
pub(crate) struct Walker {
    pub pos: [Option<f64>; 3],
    pub e_pos: f64,
    pub frame: Frame,
    saved: BTreeMap<String, Frame>,
    pub tool: Option<u32>,
    /// Zero-based print layer. `None` until the first layer marker. A plate printed object by
    /// object starts again at 0 with each object.
    pub layer: Option<u32>,
    /// Current object's first `;Z:` height, plus the previous `;Z:` to detect step-downs to the bed.
    first_z: Option<f64>,
    last_z: Option<f64>,
    pub feature: String,
    pub feed_mm_s: Option<f64>,
}

impl Default for Walker {
    fn default() -> Self {
        Self {
            pos: [None; 3],
            e_pos: 0.0,
            frame: Frame {
                relative: false,
                relative_e: false,
                origin: [0.0; 3],
                gcode_offset: [0.0; 3],
            },
            saved: BTreeMap::new(),
            tool: None,
            layer: None,
            first_z: None,
            last_z: None,
            feature: String::new(),
            feed_mm_s: None,
        }
    }
}

/// Reads `X12.5 Y-3` or `X12.5Y-3`. Stops at the first thing that is not a letter and a number.
pub(crate) fn words(args: &str) -> impl Iterator<Item = (u8, f64)> + '_ {
    let b = args.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while b.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        let key = b.get(i)?.to_ascii_uppercase();
        if !key.is_ascii_uppercase() {
            return None;
        }
        let start = i + 1;
        let mut end = start;
        while b
            .get(end)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'+'))
        {
            end += 1;
        }
        i = end;
        let value = args[start..end]
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())?;
        Some((key, value))
    })
}

pub(crate) fn word(args: &str, key: u8) -> Option<f64> {
    words(args).find(|&(k, _)| k == key).map(|(_, v)| v)
}

/// Drops the `N12` line number and `*71` checksum that hosts put around a command.
pub(crate) fn bare_command(code: &str) -> &str {
    let mut code = code.trim();
    if let Some((command, sum)) = code.rsplit_once('*')
        && !sum.is_empty()
        && sum.bytes().all(|b| b.is_ascii_digit())
    {
        code = command.trim_end();
    }
    // A macro such as `NOZZLE_CLEAN` has no digit after the N.
    let number = code.strip_prefix(['N', 'n']).map(str::trim_start);
    match number.filter(|n| n.starts_with(|c: char| c.is_ascii_digit())) {
        Some(rest) => rest
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start(),
        None => code,
    }
}

/// `G01` and `g1` are both `G1` to the firmware. Macro names are left as written.
fn plain_word(word: &str) -> Cow<'_, str> {
    let (Some(letter), Some(digits)) = (word.get(..1), word.get(1..)) else {
        return word.into();
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return word.into();
    }
    let short = digits.trim_start_matches('0');
    let short = if short.is_empty() { "0" } else { short };
    if short.len() == digits.len() && letter.as_bytes()[0].is_ascii_uppercase() {
        word.into()
    } else {
        format!("{}{short}", letter.to_ascii_uppercase()).into()
    }
}

/// Macros that never move the head. Any other extended command may, so X and Y go unknown.
fn holds_still(word: &str) -> bool {
    const QUIET: [&str; 8] = [
        "SET_",
        "EXCLUDE_OBJECT",
        "TIMELAPSE_",
        "DEFECT_DETECTION_DETECT",
        "SAVE_GCODE_STATE",
        "RESTORE_GCODE_STATE",
        "RESPOND",
        "SM_PRINT_PREEXTRUDE_FILAMENT",
    ];
    QUIET.iter().any(|q| word.starts_with(q)) && word != "DEFECT_DETECTION_DETECT_BED"
}

impl Walker {
    pub fn step<'a>(&mut self, line: &'a str) -> Step<'a> {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix(';') {
            let text = comment.trim_start();
            if text == "LAYER_CHANGE" {
                self.layer = Some(self.layer.map_or(0, |n| n + 1));
            } else if let Some(role) = text.strip_prefix("TYPE:") {
                self.feature = role.trim().to_owned();
            } else if let Some(z) = text
                .strip_prefix("Z:")
                .and_then(|z| z.trim().parse::<f64>().ok())
                .filter(|z| z.is_finite() && *z > 0.0)
                && let Some(layer) = &mut self.layer
            {
                // Stepping back down to the bed starts a new object with its own first-layer Z.
                let stepped_down_to_bed =
                    self.last_z.is_some_and(|prev| z + 1e-4 < prev && z <= 1.0);
                if stepped_down_to_bed {
                    self.first_z = Some(z);
                }
                let obj_first = *self.first_z.get_or_insert(z);
                if stepped_down_to_bed || (z - obj_first).abs() <= 1e-4 {
                    *layer = 0;
                }
                self.last_z = Some(z);
            }
            return Step::Comment(comment);
        }
        let code = bare_command(line.split(';').next().unwrap_or(""));
        if code.is_empty() {
            return Step::Blank;
        }
        // `G1X10` is legal, so a classic command ends after its digits rather than at a space.
        let b = code.as_bytes();
        let classic = b[0].is_ascii_alphabetic() && b.get(1).is_some_and(u8::is_ascii_digit);
        let split = if classic {
            1 + b[1..].iter().take_while(|c| c.is_ascii_digit()).count()
        } else {
            code.find(char::is_whitespace).unwrap_or(code.len())
        };
        let (word, args) = (&code[..split], code[split..].trim_start());
        self.command(plain_word(word), args)
    }

    fn command<'a>(&mut self, word: Cow<'a, str>, args: &'a str) -> Step<'a> {
        let upper = word.to_ascii_uppercase();
        match upper.as_str() {
            "G0" | "G1" | "G2" | "G3" => return Step::Move(self.travel(&upper, args)),
            "G90" => self.frame.relative = false,
            "G91" => self.frame.relative = true,
            "M82" => self.frame.relative_e = false,
            "M83" => self.frame.relative_e = true,
            "G92" => {
                for (key, value) in words(args) {
                    match key {
                        b'E' => self.e_pos = value,
                        b'X'..=b'Z' => {
                            let axis = (key - b'X') as usize;
                            if let Some(p) = self.pos[axis] {
                                self.frame.origin[axis] = p - value;
                            }
                        }
                        _ => {}
                    }
                }
            }
            "G28" => {
                let named: Vec<usize> = args
                    .split_whitespace()
                    .filter_map(|w| match w.as_bytes()[0].to_ascii_uppercase() {
                        k @ b'X'..=b'Z' => Some((k - b'X') as usize),
                        _ => None,
                    })
                    .collect();
                for (axis, pos) in self.pos.iter_mut().enumerate() {
                    if named.is_empty() || named.contains(&axis) {
                        *pos = None;
                        self.frame.origin[axis] = self.frame.gcode_offset[axis];
                    }
                }
            }
            "SAVE_GCODE_STATE" => {
                self.saved.insert(
                    param(args, "NAME").unwrap_or("default").to_owned(),
                    self.frame,
                );
            }
            "RESTORE_GCODE_STATE" => {
                if let Some(frame) = self.saved.get(param(args, "NAME").unwrap_or("default")) {
                    self.frame = *frame;
                }
            }
            "SET_GCODE_OFFSET" => {
                let num = |k: &str| {
                    param(args, k)
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite())
                };
                let moves = num("MOVE").is_some_and(|v| v != 0.0);
                for (axis, key) in ["X", "Y", "Z"].into_iter().enumerate() {
                    let change = num(key)
                        .map(|v| v - self.frame.gcode_offset[axis])
                        .or_else(|| num(&format!("{key}_ADJUST")));
                    let Some(change) = change else { continue };
                    self.frame.origin[axis] += change;
                    self.frame.gcode_offset[axis] += change;
                    // Without `MOVE=1` the head stays put until the next move.
                    if moves && let Some(p) = &mut self.pos[axis] {
                        *p += change;
                    }
                }
            }
            _ => {
                // The firmware's `T<n>` macros take parameters, so `T1 A0` swaps the head too.
                if upper.starts_with('T')
                    && upper.len() > 1
                    && let Ok(tool) = upper[1..].parse::<u32>()
                {
                    self.tool = Some(tool);
                    self.pos[0] = None;
                    self.pos[1] = None;
                    return Step::Tool;
                }
                let classic = upper.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
                if !classic && !holds_still(&upper) {
                    self.pos = [None; 3];
                }
            }
        }
        Step::Command { word, args }
    }

    fn travel(&mut self, word: &str, args: &str) -> Move {
        let arc = matches!(word, "G2" | "G3");
        let from = self.pos;
        let mut out = Move {
            names_xy: arc,
            ..Move::default()
        };
        let mut ij = [0.0; 2];
        let mut turns = 0u32;
        let mut radius_form = false;
        for (key, value) in words(args) {
            match key {
                b'X'..=b'Z' => {
                    let axis = (key - b'X') as usize;
                    self.pos[axis] = if self.frame.relative {
                        self.pos[axis].map(|p| p + value)
                    } else {
                        Some(value + self.frame.origin[axis])
                    };
                    if axis < 2 {
                        out.names_xy = true;
                        out.unresolved |= self.pos[axis].is_none();
                    }
                }
                b'E' => {
                    // `G91` makes E relative as well, whatever `M82` said.
                    if self.frame.relative || self.frame.relative_e {
                        out.e_mm = value;
                        self.e_pos += value;
                    } else {
                        out.e_mm = value - self.e_pos;
                        self.e_pos = value;
                    }
                }
                b'F' if value > 0.0 => self.feed_mm_s = Some(value / 60.0),
                b'I' => ij[0] = value,
                b'J' => ij[1] = value,
                b'P' if arc => turns = value.max(0.0) as u32,
                b'R' if arc => radius_form = true,
                _ => {}
            }
        }
        for axis in 0..2 {
            out.span[axis] = match (from[axis], self.pos[axis]) {
                (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
                (None, Some(b)) => Some((b, b)),
                _ => None,
            };
        }
        if let ([Some(x0), Some(y0), _], [Some(x1), Some(y1), _]) = (from, self.pos) {
            out.path_mm = Some((x1 - x0).hypot(y1 - y0));
            if arc && !radius_form {
                let sweep = arc_sweep([x0, y0], [x1, y1], ij, word == "G2", turns);
                out.span = [Some(sweep.x), Some(sweep.y)];
                out.path_mm = Some(sweep.length);
            }
            out.unresolved |= radius_form;
        } else {
            out.unresolved |= arc;
        }
        out
    }
}

struct Sweep {
    x: (f64, f64),
    y: (f64, f64),
    length: f64,
}

/// Bounding box and length of an arc given its centre offset. Equal ends mean a full turn.
fn arc_sweep(a: [f64; 2], b: [f64; 2], ij: [f64; 2], clockwise: bool, turns: u32) -> Sweep {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let c = [a[0] + ij[0], a[1] + ij[1]];
    let r = ij[0].hypot(ij[1]);
    let start = (a[1] - c[1]).atan2(a[0] - c[0]);
    let end = (b[1] - c[1]).atan2(b[0] - c[0]);
    let dir = if clockwise { -1.0 } else { 1.0 };
    let mut angle = ((end - start) * dir).rem_euclid(TAU);
    if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-9 {
        angle = TAU;
    }
    let full = angle
        + if turns > 1 {
            TAU * f64::from(turns - 1)
        } else {
            0.0
        };
    let mut x = (a[0].min(b[0]), a[0].max(b[0]));
    let mut y = (a[1].min(b[1]), a[1].max(b[1]));
    for quarter in 0..4 {
        let at = f64::from(quarter) * FRAC_PI_2;
        if ((at - start) * dir).rem_euclid(TAU) <= full {
            let p = [c[0] + r * at.cos(), c[1] + r * at.sin()];
            x = (x.0.min(p[0]), x.1.max(p[0]));
            y = (y.0.min(p[1]), y.1.max(p[1]));
        }
    }
    Sweep {
        x,
        y,
        length: r * full,
    }
}

/// `KEY=value` from an extended command. Quotes are removed.
pub(crate) fn param<'a>(args: &'a str, key: &str) -> Option<&'a str> {
    args.split_whitespace().find_map(|w| {
        let (k, v) = w.split_once('=')?;
        k.eq_ignore_ascii_case(key).then(|| v.trim_matches('"'))
    })
}

/// The `; key = value` settings lines of a sliced file. The first mention wins.
pub(crate) fn config_lines(gcode: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in gcode.lines() {
        let Some((key, value)) = line.strip_prefix(';').and_then(|l| l.split_once(" = ")) else {
            // `; key =` with nothing after it is a setting left empty.
            if let Some(key) = line
                .strip_prefix(';')
                .and_then(|l| l.trim_end().strip_suffix(" ="))
                && is_key(key.trim())
            {
                out.entry(key.trim().to_owned()).or_default();
            }
            continue;
        };
        if is_key(key.trim()) {
            out.entry(key.trim().to_owned())
                .or_insert_with(|| value.trim().to_owned());
        }
    }
    out
}

/// The entries of a settings list. Slicers part them with `;` or `,`. Neither one parts inside
/// quotes, which are dropped.
fn list_items(value: &str) -> Vec<String> {
    let mut quoted = false;
    value
        .split(|c: char| {
            quoted ^= c == '"';
            !quoted && matches!(c, ';' | ',')
        })
        .map(|s| s.trim().trim_matches('"').to_owned())
        .collect()
}

fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

// ---------------------------------------------------------------------------------------------
// What the file asks for
// ---------------------------------------------------------------------------------------------

/// The furthest point one head is sent to on one side, and the line that sends it there.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extreme {
    pub commanded_mm: f64,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolReach {
    pub min_x: Option<Extreme>,
    pub max_x: Option<Extreme>,
    pub min_y: Option<Extreme>,
    pub max_y: Option<Extreme>,
    /// The head puts filament down somewhere in the file.
    pub extrudes: bool,
    /// Hottest nozzle setting this head puts filament down with on the first layer.
    pub first_layer_temp_c: Option<f64>,
}

/// Everything the machine check needs from a sliced file.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMotion {
    /// Keyed by the tool number the file uses.
    pub tools: BTreeMap<u32, ToolReach>,
    /// One size per file tool, or one size for all of them.
    pub nozzles_mm: Vec<f64>,
    /// One material name per file tool, as the file declares it.
    pub materials: Vec<String>,
    pub printer_model: Option<String>,
    /// X/Y moves made before the file picks a head.
    pub moves_without_head: usize,
    /// Relative or radius moves whose end point the file does not pin down.
    pub unresolved_moves: usize,
}

impl FileMotion {
    pub fn from_gcode(gcode: &str) -> Self {
        let mut walker = Walker::default();
        let mut out = Self::default();
        let mut nozzle_c: BTreeMap<u32, f64> = BTreeMap::new();
        for (index, line) in gcode.lines().enumerate() {
            let step = match walker.step(line) {
                Step::Move(step) => step,
                Step::Command { word: w, args } if matches!(w.as_ref(), "M104" | "M109") => {
                    let tool = word(args, b'T').map(|t| t as u32).or(walker.tool);
                    if let (Some(tool), Some(target)) = (tool, word(args, b'S')) {
                        nozzle_c.insert(tool, target);
                    }
                    continue;
                }
                _ => continue,
            };
            if !step.names_xy {
                continue;
            }
            out.unresolved_moves += usize::from(step.unresolved);
            let Some(tool) = walker.tool else {
                out.moves_without_head += 1;
                continue;
            };
            let reach = out.tools.entry(tool).or_default();
            reach.extrudes |= step.deposits();
            if step.deposits()
                && walker.layer == Some(0)
                && let Some(&target) = nozzle_c.get(&tool).filter(|&&c| c > 0.0)
            {
                let hottest = reach.first_layer_temp_c.get_or_insert(target);
                *hottest = hottest.max(target);
            }
            let sides = [
                (step.span[0], &mut reach.min_x, &mut reach.max_x),
                (step.span[1], &mut reach.min_y, &mut reach.max_y),
            ];
            for (span, min, max) in sides {
                let Some((lo, hi)) = span else { continue };
                let at = |commanded_mm| Extreme {
                    commanded_mm,
                    line: index + 1,
                    text: line.trim().chars().take(96).collect(),
                };
                if min.as_ref().is_none_or(|m| lo < m.commanded_mm) {
                    *min = Some(at(lo));
                }
                if max.as_ref().is_none_or(|m| hi > m.commanded_mm) {
                    *max = Some(at(hi));
                }
            }
        }
        let config = config_lines(gcode);
        out.nozzles_mm = config
            .get("nozzle_diameter")
            .and_then(|v| {
                v.split([',', ';'])
                    .map(|s| {
                        s.trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite() && *n > 0.0)
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .unwrap_or_default();
        out.materials = config
            .get("filament_type")
            .map(|v| list_items(v))
            .unwrap_or_default();
        out.printer_model = config
            .get("printer_model")
            .filter(|m| !m.is_empty())
            .cloned();
        out
    }

    fn nozzle(&self, tool: u32) -> Option<f64> {
        match self.nozzles_mm.as_slice() {
            [one] => Some(*one),
            many => many.get(tool as usize).copied(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What the machine can do
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadProfile {
    pub offset_x_mm: Option<f64>,
    pub offset_y_mm: Option<f64>,
    pub nozzle_mm: Option<f64>,
    /// First-layer temperature on the RFID tag of the spool loaded here.
    pub rfid_first_layer_c: Option<f64>,
}

/// How far the axis can travel, which is wider than the printable bed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AxisTravel {
    pub min_mm: Option<f64>,
    pub max_mm: Option<f64>,
}

/// One particular U1. Leave out what you have not read from the machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineProfile {
    pub heads: [HeadProfile; HEADS],
    pub travel_x: AxisTravel,
    pub travel_y: AxisTravel,
    pub firmware: Option<String>,
    /// File tool number to physical head for *this* job. Empty means T0 goes to head T0, and so on.
    pub tool_to_head: Vec<u32>,
    /// The table the printer reported. It belongs to whatever job is loaded there now, so it is
    /// never applied by itself. A used tool that it moves elsewhere is reported as unknown until
    /// `tool_to_head` is set.
    pub loaded_job_map: Vec<u32>,
}

impl MachineProfile {
    /// Reads the JSON a U1 returns from `GET /printer/objects/query`. This only parses; it never
    /// contacts a printer.
    ///
    /// The firmware reports `[0, 0, 0]` for all four heads while no calibration is loaded, so an
    /// all-zero set counts as missing rather than as a perfectly aligned machine.
    pub fn from_moonraker_status(json: &Value) -> Self {
        let root = json.get("result").unwrap_or(json);
        let status = root.get("status").unwrap_or(root);
        let mut out = Self::default();
        let number = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|n| n.is_finite());
        for (index, head) in out.heads.iter_mut().enumerate() {
            // The reader gives "NONE" and zeros for a channel without a tagged spool.
            head.rfid_first_layer_c = status
                .pointer(&format!("/filament_detect/info/{index}"))
                .filter(|tag| tag["CARD_TYPE"] == "M1")
                .and_then(|tag| number(tag.get("FIRST_LAYER_TEMP")))
                .filter(|c| *c > 0.0);
            let key = if index == 0 {
                "extruder".to_owned()
            } else {
                format!("extruder{index}")
            };
            let Some(extruder) = status.get(&key) else {
                continue;
            };
            let offset = extruder.get("extruder_offset");
            head.offset_x_mm = number(offset.and_then(|o| o.get(0)));
            head.offset_y_mm = number(offset.and_then(|o| o.get(1)));
            head.nozzle_mm = number(extruder.get("nozzle_diameter")).filter(|n| *n > 0.0);
        }
        if out
            .heads
            .iter()
            .all(|h| h.offset_x_mm == Some(0.0) && h.offset_y_mm == Some(0.0))
        {
            for head in &mut out.heads {
                head.offset_x_mm = None;
                head.offset_y_mm = None;
            }
        }
        let limit = |name: &str, axis: usize| {
            number(
                status
                    .get("toolhead")
                    .and_then(|t| t.get(name))
                    .and_then(|a| a.get(axis)),
            )
        };
        out.travel_x = AxisTravel {
            min_mm: limit("axis_minimum", 0),
            max_mm: limit("axis_maximum", 0),
        };
        out.travel_y = AxisTravel {
            min_mm: limit("axis_minimum", 1),
            max_mm: limit("axis_maximum", 1),
        };
        if let Some(map) = status
            .pointer("/print_task_config/extruder_map_table")
            .and_then(Value::as_array)
        {
            out.loaded_job_map = map
                .iter()
                .map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default();
        }
        out
    }

    fn head_for(&self, tool: u32) -> Option<usize> {
        let head = match self.tool_to_head.as_slice() {
            [] if self
                .loaded_job_map
                .get(tool as usize)
                .is_some_and(|h| *h != tool)
                && tool < HEADS as u32 =>
            {
                return None;
            }
            [] => tool,
            map => *map.get(tool as usize)?,
        };
        (head < HEADS as u32).then_some(head as usize)
    }

    /// Largest minus smallest offset. Only meaningful once all four heads are known.
    fn spread(&self, pick: impl Fn(&HeadProfile) -> Option<f64>) -> Option<f64> {
        let all: Vec<f64> = self.heads.iter().map(pick).collect::<Option<_>>()?;
        let (lo, hi) = all
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        Some(hi - lo)
    }
}

// ---------------------------------------------------------------------------------------------
// The verdict
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FitVerdict {
    /// Every X/Y position and nozzle that this check covers fits this machine.
    Pass,
    /// At least one move or nozzle definitely does not fit.
    Fail,
    /// No definite failure, but an offset, travel limit or nozzle is missing.
    UnknownMachineProfile,
    /// The machine is known, but the file leaves some head or position open.
    UnknownFileMotion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SideStatus {
    InReach,
    OutOfReach,
    Unknown,
}

/// One head against one end of one axis.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SideCheck {
    pub side: &'static str,
    pub status: SideStatus,
    pub commanded_mm: f64,
    pub offset_mm: Option<f64>,
    /// Commanded position plus this head's offset: where the machine is really sent.
    pub shifted_mm: Option<f64>,
    pub limit_mm: Option<f64>,
    /// Space left before the limit. Negative means past it.
    pub margin_mm: Option<f64>,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadFit {
    pub file_tool: u32,
    pub head: Option<usize>,
    pub extrudes: bool,
    pub sides: Vec<SideCheck>,
    pub file_nozzle_mm: Option<f64>,
    pub installed_nozzle_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitFinding {
    pub code: &'static str,
    /// `true` when the finding on its own makes the verdict `FAIL`.
    pub blocks: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MyU1Report {
    pub schema: &'static str,
    pub verdict: FitVerdict,
    pub heads: Vec<HeadFit>,
    pub findings: Vec<FitFinding>,
    /// Statistics only. The verdict comes from each head's own offset.
    pub offset_spread_x_mm: Option<f64>,
    pub offset_spread_y_mm: Option<f64>,
}

impl MyU1Report {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("plain data always serializes")
    }
}

/// Convenience wrapper over [`FileMotion::from_gcode`] and [`check_my_u1`].
pub fn check_gcode_on_my_u1(gcode: &str, machine: &MachineProfile) -> MyU1Report {
    check_my_u1(&FileMotion::from_gcode(gcode), machine)
}

pub fn check_my_u1(file: &FileMotion, machine: &MachineProfile) -> MyU1Report {
    let mut findings = Vec::new();
    let mut machine_unknown = false;
    let mut file_unknown =
        file.unresolved_moves > 0 || file.moves_without_head > 0 || file.tools.is_empty();
    let mut add = |code, blocks, message: String| {
        findings.push(FitFinding {
            code,
            blocks,
            message,
        })
    };

    if let Some(model) = &file.printer_model
        && !crate::sliced::is_u1(model)
    {
        add(
            "WRONG_PRINTER",
            true,
            format!("This file was sliced for \"{model}\", not a Snapmaker U1."),
        );
    }
    let mut heads = Vec::new();
    for (&tool, reach) in &file.tools {
        let head = machine.head_for(tool);
        let profile = head.map(|h| machine.heads[h]).unwrap_or_default();
        if head.is_none() {
            machine_unknown = true;
            add(
                "UNMAPPED_TOOL",
                false,
                format!(
                    "It is not clear which head will print T{tool}. Set the tool map for this job. The printer's own table \
                 may still belong to the last job."
                ),
            );
        }
        let mut sides = Vec::new();
        for (side, axis, extreme, offset, limit, low) in [
            (
                "minX",
                "X",
                &reach.min_x,
                profile.offset_x_mm,
                machine.travel_x.min_mm,
                true,
            ),
            (
                "maxX",
                "X",
                &reach.max_x,
                profile.offset_x_mm,
                machine.travel_x.max_mm,
                false,
            ),
            (
                "minY",
                "Y",
                &reach.min_y,
                profile.offset_y_mm,
                machine.travel_y.min_mm,
                true,
            ),
            (
                "maxY",
                "Y",
                &reach.max_y,
                profile.offset_y_mm,
                machine.travel_y.max_mm,
                false,
            ),
        ] {
            let Some(extreme) = extreme else { continue };
            let shifted = offset.map(|o| extreme.commanded_mm + o);
            let margin = shifted
                .zip(limit)
                .map(|(s, l)| if low { s - l } else { l - s });
            let status = match margin {
                None => SideStatus::Unknown,
                Some(m) if m < -REACH_EPS_MM => SideStatus::OutOfReach,
                Some(_) => SideStatus::InReach,
            };
            machine_unknown |= status == SideStatus::Unknown;
            if let (SideStatus::OutOfReach, Some(h), Some(s), Some(l), Some(o)) =
                (status, head, shifted, limit, offset)
            {
                add(
                    "MOVE_OUT_OF_REACH",
                    true,
                    format!(
                        "Head T{h}: line {} sends {axis} to {:.3} mm. This head sits {o:+.3} mm off centre, so the machine \
                     is sent to {s:.3} mm, past its {l:.3} mm limit by {:.3} mm. Line: {}",
                        extreme.line,
                        extreme.commanded_mm,
                        (s - l).abs(),
                        extreme.text,
                    ),
                );
            }
            sides.push(SideCheck {
                side,
                status,
                commanded_mm: extreme.commanded_mm,
                offset_mm: offset,
                shifted_mm: shifted,
                limit_mm: limit,
                margin_mm: margin,
                line: extreme.line,
                text: extreme.text.clone(),
            });
        }
        let wanted = file.nozzle(tool);
        if reach.extrudes {
            match (wanted, profile.nozzle_mm) {
                (Some(w), Some(got)) if (w - got).abs() > NOZZLE_EPS_MM => add(
                    "NOZZLE_MISMATCH",
                    true,
                    format!(
                        "T{tool} was sliced for a {w} mm nozzle, but head T{} has a {got} mm nozzle.",
                        head.unwrap_or_default(),
                    ),
                ),
                (Some(_), Some(_)) => {}
                (None, _) => file_unknown = true,
                (_, None) => machine_unknown = true,
            }
        }
        heads.push(HeadFit {
            file_tool: tool,
            head,
            extrudes: reach.extrudes,
            sides,
            file_nozzle_mm: wanted,
            installed_nozzle_mm: profile.nozzle_mm,
        });
    }

    // One head holds one spool, so two materials cannot take turns on it.
    for head in 0..HEADS {
        let mut printing = heads
            .iter()
            .filter(|h| h.extrudes && h.head == Some(head))
            .filter_map(|h| {
                Some((
                    h.file_tool,
                    file.materials
                        .get(h.file_tool as usize)
                        .filter(|m| !m.is_empty())?,
                ))
            });
        let Some((first_tool, first)) = printing.next() else {
            continue;
        };
        if let Some((tool, other)) = printing.find(|(_, other)| !other.eq_ignore_ascii_case(first))
        {
            findings.push(FitFinding {
                code: "MIXED_MATERIALS_ON_ONE_HEAD",
                blocks: true,
                message: format!(
                    "Head {} is set to print both {first} (file tool T{first_tool}) and {other} (file tool T{tool}). \
                     A head holds one spool, so give each material its own head.",
                    head + 1,
                ),
            });
        }
    }

    // u1-klipper #30 and #35: firmware 2.1.0 compares every used head with the first size in the
    // file's list, so a correct mixed-nozzle job can still be refused at the start.
    if file.nozzles_mm.len() > 1 && !findings.iter().any(|f| f.code == "NOZZLE_MISMATCH") {
        let first = file.nozzles_mm[0];
        let odd: Vec<String> = heads
            .iter()
            .filter(|h| {
                h.extrudes
                    && h.installed_nozzle_mm
                        .is_some_and(|n| (n - first).abs() > NOZZLE_EPS_MM)
            })
            .filter_map(|h| h.head.map(|n| format!("T{n}")))
            .collect();
        if !odd.is_empty() {
            findings.push(FitFinding {
                code: "FIRMWARE_MAY_REFUSE_MIXED_NOZZLES",
                blocks: false,
                message: format!(
                    "The nozzles match this file. Firmware 2.1.0 is reported to compare every head with the first size \
                     listed ({first} mm), so it may still refuse {} with error 14 (u1-klipper #30, #35). {}",
                    odd.join(", "),
                    machine.firmware.as_ref().map_or("This machine's firmware version was not given.".to_owned(),
                        |v| format!("This machine reports firmware {v}.")),
                ),
            });
        }
    }
    let verdict = if findings.iter().any(|f| f.blocks) {
        FitVerdict::Fail
    } else if machine_unknown {
        FitVerdict::UnknownMachineProfile
    } else if file_unknown {
        FitVerdict::UnknownFileMotion
    } else {
        FitVerdict::Pass
    };
    if verdict == FitVerdict::UnknownMachineProfile {
        findings.push(FitFinding {
            code: "UNKNOWN_MACHINE_PROFILE",
            blocks: false,
            message: "No answer for this machine yet: read its head offsets, axis travel and nozzle sizes first. \
                      If all four offsets read zero, the head calibration is not loaded."
                .into(),
        });
    }
    // Advice, and last in the list: a cool first layer still fits the machine.
    for (tool, reach) in &file.tools {
        let tag = machine
            .head_for(*tool)
            .and_then(|head| Some((head, machine.heads[head].rfid_first_layer_c?)));
        if let (Some((head, tag_c)), Some(file_c)) = (tag, reach.first_layer_temp_c)
            && file_c + FIRST_LAYER_SLACK_C < tag_c
        {
            findings.push(FitFinding {
                code: "RFID_FIRST_LAYER_TEMP_UNDERSHOOT",
                blocks: false,
                message: format!(
                    "Head {}: the file prints the first layer at {file_c:.0} C (file tool T{tool}), but the spool's tag \
                     asks for {tag_c:.0} C. The first layer may not stick.",
                    head + 1,
                ),
            });
        }
    }
    MyU1Report {
        schema: "drawplate.my-u1-fit/v1",
        verdict,
        heads,
        findings,
        offset_spread_x_mm: machine.spread(|h| h.offset_x_mm),
        offset_spread_y_mm: machine.spread(|h| h.offset_y_mm),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moves(gcode: &str) -> Vec<(Option<u32>, Move)> {
        let mut walker = Walker::default();
        gcode
            .lines()
            .filter_map(|l| match walker.step(l) {
                Step::Move(m) => Some((walker.tool, m)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn position_stays_unknown_until_the_file_states_it() {
        let got = moves("T0\nG1 X10 F600\nG1 Y20 E1\nG28\nG91\nG1 X-5\n");
        assert_eq!(got[0].1.span, [Some((10.0, 10.0)), None]);
        assert_eq!(got[1].1.span, [Some((10.0, 10.0)), Some((20.0, 20.0))]);
        assert!(got[2].1.unresolved && got[2].1.span[0].is_none());
    }

    #[test]
    fn a_swap_or_motion_macro_forgets_xy_but_a_setting_does_not() {
        for (line, kept) in [
            ("T1", false),
            ("MOVE_TO_DISCARD_FILAMENT_POSITION", false),
            ("SET_VELOCITY_LIMIT ACCEL=2000", true),
            ("M104 S0 T1", true),
            ("G92 E0", true),
        ] {
            let got = moves(&format!("T0\nG1 X10 Y10\n{line}\nG1 X20\n"));
            assert_eq!(got[1].1.path_mm.is_some(), kept, "{line}");
        }
        // Heating a head is not a swap.
        assert_eq!(moves("T0\nM104 T3 S200\nG1 X1 Y1\n")[0].0, Some(0));
    }

    #[test]
    fn relative_absolute_and_reset_extrusion_agree() {
        let e = |g: &str| moves(g).iter().map(|(_, m)| m.e_mm).collect::<Vec<_>>();
        assert_eq!(e("M83\nG1 X1 Y1 E2\nG1 X2 E3\n"), [2.0, 3.0]);
        assert_eq!(
            e("M82\nG1 X1 Y1 E2\nG1 X2 E5\nG92 E0\nG1 X3 E1\n"),
            [2.0, 3.0, 1.0]
        );
    }

    #[test]
    fn arcs_reach_past_their_end_points() {
        // Half circle from (10,0) to (-10,0) around the origin, counter-clockwise: tops out at Y10.
        let up = &moves("G1 X10 Y0\nG3 X-10 Y0 I-10 J0 E1\n")[1].1;
        assert!((up.span[1].unwrap().1 - 10.0).abs() < 1e-9 && up.span[1].unwrap().0.abs() < 1e-9);
        assert!((up.path_mm.unwrap() - 10.0 * std::f64::consts::PI).abs() < 1e-9);
        let down = &moves("G1 X10 Y0\nG2 X-10 Y0 I-10 J0 E1\n")[1].1;
        assert!((down.span[1].unwrap().0 + 10.0).abs() < 1e-9);
        // The U1 lifts on a full turn that names no X or Y at all.
        let lift = &moves("G1 X100 Y100\nG3 Z1 I-1 J0 P1 F30000\n")[1].1;
        assert!((lift.span[0].unwrap().0 - 98.0).abs() < 1e-9);
        assert!(moves("G1 X1 Y1\nG2 X5 Y5 R9\n")[1].1.unresolved);
    }

    #[test]
    fn saved_state_and_gcode_offsets_are_followed() {
        let got = moves("SAVE_GCODE_STATE NAME=a\nG91\nRESTORE_GCODE_STATE NAME=a\nG1 X5 Y5\n");
        assert_eq!(got[0].1.span[0], Some((5.0, 5.0)));
        let got = moves("SET_GCODE_OFFSET X=2\nG1 X5 Y5\nG92 X0\nG1 X1\n");
        assert_eq!(got[0].1.span[0], Some((7.0, 7.0)));
        assert_eq!(got[1].1.span[0], Some((7.0, 8.0)));
    }

    /// E08: a new offset replaced what `G92` had set, and homing kept it.
    #[test]
    fn an_offset_is_added_to_g92_and_homing_drops_only_g92() {
        let last = |g: &str| moves(g).pop().unwrap().1.span[0].unwrap().1;
        // G92 puts zero at 100. The offset then moves that by 2, and by 1 more.
        let shifted = "G1 X100 Y5\nG92 X0\nSET_GCODE_OFFSET X=2\n";
        assert_eq!(last(&format!("{shifted}G1 X1\n")), 103.0);
        assert_eq!(
            last(&format!("{shifted}SET_GCODE_OFFSET X_ADJUST=1\nG1 X1\n")),
            104.0
        );
        // The same offset twice is no change.
        assert_eq!(
            last(&format!("{shifted}SET_GCODE_OFFSET X=2\nG1 X1\n")),
            103.0
        );
        assert_eq!(last(&format!("{shifted}G28\nG1 X1\n")), 3.0);
        // The head itself moves only with MOVE=1.
        for (extra, at) in [("", 105.0), (" MOVE=0", 105.0), (" MOVE=1", 107.0)] {
            let g = format!("G1 X100 Y5\nSET_GCODE_OFFSET X=2{extra}\nG91\nG1 X5\n");
            assert_eq!(last(&g), at, "{extra}");
        }
    }

    /// E08: after `G91`, `E1` was read as a position, so a hop could look like a retraction.
    #[test]
    fn g91_makes_the_extruder_relative_too() {
        let e: Vec<f64> = moves("M82\nG1 X1 Y1 E5\nG91\nG1 X1 E1\nG1 X1 E1\nG90\nG1 X9 E8\n")
            .iter()
            .map(|(_, m)| m.e_mm)
            .collect();
        assert_eq!(e, [5.0, 1.0, 1.0, 1.0]);
    }

    /// E08: `T1 A0` was read as a setting, so the moves after it went to the wrong head.
    #[test]
    fn a_head_swap_may_carry_parameters() {
        for swap in ["T1", "T1 A0", "T01 A0", "N7 T1 A0*12"] {
            let got = moves(&format!("T0\nG1 X1 Y1\n{swap}\nG1 X5 Y5\n"));
            assert_eq!((got[0].0, got[1].0), (Some(0), Some(1)), "{swap}");
        }
        let got = moves("T0\nTIMELAPSE_START TYPE=0\nTUNE_ALL\nG1 X5 Y5\n");
        assert_eq!(got[0].0, Some(0));
    }

    #[test]
    fn material_lists_are_split_at_either_mark_outside_quotes() {
        let materials =
            |v: &str| FileMotion::from_gcode(&format!("; filament_type = {v}\n")).materials;
        assert_eq!(materials("PLA;PETG"), ["PLA", "PETG"]);
        assert_eq!(materials("PLA,PETG , TPU"), ["PLA", "PETG", "TPU"]);
        assert_eq!(
            materials("\"PLA, matte\";\"PETG;CF\""),
            ["PLA, matte", "PETG;CF"]
        );
    }

    /// ENGINE-P1-7: printed object by object, the second one has a first layer too.
    #[test]
    fn a_later_object_has_a_first_layer_temperature_of_its_own() {
        let layer = |z: f64| format!(";LAYER_CHANGE\n;Z:{z}\nG1 X50 Y50 F9000\nG1 X90 E2\n");
        let gcode = format!(
            "G28\nM83\nM104 S215 T0\nM104 S240 T1\nT0\n{}{}M104 S200 T0\n{}T1\n{}M104 S230 T1\n{}",
            layer(0.2),
            layer(0.4),
            layer(0.6),
            layer(0.2),
            layer(0.4),
        );
        let motion = FileMotion::from_gcode(&gcode);
        assert_eq!(motion.tools[&0].first_layer_temp_c, Some(215.0));
        assert_eq!(motion.tools[&1].first_layer_temp_c, Some(240.0));
    }

    /// Rule C: PLA started at 215 C on a spool whose tag asks for 230 C.
    #[test]
    fn a_first_layer_cooler_than_the_spool_tag_is_advice() {
        let file = |first: u32, tool: u32| {
            format!(
                "; printer_model = Snapmaker U1\n; nozzle_diameter = 0.4,0.4,0.4,0.4\nG28\nM83\n\
                 M104 S{first} T{tool}\nT{tool}\n;LAYER_CHANGE\nG1 X50 Y50 F9000\nG1 X90 E2\n\
                 ;LAYER_CHANGE\nM104 S200\nG1 X50 E2\n"
            )
        };
        let status = |card: &str| {
            let tag = |c: u32| serde_json::json!({"CARD_TYPE": card, "FIRST_LAYER_TEMP": c});
            let mut status = serde_json::json!({
                "toolhead": {"axis_minimum": [0, 0, 0, 0], "axis_maximum": [271, 335, 275, 0]},
                "filament_detect": {"info": [tag(255), tag(230), tag(0), tag(230)]},
            });
            for key in ["extruder", "extruder1", "extruder2", "extruder3"] {
                status[key] =
                    serde_json::json!({"extruder_offset": [0.1, 0.1, 0], "nozzle_diameter": 0.4});
            }
            MachineProfile::from_moonraker_status(&serde_json::json!({"status": status}))
        };
        let machine = status("M1");
        assert_eq!(
            machine.heads.map(|h| h.rfid_first_layer_c),
            [Some(255.0), Some(230.0), None, Some(230.0)]
        );
        let report = check_gcode_on_my_u1(&file(215, 1), &machine);
        assert_eq!(report.verdict, FitVerdict::Pass);
        let found = &report.findings[0];
        assert_eq!(found.code, "RFID_FIRST_LAYER_TEMP_UNDERSHOOT");
        assert!(!found.blocks);
        for part in ["Head 2", "215 C", "T1", "230 C"] {
            assert!(found.message.contains(part), "{}", found.message);
        }
        // Five degrees is allowed, and a cooler second layer is normal.
        for (first, tool) in [(225, 1), (230, 1), (200, 2)] {
            let report = check_gcode_on_my_u1(&file(first, tool), &machine);
            assert!(report.findings.is_empty(), "{first}: {}", report.to_json());
        }
        assert_eq!(
            check_gcode_on_my_u1(&file(224, 1), &machine).findings.len(),
            1
        );
        // No readable tag, no advice.
        let bare = status("NONE");
        assert!(
            check_gcode_on_my_u1(&file(215, 1), &bare)
                .findings
                .is_empty()
        );
        // The tag belongs to the head that prints the tool, not to the tool's number.
        let mut swapped = machine.clone();
        swapped.tool_to_head = vec![1, 0, 2, 3];
        let report = check_gcode_on_my_u1(&file(240, 1), &swapped);
        assert!(
            report.findings[0].message.contains("Head 1"),
            "{}",
            report.to_json()
        );
    }
}
