//! The short way for a printed line that follows one like it.
//!
//! `motion` and `flow` ask some two hundred questions about every line. Nearly all of them are about the
//! state of the printer, and most of a print is long runs of lines with nothing but X, Y and E, which
//! leave that state alone. So when a printed line has passed every check, it opens a lane. The next line
//! may take it, and then only what depends on that line itself is looked at: where it ends, how long it
//! is, how much it pushes out and what it lands on.
//!
//! A line never fails in the lane. One that could be anything but ordinary goes the long way, and
//! every limit here is at least as strict as the one it stands for. Any other command closes the lane.
//!
//! Whoever adds a check to `motion` or `flow` has to decide what it means here:
//! - It depends on the state alone: nothing to do if it reports a finding, because then no lane opens.
//! - It keeps something for later, or depends on the line: `open_lane` or `take_lane` needs it too.

use super::*;

/// Shorter lines have rules of their own.
const SHORTEST_MM: f64 = 1e-4;

#[derive(Clone, Copy)]
pub(super) struct Lane {
    /// Speed as commanded, and as the flow counts it.
    speed_mm_s: f64,
    feed_mm_s: f64,
    /// No limit on the flow is below this.
    most_flow_mm3_s: f64,
    /// Nor any limit on the plastic for each mm of the way.
    most_mm2: f64,
    feature: features::FeatureKind,
    is_model: bool,
    /// The support ledger follows these lines.
    in_support_ledger: bool,
    sets_flow_factor: bool,
}

fn on_plate(x: f64, y: f64, policy: &U1GcodeVerifyPolicy) -> bool {
    x >= policy.bed_min_x - 0.01
        && x <= policy.bed_max_x + 0.01
        && y >= policy.bed_min_y - 0.01
        && y <= policy.bed_max_y + 0.01
}

impl Replay {
    /// After the long way for the move `m`. `no_finding` says that nothing at all was reported for it.
    #[inline(never)]
    pub(super) fn open_lane(&mut self, m: &Move, no_finding: bool, policy: &U1GcodeVerifyPolicy) {
        let h = self.active_phys_tool;
        let printed = m.net_deposition_e > 1e-9
            && m.sz == m.nz
            && (m.nx - m.sx).abs().max((m.ny - m.sy).abs()) > SHORTEST_MM;
        let plain_state = self.spatial == Spatial::Heights
            && self.recorder.is_none()
            && self.patches.is_none()
            && self.abs_xyz
            && self.pos_x_known
            && self.pos_y_known
            && self.pos_z_known
            && self.pos_z_hi_delta == 0.0
            && self.retract_debt_mm[h] == 0.0
            && !self.in_toolchange_ramming;
        // Each of these can still end in a finding or change its mind on a later line.
        let nothing_open = self.job_end.is_none()
            && self.bed_drop_pending.is_none()
            && !self.footing.follows_a_push();
        if m.is_arc
            || !no_finding
            || !printed
            || !plain_state
            || !nothing_open
            || !on_plate(m.nx, m.ny, policy)
        {
            return;
        }
        let nozzle_mm = policy.heads[h]
            .diameter_um
            .map_or(0.4, |um| f64::from(um) / 1000.0);
        let cap = self.declared.flow_caps[h];
        let most_flow_mm3_s = if self.on_shared_head || cap <= 0.0 {
            f64::INFINITY
        } else {
            cap.min(self.declared.usual_cap[h].unwrap_or(cap))
        };
        let in_body = (!self.saw_startup_context || self.in_body_after_startup) && !self.tower_block;
        self.lane = Some(Lane {
            speed_mm_s: self.feed_mm_min / 60.0 * self.speed_factor,
            feed_mm_s: ((self.feed_mm_min / 60.0) * self.speed_factor).max(0.01),
            most_flow_mm3_s,
            // The firmware refuses thicker lines, and `check_landing` and `note_bead` look at them.
            most_mm2: (4.0 * nozzle_mm * nozzle_mm).min(self.too_thick_mm2()) * (1.0 - 1e-9),
            feature: self.deposited_feature(),
            is_model: in_body && !self.in_excluded_feature_type,
            in_support_ledger: in_body && !self.in_tower && self.support_layers.has_role(),
            sets_flow_factor: self
                .declared
                .sets_flow_factor(self.active_logical_tool, self.extrude_factor),
        });
    }

