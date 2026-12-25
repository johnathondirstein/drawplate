use super::*;
use crate::extra_tools::Home;

/// Where the firmware puts a filament above T3 when nobody chose a head for it.
pub(super) const SHARED_HEAD: usize = 0;

/// A model is an explicit target. A preset may instead be an owner's free-form label.
/// `None` when the value names no printer at all.
fn other_printer(key: &str, value: &str) -> Option<bool> {
    let name = value.trim().trim_matches('"').trim().to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "" | "unknown" | "default" | "none" | "null" | "n/a"
    ) {
        return None;
    }
    let mut words = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty());
    let first = words.next().unwrap_or_default();
    let next = words.clone().next().unwrap_or_default();
    let model = if first == "snapmaker" { next } else { first };
    let other_u_series = model
        .strip_prefix('u')
        .is_some_and(|s| !s.is_empty() && s != "1" && s.bytes().all(|b| b.is_ascii_digit()));
    if other_u_series
        || (first == "original" && next == "prusa")
        || matches!(
            model,
            "bambu"
                | "bambulab"
                | "prusa"
                | "creality"
                | "elegoo"
                | "anycubic"
                | "voron"
                | "qidi"
                | "p1s"
                | "p1p"
                | "x1c"
                | "a1"
                | "j1"
                | "j1s"
                | "artisan"
        )
    {
        return Some(true);
    }
    // A generic preset name alone gives no evidence of a different machine.
    Some(key == "printer_model" && first != "u1" && !words.any(|word| word == "u1"))
}

fn extruder_index(name: &str) -> Option<usize> {
    match name.to_ascii_lowercase().as_str() {
        "extruder" | "extruder0" | "0" => Some(0),
        "extruder1" | "1" => Some(1),
        "extruder2" | "2" => Some(2),
        "extruder3" | "3" => Some(3),
        _ => None,
    }
}

/// `NAME=value` alone on a line, as a macro call split in two leaves behind.
///
/// The firmware's parser takes the first run of letters and underscores plus everything up to the
/// next letter as the command (`klippy/gcode.py:200-227`). For such a line that includes the `=`, and
/// no command has one in its name, so it lands in `cmd_default`, which only answers "Unknown command"
/// (`gcode.py:329-359`, Snapmaker/u1-klipper at 2.2.0). With a digit in the name the parser would cut
/// it short (`T1_X=0` runs `T1`), and it reads a lone `N` as a line number (`N=G28` homes).
fn is_stray_setting(line: &str) -> bool {
    let line = line.trim();
    line.split_once('=').is_some_and(|(name, _)| {
        name.len() >= 2 && name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
    }) && !line.contains(char::is_whitespace)
}

/// The box around `POLYGON=[[x,y],[x,y],...]` in an `EXCLUDE_OBJECT_DEFINE` line. `None` for a line
/// without a readable outline.
fn outline_bounds(params: &str) -> Option<[f64; 4]> {
    const KEY: &str = "POLYGON=";
    let at = params.to_ascii_uppercase().find(KEY)? + KEY.len();
    let points = params[at..].trim_start_matches(['"', '\'', ' ']);
    let points = points.strip_prefix('[')?;
    let points = &points[..points.find("]]")?];
    let numbers = points
        .split(',')
        .map(|n| {
            n.trim_matches(|c: char| c.is_whitespace() || matches!(c, '[' | ']'))
                .parse()
                .ok()
                .filter(|mm: &f64| mm.is_finite())
        })
        .collect::<Option<Vec<f64>>>()?;
    let (corners, rest) = numbers.as_chunks::<2>();
    if corners.len() < 3 || !rest.is_empty() {
        return None;
    }
    let mut bounds = None;
    for &[x, y] in corners {
        deposition::grow_bounds(&mut bounds, [x, y, x, y]);
    }
    bounds
}

// Q includes M220. The modal F is already the effective feed divided by speed_factor.
pub(crate) fn safe_feed(raw_f: f64, q: f64, cap: f64) -> Option<u32> {
    if q <= cap + FLOW_EPSILON_MM3_S || cap <= 0.0 {
        return None;
    }
    let safe = (raw_f * (cap / q) * 0.95).floor();
    (safe >= 1.0 && safe < raw_f && safe <= u32::MAX as f64).then_some(safe as u32)
}

/// Highest first layer of a new part, when neither `;HEIGHT:` nor `; initial_layer_print_height` is present.
const RESTART_TOP_MM: f64 = 0.45;

impl Replay {
    /// A layer or start marker ends a prime tower, but a support role stays in force until the
    /// slicer names another feature. Its moves must not turn into model moves.
    fn continue_feature(&mut self) {
        use super::features::FeatureKind::{
            BrimOrSkirt, Other, PrimeTower, SupportBody, SupportInterface,
        };
        // A bridge or overhang label excuses open air on its own layer only.
        self.footing.crosses_air = false;
        if matches!(self.current_feature, PrimeTower | BrimOrSkirt) {
            self.beads.unnamed_after_brim = self.current_feature == BrimOrSkirt;
            self.current_feature = Other;
        }
        self.end_tower_label();
        self.in_excluded_feature_type =
            matches!(self.current_feature, SupportBody | SupportInterface);
    }

