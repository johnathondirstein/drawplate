use super::*;

impl Replay {
    pub(super) fn deposit(
        &mut self,
        movement: &Move,
        path: &Path,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
        debt_frac: f64,
    ) {
        let Move {
            is_arc,
            nx,
            ny,
            nz,
            sx,
            sy,
            sz,
            ..
        } = *movement;
        let Path {
            dist,
            seg_max_z,
            ref arc_points,
            ref arc_klipper_chords,
            ..
        } = *path;
        let start_known = movement.prev_x_known && movement.prev_y_known && movement.prev_z_known;

        // Check local spatial Z descent BEFORE marking this extrusion into occ_grid
        // (catches descending into an already-printed wall while permitting safely separated `by_object` parts at Z=0.2)
        if dist > 1e-5 && self.pos_x_known && self.pos_y_known && self.pos_z_known {
            let grid = self.spatial == Spatial::Grid;
            if !grid
                && (sz != nz
                    || !debt_frac.is_finite()
                    || (is_arc
                        && arc_points
                            .iter()
                            .chain(arc_klipper_chords)
                            .any(|p| p[2] != sz)))
            {
                self.spatial = Spatial::Retry;
                return;
            }
            if is_arc && arc_points.len() >= 2 {
                let mut hit_local = false;
                let mut hit_travel = false;
                let mut dep_segments: Vec<([f64; 3], [f64; 3])> = Vec::new();
                // Check each trajectory representation (`curved` and `klipper_chords`) independently
                // with chronological within-representation occupancy (`local_occ`) so rising helices
                // never self-collide across representations while descending helices catch self-intersection!
                let mut first_chord = 0;
                for pts in [arc_points, arc_klipper_chords] {
                    first_chord = dep_segments.len();
                    let mut local_occ: HashMap<usize, f64> = HashMap::new();
                    let segs = (pts.len() - 1) as f64;
                    for (si, w) in pts.windows(2).enumerate() {
                        let f0 = (si as f64) / segs;
                        let f1 = ((si + 1) as f64) / segs;
                        if f1 <= debt_frac + 1e-9 {
                            if grid
                                && !hit_travel
                                && let Some((hx, hy, hz, occ_z)) =
                                    travel_hits_deposited_with_overlay(
                                        &self.occ_grid,
                                        &local_occ,
                                        w[0][0],
                                        w[0][1],
                                        w[0][2],
                                        w[1][0],
                                        w[1][1],
                                        w[1][2],
                                    )
                            {
                                push_violation(
                                    &mut self.violations,
                                    line_no,
                                    "TRAVEL_THROUGH_DEPOSITED_PART",
                                    format!(
                                        "T{} arc unretraction prefix passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                                        self.active_phys_tool, hx, hy, hz, occ_z
                                    ),
                                );
                                hit_travel = true;
                            }
                            continue;
                        }
                        let (p0, p1) = if f0 < debt_frac {
                            let lf = ((debt_frac - f0) / (f1 - f0)).clamp(0.0, 1.0);
                            let split = [
                                w[0][0] + lf * (w[1][0] - w[0][0]),
                                w[0][1] + lf * (w[1][1] - w[0][1]),
                                w[0][2] + lf * (w[1][2] - w[0][2]),
                            ];
                            if grid
                                && !hit_travel
                                && let Some((hx, hy, hz, occ_z)) =
                                    travel_hits_deposited_with_overlay(
                                        &self.occ_grid,
                                        &local_occ,
                                        w[0][0],
                                        w[0][1],
                                        w[0][2],
                                        split[0],
                                        split[1],
                                        split[2],
                                    )
                            {
                                push_violation(
                                    &mut self.violations,
                                    line_no,
                                    "TRAVEL_THROUGH_DEPOSITED_PART",
                                    format!(
                                        "T{} arc unretraction prefix passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                                        self.active_phys_tool, hx, hy, hz, occ_z
                                    ),
                                );
                                hit_travel = true;
                            }
                            (split, w[1])
                        } else {
                            (w[0], w[1])
                        };
                        if grid
                            && !hit_local
                            && let Some((hx, hy, occ_z)) = extrude_hits_local_deposited_with_overlay(
                                self.layer_height,
                                &self.occ_grid,
                                &local_occ,
                                p0[0],
                                p0[1],
                                p0[2],
                                p1[0],
                                p1[1],
                                p1[2],
                            )
                        {
                            push_violation(
                                &mut self.violations,
                                line_no,
                                "NON_MONOTONIC_Z_DESCENT",
                                format!(
                                    "T{} extrudes at ({:.1}, {:.1}) Z={:.3} mm below local deposited height {:.3} mm.",
                                    self.active_phys_tool,
                                    hx,
                                    hy,
                                    p0[2].min(p1[2]),
                                    occ_z
                                ),
                            );
                            hit_local = true;
                        }
                        let bead_r = bead_half_width_for_nozzle(
                            policy.heads[self.active_phys_tool].diameter_um,
                        );
                        if grid {
                            mark_deposited_segment_overlay(
                                &mut local_occ,
                                p0[0],
                                p0[1],
                                p0[2],
                                p1[0],
                                p1[1],
                                p1[2],
                                bead_r,
                            );
                        }
                        dep_segments.push((p0, p1));
                    }
                }
                // Pass 2: commit all depositing segments into occ_grid after pre-move checks complete
                let bead_r =
                    bead_half_width_for_nozzle(policy.heads[self.active_phys_tool].diameter_um);
                for (index, (p0, p1)) in dep_segments.into_iter().enumerate() {
                    self.stamp(p0, p1, bead_r);
                    // Use the same chord approximation as the deposition check.
                    if index >= first_chord {
                        self.track_footing(line_no, p0, p1);
                        if start_known {
                            self.track_tower(p0, p1, line_no);
                        }
                    }
                    self.record_layer1_footprint(p0[0], p0[1], p1[0], p1[1], p1[2], bead_r);
                    self.max_deposited_z = self.max_deposited_z.max(p0[2]).max(p1[2]);
                }
                if debt_frac <= 1e-9 {
                    self.max_deposited_z = self.max_deposited_z.max(seg_max_z);
                }
            } else {
                let (from, to) = ([sx, sy, sz], [nx, ny, nz]);
                self.deposit_line(from, to, debt_frac, start_known, line_no, policy);
            }
        }
    }

