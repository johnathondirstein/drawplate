//! Rewrites the remaining job for the heads that still work.
//!
//! The planner copies the original's remaining lines and changes only what the
//! agreed head change needs: head numbers, heater lines, and a new restart
//! sequence. It then hands the result to [`super::path_matcher`], and returns a
//! plan only if that separate checker proves it.
//!
//! The output is text. Printing it is always the owner's decision.

use std::fmt;

use super::path_matcher::{Agreement, END_OF_PLAN, PreparedOriginal, ProofCertificate, Violation};
use super::{AllowedHeadMap, BedLimits, HeadSpec, HeadSubstitution, MaterialRules, StopPoint};
use crate::profiles::{names_another_grade, parse_polymer_kind, raw_fields, typed_flow_limit};

const HEADS: usize = 4;
/// Height kept above everything printed while restarting.
const LIFT_MM: f64 = 5.0;
/// Below this there is no room to restart safely.
const MIN_LIFT_MM: f64 = 2.0;
const TRAVEL_F: &str = "F12000";

/// What to do with the dead head's remaining work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Use a working head that holds the same material and nozzle size.
    ReassignSameMaterial,
    /// Use exactly the head the owner named.
    ReassignExplicitMap(HeadSubstitution),
    /// Leave the work out, but only where nothing rests on it.
    DropOptionalColor,
    /// Continue only if the dead head has no work left.
    AbortIfCritical,
}

pub struct ReplanRequest<'a> {
    pub full_gcode: &'a str,
    pub stop: StopPoint,
    pub failed_head: u8,
    pub policy: &'a Policy,
    /// Every loaded head, including the failed one, so materials can be compared.
    pub heads: &'a [HeadSpec],
    pub rules: &'a MaterialRules,
    pub limits: &'a BedLimits,
}

#[derive(Clone, Debug)]
pub struct FinishPlan {
    pub gcode: String,
    pub certificate: ProofCertificate,
    pub agreed: AllowedHeadMap,
    /// The dead head had nothing left to print.
    pub dead_head_had_no_work: bool,
    /// Height of the last finished work, where the seam will be.
    pub seam_z_mm: f64,
    /// Things that differ from the original outside the toolpath.
    pub notices: Vec<String>,
    /// What the owner must confirm at the printer. Software cannot see these.
    pub owner_checklist: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum ReplanError {
    /// The stop point does not exist in this file.
    BadStop(String),
    /// Everything was already printed.
    NothingLeft,
    /// No working head holds a matching spool and nozzle.
    NoMatchingHead(String),
    /// The dead head still has work and the owner chose not to change it.
    Critical(String),
    /// The dead head's work cannot be left out.
    CannotDrop(String),
    /// The file uses something the planner does not handle.
    Unsupported(String),
    /// The checker refused the finished plan.
    ProofRefused(Box<ProofCertificate>),
}

impl fmt::Display for ReplanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadStop(why) => write!(f, "The stop point does not work: {why}."),
            Self::NothingLeft => write!(f, "Nothing is left to print."),
            Self::NoMatchingHead(why) => write!(f, "No working head can take over: {why}."),
            Self::Critical(why) => write!(f, "The dead head is still needed: {why}."),
            Self::CannotDrop(why) => write!(f, "The work cannot be left out: {why}."),
            Self::Unsupported(why) => write!(f, "This file cannot be replanned: {why}."),
            Self::ProofRefused(cert) => {
                write!(f, "The checker refused the plan")?;
                match cert.counterexamples.first() {
                    Some(reason) => write!(f, ": {reason}."),
                    None => write!(f, "."),
                }
            }
        }
    }
}

impl std::error::Error for ReplanError {}

// ------------------------------------------------------ reading the file ----

/// The original machine's state, as the planner understands it.
#[derive(Clone, Default)]
struct State {
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    relative: bool,
    relative_e: bool,
    feed: Option<String>,
    head: Option<usize>,
    heat: [Option<f64>; HEADS],
    last_print_heat: [Option<f64>; HEADS],
    retracted: [f64; HEADS],
    bed: Option<f64>,
    /// `(P word, S word)` in order of last use.
    fans: Vec<(String, String)>,
    /// Acceleration lines in order of last use.
    motion_limits: Vec<(String, String)>,
    speed_factor: Option<String>,
    saved_speed: Option<Option<String>>,
    /// Flow of the active head in percent. `None` is 100.
    flow_factor: Option<String>,
    labels: [Option<String>; 3],
    object: Option<String>,
    objects: Vec<String>,
    printed_top: f64,
    /// Layer markers passed so far.
    layers: u32,
}

struct Line<'a> {
    raw: &'a str,
    name: &'a str,
    args: Vec<&'a str>,
}

impl<'a> Line<'a> {
    fn read(raw: &'a str) -> Self {
        let code = raw.find(';').map_or(raw, |at| &raw[..at]);
        let mut words = code.split_ascii_whitespace();
        let name = words.next().unwrap_or("");
        Self {
            raw,
            name,
            args: words.collect(),
        }
    }

    fn text(&self, letter: char) -> Option<&'a str> {
        self.args.iter().find_map(|word| word.strip_prefix(letter))
    }

    fn number(&self, letter: char) -> Result<Option<f64>, String> {
        match self.text(letter) {
            None => Ok(None),
            Some(text) => match text.parse::<f64>() {
                Ok(value) if value.is_finite() => Ok(Some(value)),
                _ => Err(format!("unreadable number in \"{}\"", self.raw.trim())),
            },
        }
    }

    fn setting(&self, key: &str) -> Option<&'a str> {
        self.args
            .iter()
            .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
    }

    fn head_word(&self, state: &State) -> Result<Option<usize>, String> {
        match self.number('T')? {
            Some(value) if value.fract() == 0.0 && (0.0..HEADS as f64).contains(&value) => {
                Ok(Some(value as usize))
            }
            Some(_) => Err(format!("unknown head in \"{}\"", self.raw.trim())),
            None => Ok(state.head),
        }
    }

    fn is_move(&self) -> bool {
        matches!(self.name, "G0" | "G1" | "G2" | "G3")
    }

    fn picks_head(&self) -> Option<usize> {
        match self.name {
            "T0" => Some(0),
            "T1" => Some(1),
            "T2" => Some(2),
            "T3" => Some(3),
            _ => None,
        }
    }
}

