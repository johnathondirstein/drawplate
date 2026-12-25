#![forbid(unsafe_code)]

//! Everything the parts of the fit check hand to each other.
//!
//! Conventions, the same in every file here:
//! - Millimetres, in the plate coordinates of the G-code.
//! - Heads are 1 to 4. A line's head is 0 when the file never said which head prints it.
//! - `layer` is an index into [`Paths::layers`], so layer 0 is "the first layer" to a maker.
//! - `item` is an index into [`Model::items`]. One item is one printed object.
//! - Outlines run with material on their left, and every normal points into the air.

use serde::Serialize;
use std::{collections::VecDeque, ops::Range};

/// Distance between two samples along an outline.
pub(crate) const STEP: f64 = 0.15;
/// Lines kept for one plate, support and brim included. Past it the plate is not checked.
pub(crate) const MAX_LINES: usize = if cfg!(target_family = "wasm") {
    1_500_000
} else {
    6_000_000
};
/// Rows one rule may keep. Past it that rule reports that it could not finish.
pub(crate) const MAX_ROWS: usize = 500_000;

// ---------------------------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
pub struct FitOptions<'a> {
    /// The slicer's plate number, counted from 1.
    pub plate: Option<u32>,
    /// A project `.3mf` to compare with, instead of the model inside the sliced file.
    pub project: Option<&'a [u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FitMode {
    Model,
    /// No model was at hand, so only the rules that need none ran.
    PathsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FitCheckVerdict {
    Problem,
    NotChecked,
    Caution,
    Clear,
}