    /// A straight line whose first `debt_frac` only gives back what was pulled in. In a pass over
    /// heights alone it is level.
    #[inline(always)]
    pub(super) fn deposit_line(
        &mut self,
        [sx, sy, sz]: [f64; 3],
        [nx, ny, nz]: [f64; 3],
        debt_frac: f64,
        start_known: bool,
        line_no: usize,
        policy: &U1GcodeVerifyPolicy,
    ) {
        let grid = self.spatial == Spatial::Grid;
        let dep_sx = sx + debt_frac * (nx - sx);
        let dep_sy = sy + debt_frac * (ny - sy);
        let dep_sz = sz + debt_frac * (nz - sz);
        if grid
            && debt_frac > 1e-6
            && let Some((hx, hy, hz, occ_z)) =
                travel_hits_deposited(&self.occ_grid, sx, sy, sz, dep_sx, dep_sy, dep_sz)
        {
            push_violation(
                &mut self.violations,
                line_no,
                "TRAVEL_THROUGH_DEPOSITED_PART",
                format!(
                    "T{} unretraction prefix passes through deposited part at ({:.1}, {:.1}) Z={:.2} mm < deposited {:.2} mm.",
                    self.active_phys_tool, hx, hy, hz, occ_z
                ),
            );
        }
        if grid
            && let Some((hx, hy, occ_z)) = extrude_hits_local_deposited(
                self.layer_height,
                &self.occ_grid,
                dep_sx,
                dep_sy,
                dep_sz,
                nx,
                ny,
                nz,
            )
        {
            push_violation(
                &mut self.violations,
                line_no,
                "NON_MONOTONIC_Z_DESCENT",
                format!(
                    "T{} extrudes at ({:.1}, {:.1}) Z={:.3} mm below local deposited height {:.3} mm.",
                    self.active_phys_tool,
                    hx,
                    hy,
                    dep_sz.min(nz),
                    occ_z
                ),
            );
        }
        let bead_r =
            bead_half_width_for_nozzle(policy.heads[self.active_phys_tool].diameter_um);
        if self.deposited_feature() == features::FeatureKind::OverhangWall
            && self.enable_support_header == Some(false)
            && dep_sz.min(nz) >= 0.35
        {
            let seg_xy = ((nx - dep_sx).powi(2) + (ny - dep_sy).powi(2)).sqrt();
            if seg_xy > 0.25 {
                if !self.prepare_support(dep_sz.min(nz)) {
                    return;
                }
                let frac = unanchored_overhang_fraction(
                    &self.occ_grid,
                    dep_sx,
                    dep_sy,
                    nx,
                    ny,
                    dep_sz.min(nz),
                    self.layer_height,
                );
                if frac >= 0.50 {
                    let area_mm2 = seg_xy * (2.0 * bead_r) * frac;
                    self.overhang_unsupported_total_area_mm2 += area_mm2;
                    if dep_sz.min(nz) <= 1.25 {
                        self.overhang_unsupported_low_z_area_mm2 += area_mm2;
                    }
                    if self.overhang_first_line.is_none() {
                        self.overhang_first_line = Some(line_no);
                        self.overhang_first_z_mm = dep_sz.min(nz);
                    }
                }
            }
        }
        self.track_footing(line_no, [dep_sx, dep_sy, dep_sz], [nx, ny, nz]);
        self.stamp([dep_sx, dep_sy, dep_sz], [nx, ny, nz], bead_r);
        if start_known {
            self.track_tower([dep_sx, dep_sy, dep_sz], [nx, ny, nz], line_no);
        }
        self.record_layer1_footprint(dep_sx, dep_sy, nx, ny, nz, bead_r);
        self.max_deposited_z = self.max_deposited_z.max(dep_sz).max(nz);
    }

