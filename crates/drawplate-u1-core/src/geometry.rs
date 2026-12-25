#![forbid(unsafe_code)]

use crate::bvh::mesh_triangle;
use crate::mesh3mf::MeshPart3mf;
use std::collections::HashMap;

/// The U1 prints up to 270 mm, which is 1,350 layers of 0.2 mm. More than this is a damaged height.
const MAX_SLICES: usize = 20_000;

#[derive(Debug, Clone)]
pub struct LayerSliceMetrics {
    pub z_mm: f64,
    pub area_mm2: f64,
    pub perimeter_mm: f64,
}

#[derive(Clone)]
struct Loop2D {
    pts: Vec<[f64; 2]>,
    area: f64,
    bbox: [f64; 4],
}

/// Slices up to `z_max`, the first at 0.1 mm. `None` when either number cannot be a height.
fn slice_count(z_max: f64, dz: f64) -> Option<usize> {
    if !z_max.is_finite() || z_max < 0.0 || !dz.is_finite() || dz <= 0.0 {
        return None;
    }
    let above_first = ((z_max - 0.10) / dz).floor().max(0.0);
    (above_first < MAX_SLICES as f64).then(|| above_first as usize + 1)
}

/// Slices the parts every 0.2 mm and counts the outlines that start over air. There are no slices
/// when `z_max` is negative, not finite or far above any printer. Triangles with a missing or
/// non-finite corner are skipped.
pub fn slice_and_detect_islands(
    parts: &[MeshPart3mf],
    z_max: f64,
) -> (Vec<LayerSliceMetrics>, usize) {
    let dz = 0.20_f64;
    let Some(n_layers) = slice_count(z_max, dz) else {
        return (Vec::new(), 0);
    };
    let mut bins: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n_layers];

    for (pi, p) in parts.iter().enumerate() {
        for (ti, &tri) in p.tris.iter().enumerate() {
            let Some([[_, _, za], [_, _, zb], [_, _, zc]]) = mesh_triangle(&p.verts, tri) else {
                continue;
            };
            let zlo = za.min(zb).min(zc);
            let zhi = za.max(zb).max(zc);
            let k0 = (((zlo - 0.10) / dz).ceil() as isize).max(0);
            let k1 = (((zhi - 0.10) / dz).floor() as isize).min((n_layers as isize) - 1);
            for k in k0..=k1 {
                bins[k as usize].push((pi, ti as u32));
            }
        }
    }

    let mut slices = Vec::with_capacity(n_layers);
    let mut prev_loops: Vec<Loop2D> = Vec::new();
    let mut islands = 0usize;

    for (k, tri_refs) in bins.iter().enumerate() {
        let z = 0.10 + (k as f64) * dz;
        let mut segs: Vec<([f64; 2], [f64; 2])> = Vec::with_capacity(tri_refs.len());
        let mut perim = 0.0_f64;
        let mut area_twice = 0.0_f64;

        for &(pi, ti) in tri_refs {
            let p = &parts[pi];
            if let Some([a, b, c]) = mesh_triangle(&p.verts, p.tris[ti as usize])
                && let Some((s0, s1)) = intersect_tri_z(a, b, c, z)
            {
                perim += (s1[0] - s0[0]).hypot(s1[1] - s0[1]);
                area_twice += s0[0] * s1[1] - s1[0] * s0[1];
                segs.push((s0, s1));
            }
        }
        let area = 0.5 * area_twice.abs();
        let cur_loops = chain_loops(&segs);
        if z > 0.35 {
            for lp in &cur_loops {
                if lp.area > 0.05 && !loop_supported(lp, &prev_loops) {
                    islands += 1;
                }
            }
        }
        slices.push(LayerSliceMetrics {
            z_mm: ((z * 100.0).round()) / 100.0,
            area_mm2: area,
            perimeter_mm: perim,
        });
        prev_loops = cur_loops;
    }
    (slices, islands)
}

