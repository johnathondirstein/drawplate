use super::*;

pub(super) fn mark_deposited_segment_overlay(
    overlay: &mut HashMap<usize, f64>,
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
    bead_half_width_mm: f64,
) {
    if !x0.is_finite()
        || !y0.is_finite()
        || !x1.is_finite()
        || !y1.is_finite()
        || !z0.is_finite()
        || !z1.is_finite()
        || z0.max(z1) <= MIN_OCCUPIED_Z_MM
    {
        return;
    }
    let r = bead_half_width_mm;
    let min_x_seg = x0.min(x1) - r;
    let max_x_seg = x0.max(x1) + r;
    let min_y_seg = y0.min(y1) - r;
    let max_y_seg = y0.max(y1) + r;
    let grid_max_mm = (GRID_DIM as f64) * GRID_CELL_MM;
    if max_x_seg < 0.0 || min_x_seg >= grid_max_mm || max_y_seg < 0.0 || min_y_seg >= grid_max_mm {
        return;
    }
    let r_sq = r * r + 1e-12;
    let min_iy =
        ((min_y_seg / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1) as usize;
    let max_iy =
        ((max_y_seg / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1) as usize;
    let dy = y1 - y0;
    let dx = x1 - x0;
    let dz = z1 - z0;
    let seg_len_sq = dx * dx + dy * dy;

    for iy in min_iy..=max_iy {
        let cell_y0 = (iy as f64) * GRID_CELL_MM;
        let cell_y1 = cell_y0 + GRID_CELL_MM;
        let cell_cy = cell_y0 + 0.5 * GRID_CELL_MM;
        let (x_lo, x_hi) = if dy.abs() <= 1e-12 {
            (min_x_seg, max_x_seg)
        } else {
            let ta = ((cell_y0 - r - y0) / dy).clamp(0.0, 1.0);
            let tb = ((cell_y1 + r - y0) / dy).clamp(0.0, 1.0);
            let xa = x0 + ta * dx;
            let xb = x0 + tb * dx;
            (xa.min(xb) - r, xa.max(xb) + r)
        };
        if x_hi < 0.0 || x_lo >= grid_max_mm {
            continue;
        }
        let min_ix =
            ((x_lo / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1) as usize;
        let max_ix =
            ((x_hi / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1) as usize;
        for ix in min_ix..=max_ix {
            let cell_x0 = (ix as f64) * GRID_CELL_MM;
            let cell_x1 = cell_x0 + GRID_CELL_MM;
            if bead_reaches_cell(x0, y0, x1, y1, cell_x0, cell_y0, cell_x1, cell_y1, r_sq) {
                let cell_cx = cell_x0 + 0.5 * GRID_CELL_MM;
                let z_here = conservative_cell_bead_z(
                    x0, y0, z0, dx, dy, dz, seg_len_sq, cell_cx, cell_cy, r,
                );
                if z_here > MIN_OCCUPIED_Z_MM {
                    let key = iy * GRID_DIM + ix;
                    let entry = overlay.entry(key).or_insert(0.0);
                    if z_here > *entry {
                        *entry = z_here;
                    }
                }
            }
        }
    }
}

pub(super) fn travel_hits_deposited_with_overlay(
    grid: &[f32],
    overlay: &HashMap<usize, f64>,
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
) -> Option<(f64, f64, f64, f64)> {
    let dz = z1 - z0;
    visit_segment_cells(x0, y0, x1, y1, |ix, iy, t0, t1| {
        let key = iy * GRID_DIM + ix;
        let occ_z = f64::from(grid[key]).max(overlay.get(&key).copied().unwrap_or(0.0));
        if occ_z > MIN_OCCUPIED_Z_MM {
            let za = z0 + t0 * dz;
            let zb = z0 + t1 * dz;
            let (t_min, pz) = if za <= zb { (t0, za) } else { (t1, zb) };
            if pz + TRAVEL_CLEARANCE_TOLERANCE_MM + FLOAT_BOUNDARY_EPS_MM < occ_z {
                let px = x0 + t_min * (x1 - x0);
                let py = y0 + t_min * (y1 - y0);
                return Some((px, py, pz, occ_z));
            }
        }
        None
    })
}

pub(super) fn extrude_hits_local_deposited_with_overlay(
    layer_height: f64,
    grid: &[f32],
    overlay: &HashMap<usize, f64>,
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
) -> Option<(f64, f64, f64)> {
    let dz = z1 - z0;
    visit_segment_cells(x0, y0, x1, y1, |ix, iy, t0, t1| {
        let key = iy * GRID_DIM + ix;
        let occ_z = f64::from(grid[key]).max(overlay.get(&key).copied().unwrap_or(0.0));
        if occ_z > MIN_OCCUPIED_Z_MM {
            let za = z0 + t0 * dz;
            let zb = z0 + t1 * dz;
            let (t_min, pz) = if za <= zb { (t0, za) } else { (t1, zb) };
            if pz + layer_height + 0.02 + FLOAT_BOUNDARY_EPS_MM < occ_z {
                let px = x0 + t_min * (x1 - x0);
                let py = y0 + t_min * (y1 - y0);
                return Some((px, py, occ_z));
            }
        }
        None
    })
}

/// Checks Klipper `klippy/kinematics/extruder.py:727-763` & `toolhead.py:28-47` extrusion geometry limits:
/// - Branch 1 (no XY motion OR retraction `raw_e < 0`): enforces `|raw_e| <= 200.0 mm` (Snapmaker U1 `max_extrude_only_distance`).
/// - Branch 2 (XY motion AND forward extrusion `raw_e > 0`): enforces `raw_e / move_dist_3d <= max_extrude_ratio`,
///   permitting Klipper's tiny-extrusion exception `raw_e <= nozzle_mm * max_extrude_ratio`.
pub(super) fn check_klipper_extrude_geometry(
    violations: &mut ViolationTracker,
    line_no: usize,
    phys_tool: usize,
    xy_dist: f64,
    move_dist_3d: f64,
    raw_e: f64,
    nozzle_mm: f64,
) {
    if raw_e.abs() <= 1e-9 {
        return;
    }
    if xy_dist <= 1e-9 || raw_e < 0.0 {
        if raw_e.abs() > 200.0 {
            push_violation(
                violations,
                line_no,
                "EXCESSIVE_EXTRUDE_ONLY_DISTANCE",
                format!(
                    "T{} extrude-only/retraction move {:.6} mm exceeds Snapmaker U1 max_extrude_only_distance (200.0 mm).",
                    phys_tool,
                    raw_e.abs()
                ),
            );
        }
    } else {
        let max_cs_mm2 = 4.0 * nozzle_mm * nozzle_mm;
        let max_extrude_ratio = max_cs_mm2 / FILAMENT_175_AREA_MM2;
        let axis_r = raw_e / move_dist_3d.max(xy_dist);
        if axis_r > max_extrude_ratio + 1e-9 && raw_e > nozzle_mm * max_extrude_ratio + 1e-9 {
            let cs_mm2 = axis_r * FILAMENT_175_AREA_MM2;
            push_violation(
                violations,
                line_no,
                "EXCESSIVE_EXTRUDE_CROSS_SECTION",
                format!(
                    "T{} moving extrusion cross-section {:.3} mm^2 exceeds Klipper default limit {:.3} mm^2 ({:.1} mm nozzle).",
                    phys_tool, cs_mm2, max_cs_mm2, nozzle_mm
                ),
            );
        }
    }
}

/// Checks if a non-extruding travel segment (including short crossings, diagonal grazing, vertical descents,
/// and endpoints) passes strictly below previously deposited geometry by more than `TRAVEL_CLEARANCE_TOLERANCE_MM`
/// (`0.16 mm`), without any blanket low-Z exclusion.
pub(super) fn travel_hits_deposited(
    grid: &[f32],
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
) -> Option<(f64, f64, f64, f64)> {
    travel_hits_deposited_below(grid, TRAVEL_CLEARANCE_TOLERANCE_MM, x0, y0, z0, x1, y1, z1)
}

/// The same check for a move that may pass up to `clearance` below the top of what is printed.
pub(super) fn travel_hits_deposited_below(
    grid: &[f32],
    clearance: f64,
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
) -> Option<(f64, f64, f64, f64)> {
    let dz = z1 - z0;
    visit_segment_cells(x0, y0, x1, y1, |ix, iy, t0, t1| {
        let occ_z = f64::from(grid[iy * GRID_DIM + ix]);
        if occ_z > MIN_OCCUPIED_Z_MM {
            let za = z0 + t0 * dz;
            let zb = z0 + t1 * dz;
            let (t_min, pz) = if za <= zb { (t0, za) } else { (t1, zb) };
            if pz + clearance + FLOAT_BOUNDARY_EPS_MM < occ_z {
                let px = x0 + t_min * (x1 - x0);
                let py = y0 + t_min * (y1 - y0);
                return Some((px, py, pz, occ_z));
            }
        }
        None
    })
}

/// Checks if an extruding segment descends into previously deposited material at the SAME local XY cells
/// by more than one layer plus 0.02 mm, permitting single-layer scarf-seam ramps
/// and safely separated `by_object` sequential parts at Z=0.2 while catching multi-layer collisions.
pub(super) fn extrude_hits_local_deposited(
    layer_height: f64,
    grid: &[f32],
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
) -> Option<(f64, f64, f64)> {
    let dz = z1 - z0;
    visit_segment_cells(x0, y0, x1, y1, |ix, iy, t0, t1| {
        let occ_z = f64::from(grid[iy * GRID_DIM + ix]);
        if occ_z > MIN_OCCUPIED_Z_MM {
            let za = z0 + t0 * dz;
            let zb = z0 + t1 * dz;
            let (t_min, pz) = if za <= zb { (t0, za) } else { (t1, zb) };
            if pz + layer_height + 0.02 + FLOAT_BOUNDARY_EPS_MM < occ_z {
                let px = x0 + t_min * (x1 - x0);
                let py = y0 + t_min * (y1 - y0);
                return Some((px, py, occ_z));
            }
        }
        None
    })
}

// Conservative by-object guard. These are approximate body dimensions.
pub(super) const NOZZLE_PROTRUSION: f64 = 4.0;
const CARRIAGE_RADIUS: f64 = 18.0;

impl Replay {
    pub(super) fn report_carriage(&mut self, line: usize) {
        push_violation(&mut self.violations, line, "CARRIAGE_CLEARANCE",
            "Previously printed material rises more than 4 mm above the nozzle within the estimated 18 mm carriage radius. Increase object spacing or print by layer.".into());
    }

    pub(super) fn carriage_hit(&self, [x, y, z]: [f64; 3], [u, v, w]: [f64; 3]) -> bool {
        let floor = z.min(w) + NOZZLE_PROTRUSION + FLOAT_BOUNDARY_EPS_MM;
        if self.max_deposited_z <= floor {
            return false;
        }
        // Skip 4 mm tiles below the carriage. Test only the portion of the
        // move below each occupied cell's top, including vertical descents.
        let tile = |a: f64| ((a / (GRID_CELL_MM * TILE_CELLS as f64)) as usize).min(TILE_DIM - 1);
        let r = CARRIAGE_RADIUS;
        for ty in tile(y.min(v) - r)..=tile(y.max(v) + r) {
            for tx in tile(x.min(u) - r)..=tile(x.max(u) + r) {
                let tile = &self.tiles[ty * TILE_DIM + tx];
                // A tile without any plastic has no bounds, and a nozzle sent far below the bed puts
                // `floor` under it.
                if f64::from(tile.top) <= floor.max(0.0) {
                    continue;
                }
                let [left, right] = tile.cols.map(|c| tx * TILE_CELLS + usize::from(c));
                let [bottom, top] = tile.rows.map(|r| ty * TILE_CELLS + usize::from(r));
                // The whole move against everything in the tile. The margin covers rounding, so
                // this can only skip cells the exact test below would also refuse.
                let edge = |cell: usize| cell as f64 * GRID_CELL_MM;
                if dist_sq_segment_to_aabb(
                    x,
                    y,
                    u,
                    v,
                    edge(left),
                    edge(bottom),
                    edge(right + 1),
                    edge(top + 1),
                ) > r * r + 1e-6
                {
                    continue;
                }
                for iy in bottom..=top {
                    for ix in left..=right {
                        let height = f64::from(self.occ_grid[iy * GRID_DIM + ix]);
                        if height <= floor {
                            continue;
                        }
                        let limit = height - NOZZLE_PROTRUSION - FLOAT_BOUNDARY_EPS_MM;
                        let (mut a, mut b) = (0.0, 1.0);
                        if z > limit {
                            a = (limit - z) / (w - z);
                        }
                        if w > limit {
                            b = (limit - z) / (w - z);
                        }
                        let x0 = ix as f64 * GRID_CELL_MM;
                        let y0 = iy as f64 * GRID_CELL_MM;
                        if dist_sq_segment_to_aabb(
                            x + a * (u - x),
                            y + a * (v - y),
                            x + b * (u - x),
                            y + b * (v - y),
                            x0,
                            y0,
                            x0 + GRID_CELL_MM,
                            y0 + GRID_CELL_MM,
                        ) <= r * r
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod carriage_tests {
    use super::*;

    /// The plain definition: every cell on the bed, one by one.
    fn every_cell(state: &Replay, [x, y, z]: [f64; 3], [u, v, w]: [f64; 3]) -> bool {
        (0..GRID_DIM * GRID_DIM).any(|i| {
            let limit = f64::from(state.occ_grid[i]) - NOZZLE_PROTRUSION - FLOAT_BOUNDARY_EPS_MM;
            if limit <= z.min(w) {
                return false;
            }
            let a = if z > limit {
                (limit - z) / (w - z)
            } else {
                0.0
            };
            let b = if w > limit {
                (limit - z) / (w - z)
            } else {
                1.0
            };
            let (left, low) = (
                (i % GRID_DIM) as f64 * GRID_CELL_MM,
                (i / GRID_DIM) as f64 * GRID_CELL_MM,
            );
            dist_sq_segment_to_aabb(
                x + a * (u - x),
                y + a * (v - y),
                x + b * (u - x),
                y + b * (v - y),
                left,
                low,
                left + GRID_CELL_MM,
                low + GRID_CELL_MM,
            ) <= CARRIAGE_RADIUS * CARRIAGE_RADIUS
        })
    }

    /// This used to stop the whole program instead of failing the file.
    #[test]
    fn a_nozzle_sent_far_below_the_bed_fails_the_file() {
        let gcode = "M83\nG28\nT0\nM109 S215\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X100 Y100 Z0.2 F1200\n\
             G1 X120 E0.5\nG1 Z-5\nG1 X150 Y150\n";
        let r = crate::gcode_verify::verify_u1_gcode(gcode, &U1GcodeVerifyPolicy::default());
        assert_eq!(r.verdict, "FAIL");
        assert!(r.violation_counts_by_code.contains_key("OUT_OF_ENVELOPE"));
    }

    #[test]
    fn skipping_by_occupied_bounds_never_changes_the_answer() {
        let mut state = Replay::new(&U1GcodeVerifyPolicy::default(), Default::default(), false);
        for (from, to) in [
            ([40.0, 40.0], [55.0, 41.3]),
            ([90.1, 60.0], [90.1, 74.9]),
            ([120.0, 120.0], [120.0, 120.0]),
        ] {
            for z in [0.2, 7.0, 12.0] {
                state.stamp([from[0], from[1], z], [to[0], to[1], z], 0.4);
            }
        }
        state.max_deposited_z = 12.0;
        let mut seed = 5_u64;
        let mut pick = |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            lo + (seed >> 32) as f64 / u32::MAX as f64 * (hi - lo)
        };
        let mut hits = 0;
        let mut check = |a: [f64; 3], b: [f64; 3]| {
            let hit = state.carriage_hit(a, b);
            assert_eq!(hit, every_cell(&state, a, b), "{a:?} {b:?}");
            hits += usize::from(hit);
        };
        for i in 0..160 {
            let a = [pick(10.0, 150.0), pick(10.0, 150.0), pick(0.2, 9.0)];
            // Short moves, flat moves and descents all take a different path through the test.
            let reach = if i % 2 == 0 { 3.0 } else { 40.0 };
            let z = if i % 3 == 0 { a[2] } else { pick(0.2, 9.0) };
            check(
                a,
                [a[0] + pick(-reach, reach), a[1] + pick(-reach, reach), z],
            );
        }
        // Either side of the 18 mm radius from the left edge of the vertical wall.
        for gap in [17.9, 17.999, 18.0, 18.001, 18.1] {
            let x = 89.5 - gap;
            check([x, 65.0, 0.4], [x, 70.0, 0.4]);
        }
        assert!((20..150).contains(&hits), "{hits}");
    }
}