    pub(super) fn new_part_on_bed(&self, z: f64) -> bool {
        self.restart_bed_z_mm
            .is_some_and(|height| (z - height).abs() <= 0.001)
    }

    fn record_layer1_footprint(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, z: f64, bead_r: f64) {
        let effective_layer = if self.current_layer == 0 {
            self.stats_layer.unwrap_or(1)
        } else {
            self.current_layer
        };
        if (effective_layer != 1 && !self.new_part_on_bed(z))
            || !self.touches_bed(effective_layer, z)
            || (self.saw_startup_context && !self.in_body_after_startup)
        {
            return;
        }
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return;
        }
        let min_x = x0.min(x1) - bead_r;
        let min_y = y0.min(y1) - bead_r;
        let max_x = x0.max(x1) + bead_r;
        let max_y = y0.max(y1) + bead_r;
        // The tower stands apart from the parts, and rules about the parts must not see it.
        let on_tower =
            self.current_feature == features::FeatureKind::PrimeTower || self.tower_block;
        let bounds = if on_tower {
            &mut self.layer1_tower_bounds_mm
        } else {
            &mut self.layer1_bounds_mm
        };
        grow_bounds(bounds, [min_x, min_y, max_x, max_y]);
    }
}

/// Stretch the box `[min_x, min_y, max_x, max_y]` so that it also holds `by`.
pub(super) fn grow_bounds(bounds: &mut Option<[f64; 4]>, by: [f64; 4]) {
    let b = bounds.get_or_insert(by);
    *b = [
        b[0].min(by[0]),
        b[1].min(by[1]),
        b[2].max(by[2]),
        b[3].max(by[3]),
    ];
}
