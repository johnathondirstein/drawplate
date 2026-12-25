#![forbid(unsafe_code)]

use crate::tri_predicates::dist_sq_point_aabb;
pub use crate::tri_predicates::{
    aabb_overlap_3d, add3, cross3, dist_sq3, dot3, min_dist_sq_point_to_tri, normalize, ray_aabb,
    ray_hits_tri, scale3, sub3, tri_tri_intersects,
};
mod traversal;
pub(crate) use traversal::Stack;

/// The corners of a triangle. `None` when an index points past the vertices or a coordinate is not a
/// finite number, so a damaged mesh loses that triangle and nothing else.
pub(crate) fn mesh_triangle(verts: &[[f64; 3]], tri: [u32; 3]) -> Option<[[f64; 3]; 3]> {
    let corner = |i: u32| {
        verts
            .get(i as usize)
            .copied()
            .filter(|v| v.iter().all(|x| x.is_finite()))
    };
    Some([corner(tri[0])?, corner(tri[1])?, corner(tri[2])?])
}

#[derive(Debug, Clone)]
pub(crate) struct BvhNode {
    pub(crate) min: [f64; 3],
    pub(crate) max: [f64; 3],
    pub(crate) left: usize,
    pub(crate) right: usize,
    pub(crate) start: usize,
    pub(crate) count: usize,
}

#[derive(Debug, Clone)]
pub struct MeshBvh {
    pub(crate) verts: Vec<[f64; 3]>,
    pub(crate) tris: Vec<[u32; 3]>,
    /// The usable triangles, in node order. Those that [`mesh_triangle`] refuses are not here.
    pub(crate) tri_indices: Vec<usize>,
    pub(crate) tri_aabbs: Vec<([f64; 3], [f64; 3])>,
    pub(crate) nodes: Vec<BvhNode>,
}

impl MeshBvh {
    pub fn build(verts: &[[f64; 3]], tris: &[[u32; 3]]) -> Self {
        let n = tris.len();
        let mut tri_aabbs = Vec::with_capacity(n);
        let mut centroids = Vec::with_capacity(n);
        let mut tri_indices = Vec::with_capacity(n);
        for (i, &tri) in tris.iter().enumerate() {
            let Some([a, b, c]) = mesh_triangle(verts, tri) else {
                // Both lists are looked up by triangle number, so the place has to stay.
                tri_aabbs.push(([0.0; 3], [0.0; 3]));
                centroids.push([0.0; 3]);
                continue;
            };
            let mn = [
                a[0].min(b[0]).min(c[0]),
                a[1].min(b[1]).min(c[1]),
                a[2].min(b[2]).min(c[2]),
            ];
            let mx = [
                a[0].max(b[0]).max(c[0]),
                a[1].max(b[1]).max(c[1]),
                a[2].max(b[2]).max(c[2]),
            ];
            tri_aabbs.push((mn, mx));
            centroids.push([
                (a[0] + b[0] + c[0]) / 3.0,
                (a[1] + b[1] + c[1]) / 3.0,
                (a[2] + b[2] + c[2]) / 3.0,
            ]);
            tri_indices.push(i);
        }
        let usable = tri_indices.len();
        let mut bvh = Self {
            verts: verts.to_vec(),
            tris: tris.to_vec(),
            tri_indices,
            tri_aabbs,
            nodes: Vec::with_capacity((usable / 4).max(1) * 2),
        };
        if usable > 0 {
            bvh.build_node(0, usable, &centroids);
        }
        bvh
    }

