//! Evidence for the planner, the checker and the gap tracker.
//!
//! * [`run_matrix`]: every file x every head it uses x every stop point. Each
//!   outcome is compared with a small separate prediction of what should happen.
//! * [`run_planted_errors`]: damages plans that were `Proven` and counts how
//!   many damaged plans the checker refuses. One accepted error is a failure.
//! * [`run_harmless_edits`]: edits that change nothing must stay `Proven`, so
//!   the checker cannot score well by refusing everything.
//! * [`run_gap_study`]: simulated prints whose true history is known.
//!
//! Everything is deterministic. This file reads no files and no clock.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::honest_black_box::{
    HistoryVerdict, Observation, PlannedStretch, PrintState, TrackerRules, judge_history,
};
use super::path_matcher::{Agreement, END_OF_PLAN, PreparedOriginal, ProofCertificate, Violation};
use super::replanner::{FinishPlan, Policy, ReplanError, ReplanRequest, replan_prepared};
use super::{BedLimits, HeadSpec, HeadSubstitution, MaterialRules, StopPoint};

pub struct CorpusFile {
    pub name: String,
    pub gcode: String,
    /// Spools assumed to be loaded.
    pub heads: Vec<HeadSpec>,
    pub limits: BedLimits,
}

/// Small deterministic generator (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `0..limit`.
    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit.max(1) as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        (!items.is_empty()).then(|| &items[self.below(items.len())])
    }

    fn seconds(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * (self.next() % 1_000_000) as f64 / 1_000_000.0
    }
}

/// Run `work` over `0..count` on a few threads, keeping results in order.
fn spread<T: Send>(count: usize, threads: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(count));
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    if at >= count {
                        break;
                    }
                    let result = work(at);
                    if let Ok(mut done) = done.lock() {
                        done.push((at, result));
                    }
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_default();
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// `(line index, head, is a printing path)` facts read with a deliberately
/// crude scan that shares nothing with the planner or the checker.
struct Scan {
    lines: usize,
    layer_lines: Vec<usize>,
    layer_heights: Vec<f64>,
    /// Line index and head of each printing path after the first layer marker.
    paths: Vec<(usize, u8)>,
}

fn scan(gcode: &str) -> Scan {
    let mut out = Scan {
        lines: 0,
        layer_lines: Vec::new(),
        layer_heights: Vec::new(),
        paths: Vec::new(),
    };
    let mut head = 0;
    for (at, line) in gcode.lines().enumerate() {
        out.lines = at + 1;
        let line = line.trim_start();
        if line == ";LAYER_CHANGE" {
            out.layer_lines.push(at);
        } else if let Some(z) = line.strip_prefix(";Z:") {
            out.layer_heights.push(z.parse().unwrap_or(0.0));
        } else if let Some(pick) = line.strip_prefix('T') {
            head = pick
                .bytes()
                .next()
                .filter(u8::is_ascii_digit)
                .map_or(head, |b| b - b'0');
        } else if line.starts_with("G1 ") && is_path_line(line) && !out.layer_lines.is_empty() {
            out.paths.push((at, head));
        }
    }
    out
}

/// A sideways move that pushes filament.
fn is_path_line(line: &str) -> bool {
    let code = line.split(';').next().unwrap_or("");
    code.starts_with("G1")
        && (code.contains(" X") || code.contains(" Y"))
        && code
            .split(" E")
            .nth(1)
            .is_some_and(|e| !e.starts_with('-') && e.bytes().any(|b| (b'1'..=b'9').contains(&b)))
}

/// `count` stop points: finished layers, heights and single lines.
fn stop_points(scan: &Scan, count: usize) -> Vec<StopPoint> {
    let layers = scan.layer_lines.len();
    let climbs = scan.layer_heights.len() == layers
        && scan.layer_heights.windows(2).all(|pair| pair[0] < pair[1]);
    let (by_layer, by_height) = match (layers >= 12, climbs) {
        (true, true) => (count * 2 / 5, count / 5),
        (true, false) => (count / 2, 0),
        (false, _) => (0, 0),
    };
    let mut out = Vec::with_capacity(count);
    for i in 1..=by_layer {
        out.push(StopPoint::Layer((i * (layers - 1) / by_layer) as u32));
    }
    for i in 1..=by_height {
        out.push(StopPoint::ZHeight(
            scan.layer_heights[i * (layers - 1) / (by_height + 1)],
        ));
    }
    let by_line = count - out.len();
    if let (Some(first), Some(last)) = (scan.paths.first(), scan.paths.last()) {
        for i in 1..=by_line {
            // From just after the first path to just before the last one.
            let span = last.0 - first.0 - 1;
            out.push(StopPoint::Line(first.0 + 1 + i * span / (by_line + 1)));
        }
    }
    out
}

fn active_heads(scan: &Scan) -> Vec<u8> {
    (0..4u8)
        .filter(|head| scan.paths.iter().any(|(_, used)| used == head))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// Proven, with the dead head's work moved to another head.
    ProvenReassigned,
    /// Proven, with the dead head's work left out.
    ProvenDropped,
    /// Proven; the dead head had nothing left to do.
    ProvenNoWorkLeft,
    RefusedNoMatchingHead,
    RefusedCritical,
    RefusedCannotDrop,
    RefusedBadStop,
    RefusedUnsupported,
    /// The checker refused a material change nobody agreed to.
    RefusedSilentMaterialChange,
    /// The checker refused what the planner wrote: a planner fault.
    RefusedByChecker,
}

impl Outcome {
    pub fn is_proven(self) -> bool {
        matches!(
            self,
            Self::ProvenReassigned | Self::ProvenDropped | Self::ProvenNoWorkLeft
        )
    }

