use super::*;

// Orca's split wipe can leave 1.5 - 1.4999499999999997 mm after repayment.
// Allow two units of roundoff at 1 mm, without rounding any measured amount.
const STATIONARY_DUST_LIMIT_MM: f64 = 0.00005 + 2.0 * f64::EPSILON;
/// Each printed E word can be off by half its last digit. A wipe on a curve pulls back in twenty or
/// more words, all rounded the same way: 1.49994 back, 1.5 forward.
const HALF_E_DIGIT_MM: f64 = 0.000005;
/// Slicers print E to 5 decimals, so a pull-back written in pieces can miss its repayment by one
/// last digit: 0.19999 back, 0.2 forward. The spare covers float roundoff at large absolute E.
const LAST_E_DIGIT_MM: f64 = 0.00001 + 1e-9;
/// Larger rounding leftovers one head may collect in one place before they count as plastic.
const DUST_PER_PLACE_MM: f64 = 0.05;
/// A leftover is rounding only next to a pull-back at least this many times larger.
const DUST_TO_REPAID: f64 = 1000.0;

/// Slicers round line widths and lengths, so a move can land a little over the limit it was sliced
/// for. The most in 51 public slices was 2.6%. Soft filament gets no such margin.
const ROUNDING_MARGIN: f64 = 1.03;
/// Longest step down to the start of a scarf seam, and longest line without filament, in nozzle widths.
const SCARF_STEP_NOZZLES: f64 = 2.0;
/// Plastic this close to the bed is held at bed temperature.
pub(super) const NEAR_BED_MM: f64 = 1.0;

/// Half of the last E digit the slicer printed. Orca writes 4 decimals on the prime tower. Elsewhere
/// it writes 5 and drops trailing zeros, so 4 digits there still mean 5.
fn printed_e_rounding(decimals: usize, on_tower: bool) -> f64 {
    if on_tower && decimals == 4 {
        5e-5
    } else {
        5e-6
    }
}

/// How much longer than its printed X and Y a line can really be. A printed coordinate is off by at
/// most half its third decimal, at both ends and on both axes. On the prime tower Orca's coordinates
/// can be off by that twice: fitted to even arcs, the corner points of 4 in 305 sliced files sit up to
/// 0.0015 mm out, on one axis, with steps up to 0.0019 mm short. The other files stay near 0.0007 mm.
/// That is what rounding once, moving the tower into place and rounding again gives.
/// The slack counts on every step, so a line cut into tiny pieces would collect it over and over. The
/// second rounding therefore needs a step of at least `TWICE_ROUNDED_STEP_MM`, where it is 1.4% or less.
fn printed_xy_slack_mm(on_tower: bool, length_mm: f64) -> f64 {
    let roundings = if on_tower && length_mm >= TWICE_ROUNDED_STEP_MM {
        2.0
    } else {
        1.0
    };
    roundings * std::f64::consts::SQRT_2 * 0.001
}

/// Shortest prime tower step whose position counts as rounded twice.
const TWICE_ROUNDED_STEP_MM: f64 = 0.1;

/// Keep the first line and the highest value.
pub(super) fn keep_peak(slot: &mut Option<(usize, f64)>, line: usize, value: f64) {
    let (_, peak) = slot.get_or_insert((line, value));
    *peak = peak.max(value);
}

impl HeadVerifySummary {
    /// Keep only the first model deposit.
    pub(super) fn note_first_model(&mut self, line: usize, layer: usize, z_mm: f64) {
        if self.first_model_deposition_line.is_none() {
            self.first_model_deposition_line = Some(line);
            self.first_model_deposition_layer = Some(layer);
            self.first_model_deposition_z_mm = Some(z_mm);
        }
    }
}

impl Replay {
    /// Net the filament of one E move against what the active head has pulled back. Returns what is
    /// pushed out and what was only given back.
    pub(super) fn settle_filament(&mut self, raw_delta_e: f64) -> (f64, f64) {
        let head = self.active_phys_tool;
        if raw_delta_e.abs() > 1e-9 {
            if self.retract_debt_mm[head] <= 0.0 {
                self.retract_words[head] = 0;
            }
            self.retract_words[head] = self.retract_words[head].saturating_add(1);
        }
        account_retract_debt(&mut self.retract_debt_mm, head, raw_delta_e)
    }

