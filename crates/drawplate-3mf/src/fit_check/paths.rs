#![forbid(unsafe_code)]

//! Lane A. The commanded lines and the layers they lie on.

use super::types::{Layer, Line, LineKind, MAX_LINES, NotChecked, Paths, Settings};
use crate::my_u1_fit::{HEADS, Move, Step, Walker, bare_command, word, words};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;
use std::io::BufRead;

/// Longest straight piece an arc is cut into.
const PIECE_MM: f64 = 0.3;
/// And the furthest a piece may fall inside its arc, so that small round holes keep their size.
const SAGITTA_MM: f64 = 0.005;
/// Below this path length E has too few digits to give a width.
const MIN_E_PATH_MM: f64 = 0.15;
/// A rounded line is wider than a block with the same plastic by this much per mm of height.
const ROUNDING: f64 = 1.0 - PI / 4.0;
/// Further out than any printer reaches, in mm. Numbers past it are not believed.
const MAX_MM: f64 = 1e4;
/// The lowest layer and the thinnest line that are believed.
const MIN_MM: f64 = 1e-3;

/// `Err` means the G-code could not be read. A plate that can be read but not checked comes back
/// with [`Paths::stop`] set.
pub(crate) fn read_paths(gcode: impl BufRead, settings: &Settings) -> Result<Paths, String> {
    read_paths_capped(gcode, settings, MAX_LINES)
}

pub(super) fn read_paths_capped(
    mut gcode: impl BufRead,
    settings: &Settings,
    cap: usize,
) -> Result<Paths, String> {
    let mut reader = Reader::new(settings, cap);
    let mut line = Vec::new();
    loop {
        line.clear();
        if gcode
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("Cannot read the G-code: {e}"))?
            == 0
        {
            return Ok(reader.finish());
        }
        reader.line(&String::from_utf8_lossy(&line));
        if reader.over {
            return Ok(Paths {
                lw: reader.line_width(),
                stop: Some(whole(&format!(
                    "it has more than {cap} lines of plastic, too many to check here."
                ))),
                ..Paths::default()
            });
        }
    }
}

fn whole(why: &str) -> NotChecked {
    NotChecked::new("Everything on this plate", why)
}

/// What the label in force says about a line.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Label {
    Plastic(LineKind),
    /// Tower, start and end code, skirt and ironing: not part of the part.
    Skip,
}

fn label(role: &str) -> Label {
    use LineKind::{Brim, Fill, Inner, Outer, Overhang, Support, Unknown};
    Label::Plastic(match role {
        "Outer wall" => Outer,
        "Overhang wall" => Overhang,
        "Inner wall" => Inner,
        "Sparse infill"
        | "Internal solid infill"
        | "Top surface"
        | "Bottom surface"
        | "Gap infill"
        | "Bridge"
        | "Internal Bridge"
        | "Floating vertical shell" => Fill,
        "Brim" => Brim,
        "Support" | "Support interface" | "Support transition" => Support,
        "Custom" | "Prime tower" | "Wipe tower" | "Skirt" | "Ironing" => return Label::Skip,
        _ => Unknown,
    })
}

/// Lines in file order, and where each stretch of one layer begins.
#[derive(Default)]
struct Bucket {
    lines: Vec<Line>,
    /// Layer number and first line of each stretch.
    runs: Vec<(u32, usize)>,
}

impl Bucket {
    fn push(&mut self, layer: u32, line: Line) {
        if self.runs.last().is_none_or(|&(on, _)| on != layer) {
            self.runs.push((layer, self.lines.len()));
        }
        self.lines.push(line);
    }

    /// The lines of each layer, by layer number.
    fn by_layer(&self) -> HashMap<u32, Vec<&[Line]>> {
        let mut out: HashMap<u32, Vec<&[Line]>> = HashMap::new();
        for (i, &(layer, from)) in self.runs.iter().enumerate() {
            let to = self.runs.get(i + 1).map_or(self.lines.len(), |r| r.1);
            out.entry(layer).or_default().push(&self.lines[from..to]);
        }
        out
    }
}

/// One `;Z:` height.
#[derive(Default)]
struct Level {
    top: f64,
    /// Length of outer and inner wall by line height in tenths of a micron.
    walls: Vec<(i64, f64)>,
}