    /// Does everything the long way does for this line. `false` when it did nothing, and the line has to
    /// go the long way.
    #[inline(always)]
    pub(super) fn take_lane(
        &mut self,
        raw: &str,
        words: &MoveWords,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) -> bool {
        let Some(lane) = &self.lane else {
            return false;
        };
        let straight = matches!(raw.as_bytes(), [_, b'0' | b'1', ..]);
        let Some(e_word) = words.get('E').filter(|_| straight && words.only_xye()) else {
            return false;
        };
        let (h, tool) = (self.active_phys_tool, self.active_logical_tool);
        let (sx, sy, z) = (self.last_x, self.last_y, self.last_z);
        let nx = words.get('X').map_or(sx, |x| x + self.base_x);
        let ny = words.get('Y').map_or(sy, |y| y + self.base_y);
        let (mm, last_e) = self.filament_step(e_word);
        let (dx, dy) = (nx - sx, ny - sy);
        let length_mm = (dx * dx + dy * dy).sqrt();
        let mm3 = mm * FILAMENT_175_AREA_MM2;
        let flow = mm3 / (length_mm / lane.feed_mm_s);
        // Written so that anything that is not a number goes the long way.
        let ordinary = mm > 1e-9
            && dx.abs().max(dy.abs()) > SHORTEST_MM
            && mm3 <= lane.most_mm2 * length_mm
            && flow <= lane.most_flow_mm3_s
            && on_plate(nx, ny, policy);
        if !ordinary {
            return false;
        }

        self.last_e[h] = last_e;
        self.retract_words[h] = 1;
        self.heat.line([dx, dy, 0.0], mm, lane.speed_mm_s);
        self.total_extruding_moves += 1;
        self.pushed_mm[tool] += mm;
        if lane.sets_flow_factor {
            let left_out = mm / self.extrude_factor - mm;
            self.flow_factor_mm += left_out;
            self.pushed_mm[tool] += left_out;
        }
        let head = &mut self.heads[h];
        head.extruding_moves += 1;
        head.deposited_mm3 += mm3;
        if lane.is_model {
            head.moving_deposited_mm3 += mm3;
        }
        head.peak_flow_mm3_s = head.peak_flow_mm3_s.max(flow);
        head.peak_moving_flow_mm3_s = head.peak_moving_flow_mm3_s.max(flow);
        let unclassified = &mut self.unclassified_line[h];
        let volumes = &mut self.feature_extrusion[h];
        features::add(volumes, unclassified, lane.feature, mm3, line_no);
        if lane.in_support_ledger {
            let movement = Move {
                is_arc: false,
                prev_x_known: true,
                prev_y_known: true,
                prev_z_known: true,
                prev_pos_z_hi_delta: 0.0,
                nx,
                ny,
                nz: z,
                sx,
                sy,
                sz: z,
                raw_delta_e: mm,
                net_deposition_e: mm,
                repaid_debt: 0.0,
            };
            let feature = lane.feature;
            self.support_layers
                .deposit(feature, h, line_no, movement, true);
        }
        self.deposit_line([sx, sy, z], [nx, ny, z], 0.0, true, line_no, policy);
        (self.last_x, self.last_y) = (nx, ny);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::showcase::{ShowcaseGcodeVariant, build_showcase_nozzle_caddy_gcode};

    /// Everything a printed line can change, to the last bit.
    fn state(r: &mut Replay) -> String {
        let totals = (r.violations.total, r.advisories.total, r.total_extruding_moves);
        let place = [r.last_x, r.last_y, r.last_z, r.max_deposited_z, r.feed_mm_min];
        let filament = (r.last_e, r.retract_debt_mm, r.retract_words, r.pushed_mm);
        let sums = [r.start_repaid_mm, r.flow_factor_mm, r.ramming_vol_mm3];
        let spots = (r.stationary_forgiven_dust_mm, r.lowest_deposit_mm, r.near_bed);
        let flows = (r.flow_at_limit, r.flow_unproven, r.unclassified_line);
        let layer1 = (r.layer1_model_heads, r.layer1_bounds_mm, r.layer1_tower_bounds_mm);
        let bed = (r.layer1_bed_temp_c, r.active_bed_temp_high_c, &r.bed_last_layer);
        let overhang = (
            r.overhang_unsupported_total_area_mm2,
            r.overhang_unsupported_low_z_area_mm2,
            r.overhang_first_line,
        );
        let heat = [0, 1, 2, 3].map(|h| (r.heat.least_c(h), r.heat.heating_for_s(h)));
        format!(
            "{totals:?} {place:?} {filament:?} {sums:?} {spots:?} {flows:?} {layer1:?} {bed:?} \
             {overhang:?} {heat:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            r.feature_extrusion,
            r.print_changes,
            r.used_logical_phys_pairs,
            r.last_model_layer,
            r.printed_brim,
            r.job_end,
            serde_json::to_string(&r.heads).unwrap(),
        )
    }

    /// How many lines took the lane. The other replay gets each line through `process`, which never
    /// takes it.
    fn compare(gcode: &str) -> usize {
        let file = FileSettings::read(gcode);
        let (policy, support) = crate::profiles::auto_policy_from_gcode(gcode).with_settings(&file);
        let replay = || {
            let mut replay = Replay::build(&policy, support, false, Spatial::Heights);
            replay.read_declarations(gcode, &policy);
            replay
        };
        let (mut short, mut long, mut taken) = (replay(), replay(), 0);
        for (at, line) in gcode.split_inclusive('\n').enumerate() {
            let open = short.lane.is_some();
            let useful = short.feed(line, &policy);
            // A line in the lane leaves it as it was, and nothing else can keep it open.
            taken += usize::from(open && short.lane_was_taken);
            long.total_lines += 1;
            long.process(line.trim_end_matches(['\n', '\r']), at + 1, &policy);
            assert!(long.lane.is_none());
            assert_eq!(useful, long.spatial != Spatial::Retry, "{at} {line}");
            if !useful {
                return taken;
            }
            if at % 50 == 0 {
                assert_eq!(state(&mut short), state(&mut long), "line {} {line}", at + 1);
            }
        }
        assert_eq!(state(&mut short), state(&mut long));
        let report = |r: Replay| serde_json::to_string(&r.finish(&policy)).unwrap();
        assert_eq!(report(short), report(long));
        taken
    }

    #[test]
    fn the_lane_gives_the_same_report_on_whole_files() {
        for variant in [
            ShowcaseGcodeVariant::NozzleCaddyClean,
            ShowcaseGcodeVariant::NozzleCaddyTpuSpike,
        ] {
            let gcode = build_showcase_nozzle_caddy_gcode(variant);
            // It repeats its F on every line, and a line with an F goes the long way.
            assert_eq!(compare(&gcode), 0);
            let mut feed = "";
            let mut as_slicers_write = String::new();
            for line in gcode.lines() {
                let kept = match line.split_once(" F") {
                    Some((start, f)) if start.contains(" E") && f == feed => start,
                    Some((_, f)) => {
                        feed = f;
                        line
                    }
                    None => line,
                };
                as_slicers_write += kept;
                as_slicers_write.push('\n');
            }
            let taken = compare(&as_slicers_write);
            assert!(taken > 1_000, "{taken}");
        }
    }

    /// Runs of printed lines with every kind of command between them, and with lines that are
    /// almost ordinary.
    #[test]
    fn the_lane_changes_no_bit_whatever_stands_between_the_lines() {
        const BETWEEN: [&str; 54] = [
            "G1 F600",
            "G1 F1200.5",
            "G1 F9000",
            "G1 F60000",
            "G1 F0",
            "G1 E-0.8 F1800",
            "G1 E0.8 F1800",
            "G1 E0.80001",
            "G1 E2",
            "G1 E4",
            "G1 X30 Y30",
            "G0 X60 Y60 F9000",
            "G1 X271.9 Y100 E0.5",
            "G1 X100 Y272.5 E0.5",
            "G1 X100 Y200 E9",
            "G2 X50 Y50 I5 J5 E1",
            "G1 X50 Y50 E0.4 S1",
            "G92 E0",
            "G92 X10",
            "M82",
            "M83",
            "G91\nG90",
            "M220 S50",
            "M220 S100",
            "M221 S95",
            "M221 S100",
            "M104 S0",
            "M104 S200",
            "M109 S220",
            "M106 S255",
            "M140 S40",
            "M140 S60",
            "M84",
            "T1\nM109 S220",
            "T0",
            "SET_VELOCITY_LIMIT ACCEL=5000",
            "SET_PRESSURE_ADVANCE ADVANCE=0",
            "SET_GCODE_OFFSET Z=0.05",
            "SET_GCODE_OFFSET Z=0",
            ";TYPE:Outer wall",
            ";TYPE:Overhang wall",
            ";TYPE:Bridge",
            ";TYPE:Top surface",
            ";TYPE:Support",
            ";TYPE:Support interface",
            ";TYPE:Prime tower",
            ";TYPE:Brim",
            ";TYPE:Strange new thing",
            ";WIDTH:0.42\n;HEIGHT:0.2",
            ";WIDTH:0.1\n;HEIGHT:0.1",
            "; CP TOOLCHANGE START\n; CP TOOLCHANGE WIPE",
            "; CP TOOLCHANGE END",
            "EXCLUDE_OBJECT_START NAME=a",
            "EXCLUDE_OBJECT_END NAME=a",
        ];
        const SETTINGS: &str = "; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\n\
            ; filament_max_volumetric_speed = 12,9\n; layer_height = 0.2\n";
        let mut seed = 77_u64;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        let mut taken = 0;
        for file in 0..160 {
            let mut gcode = String::from("M140 S60\nG90\nM83\nG28\nT0\nM109 S220\nG1 Z0.2 F600\n");
            let (mut x, mut y, mut layer) = (50.0, 50.0, 0);
            for _ in 0..pick(60) + 20 {
                if pick(9) == 0 {
                    layer += 1;
                    let z = f64::from(layer) * 0.2 + 0.2;
                    gcode += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\nG1 Z{z:.1}\n");
                }
                // Mostly commands of the first kinds, which leave the file a healthy one.
                let kinds = if pick(3) == 0 { BETWEEN.len() } else { 9 };
                gcode += BETWEEN[pick(kinds)];
                gcode.push('\n');
                for _ in 0..pick(16) {
                    let (dx, dy) = match pick(12) {
                        0 => (0.0, pick(9000) as f64 * 1e-3),
                        1 => (pick(9000) as f64 * 1e-3, 0.0),
                        2 => (pick(4) as f64 * 1e-3, 0.0),
                        3 => (pick(40) as f64 - 20.0, pick(40) as f64 - 20.0),
                        _ => (pick(2000) as f64 * 1e-3 - 1.0, pick(2000) as f64 * 1e-3 - 1.0),
                    };
                    (x, y) = ((x + dx).clamp(20.0, 250.0), (y + dy).clamp(20.0, 250.0));
                    let per_mm = [0.033, 0.033, 0.033, 0.0332, 0.1, 0.3][pick(6)];
                    let e = dx.hypot(dy) * per_mm;
                    gcode += &match pick(24) {
                        0 => format!("G1 X{x:.3} E{e:.5}\n"),
                        1 => format!("G1 Y{y:.3} E{e:.5}\n"),
                        2 => format!("G1 X{x:.3} Y{y:.3}\n"),
                        3 => format!("G0 X{x:.3} Y{y:.3} E{e:.5} ; note\n"),
                        4 => format!("G1 X{x:.3} Y{y:.3} E{e:.4} F{}\n", 600 + pick(9000)),
                        5 => format!("G1 X{x:.3} Y{y:.3} E-{e:.5}\n"),
                        _ => format!("G1 X{x:.3} Y{y:.3} E{e:.5}\n"),
                    };
                }
            }
            if file % 2 == 0 {
                gcode += SETTINGS;
            }
            if file % 4 < 2 {
                gcode += "; enable_support = 0\n";
            }
            taken += compare(&gcode);
        }
        assert!(taken > 10_000, "{taken}");
    }
}