    fn build_node(&mut self, start: usize, count: usize, centroids: &[[f64; 3]]) -> usize {
        let mut mn = [f64::INFINITY; 3];
        let mut mx = [f64::NEG_INFINITY; 3];
        let mut lo = mn;
        let mut hi = mx;
        for &idx in &self.tri_indices[start..start + count] {
            let (tmn, tmx) = self.tri_aabbs[idx];
            for k in 0..3 {
                lo[k] = lo[k].min(centroids[idx][k]);
                hi[k] = hi[k].max(centroids[idx][k]);
                mn[k] = mn[k].min(tmn[k]);
                mx[k] = mx[k].max(tmx[k]);
            }
        }
        let node_idx = self.nodes.len();
        self.nodes.push(BvhNode {
            min: mn,
            max: mx,
            left: 0,
            right: 0,
            start,
            count,
        });
        if count <= 8 {
            return node_idx;
        }
        let ext = sub3(hi, lo);
        let axis = if ext[1] > ext[0] && ext[1] >= ext[2] {
            1
        } else if ext[2] > ext[0] && ext[2] >= ext[1] {
            2
        } else {
            0
        };
        let slice = &mut self.tri_indices[start..start + count];
        let mid = count / 2;
        slice.select_nth_unstable_by(mid, |&a, &b| {
            centroids[a][axis]
                .total_cmp(&centroids[b][axis])
                .then(a.cmp(&b))
        });
        self.nodes[node_idx].count = 0;
        let left = self.build_node(start, mid, centroids);
        let right = self.build_node(start + mid, count - mid, centroids);
        self.nodes[node_idx].left = left;
        self.nodes[node_idx].right = right;
        node_idx
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn ray_hits_any(&self, orig: [f64; 3], dir: [f64; 3], t_min: f64, t_max: f64) -> bool {
        self.ray_hits_filtered(orig, dir, t_min, t_max, false)
    }

    /// Like `ray_hits_any`, but only hits triangles whose outward normal has `nz > 0`.
    pub fn ray_hits_upward_any(
        &self,
        orig: [f64; 3],
        dir: [f64; 3],
        t_min: f64,
        t_max: f64,
    ) -> bool {
        self.ray_hits_filtered(orig, dir, t_min, t_max, true)
    }

    fn ray_hits_filtered(
        &self,
        orig: [f64; 3],
        dir: [f64; 3],
        t_min: f64,
        t_max: f64,
        upward_only: bool,
    ) -> bool {
        if self.nodes.is_empty()
            || !orig.iter().chain(&dir).all(|x| x.is_finite())
            || t_min.is_nan()
            || t_max.is_nan()
            || t_max < t_min
        {
            return false;
        }
        let inv = [
            if dir[0].abs() > 1e-15 {
                1.0 / dir[0]
            } else {
                f64::INFINITY
            },
            if dir[1].abs() > 1e-15 {
                1.0 / dir[1]
            } else {
                f64::INFINITY
            },
            if dir[2].abs() > 1e-15 {
                1.0 / dir[2]
            } else {
                f64::INFINITY
            },
        ];
        let mut stack = Stack::<usize, 64>::default();
        stack.push(0usize);
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni];
            if !ray_aabb(orig, dir, inv, n.min, n.max, t_min, t_max) {
                continue;
            }
            if n.count > 0 {
                for &ti in &self.tri_indices[n.start..n.start + n.count] {
                    let [i0, i1, i2] = self.tris[ti];
                    let a = self.verts[i0 as usize];
                    let b = self.verts[i1 as usize];
                    let c = self.verts[i2 as usize];
                    if upward_only {
                        let nz = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                        if nz <= 0.0 {
                            continue;
                        }
                    }
                    if ray_hits_tri(orig, dir, t_min, t_max, a, b, c).is_some() {
                        return true;
                    }
                }
            } else {
                stack.push(n.left);
                stack.push(n.right);
            }
        }
        false
    }

    pub fn point_in_mesh(&self, p: [f64; 3]) -> bool {
        if self.nodes.is_empty() || !p.iter().all(|x| x.is_finite()) {
            return false;
        }
        let root = &self.nodes[0];
        if p[0] < root.min[0]
            || p[0] > root.max[0]
            || p[1] < root.min[1]
            || p[1] > root.max[1]
            || p[2] < root.min[2]
            || p[2] > root.max[2]
        {
            return false;
        }
        // A ray through a shared edge counts both triangles. Two of three rays must agree.
        let odd = |dir| self.count_ray_crossings(p, normalize(dir)) % 2 == 1;
        let first = odd([0.91731, 0.31197, 0.24713]);
        if odd([-0.517, 0.619, 0.591]) == first {
            first
        } else {
            odd([0.271, -0.683, 0.678])
        }
    }

    fn count_ray_crossings(&self, orig: [f64; 3], dir: [f64; 3]) -> usize {
        let inv = [
            if dir[0].abs() > 1e-15 {
                1.0 / dir[0]
            } else {
                f64::INFINITY
            },
            if dir[1].abs() > 1e-15 {
                1.0 / dir[1]
            } else {
                f64::INFINITY
            },
            if dir[2].abs() > 1e-15 {
                1.0 / dir[2]
            } else {
                f64::INFINITY
            },
        ];
        let mut hits = 0usize;
        let mut stack = Stack::<usize, 64>::default();
        stack.push(0usize);
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni];
            if !ray_aabb(orig, dir, inv, n.min, n.max, 1e-6, 1e6) {
                continue;
            }
            if n.count > 0 {
                for &ti in &self.tri_indices[n.start..n.start + n.count] {
                    let [i0, i1, i2] = self.tris[ti];
                    if ray_hits_tri(
                        orig,
                        dir,
                        1e-6,
                        1e6,
                        self.verts[i0 as usize],
                        self.verts[i1 as usize],
                        self.verts[i2 as usize],
                    )
                    .is_some()
                    {
                        hits += 1;
                    }
                }
            } else {
                stack.push(n.left);
                stack.push(n.right);
            }
        }
        hits
    }

    pub fn query_aabb(&self, mn: [f64; 3], mx: [f64; 3], out: &mut Vec<usize>) {
        out.clear();
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = Stack::<usize, 64>::default();
        stack.push(0usize);
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni];
            if !aabb_overlap_3d(mn, mx, n.min, n.max) {
                continue;
            }
            if n.count > 0 {
                for &ti in &self.tri_indices[n.start..n.start + n.count] {
                    let (tmn, tmx) = self.tri_aabbs[ti];
                    if aabb_overlap_3d(mn, mx, tmn, tmx) {
                        out.push(ti);
                    }
                }
            } else {
                stack.push(n.left);
                stack.push(n.right);
            }
        }
    }

    pub fn min_distance_to_point(&self, p: [f64; 3], max_search: f64) -> f64 {
        if self.nodes.is_empty()
            || !p.iter().all(|x| x.is_finite())
            || max_search.is_nan()
            || max_search < 0.0
        {
            return f64::INFINITY;
        }
        let mut best_sq = max_search * max_search;
        let mut stack = Stack::<usize, 64>::default();
        stack.push(0usize);
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni];
            if dist_sq_point_aabb(p, n.min, n.max) > best_sq {
                continue;
            }
            if n.count > 0 {
                for &ti in &self.tri_indices[n.start..n.start + n.count] {
                    let [i0, i1, i2] = self.tris[ti];
                    let (d2, _) = min_dist_sq_point_to_tri(
                        p,
                        self.verts[i0 as usize],
                        self.verts[i1 as usize],
                        self.verts[i2 as usize],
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
        best_sq.sqrt()
    }
}

#[test]
fn one_ray_through_an_edge_does_not_flip_point_in_mesh() {
    let cube = crate::tests::make_box_mesh("Cube", 1, 0., 10., 0., 10., 0., 10.);
    let bvh = MeshBvh::build(&cube.verts, &cube.tris);
    // The first ray leaves through (10, 5, 5), on the diagonal shared by both +X triangles.
    let t = 5.0 / 0.91731;
    let p = [5.0, 5.0 - 0.31197 * t, 5.0 - 0.24713 * t];
    assert!(bvh.point_in_mesh(p));
    assert!(bvh.point_in_mesh([5.0; 3]));
    assert!(!bvh.point_in_mesh([5.0, 5.0, 10.5]));
}

#[test]
fn a_damaged_triangle_is_left_out_of_the_tree() {
    let cube = crate::tests::make_box_mesh("Cube", 1, 0., 10., 0., 10., 0., 10.);
    let (mut verts, mut tris) = (cube.verts, cube.tris);
    verts.push([f64::NAN, 5.0, 5.0]);
    verts.push([5.0, f64::INFINITY, 5.0]);
    // Before, between and after the good ones, so a shifted number would show.
    tris.insert(0, [0, 1, 99]);
    tris.insert(6, [0, 1, 8]);
    tris.push([9, u32::MAX, 2]);
    let bvh = MeshBvh::build(&verts, &tris);
    let mut kept = bvh.tri_indices.clone();
    kept.sort_unstable();
    assert_eq!(kept, [1, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12, 13]);
    assert_eq!((bvh.nodes[0].min, bvh.nodes[0].max), ([0.0; 3], [10.0; 3]));
    assert!(bvh.point_in_mesh([5.0, 4.0, 3.0]));
    assert!(!bvh.point_in_mesh([5.0, 4.0, 11.0]));
    assert!((bvh.min_distance_to_point([5.0, 4.0, 12.0], 5.0) - 2.0).abs() < 1e-9);

    let nothing_left = MeshBvh::build(&verts, &[[0, 1, 99], [8, 8, 8]]);
    assert!(nothing_left.is_empty());
    assert!(!nothing_left.point_in_mesh([5.0; 3]));
    assert!(MeshBvh::build(&[], &[[0, 0, 0]]).is_empty());
}