const START_ONLY: &[&str] = &[
    "PRINT_START",
    "TIMELAPSE_START",
    "DEFECT_DETECTION_START",
    "DEFECT_DETECT_NOODLE_FIRST",
    "DEFECT_DETECTION_DETECT_BED",
    "SET_PURIFIER_MODE",
    "SM_PRINT_CHECK_SWITCH_EXTRUDER",
    "SM_PRINT_EXTRUDER_PREHEAT",
    "SM_PRINT_AUTO_FEED",
    "SM_PRINT_FLOW_CALIBRATE",
    "MOVE_TO_DISCARD_FILAMENT_POSITION",
    "MOVE_TO_XY_IDLE_POSITION_EXTRUDER",
    "ROUGHLY_CLEAN_NOZZLE",
    "ROUGHLY_CLEAN_NOZZLE_WITH_DISCARD",
    "FINELY_CLEAN_NOZZLE_STAGE_1",
    "FINELY_CLEAN_NOZZLE_STAGE_2",
    "DETECT_BED_PLATE",
    "WAIT_CHAMBER_TEMP",
    "BED_MESH_CALIBRATE",
];

/// Session helpers that need the original job's start-up to make sense.
const SESSION_ONLY: &[&str] = &[
    "TIMELAPSE_TAKE_FRAME",
    "TIMELAPSE_STOP",
    "DEFECT_DETECTION_DETECT",
];

impl State {
    fn flow(&self) -> &str {
        self.flow_factor.as_deref().unwrap_or("100")
    }

    /// Apply one original line. Returns true when the line prints a path.
    fn apply(&mut self, line: &Line<'_>) -> Result<bool, String> {
        if let Some(head) = line.picks_head() {
            // A job starts with Head 1 active. A change of head puts the flow back to 100%.
            if self.head.unwrap_or(0) != head {
                self.flow_factor = None;
            }
            self.head = Some(head);
            self.x = None;
            self.y = None;
            return Ok(false);
        }
        match line.name {
            "" => {
                let raw = line.raw.trim();
                self.layers += u32::from(raw == ";LAYER_CHANGE");
                for (slot, tag) in [";TYPE:", ";WIDTH:", ";HEIGHT:"].iter().enumerate() {
                    if raw.starts_with(tag) {
                        self.labels[slot] = Some(raw.to_string());
                    }
                }
            }
            "G0" | "G1" | "G2" | "G3" => return self.travel(line),
            "G90" => self.relative = false,
            "G91" => self.relative = true,
            "M82" => self.relative_e = false,
            "M83" => self.relative_e = true,
            "G28" => {
                let all = line.args.iter().all(|a| a.starts_with(['I', 'J']));
                for axis in ['X', 'Y', 'Z'] {
                    if all || line.text(axis).is_some() {
                        match axis {
                            'X' => self.x = None,
                            'Y' => self.y = None,
                            _ => self.z = None,
                        }
                    }
                }
            }
            "M104" | "M109" => {
                if let (Some(head), Some(heat)) = (line.head_word(self)?, line.number('S')?) {
                    self.heat[head] = Some(heat);
                }
            }
            "M140" | "M190" => self.bed = line.number('S')?.or(self.bed),
            "M106" | "M107" => {
                let fan = line.text('P').unwrap_or("0").to_string();
                let speed = match line.name {
                    "M107" => "0",
                    _ => line.text('S').unwrap_or("255"),
                };
                self.fans.retain(|(known, _)| *known != fan);
                self.fans.push((fan, speed.to_string()));
            }
            "M204" => {
                if let Some(accel) = line.text('S') {
                    self.motion_limits.retain(|(key, _)| key != "ACCEL");
                    self.motion_limits
                        .push(("M204".to_string(), format!("M204 S{accel}")));
                }
            }
            "SET_VELOCITY_LIMIT" => {
                for word in &line.args {
                    let Some((key, _)) = word.split_once('=') else {
                        return Err(format!("unreadable limits in \"{}\"", line.raw.trim()));
                    };
                    self.motion_limits
                        .retain(|(known, _)| known != key && !(key == "ACCEL" && known == "M204"));
                    self.motion_limits
                        .push((key.to_string(), format!("SET_VELOCITY_LIMIT {word}")));
                }
            }
            "M220" => {
                if line.args == ["B"] {
                    self.saved_speed = Some(self.speed_factor.clone());
                } else if line.args == ["R"] {
                    if let Some(saved) = self.saved_speed.take() {
                        self.speed_factor = saved;
                    }
                } else if let Some(factor) = line.text('S') {
                    self.speed_factor = Some(factor.to_string());
                }
            }
            "M221" => self.flow_factor = line.text('S').map(str::to_string),
            "EXCLUDE_OBJECT_DEFINE" => self.objects.push(line.raw.trim().to_string()),
            "EXCLUDE_OBJECT_START" => self.object = Some(line.raw.trim().to_string()),
            "EXCLUDE_OBJECT_END" => self.object = None,
            "SM_PRINT_PREEXTRUDE_FILAMENT" => {
                if let Some(head) = self.head {
                    self.retracted[head] = 0.0;
                }
                self.x = None;
                self.y = None;
            }
            name if START_ONLY.contains(&name) => {
                self.x = None;
                self.y = None;
            }
            name if SESSION_ONLY.contains(&name) => {}
            "G4"
            | "G17"
            | "G21"
            | "G92"
            | "M73"
            | "M400"
            | "M84"
            | "M18"
            | "PRINT_END"
            | "SET_PRINT_STATS_INFO"
            | "M117" => {}
            other => return Err(format!("unknown command \"{other}\"")),
        }
        Ok(false)
    }