struct Reader<'a> {
    settings: &'a Settings,
    cap: usize,
    over: bool,
    walker: Walker,
    label: Label,
    skirt: bool,
    tower: bool,
    tool: Option<u32>,
    /// `;WIDTH:`, `;HEIGHT:` and `M221`.
    width: f64,
    height: f64,
    flow_override: f64,
    levels: Vec<Level>,
    by_top: BTreeMap<i64, u32>,
    level: Option<u32>,
    last_top: f64,
    /// Height to use while the file gives none: the step up to this layer.
    step: f64,
    /// `v` of a part line holds its plastic area until its layer height is known.
    parts: Bucket,
    brim: Bucket,
    support: Bucket,
    /// Labelled widths of outer walls, and of all part lines, in tenths of a micron.
    outer_widths: BTreeMap<u32, usize>,
    part_widths: BTreeMap<u32, usize>,
    labelled: bool,
    radius_arcs: usize,
    no_start: usize,
    absurd: usize,
}

impl<'a> Reader<'a> {
    fn new(settings: &'a Settings, cap: usize) -> Self {
        Self {
            settings,
            cap,
            over: false,
            walker: Walker::default(),
            label: Label::Plastic(LineKind::Unknown),
            skirt: false,
            tower: false,
            tool: None,
            width: 0.0,
            height: 0.0,
            flow_override: 1.0,
            levels: Vec::new(),
            by_top: BTreeMap::new(),
            level: None,
            last_top: 0.0,
            step: 0.0,
            parts: Bucket::default(),
            brim: Bucket::default(),
            support: Bucket::default(),
            outer_widths: BTreeMap::new(),
            part_widths: BTreeMap::new(),
            labelled: false,
            radius_arcs: 0,
            no_start: 0,
            absurd: 0,
        }
    }

    fn line(&mut self, text: &str) {
        let from = self.walker.pos;
        match self.walker.step(text) {
            Step::Move(step) if step.deposits() => {
                let to = self.walker.pos;
                self.deposit(text, &step, [from[0], from[1]], [to[0], to[1]]);
            }
            // An arc so flat that its length comes out as nothing still moves the head.
            Step::Move(step)
                if step.e_mm > 0.0
                    && step.names_xy
                    && from[..2] != self.walker.pos[..2]
                    && self.level.is_some()
                    && matches!(self.label, Label::Plastic(_)) =>
            {
                self.absurd += 1;
            }
            Step::Comment(comment) => self.comment(comment.trim()),
            Step::Tool => {
                if self.walker.tool != self.tool {
                    self.tool = self.walker.tool;
                    self.label = Label::Plastic(LineKind::Unknown);
                    self.skirt = false;
                }
            }
            Step::Command { word, args } if word.eq_ignore_ascii_case("M221") => {
                if let Some(percent) = self::word(args, b'S').filter(|&s| s > 0.0) {
                    self.flow_override = percent / 100.0;
                }
            }
            _ => {}
        }
    }

