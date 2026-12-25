use super::*;

impl Replay {
    pub(super) fn offset(
        &mut self,
        param_rest: &str,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        // Klipper `gcode_move.py:251-269`: shifts base_position + homing_position on XYZE and executes motion when MOVE!=0.
        let params = parse_klipper_params(param_rest);
        for key in [
            "X",
            "Y",
            "Z",
            "E",
            "X_ADJUST",
            "Y_ADJUST",
            "Z_ADJUST",
            "E_ADJUST",
            "MOVE_SPEED",
        ] {
            if klipper_param_str(&params, key).is_some()
                && klipper_param_f64(&params, key).is_none()
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_MOTION_PARAM",
                    format!("SET_GCODE_OFFSET has malformed {} parameter.", key),
                );
            }
        }
        if klipper_param_str(&params, "MOVE").is_some()
            && klipper_param_i64(&params, "MOVE").is_none()
        {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_MOTION_PARAM",
                "SET_GCODE_OFFSET MOVE must be an integer per Klipper get_int.".into(),
            );
        }
        let mut dx = 0.0f64;
        let mut dy = 0.0f64;
        let mut dz = 0.0f64;
        let mut de = 0.0f64;
        if let Some(off) = klipper_param_f64(&params, "X")
            .or_else(|| klipper_param_f64(&params, "X_ADJUST").map(|a| self.homing_x + a))
        {
            dx = off - self.homing_x;
            self.base_x += dx;
            self.homing_x = off;
        }
        if let Some(off) = klipper_param_f64(&params, "Y")
            .or_else(|| klipper_param_f64(&params, "Y_ADJUST").map(|a| self.homing_y + a))
        {
            dy = off - self.homing_y;
            self.base_y += dy;
            self.homing_y = off;
        }
        if let Some(off) = klipper_param_f64(&params, "Z")
            .or_else(|| klipper_param_f64(&params, "Z_ADJUST").map(|a| self.homing_z + a))
        {
            dz = off - self.homing_z;
            self.base_z += dz;
            self.homing_z = off;
        }
        if let Some(off) = klipper_param_f64(&params, "E")
            .or_else(|| klipper_param_f64(&params, "E_ADJUST").map(|a| self.homing_e + a))
        {
            de = off - self.homing_e;
            self.base_e[self.active_phys_tool] += de;
            self.homing_e = off;
        }
        let move_flag = klipper_param_i64(&params, "MOVE").unwrap_or(0);
        if move_flag != 0 {
            if self.spatial == Spatial::Heights {
                self.spatial = Spatial::Retry;
                return;
            }
            if klipper_param_str(&params, "MOVE_SPEED").is_some() {
                match klipper_param_f64(&params, "MOVE_SPEED") {
                    Some(ms) if ms > 0.0 => {}
                    _ => push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_MOTION_PARAM",
                        "SET_GCODE_OFFSET MOVE=1 MOVE_SPEED must be a finite positive number."
                            .into(),
                    ),
                }
            }
            let nx = self.last_x + dx;
            let ny = self.last_y + dy;
            let nz = self.last_z + dz;
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            let xy_dist = (dx * dx + dy * dy).sqrt();
            let nozzle_mm = policy.heads[self.active_phys_tool]
                .diameter_um
                .map(|u| u as f64 / 1000.0)
                .unwrap_or(0.4);
            check_klipper_extrude_geometry(
                &mut self.violations,
                line_no,
                self.active_phys_tool,
                xy_dist,
                dist,
                de,
                nozzle_mm,
            );
            if self.pos_x_known
                && (nx.min(self.last_x) < policy.bed_min_x - 0.01
                    || nx.max(self.last_x) > policy.bed_max_x + 0.01)
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "SET_GCODE_OFFSET MOVE=1 shifts X to {:.2} outside U1 qualified bounds [{:.2}..{:.2}].",
                        nx, policy.bed_min_x, policy.bed_max_x
                    ),
                );
            }
            if self.pos_y_known
                && (ny.min(self.last_y) < policy.bed_min_y - 0.01
                    || ny.max(self.last_y) > policy.bed_max_y + 0.01)
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "SET_GCODE_OFFSET MOVE=1 shifts Y to {:.2} outside U1 qualified bounds [{:.2}..{:.2}].",
                        ny, policy.bed_min_y, policy.bed_max_y
                    ),
                );
            }
            if self.pos_z_known
                && (nz.min(self.last_z) < policy.bed_min_z - 0.01
                    || nz.max(self.last_z) + self.pos_z_hi_delta > policy.bed_max_z + 0.01)
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "SET_GCODE_OFFSET MOVE=1 shifts Z to {:.2} outside U1 qualified bounds [{:.2}..{:.2}].",
                        nz + self.pos_z_hi_delta,
                        policy.bed_min_z,
                        policy.bed_max_z
                    ),
                );
            }

            if self.max_deposited_z > MIN_OCCUPIED_Z_MM
                && (dx.abs() > 1e-9 || dy.abs() > 1e-9)
                && (!self.pos_z_known
                    || ((!self.pos_x_known || !self.pos_y_known)
                        && self.last_z.min(nz)
                            + TRAVEL_CLEARANCE_TOLERANCE_MM
                            + FLOAT_BOUNDARY_EPS_MM
                            < self.max_deposited_z))
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "TRAVEL_THROUGH_DEPOSITED_PART",
                    format!(
                        "SET_GCODE_OFFSET MOVE=1 shifts XY from unreferenced post-home origin at Z={:.2} mm below deposited height {:.2} mm.",
                        self.last_z.min(nz),
                        self.max_deposited_z
                    ),
                );
            }

            // An axis nobody has placed yet reads as 0, which is not where the head is.
            if self.pos_x_known
                && self.pos_y_known
                && self.pos_z_known
                && self.carriage_hit([self.last_x, self.last_y, self.last_z], [nx, ny, nz])
            {
                self.report_carriage(line_no);
            }
            // Account for any E shift executed by `SET_GCODE_OFFSET E/E_ADJUST=... MOVE=1`
            let (net_deposition_e, repaid_debt) = self.settle_filament(de);

            let move_speed_mm_s = klipper_param_f64(&params, "MOVE_SPEED")
                .filter(|v| *v > 0.0)
                .unwrap_or((self.feed_mm_min / 60.0) * self.speed_factor);
            let is_cold_now =
                policy.require_heat_before_extrude && !self.heat_confirmed(self.active_phys_tool);
            if de.abs() > 1e-9 && self.head_parked[self.active_phys_tool] {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "EXTRUDER_PARKED",
                    format!(
                        "T{} SET_GCODE_OFFSET MOVE=1 moves filament while head is parked/detached.",
                        self.active_phys_tool
                    ),
                );
            }
            if de.abs() > 1e-9 && is_cold_now {
                self.plan_wait(line_no);
                let h = self.active_phys_tool;
                self.report_cold(
                    line_no,
                    h,
                    &format!("T{h} SET_GCODE_OFFSET MOVE=1 moves filament ({de:.4} mm)"),
                    policy,
                );
            }
            if net_deposition_e > 1e-9 {
                self.check_landing(
                    line_no,
                    net_deposition_e,
                    xy_dist,
                    [self.last_x, self.last_y, self.last_z],
                    [nx, ny, nz],
                    policy,
                );
            }
            let mut billed_e = 0.0f64;
            let mut billed_q_override: Option<f64> = None;
            let mut billed_cold_override = false;
            if net_deposition_e > 1e-9 && self.pos_z_hi_delta > 1e-9 {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "UNKNOWN_ORIGIN_MOTION",
                    format!(
                        "T{} deposits filament while Z carries an unresolved conditional idle-macro offset (+{:.2} mm); command an absolute Z reference first.",
                        self.active_phys_tool, self.pos_z_hi_delta
                    ),
                );
            }
            if dist > 1e-5 && net_deposition_e > 1e-9 {
                billed_e = net_deposition_e;
            } else if dist <= 1e-5
                && net_deposition_e > 1e-9
                && (is_cold_now || !self.is_repayment_rounding(net_deposition_e, repaid_debt))
            {
                let move_q = move_speed_mm_s.max(0.01) * FILAMENT_175_AREA_MM2;
                self.stationary_unbilled_e_mm[self.active_phys_tool] += net_deposition_e;
                self.stationary_unbilled_max_q[self.active_phys_tool] =
                    self.stationary_unbilled_max_q[self.active_phys_tool].max(move_q);
                self.stationary_unbilled_had_cold[self.active_phys_tool] |= is_cold_now;
                self.stationary_unbilled_line[self.active_phys_tool] = line_no;
                self.stationary_unbilled_logical[self.active_phys_tool] = self.active_logical_tool;
                self.stationary_unbilled_feature[self.active_phys_tool] = self.deposited_feature();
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
                let feature = self.deposited_feature();
                self.total_extruding_moves += 1;
                let hs = &mut self.heads[self.active_phys_tool];
                hs.used = true;
                self.used_logical_phys_pairs[self.active_logical_tool][self.active_phys_tool] =
                    true;
                hs.extruding_moves += 1;
                let vol_mm3 = billed_e * FILAMENT_175_AREA_MM2;
                hs.deposited_mm3 += vol_mm3;
                self.pushed_mm[self.active_logical_tool] += billed_e;
                features::add(
                    &mut self.feature_extrusion[self.active_phys_tool],
                    &mut self.unclassified_line[self.active_phys_tool],
                    feature,
                    vol_mm3,
                    line_no,
                );
                let xy_dist = (dx * dx + dy * dy).sqrt();
                if xy_dist > 1e-5
                    && (!self.saw_startup_context || self.in_body_after_startup)
                    && !self.tower_block
                {
                    if !self.in_excluded_feature_type {
                        hs.moving_deposited_mm3 += vol_mm3;
                    }
                    self.support_layers.skip(feature);
                }

                if billed_cold_override || is_cold_now {
                    let h = self.active_phys_tool;
                    self.report_cold(
                        line_no,
                        h,
                        &format!("T{h} SET_GCODE_OFFSET MOVE=1 extrudes"),
                        policy,
                    );
                }

                // Split move at debt exhaustion point: physical E rate during depositing portion is `de / dt`!
                let q_mm3_s = if let Some(q_ov) = billed_q_override {
                    q_ov
                } else if dist > 1e-5 {
                    let dt = dist / move_speed_mm_s.max(0.01);
                    (de * FILAMENT_175_AREA_MM2) / dt
                } else {
                    move_speed_mm_s.max(0.01) * FILAMENT_175_AREA_MM2
                };
                let hs = &mut self.heads[self.active_phys_tool];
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
                            "T{} SET_GCODE_OFFSET MOVE=1 volumetric flow {:.2} mm^3/s exceeds qualified cap {:.2} mm^3/s.{}",
                            self.active_phys_tool,
                            q_mm3_s,
                            q_cap,
                            self.declared.outranked_note(self.active_phys_tool, policy)
                        ),
                    );
                }
                if dist > 1e-5 && self.pos_x_known && self.pos_y_known && self.pos_z_known {
                    let debt_frac = if de > 1e-9 && repaid_debt > 1e-9 {
                        (repaid_debt / de).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let dep_sx = self.last_x + debt_frac * dx;
                    let dep_sy = self.last_y + debt_frac * dy;
                    let dep_sz = self.last_z + debt_frac * dz;
                    if debt_frac > 1e-6
                        && let Some((hx, hy, hz, occ_z)) = travel_hits_deposited(
                            &self.occ_grid,
                            self.last_x,
                            self.last_y,
                            self.last_z,
                            dep_sx,
                            dep_sy,
                            dep_sz,
                        )
                    {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "TRAVEL_THROUGH_DEPOSITED_PART",
                            format!(
                                "SET_GCODE_OFFSET MOVE=1 unretraction prefix passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                                hx, hy, hz, occ_z
                            ),
                        );
                    }
                    if let Some((hx, hy, occ_z)) = extrude_hits_local_deposited(
                        self.layer_height,
                        &self.occ_grid,
                        dep_sx,
                        dep_sy,
                        dep_sz,
                        nx,
                        ny,
                        nz,
                    ) {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "NON_MONOTONIC_Z_DESCENT",
                            format!(
                                "T{} SET_GCODE_OFFSET MOVE=1 extrudes at ({:.1}, {:.1}) Z={:.3} mm below local deposited height {:.3} mm.",
                                self.active_phys_tool, hx, hy, nz, occ_z
                            ),
                        );
                    }
                    self.track_footing(line_no, [dep_sx, dep_sy, dep_sz], [nx, ny, nz]);
                    let bead_r =
                        bead_half_width_for_nozzle(policy.heads[self.active_phys_tool].diameter_um);
                    mark_deposited_segment(
                        &mut self.occ_grid,
                        &mut self.tiles,
                        dep_sx,
                        dep_sy,
                        dep_sz,
                        nx,
                        ny,
                        nz,
                        bead_r,
                    );
                    self.track_tower([dep_sx, dep_sy, dep_sz], [nx, ny, nz], line_no);
                    self.max_deposited_z = self.max_deposited_z.max(dep_sz).max(nz);
                }
            } else if dist > 1e-5
                && self.pos_x_known
                && self.pos_y_known
                && self.pos_z_known
                && let Some((hx, hy, hz, occ_z)) = travel_hits_deposited(
                    &self.occ_grid,
                    self.last_x,
                    self.last_y,
                    self.last_z,
                    nx,
                    ny,
                    nz,
                )
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "TRAVEL_THROUGH_DEPOSITED_PART",
                    format!(
                        "SET_GCODE_OFFSET MOVE=1 passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                        hx, hy, hz, occ_z
                    ),
                );
            }
            self.last_x = nx;
            self.last_y = ny;
            self.last_z = nz;
            self.last_e[self.active_phys_tool] += de;
        }
    }
}
