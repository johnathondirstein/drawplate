//! Finish the Part: one head dies mid-print, the rest of the job is rewritten
//! for the heads that still work, and a separate checker decides whether the
//! rewritten file may be offered to the owner.
//!
//! * [`replanner`] writes the plan. Nothing trusts its output.
//! * [`path_matcher`] replays both files itself and proves or refuses the plan.
//!   It shares no G-code parser, stop-point logic or state machine with the
//!   planner. They do share the plain data types below, and from `profiles` the
//!   material table and the reader of a slicer's per-filament lists.
//! * [`honest_black_box`] reports what sparse printer readings can and cannot
//!   say about the print so far.
//! * [`harness`] runs the matrix, the planted errors and the gap study.
//!
//! **What "Proven" means:** the new G-code is equivalent to the remaining
//! original G-code under the checker's stated model. It says nothing about the
//! physical print: where the head really stopped, whether the part moved, or
//! how strong the seam is. This module never talks to a printer.

/// Uses threads, so it is left out of the browser build.
#[cfg(not(target_arch = "wasm32"))]
pub mod harness;
pub mod honest_black_box;
pub mod path_matcher;
pub mod replanner;

/// First line of every file this module writes. The rest of the part is already on the bed.
pub const FINISH_MARKER: &str = "; Drawplate: finish the part";

/// Where the print is confirmed to have reached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StopPoint {
    /// This many layers are completely printed.
    Layer(u32),
    /// This many source lines have completely executed.
    Line(usize),
    /// Every layer up to and including this height (mm) is completely printed.
    ZHeight(f64),
}

/// What is physically loaded in one head. Supplied by the owner or a readout,
/// never guessed from the plan.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadSpec {
    pub head: u8,
    pub material: String,
    pub color: String,
    pub nozzle_mm: f64,
    pub temp_min_c: f64,
    pub temp_max_c: f64,
    /// Temperature used when this spool replaces a different material.
    pub print_temp_c: f64,
    pub bed_min_c: f64,
    pub bed_max_c: f64,
}

/// One agreed head change. Materials are spelled out so that a material change
/// can never be implied by a bare head number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadSubstitution {
    pub from: u8,
    pub to: u8,
    pub from_material: String,
    pub to_material: String,
}

/// Everything the owner agreed may differ from the original file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedHeadMap {
    pub dead_head: u8,
    pub substitutions: Vec<HeadSubstitution>,
    /// The dead head's remaining work may be left out where nothing rests on it.
    pub may_drop_dead_head_work: bool,
}

/// Material changes the owner accepts. Empty means same material only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaterialRules {
    /// `(from, to)` material names that may replace each other.
    pub cross_material_pairs: Vec<(String, String)>,
    /// Printing a support interface in a different material can weld the
    /// support to the part, so it needs its own separate yes.
    pub allow_cross_material_support_interface: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BedLimits {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
    pub max_z: f64,
}

impl BedLimits {
    /// The printable box that full U1 slices in this repository declare.
    pub const U1: Self = Self {
        min_x: 0.5,
        max_x: 270.5,
        min_y: 1.0,
        max_y: 271.0,
        max_z: 270.05,
    };
}