    /// True when `leftover` is only what printed digits leave after a pull-back is repaid.
    pub(super) fn is_repayment_rounding(&mut self, leftover: f64, repaid: f64) -> bool {
        let words = f64::from(self.retract_words[self.active_phys_tool]);
        let most = (words * HALF_E_DIGIT_MM + 1e-9).max(STATIONARY_DUST_LIMIT_MM);
        if leftover > most || repaid < leftover * DUST_TO_REPAID {
            return false;
        }
        if leftover <= LAST_E_DIGIT_MM {
            return true;
        }
        let here = &mut self.stationary_forgiven_dust_mm[self.active_phys_tool];
        let fits = *here + leftover <= DUST_PER_PLACE_MM;
        if fits {
            *here += leftover;
        }
        fits
    }

    /// True when `leftover` is the extra the file's own `retract_restart_extra` adds as it undoes a
    /// real pull-back. An extra larger than the pull-back it follows is a push, whatever the file says.
    /// What is let through is added up, and `check_filament_amount` limits the sum.
    fn is_declared_restart_extra(&mut self, leftover: f64, repaid: f64) -> bool {
        let declared = self.declared.restart_extra_mm[self.active_logical_tool];
        let fits = declared > 0.0 && leftover <= declared + LAST_E_DIGIT_MM && leftover <= repaid;
        if fits {
            self.restart_extra_pushed_mm[self.active_logical_tool] += leftover;
        }
        fits
    }

    /// How far below the printed top a travel may pass. A scarf seam starts one layer low, so Orca
    /// steps down beside the last line just before the ramp. The ramp itself gets the same room in
    /// `extrude_hits_local_deposited`. In 15 sliced files that step was at most 0.76 mm long. The
    /// first piece of the ramp can be so thin that Orca writes it as `E0`. It is a line all the same.
    fn travel_clearance(&self, m: &Move, words: &MoveWords, nozzle_mm: f64) -> f64 {
        let along = (m.nx - m.sx).hypot(m.ny - m.sy);
        let empty_line = m.raw_delta_e == 0.0 && words.has('E');
        if (m.nz < m.sz || empty_line) && along > 1e-3 && along <= SCARF_STEP_NOZZLES * nozzle_mm {
            TRAVEL_CLEARANCE_TOLERANCE_MM.max(self.layer_height + 0.02)
        } else {
            TRAVEL_CLEARANCE_TOLERANCE_MM
        }
    }

