//! Travel at the printed height around a head swap, where Orca should lift the nozzle first.
//!
//! Orca bugs leave this trace. The last purge can cross the finished top without a lift
//! (Snapmaker/OrcaSlicer#1149, seen in 2.3.4, 2.3.5 and 2.4.1 files). A new head can drop to the
//! printed height at its dock and only then cross the plate (#1168, and #1083 without a tower). The file proves
//! the missing lift. It does not prove contact, so both are advisories.

use super::super::motion::Move;

/// Shorter moves stay beside the tower.
const MIN_TRAVEL_MM: f64 = 5.0;
const SAME_Z_MM: f64 = 1e-6;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Unlifted {
    LeavingPart,
    FreshHead,
}

#[derive(Default)]
pub(in super::super) struct SwapTravel {
    in_change: bool,
    /// Height of the last printed path, unless that path belongs to a tool change.
    part_z: Option<f64>,
    lifted: bool,
    fresh_head: bool,
}

impl SwapTravel {
    pub(in super::super) fn change(&mut self, open: bool) {
        self.in_change = open;
    }

    pub(in super::super) fn new_head(&mut self) {
        self.fresh_head = true;
    }

    /// `to_xy` is true when the command names a new X or Y.
    pub(in super::super) fn step(&mut self, m: &Move, to_xy: bool, top_z: f64) -> Option<Unlifted> {
        // A first prime leaves the head at its dock, so the length of the next move is unknown.
        let from_dock = to_xy && !(m.prev_x_known && m.prev_y_known);
        let (dx, dy) = (m.nx - m.sx, m.ny - m.sy);
        // Nearly every line is this long on one axis alone, which saves the root.
        let prints = m.net_deposition_e > 1e-9;
        let long = prints && (dx.abs() > 1e-6 || dy.abs() > 1e-6);
        let xy = if from_dock || long {
            f64::INFINITY
        } else {
            dx.hypot(dy)
        };
        if prints && xy > 1e-6 {
            self.part_z = (!self.in_change).then_some(m.nz);
            self.lifted = false;
            self.fresh_head = false;
            return None;
        }
        self.lifted |= self.part_z.is_some_and(|z| m.nz > z + SAME_Z_MM);
        if m.raw_delta_e != 0.0 || xy <= 1e-3 {
            return None;
        }
        let fresh = std::mem::take(&mut self.fresh_head);
        if xy <= MIN_TRAVEL_MM {
            None
        } else if fresh && top_z > 0.0 && m.nz <= top_z + 0.01 {
            Some(Unlifted::FreshHead)
        } else if self.in_change
            && !from_dock
            && !self.lifted
            && self.part_z.is_some_and(|z| m.nz <= z + SAME_Z_MM)
        {
            Some(Unlifted::LeavingPart)
        } else {
            None
        }
    }
}
