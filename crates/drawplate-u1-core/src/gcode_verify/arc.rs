use super::*;

/// The U1 splits arcs into steps of 0.5 mm. Read from a live U1 on firmware 2.1.2, see
/// `fixtures/u1/u1_gcode_arcs_live.json`, and the same in the stock 2.1.0 `printer.cfg` line 371
/// (`[gcode_arcs]` `resolution: 0.5`). An arc under two steps long is driven as one straight chord.
const U1_ARC_STEP_MM: f64 = 0.5;
const MAX_ARC_CHORDS: usize = 16_384;

/// How many chords the firmware drives for a path this long, before the limit.
fn chord_count(travel_mm: f64) -> usize {
    (travel_mm / U1_ARC_STEP_MM).floor().max(1.0) as usize
}

impl Replay {
    /// Path distance, swept bounding box and sampled points of a `G2` (clockwise) or `G3` move.
    #[inline(never)]
    pub(super) fn trace_arc(
        &mut self,
        clockwise: bool,
        words: &MoveWords,
        movement: Move,
        line_no: usize,
    ) -> Path {
        let Move {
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
            ..
        } = movement;
        let mut dist = 0.0f64;
        let mut seg_min_x = sx.min(nx);
        let mut seg_max_x = sx.max(nx);
        let mut seg_min_y = sy.min(ny);
        let mut seg_max_y = sy.max(ny);
        let mut seg_min_z = sz.min(nz);
        let mut seg_max_z = sz.max(nz);
        let mut arc_points: Vec<[f64; 3]> = Vec::new();
        let mut arc_klipper_chords: Vec<[f64; 3]> = Vec::new();
        let mut arc_points_hi: Vec<[f64; 3]> = Vec::new();
        let mut arc_klipper_chords_hi: Vec<[f64; 3]> = Vec::new();
        let mut one_chord_arc_mm = None;

        // Klipper `gcode_arcs.py:64-165`
        if !self.abs_xyz {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_ARC",
                "G2/G3 does not support relative move mode (G91).".into(),
            );
        }
        if words.has('R') {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_ARC",
                "G2/G3 does not support R radius moves on Snapmaker U1 Klipper.".into(),
            );
        }
        let plane_known = match self.arc_plane {
            ArcPlane::Xy => prev_x_known && prev_y_known,
            ArcPlane::Xz => prev_x_known && prev_z_known,
            ArcPlane::Yz => prev_y_known && prev_z_known,
        };
        if !plane_known {
            push_violation(
                &mut self.violations,
                line_no,
                "UNKNOWN_ORIGIN_MOTION",
                format!(
                    "T{} executes G2/G3 arc with unreferenced plane origin.",
                    self.active_phys_tool
                ),
            );
        }
        // Exact Snapmaker Klipper `gcode_arcs.py:115-165`: plan arc in G-code coordinates
        // (`g_start = phys - base`, `g_end = commanded_word ?? g_start`) before transforming
        // generated points into physical coordinates (`g_pt + base`)!
        let g_sx = self.last_x - self.base_x;
        let g_sy = self.last_y - self.base_y;
        let g_sz = self.last_z - self.base_z;
        let g_nx = if self.abs_xyz {
            words.get('X').unwrap_or(g_sx)
        } else {
            nx - self.base_x
        };
        let g_ny = if self.abs_xyz {
            words.get('Y').unwrap_or(g_sy)
        } else {
            ny - self.base_y
        };
        let g_nz = if self.abs_xyz {
            words.get('Z').unwrap_or(g_sz)
        } else {
            nz - self.base_z
        };
        let (
            off_a,
            off_b,
            start_a,
            start_b,
            end_a,
            end_b,
            start_h,
            end_h,
            base_a,
            base_b,
            base_h,
        ) = match self.arc_plane {
            ArcPlane::Xy => (
                words.get('I').unwrap_or(0.0),
                words.get('J').unwrap_or(0.0),
                g_sx,
                g_sy,
                g_nx,
                g_ny,
                g_sz,
                g_nz,
                self.base_x,
                self.base_y,
                self.base_z,
            ),
            ArcPlane::Xz => (
                words.get('I').unwrap_or(0.0),
                words.get('K').unwrap_or(0.0),
                g_sx,
                g_sz,
                g_nx,
                g_nz,
                g_sy,
                g_ny,
                self.base_x,
                self.base_z,
                self.base_y,
            ),
            ArcPlane::Yz => (
                words.get('J').unwrap_or(0.0),
                words.get('K').unwrap_or(0.0),
                g_sy,
                g_sz,
                g_ny,
                g_nz,
                g_sx,
                g_nx,
                self.base_y,
                self.base_z,
                self.base_x,
            ),
        };
        let r = (off_a * off_a + off_b * off_b).sqrt();
        const MAX_ARC_RADIUS_MM: f64 = 10_000.0;
        if !r.is_finite() || r <= 1e-9 {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_ARC",
                "G2/G3 requires non-zero IJ/IK/JK center offset.".into(),
            );
        } else if r > MAX_ARC_RADIUS_MM {
            push_violation(
                &mut self.violations,
                line_no,
                "INVALID_ARC",
                format!(
                    "G2/G3 radius {:.1} mm exceeds safe Klipper arc limit ({:.0} mm).",
                    r, MAX_ARC_RADIUS_MM
                ),
            );
        } else {
            let ca = start_a + off_a;
            let cb = start_b + off_b;
            let r_end = ((end_a - ca).powi(2) + (end_b - cb).powi(2)).sqrt();
            if (r - r_end).abs() > 0.05 {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_ARC",
                    format!(
                        "G2/G3 start radius {:.3} mm disagrees with commanded endpoint radius {:.3} mm.",
                        r, r_end
                    ),
                );
            }
            // Exact Snapmaker Klipper `gcode_arcs.py:115-165`: construct radius vector directly
            // from negated commanded offsets `(-off_a, -off_b)` in G-code coordinate space!
            let r_vec_a = -off_a;
            let r_vec_b = -off_b;
            let e_vec_a = end_a - ca;
            let e_vec_b = end_b - cb;
            let a0 = r_vec_b.atan2(r_vec_a);
            let mut angular_travel = (r_vec_a * e_vec_b - r_vec_b * e_vec_a)
                .atan2(r_vec_a * e_vec_a + r_vec_b * e_vec_b);
            if angular_travel < 0.0 {
                angular_travel += TAU;
            }
            if clockwise {
                angular_travel -= TAU;
            }
            if angular_travel == 0.0 && start_a == end_a && start_b == end_b {
                angular_travel = if clockwise { -TAU } else { TAU };
            }
            let sweep = angular_travel.abs();
            let arc_2d_len = r * sweep;
            let dh = end_h - start_h;
            dist = (arc_2d_len * arc_2d_len + dh * dh).sqrt();
            if chord_count(dist) > MAX_ARC_CHORDS {
                push_violation(
                    &mut self.violations,
                    line_no,
                    "INVALID_ARC",
                    format!("G2/G3 exceeds the {MAX_ARC_CHORDS} chord limit."),
                );
                return Path {
                    seg_min_x,
                    seg_max_x,
                    seg_min_y,
                    seg_max_y,
                    seg_min_z,
                    seg_max_z,
                    ..Path::default()
                };
            }

            // Exact cardinal extrema along the swept arc, transformed to physical coordinates.
            // If a vertical-plane (G18/G19) arc starts from an unresolved conditional Z offset,
            // also evaluate the upper reachable starting Z branch and union its swept bounds!
            let mut min_a = (start_a + base_a).min(end_a + base_a);
            let mut max_a = (start_a + base_a).max(end_a + base_a);
            let mut min_b = (start_b + base_b).min(end_b + base_b);
            let mut max_b = (start_b + base_b).max(end_b + base_b);
            for k in 0..4 {
                let ang = (k as f64) * (PI / 2.0);
                let from = if clockwise {
                    ((a0 - ang) % TAU + TAU) % TAU
                } else {
                    ((ang - a0) % TAU + TAU) % TAU
                };
                if from <= sweep + 1e-9 {
                    let pa = ca + r * ang.cos() + base_a;
                    let pb = cb + r * ang.sin() + base_b;
                    min_a = min_a.min(pa);
                    max_a = max_a.max(pa);
                    min_b = min_b.min(pb);
                    max_b = max_b.max(pb);
                }
            }
            if self.arc_plane != ArcPlane::Xy && prev_pos_z_hi_delta > 1e-9 {
                let start_b_hi = start_b + prev_pos_z_hi_delta;
                let end_b_hi = end_b + self.pos_z_hi_delta;
                let cb_hi = start_b_hi + off_b;
                let r_end_hi = ((end_a - ca).powi(2) + (end_b_hi - cb_hi).powi(2)).sqrt();
                if (r - r_end_hi).abs() > 0.05 {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_ARC",
                        format!(
                            "G2/G3 vertical arc under conditional Z offset (+{:.3} mm) has mismatched endpoint radius ({:.3} vs {:.3} mm).",
                            prev_pos_z_hi_delta, r, r_end_hi
                        ),
                    );
                }
                let e_vec_b_hi = end_b_hi - cb_hi;
                let mut ang_hi = (r_vec_a * e_vec_b_hi - r_vec_b * e_vec_a)
                    .atan2(r_vec_a * e_vec_a + r_vec_b * e_vec_b_hi);
                if ang_hi < 0.0 {
                    ang_hi += TAU;
                }
                if clockwise {
                    ang_hi -= TAU;
                }
                if ang_hi == 0.0 && start_a == end_a && start_b_hi == end_b_hi {
                    ang_hi = if clockwise { -TAU } else { TAU };
                }
                let sweep_hi = ang_hi.abs();
                min_b = min_b.min(start_b_hi + base_b).min(end_b_hi + base_b);
                max_b = max_b.max(start_b_hi + base_b).max(end_b_hi + base_b);
                for k in 0..4 {
                    let ang = (k as f64) * (PI / 2.0);
                    let from = if clockwise {
                        ((a0 - ang) % TAU + TAU) % TAU
                    } else {
                        ((ang - a0) % TAU + TAU) % TAU
                    };
                    if from <= sweep_hi + 1e-9 {
                        let pa = ca + r * ang.cos() + base_a;
                        let pb = cb_hi + r * ang.sin() + base_b;
                        min_a = min_a.min(pa);
                        max_a = max_a.max(pa);
                        min_b = min_b.min(pb);
                        max_b = max_b.max(pb);
                    }
                }
                let exact_end_hi = [nx, ny, nz + self.pos_z_hi_delta];
                let arc_2d_len_hi = r * sweep_hi;
                let dist_hi = (arc_2d_len_hi.powi(2) + dh.powi(2)).sqrt();
                if chord_count(dist_hi) > MAX_ARC_CHORDS {
                    push_violation(
                        &mut self.violations,
                        line_no,
                        "INVALID_ARC",
                        format!("G2/G3 exceeds the {MAX_ARC_CHORDS} chord limit."),
                    );
                    return Path {
                        seg_min_x,
                        seg_max_x,
                        seg_min_y,
                        seg_max_y,
                        seg_min_z,
                        seg_max_z,
                        ..Path::default()
                    };
                }
                let samples_hi = ((arc_2d_len_hi / 0.5).ceil() as usize).clamp(4, 256);
                for s in 0..samples_hi {
                    let frac = (s as f64) / (samples_hi as f64);
                    let ang = if clockwise {
                        a0 - frac * sweep_hi
                    } else {
                        a0 + frac * sweep_hi
                    };
                    let pa = ca + r * ang.cos() + base_a;
                    let pb = cb_hi + r * ang.sin() + base_b;
                    let ph = start_h + frac * dh + base_h;
                    let pt = match self.arc_plane {
                        ArcPlane::Xy => [pa, pb, ph],
                        ArcPlane::Xz => [pa, ph, pb],
                        ArcPlane::Yz => [ph, pa, pb],
                    };
                    arc_points_hi.push(pt);
                }
                arc_points_hi.push(exact_end_hi);
                let klipper_segs_hi = chord_count(dist_hi);
                arc_klipper_chords_hi.push([sx, sy, sz + prev_pos_z_hi_delta]);
                for s in 1..klipper_segs_hi {
                    let frac = (s as f64) / (klipper_segs_hi as f64);
                    let ang = if clockwise {
                        a0 - frac * sweep_hi
                    } else {
                        a0 + frac * sweep_hi
                    };
                    let pa = ca + r * ang.cos() + base_a;
                    let pb = cb_hi + r * ang.sin() + base_b;
                    let ph = start_h + frac * dh + base_h;
                    let pt = match self.arc_plane {
                        ArcPlane::Xy => [pa, pb, ph],
                        ArcPlane::Xz => [pa, ph, pb],
                        ArcPlane::Yz => [ph, pa, pb],
                    };
                    arc_klipper_chords_hi.push(pt);
                }
                arc_klipper_chords_hi.push(exact_end_hi);
            }
            match self.arc_plane {
                ArcPlane::Xy => {
                    seg_min_x = min_a;
                    seg_max_x = max_a;
                    seg_min_y = min_b;
                    seg_max_y = max_b;
                }
                ArcPlane::Xz => {
                    seg_min_x = min_a;
                    seg_max_x = max_a;
                    seg_min_z = min_b;
                    seg_max_z = max_b;
                }
                ArcPlane::Yz => {
                    seg_min_y = min_a;
                    seg_max_y = max_a;
                    seg_min_z = min_b;
                    seg_max_z = max_b;
                }
            }
            let exact_end = [nx, ny, nz];
            // 1. Fine sampled curved trajectory ending at exact commanded endpoint
            let samples = ((arc_2d_len / 0.5).ceil() as usize).clamp(4, 256);
            for s in 0..samples {
                let frac = (s as f64) / (samples as f64);
                let ang = if clockwise {
                    a0 - frac * sweep
                } else {
                    a0 + frac * sweep
                };
                let pa = ca + r * ang.cos() + base_a;
                let pb = cb + r * ang.sin() + base_b;
                let ph = start_h + frac * dh + base_h;
                let pt = match self.arc_plane {
                    ArcPlane::Xy => [pa, pb, ph],
                    ArcPlane::Xz => [pa, ph, pb],
                    ArcPlane::Yz => [ph, pa, pb],
                };
                arc_points.push(pt);
            }
            arc_points.push(exact_end);

            // 2. The firmware's own chords (`gcode_arcs.py:115-165`), one per `U1_ARC_STEP_MM`. It
            // uses 3D helical travel length (`dist`) for segment count in G-code coordinates!
            let klipper_segs = chord_count(dist);
            arc_klipper_chords.push([sx, sy, sz]);
            for s in 1..klipper_segs {
                let frac = (s as f64) / (klipper_segs as f64);
                let ang = if clockwise {
                    a0 - frac * sweep
                } else {
                    a0 + frac * sweep
                };
                let pa = ca + r * ang.cos() + base_a;
                let pb = cb + r * ang.sin() + base_b;
                let ph = start_h + frac * dh + base_h;
                let pt = match self.arc_plane {
                    ArcPlane::Xy => [pa, pb, ph],
                    ArcPlane::Xz => [pa, ph, pb],
                    ArcPlane::Yz => [ph, pa, pb],
                };
                arc_klipper_chords.push(pt);
            }
            arc_klipper_chords.push(exact_end);
            // Actual Klipper linear chord length: if degenerate chords collapse to zero XYZ
            // (e.g. G3 I0.2 -> 1 segment returning to start), classify move as stationary (dist = 0.0)!
            let chord_total_len: f64 = arc_klipper_chords
                .windows(2)
                .map(|w| {
                    ((w[1][0] - w[0][0]).powi(2)
                        + (w[1][1] - w[0][1]).powi(2)
                        + (w[1][2] - w[0][2]).powi(2))
                    .sqrt()
                })
                .sum();
            // A nearly closed arc ends beside its start, so the printer drives next to none of
            // the curve. Real slicer arcs this small keep at least 0.31 of it in the chord.
            if chord_total_len > 1e-5
                && chord_total_len > 0.25 * dist
                && dist < 2.0 * U1_ARC_STEP_MM
            {
                // An end point off the circle can leave a curve of no length at all.
                one_chord_arc_mm = Some(dist.max(chord_total_len));
            }
            dist = if chord_total_len <= 1e-5 {
                0.0
            } else if dist <= 1e-5 {
                chord_total_len
            } else {
                dist.min(chord_total_len)
            };
        }
        Path {
            dist,
            seg_min_x,
            seg_max_x,
            seg_min_y,
            seg_max_y,
            seg_min_z,
            seg_max_z,
            arc_points,
            arc_points_hi,
            arc_klipper_chords,
            arc_klipper_chords_hi,
            one_chord_arc_mm,
        }
    }
}
