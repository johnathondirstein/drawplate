use super::dispatch::SHARED_HEAD;
use super::*;
use crate::extra_tools::Home;

impl Replay {
    /// `G28 Z` and `SENSORLESS_HOME_Z`: Z is unknown until the next absolute Z move.
    pub(super) fn home_z(&mut self) {
        self.base_z = self.homing_z;
        self.pos_z_known = false;
        self.pos_z_hi_delta = 0.0;
        self.base_z_hi_delta = 0.0;
    }

    /// Without its motor an axis can drift, so where it stands is unknown until it is sent
    /// somewhere again.
    fn motors_off(&mut self, axes: [bool; 3], command: &str, line_no: usize) {
        self.pos_x_known &= !axes[0];
        self.pos_y_known &= !axes[1];
        self.pos_z_known &= !axes[2];
        self.note_job_end(
            command,
            line_no,
            "turns the motors off, so the printer no longer knows where the nozzle is",
        );
    }

    /// `SET_STEPPER_ENABLE STEPPER=stepper_x ENABLE=0`. An extruder motor holds no position.
    pub(super) fn stepper_enable(&mut self, param_rest: &str, line_no: usize) {
        let params = parse_klipper_params(param_rest);
        if klipper_param_i64(&params, "ENABLE") != Some(0) {
            return;
        }
        let name = klipper_param_str(&params, "STEPPER")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let axes = ["stepper_x", "stepper_y", "stepper_z"].map(|axis| name.starts_with(axis));
        if axes.contains(&true) {
            self.motors_off(axes, "SET_STEPPER_ENABLE", line_no);
        }
    }