    fn of(result: &Result<FinishPlan, ReplanError>) -> Self {
        match result {
            Ok(plan) if plan.dead_head_had_no_work => Self::ProvenNoWorkLeft,
            Ok(plan) if plan.agreed.may_drop_dead_head_work => Self::ProvenDropped,
            Ok(_) => Self::ProvenReassigned,
            Err(ReplanError::NoMatchingHead(_)) => Self::RefusedNoMatchingHead,
            Err(ReplanError::Critical(_)) => Self::RefusedCritical,
            Err(ReplanError::CannotDrop(_)) => Self::RefusedCannotDrop,
            Err(ReplanError::BadStop(_) | ReplanError::NothingLeft) => Self::RefusedBadStop,
            Err(ReplanError::Unsupported(_)) => Self::RefusedUnsupported,
            Err(ReplanError::ProofRefused(cert))
                if cert.counterexamples.first().map(|c| c.kind) == Some(Violation::Material) =>
            {
                Self::RefusedSilentMaterialChange
            }
            Err(ReplanError::ProofRefused(_)) => Self::RefusedByChecker,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MatrixRow {
    pub file: String,
    pub policy: &'static str,
    pub head: u8,
    pub stop: StopPoint,
    pub outcome: Outcome,
    /// Matches the separate prediction. Always true where none is made.
    pub as_predicted: bool,
    pub required_segments: usize,
    pub substituted_segments: usize,
    pub dropped_segments: usize,
    pub detail: String,
}

pub const POLICIES: [&str; 5] = [
    "same-material",
    "abort-if-critical",
    "drop",
    // The owner named a head with another material and agreed to the change.
    "other-material-agreed",
    // The same swap, but nobody agreed to the material change.
    "other-material-silent",
];

/// The policy, and the rules that go with it. `None` when it cannot apply.
pub fn policy_named(name: &str, file: &CorpusFile, dead: u8) -> Option<(Policy, MaterialRules)> {
    let rules = MaterialRules::default();
    Some(match name {
        "same-material" => (Policy::ReassignSameMaterial, rules),
        "abort-if-critical" => (Policy::AbortIfCritical, rules),
        "drop" => (Policy::DropOptionalColor, rules),
        _ => {
            let own = file.heads.iter().find(|spec| spec.head == dead)?;
            let other = file
                .heads
                .iter()
                .find(|spec| spec.head != dead && spec.material != own.material)?;
            let swap = HeadSubstitution {
                from: dead,
                to: other.head,
                from_material: own.material.clone(),
                to_material: other.material.clone(),
            };
            let agreed = MaterialRules {
                cross_material_pairs: vec![(own.material.clone(), other.material.clone())],
                allow_cross_material_support_interface: true,
            };
            let rules = if name == "other-material-agreed" {
                agreed
            } else {
                rules
            };
            (Policy::ReassignExplicitMap(swap), rules)
        }
    })
}

/// Every file x every head it prints with x `stops` stop points x each policy.
pub fn run_matrix(files: &[CorpusFile], stops: usize, threads: usize) -> Vec<MatrixRow> {
    let rows = spread(files.len(), threads, |at| {
        let file = &files[at];
        let scan = scan(&file.gcode);
        let checker = PreparedOriginal::new(&file.gcode);
        let mut rows = Vec::new();
        for policy_name in POLICIES {
            for head in active_heads(&scan) {
                let Some((policy, rules)) = policy_named(policy_name, file, head) else {
                    continue;
                };
                for stop in stop_points(&scan, stops) {
                    let mut request = request(file, stop, head, &policy);
                    request.rules = &rules;
                    let result = replan_prepared(&request, &checker);
                    let outcome = Outcome::of(&result);
                    rows.push(MatrixRow {
                        file: file.name.clone(),
                        policy: policy_name,
                        head,
                        stop,
                        outcome,
                        as_predicted: predicted(file, &scan, stop, head, policy_name, outcome),
                        required_segments: count(&result, |c| c.required_segments),
                        substituted_segments: count(&result, |c| c.substituted_segments),
                        dropped_segments: count(&result, |c| c.dropped_segments),
                        detail: result.err().map(|e| e.to_string()).unwrap_or_default(),
                    });
                }
            }
        }
        rows
    });
    rows.into_iter().flatten().collect()
}

fn count(
    result: &Result<FinishPlan, ReplanError>,
    field: impl Fn(&ProofCertificate) -> usize,
) -> usize {
    result.as_ref().map_or(0, |plan| field(&plan.certificate))
}

const SAME_MATERIAL_ONLY: &MaterialRules = &MaterialRules {
    cross_material_pairs: Vec::new(),
    allow_cross_material_support_interface: false,
};

fn request<'a>(
    file: &'a CorpusFile,
    stop: StopPoint,
    head: u8,
    policy: &'a Policy,
) -> ReplanRequest<'a> {
    ReplanRequest {
        full_gcode: &file.gcode,
        stop,
        failed_head: head,
        policy,
        heads: &file.heads,
        rules: SAME_MATERIAL_ONLY,
        limits: &file.limits,
    }
}

/// What should happen, worked out from the crude scan alone.
fn predicted(
    file: &CorpusFile,
    scan: &Scan,
    stop: StopPoint,
    head: u8,
    policy: &str,
    outcome: Outcome,
) -> bool {
    let from = match stop {
        StopPoint::Line(line) => line,
        StopPoint::Layer(done) => scan.layer_lines[done as usize],
        StopPoint::ZHeight(z) => {
            let at = scan.layer_heights.iter().position(|height| *height > z);
            scan.layer_lines[at.unwrap_or(0)]
        }
    };
    let has_work = scan
        .paths
        .iter()
        .any(|(line, used)| *line >= from && *used == head);
    if !has_work {
        return outcome == Outcome::ProvenNoWorkLeft;
    }
    let own = file.heads.iter().find(|spec| spec.head == head);
    let has_spare = file.heads.iter().any(|spec| {
        spec.head != head
            && own
                .is_some_and(|own| own.material == spec.material && own.nozzle_mm == spec.nozzle_mm)
    });
    match policy {
        "same-material" if has_spare => outcome == Outcome::ProvenReassigned,
        "same-material" => outcome == Outcome::RefusedNoMatchingHead,
        "abort-if-critical" => outcome == Outcome::RefusedCritical,
        "other-material-agreed" => outcome == Outcome::ProvenReassigned,
        "other-material-silent" => outcome == Outcome::RefusedSilentMaterialChange,
        // The drop rule depends on geometry the crude scan does not model.
        _ => matches!(outcome, Outcome::ProvenDropped | Outcome::RefusedCannotDrop),
    }
}

// -------------------------------------------------------- planted errors ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Planted {
    DroppedPath,
    DuplicatedPath,
    DeadHeadUsed,
    SilentHeadSwap,
    HeightShift,
    SidewaysShift,
    WrongTemperature,
    CutShort,
    OutOfBounds,
    // Beyond the requested nine.
    FirstPathDropped,
    LayersReordered,
    FilamentModeLost,
    HeatWaitLost,
    LiftLost,
    HomingAdded,
    SpeedChanged,
    FanChanged,
    PushBackLost,
    BedTemperature,
    LowTravel,
    HeaterLeftOn,
    PrimeLost,
    PurgeOnPart,
    BedUpsetAtRestart,
    NozzleOverheated,
    HiddenLineBreak,
    EndingStepLost,
}