/// Listed worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Problem,
    Caution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FitCode {
    OpeningTight,
    ThinWallOverfilled,
    DetailLost,
    BrimInOpening,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FitKind {
    /// `OPENING_TIGHT`. Measured: mm lost over the full width.
    Narrowed,
    /// Also `BRIM_IN_OPENING` in an opening that is closed all round. Measured there: mm2.
    Closed,
    Hairline,
    /// `THIN_WALL_OVERFILLED`. Measured: plastic over room, a ratio.
    Wall,
    ShortBand,
    /// Measured: the share of the rim where plastic piles up.
    Corner,
    /// `DETAIL_LOST`. Measured: thickness of the missing piece in mm. Limit: the line width.
    Shape,
    Skin,
    OpeningWall,
    /// Measured: the lost share of the patch, or its lost mm2 when only a part is lost.
    Colour,
    /// `BRIM_IN_OPENING`. Measured: mm2 of brim.
    SideOpen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unit {
    Mm,
    Ratio,
    Mm2,
    Share,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitReport {
    pub schema: &'static str,
    pub plate: Option<u32>,
    pub mode: FitMode,
    pub verdict: FitCheckVerdict,
    pub line_width_mm: f64,
    /// Flow setting per filament, as the file gives it.
    pub flow_ratio: Vec<f64>,
    /// Every finding, worst first.
    pub findings: Vec<FitFinding>,
    /// Things in this file that were skipped. Not empty means the file was not fully checked.
    pub not_checked: Vec<NotChecked>,
    /// Looked at and judged too small to report. Does not change the exit code.
    pub skipped_small: Vec<NotChecked>,
    /// What this method never looks at, on any file.
    pub scope: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitFinding {
    pub code: FitCode,
    pub kind: FitKind,
    pub severity: Severity,
    /// A real spot, never an average.
    pub x_mm: f64,
    pub y_mm: f64,
    pub z_from_mm: f64,
    pub z_to_mm: f64,
    /// 1 to 4.
    pub head: Option<u8>,
    pub measured: f64,
    pub limit: f64,
    pub unit: Unit,
    pub places: usize,
    pub opening: Option<String>,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotChecked {
    pub what: String,
    pub why: String,
    pub count: usize,
    pub x_mm: Option<f64>,
    pub y_mm: Option<f64>,
    pub z_mm: Option<f64>,
}

impl NotChecked {
    pub(crate) fn new(what: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            why: why.into(),
            count: 1,
            x_mm: None,
            y_mm: None,
            z_mm: None,
        }
    }

    /// Sets how many spots this stands for and where the worst one is.
    pub(crate) fn at(mut self, count: usize, [x, y, z]: [f64; 3]) -> Self {
        self.count = count;
        (self.x_mm, self.y_mm, self.z_mm) = (Some(x), Some(y), Some(z));
        self
    }
}

impl FitReport {
    /// 0 checked and no problem, 1 problem, 2 something in this file was not checked.
    pub fn exit_code(&self) -> u8 {
        match self.verdict {
            FitCheckVerdict::Problem => 1,
            FitCheckVerdict::NotChecked => 2,
            FitCheckVerdict::Caution | FitCheckVerdict::Clear => 0,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------------------------

/// Where the settings of the sliced file come from.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SettingsSource<'a> {
    /// `project_settings.config` of the *sliced* archive. Never of a separate project, which may
    /// have been changed since. It wins over the G-code footer, because a command-line slice
    /// writes only the first of several filament values there (Snapmaker/OrcaSlicer#1068).
    pub project: Option<&'a str>,
    /// `model_settings.config`: objects can override fuzzy skin, compensation, raft and so on.
    pub objects: Option<&'a str>,
    /// The plate checked, counted from 1.
    pub plate: Option<u32>,
}

/// What the file was sliced with. A setting that one object on the plate overrides holds the
/// value that makes this check more careful: `fuzzy_skin` is true when any object has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Settings {
    pub nozzle_mm: Vec<f64>,
    /// `None` when the file does not say.
    pub arachne: Option<bool>,
    /// Per filament, in slicer order. Read it through [`Settings::flow`].
    pub flow_ratio: Vec<f64>,
    pub filament_diameter: Vec<f64>,
    pub min_bead_width_mm: Option<f64>,
    pub hole_compensation: f64,
    pub contour_compensation: f64,
    pub elephant_foot: f64,
    pub elephant_foot_layers: usize,
    pub spiral: bool,
    pub raft_layers: usize,
    pub fuzzy_skin: bool,
    /// `#RRGGBB` per filament. Empty text where the file gives none.
    pub colours: Vec<String>,
    /// Settings this check needs and could not find, such as the flow ratio.
    pub notes: Vec<NotChecked>,
}

impl Settings {
    /// Flow ratio of a head, 1 to 4. A single value stands for every filament.
    pub fn flow(&self, head: u8) -> f64 {
        per_head(&self.flow_ratio, head).unwrap_or(1.0)
    }

    pub fn diameter(&self, head: u8) -> f64 {
        per_head(&self.filament_diameter, head).unwrap_or(1.75)
    }
}

fn per_head(values: &[f64], head: u8) -> Option<f64> {
    values
        .get(usize::from(head.max(1)) - 1)
        .or(values.first())
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Outer,
    Overhang,
    Inner,
    Fill,
    Brim,
    Support,
    /// No label since the last layer or head change. Counts as plastic, but no overfill,
    /// narrowing or brim finding may rest on it.
    Unknown,
}

/// One straight piece of commanded plastic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    pub a: [f32; 2],
    pub b: [f32; 2],
    /// Width of a solid block with the same plastic, for amounts.
    pub v: f32,
    /// Width of the rounded line, for edges.
    pub w: f32,
    pub kind: LineKind,
    pub head: u8,
}

/// A layer that holds part plastic.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layer {
    pub top: f64,
    pub h: f64,
    /// Into [`Paths::lines`].
    pub lines: Range<usize>,
    /// Into [`Paths::support`]: the support lines whose height falls inside this layer.
    pub support: Range<usize>,
}

impl Layer {
    /// The height the model is cut at.
    pub fn cut(&self) -> f64 {
        self.top - self.h / 2.0
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Paths {
    /// Rising, every top once.
    pub layers: Vec<Layer>,
    /// Part plastic only, `Unknown` included. Never brim, skirt, support or tower.
    pub lines: Vec<Line>,
    /// First-layer brim.
    pub brim: Vec<Line>,
    pub support: Vec<Line>,
    /// Median labelled width of the outer walls.
    pub lw: f64,
    pub notes: Vec<NotChecked>,
    /// Why nothing on this plate can be checked: no line labels, no part lines, or too many.
    pub stop: Option<NotChecked>,
}

// ---------------------------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------------------------

/// One solid mesh, on the plate, facing outward, its item standing on z = 0.
#[derive(Debug, Clone, Default)]
pub(crate) struct Body {
    pub item: usize,
    pub head: u8,
    pub verts: Vec<[f64; 3]>,
    pub tris: Vec<[u32; 3]>,
    /// Per triangle: 0 the body's own head, 1 to 4 a painted head, 255 see `split`.
    pub paint: Vec<u8>,
    /// Raw paint strings by triangle number. A string counts corners in the file's order.
    pub split: Vec<(u32, Box<str>)>,
    /// Corners 1 and 2 of every triangle are swapped against the file's order. Undo that before
    /// unfolding a string in `split`.
    pub swapped: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Item {
    pub name: String,
    /// A negative volume cuts it. Its real surface is not known here, so only brim is checked.
    pub cut: bool,
}

/// What stands on the plate.
#[derive(Debug, Clone, Default)]
pub(crate) struct Model {
    pub bodies: Vec<Body>,
    pub items: Vec<Item>,
    pub notes: Vec<NotChecked>,
}

/// A connected area of the surface that one head should print, unpainted areas included.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Patch {
    pub head: u8,
    pub area: f64,
    /// Longer and shorter side of the smallest box around it, seen face on.
    pub size: [f64; 2],
    pub item: u16,
    /// A spot on it.
    pub at: [f64; 3],
    /// Under `lw^2` and within `2 * lw` of a bigger patch of its own head: it smooths an edge.
    pub crumb: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaintSample {
    pub p: [f32; 3],
    /// The layer that should draw this spot.
    pub layer: u32,
    pub patch: u32,
    pub head: u8,
    /// mm2 this sample stands for.
    pub area: f32,
}

// ---------------------------------------------------------------------------------------------
// One cut through the model
// ---------------------------------------------------------------------------------------------

/// Where a ray meets an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hit {
    pub dist: f64,
    /// Outward normal of the edge.
    pub n: [f64; 2],
    pub item: u16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sample {
    pub p: [f64; 2],
    pub n: [f64; 2],
    pub item: u16,
    /// Into [`Slice::chains`].
    pub chain: u32,
}

/// An outline with the walls between overlapping bodies left out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chain {
    pub item: u16,
    /// Into [`Slice::samples`], in order along the outline and [`STEP`] apart.
    pub samples: Range<usize>,
    /// Signed: negative for a hole. Only means something when `closed`.
    pub area: f64,
    pub closed: bool,
    /// Into the finished track list. Holes only.
    pub track: Option<u32>,
}

impl Chain {
    pub fn is_hole(&self) -> bool {
        self.closed && self.area < 0.0
    }
}

#[derive(Debug, Default)]
pub(crate) struct Slice {
    pub edges: super::index::EdgeIndex,
    pub samples: Vec<Sample>,
    pub chains: Vec<Chain>,
    /// Items whose surface is torn at this height. They have no samples here.
    pub unsound: Vec<u16>,
}

/// One closed opening, followed up through the layers.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Track {
    pub item: u16,
    pub first: u32,
    pub last: u32,
    /// Bottom of the first layer and top of the last.
    pub z: [f64; 2],
    pub at: [f64; 2],
    /// Longer and shorter side of the smallest box around it, at mid height.
    pub size: [f64; 2],
    pub area: f64,
    /// Size first, such as "4.2 mm cross-shaped socket".
    pub name: String,
}

impl Track {
    pub fn depth(&self) -> f64 {
        self.z[1] - self.z[0]
    }
}

/// How well the paths follow one item.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct LineUp {
    pub item: u16,
    /// How far the model sits from the paths.
    pub shift: [f64; 2],
    /// Median distance left after the shift and both offsets.
    pub error: f64,
    /// Samples close enough to a line to use, over all of them.
    pub share: f64,
    pub thick_samples: usize,
    /// Gap between outline and line edge on outer outlines and on holes. `None` without samples.
    pub c_outer: Option<f64>,
    pub c_hole: Option<f64>,
    /// Heights between two of its printed layers where the model has material and the item has
    /// no lines: it has layers of its own. Empty layers up to its top are a loss, not this.
    pub skipped: Option<[f64; 2]>,
}

impl LineUp {
    /// `Err` says why this item cannot be compared with these paths.
    pub fn agrees(&self) -> Result<(), String> {
        let shift = self.shift[0].hypot(self.shift[1]);
        // Written so that a value that is not a number never agrees.
        if shift <= 0.02 && self.error <= 0.03 && self.share >= 0.50 {
            return Ok(());
        }
        Err(if shift > 0.02 {
            format!(
                "the model and the paths are {shift:.2} mm apart, so they may be from different versions."
            )
        } else {
            "the paths do not follow the shape of this model, so they may be from different versions."
                .to_owned()
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------------------------

/// A suspicious spot, before spots are joined into findings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Row {
    pub p: [f32; 2],
    /// The other face: across the gap, or through the wall.
    pub far: [f32; 2],
    pub layer: u32,
    /// Width of the gap or thickness of the wall.
    pub size: f32,
    /// mm lost, or mm of plastic laid.
    pub amount: f32,
    /// Distance from the outline to the nearest line's edge.
    pub gap: f32,
    /// Height over which the near face and the far face are straight.
    pub near_mm: f32,
    pub far_mm: f32,
    pub track: Option<u32>,
    pub item: u16,
    pub hole: bool,
}

/// One item, with what the first sweep found out about it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ItemState {
    pub name: String,
    pub cut: bool,
    pub line_up: Option<LineUp>,
    /// Its paths line up, so findings on it may be raised.
    pub checked: bool,
}

/// What stays the same for the whole plate. Tracks are complete from the first layer on.
pub(crate) struct Job<'a> {
    pub paths: &'a Paths,
    pub settings: &'a Settings,
    pub items: &'a [ItemState],
    pub tracks: &'a [Track],
    pub patches: &'a [Patch],
}

/// The cuts around the current layer.
#[derive(Debug, Default)]
pub(crate) struct Window {
    pub(super) first: usize,
    pub(super) slices: VecDeque<Slice>,
}

impl Window {
    /// `None` outside the window. Layers below the current one keep `edges` and `unsound` only.
    pub fn get(&self, layer: usize) -> Option<&Slice> {
        self.slices.get(layer.checked_sub(self.first)?)
    }

    /// The layers at hand: up to 6 mm each way, but never over 32 layers.
    pub fn layers(&self) -> Range<usize> {
        self.first..self.first + self.slices.len()
    }
}

/// One layer, given to every rule from the bottom up. The layers around it are at hand too, so a
/// rule can settle how straight or how deep a spot is right away.
pub(crate) struct LayerView<'a> {
    pub job: &'a Job<'a>,
    pub index: usize,
    pub layer: &'a Layer,
    pub slice: &'a Slice,
    pub window: &'a Window,
    pub lines: &'a super::index::LineIndex<'a>,
    pub below: Option<&'a super::index::LineIndex<'a>>,
    pub support: &'a super::index::LineIndex<'a>,
    /// The paint samples this layer should draw.
    pub paint: &'a [PaintSample],
}

impl<'a> LayerView<'a> {
    /// The item lines up with its paths and its surface is whole at this height.
    pub fn checks(&self, item: u16) -> bool {
        self.job
            .items
            .get(usize::from(item))
            .is_some_and(|i| i.checked)
            && !self.slice.unsound.contains(&item)
    }

    /// The same, for everything but brim. A negative volume takes away walls and paint that the
    /// meshes still show, so nothing on such an item can be called lost or tight.
    pub fn checks_shape(&self, item: u16) -> bool {
        self.checks(item) && !self.job.items[usize::from(item)].cut
    }

    /// The outline samples a finding may rest on, each with its number in `slice.samples`.
    pub fn samples(&self) -> impl Iterator<Item = (usize, &'a Sample)> + '_ {
        self.slice
            .samples
            .iter()
            .enumerate()
            .filter(|(_, s)| self.checks_shape(s.item))
    }
}

/// A finding with the opening it belongs to, so a later rule can see what was already said.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub track: Option<u32>,
    pub item: u16,
    pub finding: FitFinding,
}

#[derive(Debug, Default)]
pub(crate) struct Out {
    pub findings: Vec<Found>,
    pub not_checked: Vec<NotChecked>,
    pub skipped_small: Vec<NotChecked>,
}

#[cfg(test)]
impl Out {
    pub fn has_problem(&self, track: u32) -> bool {
        self.findings
            .iter()
            .any(|f| f.track == Some(track) && f.finding.severity == Severity::Problem)
    }
}

pub(crate) trait Rule {
    /// Called once per layer, bottom up, layer 0 included.
    fn layer(&mut self, at: &LayerView<'_>);
    /// Called once, in the order `mod.rs` lists the rules. The corner rule comes after the rules
    /// it gives way to.
    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out);
}