    pub(super) fn flow(
        &mut self,
        movement: &Move,
        path: &Path,
        words: &MoveWords,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        let Move {
            is_arc,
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
            ..
        } = *movement;
        let feature = self.deposited_feature();
        let Path {
            dist,
            ref arc_points,
            ref arc_points_hi,
            ref arc_klipper_chords,
            ref arc_klipper_chords_hi,
            ..
        } = *path;
        if self.spatial == Spatial::Heights {
            // At 0..280 mm the worst f32 rounding is < 0.000016 mm. Both
            // tests add FLOAT_BOUNDARY_EPS_MM = 0.00003 mm. The candidate
            // therefore remains conservative even before the extra tolerance.
            // Arc overlays stay at one height. Every chord is checked, including
            // the alternate conditional macro path. No helical approximation.
            const { assert!(FLOAT_BOUNDARY_EPS_MM > 1.0 / 65536.0) };
            let clearance = TRAVEL_CLEARANCE_TOLERANCE_MM.min(self.layer_height + 0.02);
            let clear = |z| (0.0..=280.0).contains(&z) && self.max_deposited_z <= z + clearance;
            if !clear(sz)
                || !clear(nz)
                || !clear(path.seg_min_z)
                || !(0.0..=280.0).contains(&self.max_deposited_z)
                || self.max_deposited_z > path.seg_min_z + NOZZLE_PROTRUSION
                || (is_arc
                    && [
                        arc_points,
                        arc_klipper_chords,
                        arc_points_hi,
                        arc_klipper_chords_hi,
                    ]
                    .into_iter()
                    .any(|points| points.iter().any(|p| !clear(p[2]))))
            {
                self.spatial = Spatial::Retry;
                return;
            }
        }
        let move_viol_start = self.violations.total;
        self.last_move_mid = [(sx + nx) * 0.5, (sy + ny) * 0.5, (sz + nz) * 0.5];
        if self.max_deposited_z > path.seg_min_z + NOZZLE_PROTRUSION
            && self.pos_x_known
            && self.pos_y_known
            && self.pos_z_known
        {
            let hit = if is_arc {
                [
                    &arc_points,
                    &arc_klipper_chords,
                    &arc_points_hi,
                    &arc_klipper_chords_hi,
                ]
                .iter()
                .any(|pts| pts.windows(2).any(|w| self.carriage_hit(w[0], w[1])))
            } else {
                self.carriage_hit([sx, sy, sz], [nx, ny, nz])
            };
            if hit {
                self.report_carriage(line_no);
            }
        }
        // Check net positive extrusion and thermal safety:
        // - Any physical filament motion in EITHER direction (`raw_delta_e.abs() > 1e-9`, including
        //   retractions and unretractions) requires confirmed extrusion temperature per Klipper `extruder.py:727-747`!
        // - Moving extrusion (`dist > 1e-5`): every `net_deposition_e > 1e-9` is billed.
        // - 3-decimal quantized XY micro-beads (`dist <= 1e-5`, `has_xy_words`, `!is_cold_now`,
        //   `net_deposition_e <= MICRO_BEAD_MAX_E_MM (0.00005 mm; 0.0001 mm on a 0.6 mm nozzle)`, capped at 0.01 mm lifetime per head): billed at 0.001 mm ULP.
        //   Their flow limit check, and the flow reported for them, uses the longest move the rounded text allows (sqrt(2) * 0.001 mm).
        // - Stationary dust (`dist <= 1e-5`, `!is_cold_now`): forgiven when `is_repayment_rounding` says so.
        // - A restart extra the file declares: neither flow nor part of the filament total,
        //   which Orca writes without it (nine sliced files, equal to the same slices with it off).
        // - All other stationary positive E accumulates with its per-move peak flow & cold flag and flushes at EOF (`> 1e-9`).
        let feed_mm_s = (self.feed_mm_min / 60.0) * self.speed_factor;
        if raw_delta_e.abs() > 1e-9 && self.head_parked[self.active_phys_tool] {
            push_violation(
                &mut self.violations,
                line_no,
                "EXTRUDER_PARKED",
                format!(
                    "T{} commands extrusion ({:.4} mm) while head is parked/detached without intervening PICK/T.",
                    self.active_phys_tool, raw_delta_e
                ),
            );
        }
        let xy_planar_dist_cmd = if is_arc && arc_klipper_chords.len() >= 2 {
            arc_klipper_chords
                .windows(2)
                .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt())
                .sum()
        } else {
            ((nx - sx).powi(2) + (ny - sy).powi(2)).sqrt()
        };
        let nozzle_mm_cur = policy.heads[self.active_phys_tool]
            .diameter_um
            .map(|u| u as f64 / 1000.0)
            .unwrap_or(0.4);
        if is_arc && arc_klipper_chords.len() >= 2 {
            // Klipper `gcode_arcs.py:86-106` & `extruder.py:727-763`:
            // distributes `raw_delta_e / n_segs` evenly and checks EACH generated linear chord using 3D move_d!
            let seg_count = (arc_klipper_chords.len() - 1) as f64;
            let seg_raw_e = raw_delta_e / seg_count;
            for w in arc_klipper_chords.windows(2) {
                let seg_xy = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
                let seg_3d = ((w[1][0] - w[0][0]).powi(2)
                    + (w[1][1] - w[0][1]).powi(2)
                    + (w[1][2] - w[0][2]).powi(2))
                .sqrt();
                check_klipper_extrude_geometry(
                    &mut self.violations,
                    line_no,
                    self.active_phys_tool,
                    seg_xy,
                    seg_3d,
                    seg_raw_e,
                    nozzle_mm_cur,
                );
            }
        } else {
            let move_3d_dist_cmd =
                ((nx - sx).powi(2) + (ny - sy).powi(2) + (nz - sz).powi(2)).sqrt();
            check_klipper_extrude_geometry(
                &mut self.violations,
                line_no,
                self.active_phys_tool,
                xy_planar_dist_cmd,
                move_3d_dist_cmd,
                raw_delta_e,
                nozzle_mm_cur,
            );
        }
        let is_cold_now =
            policy.require_heat_before_extrude && !self.heat_confirmed(self.active_phys_tool);
        if is_cold_now && raw_delta_e.abs() > 1e-9 {
            self.plan_wait(line_no);
        }
        if net_deposition_e > 1e-9 && policy.require_heat_before_extrude {
            self.note_timed_heat(line_no);
        }
        if raw_delta_e.abs() > 1e-9 && net_deposition_e <= 1e-9 && is_cold_now {
            let dir_label = if raw_delta_e < 0.0 {
                "retract"
            } else {
                "unretract"
            };
            let h = self.active_phys_tool;
            self.report_cold(
                line_no,
                h,
                &format!("T{h} moves filament ({raw_delta_e:.4} mm {dir_label})"),
                policy,
            );
        }
        let has_xy_words = words.has('X') || words.has('Y');
        let active_micro_bead_max_e =
            micro_bead_max_e_for_nozzle(policy.heads[self.active_phys_tool].diameter_um);
        let is_quantized_xy_micro_bead = !is_arc
            && dist <= 1e-5
            && has_xy_words
            && !is_cold_now
            && net_deposition_e > 1e-9
            && net_deposition_e <= active_micro_bead_max_e
            && self.quantized_micro_bead_e_mm[self.active_phys_tool] + net_deposition_e <= 0.01;
        if net_deposition_e > 1e-9 && (prev_pos_z_hi_delta > 1e-9 || self.pos_z_hi_delta > 1e-9) {
            push_violation(
                &mut self.violations,
                line_no,
                "UNKNOWN_ORIGIN_MOTION",
                format!(
                    "T{} deposits filament while Z carries an unresolved conditional idle-macro offset (+{:.2} mm); command an absolute Z reference first.",
                    self.active_phys_tool,
                    prev_pos_z_hi_delta.max(self.pos_z_hi_delta)
                ),
            );
        }
        if net_deposition_e > 1e-9 {
            let target = self.temp_target[self.active_phys_tool];
            let head = &mut self.heads[self.active_phys_tool];
            head.min_deposition_temp_c =
                Some(head.min_deposition_temp_c.map_or(target, |c| c.min(target)));
            head.max_deposition_temp_c =
                Some(head.max_deposition_temp_c.map_or(target, |c| c.max(target)));
            if xy_planar_dist_cmd > 1e-5 && feature == features::FeatureKind::BrimOrSkirt {
                self.printed_brim = true;
            }
            self.check_landing(
                line_no,
                net_deposition_e,
                xy_planar_dist_cmd,
                [sx, sy, sz],
                [nx, ny, nz],
                policy,
            );
        }
        let mut billed_e = 0.0f64;
        let mut billed_q_override: Option<f64> = None;
        let mut billed_cold_override = false;
        if dist > 1e-5 && net_deposition_e > 1e-9 {
            billed_e = net_deposition_e;
            self.note_bead(line_no, movement, dist);
            // A printed line leaves the place where rounding leftovers were collecting.
            self.stationary_forgiven_dust_mm[self.active_phys_tool] = 0.0;
        } else if is_quantized_xy_micro_bead {
            self.quantized_micro_bead_e_mm[self.active_phys_tool] += net_deposition_e;
            billed_e = net_deposition_e;
        } else if dist <= 1e-5
            && net_deposition_e > 1e-9
            && (is_cold_now
                || !(self.is_repayment_rounding(net_deposition_e, repaid_debt)
                    || self.is_declared_restart_extra(net_deposition_e, repaid_debt)))
        {
            let move_q = if self.on_shared_head {
                0.0
            } else {
                feed_mm_s.max(0.01) * FILAMENT_175_AREA_MM2
            };
            // Track the actual source move even when accounting flushes at EOF.
            self.last_move_flow_mm3_s = move_q;
            self.last_move_flow_cap_mm3_s = self.declared.flow_caps[self.active_phys_tool];
            self.stationary_unbilled_e_mm[self.active_phys_tool] += net_deposition_e;
            self.stationary_unbilled_max_q[self.active_phys_tool] =
                self.stationary_unbilled_max_q[self.active_phys_tool].max(move_q);
            self.stationary_unbilled_had_cold[self.active_phys_tool] |= is_cold_now;
            self.stationary_unbilled_line[self.active_phys_tool] = line_no;
            self.stationary_unbilled_logical[self.active_phys_tool] = self.active_logical_tool;
            self.stationary_unbilled_feature[self.active_phys_tool] = feature;
            if self.stationary_unbilled_e_mm[self.active_phys_tool] >= 0.001 {
                billed_e = self.stationary_unbilled_e_mm[self.active_phys_tool];
                billed_q_override = Some(self.stationary_unbilled_max_q[self.active_phys_tool]);
                billed_cold_override = self.stationary_unbilled_had_cold[self.active_phys_tool];
                self.stationary_unbilled_e_mm[self.active_phys_tool] = 0.0;
                self.stationary_unbilled_max_q[self.active_phys_tool] = 0.0;
                self.stationary_unbilled_had_cold[self.active_phys_tool] = false;
            }
        }
        if billed_e > 0.0 {
            self.total_extruding_moves += 1;
            self.prev_tool_set = true;
            let low = if self.pos_z_known { sz.min(nz) } else { 0.0 };
            self.near_bed[self.active_phys_tool] |= low <= NEAR_BED_MM;
            self.lowest_deposit_mm[self.active_phys_tool] =
                self.lowest_deposit_mm[self.active_phys_tool].min(low);
            if let Some(last) = self.bed_last_layer.last_mut() {
                *last = (*last).max(self.current_layer.max(self.stats_layer.unwrap_or(0)));
            }
            if self.current_bed_temp_c > self.active_bed_temp_high_c {
                self.active_bed_temp_high_c = self.current_bed_temp_c;
            }
            let model_layer = if self.current_layer == 0 {
                self.stats_layer.unwrap_or(1)
            } else {
                self.current_layer
            };
            if let Some((drop_line, from_c, to_c)) = self.bed_drop_pending
                && (!self.saw_startup_context || self.in_body_after_startup)
                && !self.in_excluded_feature_type
                && !self.bed_drop_reported
                && (from_c - to_c >= 10.0 || (model_layer == 2 && self.last_model_layer == Some(1)))
            {
                // Without a slicer-specific minimum, allow up to 10 C below
                // the polymer's nominal bed target at the first transition.
                let min_bed = crate::profiles::parse_polymer_kind(
                    &policy.head_polymers[self.active_phys_tool],
                )
                .map(|kind| f64::from(kind.bed_target_c()) - 10.0)
                .unwrap_or(f64::INFINITY);
                let normal = model_layer == 2
                    && self.last_model_layer == Some(1)
                    && from_c - to_c <= 15.0
                    && to_c >= min_bed;
                self.bed_drop_reported = !normal;
                self.bed_drop_pending = None;
                if normal {
                    self.active_bed_temp_high_c = to_c;
                }
                push_violation(
                    if normal {
                        &mut self.advisories
                    } else {
                        &mut self.violations
                    },
                    drop_line,
                    "BED_TEMP_DROP",
                    if normal {
                        format!(
                            "Bed setpoint changes from {from_c:.1} C to {to_c:.1} C after the first layer."
                        )
                    } else {
                        format!(
                            "Bed temperature drops from {from_c:.1} C to {to_c:.1} C during printing, risking part release."
                        )
                    },
                );
            }

            let body_move = xy_planar_dist_cmd > 1e-5
                && (!self.saw_startup_context || self.in_body_after_startup)
                && !self.tower_block;
            let model_move = body_move && !self.in_excluded_feature_type;
            if body_move && self.awaiting_role && self.unnamed_deposit.is_none() {
                self.unnamed_deposit = Some(FirstDepositionEvent {
                    head: self.active_phys_tool + 1,
                    line: line_no,
                    layer: self.current_layer.max(1),
                    z_mm: nz,
                });
            }
            if model_move {
                self.finish_pa_reset(self.active_phys_tool, None);
            }
            let hs = &mut self.heads[self.active_phys_tool];
            hs.used = true;
            self.used_logical_phys_pairs[self.active_logical_tool][self.active_phys_tool] = true;
            hs.extruding_moves += 1;
            if self.current_layer > 0 || self.stats_layer.is_some_and(|layer| layer > 0) {
                self.print_changes.printed(self.active_phys_tool as u8);
            }
            let vol_mm3 = billed_e * FILAMENT_175_AREA_MM2;
            hs.deposited_mm3 += vol_mm3;
            self.pushed_mm[self.active_logical_tool] += billed_e;
            if self
                .declared
                .sets_flow_factor(self.active_logical_tool, self.extrude_factor)
            {
                let left_out = billed_e / self.extrude_factor - billed_e;
                self.flow_factor_mm += left_out;
                self.pushed_mm[self.active_logical_tool] += left_out;
            }
            features::add(
                &mut self.feature_extrusion[self.active_phys_tool],
                &mut self.unclassified_line[self.active_phys_tool],
                feature,
                vol_mm3,
                line_no,
            );
            if body_move && !self.in_tower {
                self.support_layers.deposit(
                    feature,
                    self.active_phys_tool,
                    line_no,
                    *movement,
                    prev_pos_z_hi_delta == 0.0 && self.pos_z_hi_delta == 0.0,
                );
            }
            if model_move {
                self.last_model_layer = Some(model_layer);
                hs.moving_deposited_mm3 += vol_mm3;
                if !self.awaiting_role {
                    hs.note_first_model(line_no, self.current_layer.max(1), nz);
                }
                // An ordinary low second layer is distinct from a new part on the bed.
                if self.touches_bed(model_layer, nz)
                    && !matches!(
                        self.current_feature,
                        features::FeatureKind::PrimeTower | features::FeatureKind::SupportInterface
                    )
                {
                    self.layer1_model_heads[self.active_phys_tool] = true;
                    if !self.bed_temp_commands.is_empty() {
                        let target = self.current_bed_temp_c;
                        self.layer1_bed_temp_c =
                            Some(self.layer1_bed_temp_c.map_or(target, |c| c.min(target)));
                    }
                }
            }

            // Thermal confirmation check: NEVER bypass when heating commands are missing or only M104 ran!
            if billed_cold_override || is_cold_now {
                let h = self.active_phys_tool;
                self.report_cold(line_no, h, &format!("T{h} extrudes"), policy);
            }

            // True volumetric flow Q = dV / dt:
            // - Stationary batches preserve peak per-move flow.
            // - Moving moves with partial unretraction split at the exact debt exhaustion point:
            //   the depositing portion runs at full commanded physical E rate (`raw_delta_e / dt`)!
            // - Arcs simulate each generated Klipper linear chord independently, tracking remaining debt
            //   across chords so only depositing chords contribute flow and occupancy at their true E rate!
            // - 3-decimal quantized XY micro-beads <= MICRO_BEAD_MAX_E_MM (0.00005 mm) use 0.001 mm ULP.
            let debt_frac = if raw_delta_e > 1e-9 && repaid_debt > 1e-9 {
                (repaid_debt / raw_delta_e).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q_mm3_s = if let Some(q_ov) = billed_q_override {
                q_ov
            } else if is_arc && arc_klipper_chords.len() >= 2 {
                let seg_count = (arc_klipper_chords.len() - 1) as f64;
                let seg_raw_e = raw_delta_e / seg_count;
                let seg_raw_vol = seg_raw_e * FILAMENT_175_AREA_MM2;
                let mut rem_debt = repaid_debt;
                let mut max_seg_q = 0.0f64;
                for w in arc_klipper_chords.windows(2) {
                    let seg_len = ((w[1][0] - w[0][0]).powi(2)
                        + (w[1][1] - w[0][1]).powi(2)
                        + (w[1][2] - w[0][2]).powi(2))
                    .sqrt();
                    if seg_raw_e <= rem_debt + 1e-12 {
                        rem_debt = (rem_debt - seg_raw_e).max(0.0);
                        continue;
                    }
                    rem_debt = 0.0;
                    // One chord cuts the corner of a tiny arc for under a millimetre. The plastic was
                    // measured for the curve, so the curve is what the limit is judged by.
                    let eff_motion = path.one_chord_arc_mm.unwrap_or(if seg_len > 1e-5 {
                        seg_len
                    } else {
                        seg_raw_e
                    });
                    let seg_dt = eff_motion / feed_mm_s.max(0.01);
                    let seg_q = seg_raw_vol / seg_dt;
                    if seg_q > max_seg_q {
                        max_seg_q = seg_q;
                    }
                }
                max_seg_q
            } else if dist > 1e-5 {
                let dt = dist / feed_mm_s.max(0.01);
                (raw_delta_e * FILAMENT_175_AREA_MM2) / dt
            } else if is_quantized_xy_micro_bead {
                let dt = 0.001 / feed_mm_s.max(0.01);
                vol_mm3 / dt
            } else {
                feed_mm_s.max(0.01) * FILAMENT_175_AREA_MM2
            };
            // Zero turns the check off, as for a material without a known limit.
            let q_cap = if self.on_shared_head {
                0.0
            } else {
                self.declared.flow_caps[self.active_phys_tool]
            };
            let in_valid_ramming = self.in_toolchange_ramming
                && (self.in_tower || self.tower_block)
                && (self.ramming_vol_mm3 + vol_mm3) <= 25.0;
            if self.in_toolchange_ramming {
                self.ramming_vol_mm3 += vol_mm3;
            }
            let effective_q_cap = if in_valid_ramming {
                crate::profiles::parse_polymer_kind(&policy.head_polymers[self.active_phys_tool])
                    .map(|kind| kind.max_ramming_flow_mm3_s(q_cap))
                    .unwrap_or(q_cap)
            } else {
                q_cap
            };
            self.last_move_flow_cap_mm3_s = effective_q_cap;
            // Exact interval-arithmetic lower bound for G-code text quantization:
            // each word gives the slack of the digits it was printed with, never a percentage.
            // X and Y have 3 decimals, see `printed_xy_slack_mm`. E has 5, or 4 on the prime tower,
            // see `printed_e_rounding`. F is often a whole number.
            // Only flag an overflow if even the lowest volumetric flow consistent with the rounded
            // text exceeds the qualified cap.
            // The size of a printed digit is a fact about the text, so it holds for every material.
            // Soft filament buckles just above its limit, so it gets no margin on top, and its feed
            // counts as rounded only on the tower: elsewhere Orca prints the decimals a feed has.
            let hard = self.hard_filament[self.active_phys_tool];
            let feed_rounding = if hard || self.feed_from_tower {
                self.feed_rounding
            } else {
                0.0
            };
            let min_feed_mm_s = (feed_mm_s - feed_rounding / 60.0 * self.speed_factor).max(0.01);
            let on_tower = self.in_tower || self.tower_block;
            let e_rounding = printed_e_rounding(words.e_decimals, on_tower);
            let lowest_flow = |e_mm: f64, length_mm: f64| {
                let max_consistent_dist = length_mm + printed_xy_slack_mm(on_tower, length_mm);
                (e_mm - e_rounding).max(0.0) * FILAMENT_175_AREA_MM2
                    / (max_consistent_dist / min_feed_mm_s)
            };
            let q_check_mm3_s = if billed_q_override.is_some() {
                q_mm3_s
            } else if is_quantized_xy_micro_bead {
                // The start and end print as the same 3-decimal X and Y, so the move is billed over
                // 0.001 mm. The real ends can each be 0.0005 mm off per axis, so the real move is up to
                // sqrt(2) * 0.001 mm long. Judge it by the same rule as a moving line: the lowest flow
                // the rounded text allows. No extra margin on top.
                lowest_flow(billed_e, 0.0)
            } else if is_arc && dist > 1e-5 {
                // The digits of an arc give the same slack to each of its chords.
                let length = path.one_chord_arc_mm.unwrap_or(dist);
                let as_printed =
                    raw_delta_e * FILAMENT_175_AREA_MM2 / (length / feed_mm_s.max(0.01));
                q_mm3_s * lowest_flow(raw_delta_e, length) / as_printed
            } else if dist > 1e-5 {
                lowest_flow(raw_delta_e, dist)
            } else {
                q_mm3_s
            };
            // A zero-length rounding move is reported at the flow it is judged by. The figure billed
            // over exactly 0.001 mm is no truer, and showing it can put a peak over the limit in a pass.
            let q_said_mm3_s =
                if billed_q_override.is_none() && dist <= 1e-5 && is_quantized_xy_micro_bead {
                    q_check_mm3_s
                } else {
                    q_mm3_s
                };
            let moving = billed_q_override.is_none() && dist > 1e-5;
            let margin = if hard && moving && !in_valid_ramming {
                ROUNDING_MARGIN
            } else {
                1.0
            };
            let over = |cap: f64| cap > 0.0 && q_check_mm3_s > cap + FLOW_EPSILON_MM3_S;
            let flow_exceeded = q_cap > 0.0 && over(effective_q_cap * margin);
            if !flow_exceeded && q_cap > 0.0 && !in_valid_ramming {
                let h = self.active_phys_tool;
                if over(effective_q_cap) {
                    keep_peak(&mut self.flow_at_limit[h], line_no, q_said_mm3_s);
                }
                if self.declared.usual_cap[h].is_some_and(over) {
                    keep_peak(&mut self.flow_unproven[h], line_no, q_said_mm3_s);
                }
            }
            // A move that passes only because of rounding must not read as an overflow.
            let shown_q_mm3_s = if q_cap > 0.0 && !flow_exceeded && q_said_mm3_s > effective_q_cap {
                q_check_mm3_s.min(effective_q_cap)
            } else {
                q_said_mm3_s
            };
            // Patches read this, so a move that passes is never offered a slower feed.
            if billed_q_override.is_none() {
                self.last_move_flow_mm3_s = shown_q_mm3_s;
            }
            if !in_valid_ramming || flow_exceeded {
                let hs = &mut self.heads[self.active_phys_tool];
                if shown_q_mm3_s > hs.peak_flow_mm3_s {
                    hs.peak_flow_mm3_s = shown_q_mm3_s;
                }
                let is_moving_dep = billed_q_override.is_none()
                    && (dist > 1e-5
                        || is_quantized_xy_micro_bead
                        || (is_arc && arc_klipper_chords.len() >= 2));
                if is_moving_dep {
                    if shown_q_mm3_s > hs.peak_moving_flow_mm3_s {
                        hs.peak_moving_flow_mm3_s = shown_q_mm3_s;
                    }
                } else if shown_q_mm3_s > hs.peak_stationary_flow_mm3_s {
                    hs.peak_stationary_flow_mm3_s = shown_q_mm3_s;
                }
            }
            if flow_exceeded {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "VOLUMETRIC_OVERFLOW",
                    format!(
                        "T{} volumetric flow {:.2} mm^3/s exceeds qualified cap {:.2} mm^3/s.{}",
                        self.active_phys_tool,
                        q_said_mm3_s,
                        effective_q_cap,
                        self.declared.outranked_note(self.active_phys_tool, policy)
                    ),
                );
            }

            if let Some(rec) = self.recorder.as_mut()
                && self.pos_x_known
                && self.pos_y_known
                && self.pos_z_known
            {
                let aside = self.current_layer == 0 || self.in_tower || self.tower_block;
                let drawn = if aside {
                    toolpath::Drawn::Aside
                } else {
                    toolpath::Drawn::Part
                };
                let ratio = if effective_q_cap <= 0.0 {
                    0.0
                } else if let (false, false, Some(usual)) = (
                    flow_exceeded,
                    in_valid_ramming,
                    self.declared.usual_cap[self.active_phys_tool],
                ) {
                    (shown_q_mm3_s / usual).min(1.0) as f32
                } else {
                    (shown_q_mm3_s / effective_q_cap) as f32
                };
                let flag = if self.violations.total > move_viol_start {
                    2.0f32
                } else {
                    0.0f32
                };
                let head_f = self.active_phys_tool as f32;
                if is_arc && arc_klipper_chords.len() >= 2 {
                    for w in arc_klipper_chords.windows(2) {
                        rec.record_segment(
                            self.current_layer,
                            w[1][2],
                            [
                                w[0][0] as f32,
                                w[0][1] as f32,
                                w[1][0] as f32,
                                w[1][1] as f32,
                                head_f,
                                ratio,
                                flag,
                            ],
                            drawn,
                        );
                    }
                } else {
                    rec.record_segment(
                        self.current_layer,
                        nz,
                        [
                            sx as f32, sy as f32, nx as f32, ny as f32, head_f, ratio, flag,
                        ],
                        drawn,
                    );
                }
            }

            self.deposit(movement, path, line_no, policy, debt_frac);
        } else if (dist > 1e-5
            || (is_arc && (arc_points_hi.len() >= 2 || arc_klipper_chords_hi.len() >= 2)))
            && self.pos_x_known
            && self.pos_y_known
            && self.pos_z_known
        {
            // Non-extruding travel (including short crossings, arcs + the firmware's chords, and vertical plunges):
            // check against spatial deposited-material occupancy grid!
            if self.spatial == Spatial::Heights {
                // Both paths clear every previously deposited point.
            } else if is_arc && (arc_points.len() >= 2 || arc_points_hi.len() >= 2) {
                let mut hit_arc = false;
                for pts in [
                    &arc_points,
                    &arc_klipper_chords,
                    &arc_points_hi,
                    &arc_klipper_chords_hi,
                ] {
                    if hit_arc {
                        break;
                    }
                    if pts.len() < 2 {
                        continue;
                    }
                    for w in pts.windows(2) {
                        if let Some((hx, hy, hz, occ_z)) = travel_hits_deposited(
                            &self.occ_grid,
                            w[0][0],
                            w[0][1],
                            w[0][2],
                            w[1][0],
                            w[1][1],
                            w[1][2],
                        ) {
                            self.last_move_mid = [hx, hy, hz];
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "TRAVEL_THROUGH_DEPOSITED_PART",
                                format!(
                                    "T{} arc travel passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                                    self.active_phys_tool, hx, hy, hz, occ_z
                                ),
                            );
                            hit_arc = true;
                            break;
                        }
                    }
                }
            } else if let Some((hx, hy, hz, occ_z)) = travel_hits_deposited_below(
                &self.occ_grid,
                self.travel_clearance(movement, words, nozzle_mm_cur),
                sx,
                sy,
                sz,
                nx,
                ny,
                nz,
            ) {
                self.last_move_mid = [hx, hy, hz];
                push_violation(
                    &mut self.violations,
                    line_no,
                    "TRAVEL_THROUGH_DEPOSITED_PART",
                    format!(
                        "T{} travel passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                        self.active_phys_tool, hx, hy, hz, occ_z
                    ),
                );
            }
            if let Some(rec) = self.recorder.as_mut() {
                let flag = if self.violations.total > move_viol_start {
                    2.0f32
                } else {
                    1.0f32
                };
                rec.record_segment(
                    self.current_layer,
                    nz,
                    [
                        sx as f32,
                        sy as f32,
                        nx as f32,
                        ny as f32,
                        self.active_phys_tool as f32,
                        0.0,
                        flag,
                    ],
                    toolpath::Drawn::Travel,
                );
            }
        }
    }
}
