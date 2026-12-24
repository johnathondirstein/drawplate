use super::*;

const GRID_MAX_MM: f64 = (GRID_DIM as f64) * GRID_CELL_MM;
const MAX_DDA_ITERS: usize = GRID_DIM * 4;

/// What one 4 mm tile holds: its tallest cell, and the rows and columns that hold anything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Tile {
    pub(super) top: f32,
    /// First and last occupied column, then row, counted inside the tile. Cells are never cleared,
    /// so this always covers every cell above any height.
    pub(super) cols: [u8; 2],
    pub(super) rows: [u8; 2],
}

impl Tile {
    pub(super) const EMPTY: Self = Self {
        top: 0.0,
        cols: [u8::MAX, 0],
        rows: [u8::MAX, 0],
    };

    fn raise(&mut self, ix: usize, iy: usize, z: f32) {
        let (col, row) = ((ix % TILE_CELLS) as u8, (iy % TILE_CELLS) as u8);
        self.top = self.top.max(z);
        self.cols = [self.cols[0].min(col), self.cols[1].max(col)];
        self.rows = [self.rows[0].min(row), self.rows[1].max(row)];
    }
}

pub(super) fn grid_idx(coord_mm: f64) -> Option<usize> {
    if !coord_mm.is_finite() || coord_mm < 0.0 {
        return None;
    }
    let idx = (coord_mm / GRID_CELL_MM).floor() as usize;
    if idx < GRID_DIM { Some(idx) } else { None }
}

pub(super) fn dist_sq_point_to_segment(
    px: f64,
    py: f64,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) -> f64 {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-18 {
        return (px - x0) * (px - x0) + (py - y0) * (py - y0);
    }
    let t = (((px - x0) * dx + (py - y0) * dy) / len_sq).clamp(0.0, 1.0);
    let qx = x0 + t * dx;
    let qy = y0 + t * dy;
    (px - qx) * (px - qx) + (py - qy) * (py - qy)
}

