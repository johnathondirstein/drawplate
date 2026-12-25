//! Independent proof checker for a rewritten remaining job.
//!
//! The checker replays the **whole original file** itself, finds the stop point
//! itself, and replays the plan from an unknown machine state. A plan is
//! `Proven` only when all of this holds:
//!
//! 1. Every remaining extrusion path appears exactly once, in the original
//!    order, with identical start, end and filament length (compared as whole
//!    millionths of a millimetre, so there is no tolerance to hide in).
//! 2. Every path runs on the head the agreed map allows, at the same
//!    temperature, speed, fan, bed, acceleration, line width and retraction.
//!    An agreed change of material prints at the new spool's own temperature.
//!    Work may be left out only by agreement, only where nothing rests on it,
//!    and never more of the part than is kept.
//! 3. Every other move is an original move in its original place, or a new move
//!    that is safe: above everything printed, or straight down onto the exact
//!    point where the original toolpath continues.
//! 4. The restart begins by lifting, never homes or probes, waits for heat, and
//!    primes each head before that head prints.
//! 5. The file ends with the original ending and every heater off.
//! 6. The slicer settings after the moves are the original ones, except that they
//!    name the loaded spool where it differs, and the closing summary lists
//!    exactly the heads this plan prints with. Firmware reads it.
//!
//! Anything the checker does not understand is a refusal, never a pass.

use std::collections::{HashMap, HashSet};
use std::fmt;

use super::{AllowedHeadMap, BedLimits, HeadSpec, MaterialRules, StopPoint};
use crate::profiles::{all_fields, names_another_grade, parse_polymer_kind, typed_flow_limit};
use crate::sha256::sha256_hex;

/// Millimetres (or degrees, or seconds) times one million.
type Micro = i64;
const MICRO: f64 = 1_000_000.0;
const HEADS: usize = 4;
/// A flow factor of 100%.
const FULL_FLOW: Micro = 100_000_000;
/// New sideways moves must clear the tallest printed point by this much.
const REENTRY_CLEARANCE: Micro = 2_000_000;
const MAX_COUNTEREXAMPLES: usize = 24;
/// The last line of every plan. Without it the file may have been cut short.
pub const END_OF_PLAN: &str = "; Drawplate: end of plan";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Proven,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Violation {
    /// An original path is missing from the plan.
    MissingPath,
    /// The plan extrudes a path the original does not have.
    ExtraPath,
    /// A path is printed more than once.
    DuplicatePath,
    /// Paths are printed in a different order.
    OrderChanged,
    /// A head that is dead or not available is used.
    ForbiddenHead,
    /// A head or material swap that the agreed map does not list.
    Material,
    Temperature,
    /// Outside the printable box.
    OutOfBounds,
    /// A non-printing move that is neither original nor safe.
    UnsafeMove,
    /// Homing, probing, start-up macros, or anything the checker cannot model.
    UnsafeCommand,
    /// Speed, fan, bed, acceleration, object or line-label settings differ.
    Process,
    /// Filament is not pushed back to the nozzle the way the original did it.
    Retraction,
    /// Dropped work was not agreed, or something rests on it.
    UnsafeDrop,
    /// The file stops early or leaves a heater on.
    Ending,
    /// The original file or the request itself cannot be judged.
    Unprovable,
}

/// One concrete reason for a refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counterexample {
    pub kind: Violation,
    /// 1-based line in the plan, when there is one.
    pub plan_line: Option<usize>,
    /// 1-based line in the original, when there is one.
    pub original_line: Option<usize>,
    pub detail: String,
}

impl fmt::Display for Counterexample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.detail)?;
        if let Some(line) = self.plan_line {
            write!(f, " [plan line {line}]")?;
        }
        if let Some(line) = self.original_line {
            write!(f, " [original line {line}]")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofCertificate {
    pub verdict: Verdict,
    /// Extrusion paths the original still had to print.
    pub required_segments: usize,
    pub matched_segments: usize,
    /// Paths left out with the owner's agreement.
    pub dropped_segments: usize,
    /// Paths printed by a different head than the original used.
    pub substituted_segments: usize,
    /// Missing plus extra paths.
    pub unmatched_segments: usize,
    pub duplicate_segments: usize,
    pub order_violations: usize,
    pub forbidden_heads: usize,
    pub material_violations: usize,
    pub temp_violations: usize,
    pub bound_violations: usize,
    pub motion_violations: usize,
    pub command_violations: usize,
    pub process_violations: usize,
    pub retraction_violations: usize,
    pub drop_violations: usize,
    pub ending_violations: usize,
    pub unprovable: usize,
    /// The first few concrete reasons, in discovery order.
    pub counterexamples: Vec<Counterexample>,
    /// Digest over the original, stop point, plan, agreed map, rules, spools
    /// and limits. Changing any of them changes this value.
    pub sha256_plan_digest: String,
}

impl ProofCertificate {
    pub fn is_proven(&self) -> bool {
        self.verdict == Verdict::Proven
    }

    pub fn count(&self, kind: Violation) -> usize {
        match kind {
            Violation::MissingPath | Violation::ExtraPath => self.unmatched_segments,
            Violation::DuplicatePath => self.duplicate_segments,
            Violation::OrderChanged => self.order_violations,
            Violation::ForbiddenHead => self.forbidden_heads,
            Violation::Material => self.material_violations,
            Violation::Temperature => self.temp_violations,
            Violation::OutOfBounds => self.bound_violations,
            Violation::UnsafeMove => self.motion_violations,
            Violation::UnsafeCommand => self.command_violations,
            Violation::Process => self.process_violations,
            Violation::Retraction => self.retraction_violations,
            Violation::UnsafeDrop => self.drop_violations,
            Violation::Ending => self.ending_violations,
            Violation::Unprovable => self.unprovable,
        }
    }

    fn blank(required: usize) -> Self {
        Self {
            verdict: Verdict::Refused,
            required_segments: required,
            matched_segments: 0,
            dropped_segments: 0,
            substituted_segments: 0,
            unmatched_segments: 0,
            duplicate_segments: 0,
            order_violations: 0,
            forbidden_heads: 0,
            material_violations: 0,
            temp_violations: 0,
            bound_violations: 0,
            motion_violations: 0,
            command_violations: 0,
            process_violations: 0,
            retraction_violations: 0,
            drop_violations: 0,
            ending_violations: 0,
            unprovable: 0,
            counterexamples: Vec::new(),
            sha256_plan_digest: String::new(),
        }
    }

    fn add(
        &mut self,
        kind: Violation,
        plan_line: Option<usize>,
        original_line: Option<usize>,
        detail: impl Into<String>,
    ) {
        let slot = match kind {
            Violation::MissingPath | Violation::ExtraPath => &mut self.unmatched_segments,
            Violation::DuplicatePath => &mut self.duplicate_segments,
            Violation::OrderChanged => &mut self.order_violations,
            Violation::ForbiddenHead => &mut self.forbidden_heads,
            Violation::Material => &mut self.material_violations,
            Violation::Temperature => &mut self.temp_violations,
            Violation::OutOfBounds => &mut self.bound_violations,
            Violation::UnsafeMove => &mut self.motion_violations,
            Violation::UnsafeCommand => &mut self.command_violations,
            Violation::Process => &mut self.process_violations,
            Violation::Retraction => &mut self.retraction_violations,
            Violation::UnsafeDrop => &mut self.drop_violations,
            Violation::Ending => &mut self.ending_violations,
            Violation::Unprovable => &mut self.unprovable,
        };
        *slot += 1;
        if self.counterexamples.len() < MAX_COUNTEREXAMPLES {
            self.counterexamples.push(Counterexample {
                kind,
                plan_line: plan_line.map(|line| line + 1),
                original_line: original_line.map(|line| line + 1),
                detail: detail.into(),
            });
        }
    }

    fn has_findings(&self) -> bool {
        self.unmatched_segments
            + self.duplicate_segments
            + self.order_violations
            + self.forbidden_heads
            + self.material_violations
            + self.temp_violations
            + self.bound_violations
            + self.motion_violations
            + self.command_violations
            + self.process_violations
            + self.retraction_violations
            + self.drop_violations
            + self.ending_violations
            + self.unprovable
            > 0
    }
}

/// The agreed facts a plan is judged against.
#[derive(Clone, Copy, Debug)]
pub struct Agreement<'a> {
    pub heads: &'a [HeadSpec],
    pub map: &'a AllowedHeadMap,
    pub rules: &'a MaterialRules,
    pub limits: &'a BedLimits,
}

// ---------------------------------------------------------------- replay ----

type Xyz = [Option<Micro>; 3];

/// Settings in force while a path is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Context {
    feed: Option<Micro>,
    speed_factor: Option<Micro>,
    flow_factor: Option<Micro>,
    fans: [Option<Micro>; HEADS],
    bed: Option<Micro>,
    accel: Option<(u8, Micro)>,
    accel_to_decel: Option<Micro>,
    corner: Option<Micro>,
    velocity: Option<Micro>,
    role: u64,
    width: Option<Micro>,
    height: Option<Micro>,
    object: u64,
}

#[derive(Clone, Copy, Debug)]
struct Path {
    line: usize,
    start: Xyz,
    end: Xyz,
    e: Micro,
    head: Option<u8>,
    temp: Option<Micro>,
    temp_waited: bool,
    /// Filament still pulled back when this path starts.
    pulled_back: Micro,
    /// Extra filament pushed out since this head last printed.
    pushed_out: Micro,
    primed: bool,
    bed_waited: bool,
    support: bool,
    interface: bool,
    /// Part of the object itself: not support, tower, skirt or brim.
    model: bool,
    context: Context,
    /// Index of the first non-printing action after the previous path.
    gap_from: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Move,
    /// Arc travel: direction, I, J and P.
    Arc(bool, Micro, Micro, Micro),
    Tool,
    Prime,
    Dwell(Micro),
    /// Homing, with a bit per axis.
    Home(u8),
    MotorsOff,
    EndMacro,
}

/// Anything other than a printing path that moves the machine or filament.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Action {
    kind: Kind,
    start: Xyz,
    end: Xyz,
    e: Micro,
    feed: Option<Micro>,
    /// Filament pushed out beyond refilling what was pulled back.
    spilled: Micro,
    line: usize,
}

impl Action {
    fn same(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.start == other.start
            && self.end == other.end
            && self.e == other.e
            && self.feed == other.feed
    }

    /// The same action, or the same action flown higher.
    fn same_or_higher(&self, original: &Self) -> bool {
        let at_least = |a: Option<Micro>, b: Option<Micro>| match (a, b) {
            (Some(a), Some(b)) => a >= b,
            (a, b) => a == b,
        };
        self.kind == original.kind
            && self.start[..2] == original.start[..2]
            && self.end[..2] == original.end[..2]
            && at_least(self.start[2], original.start[2])
            && at_least(self.end[2], original.end[2])
            && self.e == original.e
            && self.feed == original.feed
    }

    fn moves_sideways(&self) -> bool {
        self.start[..2] != self.end[..2] || matches!(self.kind, Kind::Arc(..))
    }
}

#[derive(Clone, Debug)]
struct Problem {
    line: usize,
    kind: Violation,
    detail: String,
}

/// Which file is being replayed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Original,
    Plan,
}

#[derive(Default)]
struct Replay {
    paths: Vec<Path>,
    actions: Vec<Action>,
    problems: Vec<Problem>,
    /// Line index of each layer marker, with the height it announces.
    layers: Vec<(usize, Option<Micro>)>,
    /// Printing-time commands that are not allowed once printing is under way.
    startup_lines: Vec<(usize, String)>,
    defined_objects: HashSet<u64>,
    /// Objects used before being defined.
    undefined_objects: Vec<(usize, u64)>,
    line_count: usize,
    bed_targets: Vec<(usize, Micro)>,
    /// Relative moves along an axis whose position is not known. Start and end
    /// are both unknown, so nothing later can tell how far they go.
    unplaced: Vec<usize>,
    /// `; key = value` comments, in file order.
    settings: Vec<(usize, String, String)>,
    /// Lines holding [`END_OF_PLAN`], and the last line holding a command.
    end_markers: Vec<usize>,
    last_command: usize,
    final_heat: [Option<Micro>; HEADS],
    final_bed: Option<Micro>,
}