fn intersect_tri_z(a: [f64; 3], b: [f64; 3], c: [f64; 3], z: f64) -> Option<([f64; 2], [f64; 2])> {
    let verts = [a, b, c];
    let n_above = [a[2] > z, b[2] > z, c[2] > z]
        .iter()
        .filter(|&&x| x)
        .count();
    if n_above == 0 || n_above == 3 {
        return None;
    }
    let ux = b[0] - a[0];
    let uy = b[1] - a[1];
    let uz = b[2] - a[2];
    let vx = c[0] - a[0];
    let vy = c[1] - a[1];
    let vz = c[2] - a[2];
    let nx = uy * vz - uz * vy;
    let ny = uz * vx - ux * vz;

    let mut pts = Vec::<[f64; 2]>::with_capacity(2);
    for e in 0..3 {
        let p = verts[e];
        let q = verts[(e + 1) % 3];
        if (p[2] > z) != (q[2] > z) {
            let t = (z - p[2]) / (q[2] - p[2]);
            pts.push([p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]);
        }
    }
    if pts.len() != 2 {
        return None;
    }
    let (p0, p1) = (pts[0], pts[1]);
    if !p0[0].is_finite() || !p0[1].is_finite() || !p1[0].is_finite() || !p1[1].is_finite() {
        return None;
    }
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    if dx * dx + dy * dy < 1e-12 {
        return None;
    }
    if dy * nx - dx * ny >= 0.0 {
        Some((p0, p1))
    } else {
        Some((p1, p0))
    }
}

fn chain_loops(segs: &[([f64; 2], [f64; 2])]) -> Vec<Loop2D> {
    if segs.is_empty() {
        return Vec::new();
    }
    let snap = |p: [f64; 2]| -> (i64, i64) {
        (
            (p[0] * 1000.0).round() as i64,
            (p[1] * 1000.0).round() as i64,
        )
    };
    let mut adj: HashMap<(i64, i64), Vec<usize>> = HashMap::with_capacity(segs.len());
    for (i, &(s, _)) in segs.iter().enumerate() {
        adj.entry(snap(s)).or_default().push(i);
    }
    let mut used = vec![false; segs.len()];
    let mut loops = Vec::new();
    for start in 0..segs.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut pts = vec![segs[start].0, segs[start].1];
        let start_key = snap(segs[start].0);
        let mut cur_key = snap(segs[start].1);
        while cur_key != start_key {
            let Some(next_i) = adj
                .get(&cur_key)
                .and_then(|list| list.iter().copied().find(|&idx| !used[idx]))
            else {
                break;
            };
            used[next_i] = true;
            pts.push(segs[next_i].1);
            cur_key = snap(segs[next_i].1);
        }
        if pts.len() >= 3 {
            let (mut x0, mut y0, mut x1, mut y1) = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            let mut a2 = 0.0_f64;
            for i in 0..pts.len() {
                let p = pts[i];
                let q = pts[(i + 1) % pts.len()];
                a2 += p[0] * q[1] - q[0] * p[1];
                x0 = x0.min(p[0]);
                y0 = y0.min(p[1]);
                x1 = x1.max(p[0]);
                y1 = y1.max(p[1]);
            }
            loops.push(Loop2D {
                pts,
                area: 0.5 * a2.abs(),
                bbox: [x0, y0, x1, y1],
            });
        }
    }
    loops
}