    fn travel(&mut self, line: &Line<'_>) -> Result<bool, String> {
        if let Some(feed) = line.text('F') {
            self.feed = Some(feed.to_string());
        }
        let before = (self.x, self.y, self.z);
        let relative = self.relative;
        let step = |now: Option<f64>, word: Option<f64>| match (word, relative) {
            (None, _) => now,
            (Some(to), false) => Some(to),
            (Some(by), true) => now.map(|now| now + by),
        };
        self.x = step(self.x, line.number('X')?);
        self.y = step(self.y, line.number('Y')?);
        self.z = step(self.z, line.number('Z')?);
        let Some(e) = line.number('E')? else {
            return Ok(false);
        };
        if !self.relative_e && !self.relative {
            // Only reached for start-up lines; `replan` refuses the rest.
            return Ok(false);
        }
        let moved = before != (self.x, self.y, self.z);
        if let Some(head) = self.head {
            // Printing refills a pulled-back nozzle just as a plain push does.
            self.retracted[head] = (self.retracted[head] - e).max(0.0);
        }
        if e > 0.0 && moved {
            self.printed_top = self
                .printed_top
                .max(self.z.unwrap_or(0.0))
                .max(before.2.unwrap_or(0.0));
            if let Some(head) = self.head {
                self.last_print_heat[head] = self.heat[head];
            }
            return Ok(true);
        }
        Ok(false)
    }
}

fn number(value: f64) -> String {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// First original line that still has to run.
fn first_remaining_line(lines: &[&str], stop: StopPoint) -> Result<usize, ReplanError> {
    let markers = || {
        lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim() == ";LAYER_CHANGE")
            .map(|(at, _)| at)
    };
    match stop {
        StopPoint::Line(done) if done >= lines.len() => Err(ReplanError::NothingLeft),
        StopPoint::Line(done) => Ok(done),
        StopPoint::Layer(0) => Err(ReplanError::BadStop("no layer is finished yet".into())),
        StopPoint::Layer(done) => {
            let total = markers().count();
            markers().nth(done as usize).ok_or(if total == 0 {
                ReplanError::BadStop("the file has no layer markers".into())
            } else {
                ReplanError::NothingLeft
            })
        }
        StopPoint::ZHeight(limit) => {
            let mut answer = None;
            for at in markers() {
                let height = lines[at + 1..]
                    .iter()
                    .take(4)
                    .find_map(|line| line.trim().strip_prefix(";Z:"))
                    .and_then(|text| text.trim().parse::<f64>().ok())
                    .ok_or_else(|| ReplanError::BadStop("a layer has no height".into()))?;
                match answer {
                    None if height > limit + 1e-7 => answer = Some(at),
                    Some(_) if height <= limit + 1e-7 => {
                        return Err(ReplanError::BadStop(
                            "this file prints one object at a time; stop by layer or line".into(),
                        ));
                    }
                    _ => {}
                }
            }
            match answer {
                Some(at) if markers().next() == Some(at) => {
                    Err(ReplanError::BadStop("no layer is finished yet".into()))
                }
                Some(at) => Ok(at),
                None => Err(ReplanError::NothingLeft),
            }
        }
    }
}

// ------------------------------------------------------------- planning ----

/// What the remaining lines ask of each original head.
struct Outlook {
    prints: [usize; HEADS],
    prints_support: [bool; HEADS],
    /// Filament (mm) each head still puts into the part itself.
    model_mm: [f64; HEADS],
    /// Heads the remaining lines pick or heat.
    mentioned: [bool; HEADS],
    /// Heat at the first remaining path of each head.
    first_heat: [Option<f64>; HEADS],
    /// Heads in the order they first print.
    order: Vec<usize>,
    /// Per remaining line: heat of the first path after it, before the next
    /// head change. `None` when the head prints nothing first.
    heat_ahead: Vec<Option<f64>>,
    /// Per remaining line: the next head the file picks.
    next_pick: Vec<Option<usize>>,
    /// Remaining-line offset of the last path.
    last_path: usize,
    /// The head in use at the stop point prints again before the next pick.
    current_head_prints: bool,
}

fn look_ahead(lines: &[&str], start: &State) -> Result<Outlook, ReplanError> {
    let mut state = start.clone();
    let mut out = Outlook {
        prints: [0; HEADS],
        prints_support: [false; HEADS],
        model_mm: [0.0; HEADS],
        mentioned: [false; HEADS],
        first_heat: [None; HEADS],
        order: Vec::new(),
        heat_ahead: vec![None; lines.len()],
        next_pick: vec![None; lines.len()],
        last_path: 0,
        current_head_prints: false,
    };
    let mut path_heat = vec![None; lines.len()];
    let mut picks = vec![None; lines.len()];
    for (at, raw) in lines.iter().enumerate() {
        let line = Line::read(raw);
        if START_ONLY.contains(&line.name) {
            return Err(ReplanError::Unsupported(format!(
                "{} runs after the stop point",
                line.name
            )));
        }
        picks[at] = line.picks_head();
        if matches!(line.name, "M104" | "M109") {
            if let Some(head) = line.head_word(&state).map_err(ReplanError::Unsupported)? {
                out.mentioned[head] = true;
            }
        } else if let Some(head) = picks[at] {
            out.mentioned[head] = true;
        }
        let prints = state.apply(&line).map_err(ReplanError::Unsupported)?;
        if line.is_move() && line.text('E').is_some() && !state.relative_e && !state.relative {
            return Err(ReplanError::Unsupported(
                "it uses absolute filament positions".into(),
            ));
        }
        if prints {
            let head = state.head.ok_or_else(|| {
                ReplanError::Unsupported("it prints before picking a head".into())
            })?;
            if out.prints[head] == 0 {
                out.order.push(head);
                out.first_heat[head] = state.heat[head];
            }
            out.prints[head] += 1;
            out.prints_support[head] |= state.labels[0]
                .as_deref()
                .is_some_and(|label| label.starts_with(";TYPE:Support"));
            let extra = [
                ";TYPE:Support",
                ";TYPE:Prime tower",
                ";TYPE:Skirt",
                ";TYPE:Brim",
            ];
            let label = state.labels[0].as_deref().unwrap_or(";TYPE:Custom");
            if label != ";TYPE:Custom" && !extra.iter().any(|kind| label.starts_with(kind)) {
                out.model_mm[head] += line
                    .number('E')
                    .map_err(ReplanError::Unsupported)?
                    .unwrap_or(0.0);
            }
            path_heat[at] = Some(state.heat[head].unwrap_or(0.0));
            out.last_path = at;
        }
    }
    let (mut heat, mut pick) = (None, None);
    for at in (0..lines.len()).rev() {
        out.heat_ahead[at] = heat;
        out.next_pick[at] = pick;
        if path_heat[at].is_some() {
            heat = path_heat[at];
        }
        if picks[at].is_some() {
            heat = None;
            pick = picks[at];
        }
    }
    out.current_head_prints = heat.is_some();
    Ok(out)
}

