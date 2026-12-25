#![forbid(unsafe_code)]

//! Surface Promise: what is actually under each roof in a sliced file.
//!
//! A file can pass every safety check and still print the wrong plastic under a bridge. This
//! module replays the deposits, keeps the highest plastic at every spot on the bed, and compares
//! each roof with what lies directly beneath it. The answer is `KEPT`, `BROKEN` or `UNKNOWN`.
//! Missing labels, materials or positions can never produce `KEPT`.
//!
//! It reads the file only. It says nothing about bond strength, peel force or surface finish.
//! Standard library only. [`SurfacePromiseReport::to_json`] needs no serializer, and every public
//! struct is plain owned data, so `serde::Serialize` can be derived later without other changes.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

pub const SURFACE_PROMISE_SCHEMA: &str = "drawplate.surface-promise/v1";

pub(crate) const MAX_HEADS: usize = 16;
const MAX_DEPOSITS: usize = 6_000_000;
const MAX_CELLS: usize = 8_000_000;
const MAX_REGIONS_LISTED: usize = 48;
/// Grid pitch. Fine enough to see a 0.5 mm gap between interface lines.
const CELL_UM: i32 = 150;
/// Two heights closer than this are the same height.
const Z_TOL_UM: i32 = 50;
/// A roof this close to a wall below is held by the wall.
const LEAN_CELLS: i32 = 2;
/// Gaps up to twice this many cells are spacing inside one support, not separate supports.
const CLOSE_CELLS: i32 = 5;
/// Half the widest spacing between support body lines that an upper layer may span.
const SPAN_CELLS: i32 = 10;
/// How far below a support foot the part may be and still count as what it stands on.
const FOOT_SEARCH_UM: i32 = 2_000;
/// Interface lines nearer than this belong to one island.
const ISLAND_LINK_MM: f64 = 0.6;
/// Rounding in the file leaves traces this small. They are not a reason to visit a head.
pub(crate) const DUST_MM3: f64 = 0.01;
/// Grid edges can touch a neighbouring line, so ignore a forbidden sliver below this share.
const EDGE_TOLERANCE: f64 = 0.02;

// ---------------------------------------------------------------------------------------------
// Replay, shared with `swap_bill`
// ---------------------------------------------------------------------------------------------

/// What one deposit is for, from the slicer's own label.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum DepositKind {
    OuterWall,
    InnerWall,
    OverhangWall,
    Bridge,
    BottomSurface,
    TopSurface,
    /// Printed over the part's own infill. Never a visible underside.
    InternalBridge,
    Infill,
    SupportBody,
    SupportInterface,
    PrimeTower,
    BrimOrSkirt,
    Waste,
    /// No label, an unknown label, or a new head that has not been given a label yet.
    #[default]
    Unlabelled,
}

impl DepositKind {
    fn from_label(label: &str) -> Self {
        let name = label.split(';').next().unwrap_or("").trim();
        let name = name.to_ascii_lowercase().replace(['-', '_'], " ");
        match name.as_str() {
            "outer wall" | "wall outer" | "external perimeter" => Self::OuterWall,
            "inner wall" | "wall inner" | "perimeter" => Self::InnerWall,
            "overhang wall" | "overhang perimeter" => Self::OverhangWall,
            "bridge" | "bridge infill" => Self::Bridge,
            "bottom surface" => Self::BottomSurface,
            "top surface" | "top solid infill" => Self::TopSurface,
            "internal bridge" | "internal bridge infill" => Self::InternalBridge,
            "sparse infill"
            | "internal infill"
            | "fill"
            | "internal solid infill"
            | "solid infill"
            | "gap infill"
            | "gap fill"
            | "skin"
            | "ironing"
            | "thin wall"
            | "floating vertical shell" => Self::Infill,
            "support" | "support body" | "support material" | "support transition" => {
                Self::SupportBody
            }
            "support interface" | "support material interface" => Self::SupportInterface,
            "prime tower" | "wipe tower" => Self::PrimeTower,
            "brim" | "skirt" | "skirt/brim" | "brim/skirt" => Self::BrimOrSkirt,
            "custom" | "purge" | "ooze shield" | "draft shield" => Self::Waste,
            _ => Self::Unlabelled,
        }
    }

    pub fn is_model(self) -> bool {
        self <= Self::Infill
    }

    pub fn is_support(self) -> bool {
        matches!(self, Self::SupportBody | Self::SupportInterface)
    }

    pub fn is_waste(self) -> bool {
        matches!(self, Self::PrimeTower | Self::BrimOrSkirt | Self::Waste)
    }