struct Machine<'a> {
    side: Side,
    agreement: Option<&'a Agreement<'a>>,
    out: Replay,
    pos: Xyz,
    absolute: Option<bool>,
    relative_e: Option<bool>,
    millimetres: bool,
    /// The filament position that `M82` moves are measured from. `None` when the file does not
    /// settle it.
    e_pos: Option<Micro>,
    head: Option<u8>,
    heat: [Option<Micro>; HEADS],
    heat_waited: [bool; HEADS],
    bed_waited: bool,
    pulled_back: [Micro; HEADS],
    pushed_out: [Micro; HEADS],
    primed: [bool; HEADS],
    context: Context,
    saved_speed: Option<Micro>,
    support: bool,
    interface: bool,
    model: bool,
    motors_off: bool,
    /// Number of actions seen when the last path was printed.
    gap_marker: usize,
}

fn fnv(text: &str) -> u64 {
    text.trim()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Exact decimal reader. No exponents, no trailing junk, at most six decimals
/// kept (more digits are refused rather than rounded).
fn read_decimal(text: &str) -> Option<Micro> {
    let bytes = text.as_bytes();
    let (negative, digits) = match bytes.first()? {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    let mut value: Micro = 0;
    let mut decimals: Option<u32> = None;
    let mut seen = false;
    for &byte in digits {
        match byte {
            b'0'..=b'9' => {
                seen = true;
                if let Some(count) = &mut decimals {
                    *count += 1;
                    if *count > 6 {
                        if byte != b'0' {
                            return None;
                        }
                        continue;
                    }
                }
                value = value
                    .checked_mul(10)?
                    .checked_add(Micro::from(byte - b'0'))?;
            }
            b'.' if decimals.is_none() => decimals = Some(0),
            _ => return None,
        }
    }
    if !seen {
        return None;
    }
    for _ in decimals.unwrap_or(0).min(6)..6 {
        value = value.checked_mul(10)?;
    }
    // Far beyond any printer; keeps later sums from overflowing.
    if value > 1_000_000_000_000 {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// Words of a classic command, indexed by letter.
struct Words([Option<Micro>; 26]);

impl Words {
    fn read(text: &str) -> Option<Self> {
        let mut words = [None; 26];
        let mut rest = text.trim_start();
        while let Some(letter) = rest.bytes().next() {
            let slot = letter.to_ascii_uppercase().checked_sub(b'A')?;
            let slot = words.get_mut(usize::from(slot))?;
            let tail = &rest[1..];
            let end = tail
                .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
                .unwrap_or(tail.len());
            if slot.is_some() {
                return None;
            }
            *slot = Some(read_decimal(&tail[..end])?);
            rest = tail[end..].trim_start();
        }
        Some(Self(words))
    }

    fn get(&self, letter: u8) -> Option<Micro> {
        self.0[usize::from(letter - b'A')]
    }

    /// True when only the listed letters are present.
    fn only(&self, letters: &[u8]) -> bool {
        (b'A'..=b'Z').all(|l| self.get(l).is_none() || letters.contains(&l))
    }
}

fn as_head(value: Micro) -> Option<u8> {
    let whole = value / 1_000_000;
    (value % 1_000_000 == 0 && (0..HEADS as Micro).contains(&whole)).then_some(whole as u8)
}

fn show(value: Option<Micro>) -> String {
    value.map_or_else(|| "unset".to_string(), |v| format!("{}", v as f64 / MICRO))
}

fn show_point(point: &Xyz) -> String {
    format!(
        "X{} Y{} Z{}",
        show(point[0]),
        show(point[1]),
        show(point[2])
    )
}

impl<'a> Machine<'a> {
    fn new(side: Side, agreement: Option<&'a Agreement<'a>>) -> Self {
        let original = side == Side::Original;
        Self {
            side,
            agreement,
            out: Replay::default(),
            pos: [None; 3],
            // A plan must say how its numbers are to be read. An original may
            // rely on the usual defaults.
            absolute: original.then_some(true),
            relative_e: original.then_some(false),
            millimetres: original,
            // The interrupted job may have left the filament position anywhere.
            e_pos: original.then_some(0),
            head: None,
            heat: [None; HEADS],
            heat_waited: [false; HEADS],
            bed_waited: false,
            pulled_back: [0; HEADS],
            pushed_out: [0; HEADS],
            primed: [false; HEADS],
            context: Context {
                speed_factor: Some(100_000_000),
                flow_factor: original.then_some(FULL_FLOW),
                ..Context::default()
            },
            saved_speed: None,
            support: false,
            interface: false,
            model: false,
            motors_off: false,
            gap_marker: 0,
        }
    }

    fn problem(&mut self, line: usize, kind: Violation, detail: impl Into<String>) {
        self.out.problems.push(Problem {
            line,
            kind,
            detail: detail.into(),
        });
    }

    fn act(&mut self, line: usize, kind: Kind) {
        self.out.actions.push(Action {
            kind,
            start: self.pos,
            end: self.pos,
            e: 0,
            feed: None,
            spilled: 0,
            line,
        });
    }

    fn spool(&self, head: u8) -> Option<&'a HeadSpec> {
        self.agreement?.heads.iter().find(|spec| spec.head == head)
    }

    fn run(mut self, text: &str) -> Replay {
        let mut count = 0;
        for (line, raw) in text.lines().enumerate() {
            count = line + 1;
            let raw = raw.trim();
            if self.side == Side::Plan && raw.bytes().any(|b| b < b' ' && b != b'\t') {
                // Something else may read this as more than one line.
                self.problem(line, Violation::UnsafeCommand, "hidden control character");
            }
            if raw == END_OF_PLAN {
                self.out.end_markers.push(line);
            }
            if let Some(comment) = raw.strip_prefix(';') {
                self.comment(line, comment);
                continue;
            }
            let code = raw.split(';').next().unwrap_or("").trim_end();
            if !code.is_empty() {
                self.out.last_command = line;
            }
            if !code.is_empty() && !self.command(line, code) {
                let kind = if self.side == Side::Plan {
                    Violation::UnsafeCommand
                } else {
                    Violation::Unprovable
                };
                self.problem(line, kind, format!("cannot model \"{}\"", clip(code)));
            }
        }
        self.out.line_count = count;
        self.out.final_heat = self.heat;
        self.out.final_bed = self.context.bed;
        self.out
    }

    fn comment(&mut self, line: usize, comment: &str) {
        if let Some(role) = comment.strip_prefix("TYPE:") {
            self.context.role = fnv(role);
            let role = role.trim().to_ascii_lowercase();
            self.support = role.starts_with("support");
            self.interface = role == "support interface";
            self.model = !self.support
                && !matches!(role.as_str(), "prime tower" | "skirt" | "brim" | "custom");
        } else if let Some(width) = comment.strip_prefix("WIDTH:") {
            self.context.width = read_decimal(width.trim());
        } else if let Some(height) = comment.strip_prefix("HEIGHT:") {
            self.context.height = read_decimal(height.trim());
        } else if comment.trim() == "LAYER_CHANGE" {
            self.out.layers.push((line, None));
        } else if let Some((key, value)) = comment.split_once(" = ") {
            self.out
                .settings
                .push((line, key.trim().to_owned(), value.trim().to_owned()));
        } else if let (Some(z), Some((_, height @ None))) =
            (comment.strip_prefix("Z:"), self.out.layers.last_mut())
        {
            *height = read_decimal(z.trim());
        }
    }

    /// Returns false when the command is not understood.
    fn command(&mut self, line: usize, code: &str) -> bool {
        let bytes = code.as_bytes();
        let classic = matches!(bytes[0].to_ascii_uppercase(), b'G' | b'M' | b'T')
            && bytes.get(1).is_some_and(u8::is_ascii_digit);
        if !classic {
            return self.macro_command(line, code);
        }
        let digits = code[1..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(code.len(), |at| at + 1);
        let Ok(number) = code[1..digits].parse::<u32>() else {
            return false;
        };
        // M117 carries free text.
        if bytes[0].eq_ignore_ascii_case(&b'M') && number == 117 {
            return true;
        }
        let words = Words::read(&code[digits..]);
        // `M220 B` and `M220 R` carry bare letters.
        if bytes[0].eq_ignore_ascii_case(&b'M') && number == 220 {
            match code[digits..].trim() {
                "B" => {
                    self.saved_speed = self.context.speed_factor;
                    return true;
                }
                "R" => {
                    if let Some(saved) = self.saved_speed.take() {
                        self.context.speed_factor = Some(saved);
                        return true;
                    }
                    return false;
                }
                _ => {}
            }
        }
        if bytes[0].eq_ignore_ascii_case(&b'G') && number == 28 {
            return self.home(line, &code[digits..]);
        }
        let Some(words) = words else { return false };
        match (bytes[0].to_ascii_uppercase(), number) {
            (b'G', 0..=3) => self.motion(line, number, &words),
            (b'G', 4) => {
                let Some(time) = words
                    .get(b'P')
                    .map(|ms| ms / 1000)
                    .or_else(|| words.get(b'S'))
                else {
                    return false;
                };
                self.act(line, Kind::Dwell(time));
                words.only(b"PS")
            }
            (b'G', 17) => words.only(b""),
            (b'G', 21) => {
                self.millimetres = true;
                words.only(b"")
            }
            (b'G', 90) => {
                self.absolute = Some(true);
                words.only(b"")
            }
            (b'G', 91) => {
                self.absolute = Some(false);
                words.only(b"")
            }
            (b'G', 92) => match words.get(b'E') {
                Some(e) if words.only(b"E") => {
                    self.e_pos = Some(e);
                    true
                }
                _ => false,
            },
            (b'M', 82) => {
                self.relative_e = Some(false);
                words.only(b"")
            }
            (b'M', 83) => {
                self.relative_e = Some(true);
                words.only(b"")
            }
            (b'M', 73) | (b'M', 400) => true,
            (b'M', 18) | (b'M', 84) => {
                self.motors_off = true;
                self.act(line, Kind::MotorsOff);
                words.only(b"")
            }
            (b'M', 104) | (b'M', 109) => self.heater(line, number == 109, &words),
            (b'M', 140) | (b'M', 190) => {
                let Some(target) = words.get(b'S') else {
                    return false;
                };
                if self.context.bed != Some(target) {
                    self.bed_waited = false;
                }
                self.context.bed = Some(target);
                self.out.bed_targets.push((line, target));
                self.bed_waited |= number == 190;
                words.only(b"S")
            }
            (b'M', 106) | (b'M', 107) => {
                let fan = words.get(b'P').map_or(Some(0), as_head);
                let speed = if number == 107 {
                    Some(0)
                } else {
                    words.get(b'S')
                };
                let (Some(fan), Some(speed)) = (fan, speed) else {
                    return false;
                };
                self.context.fans[usize::from(fan)] = Some(speed);
                words.only(b"PS")
            }
            (b'M', 204) => match words.get(b'S') {
                Some(accel) if words.only(b"S") => {
                    self.context.accel = Some((1, accel));
                    true
                }
                _ => false,
            },
            (b'M', 220) => match words.get(b'S') {
                Some(factor) if words.only(b"S") && factor > 0 => {
                    self.context.speed_factor = Some(factor);
                    true
                }
                _ => false,
            },
            (b'M', 221) => match words.get(b'S') {
                Some(factor) if words.only(b"S") && factor > 0 => {
                    self.context.flow_factor = Some(factor);
                    true
                }
                _ => false,
            },
            (b'T', head) => {
                let Some(head) = as_head(Micro::from(head) * 1_000_000) else {
                    return false;
                };
                self.act(line, Kind::Tool);
                self.allowed_head(line, head, "selects");
                self.take_head(head);
                // Count extra filament per visit: when one real head does the
                // work of two, a leftover from one job is not the other's.
                self.pushed_out[usize::from(head)] = 0;
                // The changer decides where the new nozzle ends up.
                self.pos[0] = None;
                self.pos[1] = None;
                words.only(b"")
            }
            _ => false,
        }
    }

    /// The U1 starts the new head at 100% flow and filament position 0. Picking the head that is
    /// already active changes neither.
    fn take_head(&mut self, head: u8) {
        // A whole job starts with Head 1 active. Nobody says which head a plan finds.
        let active = match self.side {
            Side::Original => Some(self.head.unwrap_or(0)),
            Side::Plan => self.head,
        };
        if active.is_none() {
            // Maybe a change, maybe not. Only what holds either way is known.
            self.context.flow_factor = self.context.flow_factor.filter(|&f| f == FULL_FLOW);
            self.e_pos = self.e_pos.filter(|&e| e == 0);
        } else if active != Some(head) {
            self.context.flow_factor = Some(FULL_FLOW);
            self.e_pos = Some(0);
        }
        self.head = Some(head);
    }

    fn allowed_head(&mut self, line: usize, head: u8, verb: &str) {
        let Some(agreement) = self.agreement else {
            return;
        };
        let name = head + 1;
        if head == agreement.map.dead_head {
            self.problem(
                line,
                Violation::ForbiddenHead,
                format!("{verb} dead Head {name}"),
            );
        } else if self.spool(head).is_none() {
            self.problem(
                line,
                Violation::ForbiddenHead,
                format!("{verb} Head {name}, which is not on the list of working heads"),
            );
        }
    }

    fn heater(&mut self, line: usize, wait: bool, words: &Words) -> bool {
        let Some(target) = words.get(b'S') else {
            return false;
        };
        let head = match words.get(b'T') {
            Some(value) => as_head(value),
            None => self.head,
        };
        let Some(head) = head else { return false };
        // Turning a dead head's heater off is the one reference allowed to it.
        if target != 0 {
            self.allowed_head(line, head, "heats");
            let too_hot = |spec: &&HeadSpec| target as f64 > spec.temp_max_c * MICRO;
            if let Some(spec) = self.spool(head).filter(too_hot) {
                self.problem(
                    line,
                    Violation::Temperature,
                    format!("heats {} to {} C", spec.material, show(Some(target))),
                );
            }
        }
        let slot = usize::from(head);
        if self.heat[slot] != Some(target) {
            self.heat_waited[slot] = false;
        }
        self.heat[slot] = Some(target);
        self.heat_waited[slot] |= wait;
        words.only(b"STA")
    }

    fn home(&mut self, line: usize, args: &str) -> bool {
        let mut axes = 0u8;
        for word in args.split_whitespace() {
            axes |= match word.as_bytes()[0].to_ascii_uppercase() {
                b'X' => 1,
                b'Y' => 2,
                b'Z' => 4,
                b'I' | b'J' => 0,
                _ => return false,
            };
        }
        let axes = if axes == 0 { 7 } else { axes };
        self.act(line, Kind::Home(axes));
        for (axis, at) in self.pos.iter_mut().enumerate() {
            if axes & (1 << axis) != 0 {
                *at = None;
            }
        }
        true
    }

    fn motion(&mut self, line: usize, number: u32, words: &Words) -> bool {
        let arc = number >= 2;
        if !words.only(if arc { b"XYZEFIJP" } else { b"XYZEF" }) {
            return false;
        }
        let (Some(absolute), Some(relative_e)) = (self.absolute, self.relative_e) else {
            self.problem(
                line,
                Violation::UnsafeCommand,
                "moves before saying how positions are measured",
            );
            return true;
        };
        if !self.millimetres {
            self.problem(line, Violation::UnsafeCommand, "moves before setting units");
        }
        if let Some(feed) = words.get(b'F') {
            if feed <= 0 {
                return false;
            }
            self.context.feed = Some(feed);
        }
        let start = self.pos;
        let mut end = start;
        let mut addressed = false;
        let mut unplaced = false;
        for (axis, letter) in b"XYZ".iter().copied().enumerate() {
            if let Some(value) = words.get(letter) {
                addressed = true;
                unplaced |= !absolute && value != 0 && start[axis].is_none();
                end[axis] = if absolute {
                    Some(value)
                } else {
                    start[axis].map(|from| from + value)
                };
            }
        }
        let e = match words.get(b'E') {
            None => 0,
            Some(value) if relative_e || !absolute => {
                self.e_pos = self.e_pos.map(|from| from + value);
                value
            }
            Some(value) => match self.e_pos.replace(value) {
                Some(from) => value - from,
                None => {
                    self.problem(
                        line,
                        Violation::UnsafeCommand,
                        "moves filament to a position before saying where it is",
                    );
                    0
                }
            },
        };
        if !addressed && e == 0 && !arc {
            return true; // Speed-only line.
        }
        if self.motors_off {
            self.problem(line, Violation::UnsafeMove, "moves after motors are off");
        }
        if unplaced || (arc && (start[0].is_none() || start[1].is_none())) {
            self.out.unplaced.push(line);
        }
        self.pos = end;
        self.check_bounds(line, &start, &end, words, arc);
        if e != 0 {
            self.check_filament_move(line);
        }
        let head = self.head;
        let slot = usize::from(head.unwrap_or(0));

        if e > 0 && (start != end || arc) {
            if arc {
                return false; // Printed arcs are not modelled.
            }
            self.out.paths.push(Path {
                line,
                start,
                end,
                e,
                head,
                temp: self.heat[slot],
                temp_waited: self.heat_waited[slot],
                pulled_back: self.pulled_back[slot],
                pushed_out: self.pushed_out[slot],
                primed: self.primed[slot],
                bed_waited: self.bed_waited,
                support: self.support,
                interface: self.interface,
                model: self.model,
                context: self.context,
                gap_from: self.gap_marker,
            });
            // Plastic pushed through while pulled back refills the nozzle first.
            self.pulled_back[slot] = (self.pulled_back[slot] - e).max(0);
            self.pushed_out[slot] = 0;
            self.gap_marker = self.out.actions.len();
            return true;
        }

        let mut spilled = 0;
        if e != 0 {
            let balance = self.pulled_back[slot] - e;
            self.pulled_back[slot] = balance.max(0);
            spilled = (-balance).max(0);
            self.pushed_out[slot] += spilled;
        }
        let kind = if arc {
            Kind::Arc(
                number == 2,
                words.get(b'I').unwrap_or(0),
                words.get(b'J').unwrap_or(0),
                words.get(b'P').unwrap_or(0),
            )
        } else {
            Kind::Move
        };
        self.out.actions.push(Action {
            kind,
            start,
            end,
            e,
            feed: self.context.feed,
            spilled,
            line,
        });
        true
    }

    fn check_filament_move(&mut self, line: usize) {
        let Some(agreement) = self.agreement else {
            return;
        };
        let Some(head) = self.head else {
            self.problem(
                line,
                Violation::ForbiddenHead,
                "moves filament before choosing a head",
            );
            return;
        };
        if head == agreement.map.dead_head {
            self.problem(
                line,
                Violation::ForbiddenHead,
                format!("moves filament on dead Head {}", head + 1),
            );
        }
        if let Some(spec) = self.spool(head) {
            let heat = self.heat[usize::from(head)];
            if heat.is_none_or(|heat| heat < (spec.temp_min_c * MICRO) as Micro) {
                self.problem(
                    line,
                    Violation::Temperature,
                    format!("moves {} filament at {} C", spec.material, show(heat)),
                );
            }
        }
    }

    fn check_bounds(&mut self, line: usize, start: &Xyz, end: &Xyz, words: &Words, arc: bool) {
        let Some(agreement) = self.agreement else {
            return;
        };
        let limits = agreement.limits;
        let edge = |v: f64| (v * MICRO).round() as Micro;
        let (x0, x1) = (edge(limits.min_x), edge(limits.max_x));
        let (y0, y1) = (edge(limits.min_y), edge(limits.max_y));
        let outside = |v: Option<Micro>, lo, hi| v.is_some_and(|v| v < lo || v > hi);
        let mut bad = outside(end[0], x0, x1)
            || outside(end[1], y0, y1)
            || outside(end[2], 0, edge(limits.max_z));
        if let (true, Some(x), Some(y)) = (arc, start[0], start[1]) {
            let (i, j) = (words.get(b'I').unwrap_or(0), words.get(b'J').unwrap_or(0));
            // Rounded up: the full circle must fit.
            let radius = (i as f64).hypot(j as f64).ceil() as Micro;
            bad |= x + i - radius < x0
                || x + i + radius > x1
                || y + j - radius < y0
                || y + j + radius > y1;
        }
        if bad {
            let detail = format!("moves to {}", show_point(end));
            self.problem(line, Violation::OutOfBounds, detail);
        }
    }

    fn macro_command(&mut self, line: usize, code: &str) -> bool {
        let mut parts = code.split_whitespace();
        let name = parts.next().unwrap_or("").to_ascii_uppercase();
        let args: Vec<(String, &str)> = parts
            .filter_map(|part| part.split_once('='))
            .map(|(key, value)| (key.to_ascii_uppercase(), value))
            .collect();
        let named = |key: &str| args.iter().find(|(k, _)| k == key).map(|(_, value)| *value);
        match name.as_str() {
            "SET_VELOCITY_LIMIT" => {
                for (key, value) in &args {
                    let Some(value) = read_decimal(value) else {
                        return false;
                    };
                    match key.as_str() {
                        "ACCEL" => self.context.accel = Some((0, value)),
                        "ACCEL_TO_DECEL" => self.context.accel_to_decel = Some(value),
                        "SQUARE_CORNER_VELOCITY" => self.context.corner = Some(value),
                        "VELOCITY" => self.context.velocity = Some(value),
                        _ => return false,
                    }
                }
                !args.is_empty()
            }
            "SET_PRINT_STATS_INFO" => true,
            "EXCLUDE_OBJECT_DEFINE" => match named("NAME") {
                Some(object) => {
                    self.out.defined_objects.insert(fnv(object));
                    true
                }
                None => false,
            },
            "EXCLUDE_OBJECT_START" => match named("NAME") {
                Some(object) => {
                    let object = fnv(object);
                    self.context.object = object;
                    if !self.out.defined_objects.contains(&object) {
                        self.out.undefined_objects.push((line, object));
                    }
                    true
                }
                None => false,
            },
            "EXCLUDE_OBJECT_END" => {
                self.context.object = 0;
                true
            }
            "SM_PRINT_PREEXTRUDE_FILAMENT" => {
                let Some(head) = named("INDEX").and_then(read_decimal).and_then(as_head) else {
                    return false;
                };
                self.act(line, Kind::Prime);
                self.allowed_head(line, head, "primes");
                if self.head != Some(head) {
                    self.problem(
                        line,
                        Violation::Material,
                        format!("primes Head {} while another head is active", head + 1),
                    );
                }
                self.check_filament_move(line);
                let slot = usize::from(head);
                if self.side == Side::Plan && !self.heat_waited[slot] {
                    self.problem(
                        line,
                        Violation::Temperature,
                        format!("primes Head {} without waiting for heat", head + 1),
                    );
                }
                self.pulled_back[slot] = 0;
                self.pushed_out[slot] = 0;
                self.primed[slot] = true;
                self.pos[0] = None;
                self.pos[1] = None;
                true
            }
            "PRINT_END" => {
                self.act(line, Kind::EndMacro);
                true
            }
            // Session helpers: harmless inside the job that started them, but a
            // new file never started them.
            "TIMELAPSE_TAKE_FRAME" | "TIMELAPSE_STOP" | "DEFECT_DETECTION_DETECT" => {
                if self.side == Side::Plan {
                    self.problem(
                        line,
                        Violation::UnsafeCommand,
                        format!("{name} belongs to the original job"),
                    );
                }
                true
            }
            // Start-up work. Fine before the first layer of the original,
            // never fine once there is a part on the bed.
            "PRINT_START"
            | "TIMELAPSE_START"
            | "DEFECT_DETECTION_START"
            | "DEFECT_DETECT_NOODLE_FIRST"
            | "DEFECT_DETECTION_DETECT_BED"
            | "SET_PURIFIER_MODE"
            | "SM_PRINT_CHECK_SWITCH_EXTRUDER"
            | "SM_PRINT_EXTRUDER_PREHEAT"
            | "SM_PRINT_AUTO_FEED"
            | "SM_PRINT_FLOW_CALIBRATE"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION"
            | "MOVE_TO_XY_IDLE_POSITION_EXTRUDER"
            | "ROUGHLY_CLEAN_NOZZLE"
            | "ROUGHLY_CLEAN_NOZZLE_WITH_DISCARD"
            | "FINELY_CLEAN_NOZZLE_STAGE_1"
            | "FINELY_CLEAN_NOZZLE_STAGE_2"
            | "DETECT_BED_PLATE"
            | "WAIT_CHAMBER_TEMP"
            | "BED_MESH_CALIBRATE" => {
                self.pos[0] = None;
                self.pos[1] = None;
                self.out.startup_lines.push((line, name));
                true
            }
            _ => false,
        }
    }
}

fn clip(text: &str) -> String {
    text.chars().take(60).collect()
}

// ------------------------------------------------------------- the proof ----

/// An original file replayed once, ready to judge many plans.
pub struct PreparedOriginal {
    replay: Replay,
    digest: String,
}

/// Judge `replanned_gcode` against a stand-alone slice of remaining work.
///
/// The slice must carry its own starting state. When it was cut out of a longer
/// file, prefer [`PreparedOriginal::prove`], which works the state and the cut
/// out from the full original instead of trusting whoever made the slice.
pub fn prove(
    original_remaining_gcode: &str,
    replanned_gcode: &str,
    allowed_head_map: &AllowedHeadMap,
    heads: &[HeadSpec],
    material_compat_rules: &MaterialRules,
    bed_limits: &BedLimits,
) -> ProofCertificate {
    PreparedOriginal::new(original_remaining_gcode).prove(
        StopPoint::Line(0),
        replanned_gcode,
        &Agreement {
            heads,
            map: allowed_head_map,
            rules: material_compat_rules,
            limits: bed_limits,
        },
    )
}

impl PreparedOriginal {
    pub fn new(full_original_gcode: &str) -> Self {
        Self {
            replay: Machine::new(Side::Original, None).run(full_original_gcode),
            digest: sha256_hex(&[full_original_gcode.as_bytes()]),
        }
    }

    /// First line that still has to run, found without asking the planner.
    fn remaining_from(&self, stop: StopPoint) -> Result<usize, String> {
        let layers = &self.replay.layers;
        match stop {
            StopPoint::Line(done) if done < self.replay.line_count => Ok(done),
            StopPoint::Line(_) => Err("the stop line is past the end of the file".into()),
            StopPoint::Layer(0) => Err("no layer is finished, so there is no part to save".into()),
            StopPoint::Layer(done) => layers
                .get(done as usize)
                .map(|(line, _)| *line)
                .ok_or_else(|| format!("the file has no layer after layer {done}")),
            StopPoint::ZHeight(z) => {
                if !z.is_finite() || z <= 0.0 {
                    return Err("the stop height is not a real height".into());
                }
                let z = (z * MICRO).round() as Micro;
                let mut heights = Vec::with_capacity(layers.len());
                for (line, height) in layers {
                    let Some(height) = height else {
                        return Err(format!("layer marker on line {} has no height", line + 1));
                    };
                    heights.push((*line, *height));
                }
                let split = heights.partition_point(|(_, height)| *height <= z);
                let (below, above) = heights.split_at(split);
                if below.is_empty() || above.is_empty() {
                    return Err("the stop height leaves nothing printed or nothing to print".into());
                }
                if above.iter().any(|(_, height)| *height <= z)
                    || below.iter().any(|(_, height)| *height > z)
                {
                    return Err("this file returns to lower heights; stop by layer or line".into());
                }
                Ok(above[0].0)
            }
        }
    }

    /// Prove or refuse one plan.
    pub fn prove(
        &self,
        stop: StopPoint,
        replanned_gcode: &str,
        agreement: &Agreement<'_>,
    ) -> ProofCertificate {
        let mut cert = match self.remaining_from(stop) {
            Ok(cut) => {
                let from = self.replay.paths.partition_point(|path| path.line < cut);
                let mut cert = ProofCertificate::blank(self.replay.paths.len() - from);
                self.judge(cut, from, replanned_gcode, agreement, &mut cert);
                cert
            }
            Err(reason) => {
                let mut cert = ProofCertificate::blank(0);
                cert.add(Violation::Unprovable, None, None, reason);
                cert
            }
        };
        cert.sha256_plan_digest = sha256_hex(&[format!(
            "finish-the-part/v1\noriginal={}\nplan={}\nstop={stop:?}\nheads={:?}\nmap={:?}\nrules={:?}\nlimits={:?}\n",
            self.digest,
            sha256_hex(&[replanned_gcode.as_bytes()]),
            agreement.heads,
            agreement.map,
            agreement.rules,
            agreement.limits,
        )
        .as_bytes()]);
        if !cert.has_findings() {
            cert.verdict = Verdict::Proven;
        }
        cert
    }

    fn judge(
        &self,
        cut: usize,
        from: usize,
        plan_text: &str,
        agreement: &Agreement<'_>,
        cert: &mut ProofCertificate,
    ) {
        let original = &self.replay;
        let required = &original.paths[from..];
        if required.is_empty() {
            cert.add(
                Violation::Unprovable,
                None,
                Some(cut),
                "nothing is left to print",
            );
            return;
        }
        for problem in &original.problems {
            cert.add(
                Violation::Unprovable,
                None,
                Some(problem.line),
                format!("original file: {}", problem.detail),
            );
        }
        for (line, name) in &original.startup_lines {
            if *line >= cut {
                cert.add(
                    Violation::Unprovable,
                    None,
                    Some(*line),
                    format!("original file runs {name} in the remaining work"),
                );
            }
        }
        // Start-up code may feel its way before the cut. Work that is left may not.
        for line in original.unplaced.iter().filter(|line| **line >= cut) {
            cert.add(
                Violation::Unprovable,
                None,
                Some(*line),
                "original file: moves by a distance from an unknown position",
            );
        }
        check_agreement(agreement, cert);

        let plan = Machine::new(Side::Plan, Some(agreement)).run(plan_text);
        for problem in &plan.problems {
            cert.add(
                problem.kind,
                Some(problem.line),
                None,
                problem.detail.clone(),
            );
        }
        for line in &plan.unplaced {
            cert.add(
                Violation::UnsafeMove,
                Some(*line),
                None,
                "moves by a distance from an unknown position",
            );
        }
        for (line, name) in &plan.startup_lines {
            cert.add(
                Violation::UnsafeCommand,
                Some(*line),
                None,
                format!("{name} is start-up work and there is a part on the bed"),
            );
        }
        for (line, object) in &plan.undefined_objects {
            if original.defined_objects.contains(object) {
                cert.add(
                    Violation::Process,
                    Some(*line),
                    None,
                    "names an object whose definition was lost",
                );
            }
        }

        let matches = match_paths(required, &plan.paths, cert);
        self.check_missing(required, &plan.paths, &matches, agreement, cert);
        for (at, matched) in matches.iter().enumerate() {
            if let Some(index) = matched {
                check_path(&required[*index], &plan.paths[at], agreement, cert);
            }
        }
        check_first_use(&plan, cert);
        self.check_until_last_path(cut, &plan, cert);
        self.check_actions(cut, from, &plan, &matches, cert);
        check_settings(original, cut, &plan, agreement, cert);

        for (head, heat) in plan.final_heat.iter().enumerate() {
            if heat.is_some_and(|heat| heat != 0) {
                cert.add(
                    Violation::Ending,
                    None,
                    None,
                    format!("the file ends with Head {} still heating", head + 1),
                );
            }
        }
        if plan.final_bed.is_some_and(|heat| heat != 0) {
            cert.add(
                Violation::Ending,
                None,
                None,
                "the file ends with the bed still heating",
            );
        }
        if !matches!(plan.end_markers[..], [at] if at > plan.last_command) {
            cert.add(
                Violation::Ending,
                None,
                None,
                "the end marker is missing or not at the end",
            );
        }
    }

    /// Things that must not happen at any moment while there is still work,
    /// even if they are undone before the next path.
    fn check_until_last_path(&self, cut: usize, plan: &Replay, cert: &mut ProofCertificate) {
        let Some(last) = plan.paths.last().map(|path| path.line) else {
            return;
        };
        for action in plan.actions.iter().take_while(|action| action.line < last) {
            if matches!(
                action.kind,
                Kind::Home(_) | Kind::MotorsOff | Kind::EndMacro
            ) {
                cert.add(
                    Violation::UnsafeCommand,
                    Some(action.line),
                    None,
                    "homes, releases motors or ends the job before the part is finished",
                );
            }
        }
        // A bed that cools or overheats for a moment can let go of the part.
        // The original's own final "bed off" does not count as a printing value.
        let done = self.replay.paths.last().map_or(0, |path| path.line);
        let targets = &self.replay.bed_targets;
        let targets = &targets[..targets.partition_point(|(line, _)| *line < done)];
        let split = targets.partition_point(|(line, _)| *line < cut);
        let known = &targets[split.saturating_sub(1)..];
        for (line, target) in plan.bed_targets.iter().take_while(|(line, _)| *line < last) {
            if !known.iter().any(|(_, used)| used == target) {
                cert.add(
                    Violation::Temperature,
                    Some(*line),
                    None,
                    format!(
                        "sets the bed to {} C, which the original never does",
                        show(Some(*target))
                    ),
                );
            }
        }
    }

    /// Missing paths are violations unless they are agreed, safe drops.
    fn check_missing(
        &self,
        required: &[Path],
        plan: &[Path],
        matches: &[Option<usize>],
        agreement: &Agreement<'_>,
        cert: &mut ProofCertificate,
    ) {
        let mut found = vec![false; required.len()];
        for index in matches.iter().flatten() {
            found[*index] = true;
        }
        let droppable = |path: &Path| {
            agreement.map.may_drop_dead_head_work && path.head == Some(agreement.map.dead_head)
        };
        let mut dropped = Vec::new();
        for (index, path) in required.iter().enumerate() {
            if found[index] {
                if droppable(path) {
                    // All or nothing: a half-dropped colour is not what anyone agreed to.
                    cert.add(
                        Violation::UnsafeDrop,
                        None,
                        Some(path.line),
                        "prints work that was agreed to be left out",
                    );
                }
            } else if droppable(path) {
                if path.support {
                    cert.add(
                        Violation::UnsafeDrop,
                        None,
                        Some(path.line),
                        "leaves out support that the part needs",
                    );
                }
                dropped.push(*path);
            } else {
                cert.add(
                    Violation::MissingPath,
                    None,
                    Some(path.line),
                    format!(
                        "never prints {} to {}",
                        show_point(&path.start),
                        show_point(&path.end)
                    ),
                );
            }
        }
        cert.dropped_segments = dropped.len();
        if !dropped.is_empty() {
            if plan.is_empty() {
                cert.add(
                    Violation::UnsafeDrop,
                    None,
                    None,
                    "leaves out all remaining work",
                );
            }
            check_nothing_rests_on(&dropped, plan, cert);
            // Leaving out a colour is one thing, leaving out the part another.
            let of_the_part = |paths: &[Path]| -> Micro {
                paths
                    .iter()
                    .filter(|path| path.model)
                    .map(|path| path.e)
                    .sum()
            };
            if of_the_part(&dropped) > of_the_part(plan) {
                cert.add(
                    Violation::UnsafeDrop,
                    None,
                    Some(dropped[0].line),
                    "leaves out more of the part than it prints",
                );
            }
        }
    }

    /// Every action between two paths must be the original one or a safe new one.
    fn check_actions(
        &self,
        cut: usize,
        from: usize,
        plan: &Replay,
        matches: &[Option<usize>],
        cert: &mut ProofCertificate,
    ) {
        let original = &self.replay;
        let required = &original.paths[from..];
        let first_action = original.actions.partition_point(|action| action.line < cut);
        // Original actions leading up to required path `index` (or the ending).
        let lead_in = |index: usize| -> &[Action] {
            let (start, end) = match required.get(index) {
                Some(path) => (
                    path.gap_from,
                    original
                        .actions
                        .partition_point(|action| action.line < path.line),
                ),
                None => (
                    original
                        .actions
                        .partition_point(|action| action.line < required[index - 1].line),
                    original.actions.len(),
                ),
            };
            &original.actions[start.max(first_action).min(end)..end]
        };

        let mut tallest = original.paths[..from]
            .iter()
            .filter_map(|path| path.end[2].max(path.start[2]))
            .max()
            .unwrap_or(0);
        let mut previous: Option<usize> = None;
        for at in 0..=plan.paths.len() {
            let (gap, target, begins_at) = match plan.paths.get(at) {
                Some(path) => {
                    let end = plan
                        .actions
                        .partition_point(|action| action.line < path.line);
                    let Some(index) = matches[at] else {
                        // Already reported as an extra or duplicate path.
                        continue;
                    };
                    (&plan.actions[path.gap_from..end], index, Some(path.start))
                }
                None => {
                    let start = plan.paths.last().map_or(0, |path| {
                        plan.actions.partition_point(|a| a.line < path.line)
                    });
                    (&plan.actions[start..], required.len(), None)
                }
            };
            let mut expected = lead_in(target);
            if previous.is_none() {
                // At a restart, tidy-up moves of a head that prints nothing more
                // before the next head change have nothing to tidy. The new
                // head change is then judged as a new, high-up action.
                if let Some(at) = expected.iter().rposition(|a| a.kind == Kind::Tool) {
                    expected = &expected[at + 1..];
                }
            }
            let follows_directly = previous.map_or(at == 0 && target == 0, |p| p + 1 == target);
            let restart = previous.is_none();
            let head_change = expected.iter().any(|action| action.kind == Kind::Tool);
            let exact = !restart
                && follows_directly
                && gap.len() == expected.len()
                && gap.iter().zip(expected).all(|(a, b)| a.same(b));
            if !exact {
                // Moves finishing off the path before, when work was left out.
                let leaving = match previous {
                    Some(p) if !follows_directly => lead_in(p + 1),
                    _ => &[],
                };
                let head = gap
                    .iter()
                    .zip(leaving)
                    .take_while(|(a, b)| a.same(b))
                    .count();
                // The head that printed last finishes its own tidy-up in full; only
                // what follows the head change belongs to the left-out work.
                let own = leaving
                    .iter()
                    .position(|action| action.kind == Kind::Tool)
                    .unwrap_or(leaving.len());
                if head < own {
                    cert.add(
                        Violation::UnsafeMove,
                        gap.get(head).map(|action| action.line),
                        Some(leaving[head].line),
                        "a step after the last kept path was changed or removed",
                    );
                }
                let extra_allowed = restart || !follows_directly || head_change;
                judge_gap(
                    &gap[head..],
                    expected,
                    begins_at,
                    GapRule {
                        safe_z: tallest + REENTRY_CLEARANCE,
                        whole_lead_in: follows_directly,
                        may_fly_higher: restart || !follows_directly,
                        extra_allowed,
                    },
                    cert,
                );
            }
            if target == required.len() && !follows_directly {
                // The original's last work was left out, so its last moves need
                // not match. Its closing steps still must, in the same order,
                // and the nozzle must end up clear of the part.
                let closing = |actions: &[Action]| -> Vec<Kind> {
                    let closes = |kind: &Kind| {
                        matches!(kind, Kind::EndMacro | Kind::Home(_) | Kind::MotorsOff)
                    };
                    actions.iter().map(|a| a.kind).filter(closes).collect()
                };
                if closing(gap) != closing(expected) {
                    cert.add(
                        Violation::Ending,
                        gap.last().map(|action| action.line),
                        expected.last().map(|action| action.line),
                        "the original's closing steps are missing or changed",
                    );
                }
                let height = gap.last().and_then(|action| action.end[2]);
                if height.is_none_or(|z| z < tallest + REENTRY_CLEARANCE) {
                    cert.add(
                        Violation::Ending,
                        gap.last().map(|action| action.line),
                        None,
                        "the nozzle is left on the part",
                    );
                }
            }
            if at < plan.paths.len() {
                previous = Some(target);
                let path = &plan.paths[at];
                tallest = tallest
                    .max(path.end[2].unwrap_or(0))
                    .max(path.start[2].unwrap_or(0));
            }
        }
    }
}

struct GapRule {
    safe_z: Micro,
    /// Every original lead-in action must be present.
    whole_lead_in: bool,
    may_fly_higher: bool,
    extra_allowed: bool,
}

fn judge_gap(
    gap: &[Action],
    expected: &[Action],
    begins_at: Option<Xyz>,
    rule: GapRule,
    cert: &mut ProofCertificate,
) {
    let matches = |a: &Action, b: &Action| {
        if rule.may_fly_higher {
            a.same_or_higher(b)
        } else {
            a.same(b)
        }
    };
    // Match backwards from the path; only filament-only extras may sit inside.
    let mut want = expected.len();
    let mut at = gap.len();
    let mut inserted = Vec::new();
    while at > 0 && want > 0 {
        let (action, original) = (&gap[at - 1], &expected[want - 1]);
        if matches(action, original) {
            want -= 1;
        } else if rule.extra_allowed
            && action.kind == Kind::Move
            && action.start == action.end
            && rule.whole_lead_in
        {
            // A filament-only correction; `check_path` verifies the balance.
            inserted.push(*action);
        } else {
            break;
        }
        at -= 1;
    }
    if rule.whole_lead_in && want > 0 {
        let original = &expected[want - 1];
        cert.add(
            Violation::UnsafeMove,
            at.checked_sub(1).map(|i| gap[i].line),
            Some(original.line),
            format!(
                "an original {:?} step was changed or removed",
                original.kind
            ),
        );
    }
    let fresh = &gap[..at];
    if !fresh.is_empty() && !rule.extra_allowed {
        cert.add(
            Violation::UnsafeMove,
            Some(fresh[0].line),
            None,
            "adds movement between two paths",
        );
    }
    // Where the original toolpath picks up again.
    let resume = gap.get(at).map(|action| action.start).or(begins_at);
    for action in fresh {
        let high = |z: Option<Micro>| z.is_some_and(|z| z >= rule.safe_z);
        let safe = match action.kind {
            Kind::Move if action.moves_sideways() => high(action.start[2]) && high(action.end[2]),
            Kind::Move if action.start[2] != action.end[2] => {
                high(action.end[2]) || Some(action.end) == resume
            }
            Kind::Move => true,
            Kind::Tool | Kind::Prime => high(action.start[2]),
            Kind::Dwell(_) | Kind::Arc(..) | Kind::MotorsOff | Kind::Home(_) => false,
            Kind::EndMacro => {
                high(action.start[2]) && expected.iter().any(|a| a.kind == Kind::EndMacro)
            }
        };
        if !safe {
            let kind = if matches!(action.kind, Kind::Home(_)) {
                Violation::UnsafeCommand
            } else {
                Violation::UnsafeMove
            };
            cert.add(
                kind,
                Some(action.line),
                None,
                format!(
                    "new {:?} from {} to {} is not above the part (needs Z{})",
                    action.kind,
                    show_point(&action.start),
                    show_point(&action.end),
                    show(Some(rule.safe_z))
                ),
            );
        }
    }
    // New filament moves may refill the nozzle, never spill onto the part. A
    // later prime would otherwise wipe the record of the spill.
    for action in fresh.iter().chain(&inserted) {
        if action.spilled > 0 {
            cert.add(
                Violation::Retraction,
                Some(action.line),
                None,
                format!(
                    "pushes out {} mm the original does not",
                    show(Some(action.spilled))
                ),
            );
        }
    }
}

type PathKey = (Xyz, Xyz, Micro);

fn key(path: &Path) -> PathKey {
    (path.start, path.end, path.e)
}

/// For each plan path, the required path it prints. Counted, not just looked up:
/// each required path can be claimed once.
fn match_paths(
    required: &[Path],
    plan: &[Path],
    cert: &mut ProofCertificate,
) -> Vec<Option<usize>> {
    let mut matches = vec![None; plan.len()];
    let mut claimed = vec![false; required.len()];
    let mut by_key: Option<HashMap<PathKey, Vec<usize>>> = None;
    let mut next = 0;
    let mut furthest: Option<usize> = None;
    for (at, path) in plan.iter().enumerate() {
        let wanted = key(path);
        let mut found = (next < required.len() && !claimed[next] && key(&required[next]) == wanted)
            .then_some(next);
        let mut known = found.is_some();
        if found.is_none() {
            let index = by_key.get_or_insert_with(|| {
                let mut map: HashMap<PathKey, Vec<usize>> = HashMap::new();
                for (i, path) in required.iter().enumerate() {
                    map.entry(key(path)).or_default().push(i);
                }
                map
            });
            if let Some(candidates) = index.get(&wanted) {
                known = true;
                found = candidates
                    .iter()
                    .copied()
                    .find(|&i| !claimed[i] && furthest.is_none_or(|f| i > f))
                    .or_else(|| candidates.iter().copied().find(|&i| !claimed[i]));
            }
        }
        if path.start.contains(&None) || path.end.contains(&None) {
            cert.add(
                Violation::UnsafeMove,
                Some(path.line),
                None,
                "prints from a position nobody stated",
            );
        }
        match found {
            Some(index) => {
                claimed[index] = true;
                matches[at] = Some(index);
                cert.matched_segments += 1;
                if furthest.is_some_and(|f| index < f) {
                    cert.add(
                        Violation::OrderChanged,
                        Some(path.line),
                        Some(required[index].line),
                        "prints this path after work that should come later",
                    );
                }
                furthest = furthest.max(Some(index));
                next = index + 1;
            }
            None => {
                let (kind, words) = if known {
                    (Violation::DuplicatePath, "prints again")
                } else {
                    (
                        Violation::ExtraPath,
                        "prints a path the original does not have",
                    )
                };
                cert.add(
                    kind,
                    Some(path.line),
                    None,
                    format!(
                        "{words}: {} to {}",
                        show_point(&path.start),
                        show_point(&path.end)
                    ),
                );
            }
        }
    }
    matches
}

/// Same path, same head (or the agreed one), same conditions.
fn check_path(
    original: &Path,
    plan: &Path,
    agreement: &Agreement<'_>,
    cert: &mut ProofCertificate,
) {
    let (Some(from), Some(to)) = (original.head, plan.head) else {
        cert.add(
            Violation::ForbiddenHead,
            Some(plan.line),
            Some(original.line),
            "no head is selected",
        );
        return;
    };
    let at = (Some(plan.line), Some(original.line));
    let swap = agreement.map.substitutions.iter().find(|s| s.from == from);
    let expected = swap.map_or(from, |s| s.to);
    if to != from {
        cert.substituted_segments += 1;
    }
    if to != expected {
        cert.add(
            Violation::Material,
            at.0,
            at.1,
            format!(
                "Head {} prints work agreed for Head {}",
                to + 1,
                expected + 1
            ),
        );
    }
    let spec = agreement.heads.iter().find(|spec| spec.head == to);
    let source = agreement.heads.iter().find(|spec| spec.head == from);
    let same_material = match (swap, spec) {
        (Some(s), _) if to == s.to => same_name(&s.from_material, &s.to_material),
        _ if to == from => true,
        (_, Some(spec)) => source.is_some_and(|s| same_name(&s.material, &spec.material)),
        _ => false,
    };
    if same_material {
        if plan.temp != original.temp {
            cert.add(
                Violation::Temperature,
                at.0,
                at.1,
                format!(
                    "prints at {} C, original {} C",
                    show(plan.temp),
                    show(original.temp)
                ),
            );
        }
    } else if spec.is_none_or(|s| plan.temp != Some((s.print_temp_c * MICRO).round() as Micro)) {
        cert.add(
            Violation::Temperature,
            at.0,
            at.1,
            format!(
                "prints at {} C, which is not the replacement spool's temperature",
                show(plan.temp)
            ),
        );
    }
    if !same_material
        && original.interface
        && !agreement.rules.allow_cross_material_support_interface
    {
        cert.add(
            Violation::Material,
            at.0,
            at.1,
            "a support interface in another material can weld to the part",
        );
    }
    if original.temp_waited && !plan.temp_waited {
        cert.add(
            Violation::Temperature,
            at.0,
            at.1,
            "prints without waiting for the nozzle to heat",
        );
    }
    if let Some(spec) = spec {
        let inside = |v: Option<Micro>, lo: f64, hi: f64| {
            v.is_some_and(|v| v as f64 >= lo * MICRO && v as f64 <= hi * MICRO)
        };
        if !inside(plan.temp, spec.temp_min_c, spec.temp_max_c) {
            cert.add(
                Violation::Temperature,
                at.0,
                at.1,
                format!(
                    "{} C is outside the {} range",
                    show(plan.temp),
                    spec.material
                ),
            );
        }
        if !same_material && !inside(plan.context.bed, spec.bed_min_c, spec.bed_max_c) {
            cert.add(
                Violation::Temperature,
                at.0,
                at.1,
                format!(
                    "bed at {} C does not suit {}",
                    show(plan.context.bed),
                    spec.material
                ),
            );
        }
    }
    if plan.context != original.context {
        cert.add(
            Violation::Process,
            at.0,
            at.1,
            format!(
                "settings differ: {}",
                context_difference(&original.context, &plan.context)
            ),
        );
    }
    if plan.pulled_back != original.pulled_back || plan.pushed_out != original.pushed_out {
        cert.add(
            Violation::Retraction,
            at.0,
            at.1,
            format!(
                "starts with {} mm pulled back and {} mm extra; original {} and {}",
                show(Some(plan.pulled_back)),
                show(Some(plan.pushed_out)),
                show(Some(original.pulled_back)),
                show(Some(original.pushed_out)),
            ),
        );
    }
}

fn context_difference(original: &Context, plan: &Context) -> &'static str {
    match () {
        () if plan.feed != original.feed => "speed",
        () if plan.speed_factor != original.speed_factor => "speed factor",
        () if plan.flow_factor != original.flow_factor => "flow factor",
        () if plan.fans != original.fans => "fan",
        () if plan.bed != original.bed => "bed temperature",
        () if plan.accel != original.accel || plan.accel_to_decel != original.accel_to_decel => {
            "acceleration"
        }
        () if plan.object != original.object => "object name",
        () if plan.role != original.role => "path type",
        () if plan.width != original.width || plan.height != original.height => "line size",
        () => "motion limits",
    }
}

/// Before a head prints for the first time it must be primed, and the bed hot.
fn check_first_use(plan: &Replay, cert: &mut ProofCertificate) {
    let mut seen = [false; HEADS];
    for (at, path) in plan.paths.iter().enumerate() {
        if at == 0 && path.context.bed.is_some_and(|bed| bed > 0) && !path.bed_waited {
            cert.add(
                Violation::Temperature,
                Some(path.line),
                None,
                "prints before waiting for the bed",
            );
        }
        let Some(head) = path.head else { continue };
        if !std::mem::replace(&mut seen[usize::from(head)], true) && !path.primed {
            cert.add(
                Violation::Retraction,
                Some(path.line),
                None,
                format!("Head {} prints before it is primed", head + 1),
            );
        }
        if seen == [true; HEADS] {
            break;
        }
    }
}

const TOWER_SETTING: &str = "enable_prime_tower";
const LAYER_TOTAL: &str = "total layers count";
/// What the slicer counted for the whole job. A plan prints less, so these must be new.
const USED: [&str; 3] = [
    "filament used [mm]",
    "filament used [cm3]",
    "filament used [g]",
];
const TOTAL_GRAMS: &str = "total filament used [g]";
/// Whole-job figures nobody can restate from the moves. A plan has to leave them out.
const WHOLE_JOB: [&str; 2] = ["total filament cost", "total filament change"];
/// Filament area, and a weight per millimetre above that of any printable plastic.
const FILAMENT_MM2: f64 = std::f64::consts::PI * 0.875 * 0.875;
const HEAVIEST_G_PER_MM: f64 = 4.0 * FILAMENT_MM2 / 1000.0;

const FILAMENT_LISTS: [&str; 3] = [
    "filament_type",
    "filament_settings_id",
    "filament_max_volumetric_speed",
];

fn values(list: &str) -> Vec<String> {
    all_fields(list).map(str::to_owned).collect()
}

/// What the filament lists of a plan have to say: the original's, with the loaded spool named for
/// every listed or printing head where it is another material or grade than the file names, or
/// allows less flow. Worked out from the original's settings and the agreed spools, not from the
/// planner.
fn loaded_filaments(
    want: &[(usize, String, String)],
    heads: &[HeadSpec],
    printed: &[f64; HEADS],
) -> [Vec<String>; 3] {
    let file = FILAMENT_LISTS.map(|key| {
        want.iter()
            .find(|(_, k, _)| k == key)
            .map_or_else(Vec::new, |(_, _, v)| values(v))
    });
    let mut list = file.clone();
    // More filaments than heads: an entry is not a head, so nothing may be renamed.
    if file.iter().any(|l| l.len() > HEADS) {
        return list;
    }
    let one_material = file[0].len() <= 1;
    let mut changes = Vec::new();
    for spool in heads {
        let head = usize::from(spool.head);
        let kind = parse_polymer_kind(&spool.material);
        let Some(kind) = kind else { continue };
        let at = |i: usize| {
            let l: &Vec<String> = &file[i];
            l.get(if l.len() == 1 && (i < 2 || one_material) {
                0
            } else {
                head
            })
        };
        let listed = at(0).is_some() || at(1).is_some();
        if !(listed || printed.get(head).is_some_and(|&mm| mm > 0.0)) {
            continue;
        }
        let file_kind = at(0)
            .and_then(|v| parse_polymer_kind(v))
            .or_else(|| at(1).and_then(|v| parse_polymer_kind(v)));
        let other = (!file[0].is_empty() || !file[1].is_empty()) && file_kind != Some(kind);
        let preset = at(1).map(String::as_str).filter(|_| !other);
        let nozzle_um = (spool.nozzle_mm * 1000.0).round() as u32;
        let Some(limit) = typed_flow_limit(&spool.material, nozzle_um, preset) else {
            continue;
        };
        if other {
            changes.push((0, head, kind.slicer_label().to_owned()));
        }
        if other || at(1).is_some_and(|file| names_another_grade(&spool.material, file)) {
            changes.push((1, head, spool.material.trim().to_owned()));
        }
        let cap = at(2).and_then(|v| v.parse::<f64>().ok());
        let first_only = !one_material && file[2].len() == 1;
        if !(first_only && head > 0)
            && (cap.is_some_and(|cap| cap > limit) || (other && cap != Some(limit)))
        {
            changes.push((2, head, limit.to_string()));
        }
    }
    changes.retain(|&(i, ..)| !file[i].is_empty());
    if changes.is_empty() {
        return list;
    }
    for l in &mut list {
        if l.len() == 1 && one_material {
            *l = vec![l[0].clone(); HEADS];
        }
    }
    for (i, head, value) in changes {
        while list[i].len() <= head {
            let first = list[i][0].clone();
            list[i].push(first);
        }
        list[i][head] = value;
    }
    list
}

/// The text after the moves decides things too: U1 firmware takes the heads a job
/// needs from `filament used`, and other tools read the settings. This works from
/// the moves in both files and shares nothing with the code that wrote the summary.
fn check_settings(
    original: &Replay,
    cut: usize,
    plan: &Replay,
    agreement: &Agreement<'_>,
    cert: &mut ProofCertificate,
) {
    let dead_head = agreement.map.dead_head;
    let heads_in = |paths: &[Path]| {
        paths
            .iter()
            .filter_map(|path| path.head)
            .collect::<HashSet<_>>()
            .len()
    };
    let one_head_is_left = heads_in(&plan.paths) == 1 && heads_in(&original.paths) > 1;
    let restated =
        |key: &str| USED.contains(&key) || key == TOTAL_GRAMS || WHOLE_JOB.contains(&key);
    let has_tower_line = plan.settings.iter().any(|(_, key, _)| key == TOWER_SETTING);
    let drops_tower_line = one_head_is_left && !has_tower_line;

    let kept = |file: &'_ Replay, from: usize| -> Vec<(usize, String, String)> {
        let wanted = |(line, key, _): &&(usize, String, String)| {
            *line >= from && !restated(key) && !(drops_tower_line && key == TOWER_SETTING)
        };
        file.settings.iter().filter(wanted).cloned().collect()
    };
    let (mut want, have) = (kept(original, cut), kept(plan, 0));
    // The one other figure that must change: only the layers that are left are in this file.
    let started = original
        .layers
        .iter()
        .filter(|(line, _)| *line < cut)
        .count();
    for (_, key, value) in &mut want {
        if key == LAYER_TOTAL
            && let Ok(total) = value.parse::<usize>()
        {
            *value = total.saturating_sub(started).to_string();
        }
    }
    let mut printed = [0.0; HEADS];
    for path in &plan.paths {
        if let Some(head) = path.head {
            printed[usize::from(head)] += path.e as f64 / MICRO;
        }
    }
    let mut have = have;
    let loaded = loaded_filaments(&want, agreement.heads, &printed);
    // The three filament lists are compared value by value, however the file quotes or joins them.
    for (_, key, value) in &mut have {
        if FILAMENT_LISTS.contains(&key.as_str()) {
            *value = values(value).join("\u{1f}");
        }
    }
    for (_, key, value) in &mut want {
        if let Some(i) = FILAMENT_LISTS.iter().position(|name| name == key) {
            *value = loaded[i].join("\u{1f}");
        }
    }
    let same =
        |(a, b): &(&(usize, String, String), &(usize, String, String))| a.1 == b.1 && a.2 == b.2;
    let equal = want.iter().zip(&have).take_while(same).count();
    if equal < want.len().max(have.len()) {
        let name = want
            .get(equal)
            .or(have.get(equal))
            .map_or("", |(_, key, _)| key);
        cert.add(
            Violation::Process,
            have.get(equal).map(|(line, ..)| *line),
            want.get(equal).map(|(line, ..)| *line),
            format!(
                "the setting \"{}\" was changed, added or removed",
                clip(name)
            ),
        );
    }

    let mut grams = None;
    let every_key = USED.iter().chain([&TOTAL_GRAMS]).chain(&WHOLE_JOB);
    for &key in every_key {
        let find = |file: &Replay| -> Vec<(usize, String)> {
            let lines = file.settings.iter().filter(|(_, k, _)| k == key);
            lines
                .map(|(line, _, value)| (*line, value.clone()))
                .collect()
        };
        let lines = find(plan);
        let expected = !WHOLE_JOB.contains(&key) && !find(original).is_empty();
        let [(line, value)] = &lines[..] else {
            if expected || !lines.is_empty() {
                let detail = format!("lists \"{key}\" {} times", lines.len());
                cert.add(
                    Violation::Process,
                    lines.last().map(|(line, _)| *line),
                    None,
                    detail,
                );
            }
            continue;
        };
        let mut wrong = |kind: Violation, detail: String| cert.add(kind, Some(*line), None, detail);
        if WHOLE_JOB.contains(&key) {
            wrong(
                Violation::Process,
                format!("\"{key}\" still describes the whole original job"),
            );
            continue;
        }
        let list: Option<Vec<f64>> = value
            .split(',')
            .map(|n| {
                n.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0)
            })
            .collect();
        let Some(list) = list else {
            wrong(
                Violation::Process,
                format!("\"{key}\" is not a list of numbers"),
            );
            continue;
        };
        // Two decimals, and a head that prints at all shows at least 0.01.
        let near = |a: f64, b: f64| (a - b).abs() <= 0.011;
        if key == TOTAL_GRAMS {
            let sum = grams.unwrap_or(f64::NAN);
            // Every listed head may be off by half a hundredth.
            if list.len() != 1 || (list[0] - sum).abs() > 0.011 + 0.005 * HEADS as f64 {
                wrong(Violation::Process, format!("\"{key}\" does not add up"));
            }
            continue;
        }
        for slot in 0..list.len().max(HEADS) {
            let shown = list.get(slot).copied().unwrap_or(0.0);
            let mm = printed.get(slot).copied().unwrap_or(0.0);
            let right = match key {
                // Firmware counts a head as used above 0.0001.
                _ if mm <= 0.0 => shown <= 0.0001,
                _ if shown <= 0.0001 => false,
                "filament used [mm]" => near(shown, mm),
                "filament used [cm3]" => near(shown, mm * FILAMENT_MM2 / 1000.0),
                _ => shown <= mm * HEAVIEST_G_PER_MM + 0.011,
            };
            if !right {
                let dead = slot == usize::from(dead_head) && shown > 0.0;
                let kind = if dead {
                    Violation::ForbiddenHead
                } else {
                    Violation::Process
                };
                wrong(
                    kind,
                    format!(
                        "\"{key}\" says {shown} for Head {}, which prints {mm:.2} mm",
                        slot + 1
                    ),
                );
            }
        }
        if key == USED[2] {
            grams = Some(list.iter().sum::<f64>());
        }
    }
}

fn same_name(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
}

/// The agreement itself has to make sense before a plan can be judged by it.
fn check_agreement(agreement: &Agreement<'_>, cert: &mut ProofCertificate) {
    let map = agreement.map;
    let spec = |head: u8| agreement.heads.iter().find(|spec| spec.head == head);
    let mut heads = HashSet::new();
    for head in agreement.heads {
        if !heads.insert(head.head) || usize::from(head.head) >= HEADS {
            cert.add(
                Violation::Unprovable,
                None,
                None,
                "a head is listed twice or does not exist",
            );
        }
    }
    if map.may_drop_dead_head_work && !map.substitutions.is_empty() {
        cert.add(
            Violation::Unprovable,
            None,
            None,
            "the dead head's work is both replaced and left out",
        );
    }
    if map.substitutions.len() > 1 {
        cert.add(
            Violation::Unprovable,
            None,
            None,
            "one dead head needs one replacement",
        );
    }
    for swap in &map.substitutions {
        let mut bad = |detail: String| cert.add(Violation::Material, None, None, detail);
        if swap.from != map.dead_head {
            bad(format!(
                "Head {} still works and must keep its own work",
                swap.from + 1
            ));
        }
        if swap.to == map.dead_head {
            bad("the replacement is the dead head".to_string());
        }
        let (Some(from), Some(to)) = (spec(swap.from), spec(swap.to)) else {
            bad("a replacement names a head with no known spool".to_string());
            continue;
        };
        if !same_name(&from.material, &swap.from_material)
            || !same_name(&to.material, &swap.to_material)
        {
            bad(format!(
                "agreed {} to {}, but the heads hold {} and {}",
                swap.from_material, swap.to_material, from.material, to.material
            ));
        }
        if from.nozzle_mm != to.nozzle_mm {
            bad(format!(
                "nozzle sizes differ: {} mm and {} mm",
                from.nozzle_mm, to.nozzle_mm
            ));
        }
        let agreed = agreement
            .rules
            .cross_material_pairs
            .iter()
            .any(|(a, b)| same_name(a, &from.material) && same_name(b, &to.material));
        if !same_name(&from.material, &to.material) && !agreed {
            bad(format!("{} may not replace {}", to.material, from.material));
        }
    }
}

/// Refuse a drop when any later path is printed above it.
fn check_nothing_rests_on(dropped: &[Path], plan: &[Path], cert: &mut ProofCertificate) {
    const CELL: Micro = 2_000_000;
    let half = |path: &Path| path.context.width.unwrap_or(1_000_000).max(400_000) / 2;
    let cells = |path: &Path, reach: Micro| {
        let mut out = Vec::new();
        if let ([Some(ax), Some(ay), _], [Some(bx), Some(by), _]) = (path.start, path.end) {
            for x in (ax.min(bx) - reach).div_euclid(CELL)..=(ax.max(bx) + reach).div_euclid(CELL) {
                for y in
                    (ay.min(by) - reach).div_euclid(CELL)..=(ay.max(by) + reach).div_euclid(CELL)
                {
                    out.push((x, y));
                }
            }
        }
        out
    };
    let mut grid: HashMap<(Micro, Micro), Vec<usize>> = HashMap::new();
    for (index, path) in dropped.iter().enumerate() {
        for cell in cells(path, half(path)) {
            grid.entry(cell).or_default().push(index);
        }
    }
    for path in plan {
        for cell in cells(path, half(path)) {
            let Some(under) = grid.get(&cell) else {
                continue;
            };
            let resting = under.iter().find(|&&index| {
                let below = &dropped[index];
                below.end[2] < path.end[2]
                    && distance(below, path) < (half(below) + half(path)) as f64
            });
            if let Some(&index) = resting {
                cert.add(
                    Violation::UnsafeDrop,
                    Some(path.line),
                    Some(dropped[index].line),
                    "prints on top of work that was left out",
                );
                return;
            }
        }
    }
}

/// Shortest distance between two paths seen from above.
fn distance(a: &Path, b: &Path) -> f64 {
    let point = |p: &Xyz| (p[0].unwrap_or(0) as f64, p[1].unwrap_or(0) as f64);
    let (a0, a1, b0, b1) = (
        point(&a.start),
        point(&a.end),
        point(&b.start),
        point(&b.end),
    );
    let cross = |o: (f64, f64), p: (f64, f64), q: (f64, f64)| {
        (p.0 - o.0) * (q.1 - o.1) - (p.1 - o.1) * (q.0 - o.0)
    };
    if cross(a0, a1, b0) * cross(a0, a1, b1) < 0.0 && cross(b0, b1, a0) * cross(b0, b1, a1) < 0.0 {
        return 0.0;
    }
    let to_segment = |p: (f64, f64), s: (f64, f64), e: (f64, f64)| {
        let (dx, dy) = (e.0 - s.0, e.1 - s.1);
        let length = dx * dx + dy * dy;
        let t = if length == 0.0 {
            0.0
        } else {
            (((p.0 - s.0) * dx + (p.1 - s.1) * dy) / length).clamp(0.0, 1.0)
        };
        (p.0 - s.0 - t * dx).hypot(p.1 - s.1 - t * dy)
    };
    to_segment(a0, b0, b1)
        .min(to_segment(a1, b0, b1))
        .min(to_segment(b0, a0, a1))
        .min(to_segment(b1, a0, a1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finish_the_part::HeadSubstitution;

    /// Two lines of plastic by Head 1, as a slice that carries its own state.
    const REMAINING: &str = "G90\nG21\nM83\nG1 Z8 F600\nM140 S60\nM190 S60\nM109 S215 T0\nT0\n\
        G1 X50 Y50 F6000\nG1 Z0.4\nG1 X60 E0.5 F1800\nG1 Y60 E0.5\nPRINT_END\n";

    fn plan(head: u8, middle: &str) -> String {
        format!(
            "G90\nG21\nM83\nG1 Z8 F600\nM140 S60\nM190 S60\nM109 S215 T{head}\nT{head}\n\
             SM_PRINT_PREEXTRUDE_FILAMENT INDEX={head}\nM221 S100\nG1 X50 Y50 F6000\nG1 Z0.4\n{middle}\
             PRINT_END\nM104 S0 T{head}\nM140 S0\n{END_OF_PLAN}\n"
        )
    }

    fn judge(text: &str) -> ProofCertificate {
        judge_files(REMAINING, text)
    }

    fn judge_files(original: &str, text: &str) -> ProofCertificate {
        let heads: Vec<HeadSpec> = (0..3)
            .map(|head| HeadSpec {
                head,
                material: if head == 2 { "TPU" } else { "PLA" }.into(),
                color: "grey".into(),
                nozzle_mm: 0.4,
                temp_min_c: 190.0,
                temp_max_c: 240.0,
                print_temp_c: 215.0,
                bed_min_c: 40.0,
                bed_max_c: 65.0,
            })
            .collect();
        let map = AllowedHeadMap {
            dead_head: 0,
            substitutions: vec![HeadSubstitution {
                from: 0,
                to: 1,
                from_material: "PLA".into(),
                to_material: "PLA".into(),
            }],
            may_drop_dead_head_work: false,
        };
        prove(
            original,
            text,
            &map,
            &heads,
            &MaterialRules::default(),
            &BedLimits::U1,
        )
    }

    const PATHS: &str = "G1 X60 E0.5 F1800\nG1 Y60 E0.5\n";

    #[test]
    fn a_hand_written_plan_is_proven_and_its_damage_is_named() {
        let good = judge(&plan(1, PATHS));
        assert!(good.is_proven(), "{:?}", good.counterexamples);
        assert_eq!((good.required_segments, good.substituted_segments), (2, 2));

        let cases = [
            (plan(1, "G1 X60 E0.5 F1800\n"), Violation::MissingPath),
            (
                plan(1, &format!("{PATHS}G1 X61 E0.1\n")),
                Violation::ExtraPath,
            ),
            (
                plan(1, &format!("{PATHS}G1 Y50\nG1 Y60 E0.5\n")),
                Violation::DuplicatePath,
            ),
            (
                plan(1, "G1 X60.000001 E0.5 F1800\nG1 Y60 E0.5\n"),
                Violation::MissingPath,
            ),
            (plan(0, PATHS), Violation::ForbiddenHead),
            (plan(2, PATHS), Violation::Material),
            (
                plan(1, PATHS).replace("S215", "S205"),
                Violation::Temperature,
            ),
            (
                plan(1, PATHS).replace("G1 Z8 F600\n", ""),
                Violation::UnsafeMove,
            ),
            (
                plan(1, PATHS).replace("G1 Z8", "G1 Z1.9"),
                Violation::UnsafeMove,
            ),
            (
                plan(1, PATHS).replace("G21\n", "G21\nG28 Z\n"),
                Violation::UnsafeCommand,
            ),
            (plan(1, PATHS).replace(END_OF_PLAN, ""), Violation::Ending),
            (
                plan(1, PATHS).replace("PRINT_END\n", ""),
                Violation::UnsafeMove,
            ),
        ];
        for (text, reason) in cases {
            let cert = judge(&text);
            assert!(
                !cert.is_proven() && cert.count(reason) > 0,
                "{reason:?}: {:?}",
                cert.counterexamples
            );
            assert_ne!(cert.sha256_plan_digest, good.sha256_plan_digest);
        }
    }

    /// Head 1 prints at 92% flow, then Head 3 takes over. The printer drops the 92% at the change.
    const TWO_HEADS: &str = "G90\nG21\nM83\nG1 Z8 F600\nM140 S60\nM190 S60\nM109 S215 T0\nM109 S215 T2\n\
        T0\nM221 S92\nG1 X50 Y50 F6000\nG1 Z0.4\nG1 X60 E0.5 F1800\nG1 Z8 F600\n\
        T2\nG1 X70 Y50 F6000\nG1 Z0.4\nG1 X80 E0.5 F1800\nPRINT_END\n";

    /// Head 2 stands in for Head 1. `first` and `second` follow the two head changes.
    fn two_head_plan(first: &str, second: &str) -> String {
        format!(
            "G90\nG21\nM83\nG1 Z8 F600\nM140 S60\nM190 S60\nM109 S215 T2\nT2\n\
             SM_PRINT_PREEXTRUDE_FILAMENT INDEX=2\nM109 S215 T1\nT1\n\
             SM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n{first}G1 X50 Y50 F6000\nG1 Z0.4\n\
             G1 X60 E0.5 F1800\nG1 Z8 F600\nT2\n{second}G1 X70 Y50 F6000\nG1 Z0.4\n\
             G1 X80 E0.5 F1800\nPRINT_END\nM104 S0 T1\nM104 S0 T2\nM140 S0\n{END_OF_PLAN}\n"
        )
    }

    #[test]
    fn a_head_change_puts_the_flow_back_to_full() {
        let good = judge_files(TWO_HEADS, &two_head_plan("M221 S92\n", ""));
        assert!(good.is_proven(), "{:?}", good.counterexamples);
        // Saying it again is harmless. Carrying 92% over, or losing it on the first head, is not.
        let said = judge_files(TWO_HEADS, &two_head_plan("M221 S92\n", "M221 S100\n"));
        assert!(said.is_proven(), "{:?}", said.counterexamples);
        for (first, second) in [
            ("M221 S92\n", "M221 S92\n"),
            ("", ""),
            ("M221 S100\n", "M221 S100\n"),
        ] {
            let cert = judge_files(TWO_HEADS, &two_head_plan(first, second));
            assert_eq!(cert.process_violations, 1, "{:?}", cert.counterexamples);
        }
        // Set again after the change, it belongs to the new head.
        let again = TWO_HEADS.replace("T2\nG1 X70", "T2\nM221 S95\nG1 X70");
        for (second, proven) in [("M221 S95\n", true), ("", false)] {
            let cert = judge_files(&again, &two_head_plan("M221 S92\n", second));
            assert_eq!(cert.is_proven(), proven, "{:?}", cert.counterexamples);
        }
        // Picking the active head again is no change, so its flow stays.
        let twice = TWO_HEADS.replace("T0\nM221 S92\n", "T0\nM221 S92\nT0\n");
        let cert = judge_files(&twice, &two_head_plan("M221 S92\nT1\n", ""));
        assert!(cert.is_proven(), "{:?}", cert.counterexamples);
        // Set before the first pick, it may or may not survive it; without `M221` after the pick,
        // a single-head plan leaves the flow unknown because the interrupted job could have changed it.
        let without_post_pick_m221 = plan(1, PATHS).replace("M221 S100\n", "");
        let missing_flow = judge(&without_post_pick_m221);
        assert!(
            !missing_flow.is_proven() && missing_flow.process_violations > 0,
            "{:?}",
            missing_flow.counterexamples
        );
        let early = without_post_pick_m221.replace("M83\n", "M83\nM221 S92\n");
        let original = REMAINING.replace("T0\nG1 X50", "T0\nM221 S92\nG1 X50");
        let cert = judge_files(&original, &early);
        assert!(cert.process_violations > 0, "{:?}", cert.counterexamples);
    }

    /// Under `M82` every head counts filament from 0 after it is picked.
    #[test]
    fn absolute_filament_positions_start_again_at_each_head_change() {
        let absolute = |text: &str| text.replace("M83\n", "M82\n");
        // Both heads print from 0 to 0.5. As one running count, the second path would be empty.
        let original = absolute(TWO_HEADS);
        let plan_with = |first: &str| absolute(&two_head_plan(&format!("M221 S92\n{first}"), ""));
        for text in [
            two_head_plan("M221 S92\n", ""),
            plan_with(""),
            plan_with("G92 E0\n"),
        ] {
            let cert = judge_files(&original, &text);
            assert!(cert.is_proven(), "{:?}", cert.counterexamples);
            assert_eq!((cert.required_segments, cert.matched_segments), (2, 2));
        }
        let cert = judge_files(&original, &plan_with("G92 E0.2\n"));
        assert!(cert.unmatched_segments > 0, "{:?}", cert.counterexamples);

        // Going back to a head does not bring its old count back.
        let back = "T0\nG1 X50 Y60 F6000\nG1 Z0.4\nG1 X60 E0.7 F1800\n";
        let original = original.replace("PRINT_END", &format!("G1 Z8 F600\n{back}PRINT_END"));
        let extended = |e: &str| {
            let back = back.replace("T0\n", "T1\nM221 S100\n").replace("0.7", e);
            plan_with("").replace("PRINT_END", &format!("G1 Z8 F600\n{back}PRINT_END"))
        };
        let cert = judge_files(&original, &extended("0.7"));
        assert!(cert.is_proven(), "{:?}", cert.counterexamples);
        assert!(!judge_files(&original, &extended("0.2")).is_proven());

        // With one head and no `G92`, nothing says where the count stands when the plan starts.
        let one = absolute(REMAINING).replace("Y60 E0.5", "Y60 E1");
        let start = "INDEX=1\nM221 S100\nG1 X50";
        let text = absolute(&plan(1, "G1 X60 E0.5 F1800\nG1 Y60 E1\n"));
        assert!(text.contains(start));
        let cert = judge_files(&one, &text);
        assert!(cert.command_violations > 0, "{:?}", cert.counterexamples);
        let cert = judge_files(&one, &text.replace(start, "INDEX=1\nM221 S100\nG92 E0\nG1 X50"));
        assert!(cert.is_proven(), "{:?}", cert.counterexamples);
    }

    /// The new file has to name the spools it was planned with, and nothing else may change.
    #[test]
    fn the_settings_have_to_name_the_loaded_spool() {
        const FOOTER: &str = "; filament used [mm] = 0.00, 1.00\n; filament used [cm3] = 0.00, 0.01\n\
            ; filament used [g] = 0.00, 0.01\n; total filament used [g] = 0.01\n";
        // The file says Head 2 holds PETG-CF. PLA is loaded in it.
        const WAS: &str = "; filament_type = PLA;PETG-CF\n; filament_settings_id = \"A;B\";\"Snapmaker PETG-CF @U1\"\n\
            ; filament_max_volumetric_speed = 15,8\n";
        const NOW: &str = "; filament_type = PLA;PLA\n; filament_settings_id = \"A;B\";\"PLA\"\n\
            ; filament_max_volumetric_speed = 15,15\n";
        let original = format!(
            "{REMAINING}; filament used [mm] = 1.00, 0.00\n; filament used [cm3] = 0.00, 0.00\n\
            ; filament used [g] = 0.01, 0.00\n; total filament used [g] = 0.01\n{WAS}"
        );
        let judged = |settings: &str| {
            judge_files(&original, &format!("{}{FOOTER}{settings}", plan(1, PATHS)))
        };
        let good = judged(NOW);
        assert!(good.is_proven(), "{:?}", good.counterexamples);
        for (what, settings) in [
            ("the old names left in", WAS.to_owned()),
            ("a limit above the spool's", NOW.replace("15,15", "15,18")),
            ("another material", NOW.replace("PLA;PLA", "PLA;PETG")),
            (
                "another head's preset changed",
                NOW.replace("\"A;B\"", "\"A\""),
            ),
            (
                "another head's limit changed",
                NOW.replace("15,15", "14,15"),
            ),
        ] {
            let cert = judged(&settings);
            assert!(
                !cert.is_proven() && cert.process_violations > 0,
                "{what}: {:?}",
                cert.counterexamples
            );
        }
    }

    /// A relative move from an unknown place used to look like a move that stays put.
    #[test]
    fn a_relative_move_from_an_unknown_place_is_never_safe() {
        for hidden in [
            "G91\nG1 X40\nG90\n",
            "G91\nG1 Y-40 F6000\nG90\n",
            "G91\nG1 X40 E-0.2\nG1 E0.2\nG90\n",
            "G91\nG1 X0.5 E0.4\nG90\n",
            "G91\nG2 X4 I2 J0\nG90\n",
        ] {
            // Right after the tool change X and Y are unknown.
            let text = plan(1, PATHS).replace("T1\nSM_PRINT", &format!("T1\n{hidden}SM_PRINT"));
            assert!(text.contains(hidden));
            let cert = judge(&text);
            assert!(
                cert.motion_violations > 0 && !cert.is_proven(),
                "{hidden}: {:?}",
                cert.counterexamples
            );
        }
        // Z is unknown until the restart lifts.
        let cert = judge(&plan(1, PATHS).replace("M83\n", "M83\nG91\nG1 Z-3 F600\nG90\n"));
        assert!(cert.motion_violations > 0, "{:?}", cert.counterexamples);
        // The same in the original, inside the work that is left, cannot be judged.
        let cert = judge_files(
            &REMAINING.replace("T0\nG1 X50", "T0\nG91\nG1 X40\nG90\nG1 X50"),
            &plan(1, PATHS),
        );
        assert!(cert.unprovable > 0, "{:?}", cert.counterexamples);
        // From a known place, and with nothing to move, a relative line is ordinary.
        let still = plan(1, PATHS).replace("T1\nSM_PRINT", "T1\nG91\nG1 X0 F6000\nG90\nSM_PRINT");
        assert!(
            judge(&still).is_proven(),
            "{:?}",
            judge(&still).counterexamples
        );
    }

    /// U1 firmware reads the closing summary to decide which heads a job needs.
    #[test]
    fn the_closing_summary_has_to_match_what_the_plan_prints() {
        const BEFORE: &str = "; filament used [mm] = 1.00, 0.00\n; filament used [cm3] = 0.00, 0.00\n\
            ; filament used [g] = 0.01, 0.00\n; total filament used [g] = 0.01\n; total filament change = 4\n\
            ; enable_prime_tower = 1\n; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\n";
        const AFTER: &str = "; filament used [mm] = 0.00, 1.00\n; filament used [cm3] = 0.00, 0.01\n\
            ; filament used [g] = 0.00, 0.01\n; total filament used [g] = 0.01\n\
            ; enable_prime_tower = 1\n; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\n";
        let original = format!("{REMAINING}{BEFORE}");
        let judged = |footer: &str| judge_files(&original, &format!("{}{footer}", plan(1, PATHS)));
        let good = judged(AFTER);
        assert!(good.is_proven(), "{:?}", good.counterexamples);

        for (what, footer) in [
            ("left as it was", BEFORE.to_owned()),
            ("no summary at all", String::new()),
            (
                "grams missing",
                AFTER.replace("; filament used [g] = 0.00, 0.01\n", ""),
            ),
            (
                "dead head still listed",
                AFTER.replace("[g] = 0.00", "[g] = 0.01"),
            ),
            (
                "dead head still listed by length",
                AFTER.replace("[mm] = 0.00", "[mm] = 5.00"),
            ),
            (
                "working head not listed",
                AFTER.replace("[g] = 0.00, 0.01", "[g] = 0.00, 0.00"),
            ),
            (
                "an idle head listed",
                AFTER.replace("[g] = 0.00, 0.01", "[g] = 0.00, 0.01, 0.30"),
            ),
            (
                "a head that does not exist",
                AFTER.replace("[g] = 0.00, 0.01", "[g] = 0.00, 0.01, 0.00, 0.00, 0.30"),
            ),
            (
                "wrong length",
                AFTER.replace("1.00\n; filament used [cm3]", "1.40\n; filament used [cm3]"),
            ),
            (
                "wrong volume",
                AFTER.replace("[cm3] = 0.00, 0.01", "[cm3] = 0.00, 0.40"),
            ),
            (
                "impossible weight",
                AFTER
                    .replace("[g] = 0.00, 0.01", "[g] = 0.00, 9.00")
                    .replace("used [g] = 0.01", "used [g] = 9.00"),
            ),
            (
                "wrong total",
                AFTER.replace(
                    "total filament used [g] = 0.01",
                    "total filament used [g] = 7.00",
                ),
            ),
            (
                "not a number",
                AFTER.replace("[g] = 0.00, 0.01", "[g] = 0.00, some"),
            ),
            (
                "listed twice",
                format!("{AFTER}; filament used [g] = 0.01, 0.00\n"),
            ),
            (
                "old change count",
                format!("{AFTER}; total filament change = 4\n"),
            ),
            // Only one head printed in the original, so nothing explains a missing tower line.
            (
                "tower setting dropped",
                AFTER.replace("; enable_prime_tower = 1\n", ""),
            ),
            (
                "tower setting changed",
                AFTER.replace("prime_tower = 1", "prime_tower = 0"),
            ),
            ("material changed", AFTER.replace("PLA;PLA", "PLA;PETG")),
            (
                "nozzle line removed",
                AFTER.replace("; nozzle_diameter = 0.4,0.4\n", ""),
            ),
            ("setting added", format!("{AFTER}; enable_support = 0\n")),
        ] {
            let cert = judged(&footer);
            assert!(
                !cert.is_proven() && cert.process_violations + cert.forbidden_heads > 0,
                "{what}: {:?}",
                cert.counterexamples
            );
        }

        // Two heads become one: the tower line may go, because no head change is left to need it.
        // One of the two layers is finished, so the plan must say one is left.
        let earlier = ";LAYER_CHANGE\nG90\nG21\nM83\nG1 Z0.2 F600\nM109 S215 T1\nT1\nG1 X20 Y20 F6000\nG1 X30 E0.4 F1800\n";
        let original =
            format!("{earlier};LAYER_CHANGE\n{REMAINING}{BEFORE}; total layers count = 2\n");
        let cut = earlier.lines().count();
        let heads: Vec<HeadSpec> = (0..2)
            .map(|head| HeadSpec {
                head,
                material: "PLA".into(),
                color: "grey".into(),
                nozzle_mm: 0.4,
                temp_min_c: 190.0,
                temp_max_c: 240.0,
                print_temp_c: 215.0,
                bed_min_c: 40.0,
                bed_max_c: 65.0,
            })
            .collect();
        let map = AllowedHeadMap {
            dead_head: 0,
            substitutions: vec![HeadSubstitution {
                from: 0,
                to: 1,
                from_material: "PLA".into(),
                to_material: "PLA".into(),
            }],
            may_drop_dead_head_work: false,
        };
        let agreement = Agreement {
            heads: &heads,
            map: &map,
            rules: &MaterialRules::default(),
            limits: &BedLimits::U1,
        };
        for (layers, proven) in [(1, true), (2, false), (0, false)] {
            let footer = AFTER.replace("; enable_prime_tower = 1\n", "");
            let text = format!(
                "{}{footer}; total layers count = {layers}\n",
                plan(1, PATHS)
            );
            let cert =
                PreparedOriginal::new(&original).prove(StopPoint::Line(cut), &text, &agreement);
            assert_eq!(
                cert.is_proven(),
                proven,
                "{layers}: {:?}",
                cert.counterexamples
            );
        }
    }

    #[test]
    fn unreadable_numbers_are_refused_rather_than_rounded() {
        assert_eq!(read_decimal("-.8"), Some(-800_000));
        assert_eq!(read_decimal("1.5000000"), Some(1_500_000));
        for bad in [
            "",
            "-",
            ".",
            "1e3",
            "1.2.3",
            "nan",
            "1.0000001",
            "99999999999999999999",
        ] {
            assert_eq!(read_decimal(bad), None, "{bad}");
        }
    }
}