fn spool(heads: &[HeadSpec], head: u8) -> Option<&HeadSpec> {
    heads.iter().find(|spec| spec.head == head)
}

fn same_material(a: &HeadSpec, b: &HeadSpec) -> bool {
    a.material.trim().eq_ignore_ascii_case(b.material.trim()) && !a.material.trim().is_empty()
}

fn agree(request: &ReplanRequest<'_>, outlook: &Outlook) -> Result<AllowedHeadMap, ReplanError> {
    let dead = request.failed_head;
    let slot = usize::from(dead);
    let work = outlook.prints[slot];
    let mut agreed = AllowedHeadMap {
        dead_head: dead,
        ..AllowedHeadMap::default()
    };
    if work == 0 {
        return Ok(agreed);
    }
    let count = format!("Head {} has {work} paths left", dead + 1);
    match request.policy {
        Policy::AbortIfCritical => return Err(ReplanError::Critical(count)),
        Policy::DropOptionalColor => {
            if outlook.prints_support[slot] {
                return Err(ReplanError::CannotDrop(format!(
                    "{count}, including support"
                )));
            }
            if outlook.order.len() == 1 {
                return Err(ReplanError::CannotDrop(
                    "it is all the work that is left".into(),
                ));
            }
            let all: f64 = outlook.model_mm.iter().sum();
            if outlook.model_mm[slot] > all - outlook.model_mm[slot] {
                return Err(ReplanError::CannotDrop(
                    "it is most of what is left of the part".into(),
                ));
            }
            agreed.may_drop_dead_head_work = true;
        }
        Policy::ReassignSameMaterial => {
            let from = spool(request.heads, dead).ok_or_else(|| {
                ReplanError::NoMatchingHead(format!("Head {}'s material is unknown", dead + 1))
            })?;
            // An idle head first: it needs no sharing. Then the lowest number.
            let to = request
                .heads
                .iter()
                .filter(|to| to.head != dead && usize::from(to.head) < HEADS)
                .filter(|to| same_material(from, to) && from.nozzle_mm == to.nozzle_mm)
                .min_by_key(|to| (outlook.prints[usize::from(to.head)] > 0, to.head))
                .ok_or_else(|| {
                    ReplanError::NoMatchingHead(format!(
                        "{count} in {} and no other head holds it",
                        from.material
                    ))
                })?;
            agreed.substitutions.push(HeadSubstitution {
                from: dead,
                to: to.head,
                from_material: from.material.clone(),
                to_material: to.material.clone(),
            });
        }
        Policy::ReassignExplicitMap(swap) => {
            if swap.from != dead || swap.to == dead || usize::from(swap.to) >= HEADS {
                return Err(ReplanError::NoMatchingHead(
                    "the named swap does not replace the dead head".into(),
                ));
            }
            agreed.substitutions.push(swap.clone());
        }
    }
    Ok(agreed)
}

struct Writer<'a> {
    out: String,
    dead: usize,
    swap: Option<(usize, usize)>,
    /// Heat change when the replacement holds a different material.
    new_heat: Option<(f64, f64)>,
    /// The replacement head, when the file also gives it orders of its own.
    shared: Option<usize>,
    /// Filament pulled back in each real head.
    retracted: [f64; HEADS],
    /// The real head the plan picked last, and its flow in percent.
    head: Option<usize>,
    flow: String,
    outlook: &'a Outlook,
    max_z: f64,
}

impl Writer<'_> {
    fn put(&mut self, line: impl AsRef<str>) {
        self.out.push_str(line.as_ref());
        self.out.push('\n');
    }

    /// Pick a real head. Unless it is active already, the printer puts the flow back to 100%.
    fn pick(&mut self, real: usize) {
        self.put(format!("T{real}"));
        if self.head.replace(real) != Some(real) {
            self.flow = "100".into();
        }
    }

    fn set_flow(&mut self, percent: &str) {
        self.put(format!("M221 S{percent}"));
        self.flow = percent.into();
    }

    fn real(&self, head: usize) -> usize {
        match self.swap {
            Some((from, to)) if from == head => to,
            _ => head,
        }
    }

    /// True when this original head has no place in the plan.
    fn skips(&self, head: usize) -> bool {
        head == self.dead && self.swap.is_none()
    }

    fn heat_for(&self, head: usize, heat: f64) -> f64 {
        match self.new_heat {
            Some((printing_from, instead)) if head == self.dead && heat >= printing_from => instead,
            _ => heat,
        }
    }

    fn lift_height(&self, top: f64) -> f64 {
        (top + LIFT_MM).min(self.max_z)
    }

    fn prime(&mut self, original: usize, heat: f64, leave_retracted: f64) {
        let head = self.real(original);
        self.put(format!("M109 S{} T{head}", number(heat)));
        self.put("M400");
        self.pick(head);
        self.put(format!("SM_PRINT_PREEXTRUDE_FILAMENT INDEX={head}"));
        self.put("G90");
        self.put("M83");
        if leave_retracted > 0.0 {
            self.put(format!("G1 E-{} F1800", number(leave_retracted)));
        }
        self.retracted[head] = leave_retracted;
    }
}

/// Plan the rest of the job, then have the separate checker prove it.
pub fn replan(request: &ReplanRequest<'_>) -> Result<FinishPlan, ReplanError> {
    replan_prepared(request, &PreparedOriginal::new(request.full_gcode))
}

