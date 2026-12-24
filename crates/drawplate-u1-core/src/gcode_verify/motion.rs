use super::*;

/// How far past the back edge the prime tower may reach. Stock Snapmaker Orca slices with four heads
/// put their tower up to 1.93 mm past Y 271. Every other side, and everything that is not the tower,
/// keeps the plain limit.
pub(super) const TOWER_EDGE_SLACK_MM: f64 = 2.5;

#[derive(Clone, Copy)]
pub(super) struct Move {
    pub(super) is_arc: bool,
    pub(super) prev_x_known: bool,
    pub(super) prev_y_known: bool,
    pub(super) prev_z_known: bool,
    pub(super) prev_pos_z_hi_delta: f64,
    pub(super) nx: f64,
    pub(super) ny: f64,
    pub(super) nz: f64,
    pub(super) sx: f64,
    pub(super) sy: f64,
    pub(super) sz: f64,
    pub(super) raw_delta_e: f64,
    pub(super) net_deposition_e: f64,
    pub(super) repaid_debt: f64,
}

#[derive(Default)]
pub(super) struct Path {
    pub(super) dist: f64,
    pub(super) seg_min_x: f64,
    pub(super) seg_max_x: f64,
    pub(super) seg_min_y: f64,
    pub(super) seg_max_y: f64,
    pub(super) seg_min_z: f64,
    pub(super) seg_max_z: f64,
    pub(super) arc_points: Vec<[f64; 3]>,
    pub(super) arc_points_hi: Vec<[f64; 3]>,
    pub(super) arc_klipper_chords: Vec<[f64; 3]>,
    pub(super) arc_klipper_chords_hi: Vec<[f64; 3]>,
    /// Curve length of an arc so short that the U1 drives it as one straight chord.
    pub(super) one_chord_arc_mm: Option<f64>,
}

impl Replay {
    pub(super) fn motion(
        &mut self,
        cmd: &str,
        words: &MoveWords,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        self.lane = None;
        let findings = self.violations.total + self.advisories.total;
        let is_arc = cmd == "G2" || cmd == "G3";
        let [x_word, y_word, z_word, e_word, f_word] =
            ['X', 'Y', 'Z', 'E', 'F'].map(|k| words.get(k));
        if let Some(f) = f_word {
            if f <= 0.0 {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_FEEDRATE",
                    format!("Non-positive feedrate F{}.", f),
                );
            } else {
                self.feed_mm_min = f;
                self.feed_rounding = if words.f_has_point { 0.0 } else { 0.5 };
                self.feed_from_tower = self.in_tower || self.tower_block;
            }
        }

        let prev_x_known = self.pos_x_known;
        let prev_y_known = self.pos_y_known;
        let prev_z_known = self.pos_z_known;