    /// Track what the file says about its own layers and materials.
    fn note_structure(&mut self, comment_body: &str, line_no: usize) {
        if let Some(total) = parse_declared_layer_count(comment_body) {
            self.declared_layers.insert(total);
        }
        match comment_body {
            "EXECUTABLE_BLOCK_START" => self.executable_block_open = true,
            "EXECUTABLE_BLOCK_END" => self.executable_block_open = false,
            _ => {}
        }
        let Some((key, value)) = comment_body.split_once(['=', ':']) else {
            return;
        };
        // Layer comments use a colon. `; layer_height = 0.2` is a setting.
        let is_layer_comment = comment_body[key.len()..].starts_with(':');
        let mut buffer = [0; 40];
        let Some(key) = known_key(key.trim(), &mut buffer) else {
            return;
        };
        let list = match key {
            "printer_model" | "printer_settings_id" => {
                // Either line can come first, so `check_target_printer` decides after replay.
                if let Some(other) = other_printer(key, value) {
                    let named = if key == "printer_model" {
                        &mut self.named_model
                    } else {
                        &mut self.named_preset
                    };
                    let first_other = named.get_or_insert(None);
                    if other {
                        first_other.get_or_insert(line_no);
                    }
                }
                return;
            }
            // Orca follows each layer marker with `;Z:` and then `;HEIGHT:`, the step up from
            // the layer before. A larger step means a layer in between was removed.
            "z" | "z_height" if is_layer_comment => {
                self.support_layers
                    .level(value.trim().parse().unwrap_or(f64::NAN));
                if let Ok(z) = value.trim().parse::<f64>() {
                    self.layer_step_mm = self.last_layer_z_mm.map(|prev| z - prev);
                    // Back down to the plate: a new part starts there. A `;HEIGHT:` below decides
                    // it more exactly, but not every file has one.
                    let matches_first = match self.declared.first_layer_height_mm {
                        Some(first) => (z - first).abs() <= 0.001,
                        None => (0.01..=RESTART_TOP_MM).contains(&z),
                    };
                    if self.layer_step_mm.is_some_and(|step| step < 0.0) && matches_first {
                        self.restart_bed_z_mm = Some(z);
                    }
                    self.repeated_heights += usize::from(self.last_layer_z_mm == Some(z));
                    self.last_layer_z_mm = Some(z);
                }
                return;
            }
            "height" | "layer_height" if is_layer_comment => {
                self.support_layers
                    .step(value.trim().parse().unwrap_or(f64::NAN));
                if let Ok(height) = value.trim().parse::<f64>()
                    && let Some(step) = self.layer_step_mm.take()
                {
                    if step > height + 0.011 {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "LAYER_SEQUENCE_GAP",
                            format!(
                                "Z rises {step:.2} mm into a {height:.2} mm layer. Layers are missing from this file."
                            ),
                        );
                    }
                    // "By object" keeps counting layers when a new part starts
                    // back on the plate. Check its actual deposits as well.
                    if step <= 0.0 {
                        self.restart_bed_z_mm = (0.01..=0.6)
                            .contains(&height)
                            .then_some(())
                            .and(self.last_layer_z_mm)
                            .filter(|z| (z - height).abs() <= 0.001);
                    }
                }
                return;
            }
            "support_interface_top_layers"
            | "support_interface_bottom_layers"
            | "support_interface_spacing"
            | "support_bottom_interface_spacing" => {
                self.support_layers.setting(key, value.trim());
                return;
            }
            "filament_type" => &mut self.declared_types,
            "filament_settings_id" => &mut self.declared_presets,
            _ => return,
        };
        let values: Vec<String> = self
            .declared
            .extra
            .list(value)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if list.is_empty() {
            *list = values;
        } else {
            for (logical, (old, new)) in list.iter().zip(&values).enumerate() {
                if !old.is_empty() && !new.is_empty() && !old.eq_ignore_ascii_case(new) {
                    self.material_conflict_lines[logical].get_or_insert(line_no);
                }
            }
        }
    }

    /// The new head has no feature until the slicer names one.
    pub(super) fn switch_feature(&mut self) {
        self.settle_unnamed(true);
        self.support_layers.switch_head(self.current_feature);
        self.note_tower_switch();
        self.footing.crosses_air = false;
        self.beads.unnamed_after_brim = false;
        self.current_feature = features::FeatureKind::Other;
        self.awaiting_role = self.saw_role;
    }

    /// Decide what the first deposit after a tool switch was. A waste or support role right
    /// after it means a purge. A model role, or no role at all, means model material.
    pub(super) fn settle_unnamed(&mut self, is_model: bool) {
        self.footing.settle_unnamed(is_model);
        if let Some(event) = self.unnamed_deposit.take()
            && is_model
        {
            self.heads[event.head - 1].note_first_model(event.line, event.layer, event.z_mm);
        }
    }

    pub(super) fn finish_pa_reset(&mut self, head: usize, restored: Option<usize>) {
        if let Some((line, _)) = self.pa_reset[head].take() {
            let msg = format!(
                "Head {} pressure advance reset to zero in the wipe/prime tower",
                head + 1
            );
            if let Some(at) = restored {
                push_violation(
                    &mut self.advisories,
                    line,
                    "PA_TOWER_RESET_RESTORED",
                    format!("{msg}, restored at line {at}."),
                );
            } else {
                push_violation(
                    &mut self.violations,
                    line,
                    "PA_TOWER_RESET",
                    format!("{msg} without restoration before model deposition or end of file."),
                );
            }
        }
    }

    /// At the end of the file a reset only matters if the head printed after it. The next print
    /// starts clean, because `PRINT_START` loads each head's saved calibration again.
    pub(super) fn finish_trailing_pa_reset(&mut self, head: usize) {
        let printed = self.heads[head].deposited_mm3;
        if self.pa_reset[head].is_some_and(|(_, before)| printed <= before) {
            self.pa_reset[head] = None;
        }
        self.finish_pa_reset(head, None);
    }

    pub(super) fn set_target(&mut self, head: usize, target: f64, wait: bool, line: usize) {
        let (min, max) = self.nozzle_ranges[head];
        if target < 0.0 || target > max {
            temperature_violation(
                &mut self.violations,
                line,
                Some(head),
                if target < 0.0 { 0.0 } else { max },
                format!(
                    "Head {} target {target:.1} C is outside 0..{max:.1} C.",
                    head + 1
                ),
            );
        }
        self.heat.set_target(head, target, wait);
        self.temp_target[head] = target;
        self.heads[head].max_temp_target_c = self.heads[head].max_temp_target_c.max(target);
        self.confirmed_temp_c[head] = if wait {
            Some(target)
        } else {
            // A lower setpoint also lowers the temperature we can still guarantee.
            self.confirmed_temp_c[head]
                .map(|t| t.min(target))
                .filter(|&t| t >= min && target <= t + 15.0)
        };
    }

    pub(super) fn set_bed_target(&mut self, target: f64, line: usize) {
        self.bed_temp_commands.push((line, target));
        self.bed_last_layer
            .push(self.current_layer.max(self.stats_layer.unwrap_or(0)));
        if target < 0.0 {
            temperature_violation(
                &mut self.violations,
                line,
                None,
                0.0,
                format!("Negative bed temperature {target:.1} C."),
            );
        }
        let high = self.active_bed_temp_high_c;
        self.bed_drop_pending = (high >= 40.0
            && self.total_extruding_moves > 0
            && (target <= high - 10.0 || (self.last_model_layer == Some(1) && target < high)))
            .then_some((line, high, target));
        self.current_bed_temp_c = target;
    }

    pub(super) fn heat_confirmed(&mut self, h: usize) -> bool {
        if self.on_shared_head && h == self.active_phys_tool {
            return true;
        }
        let min = self.nozzle_ranges[h].0;
        let target = self.temp_target[h];
        let enough = |t: f64| t >= min && t + 15.0 >= target;
        // The clock is only asked where a wait has not settled it already.
        target >= min
            && (self.confirmed_temp_c[h].is_some_and(enough)
                || self.heat.least_c(h).is_some_and(enough))
    }

    /// Reports `what` (such as "T0 extrudes") with the reason `heat_confirmed` said no.
    pub(super) fn report_cold(
        &mut self,
        line: usize,
        h: usize,
        what: &str,
        policy: &U1GcodeVerifyPolicy,
    ) {
        let (target, min) = (self.temp_target[h], self.nozzle_ranges[h].0);
        let why = if target > 0.0 && target < min {
            let name = policy.head_polymers[h].as_str();
            let material =
                crate::profiles::parse_polymer_kind(name).map_or("this material", |_| name);
            format!(
                "with its nozzle set to {target:.1} C, too cool for {material}, which needs at least {min:.1} C"
            )
        } else {
            format!(
                "without confirmed M109 heating (target={target:.1} C, confirmed=false, min={min:.1} C)"
            )
        };
        push_violation(
            &mut self.violations,
            line,
            "COLD_EXTRUSION",
            format!("{what} {why}."),
        );
    }

    /// Where a command that names `tool` is checked. A filament above T3 is noted once.
    pub(super) fn home_of(&mut self, tool: usize, line: usize) -> Home {
        let Some(home) = self.declared.extra.home(tool) else {
            return Home::Slot(tool as u8);
        };
        if home != Home::Unlisted && !self.declared.extra.is_mapped(tool) {
            self.unmapped_tools.entry(tool).or_insert(line);
        }
        home
    }

    /// Two filaments on one head have pulled back different amounts.
    pub(super) fn use_shared_head(&mut self, shared: bool) {
        if self.on_shared_head != shared {
            self.on_shared_head = shared;
            std::mem::swap(
                &mut self.retract_debt_mm[SHARED_HEAD],
                &mut self.other_debt_mm,
            );
            std::mem::swap(
                &mut self.retract_words[SHARED_HEAD],
                &mut self.other_retract_words,
            );
        }
    }

    /// The temperature such a command names still counts, because it can cool the nozzle or
    /// overheat it. What else it does is not known, so the check stays incomplete.
    fn undocumented_heat(&mut self, name: &str, params: &[(String, String)], line: usize) {
        self.note_unknown_macro(name);
        let first = |keys: [&str; 3]| {
            keys.into_iter()
                .find_map(|key| klipper_param_str(params, key))
        };
        let head =
            first(["T", "INDEX", "EXTRUDER"]).map_or(Some(self.active_phys_tool), extruder_index);
        let target = first(["S", "TEMP", "TARGET"]).and_then(|t| t.parse::<f64>().ok());
        if let (Some(head), Some(target)) = (head, target.filter(|t| t.is_finite())) {
            self.set_target(head, target, false, line);
        }
    }

    pub(super) fn note_unknown_macro(&mut self, name: &str) {
        if self.unknown_macros_seen.len() < 32
            && !self.unknown_macros_seen.iter().any(|m| m == name)
        {
            self.unknown_macros_seen.push(name.to_owned());
        }
    }

    /// Say once per head that a swap relies on time instead of a wait.
    pub(super) fn note_timed_heat(&mut self, line: usize) {
        let h = self.active_phys_tool;
        if self.confirmed_temp_c[h].is_none() && !self.timed_heat_noted[h] && self.heat_confirmed(h)
        {
            self.timed_heat_noted[h] = true;
            push_violation(
                &mut self.advisories,
                line,
                "HEAT_TIMED_NOT_WAITED",
                format!(
                    "Head {} prints again without waiting for its nozzle to heat. The file started heating it at least {:.0} s earlier, longer than any matching heat-up in the U1 logs behind this check.",
                    h + 1,
                    self.heat.heating_for_s(h)
                ),
            );
        }
    }

    /// The firmware heats and waits before it primes a head for the first time in a print. It
    /// skips a head the file does not list as used, and every later prime of the same head.
    fn prime_waits(
        &mut self,
        head: usize,
        params: &[(String, String)],
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) -> bool {
        let tool = klipper_param_f64(params, "INDEX").map_or(head, |v| v as usize);
        let first =
            !self.preextruded[head] || klipper_param_f64(params, "FORCE").is_some_and(|v| v != 0.0);
        let target = klipper_param_f64(params, "TEMP").unwrap_or(self.temp_target[head]);
        let (min, max) = self.nozzle_ranges[head];
        // `INDEX` is the slicer's tool number. Under a custom mapping that may be another head.
        let same_head = map_tool(policy, tool, true) == Some(head);
        let waits = first
            && same_head
            && self.declared.used.get(tool) == Some(&true)
            && (min..=max).contains(&target);
        if waits {
            self.set_target(head, target, true, line_no);
        }
        waits
    }

    pub(super) fn plan_wait(&mut self, line: usize) {
        let h = self.active_phys_tool;
        let target = self.temp_target[h];
        let (lo, hi) = self.nozzle_ranges[h];
        if (lo..=hi).contains(&target)
            && !self.head_parked[h]
            && let Some(plan) = &mut self.patches
        {
            plan.waits.insert(line, (h, target));
            // Simulate the proposed wait only in patch replay, until another cooldown.
            self.confirmed_temp_c[h] = Some(target);
            self.heat.set_target(h, target, true);
        }
    }

    pub(super) fn process(&mut self, raw: &str, line_no: usize, policy: &U1GcodeVerifyPolicy) {
        let before = self.begin_line();
        self.process_line(raw.trim_start_matches('\u{feff}'), line_no, policy);
        // Whatever this line was, the next one has to go the long way.
        self.lane = None;
        self.end_line(raw, line_no, before);
    }

    /// `process` for a line that [`MoveWords::read`] has read.
    #[inline(always)]
    pub(super) fn process_move(
        &mut self,
        raw: &str,
        words: &MoveWords,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        let in_lane = self.take_lane(raw, words, line_no, policy);
        #[cfg(test)]
        {
            self.lane_was_taken = in_lane;
        }
        if in_lane {
            return;
        }
        let before = self.begin_line();
        self.last_m109 = None;
        self.motion(&raw[..2], words, line_no, policy);
        self.end_line(raw, line_no, before);
    }

    /// The number of violations before the line.
    #[inline(always)]
    fn begin_line(&mut self) -> usize {
        self.last_move_flow_mm3_s = 0.0;
        self.last_move_flow_cap_mm3_s = 0.0;
        self.violations.total
    }

    /// Patches and the preview take note of what the line did.
    #[inline(always)]
    fn end_line(&mut self, raw: &str, line_no: usize, prev_viol_total: usize) {
        if self.patches.is_some() || self.recorder.is_some() {
            self.note_line(raw, line_no, prev_viol_total);
        }
    }

    fn note_line(&mut self, raw: &str, line_no: usize, prev_viol_total: usize) {
        let candidate = safe_feed(
            self.feed_mm_min,
            self.last_move_flow_mm3_s,
            self.last_move_flow_cap_mm3_s,
        );
        if let (Some(plan), Some(safe)) = (&mut self.patches, candidate) {
            plan.clamps.insert(line_no, (safe, self.feed_mm_min));
        }
        if self.recorder.is_some() {
            let bed_line_hit = self
                .bed_temp_commands
                .last()
                .is_some_and(|&(ln, _)| ln == line_no);
            if bed_line_hit && let Some(rec) = self.recorder.as_mut() {
                rec.remember_line_snippet(line_no, raw);
            }
            if self.violations.total > prev_viol_total {
                let snippet = toolpath::trim_snippet(raw);
                let head = self.active_phys_tool + 1;
                let [mx, my, mz] = self.last_move_mid;
                let current_layer = self.current_layer;
                if let Some(rec) = self.recorder.as_mut() {
                    let layer = rec.current_layer_number(current_layer);
                    for finding in self.violations.items.iter().filter(|v| v.line == line_no) {
                        let code = finding.code.clone();
                        let candidate_safe_feedrate_mm_min = if code == "VOLUMETRIC_OVERFLOW" {
                            candidate
                        } else {
                            None
                        };
                        rec.push_marker(toolpath::ViolationMarker {
                            line: line_no,
                            layer,
                            x_mm: mx,
                            y_mm: my,
                            z_mm: mz,
                            code,
                            head: finding.toolhead.unwrap_or(if finding.heater.is_some() {
                                0
                            } else {
                                head
                            }),
                            heater: finding.heater.clone(),
                            limit_c: finding.limit_c,
                            detail: finding.detail.clone(),
                            snippet: snippet.clone(),
                            candidate_safe_feedrate_mm_min,
                        });
                    }
                }
            }
        }
    }

    fn process_line(&mut self, raw: &str, line_no: usize, policy: &U1GcodeVerifyPolicy) {
        // Nearly every line of a print is one of these.
        let mut words = MoveWords::default();
        if words.read(raw, 0).is_some() {
            self.last_m109 = None;
            self.motion(&raw[..2], &words, line_no, policy);
            return;
        }
        // Only canonical, space-delimited linear and arc opcodes. Keep both
        // stages of checksum stripping and the full numeric/malformed parser.
        if matches!(raw.as_bytes(), [b'G', b'0'..=b'3', b' ', ..]) {
            let code = strip_line_number_and_checksum(strip_gcode_comments(raw));
            self.classic(code, line_no, policy);
            return;
        }
        let trimmed_raw = raw.trim();
        if let Some(after_semi) = trimmed_raw.strip_prefix(';') {
            let comment_body = after_semi.trim_start();
            let is = |start: &str| starts_any_case(comment_body, start);
            if let Some((key, val)) = comment_body.split_once(['=', ':'])
                && ["LAYER_HEIGHT", "HEIGHT", "LAYER HEIGHT"]
                    .iter()
                    .any(|name| key.trim().eq_ignore_ascii_case(name))
                && let Ok(h) = val.trim().parse::<f64>()
                && (0.01..=0.6).contains(&h)
            {
                self.layer_height = h;
                self.layer_height_known = true;
            }
            if is("CONFIG_BLOCK_START") {
                self.saw_slicer_config_headers = true;
            }
            if let Some((k, v)) = parse_slicer_header_kv(comment_body) {
                match known_key(k, &mut [0; 40]).unwrap_or_default() {
                    "initial_layer_line_width" => {
                        self.saw_slicer_config_headers = true;
                        self.initial_layer_line_width_raw = Some(v.to_owned());
                    }
                    "brim_type" => {
                        self.saw_slicer_config_headers = true;
                        self.brim_type = Some(v.to_ascii_lowercase());
                    }
                    "brim_width" => {
                        self.saw_slicer_config_headers = true;
                        if let Ok(bw) = v.parse::<f64>()
                            && bw.is_finite()
                        {
                            self.brim_width_mm = Some(bw);
                        }
                    }
                    "brim_object_gap" => {
                        self.saw_slicer_config_headers = true;
                        if let Ok(gap) = v.parse::<f64>()
                            && gap.is_finite()
                        {
                            self.brim_object_gap_mm = Some(gap);
                        }
                    }
                    "elefant_foot_compensation" => {
                        self.saw_slicer_config_headers = true;
                        if let Ok(ef) = v.parse::<f64>()
                            && ef.is_finite()
                        {
                            self.elefant_foot_compensation_mm = Some(ef);
                        }
                    }
                    "enable_support" => {
                        self.saw_slicer_config_headers = true;
                    }
                    _ => {}
                }
            }
            if is("CP TOOLCHANGE START") || is("CP TOOLCHANGE UNLOAD") {
                self.swap_travel.change(true);
            } else if is("CP TOOLCHANGE END") {
                self.swap_travel.change(false);
            }
            let is_marker = is_layer_marker(comment_body);
            self.beads.label(comment_body);
            self.note_structure(comment_body, line_no);
            self.note_finish_marker(trimmed_raw);
            let type_rest = strip_prefix_any_case(comment_body, "TYPE:")
                .or_else(|| strip_prefix_any_case(comment_body, "FEATURE:"))
                .map(upper_case);
            let type_rest = type_rest.as_deref();
            if let Some(open) = tower_block_marker(comment_body) {
                self.tower_blocks += usize::from(open);
                self.swap_travel.change(open);
                self.note_tower_block(open);
                self.support_layers.reset_role();
                if !open {
                    self.in_tower = false;
                    self.in_toolchange_ramming = false;
                }
            } else if is("CP TOOLCHANGE UNLOAD") {
                if self.in_tower || self.tower_block {
                    self.in_toolchange_ramming = true;
                    self.ramming_vol_mm3 = 0.0;
                }
            } else if is("WIPE_START")
                || is("WIPE_END")
                || is("CP TOOLCHANGE WIPE")
                || is("CP TOOLCHANGE END")
                || is("CP TOOLCHANGE LOAD")
            {
                self.in_toolchange_ramming = false;
            } else if let Some(role) = type_rest {
                self.in_tower = matches!(
                    role.split(';').next().unwrap_or_default().trim(),
                    "PRIME TOWER" | "WIPE TOWER"
                );
                if !self.in_tower {
                    self.in_toolchange_ramming = false;
                    self.swap_travel.change(false);
                }
            } else if is_marker {
                self.in_tower = false;
                self.in_toolchange_ramming = false;
            }
            if let Some(role) = type_rest {
                self.current_feature = features::FeatureKind::from_role(role);
                self.note_tower_label();
                self.footing.crosses_air = role.contains("BRIDGE") || role.contains("OVERHANG");
                self.beads.unnamed_after_brim = false;
                let outer_wall = role.contains("OUTER WALL") || role.contains("EXTERNAL PERIMETER");
                self.layer1_outer_walls += usize::from(outer_wall && self.current_layer == 1);
                self.tower_check.unmarked.start_run(outer_wall);
                self.support_layers.label(self.current_feature, role);
                let is_model = self.current_feature.is_model();
                self.settle_unnamed(is_model);
                self.saw_role = true;
                self.awaiting_role = false;
                self.in_excluded_feature_type = !is_model;
                self.in_body_after_startup |= is_model;
            } else if is_marker {
                self.settle_unnamed(true);
                self.note_tower_layer();
                self.end_bead_layer();
                self.current_layer += 1;
                self.restart_bed_z_mm = None;
                self.layer_step_mm = None;
                self.support_layers.next_layer(self.current_layer);
                self.in_body_after_startup = true;
                self.continue_feature();
            } else if is("MACHINE_START_GCODE_END") || is("END_START_GCODE")
            {
                self.in_body_after_startup = true;
                self.continue_feature();
            } else if self.current_layer == 0
                && (["MACHINE_START_GCODE", "PRIME LINE", "PURGE LINE"]
                    .iter()
                    .any(|name| upper_case(comment_body).contains(name))
                    || trimmed_raw.contains("画起始线"))
            {
                self.saw_startup_context = true;
                self.in_body_after_startup = false;
                self.continue_feature();
            }
        }
        if let Some(used_hdr) = parse_filament_used_header(raw, &self.declared.extra) {
            for t in 0..4 {
                if used_hdr[t] {
                    self.header_used_heads[t] = true;
                }
            }
        }
        if let Some(parsed) = parse_declared_nozzle_diameters_mm(raw) {
            match parsed {
                DeclaredNozzleParse::Malformed(reason) => {
                    self.declared_nozzle_malformed = true;
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "DECLARED_NOZZLE_MISMATCH",
                        reason,
                    );
                }
                DeclaredNozzleParse::Valid(parsed_nozzles) => {
                    if let Some(prev) = &self.declared_nozzles_mm {
                        let differs = prev.len() != parsed_nozzles.len()
                            || prev
                                .iter()
                                .zip(parsed_nozzles.iter())
                                .any(|(a, b)| (a - b).abs() > 1e-6);
                        if differs {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "DECLARED_NOZZLE_MISMATCH",
                                format!(
                                    "Conflicting duplicate '; nozzle_diameter =' declarations ({:?} mm vs {:?} mm).",
                                    prev, parsed_nozzles
                                ),
                            );
                        }
                    }
                    self.declared_nozzles_mm = Some(parsed_nozzles);
                }
            }
        }
        let raw_code = strip_gcode_comments(raw);
        if raw_code.is_empty() {
            return;
        }
        let code_part = strip_line_number_and_checksum(raw_code);
        if code_part.is_empty() {
            return;
        }
        let mut split_iter = code_part.splitn(2, char::is_whitespace);
        let upper_first = upper_case(split_iter.next().unwrap_or(""));
        let upper_first = upper_first.as_ref();
        let param_rest = split_iter.next().unwrap_or("").trim();
        // No macro below is a letter and a number, except the probe command `G29`.
        if matches!(upper_first.as_bytes(), [b'G' | b'M' | b'T', b'0'..=b'9', ..])
            && upper_first != "G29"
        {
            self.pickup_or_classic(upper_first, param_rest, code_part, line_no, policy);
            return;
        }
        if is_stray_setting(raw_code) {
            push_violation(
                &mut self.advisories,
                line_no,
                "STRAY_SETTING_LINE",
                format!(
                    "This line holds only {}, a setting with no command in front of it. The printer skips it, so it moves and heats nothing. A line break probably slipped into the start G-code, and the command it belongs to runs without this setting.",
                    raw_code.trim()
                ),
            );
            return;
        }
        if upper_first == "EXCLUDE_OBJECT_START" || upper_first == "EXCLUDE_OBJECT_END" {
            self.support_layers
                .scope(upper_first == "EXCLUDE_OBJECT_START", param_rest);
        }
        if upper_first == "EXCLUDE_OBJECT_DEFINE"
            && let Some(outline) = outline_bounds(param_rest)
        {
            deposition::grow_bounds(&mut self.exclude_bounds_mm, outline);
        }

        if matches!(
            upper_first,
            "SET_PRESSURE_ADVANCE"
                | "FLOW_APPLY_CALIBRATE_K"
                | "SM_PRINT_FLOW_CALIBRATE"
                | "SM_PRINT_EXTRUDER_PREHEAT"
                | "SM_PRINT_PREEXTRUDE_FILAMENT"
                | "SM_PRINT_AUTO_FEED"
        ) {
            let mut params = parse_klipper_params(param_rest);
            // `INDEX` is the slicer's filament number, so it can be above 3. `EXTRUDER` is a head.
            for (_, tool) in params.iter_mut().filter(|(key, _)| key == "INDEX") {
                match parse_strict_nonneg_int(tool).map(|t| self.home_of(t, line_no)) {
                    Some(Home::Slot(slot)) => *tool = slot.to_string(),
                    Some(Home::Shared) => {
                        if self.on_shared_head {
                            self.retract_debt_mm[SHARED_HEAD] = 0.0;
                            self.pos_x_known = false;
                            self.pos_y_known = false;
                        }
                        return;
                    }
                    Some(Home::Unlisted) | None => {}
                }
            }
            let head = match klipper_param_str(&params, "EXTRUDER")
                .or_else(|| klipper_param_str(&params, "INDEX"))
            {
                Some(name) => match extruder_index(name) {
                    Some(h) => h,
                    None => {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "INVALID_TOOL_INDEX",
                            format!("Invalid extruder {name} for {upper_first}."),
                        );
                        return;
                    }
                },
                None => self.active_phys_tool,
            };
            match upper_first {
                "SET_PRESSURE_ADVANCE" => {
                    let advance = klipper_param_f64(&params, "ADVANCE");
                    let tool = if head == self.active_phys_tool {
                        self.active_logical_tool
                    } else {
                        policy
                            .logical_to_physical_map
                            .iter()
                            .position(|&h| h == head)
                            .unwrap_or(head)
                    };
                    // Orca sets zero for the purge on the prime tower. That is not the bug.
                    if advance.is_some_and(|value| value != 0.0)
                        && self.declared.pa_off[tool]
                        && !self.on_shared_head
                    {
                        let (heads, _, times) =
                            self.pa_unasked.get_or_insert(([false; 4], line_no, 0));
                        heads[head] = true;
                        *times += 1;
                    }
                    if advance == Some(0.0)
                        && (self.in_tower || self.tower_block)
                        && (self.calibrated[head] || self.pa_value[head].is_some())
                    {
                        let printed = self.heads[head].deposited_mm3;
                        self.pa_reset[head].get_or_insert((line_no, printed));
                    } else if let Some(value) = advance.filter(|v| *v > 0.0)
                        && self.pa_reset[head].is_some()
                        // A loaded calibration is a number this file never shows, so only loading it
                        // again restores it.
                        && self.pa_value[head].map_or(!self.calibration_applied[head], |prior| prior == value)
                    {
                        self.finish_pa_reset(head, Some(line_no));
                        self.pa_value[head] = Some(value);
                    } else if self.calibration_applied[head]
                        && klipper_param_str(&params, "ADVANCE").is_some()
                    {
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "PA_AUTHORITY_CONFLICT",
                            format!(
                                "Pressure advance overrides the saved calibration this file loaded on Head {}.",
                                head + 1
                            ),
                        );
                    }
                    if self.pa_reset[head].is_none() && advance.is_some() {
                        self.pa_value[head] = advance.filter(|v| *v > 0.0);
                    }
                }
                "SM_PRINT_EXTRUDER_PREHEAT" => {
                    if let Some(target) = klipper_param_f64(&params, "TEMP") {
                        self.set_target(head, target, false, line_no);
                    } else {
                        self.confirmed_temp_c[head] = None;
                        self.heat.forget(head);
                        push_violation(
                            &mut self.violations,
                            line_no,
                            "INVALID_MOTION_PARAM",
                            "Preheat requires a temperature.".into(),
                        );
                    }
                }
                "SM_PRINT_PREEXTRUDE_FILAMENT" | "SM_PRINT_AUTO_FEED" => {
                    if upper_first == "SM_PRINT_PREEXTRUDE_FILAMENT" {
                        if policy.require_heat_before_extrude
                            && !self.prime_waits(head, &params, line_no, policy)
                            && !self.heat_confirmed(head)
                        {
                            if head == self.active_phys_tool {
                                self.plan_wait(line_no);
                            }
                            self.report_cold(
                                line_no,
                                head,
                                &format!("Head {} primes", head + 1),
                                policy,
                            );
                        }
                        // Official Snapmaker U1 firmware primes each head once per print;
                        // Snapmaker Orca emits SM_PRINT_PREEXTRUDE_FILAMENT on every switch
                        // to a non-initial head while still pairing G1 E-10 on park with
                        // G1 E10 F1800 on resume. Only clear retract_debt on the first prime.
                        if !self.preextruded[head] {
                            self.preextruded[head] = true;
                            self.pos_x_known = false;
                            self.pos_y_known = false;
                            self.retract_debt_mm[head] = 0.0;
                        }
                    } else {
                        self.retract_debt_mm[head] = 0.0;
                    }
                }
                // U1 firmware 1.2.0 to 2.2.0 lets only one of these two win. With flow calibration
                // on, `extruder.py` ignores `SET_PRESSURE_ADVANCE` for the whole print. With it off,
                // `print_stats.py` returns before calibrating, so this line restores nothing either.
                "SM_PRINT_FLOW_CALIBRATE" => {
                    self.pa_value[head] = None;
                    self.calibrated[head] = true;
                }
                // `FLOW_APPLY_CALIBRATE_K` loads the saved value whatever that setting says.
                _ => {
                    self.finish_pa_reset(head, Some(line_no));
                    self.pa_value[head] = None;
                    self.calibrated[head] = true;
                    self.calibration_applied[head] = true;
                }
            }
            return;
        }

        if is_undocumented_heater_cmd(upper_first) {
            self.undocumented_heat(upper_first, &parse_klipper_params(param_rest), line_no);
            return;
        }
        if self.total_extruding_moves == 0 && is_print_option(upper_first, param_rest) {
            return;
        }
        if upper_first == "SET_VELOCITY_LIMIT" {
            let params = parse_klipper_params(param_rest);
            self.heat.limits(
                klipper_param_f64(&params, "ACCEL"),
                klipper_param_f64(&params, "SQUARE_CORNER_VELOCITY"),
            );
            if klipper_param_str(&params, "MINIMUM_CRUISE_RATIO").is_some()
                && !self
                    .advisories
                    .counts
                    .contains_key("FIRMWARE_CRUISE_RATIO_INFO")
            {
                push_violation(
                    &mut self.advisories,
                    line_no,
                    "FIRMWARE_CRUISE_RATIO_INFO",
                    "Current Snapmaker U1 Klipper parses MINIMUM_CRUISE_RATIO. Check support on older firmware builds.".into(),
                );
            }
            return;
        }
        if upper_first == "TEMPERATURE_WAIT" {
            let params = parse_klipper_params(param_rest);
            if let Some(sensor) = klipper_param_str(&params, "SENSOR")
                && let Some(min_t) = klipper_param_f64(&params, "MINIMUM")
            {
                let head = extruder_index(sensor);
                let target = match head {
                    Some(h) => self.temp_target[h],
                    None if sensor.eq_ignore_ascii_case("heater_bed") => self.current_bed_temp_c,
                    _ => return,
                };
                if target <= 0.0 || target < min_t {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "WAIT_WITHOUT_HEAT",
                        format!("{sensor} target {target:.1} C cannot reach {min_t:.1} C."),
                    );
                } else if let Some(h) = head {
                    // A sensor threshold only proves the lower bound, not the target.
                    self.confirmed_temp_c[h] =
                        Some(self.confirmed_temp_c[h].unwrap_or(0.0).max(min_t));
                    self.heat.reached(h, min_t);
                }
            }
            return;
        }
        if upper_first == "TURN_OFF_HEATERS" {
            // Klipper `heaters.py:567-576`: shuts off all heaters immediately.
            self.set_bed_target(0.0, line_no);
            self.temp_target = [0.0; 4];
            self.confirmed_temp_c = [None; 4];
            for h in 0..4 {
                self.heat.set_target(h, 0.0, false);
            }
            return;
        }
        if upper_first == "SET_HEATER_TEMPERATURE" {
            let params = parse_klipper_params(param_rest);
            if let Some(heater) = klipper_param_str(&params, "HEATER") {
                let target = klipper_param_f64(&params, "TARGET").unwrap_or(0.0);
                let h_upper = heater.trim().to_ascii_uppercase();
                if h_upper == "HEATER_BED" {
                    self.set_bed_target(target, line_no);
                } else if let Some(phys) = extruder_index(heater) {
                    self.set_target(phys, target, false, line_no);
                }
            }
            return;
        }
        if upper_first == "SET_PRINT_STATS_INFO" {
            let params = parse_klipper_params(param_rest);
            if let Some(total) = klipper_param_i64(&params, "TOTAL_LAYER").filter(|&v| v >= 1) {
                self.declared_layers.insert(total as usize);
            }
            if let Some(layer) = klipper_param_i64(&params, "CURRENT_LAYER").filter(|&v| v >= 1) {
                self.in_body_after_startup = true;
                if let Some(prev) = self.stats_layer
                    && layer as usize > prev + 1
                {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "LAYER_SEQUENCE_GAP",
                        format!(
                            "The layer index jumps from {prev} to {layer}. Layers are missing from this file."
                        ),
                    );
                }
                // Keep Orca's layer comments authoritative for preview indexing.
                self.stats_layer = Some(layer as usize);
            }
            return;
        }

        if matches!(
            upper_first,
            "PRINT_START"
                | "START_PRINT"
                | "INNER_PRINT_START"
                | "DETECT_BED_PLATE"
                | "ROUGHLY_CLEAN_NOZZLE"
                | "ROUGHLY_CLEAN_NOZZLE_WITH_DISCARD"
                | "FINELY_CLEAN_NOZZLE_STAGE_1"
                | "FINELY_CLEAN_NOZZLE_STAGE_2"
                | "WAIT_CHAMBER_TEMP"
        ) {
            self.saw_startup_context = true;
            if matches!(
                upper_first,
                "PRINT_START" | "START_PRINT" | "INNER_PRINT_START"
            ) {
                self.in_body_after_startup = false;
                self.start_heats_bed |= param_rest.to_ascii_uppercase().contains("BED");
            }
            return;
        }
        if is_calibration_probing_cmd(upper_first) {
            self.saw_startup_context = true;
            if upper_first == "BED_MESH_CALIBRATE" {
                let params = parse_klipper_params(param_rest);
                self.adaptive_mesh = ["MESH_MIN", "MESH_MAX"]
                    .iter()
                    .all(|key| klipper_param_str(&params, key).is_none());
            }
            if self.max_deposited_z > MIN_OCCUPIED_Z_MM || self.total_extruding_moves > 0 {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "UNSAFE_MIDPRINT_CALIBRATION",
                    format!(
                        "{} initiates bed/probe calibration after material has already been deposited (max_deposited_z={:.2} mm).",
                        upper_first, self.max_deposited_z
                    ),
                );
            }
            return;
        }
        if is_exact_idle_or_discard_macro(upper_first) {
            self.saw_startup_context = true;
            // Snapmaker `extruder.py:1730-1771` & stock Orca start lines 93-94:
            // Z_OFFSET is conditional on destination, so track dual bounds `[last_z, last_z + z_hi_offset]`
            // (conservative lower bound for collision clearance + conservative upper bound for max-Z envelope!).
            let params = parse_klipper_params(param_rest);
            for key in ["X_OFFSET", "Y_OFFSET", "Z_OFFSET"] {
                if klipper_param_str(&params, key).is_some()
                    && klipper_param_f64(&params, key).is_none()
                {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_MOTION_PARAM",
                        format!("{} has malformed {} parameter.", upper_first, key),
                    );
                }
            }
            let x_off = klipper_param_f64(&params, "X_OFFSET").unwrap_or(0.0);
            let y_off = klipper_param_f64(&params, "Y_OFFSET").unwrap_or(0.0);
            if x_off.abs() > 10.0 || y_off.abs() > 10.0 {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "{} X_OFFSET={:.2} Y_OFFSET={:.2} exceeds qualified U1 dock offset bounds [-10..+10 mm].",
                        upper_first, x_off, y_off
                    ),
                );
            }
            let z_off = klipper_param_f64(&params, "Z_OFFSET").unwrap_or(0.0);
            let mut conservative_z = self.last_z;
            if z_off.abs() > 1e-9 && self.pos_z_known {
                let nz = self.last_z + z_off;
                let nz_hi = self.last_z + self.pos_z_hi_delta + z_off.max(0.0);
                if nz < policy.bed_min_z - 0.01 || nz_hi > policy.bed_max_z + 0.01 {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "OUT_OF_ENVELOPE",
                        format!(
                            "{} Z_OFFSET={:.2} moves Z into [{:.2}..{:.2}] outside U1 qualified bounds [{:.2}..{:.2}].",
                            upper_first,
                            z_off,
                            nz.min(self.last_z),
                            nz_hi,
                            policy.bed_min_z,
                            policy.bed_max_z
                        ),
                    );
                }
                if z_off < 0.0 {
                    self.pos_z_hi_delta += -z_off;
                    conservative_z = nz;
                    self.last_z = nz;
                } else {
                    self.pos_z_hi_delta += z_off;
                }
            } else if z_off < -0.01 && !self.pos_z_known {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "OUT_OF_ENVELOPE",
                    format!(
                        "{} Z_OFFSET={:.2} commands negative Z shift from unknown Z.",
                        upper_first, z_off
                    ),
                );
            }
            if self.max_deposited_z > MIN_OCCUPIED_Z_MM
                && (!self.pos_z_known
                    || conservative_z + FLOAT_BOUNDARY_EPS_MM < self.max_deposited_z + 0.50)
            {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "TRAVEL_THROUGH_DEPOSITED_PART",
                    format!(
                        "{} sweeps XY to dock idle position while Z ({:.2} mm, known={}) is not safely above deposited height {:.2} mm.",
                        upper_first, conservative_z, self.pos_z_known, self.max_deposited_z
                    ),
                );
            }
            self.pos_x_known = false;
            self.pos_y_known = false;
            return;
        }
        if is_unsupported_motion_or_extrusion_cmd(upper_first) {
            let code = if upper_first.contains("EXTRUDER") && !upper_first.starts_with("MOVE_TO_") {
                "UNSUPPORTED_EXTRUSION_OVERRIDE"
            } else {
                "UNSUPPORTED_MOTION_COMMAND"
            };
            push_violation(
                &mut self.violations,
                line_no,
                code,
                format!(
                    "{} performs unverified physical motion or extrusion scaling and is rejected by Drawplate.",
                    upper_first
                ),
            );
            return;
        }
        if upper_first == "SAVE_GCODE_STATE" {
            // Klipper `gcode_move.py:274-290`: snapshot modal state, offsets, and physical coordinates.
            let params = parse_klipper_params(param_rest);
            let name = klipper_param_str(&params, "NAME")
                .unwrap_or("default")
                .to_string();
            self.saved_states.insert(
                name,
                SavedGcodeState {
                    abs_xyz: self.abs_xyz,
                    abs_e: self.abs_e,
                    speed_factor: self.speed_factor,
                    extrude_factor: self.extrude_factor,
                    feed_mm_min: self.feed_mm_min,
                    base_x: self.base_x,
                    base_y: self.base_y,
                    base_z: self.base_z,
                    last_x: self.last_x,
                    last_y: self.last_y,
                    last_z: self.last_z,
                    pos_z_hi_delta: self.pos_z_hi_delta,
                    base_z_hi_delta: self.base_z_hi_delta,
                    saved_active_e: self.last_e[self.active_phys_tool],
                    pos_x_known: self.pos_x_known,
                    pos_y_known: self.pos_y_known,
                    pos_z_known: self.pos_z_known,
                },
            );
            return;
        }

        match upper_first {
            "PRINT_END" | "END_PRINT" | "INNER_PRINT_END" | "CANCEL_PRINT"
            | "SDCARD_RESET_FILE" => {
                self.note_job_end(upper_first, line_no, "ends the print");
            }
            "SET_STEPPER_ENABLE" => self.stepper_enable(param_rest, line_no),
            "SENSORLESS_HOME_Z" => {
                self.note_homed();
                self.home_z();
            }
            "RESTORE_GCODE_STATE" => self.restore(param_rest, line_no, policy),
            "SET_GCODE_OFFSET" => self.offset(param_rest, line_no, policy),
            _ => self.pickup_or_classic(upper_first, param_rest, code_part, line_no, policy),
        }
    }
}