/// As [`replan`], reusing the checker's replay of the same original file.
pub fn replan_prepared(
    request: &ReplanRequest<'_>,
    checker: &PreparedOriginal,
) -> Result<FinishPlan, ReplanError> {
    if usize::from(request.failed_head) >= HEADS {
        return Err(ReplanError::NoMatchingHead("there is no such head".into()));
    }
    let lines: Vec<&str> = request.full_gcode.lines().collect();
    let cut = first_remaining_line(&lines, request.stop)?;
    let mut state = State::default();
    for raw in &lines[..cut] {
        state
            .apply(&Line::read(raw))
            .map_err(ReplanError::Unsupported)?;
    }
    let rest = &lines[cut..];
    let outlook = look_ahead(rest, &state)?;
    if outlook.order.is_empty() {
        return Err(ReplanError::NothingLeft);
    }
    if state.printed_top <= 0.0 {
        return Err(ReplanError::BadStop(
            "nothing is printed yet, so start again".into(),
        ));
    }
    if request.limits.max_z - state.printed_top < MIN_LIFT_MM {
        return Err(ReplanError::Unsupported(
            "the part is too tall to restart safely".into(),
        ));
    }
    let agreed = agree(request, &outlook)?;
    let gcode = write_plan(request, &agreed, &state, rest, &outlook)?;

    let certificate = checker.prove(
        request.stop,
        &gcode,
        &Agreement {
            heads: request.heads,
            map: &agreed,
            rules: request.rules,
            limits: request.limits,
        },
    );
    if !certificate.is_proven() {
        // A refused drop is an answer about the part, not a planner fault.
        if agreed.may_drop_dead_head_work && certificate.count(Violation::UnsafeDrop) > 0 {
            let why = certificate
                .counterexamples
                .iter()
                .find(|c| c.kind == Violation::UnsafeDrop)
                .map_or_else(|| "the part needs it".into(), |c| c.detail.clone());
            return Err(ReplanError::CannotDrop(why));
        }
        return Err(ReplanError::ProofRefused(Box::new(certificate)));
    }
    Ok(FinishPlan {
        gcode,
        certificate,
        dead_head_had_no_work: outlook.prints[usize::from(request.failed_head)] == 0,
        seam_z_mm: state.printed_top,
        notices: notices(request, &agreed),
        owner_checklist: owner_checklist(request),
        agreed,
    })
}

fn write_plan(
    request: &ReplanRequest<'_>,
    agreed: &AllowedHeadMap,
    start: &State,
    rest: &[&str],
    outlook: &Outlook,
) -> Result<String, ReplanError> {
    let dead = usize::from(request.failed_head);
    let swap = agreed
        .substitutions
        .first()
        .map(|swap| (usize::from(swap.from), usize::from(swap.to)));
    let new_heat = agreed.substitutions.first().and_then(|swap| {
        let from = spool(request.heads, swap.from)?;
        let to = spool(request.heads, swap.to)?;
        (!same_material(from, to)).then_some((from.temp_min_c, to.print_temp_c))
    });
    // Sharing starts as soon as the remaining lines still give the replacement
    // head orders of its own, even if it has nothing left to print.
    let shared = swap.map(|(_, to)| to).filter(|&to| outlook.mentioned[to]);
    let mut plan = Writer {
        out: String::with_capacity(rest.iter().map(|line| line.len() + 1).sum::<usize>() + 2048),
        dead,
        swap,
        new_heat,
        shared,
        retracted: [0.0; HEADS],
        head: None,
        flow: "100".into(),
        outlook,
        max_z: request.limits.max_z,
    };
    let mut state = start.clone();
    write_restart(&mut plan, &state, outlook);

    // While true, the original is on a head this plan leaves out, or on one that
    // only tidies up before the first head change. Either way: stay up high.
    let mut skipping =
        !outlook.current_head_prints || state.head.is_some_and(|head| plan.skips(head));
    let mut lifted = skipping;
    let mut top = state.printed_top;
    let mut balance_due = false;
    let mut end_block = None;
    let mut printed_mm = [0.0; HEADS];
    for (at, raw) in rest.iter().enumerate() {
        let line = Line::read(raw);
        let before = state.clone_light();
        let prints = state.apply(&line).map_err(ReplanError::Unsupported)?;
        if raw.trim() == "; EXECUTABLE_BLOCK_END" {
            end_block = Some(plan.out.len());
        }
        if SESSION_ONLY.contains(&line.name) {
            continue;
        }
        if let Some(head) = line.picks_head() {
            if plan.skips(head) {
                if !skipping {
                    skipping = true;
                    // The head before may already have lifted clear.
                    lifted = state.z.is_some_and(|z| z + 1e-7 >= top + MIN_LIFT_MM);
                }
                continue;
            }
            if std::mem::take(&mut skipping) && !lifted {
                let lift = plan.lift_height(top);
                plan.put(format!("G1 Z{} F600", number(lift)));
            }
            lifted = false;
            let real = plan.real(head);
            plan.pick(real);
            // When one real head does the work of two, or work was left out, the original changed
            // heads here and this file does not.
            if plan.flow != state.flow() {
                plan.set_flow(state.flow());
            }
            if let Some(feed) = &state.feed {
                plan.put(format!("G1 F{feed}"));
            }
            if let (true, Some(heat)) = (plan.shared == Some(real), outlook.heat_ahead[at]) {
                let heat = plan.heat_for(head, heat);
                plan.put(format!("M109 S{} T{real}", number(heat)));
            }
            balance_due = true;
            continue;
        }
        match line.name {
            "" if raw.starts_with("; total layers count = ") => {
                let total = raw.rsplit(' ').next().and_then(|n| n.parse::<u32>().ok());
                let left = total.unwrap_or(0).saturating_sub(start.layers);
                plan.put(format!("; total layers count = {left}"));
                continue;
            }
            "SET_PRINT_STATS_INFO" => {
                // The new file holds only the layers that are left.
                let words = line.args.iter().map(|word| {
                    let count = word.split_once('=').and_then(|(key, n)| {
                        let left = n.parse::<u32>().ok()?.saturating_sub(start.layers);
                        Some(format!(" {key}={left}"))
                    });
                    count.unwrap_or_else(|| format!(" {word}"))
                });
                plan.put(format!("SET_PRINT_STATS_INFO{}", words.collect::<String>()));
                continue;
            }
            "M104" | "M109" => {
                let head = line
                    .head_word(&before_state(&before))
                    .map_err(ReplanError::Unsupported)?;
                if let Some(head) = head {
                    write_heater(&mut plan, &line, head, before.head, at)?;
                }
                continue;
            }
            "SM_PRINT_PREEXTRUDE_FILAMENT" => {
                let head = line
                    .setting("INDEX")
                    .and_then(|text| text.parse::<usize>().ok());
                let Some(head) = head.filter(|&head| head < HEADS) else {
                    return Err(ReplanError::Unsupported(
                        "a prime line names no head".into(),
                    ));
                };
                if !plan.skips(head) {
                    let real = plan.real(head);
                    plan.put(format!("SM_PRINT_PREEXTRUDE_FILAMENT INDEX={real}"));
                    plan.retracted[real] = 0.0;
                    balance_due = false;
                }
                continue;
            }
            "M221" => plan.flow = state.flow().into(),
            "PRINT_END" | "G28" if skipping && !lifted => {
                let lift = plan.lift_height(top);
                plan.put(format!("G1 Z{} F600", number(lift)));
                lifted = true;
            }
            _ => {}
        }
        if line.is_move() {
            if skipping {
                continue;
            }
            if prints {
                top = top.max(state.z.unwrap_or(0.0));
            }
            if let (Some(e), Some(head)) = (
                line.number('E').map_err(ReplanError::Unsupported)?,
                state.head,
            ) {
                let real = plan.real(head);
                if prints {
                    printed_mm[real] += e;
                }
                if std::mem::take(&mut balance_due) {
                    let gap = plan.retracted[real] - before.retracted[head];
                    if gap.abs() > 1e-7 {
                        plan.put(format!("G1 E{} F1800", number(gap)));
                        if let Some(feed) = &before.feed {
                            plan.put(format!("G1 F{feed}"));
                        }
                        plan.retracted[real] = before.retracted[head];
                    }
                }
                plan.retracted[real] = (plan.retracted[real] - e).max(0.0);
            }
        } else if skipping && line.name == "G4" {
            continue;
        }
        plan.put(raw);
    }

    if skipping && !lifted {
        // Whatever came last was left out, and the original has no end macro.
        let lift = plan.lift_height(top);
        let lift = format!("G1 Z{} F600\n", number(lift));
        match &mut end_block {
            Some(at) => {
                plan.out.insert_str(*at, &lift);
                *at += lift.len();
            }
            None => plan.out.push_str(&lift),
        }
    }
    let mut off = String::from("; Drawplate: everything off\n");
    for spec in request.heads {
        off.push_str(&format!("M104 S0 T{}\n", spec.head));
    }
    off.push_str("M140 S0\n");
    off.push_str(END_OF_PLAN);
    off.push('\n');
    match end_block {
        Some(at) => plan.out.insert_str(at, &off),
        None => plan.out.push_str(&off),
    }
    let heads_before = (0..HEADS)
        .filter(|&head| outlook.prints[head] > 0 || start.last_print_heat[head].is_some())
        .count();
    let footer = restate_footer(&plan.out, &printed_mm, swap, heads_before);
    Ok(name_loaded_spools(footer, request.heads, &printed_mm))
}