        // Target physical coordinates per Klipper `gcode_move.py:120-128`.
        // In G91 relative mode, moving along an unreferenced axis leaves that axis unreferenced
        // and cannot be cleared safely (emit UNKNOWN_ORIGIN_MOTION).
        let nx = match x_word {
            Some(v) => {
                if self.abs_xyz {
                    self.pos_x_known = true;
                    v + self.base_x
                } else {
                    if !prev_x_known && v.abs() > 1e-9 {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "UNKNOWN_ORIGIN_MOTION",
                            format!(
                                "T{} commands relative G91 X{:.3} move from unreferenced post-home X origin.",
                                self.active_phys_tool, v
                            ),
                        );
                    }
                    self.last_x + v
                }
            }
            None => self.last_x,
        };
        let ny = match y_word {
            Some(v) => {
                if self.abs_xyz {
                    self.pos_y_known = true;
                    v + self.base_y
                } else {
                    if !prev_y_known && v.abs() > 1e-9 {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "UNKNOWN_ORIGIN_MOTION",
                            format!(
                                "T{} commands relative G91 Y{:.3} move from unreferenced post-home Y origin.",
                                self.active_phys_tool, v
                            ),
                        );
                    }
                    self.last_y + v
                }
            }
            None => self.last_y,
        };
        let prev_pos_z_hi_delta = self.pos_z_hi_delta;
        let nz = match z_word {
            Some(v) => {
                if self.abs_xyz {
                    self.pos_z_known = true;
                    self.pos_z_hi_delta = self.base_z_hi_delta;
                    v + self.base_z
                } else {
                    if !prev_z_known && v.abs() > 1e-9 {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "UNKNOWN_ORIGIN_MOTION",
                            format!(
                                "T{} commands relative G91 Z{:.3} move from unreferenced post-home Z origin.",
                                self.active_phys_tool, v
                            ),
                        );
                    }
                    self.last_z + v
                }
            }
            None => self.last_z,
        };
        let sx = if prev_x_known { self.last_x } else { nx };
        let sy = if prev_y_known { self.last_y } else { ny };
        let sz = if prev_z_known { self.last_z } else { nz };
        let moves_xy_or_arc = x_word.is_some()
            || y_word.is_some()
            || (is_arc
                && (words.has('I') || words.has('J') || words.has('K')));

        // Klipper `gcode_move.py:129-138`: `not abs_xyz || not abs_e` => RELATIVE extrusion!
        let raw_delta_e = match e_word {
            Some(v) => {
                let (delta, position) = self.filament_step(v);
                self.last_e[self.active_phys_tool] = position;
                delta
            }
            None => 0.0,
        };

        // Unified retract-debt accounting so moving unretractions do not inflate deposition
        let (net_deposition_e, repaid_debt) = self.settle_filament(raw_delta_e);
        let before_first_layer = self.current_layer == 0 && self.stats_layer.unwrap_or(0) == 0;
        if before_first_layer && (nx - sx).hypot(ny - sy) > 1e-5 {
            self.start_repaid_mm += repaid_debt;
            self.pushed_mm[self.active_logical_tool] += repaid_debt;
        }

        let movement = Move {
            is_arc,
            prev_x_known,
            prev_y_known,
            prev_z_known,
            prev_pos_z_hi_delta,
            nx,
            ny,
            nz,
            sx,
            sy,
            sz,
            raw_delta_e,
            net_deposition_e,
            repaid_debt,
        };
        let path = if is_arc {
            self.trace_arc(cmd == "G2", words, movement, line_no)
        } else {
            let (dx, dy, dz) = (nx - self.last_x, ny - self.last_y, nz - self.last_z);
            Path {
                dist: (dx * dx + dy * dy + dz * dz).sqrt(),
                seg_min_x: sx.min(nx),
                seg_max_x: sx.max(nx),
                seg_min_y: sy.min(ny),
                seg_max_y: sy.max(ny),
                seg_min_z: sz.min(nz),
                seg_max_z: sz.max(nz),
                ..Path::default()
            }
        };
        let speed = self.feed_mm_min / 60.0 * self.speed_factor;
        if is_arc {
            // The firmware drives straight chords, which are shorter than the curve.
            let chords: f64 = path
                .arc_klipper_chords
                .windows(2)
                .map(|w| {
                    (0..3)
                        .map(|i| (w[1][i] - w[0][i]).powi(2))
                        .sum::<f64>()
                        .sqrt()
                })
                .sum();
            self.heat.arc(chords, speed);
        } else {
            self.heat
                .line([nx - sx, ny - sy, nz - sz], raw_delta_e, speed);
        }
        if let Some(kind) = self
            .swap_travel
            .step(&movement, moves_xy_or_arc, self.max_deposited_z)
        {
            let head = self.active_phys_tool + 1;
            push_violation(
                &mut self.advisories,
                line_no,
                "SWAP_TRAVEL_NOT_LIFTED",
                match kind {
                    replay::lift::Unlifted::LeavingPart => format!(
                        "Head {head} leaves the part for the prime tower at Z={nz:.2} mm, the height it just printed, without lifting first. It can scratch the top. Check this travel in Orca's preview."
                    ),
                    replay::lift::Unlifted::FreshHead => format!(
                        "Head {head} drops to Z={nz:.2} mm, at or below the printed height, before it crosses the plate from its dock. It can brush the part. Check this travel in Orca's preview."
                    ),
                },
            );
        }
        let Path {
            seg_min_x,
            seg_max_x,
            seg_min_y,
            seg_max_y,
            seg_min_z,
            seg_max_z,
            ..
        } = path;
        if self.max_deposited_z > MIN_OCCUPIED_Z_MM
            && moves_xy_or_arc
            && ((!prev_x_known || !prev_y_known)
                && (!self.pos_z_known
                    || seg_min_z + TRAVEL_CLEARANCE_TOLERANCE_MM + FLOAT_BOUNDARY_EPS_MM
                        < self.max_deposited_z)
                || !self.pos_z_known)
        {
            push_violation(
                &mut self.violations,
                line_no,
                "TRAVEL_THROUGH_DEPOSITED_PART",
                format!(
                    "T{} moves XY/arc with unreferenced origin (x_known={}, y_known={}, z_known={}) while deposited height is {:.2} mm.",
                    self.active_phys_tool,
                    prev_x_known,
                    prev_y_known,
                    self.pos_z_known,
                    self.max_deposited_z
                ),
            );
        }
        if net_deposition_e > 1e-9
            && ((!prev_x_known && x_word.is_some())
                || (!prev_y_known && y_word.is_some())
                || !self.pos_z_known)
        {
            push_violation(
                &mut self.violations,
                line_no,
                "UNKNOWN_ORIGIN_MOTION",
                format!(
                    "T{} extrudes filament while start/Z position is unreferenced (prev_x_known={}, prev_y_known={}, z_known={}).",
                    self.active_phys_tool, prev_x_known, prev_y_known, self.pos_z_known
                ),
            );
        }

        // Check qualified bed envelope on EVERY motion with known coordinates
        if self.pos_x_known
            && (seg_min_x < policy.bed_min_x - 0.01 || seg_max_x > policy.bed_max_x + 0.01)
        {
            push_violation(
                &mut self.violations,
                line_no,
                "OUT_OF_ENVELOPE",
                format!(
                    "T{} moves X in [{:.2}..{:.2}] outside U1 qualified bounds [{:.2}..{:.2}].",
                    self.active_phys_tool, seg_min_x, seg_max_x, policy.bed_min_x, policy.bed_max_x
                ),
            );
        }
        let outside_y = self.pos_y_known
            && (seg_min_y < policy.bed_min_y - 0.01 || seg_max_y > policy.bed_max_y + 0.01);
        let past_back = seg_max_y - policy.bed_max_y;
        let within_slack =
            seg_min_y >= policy.bed_min_y - 0.01 && past_back <= TOWER_EDGE_SLACK_MM;
        // The head has to come back from there without printing, and may not go further out.
        let leaves_tower =
            self.tower_past_edge.is_some() && net_deposition_e <= 1e-9 && seg_max_y <= sy + 1e-6;
        if outside_y && within_slack && (self.in_tower || self.tower_block) {
            flow::keep_peak(&mut self.tower_past_edge, line_no, past_back);
        } else if outside_y && !(within_slack && leaves_tower) {
            push_violation(
                &mut self.violations,
                line_no,
                "OUT_OF_ENVELOPE",
                format!(
                    "T{} moves Y in [{:.2}..{:.2}] outside U1 qualified bounds [{:.2}..{:.2}].",
                    self.active_phys_tool, seg_min_y, seg_max_y, policy.bed_min_y, policy.bed_max_y
                ),
            );
        }
        let seg_max_z_hi = (seg_max_z + self.pos_z_hi_delta).max(if prev_z_known {
            self.last_z + prev_pos_z_hi_delta
        } else {
            seg_max_z + self.pos_z_hi_delta
        });
        if self.pos_z_known
            && (seg_min_z < policy.bed_min_z - 0.01 || seg_max_z_hi > policy.bed_max_z + 0.01)
        {
            push_violation(
                &mut self.violations,
                line_no,
                "OUT_OF_ENVELOPE",
                format!(
                    "T{} moves Z in [{:.2}..{:.2}] outside U1 qualified bounds [{:.2}..{:.2}].",
                    self.active_phys_tool,
                    seg_min_z,
                    seg_max_z_hi,
                    policy.bed_min_z,
                    policy.bed_max_z
                ),
            );
        }

        self.flow(&movement, &path, words, line_no, policy);
        // Never use a previous modal F to replace an invalid explicit word.
        if f_word.is_some_and(|f| f <= 0.0) {
            self.last_move_flow_cap_mm3_s = 0.0;
        }
        self.last_x = nx;
        self.last_y = ny;
        self.last_z = nz;
        let no_finding = self.violations.total + self.advisories.total == findings;
        self.open_lane(&movement, no_finding, policy);
    }

    /// How far an E word moves the active head's filament, and where that leaves it.
    #[inline(always)]
    pub(super) fn filament_step(&self, e_word: f64) -> (f64, f64) {
        let scaled = e_word * self.extrude_factor;
        let last = self.last_e[self.active_phys_tool];
        if !self.abs_xyz || !self.abs_e {
            (scaled, last + scaled)
        } else {
            let target = scaled + self.base_e[self.active_phys_tool];
            (target - last, target)
        }
    }
}