impl Planted {
    /// The nine kinds asked for.
    pub const CORE: [Self; 9] = [
        Self::DroppedPath,
        Self::DuplicatedPath,
        Self::DeadHeadUsed,
        Self::SilentHeadSwap,
        Self::HeightShift,
        Self::SidewaysShift,
        Self::WrongTemperature,
        Self::CutShort,
        Self::OutOfBounds,
    ];
    pub const EXTRA: [Self; 18] = [
        Self::FirstPathDropped,
        Self::LayersReordered,
        Self::FilamentModeLost,
        Self::HeatWaitLost,
        Self::LiftLost,
        Self::HomingAdded,
        Self::SpeedChanged,
        Self::FanChanged,
        Self::PushBackLost,
        Self::BedTemperature,
        Self::LowTravel,
        Self::HeaterLeftOn,
        Self::PrimeLost,
        Self::PurgeOnPart,
        Self::BedUpsetAtRestart,
        Self::NozzleOverheated,
        Self::HiddenLineBreak,
        Self::EndingStepLost,
    ];

    /// Reasons that count as catching this error for what it is.
    fn expected(self) -> &'static [Violation] {
        use Violation as V;
        match self {
            Self::DroppedPath | Self::FirstPathDropped => &[V::MissingPath],
            Self::DuplicatedPath => &[V::DuplicatePath],
            Self::DeadHeadUsed => &[V::ForbiddenHead],
            Self::SilentHeadSwap => &[V::Material],
            Self::HeightShift | Self::SidewaysShift => &[V::MissingPath],
            Self::WrongTemperature | Self::HeatWaitLost | Self::BedTemperature => {
                &[V::Temperature, V::Process]
            }
            Self::CutShort => &[V::Ending],
            Self::EndingStepLost => &[V::Ending, V::UnsafeMove],
            Self::PurgeOnPart => &[V::Retraction],
            Self::BedUpsetAtRestart | Self::NozzleOverheated => &[V::Temperature],
            Self::OutOfBounds => &[V::OutOfBounds],
            Self::LayersReordered => &[V::OrderChanged],
            // Reading amounts as positions also changes every later amount.
            Self::FilamentModeLost => &[V::UnsafeCommand, V::MissingPath],
            Self::HomingAdded | Self::HiddenLineBreak => &[V::UnsafeCommand],
            Self::LiftLost | Self::LowTravel => &[V::UnsafeMove],
            Self::SpeedChanged | Self::FanChanged => &[V::Process],
            Self::PushBackLost => &[V::Retraction, V::UnsafeMove],
            Self::PrimeLost => &[V::Retraction],
            Self::HeaterLeftOn => &[V::Ending],
        }
    }
}

/// A proven plan with the line positions the planted errors need.
struct Target {
    file: usize,
    policy: &'static str,
    rules: MaterialRules,
    stop: StopPoint,
    plan: FinishPlan,
    /// Byte range of each line in the plan's text.
    spans: Vec<(u32, u32)>,
    /// Printing paths, in order: line and position before it.
    paths: Vec<PathLine>,
    /// Printing paths whose own line states X.
    with_x: Vec<usize>,
    /// Filament-only pushes after the first path.
    pushes: Vec<usize>,
    head_lines: Vec<usize>,
    layers: Vec<usize>,
    restart_end: usize,
}

impl Target {
    fn line(&self, at: usize) -> &str {
        let (from, to) = self.spans[at];
        &self.plan.gcode[from as usize..to as usize]
    }

    fn lines(&self) -> Vec<&str> {
        (0..self.spans.len()).map(|at| self.line(at)).collect()
    }
}

struct PathLine {
    line: usize,
    start: [f64; 3],
    head: u8,
    heat: f64,
}

fn word(line: &str, letter: char) -> Option<f64> {
    line.split(';')
        .next()?
        .split_whitespace()
        .find_map(|word| word.strip_prefix(letter))?
        .parse()
        .ok()
}

fn target(
    file: usize,
    policy: &'static str,
    rules: MaterialRules,
    stop: StopPoint,
    plan: FinishPlan,
) -> Target {
    let gcode = plan.gcode.clone();
    let base = gcode.as_ptr() as usize;
    let mut out = Target {
        file,
        policy,
        rules,
        stop,
        paths: Vec::new(),
        with_x: Vec::new(),
        pushes: Vec::new(),
        head_lines: Vec::new(),
        layers: Vec::new(),
        restart_end: 0,
        spans: gcode
            .lines()
            .map(|line| {
                let from = line.as_ptr() as usize - base;
                (from as u32, (from + line.len()) as u32)
            })
            .collect(),
        plan,
    };
    let (mut at, mut relative, mut head) = ([0.0f64; 3], false, 0u8);
    let mut heat = [0.0f64; 4];
    for (i, line) in gcode.lines().enumerate() {
        let name = line.split_whitespace().next().unwrap_or("");
        match name {
            "G90" => relative = false,
            "G91" => relative = true,
            "T0" | "T1" | "T2" | "T3" => {
                head = name.as_bytes()[1] - b'0';
                out.head_lines.push(i);
            }
            "M104" | "M109" => {
                let slot = word(line, 'T').map_or(usize::from(head), |t| t as usize);
                heat[slot] = word(line, 'S').unwrap_or(0.0);
            }
            "G0" | "G1" | "G2" | "G3" => {
                let start = at;
                for (axis, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                    if let Some(value) = word(line, letter) {
                        at[axis] = if relative { at[axis] + value } else { value };
                    }
                }
                let e = word(line, 'E').unwrap_or(0.0);
                if e > 0.0 && start != at {
                    if word(line, 'X').is_some() && start[0] != at[0] {
                        out.with_x.push(out.paths.len());
                    }
                    out.paths.push(PathLine {
                        line: i,
                        start,
                        head,
                        heat: heat[usize::from(head)],
                    });
                } else if e > 0.0 && !out.paths.is_empty() {
                    out.pushes.push(i);
                }
            }
            _ if line == ";LAYER_CHANGE" => out.layers.push(i),
            _ if line.starts_with("; Drawplate: original toolpath") => out.restart_end = i,
            _ => {}
        }
    }
    out
}