    /// Kinds that can be the underside of a part. Geometry still has to confirm it.
    fn may_be_roof(self) -> bool {
        matches!(
            self,
            Self::Bridge | Self::OverhangWall | Self::BottomSurface | Self::OuterWall
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Deposit {
    line: u32,
    layer: u32,
    visit: u32,
    head: u8,
    kind: DepositKind,
    moving: bool,
    from: [f32; 2],
    to: [f32; 2],
    top_um: i32,
    step_um: i32,
    width_mm: f32,
    volume_mm3: f32,
}

/// Plastic of one kind, for one part, laid during one visit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Work {
    pub(crate) object: u16,
    pub(crate) kind: DepositKind,
    pub(crate) volume_mm3: f64,
}

/// One stretch of the file with a single head active.
#[derive(Debug, Clone, Default)]
pub(crate) struct Visit {
    pub(crate) head: u8,
    pub(crate) line: u32,
    /// Layer the head was picked up on. Zero is the start-up block.
    pub(crate) layer: u32,
    pub(crate) first_layer: u32,
    pub(crate) last_layer: u32,
    pub(crate) work: Vec<Work>,
    /// Tower path length divided by commanded speed. The machine cannot do it faster.
    pub(crate) tower_path_s: f64,
}

impl Visit {
    pub(crate) fn printed(&self) -> bool {
        self.last_layer > 0
    }

    /// Work that is part of the print itself, not tower, brim or rounding dust.
    pub(crate) fn useful(&self) -> impl Iterator<Item = &Work> {
        self.work
            .iter()
            .filter(|w| !w.kind.is_waste() && w.volume_mm3 >= DUST_MM3)
    }

    pub(crate) fn volume(&self, keep: impl Fn(DepositKind) -> bool) -> f64 {
        self.work
            .iter()
            .filter(|w| keep(w.kind))
            .map(|w| w.volume_mm3)
            .sum()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Replay {
    deposits: Vec<Deposit>,
    /// Every head visit, including start-up picks.
    pub(crate) visits: Vec<Visit>,
    /// Index 0 is "no part named".
    pub(crate) objects: Vec<String>,
    settings: BTreeMap<String, String>,
    conflicts: BTreeSet<String>,
    /// Filament cross-section for each head, in mm².
    pub(crate) filament_mm2: [f64; MAX_HEADS],
    pub(crate) layers: u32,
    pub(crate) layer_z_mm: Vec<f64>,
    /// Plastic by layer, head, kind and part. Layer 0 is the start-up block.
    pub(crate) by_layer: BTreeMap<(u32, u8, DepositKind, u16), f64>,
    pub(crate) has_labels: bool,
    has_layer_markers: bool,
    vague_labels: bool,
    unlocated_mm3: f64,
    part_mm3: f64,
    /// Plain reasons the replay cannot be trusted completely.
    pub(crate) gaps: BTreeSet<&'static str>,
}

impl Replay {
    /// A slicer setting, unless the file states it twice with different values.
    pub(crate) fn setting(&self, key: &str) -> Option<&str> {
        self.settings
            .get(key)
            .filter(|_| !self.conflicts.contains(key))
            .map(String::as_str)
    }
}

struct Reader {
    out: Replay,
    pos: [f64; 3],
    base: [f64; 3],
    known: [bool; 3],
    absolute: bool,
    absolute_e: bool,
    e_pos: f64,
    e_base: f64,
    flow: f64,
    feed_mm_s: f64,
    head: u8,
    debt: [f64; MAX_HEADS],
    label: DepositKind,
    in_tower: bool,
    switched_in_tower: bool,
    object: u16,
    object_ids: BTreeMap<String, u16>,
    use_exclude: bool,
    layer: u32,
    nominal_z: Option<f64>,
    previous_z: f64,
    step: Option<f64>,
    height: Option<f64>,
    width: Option<f64>,
}

pub(crate) fn replay(gcode: &str) -> Replay {
    let gcode = gcode.trim_start_matches('\u{feff}');
    let mut has_layers = false;
    let mut use_exclude = false;
    let mut diameters = String::new();
    for line in gcode.lines() {
        let line = line.trim();
        if let Some(note) = line.strip_prefix(';') {
            let note = note.trim();
            has_layers |= is_layer_marker(note);
            if let Some(v) = note.strip_prefix("filament_diameter = ") {
                diameters = v.to_string();
            }
        } else {
            use_exclude |= line.starts_with("EXCLUDE_OBJECT_START");
        }
    }
    let mut area = [PI * 1.75 * 1.75 / 4.0; MAX_HEADS];
    for (slot, text) in area.iter_mut().zip(diameters.split([',', ';'])) {
        match text.trim().parse::<f64>() {
            Ok(d) if (0.5..=4.0).contains(&d) => *slot = PI * d * d / 4.0,
            _ => (),
        }
    }
    let mut r = Reader {
        out: Replay {
            has_layer_markers: has_layers,
            objects: vec![String::new()],
            layer_z_mm: vec![0.0],
            filament_mm2: area,
            ..Replay::default()
        },
        pos: [0.0; 3],
        base: [0.0; 3],
        known: [false; 3],
        absolute: true,
        absolute_e: true,
        e_pos: 0.0,
        e_base: 0.0,
        flow: 1.0,
        feed_mm_s: 0.0,
        head: 0,
        debt: [0.0; MAX_HEADS],
        label: DepositKind::Unlabelled,
        in_tower: false,
        switched_in_tower: false,
        object: 0,
        object_ids: BTreeMap::new(),
        use_exclude,
        layer: 0,
        nominal_z: None,
        previous_z: 0.0,
        step: None,
        height: None,
        width: None,
    };
    r.out.visits.push(Visit {
        line: 1,
        ..Visit::default()
    });
    for (i, line) in gcode.lines().enumerate() {
        let line = line.trim();
        if let Some(note) = line.strip_prefix(';') {
            r.comment(note.trim());
        } else if !line.is_empty() {
            r.command(i as u32 + 1, line.split(';').next().unwrap_or("").trim());
        }
    }
    r.out.layers = r.layer;
    r.out
}

fn is_layer_marker(note: &str) -> bool {
    note == "LAYER_CHANGE" || note == "CHANGE_LAYER" || note.starts_with("LAYER:")
}

fn after<'a>(note: &'a str, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|n| note.strip_prefix(n))
        .map(str::trim)
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn microns(mm: f64) -> i32 {
    (mm * 1000.0).round() as i32
}

impl Reader {
    fn comment(&mut self, note: &str) {
        if is_layer_marker(note) {
            self.next_layer();
        } else if let Some(v) = after(note, &["TYPE:", "FEATURE:"]) {
            self.label = DepositKind::from_label(v);
            self.out.has_labels |=
                self.label != DepositKind::Unlabelled && self.label != DepositKind::Waste;
            // These names mix hidden and visible faces, so a roof may go unnamed.
            let low = v.to_ascii_lowercase();
            self.out.vague_labels |= low == "skin" || low == "solid infill";
        } else if let Some(v) = after(note, &["Z:", "Z_HEIGHT:"]).and_then(number) {
            self.nominal_z = Some(v);
            if let Some(slot) = self.out.layer_z_mm.get_mut(self.layer as usize) {
                *slot = v;
            }
        } else if let Some(v) = after(note, &["HEIGHT:", "LAYER_HEIGHT:"]).and_then(number) {
            if v > 0.0 && v < 5.0 {
                self.step.get_or_insert(v);
                self.height = Some(v);
            }
        } else if let Some(v) = after(note, &["WIDTH:", "LINE_WIDTH:"]).and_then(number) {
            self.width = Some(v).filter(|v| (0.05..=5.0).contains(v));
        } else if note.starts_with("WIPE_TOWER_START") {
            self.in_tower = true;
            self.switched_in_tower = false;
        } else if note.starts_with("WIPE_TOWER_END") {
            self.in_tower = false;
            if self.switched_in_tower {
                self.label = DepositKind::Unlabelled;
            }
        } else if let Some(name) = after(note, &["printing object "]) {
            if !self.use_exclude {
                self.open_object(name);
            }
        } else if note.starts_with("stop printing object") {
            if !self.use_exclude {
                self.object = 0;
            }
        } else if let Some((key, value)) = note.split_once(" = ") {
            self.setting(key.trim(), value.trim());
        }
    }

    fn setting(&mut self, key: &str, value: &str) {
        const KEEP: [&str; 10] = [
            "filament_type",
            "filament_colour",
            "filament_density",
            "filament_diameter",
            "total filament change",
            "filament used [mm]",
            "enable_support",
            "enable_prime_tower",
            "layer_height",
            "estimated printing time (normal mode)",
        ];
        if !KEEP.contains(&key) && !key.starts_with("support_") {
            return;
        }
        let old = self
            .out
            .settings
            .entry(key.to_string())
            .or_insert_with(|| value.to_string());
        if old != value {
            self.out.conflicts.insert(key.to_string());
        }
    }

    fn next_layer(&mut self) {
        self.previous_z = self.nominal_z.unwrap_or(self.previous_z);
        self.layer += 1;
        self.nominal_z = None;
        self.step = None;
        self.height = None;
        self.out.layer_z_mm.push(self.pos[2]);
    }

    fn open_object(&mut self, name: &str) {
        let next = self.out.objects.len();
        self.object = match self.object_ids.get(name) {
            Some(&id) => id,
            None if next < usize::from(u16::MAX) => {
                self.out.objects.push(name.to_string());
                self.object_ids.insert(name.to_string(), next as u16);
                next as u16
            }
            None => 0,
        };
    }

    fn command(&mut self, line_no: u32, code: &str) {
        let code = code.split('*').next().unwrap_or("");
        let mut words = code.split_ascii_whitespace();
        let mut name = words.next().unwrap_or("");
        if name.len() > 1 && name.starts_with(['N', 'n']) && number(&name[1..]).is_some() {
            name = words.next().unwrap_or("");
        }
        let Some(first) = name.chars().next() else {
            return;
        };
        let digits = name[first.len_utf8()..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        // A plain G, M or T number. Anything else is a named macro.
        if digits > 0 && matches!(first.to_ascii_uppercase(), 'G' | 'M' | 'T') {
            let value: u32 = name[1..=digits].parse().unwrap_or(u32::MAX);
            let start = code.find(name).unwrap_or(0) + 1 + digits;
            let rest = &code[start..];
            match (first.to_ascii_uppercase(), value) {
                ('T', n) if (n as usize) < MAX_HEADS => self.switch(line_no, n as u8),
                ('G', 0..=3) if !rest.starts_with('.') => {
                    self.travel(line_no, value, &params(rest))
                }
                ('G', 18 | 19) => self.gap("The file draws arcs outside the flat XY plane."),
                ('G', 20) => self.gap("The file switches to inches."),
                ('G', 28) => self.home(rest),
                ('G', 90) => self.absolute = true,
                ('G', 91) => self.absolute = false,
                ('G', 92) if !rest.starts_with('.') => self.set_position(&params(rest)),
                ('M', 82) => self.absolute_e = true,
                ('M', 83) => self.absolute_e = false,
                ('M', 221) => self.set_flow(&params(rest)),
                _ => (),
            }
            return;
        }
        let rest = &code[(code.find(name).unwrap_or(0) + name.len())..];
        let arg = |key: &str| {
            rest.split_ascii_whitespace().find_map(|w| {
                let (k, v) = w.split_once('=')?;
                k.eq_ignore_ascii_case(key).then(|| v.to_string())
            })
        };
        match name.to_ascii_uppercase().as_str() {
            "EXCLUDE_OBJECT_START" => {
                if let Some((_, part)) = rest.split_once('=') {
                    self.open_object(part.trim());
                }
            }
            "EXCLUDE_OBJECT_END" => self.object = 0,
            "ACTIVATE_EXTRUDER" => {
                let id = arg("EXTRUDER").unwrap_or_default().to_ascii_lowercase();
                let id = id
                    .strip_prefix("extruder")
                    .map(|n| if n.is_empty() { "0" } else { n });
                match id.and_then(|n| n.parse::<u8>().ok()) {
                    Some(n) if usize::from(n) < MAX_HEADS => self.switch(line_no, n),
                    _ => self.gap("A head change names no known head."),
                }
            }
            "SET_GCODE_OFFSET" => {
                let moved = rest.split_ascii_whitespace().any(|w| {
                    w.split_once('=').is_some_and(|(k, v)| {
                        matches!(
                            k.to_ascii_uppercase().as_str(),
                            "X" | "Y" | "X_ADJUST" | "Y_ADJUST" | "Z" | "Z_ADJUST"
                        ) && number(v) != Some(0.0)
                    })
                });
                if moved {
                    self.gap("The file shifts its own coordinates with SET_GCODE_OFFSET.");
                }
            }
            "RESTORE_GCODE_STATE" => self.gap("The file restores a saved machine state."),
            _ => (),
        }
    }

    fn gap(&mut self, why: &'static str) {
        self.out.gaps.insert(why);
    }

    fn home(&mut self, rest: &str) {
        let axes = rest.to_ascii_uppercase();
        let named: Vec<bool> = "XYZ"
            .chars()
            .map(|a| axes.split_ascii_whitespace().any(|w| w.starts_with(a)))
            .collect();
        for (i, &hit) in named.iter().enumerate() {
            if hit || !named.contains(&true) {
                self.known[i] = false;
                self.base[i] = 0.0;
            }
        }
    }

    fn set_position(&mut self, p: &Params) {
        for (i, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            if let Some(v) = v {
                self.base[i] = self.pos[i] - v;
            }
        }
        if let Some(e) = p.e {
            self.e_base = self.e_pos - e * self.flow;
        }
    }

    fn set_flow(&mut self, p: &Params) {
        if let Some(s) = p.s.filter(|s| *s > 0.0) {
            let logical = (self.e_pos - self.e_base) / self.flow;
            self.flow = s / 100.0;
            self.e_base = self.e_pos - logical * self.flow;
        }
    }

    fn switch(&mut self, line: u32, head: u8) {
        if head == self.head {
            return;
        }
        self.head = head;
        // Klipper starts a newly active extruder at E0 with normal flow.
        self.e_base = self.e_pos;
        self.flow = 1.0;
        if self.in_tower {
            self.switched_in_tower = true;
        } else {
            // The label in force described the previous head.
            self.label = DepositKind::Unlabelled;
        }
        self.out.visits.push(Visit {
            head,
            line,
            layer: self.layer,
            ..Visit::default()
        });
    }

    fn travel(&mut self, line: u32, code: u32, p: &Params) {
        if let Some(f) = p.f.filter(|f| *f > 0.0) {
            self.feed_mm_s = f / 60.0;
        }
        let from = self.pos;
        let was_known = self.known;
        for (i, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            if let Some(v) = v {
                if self.absolute {
                    self.pos[i] = v + self.base[i];
                    self.known[i] = true;
                } else {
                    self.pos[i] += v;
                }
            }
        }
        let to = self.pos;
        let mut fed = 0.0;
        if let Some(e) = p.e {
            fed = if self.absolute && self.absolute_e {
                e * self.flow + self.e_base - self.e_pos
            } else {
                e * self.flow
            };
            self.e_pos += fed;
        }
        let points = if code >= 2 {
            arc(from, to, p, code == 2)
        } else {
            vec![[to[0], to[1]]]
        };
        let mut length = 0.0;
        let mut last = [from[0], from[1]];
        for q in &points {
            length += (q[0] - last[0]).hypot(q[1] - last[1]);
            last = *q;
        }
        let kind = self.kind();
        let on_tower = kind == DepositKind::PrimeTower && self.feed_mm_s > 0.0;
        if let Some(v) = self.out.visits.last_mut().filter(|_| on_tower) {
            v.tower_path_s += length.hypot(to[2] - from[2]) / self.feed_mm_s;
        }
        // Plastic pulled back earlier has to return before anything reaches the print.
        let debt = &mut self.debt[usize::from(self.head)];
        if fed <= 0.0 {
            *debt -= fed;
            return;
        }
        let repaid = debt.min(fed);
        *debt -= repaid;
        let net = fed - repaid;
        if net > 1e-7 {
            let located = was_known.iter().chain(&self.known).all(|k| *k);
            self.deposit(line, kind, [from, to], &points, length, net, located);
        }
    }

    fn kind(&self) -> DepositKind {
        if self.layer == 0 && self.out.has_layer_markers {
            DepositKind::Waste
        } else if self.in_tower {
            DepositKind::PrimeTower
        } else {
            self.label
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deposit(
        &mut self,
        line: u32,
        kind: DepositKind,
        ends: [[f64; 3]; 2],
        points: &[[f64; 2]],
        length: f64,
        net_mm: f64,
        located: bool,
    ) {
        let [from, to] = ends;
        if !self.out.has_layer_markers
            && (self.layer == 0 || (to[2] - self.nominal_z.unwrap_or(0.0)).abs() > 0.001)
        {
            // Without markers, a new print height is the only sign of a new layer.
            self.next_layer();
            self.nominal_z = Some(to[2]);
            if let Some(z) = self.out.layer_z_mm.last_mut() {
                *z = to[2];
            }
        }
        let volume = net_mm * self.out.filament_mm2[usize::from(self.head)];
        let layer = self.layer;
        let object = if kind.is_waste() { 0 } else { self.object };
        if let Some(v) = self.out.visits.last_mut() {
            if layer > 0 {
                if v.first_layer == 0 {
                    v.first_layer = layer;
                }
                v.last_layer = layer;
            }
            match v
                .work
                .iter_mut()
                .find(|w| w.object == object && w.kind == kind)
            {
                Some(w) => w.volume_mm3 += volume,
                None => v.work.push(Work {
                    object,
                    kind,
                    volume_mm3: volume,
                }),
            }
        }
        *self
            .out
            .by_layer
            .entry((layer, self.head, kind, object))
            .or_default() += volume;
        if layer == 0 || kind.is_waste() {
            return;
        }
        self.out.part_mm3 += volume;
        if !located {
            self.out.unlocated_mm3 += volume;
            return;
        }
        if self.out.deposits.len() + points.len() > MAX_DEPOSITS {
            self.gap("The file has more moves than this check can hold.");
            return;
        }
        let nominal = self.nominal_z.unwrap_or(to[2]);
        let rise = (nominal - self.previous_z).clamp(0.0, 5.0);
        let step = self.step.unwrap_or(if rise > 0.0 { rise } else { 0.2 });
        // A thick bridge sags below its layer line, but it still rests one layer step down.
        let height = if kind.is_support() {
            self.height.unwrap_or(step)
        } else {
            step
        };
        // Sloped seams climb inside one layer. Their top is the layer's own height.
        let inside = to[2] <= nominal + 0.001 && to[2] > nominal - step - 0.001;
        let top = if inside && from[2] != to[2] {
            nominal
        } else {
            to[2]
        };
        let width = self.width.unwrap_or_else(|| {
            let area = if length > 0.01 { volume / length } else { 0.0 };
            (area / height + height * (1.0 - PI / 4.0)).clamp(0.2, 1.5)
        });
        let mut last = [from[0], from[1]];
        for q in points {
            let part = (q[0] - last[0]).hypot(q[1] - last[1]);
            let share = if length > 0.0 {
                part / length
            } else {
                1.0 / points.len() as f64
            };
            self.out.deposits.push(Deposit {
                line,
                layer,
                visit: self.out.visits.len() as u32 - 1,
                head: self.head,
                kind,
                moving: length > 0.0,
                from: last.map(|v| v as f32),
                to: q.map(|v| v as f32),
                top_um: microns(top),
                step_um: microns(height),
                width_mm: width as f32,
                volume_mm3: (volume * share) as f32,
            });
            last = *q;
        }
    }
}

#[derive(Default)]
struct Params {
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    e: Option<f64>,
    f: Option<f64>,
    i: Option<f64>,
    j: Option<f64>,
    s: Option<f64>,
}

/// `X1.5 Y-2` and `X1.5Y-2` are the same command.
fn params(text: &str) -> Params {
    let mut out = Params::default();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let letter = bytes[i].to_ascii_uppercase();
        i += 1;
        if !letter.is_ascii_uppercase() {
            continue;
        }
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'.' | b'-' | b'+'))
        {
            i += 1;
        }
        let value = number(text.get(start..i).unwrap_or(""));
        match letter {
            b'X' => out.x = value,
            b'Y' => out.y = value,
            b'Z' => out.z = value,
            b'E' => out.e = value,
            b'F' => out.f = value,
            b'I' => out.i = value,
            b'J' => out.j = value,
            b'S' => out.s = value,
            _ => (),
        }
    }
    out
}

/// Points along a `G2`/`G3` arc, no more than about half a millimetre apart.
fn arc(from: [f64; 3], to: [f64; 3], p: &Params, clockwise: bool) -> Vec<[f64; 2]> {
    let end = [to[0], to[1]];
    let (i, j) = (p.i.unwrap_or(0.0), p.j.unwrap_or(0.0));
    let radius = i.hypot(j);
    if radius < 1e-6 {
        return vec![end];
    }
    let centre = [from[0] + i, from[1] + j];
    let a0 = (-j).atan2(-i);
    let a1 = (end[1] - centre[1]).atan2(end[0] - centre[0]);
    let mut sweep = if clockwise { a0 - a1 } else { a1 - a0 }.rem_euclid(2.0 * PI);
    if sweep < 1e-9 {
        sweep = 2.0 * PI;
    }
    let steps = ((radius * sweep / 0.5).ceil() as usize).clamp(1, 2000);
    let turn = if clockwise { -sweep } else { sweep };
    let mut points: Vec<[f64; 2]> = (1..steps)
        .map(|k| {
            let a = a0 + turn * k as f64 / steps as f64;
            [centre[0] + radius * a.cos(), centre[1] + radius * a.sin()]
        })
        .collect();
    points.push(end);
    points
}

/// The visits that belong to the print, without start-up picks or a parked head at the end.
pub(crate) fn printed_visits(visits: &[Visit]) -> &[Visit] {
    let first = visits.iter().position(Visit::printed);
    let last = visits.iter().rposition(Visit::printed);
    match (first, last) {
        (Some(a), Some(b)) => &visits[a..=b],
        _ => &[],
    }
}

/// Head changes left after moving or removing work, keeping the file's own order.
/// `place` returns the head that would do the work, or `None` when the work goes away.
/// Tower plastic goes with the work it was made for. A visit that prints only tower stays
/// while its head still has real work somewhere in the file.
pub(crate) fn swaps_after(visits: &[Visit], place: impl Fn(&Visit, &Work) -> Option<u8>) -> usize {
    let plan: Vec<BTreeSet<u8>> = visits
        .iter()
        .map(|v| v.useful().filter_map(|w| place(v, w)).collect())
        .collect();
    let busy: BTreeSet<u8> = plan.iter().flatten().copied().collect();
    let mut current: Option<u8> = None;
    let mut swaps = 0;
    for (v, mut heads) in visits.iter().zip(plan) {
        if v.useful().next().is_none() {
            heads.extend(
                v.work
                    .iter()
                    .filter_map(|w| place(v, w))
                    .filter(|h| busy.contains(h)),
            );
        }
        // Start with the head already in use, since it needs no change.
        if let Some(h) = current {
            heads.remove(&h);
        }
        for h in heads {
            swaps += usize::from(current.is_some());
            current = Some(h);
        }
    }
    swaps
}

// ---------------------------------------------------------------------------------------------
// Materials
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialSource {
    Caller,
    SlicerFooter,
    Missing,
}

impl MaterialSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::SlicerFooter => "slicer-footer",
            Self::Missing => "missing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadMaterial {
    /// Zero-based, so `T0` is 0. Text for people says "Head 1".
    pub head_index: u8,
    pub material: Option<String>,
    pub source: MaterialSource,
    /// What the file was sliced for. Differs from `material` when another spool is loaded.
    pub sliced_for: Option<String>,
}

pub(crate) fn head_materials(r: &Replay, caller: &[Option<String>]) -> Vec<HeadMaterial> {
    let clean = |s: &str| {
        let s = s.trim().trim_matches('"').trim();
        let blank =
            s.is_empty() || matches!(s.to_ascii_lowercase().as_str(), "?" | "unknown" | "none");
        (!blank).then(|| s.to_ascii_uppercase())
    };
    let footer: Vec<Option<String>> = r
        .setting("filament_type")
        .map(|v| v.split([';', ',']).map(clean).collect())
        .unwrap_or_default();
    let used = r
        .visits
        .iter()
        .map(|v| usize::from(v.head) + 1)
        .max()
        .unwrap_or(0);
    let count = used.max(footer.len()).max(caller.len()).min(MAX_HEADS);
    (0..count)
        .map(|i| {
            let told = caller.get(i).and_then(Option::as_deref).and_then(clean);
            let read = footer.get(i).cloned().flatten();
            let source = match (&told, &read) {
                (Some(_), _) => MaterialSource::Caller,
                (None, Some(_)) => MaterialSource::SlicerFooter,
                _ => MaterialSource::Missing,
            };
            HeadMaterial {
                head_index: i as u8,
                sliced_for: read.clone(),
                material: told.or(read),
                source,
            }
        })
        .collect()
}

/// `PETG-CF` and `PETG HF` are both PETG. `PLA-S` is a support plastic, not PLA.
fn family(material: &str) -> String {
    let m = material.trim().to_ascii_uppercase();
    if m.ends_with("-S") {
        return m;
    }
    m.chars().take_while(char::is_ascii_alphabetic).collect()
}

pub(crate) fn head_name(index: u8) -> String {
    format!("Head {}", u32::from(index) + 1)
}

fn heads_in(mask: u16) -> impl Iterator<Item = u8> {
    (0..MAX_HEADS as u8).filter(move |h| mask & (1 << h) != 0)
}

// ---------------------------------------------------------------------------------------------
// The column map: the highest plastic at each spot, compared with the next layer up
// ---------------------------------------------------------------------------------------------

const MODEL: u8 = 1;
const SUPPORT: u8 = 2;
const INTERFACE: u8 = 4;
const NO_LABEL: u8 = 8;

#[derive(Clone, Copy)]
struct Cell {
    top: i32,
    heads: u16,
    flags: u8,
}

const EMPTY: Cell = Cell {
    top: i32::MIN,
    heads: 0,
    flags: 0,
};

struct Grid {
    x0: f64,
    y0: f64,
    nx: i32,
    ny: i32,
}

impl Grid {
    fn around(deposits: &[Deposit]) -> Option<Self> {
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        for d in deposits.iter().filter(|d| d.moving) {
            let r = f64::from(d.width_mm) / 2.0;
            for p in [d.from, d.to] {
                for a in 0..2 {
                    lo[a] = lo[a].min(f64::from(p[a]) - r);
                    hi[a] = hi[a].max(f64::from(p[a]) + r);
                }
            }
        }
        let pitch = f64::from(CELL_UM) / 1000.0;
        let n = |a: usize| ((hi[a] - lo[a]) / pitch).ceil() + 2.0;
        if lo[0] > hi[0] || n(0) * n(1) > MAX_CELLS as f64 {
            return None;
        }
        Some(Self {
            x0: lo[0] - pitch,
            y0: lo[1] - pitch,
            nx: n(0) as i32 + 1,
            ny: n(1) as i32 + 1,
        })
    }

    fn len(&self) -> usize {
        self.nx as usize * self.ny as usize
    }

    fn at(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && y >= 0 && x < self.nx && y < self.ny)
            .then(|| y as usize * self.nx as usize + x as usize)
    }

    fn centre(&self, x: i32, y: i32) -> [f64; 2] {
        let pitch = f64::from(CELL_UM) / 1000.0;
        [
            self.x0 + (f64::from(x) + 0.5) * pitch,
            self.y0 + (f64::from(y) + 0.5) * pitch,
        ]
    }

    /// Visit each cell whose centre lies under a line of the given half width.
    fn paint(&self, d: &Deposit, half: f64, mut visit: impl FnMut(i32, i32, usize)) {
        let pitch = f64::from(CELL_UM) / 1000.0;
        let a = [
            f64::from(d.from[0]) - self.x0,
            f64::from(d.from[1]) - self.y0,
        ];
        let v = [
            f64::from(d.to[0]) - f64::from(d.from[0]),
            f64::from(d.to[1]) - f64::from(d.from[1]),
        ];
        let len2 = v[0] * v[0] + v[1] * v[1];
        let low = (a[1].min(a[1] + v[1]) - half) / pitch - 0.5;
        let high = (a[1].max(a[1] + v[1]) + half) / pitch - 0.5;
        for y in (low.ceil() as i32).max(0)..=(high.floor() as i32).min(self.ny - 1) {
            let cy = (f64::from(y) + 0.5) * pitch;
            // Only the stretch of the line that comes near this row.
            let (mut t0, mut t1) = (0.0, 1.0);
            if v[1].abs() > 1e-9 {
                let p = (cy - half - a[1]) / v[1];
                let q = (cy + half - a[1]) / v[1];
                t0 = p.min(q).clamp(0.0, 1.0);
                t1 = p.max(q).clamp(0.0, 1.0);
            }
            let (xa, xb) = (a[0] + t0 * v[0], a[0] + t1 * v[0]);
            let left = ((xa.min(xb) - half) / pitch - 0.5).ceil() as i32;
            let right = ((xa.max(xb) + half) / pitch - 0.5).floor() as i32;
            for x in left.max(0)..=right.min(self.nx - 1) {
                let c = [(f64::from(x) + 0.5) * pitch - a[0], cy - a[1]];
                let t = if len2 > 0.0 {
                    ((c[0] * v[0] + c[1] * v[1]) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if (c[0] - t * v[0]).powi(2) + (c[1] - t * v[1]).powi(2) <= half * half {
                    visit(x, y, y as usize * self.nx as usize + x as usize);
                }
            }
        }
    }
}

/// One grid cell of a joint between a part and what touches it.
#[derive(Debug, Clone, Copy)]
struct Spot {
    x: i32,
    y: i32,
    /// Heads whose plastic is on the support side. Zero means open air.
    heads: u16,
    flags: u8,
    /// Height between the two faces.
    gap_um: i32,
}

/// The underside of the part, in one layer, that no other part of the model holds up.
struct Roof {
    layer: u32,
    line: u32,
    top_um: i32,
    step_um: i32,
    model_heads: u16,
    labels: BTreeSet<DepositKind>,
    spots: Vec<Spot>,
}

/// A support standing on the part.
struct Foot {
    layer: u32,
    line: u32,
    top_um: i32,
    /// Area the support covers, including the gaps between its lines.
    footprint: usize,
    spots: Vec<Spot>,
}

struct Island {
    visit: u32,
    layer: u32,
    line: u32,
    top_um: i32,
    head: u8,
    bbox: [f64; 4],
    path_mm: f64,
    volume_mm3: f64,
}

struct Survey {
    grid: Grid,
    roofs: Vec<Roof>,
    feet: Vec<Foot>,
    islands: Vec<Island>,
    small_roofs: usize,
}

const CELL_MM2: f64 = (CELL_UM as f64 / 1000.0) * (CELL_UM as f64 / 1000.0);

fn survey(r: &Replay, min_roof_mm2: f64) -> Option<Survey> {
    let grid = Grid::around(&r.deposits)?;
    let mut cells = vec![EMPTY; grid.len()];
    let mut mark = vec![0u32; grid.len()];
    let mut base = 0u32;
    let mut out = Survey {
        grid,
        roofs: Vec::new(),
        feet: Vec::new(),
        islands: Vec::new(),
        small_roofs: 0,
    };
    let mut start = 0;
    while start < r.deposits.len() {
        let layer = r.deposits[start].layer;
        let len = r.deposits[start..]
            .iter()
            .take_while(|d| d.layer == layer)
            .count();
        let run = &r.deposits[start..start + len];
        start += len;
        if base > u32::MAX - 100_000_000 {
            mark.fill(0);
            base = 0;
        }
        find_roofs(&mut out, run, &cells, &mut mark, &mut base, min_roof_mm2);
        find_feet(&mut out, run, &cells, &mut mark, &mut base);
        find_islands(&mut out, run, &mut mark, &mut base);
        for d in run.iter().filter(|d| d.moving) {
            let flags = match d.kind {
                DepositKind::SupportInterface => SUPPORT | INTERFACE,
                DepositKind::SupportBody => SUPPORT,
                DepositKind::Unlabelled => NO_LABEL,
                _ => MODEL,
            };
            out.grid.paint(d, f64::from(d.width_mm) / 2.0, |_, _, i| {
                let c = &mut cells[i];
                if d.top_um > c.top {
                    *c = Cell {
                        top: d.top_um,
                        heads: 1 << d.head,
                        flags,
                    };
                } else if d.top_um == c.top {
                    c.heads |= 1 << d.head;
                    c.flags |= flags;
                }
            });
        }
    }
    Some(out)
}

fn find_roofs(
    out: &mut Survey,
    run: &[Deposit],
    cells: &[Cell],
    mark: &mut [u32],
    base: &mut u32,
    min_mm2: f64,
) {
    let grid = &out.grid;
    let mut spots: Vec<Spot> = Vec::new();
    let mut owner: Vec<u32> = Vec::new();
    for (n, d) in run
        .iter()
        .enumerate()
        .filter(|(_, d)| d.moving && d.kind.may_be_roof())
    {
        let bottom = d.top_um - d.step_um;
        if bottom <= Z_TOL_UM {
            continue; // on the bed
        }
        grid.paint(d, f64::from(d.width_mm) / 2.0, |x, y, i| {
            if mark[i] > *base {
                return;
            }
            let held = (-LEAN_CELLS..=LEAN_CELLS).any(|dy| {
                (-LEAN_CELLS..=LEAN_CELLS).any(|dx| {
                    grid.at(x + dx, y + dy).is_some_and(|k| {
                        cells[k].flags & MODEL != 0 && cells[k].top >= bottom - Z_TOL_UM
                    })
                })
            });
            if held {
                return;
            }
            let c = cells[i];
            let solid = c.flags & (SUPPORT | NO_LABEL) != 0;
            spots.push(Spot {
                x,
                y,
                heads: if solid { c.heads } else { 0 },
                flags: if solid { c.flags } else { 0 },
                gap_um: if solid {
                    (bottom - c.top).max(0)
                } else {
                    i32::MAX
                },
            });
            owner.push(n as u32);
            mark[i] = *base + spots.len() as u32;
        });
    }
    for group in connected(grid, &spots, mark, *base) {
        if (group.len() as f64) * CELL_MM2 < min_mm2 {
            out.small_roofs += 1;
            continue;
        }
        let first = &run[group.iter().map(|&k| owner[k]).min().unwrap_or(0) as usize];
        let mut roof = Roof {
            layer: first.layer,
            line: first.line,
            top_um: first.top_um,
            step_um: first.step_um,
            model_heads: 0,
            labels: BTreeSet::new(),
            spots: Vec::with_capacity(group.len()),
        };
        for k in group {
            let d = &run[owner[k] as usize];
            roof.model_heads |= 1 << d.head;
            roof.labels.insert(d.kind);
            roof.spots.push(spots[k]);
        }
        out.roofs.push(roof);
    }
    *base += spots.len() as u32;
}

/// Groups of touching spots. `mark` must hold `base + index + 1` for each spot.
fn connected(grid: &Grid, spots: &[Spot], mark: &[u32], base: u32) -> Vec<Vec<usize>> {
    let mut seen = vec![false; spots.len()];
    let mut groups = Vec::new();
    for s in 0..spots.len() {
        if seen[s] {
            continue;
        }
        seen[s] = true;
        let mut group = vec![s];
        let mut next = 0;
        while next < group.len() {
            let at = spots[group[next]];
            next += 1;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let Some(i) = grid.at(at.x + dx, at.y + dy) else {
                        continue;
                    };
                    if mark[i] > base {
                        let k = (mark[i] - base - 1) as usize;
                        if k < seen.len() && !seen[k] {
                            seen[k] = true;
                            group.push(k);
                        }
                    }
                }
            }
        }
        groups.push(group);
    }
    groups
}

fn find_feet(out: &mut Survey, run: &[Deposit], cells: &[Cell], mark: &mut [u32], base: &mut u32) {
    let grid = &out.grid;
    let mut spots: Vec<Spot> = Vec::new();
    let mut lines: Vec<(u32, i32, i32)> = Vec::new();
    for d in run.iter().filter(|d| d.moving && d.kind.is_support()) {
        let bottom = d.top_um - d.step_um;
        if bottom <= Z_TOL_UM {
            continue;
        }
        let own = if d.kind == DepositKind::SupportInterface {
            SUPPORT | INTERFACE
        } else {
            SUPPORT
        };
        grid.paint(d, f64::from(d.width_mm) / 2.0, |x, y, i| {
            if mark[i] > *base {
                let k = (mark[i] - *base - 1) as usize;
                spots[k].heads |= 1 << d.head;
                spots[k].flags |= own;
                return;
            }
            let c = cells[i];
            if c.flags & MODEL == 0 || c.top < bottom - FOOT_SEARCH_UM || c.top > bottom + Z_TOL_UM
            {
                return;
            }
            // A support that carries on from the layer below is not a new foot. Body lines sit
            // up to 3 mm apart, so a layer that spans them is not a floating foot either.
            let reach = if bottom - c.top > Z_TOL_UM {
                SPAN_CELLS
            } else {
                CLOSE_CELLS
            };
            let continues = (-reach..=reach).any(|dy| {
                (-reach..=reach).any(|dx| {
                    grid.at(x + dx, y + dy).is_some_and(|k| {
                        cells[k].flags & SUPPORT != 0
                            && cells[k].top >= bottom - d.step_um - Z_TOL_UM
                    })
                })
            });
            if continues {
                return;
            }
            spots.push(Spot {
                x,
                y,
                heads: 1 << d.head,
                flags: own,
                gap_um: (bottom - c.top).max(0),
            });
            lines.push((d.line, d.top_um, bottom));
            mark[i] = *base + spots.len() as u32;
        });
    }
    *base += spots.len() as u32;
    for (footprint, group) in closed_groups(&spots, |x, y| {
        // Gaps between lines count only where the part is there to stand on.
        grid.at(x, y).is_some_and(|i| cells[i].flags & MODEL != 0)
    }) {
        if (footprint as f64) * CELL_MM2 < 1.0 {
            continue;
        }
        let first = group.iter().map(|&k| lines[k]).min().unwrap_or((0, 0, 0));
        out.feet.push(Foot {
            layer: run[0].layer,
            line: first.0,
            top_um: first.1,
            footprint,
            spots: group.into_iter().map(|k| spots[k]).collect(),
        });
    }
}

/// Close gaps narrower than two reaches, then split into separate patches.
/// Returns each patch's closed size and the spots inside it.
fn closed_groups(spots: &[Spot], allowed: impl Fn(i32, i32) -> bool) -> Vec<(usize, Vec<usize>)> {
    let Some(first) = spots.first() else {
        return Vec::new();
    };
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
    for s in spots {
        x0 = x0.min(s.x);
        y0 = y0.min(s.y);
        x1 = x1.max(s.x);
        y1 = y1.max(s.y);
    }
    let pad = CLOSE_CELLS + 1;
    let (w, h) = (
        (x1 - x0 + 1 + 2 * pad) as usize,
        (y1 - y0 + 1 + 2 * pad) as usize,
    );
    let index = |s: &Spot| (s.y - y0 + pad) as usize * w + (s.x - x0 + pad) as usize;
    let mut map = vec![false; w * h];
    for s in spots {
        map[index(s)] = true;
    }
    let real = map.clone();
    spread(&mut map, w, h, true);
    spread(&mut map, w, h, false);
    for (i, on) in map.iter_mut().enumerate() {
        let (x, y) = ((i % w) as i32 + x0 - pad, (i / w) as i32 + y0 - pad);
        *on = real[i] || (*on && allowed(x, y));
    }
    let mut patch = vec![0u32; w * h];
    let mut sizes = vec![0usize];
    let mut stack = Vec::new();
    for s in 0..map.len() {
        if !map[s] || patch[s] != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        sizes.push(0);
        patch[s] = id;
        stack.push(s);
        while let Some(i) = stack.pop() {
            sizes[id as usize] += 1;
            // The padding keeps every neighbour inside the map.
            for k in [
                i - w - 1,
                i - w,
                i - w + 1,
                i - 1,
                i + 1,
                i + w - 1,
                i + w,
                i + w + 1,
            ] {
                if map[k] && patch[k] == 0 {
                    patch[k] = id;
                    stack.push(k);
                }
            }
        }
    }
    let mut groups: Vec<(usize, Vec<usize>)> = sizes.into_iter().map(|n| (n, Vec::new())).collect();
    for (k, s) in spots.iter().enumerate() {
        groups[patch[index(s)] as usize].1.push(k);
    }
    groups.retain(|g| !g.1.is_empty());
    groups
}

/// Grow (`value` true) or shrink (`value` false) a bitmap by `CLOSE_CELLS` in each direction.
fn spread(map: &mut [bool], w: usize, h: usize, value: bool) {
    let mut pass = |count: usize, len: usize, at: &dyn Fn(usize, usize) -> usize| {
        let mut line = vec![false; len];
        for c in 0..count {
            for (k, slot) in line.iter_mut().enumerate() {
                *slot = map[at(c, k)];
            }
            let mut until = -1i64;
            let reach = CLOSE_CELLS as usize;
            for k in 0..len + reach {
                if k < len && line[k] == value {
                    until = (k + 2 * reach) as i64;
                }
                if k >= reach && (k as i64) <= until {
                    map[at(c, k - reach)] = value;
                }
            }
        }
    };
    pass(h, w, &|c, k| c * w + k);
    pass(w, h, &|c, k| k * w + c);
}

fn find_islands(out: &mut Survey, run: &[Deposit], mark: &mut [u32], base: &mut u32) {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let lines: Vec<&Deposit> = run
        .iter()
        .filter(|d| d.moving && d.kind == DepositKind::SupportInterface)
        .collect();
    let mut from = 0;
    while from < lines.len() {
        let visit = lines[from].visit;
        let len = lines[from..]
            .iter()
            .take_while(|d| d.visit == visit)
            .count();
        let set = &lines[from..from + len];
        from += len;
        let mut parent: Vec<usize> = (0..set.len()).collect();
        for (k, d) in set.iter().enumerate() {
            let half = (f64::from(d.width_mm) + ISLAND_LINK_MM) / 2.0;
            out.grid.paint(d, half, |_, _, i| {
                if mark[i] > *base {
                    let a = root(&mut parent, (mark[i] - *base - 1) as usize);
                    let b = root(&mut parent, k);
                    parent[a.max(b)] = a.min(b);
                } else {
                    mark[i] = *base + k as u32 + 1;
                }
            });
        }
        *base += set.len() as u32;
        let mut islands: BTreeMap<usize, Island> = BTreeMap::new();
        for (k, d) in set.iter().enumerate() {
            let id = root(&mut parent, k);
            let half = f64::from(d.width_mm) / 2.0;
            let is = islands.entry(id).or_insert(Island {
                visit,
                layer: d.layer,
                line: d.line,
                top_um: d.top_um,
                head: d.head,
                bbox: [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
                path_mm: 0.0,
                volume_mm3: 0.0,
            });
            for p in [d.from, d.to].map(|p| p.map(f64::from)) {
                is.bbox[0] = is.bbox[0].min(p[0] - half);
                is.bbox[1] = is.bbox[1].min(p[1] - half);
                is.bbox[2] = is.bbox[2].max(p[0] + half);
                is.bbox[3] = is.bbox[3].max(p[1] + half);
            }
            is.path_mm += f64::from(d.to[0] - d.from[0]).hypot(f64::from(d.to[1] - d.from[1]));
            is.volume_mm3 += f64::from(d.volume_mm3);
        }
        out.islands.extend(islands.into_values());
    }
}

// ---------------------------------------------------------------------------------------------
// Promises
// ---------------------------------------------------------------------------------------------

/// Which roofs a promise covers.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum PromiseTarget {
    #[default]
    Everywhere,
    /// The layer the roof itself is printed on, counted from 1.
    Layer(u32),
    ZBand {
        min_mm: f64,
        max_mm: f64,
    },
    /// A box on the plate, such as one bridge, with an optional height range.
    Region {
        min_xy: [f64; 2],
        max_xy: [f64; 2],
        z_mm: Option<[f64; 2]>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SurfacePromise {
    /// This material, and a different kind from the part, lies directly under each roof.
    DissimilarInterfaceBeneath {
        target: PromiseTarget,
        expected_material: String,
        forbidden_material: Option<String>,
        min_coverage_fraction: f64,
    },
    /// The part itself is one material. The listed heads must not print any of the part.
    SingleMaterialCleanBody { exclude_support_heads: Vec<u8> },
    /// No head change happens only to print specks of interface shorter than this.
    NoUselessInterfaceDot { min_contiguous_mm: f64 },
    /// Supports meet the part through interface at both ends, close enough and dense enough.
    /// Bottom *line* spacing left open is a real failure that a height gap alone cannot show.
    BottomAndTopInterfaceSpacing {
        max_z_gap_mm: f64,
        min_fill_fraction: f64,
    },
}

impl SurfacePromise {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::DissimilarInterfaceBeneath { .. } => "dissimilar-interface-beneath",
            Self::SingleMaterialCleanBody { .. } => "single-material-clean-body",
            Self::NoUselessInterfaceDot { .. } => "no-useless-interface-dot",
            Self::BottomAndTopInterfaceSpacing { .. } => "bottom-and-top-interface-spacing",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SurfaceOptions {
    /// Material loaded in each head, `T0` first. `None` falls back to the slicer's own list.
    pub materials: Vec<Option<String>>,
    /// Largest height gap at which support still counts as being under a roof.
    pub max_contact_gap_mm: f64,
    /// Smaller unsupported patches are counted but not judged.
    pub min_roof_mm2: f64,
}

impl Default for SurfaceOptions {
    fn default() -> Self {
        Self {
            materials: Vec::new(),
            max_contact_gap_mm: 0.3,
            min_roof_mm2: 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PromiseStatus {
    Kept,
    Unknown,
    Broken,
}

impl PromiseStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kept => "KEPT",
            Self::Unknown => "UNKNOWN",
            Self::Broken => "BROKEN",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBasis {
    /// Counted in this file.
    Measured,
    /// Worked out from this file. Slice again to get the real number.
    Estimate,
    NotAvailable,
}

impl CostBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Measured => "measured-in-file",
            Self::Estimate => "estimate",
            Self::NotAvailable => "not-available",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CostDelta {
    /// Positive costs more, negative saves.
    pub swaps: i64,
    pub filament_mm3: f64,
    pub grams: Option<f64>,
    pub basis: CostBasis,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingFix {
    /// The setting's key in an Orca project or G-code footer. `support_enforcer`
    /// and `support_blocker` mean Orca's painting tools, and `loaded_material` means the spool.
    pub setting: String,
    pub current: Option<String>,
    pub suggested: String,
    pub instruction: String,
}

/// One roof, one support foot or one speck, with what was found there.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionFinding {
    pub status: PromiseStatus,
    /// "roof", "support foot", "support top", "interface speck" or "part".
    pub place: String,
    pub layer: u32,
    pub z_mm: f64,
    pub gcode_line: u32,
    /// Zero-based head that printed what was found, when one head did most of it.
    pub head_index: Option<u8>,
    pub material_found: Option<String>,
    pub coverage_pct: Option<f64>,
    pub forbidden_pct: Option<f64>,
    pub air_pct: Option<f64>,
    pub z_gap_mm: Option<f64>,
    pub area_mm2: f64,
    /// `[min x, min y, max x, max y]` on the plate.
    pub bbox_mm: [f64; 4],
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PromiseVerdict {
    pub promise: String,
    pub status: PromiseStatus,
    pub material_promised: Option<String>,
    /// The place that decided the verdict. The worst one when several fail.
    pub decided_by: Option<RegionFinding>,
    pub places_checked: usize,
    pub places_broken: usize,
    pub diagnosis: String,
    pub fix: Option<SettingFix>,
    pub cost: CostDelta,
    /// Worst first, at most 48.
    pub places: Vec<RegionFinding>,
    /// Why the answer is not certain. Any entry here rules out `KEPT`.
    pub evidence_gaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SurfacePromiseReport {
    pub schema: &'static str,
    pub overall: PromiseStatus,
    pub heads: Vec<HeadMaterial>,
    pub layers: u32,
    pub roofs_found: usize,
    pub small_roofs_not_judged: usize,
    pub verdicts: Vec<PromiseVerdict>,
}

/// Check promises against the final G-code text.
pub fn evaluate_surface_promises(
    gcode: &str,
    promises: &[SurfacePromise],
    options: &SurfaceOptions,
) -> SurfacePromiseReport {
    let r = replay(gcode);
    let heads = head_materials(&r, &options.materials);
    let map = survey(&r, options.min_roof_mm2.max(0.0));
    let mut gaps: Vec<String> = r.gaps.iter().map(|g| (*g).to_string()).collect();
    let mut gap = |bad: bool, why: &str| {
        if bad {
            gaps.push(why.to_string());
        }
    };
    let some = r.part_mm3 > 0.0;
    // Never a share of the print. A whole interface can be a tiny part of a big plate.
    let unnamed = r
        .visits
        .iter()
        .flat_map(Visit::useful)
        .any(|w| w.kind == DepositKind::Unlabelled);
    gap(!some, "The file prints no part.");
    gap(
        !r.has_labels,
        "The slicer's feature labels are missing, so walls, roofs and supports look the same.",
    );
    gap(
        r.has_labels && unnamed,
        "Some plastic has no label, often right after a head change.",
    );
    gap(
        r.unlocated_mm3 > DUST_MM3,
        "Some plastic is laid before the head's position is known.",
    );
    gap(
        some && map.is_none(),
        "The print is too large for this check's map.",
    );
    gap(
        r.vague_labels,
        "This slicer does not name every underside, so a roof may be missed.",
    );
    let ctx = Context {
        r: &r,
        heads: &heads,
        options,
        gaps,
    };
    let verdicts: Vec<PromiseVerdict> = promises
        .iter()
        .map(|p| ctx.judge(p, map.as_ref()))
        .collect();
    SurfacePromiseReport {
        schema: SURFACE_PROMISE_SCHEMA,
        overall: verdicts
            .iter()
            .map(|v| v.status)
            .max()
            .unwrap_or(PromiseStatus::Unknown),
        layers: r.layers,
        roofs_found: map.as_ref().map_or(0, |m| m.roofs.len()),
        small_roofs_not_judged: map.as_ref().map_or(0, |m| m.small_roofs),
        verdicts,
        heads,
    }
}

struct Context<'a> {
    r: &'a Replay,
    heads: &'a [HeadMaterial],
    options: &'a SurfaceOptions,
    gaps: Vec<String>,
}

/// Support spots that share the top contact height under a roof.
fn contact(spots: &[Spot], max_gap_um: i32) -> (Option<i32>, Vec<Spot>) {
    let mut gaps: Vec<i32> = spots
        .iter()
        .filter(|s| s.gap_um <= max_gap_um)
        .map(|s| s.gap_um)
        .collect();
    gaps.sort_unstable();
    // Ignore a stray high edge, then keep only what reaches that height. Plastic seen a layer
    // lower through the gaps of a sparse interface does not touch the roof.
    let Some(&level) = gaps.get(gaps.len() / 20) else {
        return (None, Vec::new());
    };
    (
        Some(level),
        spots
            .iter()
            .copied()
            .filter(|s| s.gap_um <= level + Z_TOL_UM)
            .collect(),
    )
}

/// Rounded down, so a value just under a limit never reads as if it met the limit.
fn pct(n: usize, of: usize) -> f64 {
    (n as u64 * 1000).checked_div(of as u64).unwrap_or(0) as f64 / 10.0
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn mm(um: i32) -> f64 {
    f64::from(um) / 1000.0
}

fn no_cost() -> CostDelta {
    CostDelta {
        swaps: 0,
        filament_mm3: 0.0,
        grams: None,
        basis: CostBasis::NotAvailable,
        meaning: "No cost can be worked out from this file.".into(),
    }
}

impl Context<'_> {
    fn material(&self, head: u8) -> Option<&str> {
        self.heads
            .get(usize::from(head))
            .and_then(|h| h.material.as_deref())
    }

    fn loaded(&self, head: u8) -> String {
        match self.material(head) {
            Some(m) => format!("{m} from {}", head_name(head)),
            None => format!("an unnamed material from {}", head_name(head)),
        }
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.r.setting(key).map(str::to_string)
    }

    fn setting_number(&self, key: &str) -> Option<f64> {
        self.setting(key).as_deref().and_then(number)
    }

    fn grams(&self, by_head: &[(u8, f64)]) -> Option<f64> {
        let list = self.setting("filament_density")?;
        let density: Vec<Option<f64>> = list.split(',').map(number).collect();
        by_head
            .iter()
            .map(|(h, mm3)| Some(mm3 * density.get(usize::from(*h)).copied()??.max(0.0) / 1000.0))
            .sum()
    }

    fn fix(&self, setting: &str, suggested: &str, instruction: String) -> Option<SettingFix> {
        Some(SettingFix {
            setting: setting.into(),
            current: self.setting(setting),
            suggested: suggested.into(),
            instruction,
        })
    }

    fn judge(&self, promise: &SurfacePromise, map: Option<&Survey>) -> PromiseVerdict {
        let invalid = |v: f64, lo: f64, hi: f64| !(v.is_finite() && v >= lo && v <= hi);
        let bad_input = match promise {
            SurfacePromise::DissimilarInterfaceBeneath {
                min_coverage_fraction: c,
                expected_material,
                ..
            } => invalid(*c, 0.001, 1.0) || expected_material.trim().is_empty(),
            SurfacePromise::NoUselessInterfaceDot {
                min_contiguous_mm: m,
            } => invalid(*m, 0.001, 1000.0),
            SurfacePromise::BottomAndTopInterfaceSpacing {
                max_z_gap_mm: g,
                min_fill_fraction: f,
            } => invalid(*g, 0.0, 2.0) || invalid(*f, 0.001, 1.0),
            SurfacePromise::SingleMaterialCleanBody { .. } => false,
        };
        if bad_input {
            return self.verdict(
                promise,
                Vec::new(),
                "The promise itself has a value that cannot be checked.".into(),
            );
        }
        if !self.r.has_labels {
            return self.verdict(
                promise,
                Vec::new(),
                "This file has no feature labels, so nobody can tell a roof from a support. Export it again with labels on.".into(),
            );
        }
        match (promise, map) {
            (
                SurfacePromise::SingleMaterialCleanBody {
                    exclude_support_heads,
                },
                _,
            ) => self.clean_body(promise, exclude_support_heads),
            (_, None) => self.verdict(
                promise,
                Vec::new(),
                "The deposits could not be mapped, so there is nothing to compare.".into(),
            ),
            (
                SurfacePromise::DissimilarInterfaceBeneath {
                    target,
                    expected_material,
                    forbidden_material,
                    min_coverage_fraction,
                },
                Some(m),
            ) => {
                let want = Beneath {
                    target,
                    expected: expected_material.trim().to_ascii_uppercase(),
                    forbidden: forbidden_material
                        .as_deref()
                        .map(|f| f.trim().to_ascii_uppercase()),
                    min: *min_coverage_fraction,
                };
                self.beneath(promise, &want, m)
            }
            (SurfacePromise::NoUselessInterfaceDot { min_contiguous_mm }, Some(m)) => {
                self.dots(promise, *min_contiguous_mm, m)
            }
            (
                SurfacePromise::BottomAndTopInterfaceSpacing {
                    max_z_gap_mm,
                    min_fill_fraction,
                },
                Some(m),
            ) => self.joints(promise, *max_z_gap_mm, *min_fill_fraction, m),
        }
    }

    /// Rank the places and settle the status. Evidence gaps turn `KEPT` into `UNKNOWN`.
    fn verdict(
        &self,
        promise: &SurfacePromise,
        mut places: Vec<RegionFinding>,
        nothing: String,
    ) -> PromiseVerdict {
        places.sort_by(|a, b| {
            b.status
                .cmp(&a.status)
                .then(b.area_mm2.total_cmp(&a.area_mm2))
                .then(a.gcode_line.cmp(&b.gcode_line))
        });
        let mut status = places.first().map_or(PromiseStatus::Unknown, |p| p.status);
        if status == PromiseStatus::Kept && !self.gaps.is_empty() {
            status = PromiseStatus::Unknown;
        }
        let decided_by = places.first().cloned();
        let mut diagnosis = decided_by.as_ref().map_or(nothing, |d| d.note.clone());
        if status == PromiseStatus::Unknown && !places.is_empty() && !self.gaps.is_empty() {
            diagnosis = format!(
                "This cannot be confirmed. {} {diagnosis}",
                self.gaps.join(" ")
            );
        }
        let places_checked = places.len();
        let places_broken = places
            .iter()
            .filter(|p| p.status == PromiseStatus::Broken)
            .count();
        places.truncate(MAX_REGIONS_LISTED);
        PromiseVerdict {
            promise: promise.kind().into(),
            status,
            material_promised: match promise {
                SurfacePromise::DissimilarInterfaceBeneath {
                    expected_material, ..
                } => Some(expected_material.trim().to_ascii_uppercase()),
                _ => None,
            },
            decided_by,
            places_checked,
            places_broken,
            diagnosis,
            fix: None,
            cost: no_cost(),
            places,
            evidence_gaps: self.gaps.clone(),
        }
    }

    fn beneath(&self, promise: &SurfacePromise, want: &Beneath, map: &Survey) -> PromiseVerdict {
        let mut places = Vec::new();
        let mut why: Vec<(u32, Cause)> = Vec::new();
        for roof in &map.roofs {
            let spots: Vec<Spot> = roof
                .spots
                .iter()
                .copied()
                .filter(|s| want.covers(roof, map.grid.centre(s.x, s.y)))
                .collect();
            if spots.is_empty() {
                continue;
            }
            let (finding, cause) = self.one_roof(want, roof, &spots, &map.grid);
            why.push((finding.gcode_line, cause));
            places.push(finding);
        }
        let mut v = self.verdict(
            promise,
            places,
            "No unsupported underside was found where you asked, so there is nothing to judge."
                .into(),
        );
        let Some(place) = v.decided_by.clone() else {
            return v;
        };
        let cause = why
            .iter()
            .find(|(line, _)| *line == place.gcode_line)
            .map_or(Cause::Fine, |c| c.1);
        let supplier = self
            .heads
            .iter()
            .find(|h| h.material.as_deref() == Some(want.expected.as_str()));
        if v.status == PromiseStatus::Broken {
            v.fix = self.beneath_fix(want, cause, supplier, place.head_index);
            if v.fix.is_none() {
                v.diagnosis.push_str(" The main interface setting already points to that material. Check for a different setting on this part, or a script that edits the file after slicing.");
            }
            let layers = self
                .setting_number("support_interface_top_layers")
                .filter(|n| *n >= 1.0)
                .unwrap_or(2.0);
            let broken: Vec<&RegionFinding> = v
                .places
                .iter()
                .filter(|p| p.status == PromiseStatus::Broken)
                .collect();
            let step = map.roofs.first().map_or(0.2, |r| mm(r.step_um));
            let bare =
                |p: &RegionFinding| p.area_mm2 * (1.0 - p.coverage_pct.unwrap_or(0.0) / 100.0);
            let mm3 = broken.iter().map(|p| bare(p)).sum::<f64>() * step * layers;
            // A roof that already has some of this interface already pays for its head change.
            let heights: BTreeSet<u32> = broken
                .iter()
                .filter(|p| p.coverage_pct == Some(0.0))
                .map(|p| p.layer)
                .collect();
            if cause != Cause::SameFamily {
                v.cost = CostDelta {
                    swaps: 2 * heights.len() as i64,
                    filament_mm3: mm3,
                    grams: supplier.and_then(|h| self.grams(&[(h.head_index, mm3)])),
                    basis: CostBasis::Estimate,
                    meaning: format!(
                        "Rough extra cost of {layers:.0} interface layers under the broken roofs. It leaves out tower plastic. Slice again for the real number."
                    ),
                };
            }
        } else if v.status == PromiseStatus::Kept {
            v.cost = self.interface_cost(&want.expected);
            if *want.target == PromiseTarget::Everywhere && map.small_roofs > 0 {
                v.diagnosis.push_str(&format!(
                    " {} under {} mm² left out.",
                    count(map.small_roofs, "tiny patch", "tiny patches"),
                    self.options.min_roof_mm2
                ));
            }
        }
        v
    }

    fn one_roof(
        &self,
        want: &Beneath,
        roof: &Roof,
        spots: &[Spot],
        grid: &Grid,
    ) -> (RegionFinding, Cause) {
        let n = spots.len();
        let (level, touching) = contact(spots, microns(self.options.max_contact_gap_mm));
        let good = |h: u8| self.material(h) == Some(want.expected.as_str());
        let barred = |h: u8| match (&want.forbidden, self.material(h)) {
            (Some(f), Some(m)) => {
                m == f || (family(f) == *f && family(m) == *f && m != want.expected)
            }
            _ => false,
        };
        let covered = touching
            .iter()
            .filter(|s| heads_in(s.heads).all(good))
            .count();
        let banned = touching
            .iter()
            .filter(|s| heads_in(s.heads).any(barred))
            .count();
        let unnamed = touching
            .iter()
            .filter(|s| heads_in(s.heads).any(|h| self.material(h).is_none()))
            .count();
        let interface = touching.iter().filter(|s| s.flags & INTERFACE != 0).count();
        let main_head = (0..MAX_HEADS as u8)
            .map(|h| {
                (
                    touching.iter().filter(|s| s.heads & (1 << h) != 0).count(),
                    h,
                )
            })
            .max_by_key(|(c, h)| (*c, MAX_HEADS as u8 - h))
            .filter(|(c, _)| *c > 0)
            .map(|(_, h)| h);
        let share = |k: usize| k as f64 / n as f64;
        let above: Vec<Option<&str>> = heads_in(roof.model_heads)
            .map(|h| self.material(h))
            .collect();
        let same = above
            .iter()
            .flatten()
            .any(|m| family(m) == family(&want.expected));
        let (status, cause) =
            if share(banned) > EDGE_TOLERANCE || share(covered + unnamed) < want.min {
                let cause = if touching.len() * 10 < n {
                    Cause::Air
                } else if interface * 2 < touching.len() {
                    Cause::NoInterface
                } else if covered * 2 < touching.len() {
                    Cause::WrongMaterial
                } else if banned > 0 {
                    Cause::NoInterface
                } else if self.setting_number("support_interface_spacing") == Some(0.0)
                    || closed_groups(&touching, |_, _| true)
                        .iter()
                        .map(|g| g.0)
                        .sum::<usize>()
                        * 10
                        < n * 8
                {
                    Cause::Partial
                } else {
                    Cause::Sparse
                };
                (PromiseStatus::Broken, cause)
            } else if same {
                (PromiseStatus::Broken, Cause::SameFamily)
            } else if share(covered) < want.min || above.contains(&None) {
                (PromiseStatus::Unknown, Cause::NoName)
            } else {
                (PromiseStatus::Kept, Cause::Fine)
            };
        let place = format!(
            "under the roof at {:.2} mm (layer {})",
            mm(roof.top_um),
            roof.layer
        );
        let promised = &want.expected;
        let found = main_head.map(|h| self.loaded(h)).unwrap_or_default();
        let cover = pct(covered, n);
        let note = match cause {
            Cause::Fine => match level.filter(|l| *l > Z_TOL_UM) {
                Some(l) => format!(
                    "{promised} covers {cover}% of the area {place}, across a {:.2} mm height gap.",
                    mm(l)
                ),
                None => format!("{promised} covers {cover}% of the area {place}."),
            },
            Cause::Air => format!(
                "You asked for {promised} {place}. {}% of it has nothing underneath.",
                pct(n - touching.len(), n)
            ),
            Cause::NoInterface => format!(
                "You asked for {promised} {place}. {}. {promised} covers {cover}%.",
                if interface == 0 {
                    format!("The support there is {found}, with no interface layer on top")
                } else {
                    format!("Only part of it has an interface layer, and the rest is {found}")
                }
            ),
            Cause::WrongMaterial => format!(
                "You asked for {promised} {place}. The interface there is {found}. {promised} covers {cover}%."
            ),
            Cause::Partial => format!(
                "{promised} is {place}, but the support reaches only part of it. {promised} covers {cover}% and {}% has nothing underneath.",
                pct(n - touching.len(), n)
            ),
            Cause::Sparse => format!(
                "{promised} is {place}, but it covers only {cover}% and you asked for {:.0}%.",
                want.min * 100.0
            ),
            Cause::SameFamily => format!(
                "{promised} is {place}, but the part is the same kind of plastic. That is not a release pair."
            ),
            Cause::NoName => format!(
                "Something supports the area {place}, but the file does not say which material every head holds."
            ),
        };
        let finding = RegionFinding {
            status,
            place: "roof".into(),
            layer: roof.layer,
            z_mm: mm(roof.top_um),
            gcode_line: roof.line,
            head_index: main_head,
            material_found: main_head.and_then(|h| self.material(h)).map(str::to_string),
            coverage_pct: Some(cover),
            forbidden_pct: want.forbidden.is_some().then(|| pct(banned, n)),
            air_pct: Some(pct(n - touching.len(), n)),
            z_gap_mm: level.map(mm),
            area_mm2: n as f64 * CELL_MM2,
            bbox_mm: bounds(grid, spots),
            note,
        };
        (finding, cause)
    }

    fn beneath_fix(
        &self,
        want: &Beneath,
        cause: Cause,
        supplier: Option<&HeadMaterial>,
        found: Option<u8>,
    ) -> Option<SettingFix> {
        let promised = &want.expected;
        let slot = supplier.map(|h| u32::from(h.head_index) + 1);
        let spool = found.and_then(|h| self.heads.get(usize::from(h)));
        match cause {
            Cause::Air if self.setting("enable_support").as_deref() == Some("0") => {
                self.fix("enable_support", "1", "Turn on Enable support, then slice again.".into())
            }
            Cause::Air | Cause::Partial => self.fix(
                "support_enforcer",
                "painted over the whole underside",
                "Paint a support enforcer over the whole underside, then slice again.".into(),
            ),
            Cause::NoInterface if self.setting_number("support_interface_top_layers") == Some(0.0) => self.fix(
                "support_interface_top_layers",
                "2",
                format!("Set Top interface layers to 2 or more and keep the interface filament on {promised}."),
            ),
            Cause::NoInterface => self.fix(
                "support_enforcer",
                "painted over this underside",
                "Orca left this spot without an interface. Paint a support enforcer here, then slice again. A lower support_interface_min_area may also help, but that is untested.".into(),
            ),
            // Sliced for the right material, but another spool sits in that head.
            Cause::WrongMaterial
                if spool.is_some_and(|h| h.sliced_for.as_deref() == Some(promised.as_str())) =>
            {
                Some(SettingFix {
                    setting: "loaded_material".into(),
                    current: spool.and_then(|h| h.material.clone()),
                    suggested: promised.clone(),
                    instruction: format!(
                        "Load {promised} in {}. The file was sliced for it there.",
                        head_name(found.unwrap_or(0))
                    ),
                })
            }
            Cause::WrongMaterial => match slot {
                // The slice asked for the right head, so changing the setting would do nothing.
                Some(n)
                    if self.setting_number("support_interface_filament")
                        == Some(f64::from(n)) =>
                {
                    None
                }
                Some(n) => self.fix(
                    "support_interface_filament",
                    &n.to_string(),
                    format!("Set Support/raft interface to filament {n}, which is {promised}."),
                ),
                None => self.fix(
                    "filament_type",
                    promised,
                    format!("No head holds {promised}. Load it, then choose it for Support/raft interface."),
                ),
            },
            Cause::Sparse => self.fix(
                "support_interface_spacing",
                "0",
                "Set Top interface spacing to 0 so the lines touch, then slice again.".into(),
            ),
            Cause::SameFamily => self.fix(
                "support_interface_filament",
                "a different kind of plastic",
                "Choose an interface material that is a different kind of plastic from the part.".into(),
            ),
            Cause::NoName | Cause::Fine => None,
        }
    }

    /// What the interface in this material costs now, counted by taking it out of the file.
    fn interface_cost(&self, material: &str) -> CostDelta {
        let visits = printed_visits(&self.r.visits);
        let is_it = |v: &Visit, k: DepositKind| {
            k == DepositKind::SupportInterface && self.material(v.head) == Some(material)
        };
        let now = swaps_after(visits, |v, _| Some(v.head));
        let without = swaps_after(visits, |v, w| (!is_it(v, w.kind)).then_some(v.head));
        let mut by_head = [0.0; MAX_HEADS];
        for v in visits {
            let interface = v.volume(|k| is_it(v, k));
            if interface > 0.0 {
                let only = v.useful().all(|w| is_it(v, w.kind));
                let tower = if only {
                    v.volume(|k| k == DepositKind::PrimeTower)
                } else {
                    0.0
                };
                by_head[usize::from(v.head)] += interface + tower;
            }
        }
        let list: Vec<(u8, f64)> = by_head
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > 0.0)
            .map(|(h, v)| (h as u8, *v))
            .collect();
        CostDelta {
            swaps: now as i64 - without as i64,
            filament_mm3: by_head.iter().sum(),
            grams: self.grams(&list),
            basis: CostBasis::Measured,
            meaning: format!(
                "What the {material} interface adds to this file, with the tower plastic those visits lay down."
            ),
        }
    }

    fn clean_body(&self, promise: &SurfacePromise, excluded: &[u8]) -> PromiseVerdict {
        let mut by_head = [0.0; MAX_HEADS];
        let visits = printed_visits(&self.r.visits);
        for v in visits {
            by_head[usize::from(v.head)] += v.volume(DepositKind::is_model);
        }
        let used: Vec<u8> = (0..MAX_HEADS as u8)
            .filter(|h| by_head[usize::from(*h)] > 1e-3)
            .collect();
        let total: f64 = by_head.iter().sum();
        let main = used
            .iter()
            .copied()
            .filter(|h| !excluded.contains(h))
            .max_by(|a, b| by_head[usize::from(*a)].total_cmp(&by_head[usize::from(*b)]));
        let Some(main) = main.or(used.first().copied()) else {
            return self.verdict(
                promise,
                Vec::new(),
                "This file prints no part, so there is no body to judge.".into(),
            );
        };
        let main_material = self.material(main);
        let mut places = Vec::new();
        for &h in &used {
            let name = self.material(h);
            let share = by_head[usize::from(h)] * 100.0 / total;
            let (status, note) = if excluded.contains(&h) {
                (
                    PromiseStatus::Broken,
                    format!(
                        "{} is set aside for supports, yet it prints {share:.2}% of the part.",
                        head_name(h)
                    ),
                )
            } else if h == main {
                (
                    PromiseStatus::Kept,
                    format!("The part is all {}.", self.loaded(h)),
                )
            } else if name.is_none() || main_material.is_none() {
                (
                    PromiseStatus::Unknown,
                    format!(
                        "{} also prints {share:.2}% of the part, and the file does not name every material.",
                        head_name(h)
                    ),
                )
            } else if name == main_material {
                (
                    PromiseStatus::Kept,
                    format!(
                        "{} prints {share:.2}% of the part in the same material.",
                        head_name(h)
                    ),
                )
            } else {
                (
                    PromiseStatus::Broken,
                    format!(
                        "The part is mostly {}, but {share:.2}% of it is {}.",
                        self.loaded(main),
                        self.loaded(h)
                    ),
                )
            };
            let mut bbox = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            let mut first: Option<&Deposit> = None;
            for d in self
                .r
                .deposits
                .iter()
                .filter(|d| d.head == h && d.kind.is_model())
            {
                first = first.or(Some(d));
                for p in [d.from, d.to].map(|p| p.map(f64::from)) {
                    bbox = [
                        bbox[0].min(p[0]),
                        bbox[1].min(p[1]),
                        bbox[2].max(p[0]),
                        bbox[3].max(p[1]),
                    ];
                }
            }
            places.push(RegionFinding {
                status,
                place: "part".into(),
                layer: first.map_or(0, |d| d.layer),
                z_mm: first.map_or(0.0, |d| mm(d.top_um)),
                gcode_line: first.map_or(0, |d| d.line),
                head_index: Some(h),
                material_found: name.map(str::to_string),
                coverage_pct: Some((share * 100.0).round() / 100.0),
                forbidden_pct: None,
                air_pct: None,
                z_gap_mm: None,
                area_mm2: 0.0,
                bbox_mm: if first.is_some() { bbox } else { [0.0; 4] },
                note,
            });
        }
        let mut v = self.verdict(promise, places, String::new());
        if v.status == PromiseStatus::Kept {
            v.cost = CostDelta {
                basis: CostBasis::Measured,
                meaning: "A single-material part adds no head changes of its own.".into(),
                ..no_cost()
            };
        }
        let Some(stray) = v
            .decided_by
            .as_ref()
            .and_then(|p| p.head_index)
            .filter(|_| v.status == PromiseStatus::Broken)
        else {
            return v;
        };
        let now = swaps_after(visits, |v, _| Some(v.head));
        let moved = swaps_after(visits, |v, w| {
            Some(if v.head == stray && w.kind.is_model() {
                main
            } else {
                v.head
            })
        });
        v.cost = CostDelta {
            swaps: moved as i64 - now as i64,
            filament_mm3: 0.0,
            grams: None,
            basis: CostBasis::Estimate,
            meaning: format!(
                "Head changes if {} printed that share of the part instead, keeping the file's order.",
                head_name(main)
            ),
        };
        v.fix = self.fix(
            "extruder",
            &(u32::from(main) + 1).to_string(),
            format!("In the object list, set every part and painted area to filament {}. Turn off flushing into the part if it is on.", u32::from(main) + 1),
        );
        v
    }

    fn dots(&self, promise: &SurfacePromise, min_mm: f64, map: &Survey) -> PromiseVerdict {
        let visits = &self.r.visits;
        let mut by_visit: BTreeMap<u32, Vec<&Island>> = BTreeMap::new();
        for i in &map.islands {
            by_visit.entry(i.visit).or_default().push(i);
        }
        let longest = |i: &Island| (i.bbox[2] - i.bbox[0]).max(i.bbox[3] - i.bbox[1]);
        let mut wasted: BTreeSet<u32> = BTreeSet::new();
        let mut places = Vec::new();
        for (&id, islands) in &by_visit {
            let v = &visits[id as usize];
            let Some(big) = islands
                .iter()
                .max_by(|a, b| longest(a).total_cmp(&longest(b)))
            else {
                continue;
            };
            let only_interface = v.useful().all(|w| w.kind == DepositKind::SupportInterface);
            let interface = v.volume(|k| k == DepositKind::SupportInterface);
            let tower = v.volume(|k| k == DepositKind::PrimeTower);
            let specks = islands.iter().filter(|i| longest(i) < min_mm).count();
            let useless = specks == islands.len() && only_interface && visits.len() > 1;
            if useless {
                wasted.insert(id);
            }
            let size = longest(big);
            let note = if useless {
                format!(
                    "{} is picked up on layer {} only to print {interface:.2} mm³ of interface. Its largest patch is {size:.1} mm long. The same visit puts {tower:.1} mm³ on the prime tower.",
                    head_name(v.head),
                    v.layer
                )
            } else if specks > 0 {
                format!(
                    "This visit has {} shorter than {min_mm} mm, but it also does useful work, so it adds no wasted head change.",
                    count(specks, "interface patch", "interface patches")
                )
            } else {
                format!("The interface patch here is {size:.1} mm long.")
            };
            places.push(RegionFinding {
                status: if useless {
                    PromiseStatus::Broken
                } else {
                    PromiseStatus::Kept
                },
                place: if useless {
                    "interface speck"
                } else {
                    "interface"
                }
                .into(),
                layer: big.layer,
                z_mm: mm(big.top_um),
                gcode_line: big.line,
                head_index: Some(big.head),
                material_found: self.material(big.head).map(str::to_string),
                coverage_pct: None,
                forbidden_pct: None,
                air_pct: None,
                z_gap_mm: None,
                area_mm2: (big.bbox[2] - big.bbox[0]) * (big.bbox[3] - big.bbox[1]),
                bbox_mm: big.bbox,
                note,
            });
        }
        let mut v = self.verdict(
            promise,
            places,
            "This file prints no support interface, so there are no specks to judge.".into(),
        );
        if v.status == PromiseStatus::Kept {
            v.cost = CostDelta {
                basis: CostBasis::Measured,
                meaning: "No head change here is spent on specks alone.".into(),
                ..no_cost()
            };
        } else if v.status == PromiseStatus::Broken {
            let range = printed_visits(visits);
            let lines: BTreeSet<u32> = wasted.iter().map(|&i| visits[i as usize].line).collect();
            let now = swaps_after(range, |v, _| Some(v.head));
            let then = swaps_after(range, |v, _| (!lines.contains(&v.line)).then_some(v.head));
            let mut list: Vec<(u8, f64)> = Vec::new();
            for &i in &wasted {
                list.push((visits[i as usize].head, visits[i as usize].volume(|_| true)));
            }
            let speck_mm3: f64 = wasted
                .iter()
                .filter_map(|i| by_visit.get(i))
                .flatten()
                .map(|i| i.volume_mm3)
                .sum();
            v.cost = CostDelta {
                swaps: then as i64 - now as i64,
                filament_mm3: -list.iter().map(|l| l.1).sum::<f64>(),
                grams: self.grams(&list).map(|g| -g),
                basis: CostBasis::Measured,
                meaning: format!(
                    "What you get back without {} that lay only {speck_mm3:.2} mm³ of interface.",
                    count(wasted.len(), "visit", "visits")
                ),
            };
            v.fix = self.fix(
                "support_blocker",
                "painted over these specks",
                "Paint a support blocker over these specks, then slice again. A higher support_interface_min_area may also help, but that is untested.".into(),
            );
        }
        v
    }

    fn joints(
        &self,
        promise: &SurfacePromise,
        max_gap: f64,
        min_fill: f64,
        map: &Survey,
    ) -> PromiseVerdict {
        struct End {
            finding: RegionFinding,
            key: Option<(&'static str, &'static str)>,
        }
        let judge = |name: &str, spots: &[Spot], footprint: usize, level: i32| {
            let interface = spots.iter().filter(|s| s.flags & INTERFACE != 0).count();
            let fill = interface as f64 / footprint.max(1) as f64;
            let shown = pct(interface, footprint);
            let end = if name == "support foot" {
                "bottom"
            } else {
                "top"
            };
            let layers = if end == "top" {
                "support_interface_top_layers"
            } else {
                "support_interface_bottom_layers"
            };
            let space = if end == "top" {
                "support_interface_spacing"
            } else {
                "support_bottom_interface_spacing"
            };
            let height = if end == "top" {
                "support_top_z_distance"
            } else {
                "support_bottom_z_distance"
            };
            let unnamed = spots.iter().filter(|s| s.flags & NO_LABEL != 0).count();
            let best = (interface + unnamed) as f64 / footprint.max(1) as f64;
            if unnamed > 0 && fill < min_fill && best >= min_fill {
                // It may well be interface. The file does not say.
                (
                    PromiseStatus::Unknown,
                    None,
                    format!("meets plastic with no label at its {end}"),
                    shown,
                )
            } else if interface * 10 < spots.len() {
                (
                    PromiseStatus::Broken,
                    Some((layers, "2")),
                    if level > Z_TOL_UM {
                        format!(
                            "has no interface at its {end}, only support body {:.2} mm from the part",
                            mm(level)
                        )
                    } else {
                        format!("has no interface at its {end}, so support body touches the part")
                    },
                    shown,
                )
            } else if mm(level) > max_gap + mm(Z_TOL_UM) {
                (
                    PromiseStatus::Broken,
                    Some((height, "0")),
                    format!("leaves a {:.2} mm height gap at its {end}", mm(level)),
                    shown,
                )
            } else if fill < min_fill {
                (
                    PromiseStatus::Broken,
                    Some((space, "0")),
                    format!("has a sparse {end} interface that fills only {shown}% of its area"),
                    shown,
                )
            } else {
                (
                    PromiseStatus::Kept,
                    None,
                    format!("has a {end} interface that fills {shown}% of its area"),
                    shown,
                )
            }
        };
        let mut ends: Vec<End> = Vec::new();
        let mut add =
            |name: &str, spots: &[Spot], footprint: usize, level: i32, at: (u32, u32, i32)| {
                let (status, key, text, shown) = judge(name, spots, footprint, level);
                let head = heads_in(spots.iter().fold(0, |m, s| m | s.heads))
                    .max_by_key(|h| spots.iter().filter(|s| s.heads & (1 << h) != 0).count());
                ends.push(End {
                    key,
                    finding: RegionFinding {
                        status,
                        place: name.into(),
                        layer: at.0,
                        z_mm: mm(at.2),
                        gcode_line: at.1,
                        head_index: head,
                        material_found: head.and_then(|h| self.material(h)).map(str::to_string),
                        coverage_pct: Some(shown),
                        forbidden_pct: None,
                        air_pct: None,
                        z_gap_mm: Some(mm(level)),
                        area_mm2: footprint as f64 * CELL_MM2,
                        bbox_mm: bounds(&map.grid, spots),
                        note: format!("The support at {:.2} mm (layer {}) {text}.", mm(at.2), at.0),
                    },
                });
            };
        for roof in &map.roofs {
            let (level, touching) = contact(&roof.spots, 1_000);
            // A roof the support barely reaches is a coverage question, not a joint.
            if let Some(level) = level.filter(|_| touching.len() * 10 >= roof.spots.len()) {
                let inside: BTreeSet<(i32, i32)> = roof.spots.iter().map(|s| (s.x, s.y)).collect();
                for (footprint, group) in closed_groups(&touching, |x, y| inside.contains(&(x, y)))
                {
                    if (footprint as f64) * CELL_MM2 >= 1.0 {
                        let part: Vec<Spot> = group.into_iter().map(|k| touching[k]).collect();
                        add(
                            "support top",
                            &part,
                            footprint,
                            level,
                            (roof.layer, roof.line, roof.top_um),
                        );
                    }
                }
            }
        }
        for foot in &map.feet {
            let level = foot.spots.iter().map(|s| s.gap_um).min().unwrap_or(0);
            add(
                "support foot",
                &foot.spots,
                foot.footprint,
                level,
                (foot.layer, foot.line, foot.top_um),
            );
        }
        let keys: Vec<(u32, String, (&'static str, &'static str))> = ends
            .iter()
            .filter_map(|e| Some((e.finding.gcode_line, e.finding.place.clone(), e.key?)))
            .collect();
        let feet = ends
            .iter()
            .filter(|e| e.finding.place == "support foot")
            .count();
        let mut v = self.verdict(
            promise,
            ends.into_iter().map(|e| e.finding).collect(),
            "No support touches the part in this file, so there is no joint to judge.".into(),
        );
        let layers = |key: &str| {
            self.setting_number(key)
                .filter(|n| *n >= 1.0)
                .unwrap_or(2.0)
        };
        let step = map.roofs.first().map_or(0.2, |r| mm(r.step_um));
        if v.status == PromiseStatus::Kept {
            v.diagnosis = format!(
                "Checked {}. Each has a close, dense interface. That includes {} standing on the part.",
                count(
                    v.places_checked,
                    "place where support meets the part",
                    "places where support meets the part"
                ),
                count(feet, "support foot", "support feet")
            );
            v.cost = CostDelta {
                basis: CostBasis::Measured,
                meaning: "These joints already are as asked, so nothing is added.".into(),
                ..no_cost()
            };
        } else if v.status == PromiseStatus::Broken {
            let broken = || {
                v.places
                    .iter()
                    .filter(|p| p.status == PromiseStatus::Broken)
            };
            let mm3: f64 = broken()
                .map(|p| {
                    let key = if p.place == "support foot" {
                        "support_interface_bottom_layers"
                    } else {
                        "support_interface_top_layers"
                    };
                    p.area_mm2 * (1.0 - p.coverage_pct.unwrap_or(0.0) / 100.0) * step * layers(key)
                })
                .sum();
            // A joint that already has interface already pays for its head change.
            let new: BTreeSet<u32> = broken()
                .filter(|p| p.coverage_pct == Some(0.0))
                .map(|p| p.layer)
                .collect();
            let head = self
                .setting_number("support_interface_filament")
                .filter(|n| (1.0..=MAX_HEADS as f64).contains(n));
            v.cost = CostDelta {
                swaps: 2 * new.len() as i64,
                filament_mm3: mm3,
                grams: head.and_then(|n| self.grams(&[(n as u8 - 1, mm3)])),
                basis: CostBasis::Estimate,
                meaning: "Rough extra cost of filling the broken joints. It leaves out tower plastic. Slice again for the real number.".into(),
            };
        }
        let decided = v
            .decided_by
            .as_ref()
            .filter(|_| v.status == PromiseStatus::Broken);
        let key = decided
            .and_then(|d| keys.iter().find(|k| k.0 == d.gcode_line && k.1 == d.place))
            .map(|k| k.2);
        if let Some((setting, value)) = key {
            let label = match setting {
                "support_interface_top_layers" => "Top interface layers",
                "support_interface_bottom_layers" => "Bottom interface layers",
                "support_interface_spacing" => "Top interface spacing",
                "support_bottom_interface_spacing" => "Bottom interface spacing",
                "support_top_z_distance" => "Top Z distance",
                _ => "Bottom Z distance",
            };
            // Repeating the value already in the file would send people in a circle.
            if self.setting_number(setting) == number(value) {
                v.diagnosis.push_str(&format!(" {label} is already {value}, so this patch is small or curved. Look at it in the slicer's preview."));
            } else {
                v.fix = self.fix(
                    setting,
                    value,
                    format!("Set {label} to {value}, then slice again."),
                );
            }
        }
        v
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    Fine,
    Air,
    NoInterface,
    WrongMaterial,
    Partial,
    Sparse,
    SameFamily,
    NoName,
}

struct Beneath<'a> {
    target: &'a PromiseTarget,
    expected: String,
    forbidden: Option<String>,
    min: f64,
}

impl Beneath<'_> {
    fn covers(&self, roof: &Roof, at: [f64; 2]) -> bool {
        let z = mm(roof.top_um);
        let near = |lo: f64, hi: f64| z >= lo - 0.001 && z <= hi + 0.001;
        match self.target {
            PromiseTarget::Everywhere => true,
            PromiseTarget::Layer(n) => roof.layer == *n,
            PromiseTarget::ZBand { min_mm, max_mm } => near(*min_mm, *max_mm),
            PromiseTarget::Region {
                min_xy,
                max_xy,
                z_mm,
            } => {
                (0..2).all(|a| at[a] >= min_xy[a] && at[a] <= max_xy[a])
                    && z_mm.is_none_or(|[lo, hi]| near(lo, hi))
            }
        }
    }
}

fn bounds(grid: &Grid, spots: &[Spot]) -> [f64; 4] {
    let half = f64::from(CELL_UM) / 2000.0;
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for s in spots {
        let [x, y] = grid.centre(s.x, s.y);
        b = [
            b[0].min(x - half),
            b[1].min(y - half),
            b[2].max(x + half),
            b[3].max(y + half),
        ];
    }
    b.map(|v| (v * 100.0).round() / 100.0)
}

// ---------------------------------------------------------------------------------------------
// JSON, shared with `swap_bill`
// ---------------------------------------------------------------------------------------------

/// A minimal JSON object writer. Numbers that are not finite become `null`.
pub(crate) struct Json(String);

impl Json {
    pub(crate) fn object() -> Self {
        Self(String::from("{"))
    }

    pub(crate) fn raw(mut self, key: &str, value: &str) -> Self {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        self.0.push_str(&json_text(key));
        self.0.push(':');
        self.0.push_str(value);
        self
    }

    pub(crate) fn text(self, key: &str, value: &str) -> Self {
        let value = json_text(value);
        self.raw(key, &value)
    }

    pub(crate) fn maybe_text(self, key: &str, value: Option<&str>) -> Self {
        let value = value.map_or_else(|| "null".into(), json_text);
        self.raw(key, &value)
    }

    pub(crate) fn number(self, key: &str, value: impl Into<Option<f64>>) -> Self {
        let value = json_number(value.into());
        self.raw(key, &value)
    }

    pub(crate) fn list(self, key: &str, items: impl Iterator<Item = String>) -> Self {
        let value = format!("[{}]", items.collect::<Vec<_>>().join(","));
        self.raw(key, &value)
    }

    pub(crate) fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

pub(crate) fn json_text(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn json_number(value: Option<f64>) -> String {
    match value {
        // Four decimals keep every number we measure. Adding zero turns -0 into 0.
        Some(v) if v.is_finite() => format!("{}", (v * 10_000.0).round() / 10_000.0 + 0.0),
        _ => "null".into(),
    }
}

impl HeadMaterial {
    pub(crate) fn to_json(&self) -> String {
        Json::object()
            .number("headIndex", f64::from(self.head_index))
            .maybe_text("material", self.material.as_deref())
            .text("source", self.source.as_str())
            .maybe_text("slicedFor", self.sliced_for.as_deref())
            .end()
    }
}

impl RegionFinding {
    pub fn to_json(&self) -> String {
        Json::object()
            .text("status", self.status.as_str())
            .text("place", &self.place)
            .number("layer", f64::from(self.layer))
            .number("zMm", self.z_mm)
            .number("gcodeLine", f64::from(self.gcode_line))
            .number("headIndex", self.head_index.map(f64::from))
            .maybe_text("materialFound", self.material_found.as_deref())
            .number("coveragePct", self.coverage_pct)
            .number("forbiddenPct", self.forbidden_pct)
            .number("airPct", self.air_pct)
            .number("zGapMm", self.z_gap_mm)
            .number("areaMm2", self.area_mm2)
            .list("bboxMm", self.bbox_mm.iter().map(|v| json_number(Some(*v))))
            .text("note", &self.note)
            .end()
    }
}

impl PromiseVerdict {
    pub fn to_json(&self) -> String {
        let cost = Json::object()
            .number("swaps", self.cost.swaps as f64)
            .number("filamentMm3", self.cost.filament_mm3)
            .number("grams", self.cost.grams)
            .text("basis", self.cost.basis.as_str())
            .text("meaning", &self.cost.meaning)
            .end();
        let fix = self.fix.as_ref().map_or_else(
            || "null".into(),
            |f| {
                Json::object()
                    .text("setting", &f.setting)
                    .maybe_text("current", f.current.as_deref())
                    .text("suggested", &f.suggested)
                    .text("instruction", &f.instruction)
                    .end()
            },
        );
        let decided = self
            .decided_by
            .as_ref()
            .map_or_else(|| "null".into(), RegionFinding::to_json);
        Json::object()
            .text("promise", &self.promise)
            .text("status", self.status.as_str())
            .maybe_text("materialPromised", self.material_promised.as_deref())
            .text("diagnosis", &self.diagnosis)
            .raw("decidedBy", &decided)
            .number("placesChecked", self.places_checked as f64)
            .number("placesBroken", self.places_broken as f64)
            .raw("fix", &fix)
            .raw("cost", &cost)
            .list("places", self.places.iter().map(RegionFinding::to_json))
            .list(
                "evidenceGaps",
                self.evidence_gaps.iter().map(|g| json_text(g)),
            )
            .end()
    }
}

impl SurfacePromiseReport {
    pub fn to_json(&self) -> String {
        Json::object()
            .text("schema", self.schema)
            .text("overall", self.overall.as_str())
            .number("layers", f64::from(self.layers))
            .number("roofsFound", self.roofs_found as f64)
            .number("smallRoofsNotJudged", self.small_roofs_not_judged as f64)
            .list("heads", self.heads.iter().map(HeadMaterial::to_json))
            .list(
                "verdicts",
                self.verdicts.iter().map(PromiseVerdict::to_json),
            )
            .end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLA_PETG: &str = "; filament_type = PLA;PETG\n; filament_density = 1.24,1.27\n";

    /// Writes small plates with 0.2 mm layers and 0.5 mm lines, in relative extrusion.
    struct Plate {
        text: String,
        z: f64,
    }

    impl Plate {
        fn new() -> Self {
            Self {
                text: "G28\nG90\nM83\nT0\nG1 X1 Y1 Z0.2 F6000\n".into(),
                z: 0.0,
            }
        }

        fn say(&mut self, line: &str) -> &mut Self {
            self.text.push_str(line);
            self.text.push('\n');
            self
        }

        fn layer(&mut self) -> &mut Self {
            self.z += 0.2;
            let z = self.z;
            self.say(&format!(
                ";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.2\nG1 Z{z:.2} F600"
            ))
        }

        /// Fill a box with lines along X.
        fn fill(&mut self, label: &str, [x0, y0, x1, y1]: [f64; 4], pitch: f64) -> &mut Self {
            if !label.is_empty() {
                self.say(&format!(";TYPE:{label}\n;WIDTH:0.5"));
            }
            let e = (x1 - x0 - 0.5) * 0.5 * 0.2 / (PI * 1.75 * 1.75 / 4.0);
            let mut y = y0 + 0.25;
            while y <= y1 - 0.249 {
                self.say(&format!(
                    "G1 X{:.3} Y{y:.3} F6000\nG1 X{:.3} E{e:.5} F1200",
                    x0 + 0.25,
                    x1 - 0.25
                ));
                y += pitch;
            }
            self
        }

        fn walls(&mut self) -> &mut Self {
            self.fill("Inner wall", [10.0, 10.0, 12.0, 20.0], 0.5).fill(
                "Inner wall",
                [22.0, 10.0, 24.0, 20.0],
                0.5,
            )
        }

        fn end(&mut self, footer: &str) -> String {
            format!("{}{footer}", self.text)
        }
    }

    const UNDER: [f64; 4] = [12.0, 10.0, 22.0, 20.0];
    const OVER: [f64; 4] = [10.0, 10.0, 24.0, 20.0];

    /// Two walls, a support between them, one contact layer and a roof.
    fn bridge(contact: impl Fn(&mut Plate)) -> Plate {
        let mut p = Plate::new();
        p.layer().walls().fill("Support", UNDER, 2.5);
        p.layer().walls().fill("Support", UNDER, 2.5);
        p.layer().walls();
        contact(&mut p);
        p.layer().fill("Bridge", OVER, 0.5);
        p
    }

    fn petg_contact(p: &mut Plate) {
        p.say("T1").fill("Support interface", UNDER, 0.5).say("T0");
    }

    fn wants_petg(target: PromiseTarget) -> SurfacePromise {
        SurfacePromise::DissimilarInterfaceBeneath {
            target,
            expected_material: "PETG".into(),
            forbidden_material: Some("PLA".into()),
            min_coverage_fraction: 0.9,
        }
    }

    const JOINTS: SurfacePromise = SurfacePromise::BottomAndTopInterfaceSpacing {
        max_z_gap_mm: 0.05,
        min_fill_fraction: 0.85,
    };
    const DOTS: SurfacePromise = SurfacePromise::NoUselessInterfaceDot {
        min_contiguous_mm: 4.0,
    };

    fn check(gcode: &str, promise: SurfacePromise) -> PromiseVerdict {
        evaluate_surface_promises(gcode, &[promise], &SurfaceOptions::default())
            .verdicts
            .remove(0)
    }

    fn roof(gcode: &str) -> PromiseVerdict {
        check(gcode, wants_petg(PromiseTarget::Everywhere))
    }

    #[test]
    fn petg_under_a_pla_bridge_keeps_the_promise() {
        let v = roof(&bridge(petg_contact).end(PLA_PETG));
        assert_eq!(v.status, PromiseStatus::Kept, "{}", v.diagnosis);
        let at = v.decided_by.unwrap();
        assert_eq!(
            (at.layer, at.head_index, at.material_found.as_deref()),
            (4, Some(1), Some("PETG"))
        );
        assert!((at.z_mm - 0.8).abs() < 1e-9 && at.coverage_pct.unwrap() > 95.0);
        assert!(
            at.bbox_mm[0] > 11.9 && at.bbox_mm[2] < 22.1,
            "{:?}",
            at.bbox_mm
        );
        assert_eq!((v.cost.swaps, v.cost.basis), (2, CostBasis::Measured));
        // 20 lines, 9.5 mm long, 0.5 x 0.2 mm.
        assert!(
            (v.cost.filament_mm3 - 19.0).abs() < 0.01,
            "{}",
            v.cost.filament_mm3
        );
        assert!((v.cost.grams.unwrap() - 0.02413).abs() < 1e-4);
    }

    #[test]
    fn indented_layer_markers_count_like_plain_ones() {
        let plain = bridge(petg_contact).end(PLA_PETG);
        for marker in [" ;LAYER_CHANGE", "\t; LAYER_CHANGE"] {
            let indented = plain.replace(";LAYER_CHANGE", marker);
            let (ours, theirs) = (replay(&indented), replay(&plain));
            assert!(ours.has_layer_markers, "{marker:?}");
            assert_eq!((ours.layers, theirs.layers), (4, 4), "{marker:?}");
            assert_eq!(ours.part_mm3, theirs.part_mm3, "{marker:?}");
            assert_eq!(roof(&indented).status, PromiseStatus::Kept, "{marker:?}");
        }
        assert!(replay("\u{feff};LAYER_CHANGE\n").has_layer_markers);
    }

    #[test]
    fn filament_diameters_split_at_commas_and_semicolons() {
        let area = |d: f64| PI * d * d / 4.0;
        for (list, first, second) in [
            ("1.75;1.75", 1.75, 1.75),
            ("2.85;1.75", 2.85, 1.75),
            ("1.75,2.85", 1.75, 2.85),
        ] {
            let r = replay(&format!("; filament_diameter = {list}\n"));
            assert_eq!(r.filament_mm2[..2], [area(first), area(second)], "{list}");
        }
    }

    #[test]
    fn support_without_interface_breaks_the_promise_and_names_the_setting() {
        let g = bridge(|p| {
            p.fill("Support", UNDER, 2.5);
        })
        .end(&format!("{PLA_PETG}; support_interface_top_layers = 0\n"));
        let v = roof(&g);
        assert_eq!(v.status, PromiseStatus::Broken);
        let fix = v.fix.unwrap();
        assert_eq!(
            (fix.setting.as_str(), fix.current.as_deref()),
            ("support_interface_top_layers", Some("0"))
        );
        assert_eq!(v.decided_by.unwrap().material_found.as_deref(), Some("PLA"));
        assert_eq!((v.cost.swaps, v.cost.basis), (2, CostBasis::Estimate));
    }

    #[test]
    fn wrong_material_under_the_bridge_is_broken() {
        let g = bridge(|p| {
            p.fill("Support interface", UNDER, 0.5);
        })
        .end(PLA_PETG);
        let v = roof(&g);
        assert_eq!(v.status, PromiseStatus::Broken);
        let fix = v.fix.unwrap();
        assert_eq!(
            (fix.setting.as_str(), fix.suggested.as_str()),
            ("support_interface_filament", "2")
        );
        // The setting already says 2, so repeating it would send people in a circle.
        let edited = g + "; support_interface_filament = 2\n";
        let v = roof(&edited);
        assert!(v.fix.is_none() && v.diagnosis.contains("different setting on this part"));
    }

    #[test]
    fn petg_somewhere_else_does_not_count() {
        // The interface is on the floor of the tunnel. The roof rests on PLA support.
        let mut p = Plate::new();
        p.layer().fill("Bottom surface", OVER, 0.5);
        p.layer()
            .walls()
            .say("T1")
            .fill("Support interface", UNDER, 0.5)
            .say("T0");
        p.layer().walls().fill("Support", UNDER, 2.5);
        p.layer().fill("Bridge", OVER, 0.5);
        let v = roof(&p.end(PLA_PETG));
        assert_eq!(v.status, PromiseStatus::Broken, "{}", v.diagnosis);
        assert_eq!(v.decided_by.unwrap().coverage_pct, Some(0.0));
    }

    #[test]
    fn petg_seen_through_sparse_support_is_not_contact() {
        let mut p = Plate::new();
        p.layer().walls().fill("Support", UNDER, 0.5);
        p.layer()
            .walls()
            .say("T1")
            .fill("Support interface", UNDER, 0.5)
            .say("T0");
        p.layer().walls().fill("Support", UNDER, 2.5);
        p.layer().fill("Bridge", OVER, 0.5);
        assert_eq!(roof(&p.end(PLA_PETG)).status, PromiseStatus::Broken);
    }

    #[test]
    fn nothing_under_the_roof_is_broken() {
        let v = roof(
            &bridge(|_| ())
                .end(&format!("{PLA_PETG}; enable_support = 0\n"))
                .replace(";TYPE:Support\n", ";TYPE:Custom\n"),
        );
        assert_eq!(v.status, PromiseStatus::Broken);
        assert_eq!(v.fix.unwrap().setting, "enable_support");
        assert_eq!(v.decided_by.unwrap().air_pct, Some(100.0));
    }

    #[test]
    fn tower_plastic_under_a_roof_never_counts() {
        let v = roof(
            &bridge(|p| {
                p.say("T1").fill("Prime tower", UNDER, 0.5).say("T0");
            })
            .end(PLA_PETG)
            .replace(";TYPE:Support\n", ";TYPE:Custom\n"),
        );
        assert_eq!(
            (v.status, v.decided_by.unwrap().air_pct),
            (PromiseStatus::Broken, Some(100.0))
        );
    }

    #[test]
    fn a_file_without_labels_is_unknown_for_every_promise() {
        let bare: String = bridge(petg_contact)
            .end(PLA_PETG)
            .lines()
            .filter(|l| !l.starts_with(";TYPE"))
            .fold(String::new(), |t, l| t + l + "\n");
        let all = [
            wants_petg(PromiseTarget::Everywhere),
            SurfacePromise::SingleMaterialCleanBody {
                exclude_support_heads: vec![],
            },
            DOTS,
            JOINTS,
        ];
        let r = evaluate_surface_promises(&bare, &all, &SurfaceOptions::default());
        assert!(
            r.verdicts
                .iter()
                .all(|v| v.status == PromiseStatus::Unknown && !v.evidence_gaps.is_empty())
        );
        assert_eq!(r.overall, PromiseStatus::Unknown);
        for text in [
            "",
            "\n\n",
            "; only a comment",
            "G1 X",
            "T",
            ";TYPE:",
            "\u{feff}é G1",
        ] {
            assert_eq!(
                evaluate_surface_promises(text, &all, &SurfaceOptions::default()).overall,
                PromiseStatus::Unknown
            );
        }
    }

    #[test]
    fn missing_layer_markers_still_find_the_roof() {
        let g: String = bridge(petg_contact)
            .end(PLA_PETG)
            .lines()
            .filter(|l| {
                !l.starts_with(";LAYER") && !l.starts_with(";Z:") && !l.starts_with(";HEIGHT")
            })
            .fold(String::new(), |t, l| t + l + "\n");
        let v = roof(&g);
        assert_eq!(
            (v.status, v.decided_by.unwrap().layer),
            (PromiseStatus::Kept, 4)
        );
    }

    #[test]
    fn materials_come_from_the_caller_then_the_file_then_nowhere() {
        let g = bridge(petg_contact).end("");
        assert_eq!(roof(&g).status, PromiseStatus::Unknown);
        let ask = |text: &str, m: &[&str]| {
            let options = SurfaceOptions {
                materials: m.iter().map(|s| Some((*s).to_string())).collect(),
                ..SurfaceOptions::default()
            };
            evaluate_surface_promises(text, &[wants_petg(PromiseTarget::Everywhere)], &options)
        };
        assert_eq!(ask(&g, &["PLA", "petg"]).overall, PromiseStatus::Kept);
        // The file was sliced for PETG, but PLA is loaded.
        let r = ask(&bridge(petg_contact).end(PLA_PETG), &["PLA", "PLA"]);
        assert_eq!(r.overall, PromiseStatus::Broken);
        assert_eq!(
            (r.heads[1].source, r.heads[1].sliced_for.as_deref()),
            (MaterialSource::Caller, Some("PETG"))
        );
        // Two different lists in one file cannot both be right.
        let twice = bridge(petg_contact).end(&format!("{PLA_PETG}; filament_type = PETG;PLA\n"));
        assert_eq!(roof(&twice).status, PromiseStatus::Unknown);
    }

    #[test]
    fn material_names_are_exact_but_the_same_family_is_not_a_release_pair() {
        let g = |footer: &str| bridge(petg_contact).end(footer);
        assert_eq!(
            roof(&g("; filament_type = PLA;PETG-CF\n")).status,
            PromiseStatus::Broken
        );
        let v = roof(&g("; filament_type = PETG-CF;PETG\n"));
        assert_eq!(v.status, PromiseStatus::Broken);
        assert!(
            v.diagnosis.contains("same kind of plastic"),
            "{}",
            v.diagnosis
        );
        assert_eq!(
            (family("PLA Silk"), family("PLA-S"), family("PA6-CF")),
            ("PLA".into(), "PLA-S".into(), "PA".into())
        );
    }

    #[test]
    fn a_label_left_over_from_the_last_head_is_not_trusted() {
        // T1 comes after the label, so nothing says what the new head prints.
        let g = bridge(|p| {
            p.say(";TYPE:Support interface\n;WIDTH:0.5\nT1")
                .fill("", UNDER, 0.5)
                .say("T0");
        })
        .end(PLA_PETG);
        let v = roof(&g);
        assert_eq!(v.status, PromiseStatus::Unknown, "{}", v.diagnosis);
        assert!(v.evidence_gaps.iter().any(|w| w.contains("no label")));
    }

    #[test]
    fn a_big_part_does_not_hide_a_little_unlabelled_plastic() {
        // The interface is a tiny share of this plate, and its label is missing.
        let mut p = bridge(|p| {
            p.say(";TYPE:Support interface\n;WIDTH:0.5\nT1")
                .fill("", UNDER, 0.5)
                .say("T0");
        });
        for _ in 0..10 {
            p.layer()
                .fill("Sparse infill", [30.0, 10.0, 130.0, 110.0], 0.5);
        }
        let g = p.end(PLA_PETG);
        let r = replay(&g);
        assert!(r.visits[1].volume(|_| true) / r.part_mm3 < 0.005);
        let body = SurfacePromise::SingleMaterialCleanBody {
            exclude_support_heads: vec![],
        };
        for promise in [wants_petg(PromiseTarget::Everywhere), body, JOINTS] {
            let v = check(&g, promise);
            assert_eq!(v.status, PromiseStatus::Unknown, "{}", v.promise);
        }
    }

    #[test]
    fn rounding_dust_does_not_excuse_a_speck() {
        let speck = |p: &mut Plate| {
            p.fill("Support", UNDER, 2.5)
                .say("T1")
                .say("G1 X14 Y14 F6000\nG1 X14.1 E0.0004 F1200")
                .fill("Support interface", [15.0, 14.0, 17.0, 15.0], 0.5)
                .say("T0");
        };
        let v = check(&bridge(speck).end(PLA_PETG), DOTS);
        assert_eq!(v.status, PromiseStatus::Broken, "{}", v.diagnosis);
    }

    #[test]
    fn swapped_spools_get_advice_about_the_spools() {
        let g = bridge(petg_contact).end(&format!("{PLA_PETG}; support_interface_filament = 2\n"));
        let options = SurfaceOptions {
            materials: vec![Some("PETG".into()), Some("PLA".into())],
            ..SurfaceOptions::default()
        };
        let promise = [wants_petg(PromiseTarget::Everywhere)];
        let v = evaluate_surface_promises(&g, &promise, &options)
            .verdicts
            .remove(0);
        assert_eq!(v.status, PromiseStatus::Broken);
        let fix = v.fix.unwrap();
        assert_eq!(fix.setting, "loaded_material");
        assert_eq!(
            (fix.current.as_deref(), fix.suggested.as_str()),
            (Some("PLA"), "PETG")
        );
        assert!(fix.instruction.contains("Head 2"), "{}", fix.instruction);
    }

    #[test]
    fn a_tower_block_keeps_its_role_across_a_head_change() {
        let g = bridge(|p| {
            p.say(";TYPE:Prime tower\n; WIPE_TOWER_START\nT1")
                .fill("", [40.0, 40.0, 50.0, 44.0], 0.5)
                .say("; WIPE_TOWER_END");
            p.fill("Support interface", UNDER, 0.5).say("T0");
        })
        .end(PLA_PETG);
        let v = roof(&g);
        assert_eq!(v.status, PromiseStatus::Kept, "{}", v.diagnosis);
        assert!(
            v.cost.filament_mm3 > 25.0,
            "tower plastic is part of the cost"
        );
    }

    #[test]
    fn absolute_extrusion_shifted_origin_and_line_endings_change_nothing() {
        let plain = bridge(petg_contact).end(PLA_PETG);
        let mut e = 0.0;
        let mut absolute = String::new();
        for line in plain.replace("M83", "M82\nG92 E0").lines() {
            match line.split_once(" E") {
                Some((a, rest)) => {
                    let (v, f) = rest.split_once(' ').unwrap_or((rest, ""));
                    e += v.parse::<f64>().unwrap();
                    absolute += &format!("{a} E{e:.5} {f}\r\n");
                }
                None => {
                    absolute += line;
                    absolute += "\r\n";
                    // Klipper restarts E at zero for the new head.
                    if line.starts_with('T') {
                        e = 0.0
                    }
                }
            }
        }
        let shifted = plain.replacen(
            ";LAYER_CHANGE",
            "G1 X50 Y50 F6000\nG92 X50 Y50\n;LAYER_CHANGE",
            1,
        );
        let base = roof(&plain);
        for g in [absolute, shifted] {
            let v = roof(&g);
            assert_eq!(
                (v.status, v.decided_by.unwrap().coverage_pct),
                (base.status, base.decided_by.as_ref().unwrap().coverage_pct)
            );
            assert!((v.cost.filament_mm3 - base.cost.filament_mm3).abs() < 0.01);
        }
        // A real shift moves the plastic with it.
        let moved = plain.replacen("T1\n", "T1\nG92 X100 Y100\n", 1);
        assert_eq!(roof(&moved).status, PromiseStatus::Broken);
    }

    #[test]
    fn arcs_lay_plastic_along_the_curve() {
        let g = "G28\nM83\nT0\nG1 X20 Y10 Z0.2 F600\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:Support interface\n;WIDTH:0.5\nG3 X10 Y20 I-10 J0 E1\nG2 X20 Y10 I0 J-10 E1\nG2 I-5 J0 E1\n";
        let r = replay(g);
        let path = |line: u32| {
            r.deposits
                .iter()
                .filter(|d| d.line == line)
                .map(|d| f64::from(d.to[0] - d.from[0]).hypot(f64::from(d.to[1] - d.from[1])))
                .sum::<f64>()
        };
        assert!(
            (path(10) - 5.0 * PI).abs() < 0.02 && (path(11) - 5.0 * PI).abs() < 0.02,
            "{} {}",
            path(10),
            path(11)
        );
        assert!(
            (path(12) - 10.0 * PI).abs() < 0.05,
            "a full circle, {}",
            path(12)
        );
        let middle = r
            .deposits
            .iter()
            .filter(|d| d.line == 10)
            .map(|d| d.to)
            .min_by(|a, b| (a[0] - a[1]).abs().total_cmp(&(b[0] - b[1]).abs()))
            .unwrap();
        assert!(
            (f64::from(middle[0]) - 17.07).abs() < 0.3,
            "bulges away from the centre: {middle:?}"
        );
        assert!((r.part_mm3 - 3.0 * r.filament_mm2[0]).abs() < 1e-6);
    }

    #[test]
    fn a_target_judges_only_what_it_covers() {
        // A good roof at 0.8 mm, then a second one at 1.4 mm on plain support.
        let mut p = bridge(petg_contact);
        p.layer()
            .walls()
            .fill("Support", [12.0, 10.0, 22.0, 20.0], 2.5);
        p.layer()
            .walls()
            .fill("Support", [12.0, 10.0, 22.0, 20.0], 2.5);
        p.layer().fill("Bridge", OVER, 0.5);
        let g = p.end(PLA_PETG);
        let ask = |t| check(&g, wants_petg(t)).status;
        assert_eq!(ask(PromiseTarget::Everywhere), PromiseStatus::Broken);
        assert_eq!(ask(PromiseTarget::Layer(4)), PromiseStatus::Kept);
        assert_eq!(ask(PromiseTarget::Layer(7)), PromiseStatus::Broken);
        assert_eq!(
            ask(PromiseTarget::ZBand {
                min_mm: 0.7,
                max_mm: 0.9
            }),
            PromiseStatus::Kept
        );
        let area = |max: f64, z_mm| PromiseTarget::Region {
            min_xy: [14.0, 12.0],
            max_xy: [max, 18.0],
            z_mm,
        };
        assert_eq!(ask(area(20.0, Some([0.0, 1.0]))), PromiseStatus::Kept);
        assert_eq!(ask(area(20.0, None)), PromiseStatus::Broken);
        // Nothing to judge is not a pass.
        assert_eq!(ask(PromiseTarget::Layer(2)), PromiseStatus::Unknown);
        assert_eq!(ask(area(13.0, None)), PromiseStatus::Unknown);
    }

    #[test]
    fn hidden_bridges_and_solid_parts_have_no_roof() {
        let mut p = Plate::new();
        p.layer().fill("Bottom surface", OVER, 0.5);
        p.layer().walls().fill("Sparse infill", UNDER, 3.0);
        p.layer().fill("Internal Bridge", OVER, 0.5);
        let v = roof(&p.end(PLA_PETG));
        assert_eq!((v.status, v.places_checked), (PromiseStatus::Unknown, 0));
    }

    #[test]
    fn a_thick_bridge_still_rests_one_layer_down() {
        let g = bridge(petg_contact)
            .end(PLA_PETG)
            .replace(";TYPE:Bridge\n", ";TYPE:Bridge\n;HEIGHT:0.4\n");
        assert_eq!(roof(&g).status, PromiseStatus::Kept);
    }

    #[test]
    fn parts_printed_one_after_another_are_judged_by_height() {
        let first = bridge(petg_contact).end("");
        let second: String = bridge(petg_contact)
            .end(PLA_PETG)
            .lines()
            .map(|l| {
                // The second copy stands 60 mm to the right.
                l.split(' ')
                    .map(
                        |w| match w.strip_prefix('X').and_then(|n| n.parse::<f64>().ok()) {
                            Some(x) if l.starts_with("G1") => format!("X{:.3}", x + 60.0),
                            _ => w.to_string(),
                        },
                    )
                    .collect::<Vec<_>>()
                    .join(" ")
                    + "\n"
            })
            .collect();
        let v = roof(&(first + &second));
        assert_eq!((v.status, v.places_checked), (PromiseStatus::Kept, 2));
    }

    #[test]
    fn a_shifted_or_restored_machine_state_cannot_be_confirmed() {
        for line in ["SET_GCODE_OFFSET X=1", "RESTORE_GCODE_STATE NAME=a", "G20"] {
            let v = roof(&bridge(petg_contact).end(PLA_PETG).replacen(
                "M83",
                &format!("M83\n{line}"),
                1,
            ));
            assert_eq!(v.status, PromiseStatus::Unknown, "{line}");
        }
        let zero = bridge(petg_contact).end(PLA_PETG).replacen(
            "M83",
            "M83\nSET_GCODE_OFFSET X=0 Y=0 MOVE=1",
            1,
        );
        assert_eq!(roof(&zero).status, PromiseStatus::Kept);
    }

    /// A support standing on the part, with the given interface under its foot.
    fn standing(pitch: f64, label: &str, lift: usize) -> String {
        let mut p = Plate::new();
        p.layer().fill("Bottom surface", OVER, 0.5);
        for _ in 0..lift {
            p.layer().walls();
        }
        p.layer()
            .walls()
            .say("T1")
            .fill(label, UNDER, pitch)
            .say("T0");
        p.layer().walls().fill("Support", UNDER, 2.5);
        p.layer()
            .walls()
            .say("T1")
            .fill("Support interface", UNDER, 0.5)
            .say("T0");
        p.layer().fill("Bridge", OVER, 0.5);
        p.end(&format!("{PLA_PETG}; support_bottom_interface_spacing = {:.1}\n; support_interface_bottom_layers = 2\n; support_bottom_z_distance = 0.2\n", pitch - 0.5))
    }

    #[test]
    fn open_bottom_spacing_is_caught_even_with_no_height_gap() {
        let good = check(&standing(0.5, "Support interface", 0), JOINTS);
        assert_eq!(
            (good.status, good.places_checked),
            (PromiseStatus::Kept, 2),
            "{}",
            good.diagnosis
        );
        let v = check(&standing(1.0, "Support interface", 0), JOINTS);
        assert_eq!(v.status, PromiseStatus::Broken);
        let at = v.decided_by.unwrap();
        assert_eq!(
            (at.place.as_str(), at.z_gap_mm),
            ("support foot", Some(0.0))
        );
        assert!(
            (45.0..65.0).contains(&at.coverage_pct.unwrap()),
            "{:?}",
            at.coverage_pct
        );
        let fix = v.fix.unwrap();
        assert_eq!(
            (
                fix.setting.as_str(),
                fix.current.as_deref(),
                fix.suggested.as_str()
            ),
            ("support_bottom_interface_spacing", Some("0.5"), "0")
        );
        // The roof is still fine, so only this promise can see it.
        assert_eq!(
            roof(&standing(1.0, "Support interface", 0)).status,
            PromiseStatus::Kept
        );
    }

    #[test]
    fn a_skipped_bottom_interface_and_a_height_gap_are_caught() {
        let v = check(
            &standing(2.5, "Support", 0).replace("bottom_layers = 2", "bottom_layers = 0"),
            JOINTS,
        );
        assert_eq!(
            (v.status, v.fix.unwrap().setting.as_str()),
            (PromiseStatus::Broken, "support_interface_bottom_layers")
        );
        let v = check(&standing(0.5, "Support interface", 1), JOINTS);
        assert_eq!(
            (v.status, v.fix.unwrap().setting.as_str()),
            (PromiseStatus::Broken, "support_bottom_z_distance")
        );
        assert_eq!(v.decided_by.unwrap().z_gap_mm, Some(0.2));
    }

    #[test]
    fn a_head_change_for_one_speck_is_caught() {
        let speck = |p: &mut Plate| {
            p.fill("Support", UNDER, 2.5).say("T1").fill(
                "Support interface",
                [15.0, 14.0, 17.0, 15.0],
                0.5,
            );
            p.fill("Prime tower", [40.0, 40.0, 60.0, 45.0], 0.5)
                .say("T0");
        };
        let v = check(
            &bridge(speck).end(&format!("{PLA_PETG}; support_interface_min_area = 0.25\n")),
            DOTS,
        );
        assert_eq!((v.status, v.places_broken), (PromiseStatus::Broken, 1));
        assert_eq!((v.cost.swaps, v.cost.basis), (-2, CostBasis::Measured));
        assert!(
            v.cost.filament_mm3 < -19.0,
            "the tower plastic comes back too"
        );
        assert_eq!(v.fix.unwrap().setting, "support_blocker");
        assert_eq!(
            check(&bridge(petg_contact).end(PLA_PETG), DOTS).status,
            PromiseStatus::Kept
        );
        // The same speck in a visit that is needed anyway wastes nothing.
        let free = |p: &mut Plate| {
            p.say("T1")
                .fill("Support interface", [12.0, 10.0, 22.0, 14.0], 0.5)
                .fill("Support interface", [18.0, 17.0, 20.0, 18.0], 0.5)
                .say("T0");
        };
        assert_eq!(
            check(&bridge(free).end(PLA_PETG), DOTS).status,
            PromiseStatus::Kept
        );
        assert_eq!(
            check(&bridge(|_| ()).end(PLA_PETG), DOTS).status,
            PromiseStatus::Unknown
        );
    }

    #[test]
    fn a_clean_body_is_one_material_and_no_support_head() {
        let body = |heads: &[u8]| SurfacePromise::SingleMaterialCleanBody {
            exclude_support_heads: heads.to_vec(),
        };
        let clean = bridge(petg_contact);
        assert_eq!(
            check(&clean.end_copy(PLA_PETG), body(&[1])).status,
            PromiseStatus::Kept
        );
        let stray = |p: &mut Plate| {
            p.say("T1")
                .fill("Outer wall", [30.0, 10.0, 32.0, 12.0], 0.5)
                .say("T0");
        };
        let v = check(&bridge(stray).end(PLA_PETG), body(&[]));
        assert_eq!((v.status, v.cost.swaps), (PromiseStatus::Broken, -2));
        assert_eq!(v.decided_by.unwrap().head_index, Some(1));
        let two_pla = "; filament_type = PLA;PLA\n";
        assert_eq!(
            check(&bridge(stray).end(two_pla), body(&[])).status,
            PromiseStatus::Kept
        );
        assert_eq!(
            check(&bridge(stray).end(two_pla), body(&[1])).status,
            PromiseStatus::Broken
        );
        assert_eq!(
            check(&bridge(stray).end(""), body(&[])).status,
            PromiseStatus::Unknown
        );
        // One head is one material, even when nobody wrote its name down.
        assert_eq!(
            check(&bridge(|_| ()).end(""), body(&[])).status,
            PromiseStatus::Kept
        );
    }

    impl Plate {
        fn end_copy(&self, footer: &str) -> String {
            format!("{}{footer}", self.text)
        }
    }

    #[test]
    fn promises_with_unusable_numbers_are_unknown() {
        let g = bridge(petg_contact).end(PLA_PETG);
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            for p in [
                SurfacePromise::DissimilarInterfaceBeneath {
                    target: PromiseTarget::Everywhere,
                    expected_material: "PETG".into(),
                    forbidden_material: None,
                    min_coverage_fraction: bad,
                },
                SurfacePromise::NoUselessInterfaceDot {
                    min_contiguous_mm: bad,
                },
                SurfacePromise::BottomAndTopInterfaceSpacing {
                    max_z_gap_mm: bad,
                    min_fill_fraction: 0.8,
                },
            ] {
                assert_eq!(check(&g, p).status, PromiseStatus::Unknown);
            }
        }
    }

    #[test]
    fn percentages_never_round_up_to_a_limit() {
        assert_eq!((pct(7999, 10000), pct(1, 1), pct(0, 0)), (79.9, 100.0, 0.0));
    }

    #[test]
    fn json_is_escaped_and_never_holds_nan() {
        let j = Json::object()
            .text("a\"b", "x\n\\")
            .number("n", f64::NAN)
            .number("m", -0.0)
            .list("l", std::iter::empty())
            .end();
        assert_eq!(
            j,
            "{\"a\\\"b\":\"x\\u000a\\\\\",\"n\":null,\"m\":0,\"l\":[]}"
        );
        let r = evaluate_surface_promises(
            &bridge(petg_contact).end(PLA_PETG),
            &[wants_petg(PromiseTarget::Everywhere)],
            &SurfaceOptions::default(),
        );
        let j = r.to_json();
        assert!(
            j.contains("\"overall\":\"KEPT\"")
                && j.contains("\"schema\":\"drawplate.surface-promise/v1\"")
        );
    }
}
