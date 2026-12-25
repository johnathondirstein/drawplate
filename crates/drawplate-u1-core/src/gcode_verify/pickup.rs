use super::*;

impl Replay {
    pub(super) fn pickup_or_classic(
        &mut self,
        upper_first: &str,
        param_rest: &str,
        code_part: &str,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        if upper_first == "INNER_HEAT_TO_LOADED_FILAMENT_TEMP" {
            // Snapmaker `klippy/kinematics/extruder.py:1224-1234`: evaluates S + DELTA and applies cooling even when WAIT=0 or WAIT=1.
            // When S is omitted, firmware uses the loaded filament's stored temperature (unknown to static G-code),
            // so ANY negative DELTA with omitted S conservatively invalidates confirmed heating!
            let params = parse_klipper_params(param_rest);
            let has_wait = klipper_param_f64(&params, "WAIT")
                .map(|v| v.round() as i64 != 0)
                .unwrap_or(false);
            let t_idx = klipper_param_f64(&params, "T")
                .map(|v| v.round() as isize)
                .filter(|&v| v >= 0)
                .map(|v| v as usize)
                .unwrap_or(self.active_logical_tool);
            let apply_map = klipper_param_f64(&params, "A")
                .map(|v| v.round() as i64 != 0)
                .unwrap_or(true);
            let s_opt = klipper_param_f64(&params, "S");
            let delta = klipper_param_f64(&params, "DELTA").unwrap_or(0.0);
            if let Some(phys) = map_tool(policy, t_idx, apply_map) {
                if let Some(s_val) = s_opt {
                    let effective_target = (s_val + delta).max(0.0);
                    self.set_target(phys, effective_target, has_wait, line_no);
                } else if delta > 0.0 {
                    // Loaded filament temperature is unknown to static G-code (could be 220-290 C), so any
                    // positive DELTA without explicit S cannot be bounded below U1's 300 C nozzle limit!
                    self.confirmed_temp_c[phys] = None;
                    self.heat.forget(phys);
                    temperature_violation(
                        &mut self.violations,
                        line_no,
                        Some(phys),
                        policy.max_nozzle_temp_c,
                        format!(
                            "INNER_HEAT_TO_LOADED_FILAMENT_TEMP T={} with omitted S and positive DELTA={:.1} C cannot be bounded below U1 limit {:.1} C.",
                            phys, delta, policy.max_nozzle_temp_c
                        ),
                    );
                } else {
                    // Omitted S with DELTA <= 0 cannot prove effective temperature >= min_extrude_temp_c.
                    self.confirmed_temp_c[phys] = None;
                    self.heat.forget(phys);
                    if delta < 0.0 {
                        self.temp_target[phys] = (self.temp_target[phys] + delta).max(0.0);
                    }
                }
            }
            return;
        }
        if upper_first == "ACTIVATE_EXTRUDER" {
            // Snapmaker `extruder.py:1235-1248,1707-1713` & `gcode_move.py:70-73`:
            // - If already active (`phys == active_phys_tool` and already initialized), returns WITHOUT resetting extrude_factor!
            // - On actual switch (`phys != active_phys_tool`), resets `extrude_factor = 1.0` AND `base_e[phys] = last_e[phys]`!
            let params = parse_klipper_params(param_rest);
            if let Some(ext_name) = klipper_param_str(&params, "EXTRUDER") {
                let phys_opt = match ext_name.trim().to_ascii_uppercase().as_str() {
                    "EXTRUDER" => Some(0),
                    "EXTRUDER1" => Some(1),
                    "EXTRUDER2" => Some(2),
                    "EXTRUDER3" => Some(3),
                    _ => None,
                };
                if let Some(phys) = phys_opt {
                    let switching = phys != self.active_phys_tool;
                    let needs_pickup = switching || self.head_parked[phys];
                    self.print_changes
                        .picked(phys as u8, self.prev_tool_set && switching);
                    if self.prev_tool_set && switching {
                        self.toolchange_count += 1;
                        self.head_pickups[phys] += 1;
                    } else if !self.prev_tool_set {
                        self.head_pickups[phys] = self.head_pickups[phys].max(1);
                    }
                    if needs_pickup
                        && self.max_deposited_z > MIN_OCCUPIED_Z_MM
                        && (!self.pos_z_known
                            || self.last_z + FLOAT_BOUNDARY_EPS_MM < self.max_deposited_z + 0.50)
                    {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "TRAVEL_THROUGH_DEPOSITED_PART",
                            format!(
                                "ACTIVATE_EXTRUDER pickup for Head {} while Z ({:.2} mm, known={}) is below required clearance {:.2} mm.",
                                phys + 1,
                                self.last_z,
                                self.pos_z_known,
                                self.max_deposited_z + 0.50
                            ),
                        );
                    }
                    self.use_shared_head(false);
                    self.active_phys_tool = phys;
                    self.active_logical_tool = policy
                        .logical_to_physical_map
                        .iter()
                        .position(|&p| p == phys)
                        .unwrap_or(phys);
                    self.head_parked[phys] = false;
                    self.selected_phys_heads[phys] = true;
                    self.prev_tool_set = true;
                    self.in_toolchange_ramming = false;
                    if switching {
                        self.heat.swap();
                        self.swap_travel.new_head();
                        self.extrude_factor = 1.0;
                        self.base_e[phys] = self.last_e[phys];
                        self.switch_feature();
                    }
                } else {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_TOOL_INDEX",
                        format!(
                            "ACTIVATE_EXTRUDER references unknown extruder '{}'.",
                            ext_name
                        ),
                    );
                }
            } else {
                // Klipper has no default here. The command is an error and stops the print.
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_TOOL_INDEX",
                    "ACTIVATE_EXTRUDER names no extruder, such as EXTRUDER=extruder1.".into(),
                );
            }
            return;
        }
        if upper_first.starts_with("PICK_EXTRUDER") || upper_first.starts_with("PARK_EXTRUDER") {
            // Snapmaker `extruder.py:544-552,1339-1345`: physical head identity comes STRICTLY from the
            // registered command suffix (bare `PICK_EXTRUDER`/`PARK_EXTRUDER` = Head 1 / 0; `...1` = H2; etc.).
            // Selector overrides (`T=`, `INDEX=`) are unsupported and rejected; parking sweeps to dock.
            let is_pick = upper_first.starts_with("PICK_EXTRUDER");
            let suffix = if is_pick {
                &upper_first["PICK_EXTRUDER".len()..]
            } else {
                &upper_first["PARK_EXTRUDER".len()..]
            };
            let params = parse_klipper_params(param_rest);
            let phys_opt = if suffix.is_empty() {
                Some(0usize)
            } else {
                suffix.parse::<usize>().ok().filter(|&p| p < 4)
            };
            if ["T", "INDEX", "EXTRUDER", "TOOL"]
                .iter()
                .any(|key| klipper_param_str(&params, key).is_some())
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_TOOL_INDEX",
                    format!(
                        "{} does not accept T=/INDEX=/EXTRUDER=/TOOL= selector overrides; physical head is fixed by the registered command suffix.",
                        upper_first
                    ),
                );
                return;
            }
            if let Some(phys) = phys_opt {
                self.selected_phys_heads[phys] = true;
                self.in_toolchange_ramming = false;
                if self.max_deposited_z > MIN_OCCUPIED_Z_MM
                    && (!self.pos_z_known
                        || self.last_z + FLOAT_BOUNDARY_EPS_MM < self.max_deposited_z + 0.50)
                {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "TRAVEL_THROUGH_DEPOSITED_PART",
                        format!(
                            "{} sweeps carriage to dock while Z ({:.2} mm, known={}) is not safely above deposited height {:.2} mm.",
                            upper_first, self.last_z, self.pos_z_known, self.max_deposited_z
                        ),
                    );
                }
                if is_pick {
                    let switching = phys != self.active_phys_tool;
                    self.print_changes
                        .picked(phys as u8, self.prev_tool_set && switching);
                    if self.prev_tool_set && switching {
                        self.toolchange_count += 1;
                        self.head_pickups[phys] += 1;
                    } else if !self.prev_tool_set {
                        self.head_pickups[phys] = self.head_pickups[phys].max(1);
                    }
                    self.use_shared_head(false);
                    self.active_phys_tool = phys;
                    self.active_logical_tool = policy
                        .logical_to_physical_map
                        .iter()
                        .position(|&p| p == phys)
                        .unwrap_or(phys);
                    self.head_parked[phys] = false;
                    self.prev_tool_set = true;
                    if switching {
                        self.heat.swap();
                        self.swap_travel.new_head();
                        self.extrude_factor = 1.0;
                        self.base_e[phys] = self.last_e[phys];
                        self.switch_feature();
                    }
                } else {
                    self.head_parked[phys] = true;
                    self.pos_x_known = false;
                    self.pos_y_known = false;
                }
            } else {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_TOOL_INDEX",
                    format!("{} references out-of-range physical head.", upper_first),
                );
            }
            return;
        }
        let is_standard_word = upper_first.starts_with(['G', 'M', 'T', 'A'])
            && upper_first[1..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit());
        if !is_standard_word && !is_known_benign_klipper_macro(upper_first) {
            self.note_unknown_macro(upper_first);
        }
        self.classic(code_part, line_no, policy);
    }
}