    fn comment(&mut self, text: &str) {
        let value = |rest: &str| {
            rest.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| (MIN_MM..=MAX_MM).contains(v))
        };
        if text == "LAYER_CHANGE" {
            if self.label == Label::Plastic(LineKind::Brim) || self.skirt {
                self.label = Label::Plastic(LineKind::Unknown);
                self.skirt = false;
            }
            self.tower = false;
        } else if let Some(role) = text.strip_prefix("TYPE:") {
            let role = role.trim();
            self.label = label(role);
            self.skirt = role == "Skirt";
        } else if let Some(rest) = text.strip_prefix("WIDTH:") {
            self.width = value(rest).unwrap_or(0.0);
        } else if let Some(rest) = text.strip_prefix("HEIGHT:") {
            self.height = value(rest).unwrap_or(0.0);
        } else if let Some(top) = text.strip_prefix("Z:").and_then(value) {
            let key = (top * 1e4).round() as i64;
            let top = key as f64 / 1e4;
            let levels = &mut self.levels;
            let level = *self.by_top.entry(key).or_insert_with(|| {
                levels.push(Level {
                    top,
                    walls: Vec::new(),
                });
                levels.len() as u32 - 1
            });
            self.level = Some(level);
            if top >= self.last_top + MIN_MM {
                self.step = top - self.last_top;
                self.last_top = top;
            } else if top <= self.last_top - MIN_MM {
                self.step = top;
                self.last_top = top;
            }
        } else if text.starts_with("WIPE_TOWER_START") {
            self.tower = true;
        } else if text.starts_with("WIPE_TOWER_END") {
            self.tower = false;
        }
    }

    fn deposit(&mut self, text: &str, step: &Move, from: [Option<f64>; 2], to: [Option<f64>; 2]) {
        // Nothing before the first layer belongs to the part.
        let (Some(level), Label::Plastic(kind), false) = (self.level, self.label, self.tower)
        else {
            return;
        };
        let code = bare_command(text.split(';').next().unwrap_or(""));
        let arc = matches!(words(code).next(), Some((b'G', n)) if n == 2.0 || n == 3.0);
        if arc && word(code, b'R').is_some() {
            self.radius_arcs += 1;
            return;
        }
        let ([Some(x0), Some(y0)], [Some(x1), Some(y1)], Some(path)) = (from, to, step.path_mm)
        else {
            self.no_start += 1;
            return;
        };
        if step.unresolved || path <= 0.0 {
            self.no_start += 1;
            return;
        }

        let head = match self.walker.tool {
            Some(t) if (t as usize) < HEADS => t as u8 + 1,
            _ => 0,
        };
        let diameter = self.settings.diameter(head);
        let mut area = step.e_mm * PI / 4.0 * diameter * diameter * self.flow_override
            / (path * self.settings.flow(head));
        let height = if self.height > 0.0 {
            self.height
        } else {
            self.step
        };
        if height < MIN_MM {
            self.absurd += 1;
            return;
        }
        let width = if path < MIN_E_PATH_MM && self.width > height * ROUNDING {
            area = height * (self.width - height * ROUNDING);
            self.width
        } else {
            area / height + height * ROUNDING
        };

        self.labelled |= kind != LineKind::Unknown;
        // A number that fails this would poison every sum and grid built on it.
        let sane = |v: &f64| v.abs() <= MAX_MM;
        if ![x0, y0, x1, y1, width, area / height].iter().all(sane) {
            self.absurd += 1;
            return;
        }
        let mut line = Line {
            a: [x0 as f32, y0 as f32],
            b: [x1 as f32, y1 as f32],
            v: (area / height) as f32,
            w: width as f32,
            kind,
            head,
        };

        // An arc becomes straight pieces.
        let (mut pieces, mut centre, mut start, mut sweep) = (1.0, [0.0; 2], 0.0, 0.0);
        if arc {
            let i = word(code, b'I').unwrap_or(0.0);
            let j = word(code, b'J').unwrap_or(0.0);
            let radius = i.hypot(j);
            if radius > 0.0 {
                let turn = if matches!(words(code).next(), Some((_, n)) if n == 2.0) {
                    -1.0
                } else {
                    1.0
                };
                centre = [x0 + i, y0 + j];
                start = (-j).atan2(-i);
                sweep = turn * path / radius;
                // A piece turning by this falls SAGITTA_MM inside the arc, or a little less.
                let longest = (PIECE_MM / radius).min((8.0 * SAGITTA_MM / radius).sqrt());
                pieces = (sweep.abs() / longest).ceil().max(1.0);
            }
        }
        // Counted before the loop, so that a file cannot ask for endless turns.
        let held = self.parts.lines.len() + self.brim.lines.len() + self.support.lines.len();
        if held as f64 + pieces > self.cap as f64 {
            self.over = true;
            return;
        }

        if matches!(kind, LineKind::Outer | LineKind::Inner) {
            let walls = &mut self.levels[level as usize].walls;
            let key = (height * 1e4).round() as i64;
            match walls.iter_mut().find(|w| w.0 == key) {
                Some(wall) => wall.1 += path,
                None => walls.push((key, path)),
            }
        }
        if !matches!(kind, LineKind::Brim | LineKind::Support) {
            // The layer height, not the line height, turns area into width.
            line.v = area as f32;
            let labelled = if self.width > 0.0 { self.width } else { width };
            let key = (labelled * 1e4).round() as u32;
            *self.part_widths.entry(key).or_default() += 1;
            if kind == LineKind::Outer {
                *self.outer_widths.entry(key).or_default() += 1;
            }
        }
        let bucket = match kind {
            LineKind::Brim => &mut self.brim,
            LineKind::Support => &mut self.support,
            _ => &mut self.parts,
        };
        let count = pieces as usize;
        let radius = (x0 - centre[0]).hypot(y0 - centre[1]);
        for k in 1..=count {
            let b = if k == count {
                [x1, y1]
            } else {
                let angle = start + sweep * k as f64 / pieces;
                [
                    centre[0] + radius * angle.cos(),
                    centre[1] + radius * angle.sin(),
                ]
            };
            line.b = b.map(|v| v as f32);
            bucket.push(level, line);
            line.a = line.b;
        }
    }

    /// The median labelled width of the outer walls. Never zero.
    fn line_width(&self) -> f64 {
        let widths = if self.outer_widths.is_empty() {
            &self.part_widths
        } else {
            &self.outer_widths
        };
        let mut left = widths.values().sum::<usize>() / 2;
        for (&width, &count) in widths {
            if count > left && width >= 500 {
                return f64::from(width) / 1e4;
            }
            left = left.saturating_sub(count);
        }
        let nozzle = self.settings.nozzle_mm.first().copied();
        nozzle.filter(|n| (0.05..=5.0).contains(n)).unwrap_or(0.4)
    }

    fn finish(mut self) -> Paths {
        let mut out = Paths {
            lw: self.line_width(),
            ..Paths::default()
        };
        if self.radius_arcs > 0 {
            let mut note = NotChecked::new(
                "Some curved moves",
                "they give a radius instead of a centre, so their shape is not read.",
            );
            note.count = self.radius_arcs;
            out.notes.push(note);
        }
        if self.no_start > 0 {
            let mut note = NotChecked::new(
                "Some lines of plastic",
                "the file does not say where they start.",
            );
            note.count = self.no_start;
            out.notes.push(note);
        }

        if self.absurd > 0 {
            let mut note = NotChecked::new(
                "Some lines of plastic",
                "their numbers are far outside what any printer can do.",
            );
            note.count = self.absurd;
            out.notes.push(note);
        }

        // Rising order of every height the file names.
        let order: Vec<u32> = self.by_top.values().copied().collect();
        let in_order = |bucket: &Bucket, levels: &[Level]| {
            bucket
                .runs
                .windows(2)
                .all(|r| levels[r[0].0 as usize].top < levels[r[1].0 as usize].top)
        };
        let part_heights: Vec<(u32, usize)> = {
            let by_layer = self.parts.by_layer();
            order
                .iter()
                .filter_map(|&n| {
                    let count = by_layer.get(&n)?.iter().map(|s| s.len()).sum();
                    Some((n, count))
                })
                .collect()
        };
        let lines = std::mem::take(&mut self.parts.lines);
        out.lines = if in_order(&self.parts, &self.levels) {
            lines
        } else {
            self.parts.lines = lines;
            let by_layer = self.parts.by_layer();
            order
                .iter()
                .filter_map(|n| by_layer.get(n))
                .flatten()
                .flat_map(|stretch| stretch.iter().copied())
                .collect()
        };

        let support = self.support.by_layer();
        let mut under = order.iter().copied();
        let (mut from, mut below) = (0, 0.0);
        for (number, count) in part_heights {
            let level = &self.levels[number as usize];
            let top = level.top;
            let h = level
                .walls
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(top - below, |w| w.0 as f64 / 1e4)
                .max(MIN_MM);
            for line in &mut out.lines[from..from + count] {
                line.v = (f64::from(line.v) / h) as f32;
            }
            // Support at every height above the layer below, up to this one.
            let held = out.support.len();
            for n in under.by_ref() {
                for stretch in support.get(&n).into_iter().flatten() {
                    out.support.extend_from_slice(stretch);
                }
                if n == number {
                    break;
                }
            }
            out.layers.push(Layer {
                top,
                h,
                lines: from..from + count,
                support: held..out.support.len(),
            });
            from += count;
            below = top;
        }

        // Brim is a first-layer thing.
        let first = out.layers.first().map_or(f64::MAX, |l| l.top);
        let brim = self.brim.by_layer();
        out.brim = order
            .iter()
            .filter(|&&n| self.levels[n as usize].top <= first + 1e-6)
            .filter_map(|n| brim.get(n))
            .flatten()
            .flat_map(|stretch| stretch.iter().copied())
            .collect();

        if !out.lines.is_empty() && !self.labelled {
            out.stop = Some(whole(
                "the file does not label its lines, so walls cannot be told from brim or support.",
            ));
        } else if out.lines.is_empty() {
            out.stop = Some(whole("no part lines were found in this file."));
        }
        out
    }
}
