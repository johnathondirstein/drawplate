#![forbid(unsafe_code)]

use crate::bvh::{MeshBvh, aabb_overlap_3d, dot3, mesh_triangle, min_dist_sq_point_to_tri, sub3};
use crate::mesh3mf::MeshPart3mf;

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

/// Exact squared distance between 3D line segments p0-p1 and q0-q1 (Ericson, Real-Time Collision Detection).
pub fn segment_segment_dist_sq(p0: [f64; 3], p1: [f64; 3], q0: [f64; 3], q1: [f64; 3]) -> f64 {
    let d1 = sub3(p1, p0);
    let d2 = sub3(q1, q0);
    let r = sub3(p0, q0);
    let a = dot3(d1, d1);
    let e = dot3(d2, d2);
    let f = dot3(d2, r);
    let eps = 1e-12;

    let (s, t) = if a <= eps && e <= eps {
        (0.0, 0.0)
    } else if a <= eps {
        (0.0, clamp01(f / e))
    } else {
        let c = dot3(d1, r);
        if e <= eps {
            (clamp01(-c / a), 0.0)
        } else {
            let b = dot3(d1, d2);
            let denom = a * e - b * b;
            let mut s = if denom != 0.0 {
                clamp01((b * f - c * e) / denom)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = clamp01(-c / a);
            } else if t > 1.0 {
                t = 1.0;
                s = clamp01((b - c) / a);
            }
            (s, t)
        }
    };

    let c1 = [p0[0] + d1[0] * s, p0[1] + d1[1] * s, p0[2] + d1[2] * s];
    let c2 = [q0[0] + d2[0] * t, q0[1] + d2[1] * t, q0[2] + d2[2] * t];
    let dx = c1[0] - c2[0];
    let dy = c1[1] - c2[1];
    let dz = c1[2] - c2[2];
    dx * dx + dy * dy + dz * dz
}

/// Exact squared distance between two non-intersecting triangles in 3D:
/// checks all 6 vertex-to-opposite-triangle distances and all 9 edge-to-edge distances.
pub fn tri_tri_dist_sq(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> f64 {
    let mut best = f64::INFINITY;
    for &p in &a {
        let (d2, _) = min_dist_sq_point_to_tri(p, b[0], b[1], b[2]);
        if d2 < best {
            best = d2;
        }
    }
    for &q in &b {
        let (d2, _) = min_dist_sq_point_to_tri(q, a[0], a[1], a[2]);
        if d2 < best {
            best = d2;
        }
    }
    for i in 0..3 {
        let p0 = a[i];
        let p1 = a[(i + 1) % 3];
        for j in 0..3 {
            let d2 = segment_segment_dist_sq(p0, p1, b[j], b[(j + 1) % 3]);
            if d2 < best {
                best = d2;
            }
        }
    }
    best
}

#[inline]
pub(crate) fn dist_sq_aabb_aabb(amn: [f64; 3], amx: [f64; 3], bmn: [f64; 3], bmx: [f64; 3]) -> f64 {
    let mut sq = 0.0;
    for k in 0..3 {
        if amx[k] < bmn[k] {
            let d = bmn[k] - amx[k];
            sq += d * d;
        } else if bmx[k] < amn[k] {
            let d = amn[k] - bmx[k];
            sq += d * d;
        }
    }
    sq
}

/// Branch-and-bound minimum surface distance between meshes `a` and `b` using `bvh_b`,
/// including exact 9-pair edge-edge checks so skew thin ribs cannot hide between vertices.
/// Triangles with a missing or non-finite corner are skipped on both sides.
pub fn bvh_min_tri_tri_dist(
    a: &MeshPart3mf,
    bvh_b: &MeshBvh,
    b: &MeshPart3mf,
    upper_bound: f64,
) -> f64 {
    if bvh_b.nodes.is_empty() {
        return upper_bound;
    }
    let mut best_sq = upper_bound * upper_bound;
    let mut stack = crate::bvh::Stack::<usize, 64>::default();
    let pad = upper_bound;
    let b_mn = [
        b.aabb_min[0] - pad,
        b.aabb_min[1] - pad,
        b.aabb_min[2] - pad,
    ];
    let b_mx = [
        b.aabb_max[0] + pad,
        b.aabb_max[1] + pad,
        b.aabb_max[2] + pad,
    ];

    for &tri in &a.tris {
        let Some([va, vb, vc]) = mesh_triangle(&a.verts, tri) else {
            continue;
        };
        let amn = [
            va[0].min(vb[0]).min(vc[0]),
            va[1].min(vb[1]).min(vc[1]),
            va[2].min(vb[2]).min(vc[2]),
        ];
        let amx = [
            va[0].max(vb[0]).max(vc[0]),
            va[1].max(vb[1]).max(vc[1]),
            va[2].max(vb[2]).max(vc[2]),
        ];
        if !aabb_overlap_3d(amn, amx, b_mn, b_mx) {
            continue;
        }
        if dist_sq_aabb_aabb(amn, amx, b.aabb_min, b.aabb_max) >= best_sq {
            continue;
        }

        stack.push(0);
        while let Some(ni) = stack.pop() {
            let n = &bvh_b.nodes[ni];
            if dist_sq_aabb_aabb(amn, amx, n.min, n.max) >= best_sq {
                continue;
            }
            if n.count > 0 {
                for &ti in &bvh_b.tri_indices[n.start..n.start + n.count] {
                    let (tmn, tmx) = bvh_b.tri_aabbs[ti];
                    if dist_sq_aabb_aabb(amn, amx, tmn, tmx) >= best_sq {
                        continue;
                    }
                    let [j0, j1, j2] = bvh_b.tris[ti];
                    let d2 = tri_tri_dist_sq(
                        [va, vb, vc],
                        [
                            bvh_b.verts[j0 as usize],
                            bvh_b.verts[j1 as usize],
                            bvh_b.verts[j2 as usize],
                        ],
                    );
                    if d2 < best_sq {
                        best_sq = d2;
                    }
                }
            } else {
                stack.push(n.left);
                stack.push(n.right);
            }
        }
    }
    best_sq.sqrt()
}

#[test]
fn damaged_triangles_do_not_change_the_distance() {
    let a = crate::tests::make_box_mesh("A", 1, 0., 10., 0., 10., 0., 10.);
    let b = crate::tests::make_box_mesh("B", 2, 12., 20., 0., 10., 0., 10.);
    let damaged = |mesh: &MeshPart3mf| {
        let mut mesh = mesh.clone();
        mesh.verts.push([11.0, f64::NAN, 5.0]);
        mesh.tris.insert(0, [0, 1, 500]);
        mesh.tris.push([0, 8, 2]);
        mesh
    };
    let gap = |a: &MeshPart3mf, b: &MeshPart3mf| {
        bvh_min_tri_tri_dist(a, &MeshBvh::build(&b.verts, &b.tris), b, 5.0)
    };
    let (bad_a, bad_b) = (damaged(&a), damaged(&b));
    for (a, b) in [(&a, &b), (&bad_a, &b), (&a, &bad_b), (&bad_a, &bad_b)] {
        assert!((gap(a, b) - 2.0).abs() < 1e-9, "{}", gap(a, b));
    }
    // With no usable triangle on one side, nothing is nearer than the bound.
    let mut empty = a.clone();
    empty.tris = vec![[0, 1, 500]];
    assert_eq!(gap(&empty, &b), 5.0);
    assert_eq!(gap(&b, &empty), 5.0);
}