/// Make the slicer's settings name the spools that are loaded, so a later check of the new file
/// judges the same filaments this one was judged by. A head's entry changes only where the spool
/// is another material or grade than the file names, or allows less flow than the file does. Every
/// head the file lists is named, and a head it does not list is added only if it prints. A list
/// with more entries than the U1 has heads is left alone, because an entry is then not a head.
fn name_loaded_spools(text: String, heads: &[HeadSpec], printed_mm: &[f64; HEADS]) -> String {
    const KEYS: [&str; 3] = [
        "; filament_type = ",
        "; filament_settings_id = ",
        "; filament_max_volumetric_speed = ",
    ];
    let mut lists: [Vec<String>; 3] = KEYS.map(|key| {
        let value = text.lines().find_map(|line| line.strip_prefix(key));
        value.map_or_else(Vec::new, |v| {
            raw_fields(v).map(|f| f.trim().to_owned()).collect()
        })
    });
    if lists.iter().any(|list| list.len() > HEADS) {
        return text;
    }
    let original = lists.clone();
    let several = original[0].len() > 1;
    // One entry covers every head in a one-material file. A lone flow limit in a file with
    // several materials speaks for the first head only.
    let entry = |list: &[String], head: usize, lone_covers_all: bool| -> Option<String> {
        let at = if list.len() == 1 && lone_covers_all {
            0
        } else {
            head
        };
        list.get(at).map(|raw| raw.trim_matches('"').to_owned())
    };
    let mut changes: Vec<(usize, usize, String)> = Vec::new();
    for spool in heads {
        let head = usize::from(spool.head);
        let Some(kind) = parse_polymer_kind(&spool.material) else {
            continue;
        };
        let listed = original[..2]
            .iter()
            .any(|list| entry(list, head, !several).is_some());
        if head >= HEADS || !(listed || printed_mm[head] > 0.0) {
            continue;
        }
        let file_type = entry(&original[0], head, true);
        let file_preset = entry(&original[1], head, true);
        let file_kind = file_type
            .as_deref()
            .and_then(parse_polymer_kind)
            .or_else(|| file_preset.as_deref().and_then(parse_polymer_kind));
        let named = !original[0].is_empty() || !original[1].is_empty();
        let other = named && file_kind != Some(kind);
        let nozzle_um = (spool.nozzle_mm * 1000.0).round() as u32;
        let preset = file_preset.as_deref().filter(|_| !other);
        let Some(limit) = typed_flow_limit(&spool.material, nozzle_um, preset) else {
            continue;
        };
        if other {
            changes.push((0, head, kind.slicer_label().to_owned()));
        }
        if other
            || file_preset
                .as_deref()
                .is_some_and(|file| names_another_grade(&spool.material, file))
        {
            let name: String = spool
                .material
                .chars()
                .filter(|c| !c.is_control() && !matches!(c, '"' | ';' | ',' | '\\'))
                .collect();
            changes.push((1, head, format!("\"{}\"", name.trim())));
        }
        let cap = entry(&original[2], head, !several).and_then(|v| v.parse::<f64>().ok());
        let first_only = several && original[2].len() == 1;
        if !(first_only && head > 0)
            && (cap.is_some_and(|cap| cap > limit) || (other && cap != Some(limit)))
        {
            changes.push((2, head, limit.to_string()));
        }
    }
    changes.retain(|(key, ..)| !original[*key].is_empty());
    if changes.is_empty() {
        return text;
    }
    for list in &mut lists {
        if list.len() == 1 && !several {
            *list = vec![list[0].clone(); HEADS];
        }
    }
    for (key, head, value) in changes {
        let list = &mut lists[key];
        while list.len() <= head {
            list.push(list[0].clone());
        }
        list[head] = value;
    }
    let mut out = String::with_capacity(text.len() + 256);
    for line in text.lines() {
        match KEYS.iter().position(|key| line.starts_with(key)) {
            Some(i) if lists[i] != original[i] => {
                out.push_str(KEYS[i]);
                out.push_str(&lists[i].join(if i == 2 { "," } else { ";" }));
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Make the slicer's closing summary describe this file instead of the whole print.
///
/// This is more than tidiness. U1 firmware takes the heads a job needs from `filament used`. Left
/// alone, the list would still name the dead head, and an idle replacement would never be primed.
fn restate_footer(
    text: &str,
    printed_mm: &[f64; HEADS],
    swap: Option<(usize, usize)>,
    heads_before: usize,
) -> String {
    let list = |key: &str| -> Vec<f64> {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(|list| {
                list.split(',')
                    .map(|n| n.trim().parse().unwrap_or(0.0))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (mm, grams) = (
        list("; filament used [mm] = "),
        list("; filament used [g] = "),
    );
    // Grams per mm as the slicer counted them. An idle replacement has no count of its own.
    let weight = |head: usize| {
        let own = |head: usize| {
            let (mm, grams) = (mm.get(head)?, grams.get(head)?);
            (*mm > 0.0 && *grams > 0.0).then(|| grams / mm)
        };
        let dead = swap.filter(|&(_, to)| to == head).map(|(from, _)| from);
        own(head).or_else(|| own(dead?)).unwrap_or(0.003)
    };
    let used = |unit: &dyn Fn(usize) -> f64| -> Vec<f64> {
        let last = printed_mm
            .iter()
            .rposition(|&mm| mm > 0.0)
            .map_or(0, |head| head + 1);
        (0..mm.len().max(grams.len()).max(last))
            .map(|head| match printed_mm.get(head) {
                // Rounding must not turn a small job into an unused head.
                Some(&mm) if mm > 0.0 => (mm * unit(head)).max(0.01),
                _ => 0.0,
            })
            .collect()
    };
    let show = |list: Vec<f64>| {
        list.iter()
            .map(|n| format!("{n:.2}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let heads_now = printed_mm.iter().filter(|&&mm| mm > 0.0).count();
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if line.starts_with("; filament used [mm] = ") {
            out.push_str(&format!("; filament used [mm] = {}", show(used(&|_| 1.0))));
        } else if line.starts_with("; filament used [cm3] = ") {
            let area = std::f64::consts::PI * 0.875 * 0.875;
            out.push_str(&format!(
                "; filament used [cm3] = {}",
                show(used(&|_| area / 1000.0))
            ));
        } else if line.starts_with("; filament used [g] = ") {
            out.push_str(&format!("; filament used [g] = {}", show(used(&weight))));
        } else if line.starts_with("; total filament used [g] = ") {
            let total: f64 = used(&weight).iter().sum();
            out.push_str(&format!("; total filament used [g] = {total:.2}"));
        } else if line.starts_with("; total filament cost = ")
            || line.starts_with("; total filament change = ")
        {
            continue;
        } else if line.starts_with("; enable_prime_tower = ") && heads_now == 1 && heads_before > 1
        {
            // A slicer builds a tower only for head changes, so a reader would look for a second
            // head. This file prints the old tower but no longer changes heads.
            out.push_str("; Drawplate: prime tower setting left out. One head finishes this file.");
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// The few facts from before a line that the writer needs.
struct Before {
    head: Option<usize>,
    retracted: [f64; HEADS],
    feed: Option<String>,
}

fn before_state(before: &Before) -> State {
    State {
        head: before.head,
        ..State::default()
    }
}

impl State {
    fn clone_light(&self) -> Before {
        Before {
            head: self.head,
            retracted: self.retracted,
            feed: self.feed.clone(),
        }
    }
}

fn write_heater(
    plan: &mut Writer<'_>,
    line: &Line<'_>,
    head: usize,
    active: Option<usize>,
    at: usize,
) -> Result<(), ReplanError> {
    let Some(heat) = line.number('S').map_err(ReplanError::Unsupported)? else {
        return Err(ReplanError::Unsupported(
            "a heater line has no temperature".into(),
        ));
    };
    if plan.skips(head) {
        if heat == 0.0 {
            plan.put(format!("M104 S0 T{head}"));
        }
        return Ok(());
    }
    let real = plan.real(head);
    let finished = at > plan.outlook.last_path;
    if plan.shared == Some(real) && !finished && active.map(|a| plan.real(a)) == Some(real) {
        // One heater now serves two original heads. The cool-down of the head
        // being left and the warm-up of the next one would fight each other, so
        // only the head that is printing may set it. Head changes wait for heat.
        let printing_next = plan.outlook.heat_ahead[at].is_some();
        let leaves = plan.outlook.next_pick[at].map(|next| plan.real(next)) != Some(real);
        if active != Some(head) || !(printing_next || leaves) {
            return Ok(());
        }
    }
    let heat = plan.heat_for(head, heat);
    plan.put(format!("{} S{} T{real}", line.name, number(heat)));
    Ok(())
}

/// Heat, lift, prime and return to exactly where the original left off.
fn write_restart(plan: &mut Writer<'_>, state: &State, outlook: &Outlook) {
    let lift = number(plan.lift_height(state.printed_top));
    plan.put(super::FINISH_MARKER);
    plan.put("; Checked in software only. This restart has not been proven on a printer.");
    plan.put("; Needs: printer still homed, part not moved, bed still hot, dead head in its dock.");
    plan.put("; This file must never home or probe while the part is on the bed.");
    for object in &state.objects {
        plan.put(object);
    }
    plan.put("G90");
    plan.put("G21");
    plan.put("M83");
    plan.put(format!("G1 Z{lift} F600"));
    plan.put(format!("M104 S0 T{}", plan.dead));
    if let Some(bed) = state.bed {
        plan.put(format!("M140 S{}", number(bed)));
        plan.put(format!("M190 S{}", number(bed)));
    }

    let active = state
        .head
        .filter(|&head| outlook.current_head_prints && !plan.skips(head));
    let mut primed = [false; HEADS];
    // Everyone else first, so the head that prints next is primed last.
    for &head in &outlook.order {
        let real = plan.real(head);
        if plan.skips(head) || primed[real] || active.map(|a| plan.real(a)) == Some(real) {
            continue;
        }
        primed[real] = true;
        let heat = plan.heat_for(head, outlook.first_heat[head].unwrap_or(0.0));
        plan.prime(head, heat, state.retracted[head]);
        let waiting = plan.heat_for(head, state.heat[head].unwrap_or(0.0));
        if waiting != heat {
            plan.put(format!("M104 S{} T{real}", number(waiting)));
        }
    }
    if let Some(head) = active {
        let heat = outlook.first_heat[head]
            .or(state.last_print_heat[head])
            .or(state.heat[head])
            .unwrap_or(0.0);
        let heat = plan.heat_for(head, heat);
        plan.prime(head, heat, state.retracted[head]);
        let waiting = plan.heat_for(head, state.heat[head].unwrap_or(0.0));
        if waiting != heat {
            plan.put(format!("M104 S{} T{}", number(waiting), plan.real(head)));
        }
    }

    for (fan, speed) in &state.fans {
        plan.put(match fan.as_str() {
            "0" => format!("M106 S{speed}"),
            _ => format!("M106 P{fan} S{speed}"),
        });
    }
    for (_, line) in &state.motion_limits {
        plan.put(line);
    }
    let speed = |factor: &Option<String>| factor.clone().unwrap_or_else(|| "100".to_string());
    if let Some(saved) = &state.saved_speed {
        plan.put(format!("M220 S{}", speed(saved)));
        plan.put("M220 B");
    }
    plan.put(format!("M220 S{}", speed(&state.speed_factor)));
    // Always said: the interrupted job may have left this head at another flow.
    plan.set_flow(state.flow());
    for label in state.labels.iter().flatten() {
        plan.put(label);
    }
    if let Some(object) = &state.object {
        plan.put(object);
    }
    plan.put(format!("G1 Z{lift} F600"));
    if let (Some(x), Some(y), Some(z), Some(_)) = (state.x, state.y, state.z, active) {
        plan.put(format!("G1 X{} Y{} {TRAVEL_F}", number(x), number(y)));
        plan.put(format!("G1 Z{} F600", number(z)));
    }
    if let Some(feed) = &state.feed {
        plan.put(format!("G1 F{feed}"));
    }
    if state.relative {
        plan.put("G91");
    }
    plan.put("; Drawplate: original toolpath continues below");
}

fn notices(request: &ReplanRequest<'_>, agreed: &AllowedHeadMap) -> Vec<String> {
    let mut out = vec![
        "Timelapse, print-defect detection and the air-filter mode are not restarted.".to_string(),
        "The printer counts layers from 1 again, because the new file holds only what is left."
            .to_string(),
        "The time estimate inside the file still describes the whole print.".to_string(),
    ];
    for swap in &agreed.substitutions {
        let (from, to) = (
            spool(request.heads, swap.from),
            spool(request.heads, swap.to),
        );
        if let (Some(from), Some(to)) = (from, to) {
            if !from.color.eq_ignore_ascii_case(&to.color) {
                out.push(format!(
                    "Colour changes from {} to {} above the seam.",
                    from.color, to.color
                ));
            }
            if !same_material(from, to) {
                out.push(format!(
                    "{} replaces {}. The checker does not judge how well they bond.",
                    to.material, from.material
                ));
            }
        }
    }
    if agreed.may_drop_dead_head_work {
        out.push(format!(
            "Head {}'s remaining work is left out.",
            agreed.dead_head + 1
        ));
    }
    out
}

fn owner_checklist(request: &ReplanRequest<'_>) -> Vec<String> {
    vec![
        "The printer is still homed. If it was restarted or its motors turned off, stop here."
            .into(),
        "The part has not moved on the bed.".into(),
        format!(
            "Head {} is cold and parked in its dock.",
            request.failed_head + 1
        ),
        "The stop point is really where printing ended.".into(),
        "The printer's own head mapping is off, so T0 to T3 mean Heads 1 to 4.".into(),
        "The loaded spools match the list used for this plan.".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Head 1 prints at 92% flow. Head 2 takes over inside the second layer.
    const JOB: &str = "G90\nG21\nM83\nM140 S60\nM190 S60\nM109 S215 T0\nM109 S215 T1\nT0\nM221 S92\n\
        ;LAYER_CHANGE\n;Z:0.2\nG1 Z0.2 F600\nG1 X50 Y50 F6000\nG1 X60 E0.5 F1800\n\
        ;LAYER_CHANGE\n;Z:0.4\nG1 Z0.4 F600\nG1 X50 Y50 F6000\nG1 X60 E0.5 F1800\nG1 Z8 F600\n\
        T1\nG1 X70 Y50 F6000\nG1 Z0.4 F600\nG1 X80 E0.5 F1800\n\
        ;LAYER_CHANGE\n;Z:0.6\nG1 Z0.6 F600\nG1 X70 Y50 F6000\nG1 X80 E0.5 F1800\nPRINT_END\n";

    fn finish(done: u32, failed_head: u8, policy: &Policy) -> String {
        let heads: Vec<HeadSpec> = ["PLA", "PLA", "TPU"]
            .iter()
            .zip(0..)
            .map(|(material, head)| HeadSpec {
                head,
                material: material.to_string(),
                color: "grey".into(),
                nozzle_mm: 0.4,
                temp_min_c: 190.0,
                temp_max_c: 240.0,
                print_temp_c: 215.0,
                bed_min_c: 40.0,
                bed_max_c: 65.0,
            })
            .collect();
        let plan = replan(&ReplanRequest {
            full_gcode: JOB,
            stop: StopPoint::Layer(done),
            failed_head,
            policy,
            heads: &heads,
            rules: &MaterialRules::default(),
            limits: &BedLimits::U1,
        });
        plan.unwrap().gcode
    }

    fn flows(plan: &str) -> Vec<&str> {
        plan.lines().filter(|l| l.starts_with("M221")).collect()
    }

    #[test]
    fn the_flow_of_one_head_never_reaches_the_next() {
        // The change to Head 2 is still to come, and the printer itself drops the 92% there.
        let before = finish(1, 2, &Policy::AbortIfCritical);
        assert_eq!(flows(&before), ["M221 S92"]);
        // Head 2 is printing. The 92% was Head 1's, and may still be set in the printer.
        let after = finish(2, 2, &Policy::AbortIfCritical);
        assert_eq!(flows(&after), ["M221 S100"]);
        // Head 2 does the work of both, so the printer sees no change of head.
        let both = finish(1, 0, &Policy::ReassignSameMaterial);
        assert_eq!(flows(&both), ["M221 S92", "M221 S100"]);
        assert!(both.contains("T1\nM221 S100\n"), "{both}");
    }
}