pub(super) fn dist_sq_point_to_aabb(
    px: f64,
    py: f64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> f64 {
    let cx = px.clamp(min_x, max_x);
    let cy = py.clamp(min_y, max_y);
    (px - cx) * (px - cx) + (py - cy) * (py - cy)
}

pub(super) fn clip_segment_to_aabb(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> Option<(f64, f64)> {
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    let dx = x1 - x0;
    let dy = y1 - y0;
    for (p, q) in [
        (-dx, x0 - min_x),
        (dx, max_x - x0),
        (-dy, y0 - min_y),
        (dy, max_y - y0),
    ] {
        if p.abs() <= 1e-18 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

pub(super) fn segment_intersects_aabb(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> bool {
    clip_segment_to_aabb(x0, y0, x1, y1, min_x, min_y, max_x, max_y).is_some()
}

/// Exact squared shortest distance between line segment `(x0,y0)-(x1,y1)` and axis-aligned box `[min_x,max_x]x[min_y,max_y]`.
pub(super) fn dist_sq_segment_to_aabb(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> f64 {
    if segment_intersects_aabb(x0, y0, x1, y1, min_x, min_y, max_x, max_y) {
        return 0.0;
    }
    let mut d = dist_sq_point_to_aabb(x0, y0, min_x, min_y, max_x, max_y)
        .min(dist_sq_point_to_aabb(x1, y1, min_x, min_y, max_x, max_y));
    d = d.min(dist_sq_point_to_segment(min_x, min_y, x0, y0, x1, y1));
    d = d.min(dist_sq_point_to_segment(max_x, min_y, x0, y0, x1, y1));
    d = d.min(dist_sq_point_to_segment(min_x, max_y, x0, y0, x1, y1));
    d = d.min(dist_sq_point_to_segment(max_x, max_y, x0, y0, x1, y1));
    d
}

/// The same seven distances as `dist_sq_segment_to_aabb`, short-circuiting once a
/// single point is in reach. Test the corners on opposite sides of the path first.
/// Keep the clip test for a segment crossing a cell without touching any corner.
#[inline]
pub(super) fn bead_reaches_cell(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    left: f64,
    bottom: f64,
    right: f64,
    top: f64,
    radius_sq: f64,
) -> bool {
    let (a, b) = if (x1 >= x0) == (y1 >= y0) {
        (top, bottom)
    } else {
        (bottom, top)
    };
    dist_sq_point_to_segment(left, a, x0, y0, x1, y1) <= radius_sq
        || dist_sq_point_to_segment(right, b, x0, y0, x1, y1) <= radius_sq
        || dist_sq_point_to_aabb(x0, y0, left, bottom, right, top) <= radius_sq
        || dist_sq_point_to_aabb(x1, y1, left, bottom, right, top) <= radius_sq
        || dist_sq_point_to_segment(left, b, x0, y0, x1, y1) <= radius_sq
        || dist_sq_point_to_segment(right, a, x0, y0, x1, y1) <= radius_sq
        || (radius_sq >= 0.0 && segment_intersects_aabb(x0, y0, x1, y1, left, bottom, right, top))
}

/// Conservative maximum Z attained by a bead segment `(x0,y0,z0)->(x1,y1,z1)` of half-width `r`
/// inside cell `[cell_x0..cell_x1] × [cell_y0..cell_y1]`.
/// Preserves exact translation invariance for sloped ramps / plunges while remaining exact for flat layers!
#[inline]
pub(super) fn conservative_cell_bead_z(
    x0: f64,
    y0: f64,
    z0: f64,
    dx: f64,
    dy: f64,
    dz: f64,
    seg_len_sq: f64,
    cell_cx: f64,
    cell_cy: f64,
    r: f64,
) -> f64 {
    if dz.abs() <= 1e-12 {
        return z0;
    }
    if seg_len_sq <= 1e-12 {
        return z0.max(z0 + dz);
    }
    let seg_len = seg_len_sq.sqrt();
    let t_center = ((cell_cx - x0) * dx + (cell_cy - y0) * dy) / seg_len_sq;
    let half_proj = (0.5 * GRID_CELL_MM * (dx.abs() + dy.abs()) / seg_len + r) / seg_len;
    let t_lo = (t_center - half_proj).clamp(0.0, 1.0);
    let t_hi = (t_center + half_proj).clamp(0.0, 1.0);
    (z0 + t_lo * dz).max(z0 + t_hi * dz)
}

/// Conservatively rasterizes the exact continuous bead capsule (`dist(cell_box, segment) <= bead_half_width_mm`)
/// into the 0.25 mm `f32` elevation grid in O(length / cell_size) scanline time.
pub(super) fn mark_deposited_segment(
    grid: &mut [f32],
    tiles: &mut [Tile],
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
    if max_x_seg < 0.0 || min_x_seg >= GRID_MAX_MM || max_y_seg < 0.0 || min_y_seg >= GRID_MAX_MM {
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
    let flat = dz.abs() <= 1e-12;
    // A cell whose centre lies this close beside the line is reached, whatever the exact test below
    // rounds. That settles most cells with one product each.
    // Far outside the bed the products are too coarse for that.
    let near = [x0, y0, x1, y1].iter().all(|mm| mm.abs() < 1_000.0);
    let sure = if near && seg_len_sq > 1e-6 && r > 1e-6 {
        (r - 1e-6) * seg_len_sq.sqrt()
    } else {
        -1.0
    };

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
        if x_hi < 0.0 || x_lo >= GRID_MAX_MM {
            continue;
        }
        let min_ix =
            ((x_lo / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1) as usize;
        let max_ix =
            ((x_hi / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1) as usize;
        for ix in min_ix..=max_ix {
            // For flat paths conservative_cell_bead_z always returns z0. A cell
            // we cannot raise at storage precision cannot raise its tile either.
            if flat && (z0 as f32) <= grid[iy * GRID_DIM + ix] {
                continue;
            }
            let cell_x0 = (ix as f64) * GRID_CELL_MM;
            let cell_x1 = cell_x0 + GRID_CELL_MM;
            let (px, py) = (cell_x0 + 0.5 * GRID_CELL_MM - x0, cell_cy - y0);
            let along = px * dx + py * dy;
            let beside = (px * dy - py * dx).abs() <= sure && along >= 0.0 && along <= seg_len_sq;
            if beside
                || bead_reaches_cell(x0, y0, x1, y1, cell_x0, cell_y0, cell_x1, cell_y1, r_sq) {
                let cell_cx = cell_x0 + 0.5 * GRID_CELL_MM;
                let z_here = conservative_cell_bead_z(
                    x0, y0, z0, dx, dy, dz, seg_len_sq, cell_cx, cell_cy, r,
                );
                if z_here > MIN_OCCUPIED_Z_MM {
                    let z_f32 = z_here as f32;
                    let cell = &mut grid[iy * GRID_DIM + ix];
                    if z_f32 > *cell {
                        *cell = z_f32;
                        tiles[(iy / TILE_CELLS) * TILE_DIM + ix / TILE_CELLS].raise(ix, iy, z_f32);
                    }
                }
            }
        }
    }
}

/// Visits every grid cell intersected by the 2D segment `(x0, y0) -> (x1, y1)` using Liang-Barsky
/// grid clipping + Amanatides & Woo supercover DDA, passing `(ix, iy, t_enter, t_exit)` in the
/// original segment's `[0.0, 1.0]` parameter space. Strictly O(GRID_DIM) even on 1e9 mm coordinates!
pub(super) fn visit_segment_cells<T, F>(x0: f64, y0: f64, x1: f64, y1: f64, mut f: F) -> Option<T>
where
    F: FnMut(usize, usize, f64, f64) -> Option<T>,
{
    if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
        return None;
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    if dx.abs() <= 1e-12 && dy.abs() <= 1e-12 {
        if let (Some(ix), Some(iy)) = (grid_idx(x0), grid_idx(y0)) {
            return f(ix, iy, 0.0, 1.0);
        }
        return None;
    }

    let eps = 1e-9;
    let (t_clip_0, t_clip_1) = clip_segment_to_aabb(
        x0,
        y0,
        x1,
        y1,
        0.0,
        0.0,
        GRID_MAX_MM - eps,
        GRID_MAX_MM - eps,
    )?;
    let cx0 = x0 + t_clip_0 * dx;
    let cy0 = y0 + t_clip_0 * dy;
    let cx1 = x0 + t_clip_1 * dx;
    let cy1 = y0 + t_clip_1 * dy;

    let mut ix = ((cx0 / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1);
    let mut iy = ((cy0 / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1);
    let end_ix = ((cx1 / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1);
    let end_iy = ((cy1 / GRID_CELL_MM).floor() as isize).clamp(0, (GRID_DIM as isize) - 1);

    let step_x: isize = if dx > 0.0 {
        1
    } else if dx < 0.0 {
        -1
    } else {
        0
    };
    let step_y: isize = if dy > 0.0 {
        1
    } else if dy < 0.0 {
        -1
    } else {
        0
    };

    let t_delta_x = if dx.abs() > 1e-12 {
        (GRID_CELL_MM / dx).abs()
    } else {
        f64::INFINITY
    };
    let t_delta_y = if dy.abs() > 1e-12 {
        (GRID_CELL_MM / dy).abs()
    } else {
        f64::INFINITY
    };

    let mut t_max_x = if dx > 1e-12 {
        (((ix + 1) as f64) * GRID_CELL_MM - x0) / dx
    } else if dx < -1e-12 {
        ((ix as f64) * GRID_CELL_MM - x0) / dx
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if dy > 1e-12 {
        (((iy + 1) as f64) * GRID_CELL_MM - y0) / dy
    } else if dy < -1e-12 {
        ((iy as f64) * GRID_CELL_MM - y0) / dy
    } else {
        f64::INFINITY
    };

    let mut t_cur = t_clip_0;
    let max_iters = (((end_ix - ix).abs() + (end_iy - iy).abs() + 8) as usize).min(MAX_DDA_ITERS);
    for _ in 0..max_iters {
        let t_next = t_max_x.min(t_max_y).min(t_clip_1).max(t_cur);
        if ix >= 0
            && iy >= 0
            && (ix as usize) < GRID_DIM
            && (iy as usize) < GRID_DIM
            && let Some(hit) = f(ix as usize, iy as usize, t_cur, t_next)
        {
            return Some(hit);
        }
        if (ix == end_ix && iy == end_iy) || t_next >= t_clip_1 - 1e-12 {
            break;
        }
        t_cur = t_next;
        if (t_max_x - t_max_y).abs() <= 1e-12 {
            let nx = ix + step_x;
            let ny = iy + step_y;
            if nx >= 0
                && iy >= 0
                && (nx as usize) < GRID_DIM
                && (iy as usize) < GRID_DIM
                && let Some(hit) = f(nx as usize, iy as usize, t_cur, t_cur)
            {
                return Some(hit);
            }
            if ix >= 0
                && ny >= 0
                && (ix as usize) < GRID_DIM
                && (ny as usize) < GRID_DIM
                && let Some(hit) = f(ix as usize, ny as usize, t_cur, t_cur)
            {
                return Some(hit);
            }
            ix = nx;
            iy = ny;
            t_max_x += t_delta_x;
            t_max_y += t_delta_y;
        } else if t_max_x < t_max_y {
            ix += step_x;
            t_max_x += t_delta_x;
        } else {
            iy += step_y;
            t_max_y += t_delta_y;
        }
    }
    if end_ix >= 0 && end_iy >= 0 && (end_ix as usize) < GRID_DIM && (end_iy as usize) < GRID_DIM {
        return f(end_ix as usize, end_iy as usize, t_clip_1, t_clip_1);
    }
    None
}

pub(super) fn support_floor(target_z: f64, layer_h: f64) -> f32 {
    (target_z - 1.75 * layer_h.max(0.08)).max(MIN_OCCUPIED_Z_MM) as f32
}

/// Fraction of grid cells along `(x0, y0) -> (x1, y1)` that have NO prior deposited material
/// directly underneath `target_z` (below `target_z - 1.75 * layer_h`).
pub(super) fn unanchored_overhang_fraction(
    grid: &[f32],
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    target_z: f64,
    layer_h: f64,
) -> f64 {
    let min_support_z = support_floor(target_z, layer_h);
    let mut total_cells = 0usize;
    let mut unsupported_cells = 0usize;
    visit_segment_cells::<(), _>(x0, y0, x1, y1, |ix, iy, _, _| {
        total_cells += 1;
        if grid[iy * GRID_DIM + ix] < min_support_z {
            unsupported_cells += 1;
        }
        None
    });
    if total_cells == 0 {
        0.0
    } else {
        (unsupported_cells as f64) / (total_cells as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_circuit_matches_full_distance_at_tangencies_and_crossings() {
        let mut seed = 71_u64;
        let mut coordinate = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 32) as f64 / u32::MAX as f64) * 3.0 - 1.5
        };
        for i in 0..20_000 {
            let (x, y) = (coordinate(), coordinate());
            let (u, v) = match i % 5 {
                0 => (x, y),
                1 => (x, coordinate()),
                2 => (coordinate(), y),
                3 => (-x, -y),
                _ => (coordinate(), coordinate()),
            };
            let d = dist_sq_segment_to_aabb(x, y, u, v, 0.0, 0.0, 0.25, 0.25);
            for r in [
                0.0,
                d.next_down(),
                d,
                d.next_up(),
                0.16 + 1e-12,
                0.3025 + 1e-12,
            ] {
                assert_eq!(
                    bead_reaches_cell(x, y, u, v, 0.0, 0.0, 0.25, 0.25, r),
                    d <= r
                );
            }
        }
    }

    #[test]
    fn restamping_at_storage_precision_preserves_grid_and_tile_maxima() {
        let mut grid = vec![0.0; GRID_DIM * GRID_DIM];
        let mut tiles = vec![Tile::EMPTY; TILE_DIM * TILE_DIM];
        let mut overlay = HashMap::new();
        // Overlapping levels, a flat line rounding to the same cell height, and two ramps.
        for (z0, z1) in [
            (1.0, 1.0),
            (1.0 + 1e-9, 1.0 + 1e-9),
            (0.4, 0.4),
            (0.4, 2.0),
            (2.0, 0.4),
        ] {
            mark_deposited_segment(&mut grid, &mut tiles, 3.9, 1.7, z0, 20.0, 9.3, z1, 0.55);
            mark_deposited_segment_overlay(&mut overlay, 3.9, 1.7, z0, 20.0, 9.3, z1, 0.55);
            let mut expected = vec![Tile::EMPTY; TILE_DIM * TILE_DIM];
            for (&index, &height) in &overlay {
                assert_eq!(grid[index], height as f32);
                let tile =
                    (index / GRID_DIM / TILE_CELLS) * TILE_DIM + index % GRID_DIM / TILE_CELLS;
                expected[tile].raise(index % GRID_DIM, index / GRID_DIM, height as f32);
            }
            assert_eq!(tiles, expected);
        }
        assert_eq!(grid.iter().filter(|&&v| v > 0.0).count(), overlay.len());
    }
}