fn point_to_loop_edge_dist(pt: [f64; 2], poly: &[[f64; 2]]) -> f64 {
    let mut best_sq = f64::INFINITY;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len_sq = dx * dx + dy * dy;
        let t = if len_sq > 1e-18 {
            (((pt[0] - a[0]) * dx + (pt[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let px = a[0] + t * dx;
        let py = a[1] + t * dy;
        let d2 = (pt[0] - px).powi(2) + (pt[1] - py).powi(2);
        if d2 < best_sq {
            best_sq = d2;
        }
    }
    best_sq.sqrt()
}

fn loop_supported(cur: &Loop2D, prev: &[Loop2D]) -> bool {
    let margin = 0.35;
    let candidates: Vec<&Loop2D> = prev
        .iter()
        .filter(|p| {
            !(cur.bbox[0] - margin > p.bbox[2]
                || cur.bbox[2] + margin < p.bbox[0]
                || cur.bbox[1] - margin > p.bbox[3]
                || cur.bbox[3] + margin < p.bbox[1])
        })
        .collect();
    if candidates.is_empty() {
        return false;
    }
    for &pt in cur.pts.iter().step_by((cur.pts.len() / 8).max(1)) {
        let inside_cnt = candidates
            .iter()
            .filter(|p| point_in_poly(pt, &p.pts))
            .count();
        if inside_cnt % 2 == 1 {
            return true;
        }
    }
    for &pt in cur.pts.iter().step_by((cur.pts.len() / 16).max(1)) {
        for p in &candidates {
            if point_to_loop_edge_dist(pt, &p.pts) <= 0.35 {
                return true;
            }
        }
    }
    false
}

fn point_in_poly(pt: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.saturating_sub(1);
    for i in 0..n {
        let a = poly[i];
        let b = poly[j];
        if ((a[1] > pt[1]) != (b[1] > pt[1]))
            && (pt[0] < (b[0] - a[0]) * (pt[1] - a[1]) / (b[1] - a[1] + 1e-18) + a[0])
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Overlap up to this depth is contact: flush faces, coordinate rounding, press-fit skins.
const PENETRATION_TOL_MM: f64 = 0.05;

/// Two parts of one assembly closer than this are resting on each other.
pub(crate) const CONTACT_TOL_MM: f64 = 0.1;

pub fn count_colliding_pairs(parts: &[MeshPart3mf]) -> usize {
    colliding_pairs(parts, |_, _| true).len()
}

/// Index pairs whose solids interpenetrate, among the pairs `consider` accepts.
pub fn colliding_pairs(
    parts: &[MeshPart3mf],
    consider: impl Fn(usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    use std::cell::OnceCell;
    let trees: Vec<_> = parts.iter().map(|_| OnceCell::new()).collect();
    let tree = |i: usize| {
        trees[i].get_or_init(|| crate::bvh::MeshBvh::build(&parts[i].verts, &parts[i].tris))
    };
    crate::broadphase::pairs(parts, 0.0, &[])
        .into_iter()
        .filter(|&(i, j)| {
            let (a, b) = (&parts[i], &parts[j]);
            consider(i, j)
                && aabb_overlap(
                    a.aabb_min,
                    a.aabb_max,
                    b.aabb_min,
                    b.aabb_max,
                    -PENETRATION_TOL_MM,
                )
                && parts_collide(tree(i), tree(j))
        })
        .collect()
}

/// True when two parts rest on, or are embedded in, each other.
pub(crate) fn parts_touch(
    a: &MeshPart3mf,
    tree_a: &crate::bvh::MeshBvh,
    b: &MeshPart3mf,
    tree_b: &crate::bvh::MeshBvh,
) -> bool {
    crate::clearance::symmetric_bvh_min_gap(a, tree_b, b, tree_a, CONTACT_TOL_MM) <= CONTACT_TOL_MM
        || parts_collide(tree_a, tree_b)
}

/// `p` is inside the solid and more than the penetration tolerance from its surface.
fn deep_inside(mesh: &crate::bvh::MeshBvh, p: [f64; 3]) -> bool {
    mesh.point_in_mesh(p)
        && mesh.min_distance_to_point(p, 2.0 * PENETRATION_TOL_MM) > PENETRATION_TOL_MM
}

/// `p` lies in both solids and is deep in at least one of them.
fn shared_interior(a: &crate::bvh::MeshBvh, b: &crate::bvh::MeshBvh, p: [f64; 3]) -> bool {
    a.point_in_mesh(p) && b.point_in_mesh(p) && (deep_inside(a, p) || deep_inside(b, p))
}

/// A vertex of `src` lies deep inside `dst`.
fn has_deep_vertex(src: &crate::bvh::MeshBvh, dst: &crate::bvh::MeshBvh) -> bool {
    src.verts.iter().any(|&v| deep_inside(dst, v))
}

fn solid_containment_overlap(a: &crate::bvh::MeshBvh, b: &crate::bvh::MeshBvh) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (amn, amx) = (a.nodes[0].min, a.nodes[0].max);
    let (bmn, bmx) = (b.nodes[0].min, b.nodes[0].max);
    let ov_min = [amn[0].max(bmn[0]), amn[1].max(bmn[1]), amn[2].max(bmn[2])];
    let ov_max = [amx[0].min(bmx[0]), amx[1].min(bmx[1]), amx[2].min(bmx[2])];
    if (0..3).any(|k| ov_max[k] - ov_min[k] <= PENETRATION_TOL_MM) {
        return false;
    }
    let ov_mid = [
        0.5 * (ov_min[0] + ov_max[0]),
        0.5 * (ov_min[1] + ov_max[1]),
        0.5 * (ov_min[2] + ov_max[2]),
    ];
    if shared_interior(a, b, ov_mid) {
        return true;
    }
    let probe_from = |src: &crate::bvh::MeshBvh, dst: &crate::bvh::MeshBvh| -> bool {
        let (mn, mx) = (src.nodes[0].min, src.nodes[0].max);
        let center = [
            0.5 * (mn[0] + mx[0]),
            0.5 * (mn[1] + mx[1]),
            0.5 * (mn[2] + mx[2]),
        ];
        if shared_interior(src, dst, center) {
            return true;
        }
        let step = (src.verts.len() / 8).max(1);
        for &v in src.verts.iter().step_by(step).take(8) {
            // Pull slightly toward centroid to avoid boundary ambiguity on coincident faces.
            let p = [
                v[0] + (center[0] - v[0]) * 0.02,
                v[1] + (center[1] - v[1]) * 0.02,
                v[2] + (center[2] - v[2]) * 0.02,
            ];
            if deep_inside(dst, v) || shared_interior(src, dst, p) {
                return true;
            }
        }
        false
    };
    probe_from(a, b) || probe_from(b, a)
}

// The triangle-pair overlap implies both original triangle/part filters
// because every part bound encloses all of its triangle bounds.
fn parts_collide(a: &crate::bvh::MeshBvh, b: &crate::bvh::MeshBvh) -> bool {
    let mut shallow = false;
    let deep = a.visit_pairs(
        b,
        &mut shallow,
        |_, (lo, hi), (blo, bhi)| aabb_overlap(lo, hi, blo, bhi, -0.01),
        |shallow, i, j| {
            let crossing = tri_crossing(&a.triangle(i), &b.triangle(j));
            *shallow |= crossing == Crossing::Shallow;
            crossing == Crossing::Deep
        },
    );
    solids_overlap(deep, shallow, a, b)
}

/// A shallow crossing is either contact or a real overlap seen through small triangles. A
/// vertex deep inside the other solid tells the two apart.
fn solids_overlap(
    deep: bool,
    shallow: bool,
    a: &crate::bvh::MeshBvh,
    b: &crate::bvh::MeshBvh,
) -> bool {
    deep || (shallow && (has_deep_vertex(a, b) || has_deep_vertex(b, a)))
        || solid_containment_overlap(a, b)
}

#[cfg(test)]
fn parts_collide_oracle(a: &MeshPart3mf, b: &MeshPart3mf) -> bool {
    let cand_b: Vec<usize> = b
        .tris
        .iter()
        .enumerate()
        .filter_map(|(ti, &[i0, i1, i2])| {
            let (mn, mx) = tri_aabb(
                b.verts[i0 as usize],
                b.verts[i1 as usize],
                b.verts[i2 as usize],
            );
            aabb_overlap(mn, mx, a.aabb_min, a.aabb_max, -0.01).then_some(ti)
        })
        .collect();
    let (mut deep, mut shallow) = (false, false);
    if !cand_b.is_empty() {
        for &[a0, a1, a2] in &a.tris {
            let (va, vb, vc) = (
                a.verts[a0 as usize],
                a.verts[a1 as usize],
                a.verts[a2 as usize],
            );
            let (amn, amx) = tri_aabb(va, vb, vc);
            if !aabb_overlap(amn, amx, b.aabb_min, b.aabb_max, -0.01) {
                continue;
            }
            for &bi in &cand_b {
                let [b0, b1, b2] = b.tris[bi];
                let (ua, ub, uc) = (
                    b.verts[b0 as usize],
                    b.verts[b1 as usize],
                    b.verts[b2 as usize],
                );
                let (bmn, bmx) = tri_aabb(ua, ub, uc);
                if aabb_overlap(amn, amx, bmn, bmx, -0.01) {
                    let crossing = tri_crossing(&[va, vb, vc], &[ua, ub, uc]);
                    deep |= crossing == Crossing::Deep;
                    shallow |= crossing == Crossing::Shallow;
                }
            }
        }
    }
    let ta = crate::bvh::MeshBvh::build(&a.verts, &a.tris);
    let tb = crate::bvh::MeshBvh::build(&b.verts, &b.tris);
    solids_overlap(deep, shallow, &ta, &tb)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Crossing {
    None,
    /// Touching, or crossing by no more than the tolerance.
    Shallow,
    Deep,
}

fn tri_crossing(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> Crossing {
    let mut worst = Crossing::None;
    for (edges, face) in [(a, b), (b, a)] {
        for k in 0..3 {
            worst = worst.max(seg_crossing(edges[k], edges[(k + 1) % 3], face));
            if worst == Crossing::Deep {
                return worst;
            }
        }
    }
    worst
}

/// Classifies one edge against one triangle, with every margin in millimetres. A deep crossing
/// passes the face plane by more than the tolerance on both sides, at a point more than the
/// tolerance inside the face outline. Flush faces meet only on outlines, at any rotation.
fn seg_crossing(p0: [f64; 3], p1: [f64; 3], t: &[[f64; 3]; 3]) -> Crossing {
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let len = dot(n, n).sqrt();
    if len < 1e-12 {
        return Crossing::None;
    }
    let d0 = dot(sub(p0, t[0]), n) / len;
    let d1 = dot(sub(p1, t[0]), n) / len;
    if (d0 > 0.0) == (d1 > 0.0) {
        return Crossing::None;
    }
    let s = d0 / (d0 - d1);
    let hit: [f64; 3] = std::array::from_fn(|k| p0[k] + (p1[k] - p0[k]) * s);
    let mut margin = d0.abs().min(d1.abs());
    for k in 0..3 {
        let inward = cross(n, sub(t[(k + 1) % 3], t[k]));
        let inside = dot(sub(hit, t[k]), inward) / dot(inward, inward).sqrt();
        if inside < -1e-6 {
            return Crossing::None;
        }
        margin = margin.min(inside);
    }
    if margin > PENETRATION_TOL_MM {
        Crossing::Deep
    } else {
        Crossing::Shallow
    }
}

#[cfg(test)]
fn tri_aabb(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    (
        [
            a[0].min(b[0]).min(c[0]),
            a[1].min(b[1]).min(c[1]),
            a[2].min(b[2]).min(c[2]),
        ],
        [
            a[0].max(b[0]).max(c[0]),
            a[1].max(b[1]).max(c[1]),
            a[2].max(b[2]).max(c[2]),
        ],
    )
}

fn aabb_overlap(amn: [f64; 3], amx: [f64; 3], bmn: [f64; 3], bmx: [f64; 3], pad: f64) -> bool {
    amn[0] <= bmx[0] + pad
        && amx[0] + pad >= bmn[0]
        && amn[1] <= bmx[1] + pad
        && amx[1] + pad >= bmn[1]
        && amn[2] <= bmx[2] + pad
        && amx[2] + pad >= bmn[2]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod differential;

#[cfg(test)]
mod tests {
    use super::{MAX_SLICES, count_colliding_pairs, slice_and_detect_islands, slice_count};
    use crate::mesh3mf::{MeshPart3mf, rotate_mesh_part_around_axis};
    use crate::tests::make_box_mesh;

    fn collide_when_rotated(a: &MeshPart3mf, b: &MeshPart3mf, axis: [f64; 3], deg: f64) -> bool {
        let turn = |p| rotate_mesh_part_around_axis(p, [0.0; 3], axis, deg);
        count_colliding_pairs(&[turn(a), turn(b)]) > 0
    }

    #[test]
    fn heights_that_cannot_be_heights_give_no_slices() {
        let cube = [make_box_mesh("Cube", 1, 0., 10., 0., 10., 0., 10.)];
        for z_max in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            1e9,
            -1.0,
        ] {
            let (slices, islands) = slice_and_detect_islands(&cube, z_max);
            assert!(slices.is_empty() && islands == 0, "{z_max}");
        }
        for dz in [0.0, -0.2, f64::NAN, f64::INFINITY] {
            assert_eq!(slice_count(10.0, dz), None, "{dz}");
        }
        assert_eq!(slice_count(0.0, 0.2), Some(1));
        assert_eq!(slice_count(270.05, 0.2), Some(1350));
        assert_eq!(slice_count(MAX_SLICES as f64, 0.5), None);
    }

    #[test]
    fn damaged_triangles_do_not_change_the_slices() {
        let good = make_box_mesh("Cube", 1, 0., 10., 0., 10., 0., 10.);
        let mut damaged = good.clone();
        damaged.verts.push([5.0, 5.0, f64::NAN]);
        damaged.verts.push([f64::INFINITY, 5.0, 5.0]);
        damaged.tris.insert(0, [0, 1, 4_000_000_000]);
        damaged.tris.insert(5, [0, 6, 8]);
        damaged.tris.push([0, 6, 9]);
        let (expected, _) = slice_and_detect_islands(&[good], 9.95);
        let (slices, islands) = slice_and_detect_islands(&[damaged], 9.95);
        assert_eq!((expected.len(), slices.len(), islands), (50, 50, 0));
        for (a, b) in expected.iter().zip(&slices) {
            assert!((a.area_mm2 - 100.0).abs() < 1e-6, "{a:?}");
            assert!((a.area_mm2 - b.area_mm2).abs() < 1e-9, "{a:?} {b:?}");
            assert!((a.perimeter_mm - b.perimeter_mm).abs() < 1e-9);
        }
    }

    #[test]
    fn flush_faces_never_collide_at_any_rotation() {
        let a = make_box_mesh("A", 1, 0., 20., 0., 10., 0., 10.);
        // Neighbours on A's front face, on its top, and an equal box sharing a whole face.
        for b in [
            make_box_mesh("B", 2, 5., 10., -5., 0., 0., 10.),
            make_box_mesh("B", 2, 3., 11., 2., 7., 10., 14.),
            make_box_mesh("B", 2, 0., 20., -10., 0., 0., 10.),
        ] {
            for axis in [[0., 0., 1.], [1., 0., 0.], [1., 2., 3.]] {
                for deg in [0., 17., 30., 45., 90., 133.7] {
                    assert!(!collide_when_rotated(&a, &b, axis, deg), "{axis:?} {deg}");
                }
            }
        }
    }

    #[test]
    fn penetration_is_judged_in_millimetres_not_edge_fractions() {
        // The same overlap on a 200 mm part and on a 4 mm part must give the same verdict.
        for (length, x0, x1) in [(200., 50., 60.), (4., 1., 2.)] {
            let a = make_box_mesh("A", 1, 0., length, 0., 10., 0., 10.);
            for (depth, expected) in [(0.0, false), (0.03, false), (0.3, true), (2.0, true)] {
                let b = make_box_mesh("B", 2, x0, x1, -5., depth, 0., 10.);
                for deg in [0., 45.] {
                    assert_eq!(
                        collide_when_rotated(&a, &b, [0., 0., 1.], deg),
                        expected,
                        "length {length}, depth {depth}, {deg} degrees"
                    );
                }
            }
        }
    }

    #[test]
    fn crossing_bars_and_nested_solids_still_collide() {
        // Neither bar has a vertex inside the other.
        let x = make_box_mesh("X", 1, -20., 20., -2., 2., 0., 4.);
        let y = make_box_mesh("Y", 2, -1.5, 1.5, -20., 20., 1., 3.);
        let outer = make_box_mesh("Outer", 1, 0., 20., 0., 20., 0., 20.);
        let inner = make_box_mesh("Inner", 2, 5., 15., 5., 15., 5., 15.);
        for deg in [0., 45.] {
            assert!(collide_when_rotated(&x, &y, [0., 0., 1.], deg));
            assert!(collide_when_rotated(&outer, &inner, [0., 0., 1.], deg));
        }
    }
}
