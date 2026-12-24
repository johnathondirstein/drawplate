use super::*;

impl Replay {
    pub(super) fn restore(
        &mut self,
        param_rest: &str,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        // Snapmaker U1 Klipper `gcode_move.py:293-336`:
        // - Preserves CURRENT XYZ base positions (retaining both G92 and SET_GCODE_OFFSET changes).
        // - Restored XYZ destination when MOVE!=0 is `saved.last - saved.base + current.base`.
        // - Adjusts CURRENT active extruder `base_e[active]` by `(last_e[active] - saved.saved_active_e)` (single scalar!).
        // - Rejects unknown state names, EXTRUDE outside [0..20 mm], non-positive MOVE_SPEED, and non-positive MOVE_ACCEL.
        let params = parse_klipper_params(param_rest);
        let name = klipper_param_str(&params, "NAME").unwrap_or("default");
        let Some(saved) = self.saved_states.get(name).cloned() else {
            push_violation(
                &mut self.violations,
                line_no,
                "UNKNOWN_GCODE_STATE",
                format!(
                    "RESTORE_GCODE_STATE references unknown saved state '{}'.",
                    name
                ),
            );
            return;
        };
        self.abs_xyz = saved.abs_xyz;
        self.abs_e = saved.abs_e;
        self.speed_factor = saved.speed_factor;
        self.extrude_factor = saved.extrude_factor;
        self.feed_mm_min = saved.feed_mm_min;
        self.base_e[self.active_phys_tool] +=
            self.last_e[self.active_phys_tool] - saved.saved_active_e;

        if klipper_param_str(&params, "MOVE").is_some()
            && klipper_param_i64(&params, "MOVE").is_none()
        {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_RESTORE_PARAM",
                "RESTORE_GCODE_STATE MOVE must be an integer per Klipper get_int.".into(),
            );
        }
        if klipper_param_str(&params, "XY_FIRST").is_some()
            && klipper_param_i64(&params, "XY_FIRST").is_none()
        {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_RESTORE_PARAM",
                "RESTORE_GCODE_STATE XY_FIRST must be an integer per Klipper get_int.".into(),
            );
        }
        let move_flag = klipper_param_i64(&params, "MOVE").unwrap_or(0);
        if move_flag != 0 {
            if self.spatial == Spatial::Heights {
                self.spatial = Spatial::Retry;
                return;
            }
            let xy_first = klipper_param_i64(&params, "XY_FIRST")
                .map(|v| v != 0)
                .unwrap_or(false);
            if klipper_param_str(&params, "MOVE_SPEED").is_some() {
                match klipper_param_f64(&params, "MOVE_SPEED") {
                    Some(ms) if ms > 0.0 => {}
                    _ => push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_RESTORE_PARAM",
                        "RESTORE_GCODE_STATE MOVE_SPEED must be a finite positive number.".into(),
                    ),
                }
            }
            if klipper_param_str(&params, "MOVE_ACCEL").is_some() {
                match klipper_param_f64(&params, "MOVE_ACCEL") {
                    Some(ma) if ma > 0.0 => {}
                    _ => push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_RESTORE_PARAM",
                        "RESTORE_GCODE_STATE MOVE_ACCEL must be a finite positive number.".into(),
                    ),
                }
            }
            let nx = if saved.pos_x_known {
                saved.last_x - saved.base_x + self.base_x
            } else {
                self.last_x
            };
            let ny = if saved.pos_y_known {
                saved.last_y - saved.base_y + self.base_y
            } else {
                self.last_y
            };
            let nz = if saved.pos_z_known {
                saved.last_z - saved.base_z + self.base_z
            } else {
                self.last_z
            };
            let restored_z_hi_delta = if saved.pos_z_known {
                (saved.pos_z_hi_delta - saved.base_z_hi_delta).max(0.0) + self.base_z_hi_delta
            } else {
                self.pos_z_hi_delta
            };
            if saved.pos_x_known
                && (nx < policy.bed_min_x - 0.01
                    || nx > policy.bed_max_x + 0.01
                    || (self.pos_x_known
                        && (self.last_x < policy.bed_min_x - 0.01
                            || self.last_x > policy.bed_max_x + 0.01)))
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "RESTORE_GCODE_STATE MOVE=1 moves X to {:.2} outside U1 qualified bounds [{:.2}..{:.2}].",
                        nx, policy.bed_min_x, policy.bed_max_x
                    ),
                );
            }
            if saved.pos_y_known
                && (ny < policy.bed_min_y - 0.01
                    || ny > policy.bed_max_y + 0.01
                    || (self.pos_y_known
                        && (self.last_y < policy.bed_min_y - 0.01
                            || self.last_y > policy.bed_max_y + 0.01)))
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "RESTORE_GCODE_STATE MOVE=1 moves Y to {:.2} outside U1 qualified bounds [{:.2}..{:.2}].",
                        ny, policy.bed_min_y, policy.bed_max_y
                    ),
                );
            }
            if saved.pos_z_known
                && (nz < policy.bed_min_z - 0.01
                    || nz + restored_z_hi_delta > policy.bed_max_z + 0.01
                    || (self.pos_z_known
                        && (self.last_z < policy.bed_min_z - 0.01
                            || self.last_z + self.pos_z_hi_delta > policy.bed_max_z + 0.01)))
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "RESTORE_GCODE_STATE MOVE=1 moves Z to [{:.2}..{:.2}] outside U1 qualified bounds [{:.2}..{:.2}].",
                        nz,
                        nz + restored_z_hi_delta,
                        policy.bed_min_z,
                        policy.bed_max_z
                    ),
                );
            }
            let check_z = if xy_first {
                if self.pos_z_known { self.last_z } else { 0.0 }
            } else if self.pos_z_known && saved.pos_z_known {
                self.last_z.min(nz)
            } else if self.pos_z_known {
                self.last_z
            } else if saved.pos_z_known {
                nz
            } else {
                0.0
            };
            if self.max_deposited_z > MIN_OCCUPIED_Z_MM
                && (!self.pos_x_known || !self.pos_y_known)
                && (saved.pos_x_known || saved.pos_y_known)
                && (!self.pos_z_known
                    || check_z + TRAVEL_CLEARANCE_TOLERANCE_MM + FLOAT_BOUNDARY_EPS_MM
                        < self.max_deposited_z)
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "TRAVEL_THROUGH_DEPOSITED_PART",
                    format!(
                        "RESTORE_GCODE_STATE MOVE=1 sweeps XY from unreferenced post-home origin at Z={:.2} mm below deposited height {:.2} mm.",
                        check_z, self.max_deposited_z
                    ),
                );
            } else if self.pos_x_known
                && self.pos_y_known
                && self.pos_z_known
                && saved.pos_x_known
                && saved.pos_y_known
                && saved.pos_z_known
            {
                let start = [self.last_x, self.last_y, self.last_z];
                let end = [nx, ny, nz];
                let corner = [nx, ny, self.last_z];
                let hit = if xy_first {
                    self.carriage_hit(start, corner) || self.carriage_hit(corner, end)
                } else {
                    self.carriage_hit(start, end)
                };
                if hit {
                    self.report_carriage(line_no);
                }
                if xy_first {
                    if let Some((hx, hy, hz, occ_z)) = travel_hits_deposited(
                        &self.occ_grid,
                        self.last_x,
                        self.last_y,
                        self.last_z,
                        nx,
                        ny,
                        self.last_z,
                    ) {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "TRAVEL_THROUGH_DEPOSITED_PART",
                            format!(
                                "RESTORE_GCODE_STATE MOVE=1 XY_FIRST=1 passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                                hx, hy, hz, occ_z
                            ),
                        );
                    }
                    if let Some((hx, hy, hz, occ_z)) =
                        travel_hits_deposited(&self.occ_grid, nx, ny, self.last_z, nx, ny, nz)
                    {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "TRAVEL_THROUGH_DEPOSITED_PART",
                            format!(
                                "RESTORE_GCODE_STATE MOVE=1 XY_FIRST=1 Z-step passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                                hx, hy, hz, occ_z
                            ),
                        );
                    }
                } else if let Some((hx, hy, hz, occ_z)) = travel_hits_deposited(
                    &self.occ_grid,
                    self.last_x,
                    self.last_y,
                    self.last_z,
                    nx,
                    ny,
                    nz,
                ) {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "TRAVEL_THROUGH_DEPOSITED_PART",
                        format!(
                            "RESTORE_GCODE_STATE MOVE=1 passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                            hx, hy, hz, occ_z
                        ),
                    );
                }
            }
            // Verify optional EXTRUDE parameter executed by Snapmaker U1 RESTORE_GCODE_STATE (`gcode_move.py:322-326`: 0 <= EXTRUDE <= 20 mm)
            if klipper_param_str(&params, "EXTRUDE").is_some() {
                let Some(ext_mm) = klipper_param_f64(&params, "EXTRUDE") else {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_RESTORE_PARAM",
                        "RESTORE_GCODE_STATE EXTRUDE must be a finite number in [0..20 mm].".into(),
                    );
                    if saved.pos_x_known {
                        self.last_x = nx;
                        self.pos_x_known = true;
                    }
                    if saved.pos_y_known {
                        self.last_y = ny;
                        self.pos_y_known = true;
                    }
                    if saved.pos_z_known {
                        self.last_z = nz;
                        self.pos_z_known = true;
                    }
                    return;
                };
                if ext_mm < 0.0 || ext_mm > 20.0 {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_RESTORE_PARAM",
                        format!(
                            "RESTORE_GCODE_STATE EXTRUDE={:.3} mm is outside Snapmaker U1 firmware bound [0..20.0 mm].",
                            ext_mm
                        ),
                    );
                }
                if ext_mm.abs() > 1e-9 {
                    if self.head_parked[self.active_phys_tool] {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "EXTRUDER_PARKED",
                            format!(
                                "T{} RESTORE_GCODE_STATE EXTRUDE attempted while head is parked/detached.",
                                self.active_phys_tool
                            ),
                        );
                    }
                    let is_cold_now = policy.require_heat_before_extrude
                        && !self.heat_confirmed(self.active_phys_tool);
                    if is_cold_now {
                        self.plan_wait(line_no);
                        let h = self.active_phys_tool;
                        self.report_cold(
                            line_no,
                            h,
                            &format!("T{h} RESTORE_GCODE_STATE EXTRUDE={ext_mm:.3} runs"),
                            policy,
                        );
                    }
                    let (net_deposition_e, _repaid) = self.settle_filament(ext_mm);
                    self.last_e[self.active_phys_tool] += ext_mm;
                    if net_deposition_e > 1e-9 {
                        self.check_landing(
                            line_no,
                            net_deposition_e,
                            0.0,
                            [nx, ny, nz],
                            [nx, ny, nz],
                            policy,
                        );
                        if self.pos_z_hi_delta > 1e-9 || restored_z_hi_delta > 1e-9 {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "UNKNOWN_ORIGIN_MOTION",
                                format!(
                                    "T{} RESTORE_GCODE_STATE EXTRUDE deposits filament while Z carries an unresolved conditional idle-macro offset (+{:.2} mm); command an absolute Z reference first.",
                                    self.active_phys_tool,
                                    self.pos_z_hi_delta.max(restored_z_hi_delta)
                                ),
                            );
                        }
                        let move_speed_mm_s = klipper_param_f64(&params, "MOVE_SPEED")
                            .filter(|v| *v > 0.0)
                            .unwrap_or((self.feed_mm_min / 60.0) * self.speed_factor);
                        let feature = self.deposited_feature();
                        self.total_extruding_moves += 1;
                        let hs = &mut self.heads[self.active_phys_tool];
                        hs.used = true;
                        self.used_logical_phys_pairs[self.active_logical_tool]
                            [self.active_phys_tool] = true;
                        hs.extruding_moves += 1;
                        let vol_mm3 = net_deposition_e * FILAMENT_175_AREA_MM2;
                        hs.deposited_mm3 += vol_mm3;
                        self.pushed_mm[self.active_logical_tool] += net_deposition_e;
                        features::add(
                            &mut self.feature_extrusion[self.active_phys_tool],
                            &mut self.unclassified_line[self.active_phys_tool],
                            feature,
                            vol_mm3,
                            line_no,
                        );
                        let q_mm3_s = move_speed_mm_s.max(0.01) * FILAMENT_175_AREA_MM2;
                        if q_mm3_s > hs.peak_flow_mm3_s {
                            hs.peak_flow_mm3_s = q_mm3_s;
                        }
                        let q_cap = self.declared.flow_caps[self.active_phys_tool];
                        if q_cap > 0.0 && q_mm3_s > q_cap + FLOW_EPSILON_MM3_S {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "VOLUMETRIC_OVERFLOW",
                                format!(
                                    "T{} RESTORE_GCODE_STATE EXTRUDE flow {:.2} mm^3/s exceeds qualified cap {:.2} mm^3/s.{}",
                                    self.active_phys_tool,
                                    q_mm3_s,
                                    q_cap,
                                    self.declared.outranked_note(self.active_phys_tool, policy)
                                ),
                            );
                        }
                    }
                }
            }
            if saved.pos_x_known {
                self.last_x = nx;
                self.pos_x_known = true;
            }
            if saved.pos_y_known {
                self.last_y = ny;
                self.pos_y_known = true;
            }
            if saved.pos_z_known {
                self.last_z = nz;
                self.pos_z_known = true;
                self.pos_z_hi_delta = restored_z_hi_delta;
            }
        }
    }
}