fn swap_word(line: &str, letter: char, to: f64) -> String {
    line.split_whitespace()
        .map(|word| {
            if word.starts_with(letter) {
                format!("{letter}{to:.4}")
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Damage a proven plan. `None` when this plan has nowhere to plant this error.
fn plant(target: &Target, kind: Planted, file: &CorpusFile, rng: &mut Rng) -> Option<String> {
    let mut lines = target.lines();
    let restart = target.restart_end;
    let dead = target.plan.agreed.dead_head;
    let path = rng.pick(&target.paths)?;
    let edited: String;
    let find = |from: usize, to: usize, test: &dyn Fn(&str) -> bool| {
        (from..to).find(|&i| test(target.line(i)))
    };
    match kind {
        Planted::DroppedPath => {
            lines.remove(path.line);
        }
        Planted::FirstPathDropped => {
            lines.remove(target.paths[0].line);
        }
        Planted::DuplicatedPath => {
            // Go back to the start of the path and print it a second time.
            let [x, y, z] = path.start;
            edited = format!("G1 X{x:.6} Y{y:.6} Z{z:.6}\n{}", target.line(path.line));
            lines.insert(path.line + 1, &edited);
        }
        Planted::DeadHeadUsed => {
            let at = *rng.pick(&target.head_lines)?;
            edited = match rng.below(4) {
                0 => format!("T{dead}"),
                1 => format!("{}\nM109 S220 T{dead}", target.line(at)),
                2 => format!(
                    "SM_PRINT_PREEXTRUDE_FILAMENT INDEX={dead}\n{}",
                    target.line(at)
                ),
                _ => format!("{}\nM104 T{dead} S140", target.line(at)),
            };
            lines[at] = &edited;
        }
        Planted::SilentHeadSwap => {
            // Another working head quietly prints this path and what follows.
            let others: Vec<u8> = file
                .heads
                .iter()
                .map(|spec| spec.head)
                .filter(|&head| head != dead && head != path.head)
                .collect();
            let other = rng.pick(&others)?;
            let [x, y, z] = path.start;
            edited = format!(
                "M109 S{} T{other}\nT{other}\nG1 X{x:.6} Y{y:.6} Z{z:.6}",
                path.heat
            );
            lines.insert(path.line, &edited);
        }
        Planted::HeightShift => {
            let by = if rng.below(2) == 0 { 0.2 } else { -0.2 };
            edited = format!("G91\nG1 Z{by}\nG90");
            lines.insert(path.line, &edited);
        }
        Planted::SidewaysShift => {
            let path = &target.paths[*rng.pick(&target.with_x)?];
            let line = target.line(path.line);
            let by = if rng.below(2) == 0 { 0.15 } else { -0.15 };
            edited = swap_word(line, 'X', word(line, 'X')? + by);
            lines[path.line] = &edited;
        }
        Planted::WrongTemperature => {
            let by = [-60.0, -30.0, -10.0, 10.0, 30.0, 60.0][rng.below(6)];
            // Half of them wait for the wrong heat, so only the number is wrong.
            let command = ["M104", "M109"][rng.below(2)];
            edited = format!("{command} S{} T{}", path.heat + by, path.head);
            lines.insert(path.line, &edited);
        }
        Planted::CutShort => {
            // Anywhere up to the last character of the end marker.
            // Half of the cuts land after the last path, where nothing is
            // missing from the part itself.
            let text = &target.plan.gcode;
            let end = text.rfind(END_OF_PLAN)? + END_OF_PLAN.len() - 1;
            let from = if rng.below(2) == 0 {
                0
            } else {
                text.rfind("; Drawplate: everything off")?
            };
            let mut at = from + rng.below(end - from + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            return Some(text[..at].to_string());
        }
        Planted::OutOfBounds => {
            let limits = &file.limits;
            let to = [
                format!("X{}", limits.max_x + 25.0),
                format!("X{}", limits.min_x - 5.0),
                format!("Y{}", limits.max_y + 0.4),
                format!("Y{}", limits.min_y - 3.0),
                format!("Z{}", limits.max_z + 1.0),
                "Z-0.1".to_string(),
            ][rng.below(6)]
            .clone();
            let [x, y, z] = path.start;
            edited = format!("G1 {to}\nG1 X{x:.6} Y{y:.6} Z{z:.6}");
            lines.insert(path.line, &edited);
        }
        Planted::LayersReordered => {
            // Two neighbouring layers that both still print something.
            let prints = |from: usize, to: usize| {
                let first = target.paths.partition_point(|p| p.line < from);
                target.paths.get(first).is_some_and(|p| p.line < to)
            };
            let pairs: Vec<&[usize]> = target
                .layers
                .windows(3)
                .filter(|w| prints(w[0], w[1]) && prints(w[1], w[2]))
                .collect();
            let window = rng.pick(&pairs)?;
            let (a, b, c) = (window[0], window[1], window[2]);
            let moved: Vec<&str> = lines[b..c].iter().chain(&lines[a..b]).copied().collect();
            lines.splice(a..c, moved);
        }
        Planted::FilamentModeLost => {
            if rng.below(2) == 0 {
                edited = "M82".to_string();
                lines.insert(path.line, &edited);
            } else {
                lines.retain(|line| line.trim() != "M83" && !line.starts_with("M83 "));
            }
        }
        Planted::HeatWaitLost => {
            let waits: Vec<usize> = (0..restart)
                .filter(|&i| target.line(i).starts_with("M109 "))
                .collect();
            let at = *rng.pick(&waits)?;
            edited = target.line(at).replacen("M109", "M104", 1);
            lines[at] = &edited;
        }
        Planted::LiftLost => {
            let at = find(0, restart, &|line| line.starts_with("G1 Z"))?;
            lines.remove(at);
        }
        Planted::HomingAdded => {
            let command = [
                "G28",
                "G28 Z",
                "G28 X Y",
                "BED_MESH_CALIBRATE PROBE_COUNT=11,11",
                "PRINT_START",
                "DETECT_BED_PLATE",
                "SOME_UNKNOWN_MACRO",
            ][rng.below(7)];
            let at = if rng.below(2) == 0 {
                rng.below(restart)
            } else {
                path.line
            };
            lines.insert(at, command);
        }
        Planted::SpeedChanged => {
            edited = [
                "G1 F61.7",
                "M220 S137",
                "SET_VELOCITY_LIMIT ACCEL=12345",
                "M221 S91",
            ][rng.below(4)]
            .to_string();
            // A path that states its own speed would hide the first of these.
            let quiet: Vec<&PathLine> = target
                .paths
                .iter()
                .filter(|p| word(target.line(p.line), 'F').is_none())
                .collect();
            lines.insert(rng.pick(&quiet)?.line, &edited);
        }
        Planted::FanChanged => {
            edited = ["M106 S13.7", "M106 P2 S13.7"][rng.below(2)].to_string();
            lines.insert(path.line, &edited);
        }
        Planted::PushBackLost => {
            lines.remove(*rng.pick(&target.pushes)?);
        }
        Planted::BedTemperature => {
            edited = format!("M140 S{}", [0, 35, 111][rng.below(3)]);
            lines.insert(path.line, &edited);
        }
        Planted::LowTravel => {
            // A trip across the part at printing height, back to the same spot.
            let [x, y, z] = path.start;
            edited = format!(
                "G1 X{:.6} Y{:.6}\nG1 X{x:.6} Y{y:.6} Z{z:.6}",
                (file.limits.min_x + file.limits.max_x) / 2.0 + 0.123,
                (file.limits.min_y + file.limits.max_y) / 2.0 + 0.456,
            );
            lines.insert(path.line, &edited);
        }
        Planted::HeaterLeftOn => {
            let used: Vec<u8> = (0..4)
                .filter(|head| target.paths.iter().any(|p| p.head == *head))
                .collect();
            let head = rng.pick(&used)?;
            edited = format!("M104 S180 T{head}");
            let off = format!("M104 S0 T{head}");
            let at = lines.iter().rposition(|line| **line == *off)?;
            lines[at] = &edited;
        }
        Planted::PurgeOnPart => {
            // Squeeze out a blob while a head is up and hot during the restart.
            let primes: Vec<usize> = (0..restart)
                .filter(|&i| target.line(i).starts_with("SM_PRINT_PREEXTRUDE_FILAMENT"))
                .collect();
            let at = *rng.pick(&primes)? + rng.below(2);
            lines.insert(at, ["G1 E60 F300", "M83\nG1 E5 F300"][rng.below(2)]);
        }
        Planted::BedUpsetAtRestart => {
            let heat = [0, 30, 115][rng.below(3)];
            // Undone at once, so that only the moment itself is wrong.
            let at = find(0, restart, &|line| line.starts_with("M140 "))?;
            edited = format!("M190 S{heat}");
            lines.insert(at, &edited);
        }
        Planted::NozzleOverheated => {
            let waits: Vec<usize> = (0..restart)
                .filter(|&i| target.line(i).starts_with("M109 "))
                .collect();
            let at = *rng.pick(&waits)?;
            let head = word(target.line(at), 'T')?;
            edited = format!("M109 S{} T{head}", 300 + rng.below(50));
            lines.insert(at, &edited);
        }
        Planted::EndingStepLost => {
            // One step after the last path: a final move or the end macro.
            let last = target.paths.last()?.line;
            let steps: Vec<usize> = (last + 1..target.spans.len())
                .filter(|&i| {
                    let line = target.line(i);
                    line.starts_with("G1 Z") || line == "PRINT_END" || line.starts_with("G28")
                })
                .collect();
            lines.remove(*rng.pick(&steps)?);
        }
        Planted::HiddenLineBreak => {
            lines.insert(path.line, "; a note\rG28 Z");
        }
        Planted::PrimeLost => {
            let first = target.paths[0].head;
            let prime = format!("SM_PRINT_PREEXTRUDE_FILAMENT INDEX={first}");
            let until = target.paths[0].line;
            if (0..until).filter(|&i| target.line(i) == prime).count() != 1 {
                return None;
            }
            lines.remove(find(0, until, &|line| line == prime)?);
        }
    }
    Some(lines.join("\n"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlantedTally {
    pub planted: usize,
    pub caught: usize,
    /// Caught, and the listed reasons include the right kind of reason.
    pub right_reason: usize,
}

#[derive(Clone, Debug, Default)]
pub struct PlantedReport {
    pub proven_plans_used: usize,
    pub files_used: usize,
    /// Of those, plans that really move or leave out work.
    pub plans_with_changed_work: usize,
    pub by_kind: BTreeMap<Planted, PlantedTally>,
    pub by_policy: BTreeMap<&'static str, PlantedTally>,
    /// Any error the checker accepted. Must be empty.
    pub accepted: Vec<String>,
    /// First few catches without the expected reason, for review.
    pub other_reason: Vec<String>,
}

impl PlantedReport {
    pub fn total(&self) -> PlantedTally {
        let mut sum = PlantedTally::default();
        for tally in self.by_kind.values() {
            sum.planted += tally.planted;
            sum.caught += tally.caught;
            sum.right_reason += tally.right_reason;
        }
        sum
    }
}

/// Policies whose plans change something.
pub const PLANNING_POLICIES: [&str; 3] = ["same-material", "drop", "other-material-agreed"];

/// Proven plans spread over every file, head, part of the print and policy.
/// Up to `per_file` plans for each file and policy, those that move or leave out
/// work first.
fn proven_targets(files: &[CorpusFile], per_file: usize, threads: usize) -> Vec<Target> {
    let made = spread(files.len() * PLANNING_POLICIES.len(), threads, |job| {
        let at = job / PLANNING_POLICIES.len();
        let policy_name = PLANNING_POLICIES[job % PLANNING_POLICIES.len()];
        let file = &files[at];
        let scan = scan(&file.gcode);
        let checker = PreparedOriginal::new(&file.gcode);
        let heads = active_heads(&scan);
        let stops = stop_points(&scan, 20);
        let (mut changed, mut unchanged) = (Vec::new(), Vec::new());
        // Walk heads fastest, and stops with a stride that visits all of them.
        for i in 0..heads.len() * stops.len() {
            if changed.len() == per_file {
                break;
            }
            let head = heads[i % heads.len()];
            let stop = stops[(i / heads.len() * 7 + i % heads.len() * 3) % stops.len()];
            let Some((policy, rules)) = policy_named(policy_name, file, head) else {
                continue;
            };
            let mut request = request(file, stop, head, &policy);
            request.rules = &rules;
            if let Ok(plan) = replan_prepared(&request, &checker) {
                if !plan.dead_head_had_no_work {
                    changed.push(target(at, policy_name, rules, stop, plan));
                } else if unchanged.len() < per_file {
                    unchanged.push(target(at, policy_name, rules, stop, plan));
                }
            }
        }
        unchanged.truncate(per_file - changed.len());
        changed.append(&mut unchanged);
        changed
    });
    made.into_iter().flatten().collect()
}

fn judge(
    target: &Target,
    checker: &PreparedOriginal,
    files: &[CorpusFile],
    text: &str,
) -> ProofCertificate {
    let file = &files[target.file];
    checker.prove(
        target.stop,
        text,
        &Agreement {
            heads: &file.heads,
            map: &target.plan.agreed,
            rules: &target.rules,
            limits: &file.limits,
        },
    )
}

/// Plant `core` errors of each requested kind and `extra` of each other kind.
pub fn run_planted_errors(
    files: &[CorpusFile],
    plans_per_file: usize,
    core: usize,
    extra: usize,
    seed: u64,
    threads: usize,
) -> PlantedReport {
    let targets = proven_targets(files, plans_per_file, threads);
    let checkers = spread(files.len(), threads, |at| {
        PreparedOriginal::new(&files[at].gcode)
    });
    let mut files_used: Vec<usize> = targets.iter().map(|t| t.file).collect();
    files_used.dedup();
    let mut report = PlantedReport {
        proven_plans_used: targets.len(),
        files_used: files_used.len(),
        plans_with_changed_work: targets
            .iter()
            .filter(|t| !t.plan.dead_head_had_no_work)
            .count(),
        ..PlantedReport::default()
    };
    if targets.is_empty() {
        return report;
    }
    let mut jobs = Vec::new();
    for (kinds, each) in [(&Planted::CORE[..], core), (&Planted::EXTRA[..], extra)] {
        for &kind in kinds {
            jobs.extend((0..each).map(|i| (kind, i)));
        }
    }
    let results = spread(jobs.len(), threads, |at| {
        let (kind, i) = jobs[at];
        let mut rng = Rng::new(seed ^ (at as u64).wrapping_mul(0x5851_f42d_4c95_7f2d));
        // A plan without a place for this error passes the turn to the next.
        for step in 0..targets.len() {
            let target = &targets[(i + step) % targets.len()];
            let file = &files[target.file];
            let Some(text) = plant(target, kind, file, &mut rng) else {
                continue;
            };
            if text.trim_end() == target.plan.gcode.trim_end() {
                continue;
            }
            let cert = judge(target, &checkers[target.file], files, &text);
            let right = kind.expected().iter().any(|&reason| cert.count(reason) > 0);
            let label = format!(
                "{kind:?} #{i} in {} ({}) dead Head {} {:?}: {}",
                file.name,
                target.policy,
                target.plan.agreed.dead_head + 1,
                target.stop,
                cert.counterexamples
                    .first()
                    .map_or_else(|| "accepted".to_string(), ToString::to_string)
            );
            return Some((kind, target.policy, !cert.is_proven(), right, label));
        }
        None
    });
    for (kind, policy, caught, right, label) in results.into_iter().flatten() {
        for tally in [
            report.by_kind.entry(kind).or_default(),
            report.by_policy.entry(policy).or_default(),
        ] {
            tally.planted += 1;
            tally.caught += usize::from(caught);
            tally.right_reason += usize::from(caught && right);
        }
        if !caught {
            report.accepted.push(label);
        } else if !right && report.other_reason.len() < 12 {
            report.other_reason.push(label);
        }
    }
    report
}

/// Judge undamaged plans against the wrong facts: another stop point, a spool or
/// nozzle that is not the agreed one, a missing agreement. All must be refused.
/// Returns `(tried, refused, first few that were accepted)`.
pub fn run_wrong_agreements(
    files: &[CorpusFile],
    plans_per_file: usize,
    threads: usize,
) -> (usize, usize, Vec<String>) {
    let targets = proven_targets(files, plans_per_file, threads);
    let checkers = spread(files.len(), threads, |at| {
        PreparedOriginal::new(&files[at].gcode)
    });
    let results = spread(targets.len(), threads, |at| {
        let target = &targets[at];
        let file = &files[target.file];
        let scan = scan(&file.gcode);
        let agreed = &target.plan.agreed;
        let from = match target.stop {
            StopPoint::Line(line) => line,
            StopPoint::Layer(done) => scan.layer_lines[done as usize],
            StopPoint::ZHeight(z) => {
                let layer = scan.layer_heights.iter().position(|height| *height > z);
                scan.layer_lines[layer.unwrap_or(0)]
            }
        };
        // Exactly one path more, and exactly one path fewer, already printed. In
        // a plan that leaves work out, step over that work: it is in neither.
        let next = scan.paths.partition_point(|(line, _)| *line < from);
        let kept =
            |path: &&(usize, u8)| !(agreed.may_drop_dead_head_work && path.1 == agreed.dead_head);
        let mut tries = Vec::new();
        let after = scan.paths[next..]
            .iter()
            .find(kept)
            .map(|(line, _)| line + 1);
        let before = scan.paths[..next].iter().rfind(kept).map(|(line, _)| *line);
        for line in [after, before].into_iter().flatten() {
            tries.push((
                "stop point off by one path",
                StopPoint::Line(line),
                file.heads.clone(),
                agreed.clone(),
            ));
        }
        if let Some(swap) = agreed.substitutions.first() {
            let mut none = agreed.clone();
            none.substitutions.clear();
            tries.push(("no agreement", target.stop, file.heads.clone(), none));
            let mut other = agreed.clone();
            other.substitutions[0].to = (0..4)
                .find(|h| *h != swap.to && *h != swap.from)
                .unwrap_or(0);
            tries.push((
                "agreed on another head",
                target.stop,
                file.heads.clone(),
                other,
            ));
            let slot = file
                .heads
                .iter()
                .position(|h| h.head == swap.to)
                .unwrap_or(0);
            let mut spools = file.heads.clone();
            spools[slot].material = "NYLON".into();
            tries.push((
                "another material is loaded",
                target.stop,
                spools,
                agreed.clone(),
            ));
            let mut spools = file.heads.clone();
            spools[slot].nozzle_mm += 0.2;
            tries.push((
                "another nozzle is fitted",
                target.stop,
                spools,
                agreed.clone(),
            ));
            let mut spools = file.heads.clone();
            spools.remove(slot);
            tries.push((
                "the replacement head is missing",
                target.stop,
                spools,
                agreed.clone(),
            ));
        }
        let accepted: Vec<String> = tries
            .iter()
            .filter(|(_, stop, heads, map)| {
                checkers[target.file]
                    .prove(
                        *stop,
                        &target.plan.gcode,
                        &Agreement {
                            heads,
                            map,
                            rules: &target.rules,
                            limits: &file.limits,
                        },
                    )
                    .is_proven()
            })
            .map(|(what, ..)| format!("{what}: {} {:?}", file.name, target.stop))
            .collect();
        (tries.len(), accepted)
    });
    let tried = results.iter().map(|(tried, _)| tried).sum();
    let accepted: Vec<String> = results
        .into_iter()
        .flat_map(|(_, accepted)| accepted)
        .collect();
    (tried, tried - accepted.len(), accepted)
}

/// Edits that change nothing a printer would do. Returns `(tried, still proven)`.
pub fn run_harmless_edits(
    files: &[CorpusFile],
    plans_per_file: usize,
    each: usize,
    seed: u64,
    threads: usize,
) -> (usize, usize) {
    let targets = proven_targets(files, plans_per_file, threads);
    let checkers = spread(files.len(), threads, |at| {
        PreparedOriginal::new(&files[at].gcode)
    });
    let results = spread(targets.len() * each, threads, |at| {
        let target = &targets[at % targets.len()];
        let mut rng = Rng::new(seed.wrapping_add(at as u64));
        let mut lines = target.lines();
        let note = [
            "; a note",
            "",
            "M73 P42 R7",
            "M400",
            "M117 almost done",
            "SET_PRINT_STATS_INFO CURRENT_LAYER=3",
        ][at / targets.len() % 6];
        // Anywhere up to the end marker; nothing may follow that.
        let end = lines
            .iter()
            .position(|line| *line == END_OF_PLAN)
            .unwrap_or(0);
        lines.insert(rng.below(end + 1), note);
        judge(target, &checkers[target.file], files, &lines.join("\r\n")).is_proven()
    });
    (results.len(), results.iter().filter(|ok| **ok).count())
}

// ------------------------------------------------------------- gap study ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GapStudy {
    pub cases: usize,
    /// The hole really hid at least one head change.
    pub hid_a_swap: usize,
    /// A recorder that simply counts visible changes gets the total wrong.
    pub naive_count_wrong: usize,
    pub ended_unseen: usize,
    pub without_file: GapScore,
    pub with_file: GapScore,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GapScore {
    pub unambiguous: usize,
    pub ambiguous: usize,
    /// Certain and wrong. Must be zero.
    pub false_certainty: usize,
    /// The true swap count fell outside the reported range. Must be zero.
    pub truth_excluded: usize,
}

/// Simulated prints with a known history and one connection hole each.
pub fn run_gap_study(cases: usize, seed: u64) -> GapStudy {
    let mut study = GapStudy {
        cases,
        ..GapStudy::default()
    };
    for case in 0..cases {
        let mut rng = Rng::new(seed.wrapping_add(case as u64 * 7919));
        // The true print: heads change at known moments, never under 9 s apart
        // (the shortest swap in the retained hardware receipt).
        let heads = 2 + rng.below(3) as u8;
        let length = rng.seconds(1200.0, 7200.0);
        let layers = 20 + rng.below(180) as u32;
        let slowest = [40.0, 200.0, 900.0][rng.below(3)];
        let layer_at =
            |t: f64| 1 + ((t / length) * f64::from(layers)).min(f64::from(layers) - 1.0) as u32;
        let mut swaps: Vec<(f64, u8)> = vec![(0.0, 0)];
        let mut t = rng.seconds(9.0, slowest);
        while t < length {
            let now = swaps[swaps.len() - 1].1;
            let next = (now + 1 + rng.below(usize::from(heads) - 1) as u8) % heads;
            swaps.push((t, next));
            t += rng.seconds(9.0, slowest);
        }
        let head_at = |t: f64| swaps[swaps.partition_point(|s| s.0 <= t).max(1) - 1].1;
        let swaps_by = |t: f64| swaps.partition_point(|s| s.0 <= t).max(1) as u32 - 1;

        // One in four prints ends (finished or cancelled) inside the hole.
        let hidden_end = rng.below(4) == 0;
        let cancelled_at = if hidden_end {
            rng.seconds(length * 0.3, length)
        } else {
            length
        };
        let hole_length = rng.seconds(10.0, 900.0);
        let (hole_from, hole_to) = if hidden_end {
            (
                cancelled_at - hole_length.min(cancelled_at - 5.0) * 0.5,
                cancelled_at + hole_length,
            )
        } else {
            let from = rng.seconds(5.0, length * 0.8);
            (from, (from + hole_length).min(length))
        };
        // The recording begins while the printer is idle. Otherwise the start is a second hole.
        let mut log = vec![Observation {
            t_s: -1.0,
            layer: None,
            active_head: Some(0),
            print_state: PrintState::Standby,
            seq_gap: 0,
        }];
        let mut lost = 0;
        let period = rng.seconds(1.0, 5.0);
        let mut t = 0.0;
        while t <= cancelled_at.max(hole_to) + 2.0 * period {
            let state = if t < cancelled_at {
                PrintState::Printing
            } else if hidden_end {
                PrintState::Standby
            } else {
                PrintState::Complete
            };
            let seen_at = t.min(cancelled_at);
            if t > hole_from && t < hole_to {
                lost += 1;
            } else {
                log.push(Observation {
                    t_s: t,
                    layer: Some(layer_at(seen_at)),
                    active_head: Some(head_at(seen_at)),
                    print_state: state,
                    seq_gap: std::mem::take(&mut lost),
                });
            }
            t += period;
        }
        let truth = swaps_by(cancelled_at);
        let visible = log
            .windows(2)
            .filter(|pair| pair[0].active_head != pair[1].active_head)
            .count() as u32;
        study.hid_a_swap += usize::from(
            swaps_by(hole_to.min(cancelled_at)) > swaps_by(hole_from.min(cancelled_at)),
        );
        study.naive_count_wrong += usize::from(visible != truth);
        study.ended_unseen += usize::from(hidden_end);

        // The sliced file's own order of heads.
        let mut plan = Vec::new();
        let mut marks: Vec<f64> = swaps.iter().map(|s| s.0).collect();
        marks.extend((0..layers).map(|l| length * f64::from(l) / f64::from(layers) + 1e-6));
        marks.sort_by(f64::total_cmp);
        for t in marks {
            plan.push(PlannedStretch {
                layer: layer_at(t),
                head: head_at(t),
            });
        }
        let end = log.last().map_or(0.0, |o| o.t_s);
        for (score, plan) in [
            (&mut study.without_file, Vec::new()),
            (&mut study.with_file, plan),
        ] {
            let rules = TrackerRules {
                heads,
                // Below the shortest swap seen, so the range errs on the wide side.
                min_swap_s: Some(5.0),
                max_silence_s: 10.0,
                plan,
            };
            match judge_history(&rules, &log, end) {
                HistoryVerdict::Unambiguous(known) => {
                    score.unambiguous += 1;
                    let right = known.swaps == truth
                        && !hidden_end
                        && known.state == PrintState::Complete
                        && known.head == Some(head_at(cancelled_at));
                    score.false_certainty += usize::from(!right);
                }
                HistoryVerdict::Ambiguous {
                    min_possible_swaps: low,
                    max_possible_swaps: high,
                    could_have_stopped_early,
                    ..
                } => {
                    score.ambiguous += 1;
                    let inside = truth >= low && high.is_none_or(|high| truth <= high);
                    score.truth_excluded +=
                        usize::from(!inside || (hidden_end && !could_have_stopped_early));
                }
                HistoryVerdict::NoData => score.truth_excluded += 1,
            }
        }
    }
    study
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(materials: [&str; 4]) -> Vec<HeadSpec> {
        materials
            .iter()
            .enumerate()
            .map(|(head, material)| HeadSpec {
                head: head as u8,
                material: material.to_string(),
                color: format!("spool {head}"),
                nozzle_mm: 0.6,
                temp_min_c: if *material == "PLA" { 190.0 } else { 200.0 },
                temp_max_c: if *material == "PLA" { 240.0 } else { 270.0 },
                print_temp_c: if *material == "PLA" { 215.0 } else { 240.0 },
                bed_min_c: 0.0,
                bed_max_c: 110.0,
            })
            .collect()
    }

    fn fixtures() -> Vec<CorpusFile> {
        let file = |name: &str, gcode: &str, materials| CorpusFile {
            name: name.into(),
            gcode: gcode.into(),
            heads: heads(materials),
            limits: BedLimits::U1,
        };
        vec![
            file(
                "four heads",
                include_str!("../../../../fixtures/gcode/tpu-spike-06.gcode"),
                ["PLA", "PETG", "PLA", "TPU"],
            ),
            file(
                "two materials",
                include_str!("../../../../fixtures/gcode/mixed-06.gcode"),
                ["PLA", "PETG", "PLA", "PLA"],
            ),
            file(
                "one head",
                include_str!("../../../../fixtures/gcode/pla-06.gcode"),
                ["PLA", "PLA", "PLA", "PLA"],
            ),
        ]
    }

    #[test]
    fn every_fixture_head_and_stop_point_is_proven_or_cleanly_refused() {
        let rows = run_matrix(&fixtures(), 20, 2);
        // 4 + 2 + 1 heads x 20 stops x 5 policies, less the two swaps that need
        // a second material in the single-material file.
        assert_eq!(rows.len(), 7 * 20 * 5 - 20 * 2);
        for row in &rows {
            assert!(row.as_predicted, "{row:?}");
            assert_ne!(row.outcome, Outcome::RefusedByChecker, "{row:?}");
        }
        assert!(
            rows.iter()
                .any(|row| row.outcome == Outcome::ProvenReassigned)
        );
        assert!(rows.iter().any(|row| row.outcome == Outcome::ProvenDropped));
    }

    /// Moved, shared and left-out work changes where the printer resets the flow. Every plan still
    /// has to print each path at the original's flow.
    #[test]
    fn a_flow_set_for_one_head_survives_no_plan_on_another() {
        let mut files = fixtures();
        for file in &mut files {
            let own_flow = file.gcode.replace("\nT0\n", "\nT0\nM221 S92\n");
            assert_ne!(own_flow, file.gcode, "{}", file.name);
            file.gcode = own_flow;
        }
        for row in run_matrix(&files, 10, 2) {
            assert!(row.as_predicted, "{row:?}");
            assert_ne!(row.outcome, Outcome::RefusedByChecker, "{row:?}");
        }
    }

    #[test]
    fn no_planted_error_is_ever_proven() {
        let report = run_planted_errors(&fixtures(), 2, 9, 9, 7, 2);
        assert_eq!(
            report.by_kind.len(),
            Planted::CORE.len() + Planted::EXTRA.len()
        );
        assert_eq!(report.accepted, Vec::<String>::new());
        // Same material, dropped work and changed material must all be tried.
        assert_eq!(report.by_policy.len(), PLANNING_POLICIES.len());
        let total = report.total();
        assert_eq!(total.planted, 9 * report.by_kind.len());
        assert_eq!(
            total.right_reason, total.planted,
            "{:?}",
            report.other_reason
        );
    }

    #[test]
    fn harmless_edits_stay_proven_and_wrong_facts_do_not() {
        let (tried, proven) = run_harmless_edits(&fixtures(), 2, 6, 3, 2);
        assert!(tried >= 30);
        assert_eq!(tried, proven);
        let (tried, refused, accepted) = run_wrong_agreements(&fixtures(), 2, 2);
        assert!(tried >= 30);
        assert_eq!((tried, accepted), (refused, Vec::new()));
    }

    #[test]
    fn the_gap_tracker_is_never_certain_and_wrong() {
        let study = run_gap_study(2000, 20_261_223);
        for score in [study.without_file, study.with_file] {
            assert_eq!(score.unambiguous + score.ambiguous, 2000);
            assert_eq!((score.false_certainty, score.truth_excluded), (0, 0));
        }
        assert!(study.hid_a_swap > 1000 && study.with_file.unambiguous > 1000);
    }
}