    pub(super) fn classic(
        &mut self,
        code_part: &str,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        let Some((cmd, words, malformed_letters, saw_comma_decimal)) =
            parse_classic_line(code_part)
        else {
            let cb = code_part.as_bytes();
            if !cb.is_empty()
                && cb[0].eq_ignore_ascii_case(&b'T')
                && (cb.len() == 1 || (!cb[1].is_ascii_alphabetic() && cb[1] != b'_'))
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_TOOL_INDEX",
                    format!("Malformed tool selection command '{}'.", code_part),
                );
            }
            return;
        };
        if saw_comma_decimal {
            push_violation(
                &mut self.violations,
                line_no,
                "LOCALE_COMMA_DECIMAL",
                format!(
                    "{} uses a comma decimal separator (e.g. 10,5); Klipper requires period decimals (10.5).",
                    cmd
                ),
            );
        }
        if !malformed_letters.is_empty()
            && (cmd.starts_with('T')
                || matches!(
                    cmd.as_ref(),
                    "G0" | "G1"
                        | "G2"
                        | "G3"
                        | "G92"
                        | "M104"
                        | "M109"
                        | "M140"
                        | "M190"
                        | "M220"
                        | "M221"
                ))
        {
            let bad: Vec<char> = if cmd == "M220" {
                malformed_letters
                    .into_iter()
                    .filter(|&c| c != 'B' && c != 'R')
                    .collect()
            } else {
                malformed_letters
            };
            if !bad.is_empty() {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "MALFORMED_GCODE_PARAM",
                    format!(
                        "{} has malformed or missing numeric value for parameter(s) {:?}.",
                        cmd, bad
                    ),
                );
            }
        }

        match cmd.as_ref() {
            "G0" | "G1" | "G2" | "G3" => {
                self.last_m109 = None;
                self.motion(&cmd, &MoveWords::of(&words), line_no, policy);
            }
            "G4" => self
                .heat
                .dwell(word_val(&words, 'P').unwrap_or(0.0) / 1000.0),
            "M400" => self.heat.stop(),
            "M84" => self.motors_off([true; 3], &cmd, line_no),
            "M18" => {
                self.motors_off([true; 3], &cmd, line_no);
                self.note_unknown_macro(&cmd);
            }
            "M204" => {
                let split = word_val(&words, 'P')
                    .zip(word_val(&words, 'T'))
                    .map(|(p, t)| p.min(t));
                self.heat.limits(word_val(&words, 'S').or(split), None);
            }
            "G17" => self.arc_plane = ArcPlane::Xy,
            "G18" => self.arc_plane = ArcPlane::Xz,
            "G19" => self.arc_plane = ArcPlane::Yz,
            "G20" => {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "UNSUPPORTED_UNITS",
                    "G20 (inches) is rejected by Snapmaker U1 Klipper.".into(),
                );
            }
            "G28" => {
                self.note_homed();
                // Klipper `homing.py:339-351`: partial homing (`G28 X`, `G28 Y`, `G28 Z`) ONLY homes named axes
                // and preserves position knowledge of unnamed axes.
                // Homing X/Y after material is already deposited while Z is below deposited height risks
                // sweeping the nozzle directly through the printed part!
                let args_upper = code_part
                    .get(cmd.len()..)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let has_x = args_upper.contains('X');
                let has_y = args_upper.contains('Y');
                let has_z = args_upper.contains('Z');
                let home_all = !has_x && !has_y && !has_z;
                if self.max_deposited_z > MIN_OCCUPIED_Z_MM
                    && (home_all || has_x || has_y)
                    && (!self.pos_z_known
                        || self.last_z + FLOAT_BOUNDARY_EPS_MM < self.max_deposited_z + 0.50)
                {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "TRAVEL_THROUGH_DEPOSITED_PART",
                        format!(
                            "Mid-print G28 homes X/Y while Z ({:.2} mm, known={}) is not safely above deposited height {:.2} mm.",
                            self.last_z, self.pos_z_known, self.max_deposited_z
                        ),
                    );
                }
                if home_all || has_x {
                    self.base_x = self.homing_x;
                    self.pos_x_known = false;
                }
                if home_all || has_y {
                    self.base_y = self.homing_y;
                    self.pos_y_known = false;
                }
                if home_all || has_z {
                    self.home_z();
                }
            }
            "G29" => {
                self.saw_startup_context = true;
                if self.max_deposited_z > MIN_OCCUPIED_Z_MM || self.total_extruding_moves > 0 {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "UNSAFE_MIDPRINT_CALIBRATION",
                        format!(
                            "G29 initiates bed probing after material has already been deposited (max_deposited_z={:.2} mm).",
                            self.max_deposited_z
                        ),
                    );
                }
            }
            "G90" => self.abs_xyz = true,
            "G91" => self.abs_xyz = false,
            "M82" => self.abs_e = true,
            "M83" => self.abs_e = false,
            "G92" => {
                // Klipper `gcode_move.py:183-194`: G92 shifts `base_position` without teleporting physical position!
                // Reject setting an XY/Z coordinate offset on an unhomed axis (G92 E0 is always valid).
                let gx = word_val(&words, 'X');
                let gy = word_val(&words, 'Y');
                let gz = word_val(&words, 'Z');
                let ge = word_val(&words, 'E');
                let reset_all = gx.is_none() && gy.is_none() && gz.is_none() && ge.is_none();
                if reset_all {
                    if !self.pos_x_known || !self.pos_y_known || !self.pos_z_known {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "UNKNOWN_ORIGIN_MOTION",
                            "Bare G92 resets XYZ coordinate offsets before X/Y/Z physical position is known.".into(),
                        );
                    }
                    self.base_x = self.last_x;
                    self.base_y = self.last_y;
                    self.base_z = self.last_z;
                    self.base_z_hi_delta = self.pos_z_hi_delta;
                    self.base_e[self.active_phys_tool] = self.last_e[self.active_phys_tool];
                } else {
                    if let Some(v) = gx {
                        if !self.pos_x_known {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "UNKNOWN_ORIGIN_MOTION",
                                format!("G92 X{v:.3} sets X offset before X origin is known."),
                            );
                        }
                        self.base_x = self.last_x - v;
                    }
                    if let Some(v) = gy {
                        if !self.pos_y_known {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "UNKNOWN_ORIGIN_MOTION",
                                format!("G92 Y{v:.3} sets Y offset before Y origin is known."),
                            );
                        }
                        self.base_y = self.last_y - v;
                    }
                    if let Some(v) = gz {
                        if !self.pos_z_known {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "UNKNOWN_ORIGIN_MOTION",
                                format!("G92 Z{v:.3} sets Z offset before Z origin is known."),
                            );
                        }
                        self.base_z = self.last_z - v;
                        self.base_z_hi_delta = self.pos_z_hi_delta;
                    }
                    if let Some(v) = ge {
                        self.base_e[self.active_phys_tool] =
                            self.last_e[self.active_phys_tool] - v * self.extrude_factor;
                    }
                }
            }
            "M220" => {
                // Snapmaker Klipper `gcode_move.py:215-239`:
                // - Bare `M220` retains current `speed_factor` (does NOT reset to 100%!).
                // - `R` and `B` execute independently using the pre-command values (`R` restores old backup,
                //   `B` saves pre-command `speed_factor` into backup, then `S` updates `speed_factor`).
                let args_upper = code_part
                    .get(cmd.len()..)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let has_b = args_upper.contains('B');
                let has_r = args_upper.contains('R');
                let prev_factor = self.speed_factor;
                let prev_backup = self.speed_factor_backup;
                if has_r {
                    self.speed_factor = prev_backup;
                }
                if has_b {
                    self.speed_factor_backup = prev_factor;
                }
                if let Some(s) = word_val(&words, 'S') {
                    if s.is_finite() && s > 0.0 {
                        self.speed_factor = s / 100.0;
                    } else {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "INVALID_SPEED_FACTOR",
                            format!("Non-positive M220 S{}.", s),
                        );
                    }
                }
            }
            "M221" => {
                // Klipper `gcode_move.py:240-249`: omitted S resets to 100%, accepts any finite S > 0,
                // and rebases `base_position[3]` so subsequent absolute E moves scale smoothly.
                let s = word_val(&words, 'S').unwrap_or(100.0);
                if s.is_finite() && s > 0.0 {
                    let new_factor = s / 100.0;
                    for t in 0..4 {
                        let e_val = (self.last_e[t] - self.base_e[t]) / self.extrude_factor;
                        self.base_e[t] = self.last_e[t] - e_val * new_factor;
                    }
                    self.extrude_factor = new_factor;
                    if new_factor != 1.0
                        && !self
                            .declared
                            .sets_flow_factor(self.active_logical_tool, new_factor)
                    {
                        self.unasked_flow_factor
                            .get_or_insert((line_no, new_factor));
                    }
                } else {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_EXTRUDE_FACTOR",
                        format!("Non-positive M221 S{}.", s),
                    );
                }
            }
            "M140" | "M190" => {
                let s = word_val(&words, 'S').unwrap_or(0.0);
                self.set_bed_target(s, line_no);
            }
            "M104" | "M109" => {
                // Klipper `extruder.py:1283-1294`: omitted S defaults to 0.0; A defaults to 1 (mapped), A0 is physical!
                let s = word_val(&words, 'S').unwrap_or(0.0);
                let mut param_valid = true;
                let by_map =
                    word_raw(&words, 'A').is_none_or(|a| parse_strict_nonneg_int(a) != Some(0));
                let logical_t: usize = if let Some(raw_t) = word_raw(&words, 'T') {
                    match parse_strict_nonneg_int(raw_t).map(|v| {
                        if by_map || v < 4 {
                            self.home_of(v, line_no)
                        } else {
                            Home::Unlisted
                        }
                    }) {
                        Some(Home::Slot(slot)) => slot.into(),
                        // Nobody knows whose nozzle this heats.
                        Some(Home::Shared) => return,
                        Some(Home::Unlisted) | None => {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "INVALID_TOOL_INDEX",
                                format!(
                                    "{} requires a nonnegative integer tool T in 0..3 (got T{}).",
                                    cmd, raw_t
                                ),
                            );
                            param_valid = false;
                            self.active_logical_tool
                        }
                    }
                } else if self.on_shared_head {
                    return;
                } else {
                    self.active_logical_tool
                };
                let apply_map = if let Some(raw_a) = word_raw(&words, 'A') {
                    match parse_strict_nonneg_int(raw_a) {
                        Some(v) => v != 0,
                        None => {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "INVALID_MOTION_PARAM",
                                format!(
                                    "{} requires a nonnegative integer A mapping flag (got A{}).",
                                    cmd, raw_a
                                ),
                            );
                            param_valid = false;
                            true
                        }
                    }
                } else {
                    true
                };
                let physical = if word_raw(&words, 'T').is_none() {
                    Some(self.active_phys_tool)
                } else {
                    map_tool(policy, logical_t, apply_map)
                };
                if param_valid && let Some(phys) = physical {
                    self.set_target(phys, s, cmd == "M109", line_no);
                    if cmd == "M109" {
                        if self.last_m109 == Some((phys, s)) {
                            push_violation(
                                &mut self.advisories,
                                line_no,
                                "REDUNDANT_M109_WAIT",
                                format!(
                                    "Back-to-back identical M109 S{:.0} wait on Head {} (known OrcaSlicer #12683 stall).",
                                    s,
                                    phys + 1
                                ),
                            );
                        }
                        self.last_m109 = Some((phys, s));
                    } else {
                        self.last_m109 = None;
                    }
                }
            }
            c if c.starts_with('T') => {
                if let Some(logical_t) = parse_strict_nonneg_int(&c[1..]) {
                    let mut a_valid = true;
                    let apply_map = if let Some(raw_a) = word_raw(&words, 'A') {
                        match parse_strict_nonneg_int(raw_a) {
                            Some(v) => v != 0,
                            None => {
                                push_violation(
                                    &mut self.violations,
                                    line_no,
                                    "INVALID_MOTION_PARAM",
                                    format!(
                                        "{} requires a nonnegative integer A mapping flag (got A{}).",
                                        c, raw_a
                                    ),
                                );
                                a_valid = false;
                                true
                            }
                        }
                    } else {
                        true
                    };
                    if !a_valid {
                        return;
                    }
                    let home = if apply_map || logical_t < 4 {
                        self.home_of(logical_t, line_no)
                    } else {
                        Home::Unlisted
                    };
                    let shared = home == Home::Shared;
                    let slot = match home {
                        Home::Slot(slot) => slot.into(),
                        Home::Shared => policy
                            .logical_to_physical_map
                            .iter()
                            .position(|&h| h == SHARED_HEAD)
                            .unwrap_or(0),
                        Home::Unlisted => logical_t,
                    };
                    if let Some(phys) = map_tool(policy, slot, apply_map) {
                        // Two filaments on one head still mean a change of filament.
                        let switching =
                            phys != self.active_phys_tool || shared != self.on_shared_head;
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
                                || self.last_z + FLOAT_BOUNDARY_EPS_MM
                                    < self.max_deposited_z + 0.50)
                        {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "TRAVEL_THROUGH_DEPOSITED_PART",
                                format!(
                                    "Tool switch/pickup to T{} (Head {}) while Z ({:.2} mm, known={}) is below required clearance {:.2} mm.",
                                    logical_t,
                                    phys + 1,
                                    self.last_z,
                                    self.pos_z_known,
                                    self.max_deposited_z + 0.50
                                ),
                            );
                        }
                        self.use_shared_head(shared);
                        self.active_logical_tool = slot;
                        self.active_phys_tool = phys;
                        self.head_parked[phys] = false;
                        self.selected_phys_heads[phys] = true;
                        self.prev_tool_set = true;
                        self.in_toolchange_ramming = false;
                        // Snapmaker `gcode_move.py:70-73` & `extruder.py:1707-1713`:
                        // Switching to another extruder resets `extrude_factor = 1.0` and `base_e[phys] = last_e[phys]`.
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
                            format!("Out-of-range tool command {}.", c),
                        );
                    }
                } else {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_TOOL_INDEX",
                        format!("Invalid non-integer tool command {}.", c),
                    );
                }
            }
            _ => {
                if !is_known_benign_klipper_macro(&cmd) {
                    self.note_unknown_macro(&cmd);
                }
            }
        }
    }
}
