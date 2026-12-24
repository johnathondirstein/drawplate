#![forbid(unsafe_code)]

#[inline]
pub fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
pub fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub fn dist_sq3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

pub fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = dot3(v, v).sqrt();
    if l > 1e-12 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0, 0.0, 1.0]
    }
}

pub fn aabb_overlap_3d(amn: [f64; 3], amx: [f64; 3], bmn: [f64; 3], bmx: [f64; 3]) -> bool {
    amn[0] <= bmx[0]
        && amx[0] >= bmn[0]
        && amn[1] <= bmx[1]
        && amx[1] >= bmn[1]
        && amn[2] <= bmx[2]
        && amx[2] >= bmn[2]
}

pub fn dist_sq_point_aabb(p: [f64; 3], mn: [f64; 3], mx: [f64; 3]) -> f64 {
    let mut sq = 0.0;
    for k in 0..3 {
        if p[k] < mn[k] {
            let d = mn[k] - p[k];
            sq += d * d;
        } else if p[k] > mx[k] {
            let d = p[k] - mx[k];
            sq += d * d;
        }
    }
    sq
}

pub fn ray_aabb(
    orig: [f64; 3],
    dir: [f64; 3],
    inv: [f64; 3],
    mn: [f64; 3],
    mx: [f64; 3],
    mut tmin: f64,
    mut tmax: f64,
) -> bool {
    for k in 0..3 {
        if dir[k].abs() <= 1e-15 {
            if orig[k] < mn[k] - 1e-7 || orig[k] > mx[k] + 1e-7 {
                return false;
            }
            continue;
        }
        let mut t0 = (mn[k] - orig[k]) * inv[k];
        let mut t1 = (mx[k] - orig[k]) * inv[k];
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmax < tmin {
            return false;
        }
    }
    true
}

pub fn ray_hits_tri(
    orig: [f64; 3],
    dir: [f64; 3],
    t_min: f64,
    t_max: f64,
    v0: [f64; 3],
    v1: [f64; 3],
    v2: [f64; 3],
) -> Option<f64> {
    let e1 = sub3(v1, v0);
    let e2 = sub3(v2, v0);
    let h = cross3(dir, e2);
    let a = dot3(e1, h);
    if a.abs() < 1e-11 {
        return None;
    }
    let f = 1.0 / a;
    let s = sub3(orig, v0);
    let u = f * dot3(s, h);
    if !(-1e-7..=1.0 + 1e-7).contains(&u) {
        return None;
    }
    let q = cross3(s, e1);
    let v = f * dot3(dir, q);
    if v < -1e-7 || u + v > 1.0 + 1e-7 {
        return None;
    }
    let t = f * dot3(e2, q);
    if t >= t_min && t <= t_max {
        Some(t)
    } else {
        None
    }
}

pub fn tri_tri_intersects(
    a0: [f64; 3],
    a1: [f64; 3],
    a2: [f64; 3],
    b0: [f64; 3],
    b1: [f64; 3],
    b2: [f64; 3],
) -> bool {
    let sa = [a0, a1, a2];
    let sb = [b0, b1, b2];
    let na = cross3(sub3(a1, a0), sub3(a2, a0));
    let nalen = dot3(na, na).sqrt();
    if nalen < 1e-12 {
        return false;
    }
    let u_na = scale3(na, 1.0 / nalen);
    let nb = cross3(sub3(b1, b0), sub3(b2, b0));
    let nblen = dot3(nb, nb).sqrt();
    if nblen < 1e-12 {
        return false;
    }
    let u_nb = scale3(nb, 1.0 / nblen);

    let d_b = [
        dot3(sub3(b0, a0), u_na),
        dot3(sub3(b1, a0), u_na),
        dot3(sub3(b2, a0), u_na),
    ];
    if d_b.iter().all(|&d| d >= -1e-3) || d_b.iter().all(|&d| d <= 1e-3) {
        return false;
    }
    let d_a = [
        dot3(sub3(a0, b0), u_nb),
        dot3(sub3(a1, b0), u_nb),
        dot3(sub3(a2, b0), u_nb),
    ];
    if d_a.iter().all(|&d| d >= -1e-3) || d_a.iter().all(|&d| d <= 1e-3) {
        return false;
    }

    (0..3).any(|k| seg_crosses_tri_strict(sa[k], sa[(k + 1) % 3], &sb))
        || (0..3).any(|k| seg_crosses_tri_strict(sb[k], sb[(k + 1) % 3], &sa))
}

fn seg_crosses_tri_strict(p0: [f64; 3], p1: [f64; 3], t: &[[f64; 3]; 3]) -> bool {
    let d = sub3(p1, p0);
    let e1 = sub3(t[1], t[0]);
    let e2 = sub3(t[2], t[0]);
    let h = cross3(d, e2);
    let a = dot3(e1, h);
    if a.abs() < 1e-10 {
        return false;
    }
    let f = 1.0 / a;
    let s = sub3(p0, t[0]);
    let u = f * dot3(s, h);
    if !(1e-5..=1.0 - 1e-5).contains(&u) {
        return false;
    }
    let q = cross3(s, e1);
    let v = f * dot3(d, q);
    if v < 1e-5 || u + v > 1.0 - 1e-5 {
        return false;
    }
    let dist = f * dot3(e2, q);
    (2e-3..=1.0 - 2e-3).contains(&dist)
}

/// Ericson (Real-Time Collision Detection) exact closest point on triangle (a, b, c) to point p.
pub fn min_dist_sq_point_to_tri(
    p: [f64; 3],
    a: [f64; 3],
    b: [f64; 3],
    c: [f64; 3],
) -> (f64, [f64; 3]) {
    let ab = sub3(b, a);
    let ac = sub3(c, a);
    let ap = sub3(p, a);
    let d1 = dot3(ab, ap);
    let d2 = dot3(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (dist_sq3(p, a), a);
    }

    let bp = sub3(p, b);
    let d3 = dot3(ab, bp);
    let d4 = dot3(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (dist_sq3(p, b), b);
    }

    let vc = d1 * d4 - d3 * d2;
    // A collapsed edge has zero length and no parameter. The other edges cover it.
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 - d3 > 0.0 {
        let v = d1 / (d1 - d3);
        let q = add3(a, scale3(ab, v));
        return (dist_sq3(p, q), q);
    }

    let cp = sub3(p, c);
    let d5 = dot3(ab, cp);
    let d6 = dot3(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (dist_sq3(p, c), c);
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 - d6 > 0.0 {
        let w = d2 / (d2 - d6);
        let q = add3(a, scale3(ac, w));
        return (dist_sq3(p, q), q);
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0 {
        let bc = sub3(c, b);
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let q = add3(b, scale3(bc, w));
        return (dist_sq3(p, q), q);
    }

    let area = va + vb + vc;
    if area <= 0.0 {
        // No interior: rounding let a sliver past every edge test. Its corners bound it.
        return [a, b, c].map(|q| (dist_sq3(p, q), q)).into_iter().fold(
            (f64::INFINITY, a),
            |best, next| {
                if next.0 < best.0 { next } else { best }
            },
        );
    }
    let denom = 1.0 / area;
    let v = vb * denom;
    let w = vc * denom;
    let q = add3(a, add3(scale3(ab, v), scale3(ac, w)));
    (dist_sq3(p, q), q)
}

/// Exact distance from point `p` to triangle `(a, b, c)` clipped to `z in [z_min, z_max]`.
pub fn min_dist_to_z_clipped_tri(
    p: [f64; 3],
    a: [f64; 3],
    b: [f64; 3],
    c: [f64; 3],
    z_min: f64,
    z_max: f64,
) -> f64 {
    let zlo = a[2].min(b[2]).min(c[2]);
    let zhi = a[2].max(b[2]).max(c[2]);
    if zhi < z_min || zlo > z_max {
        return f64::INFINITY;
    }
    let clipped = clip_tri_z_band([a, b, c], z_min, z_max);
    if clipped.len() < 3 {
        return f64::INFINITY;
    }
    let mut best_sq = f64::INFINITY;
    for i in 1..(clipped.len() - 1) {
        let (d2, _) = min_dist_sq_point_to_tri(p, clipped[0], clipped[i], clipped[i + 1]);
        if d2 < best_sq {
            best_sq = d2;
        }
    }
    best_sq.sqrt()
}

fn clip_tri_z_band(tri: [[f64; 3]; 3], z_min: f64, z_max: f64) -> Vec<[f64; 3]> {
    let step1 = clip_poly_z(&tri, z_min, true);
    if step1.len() < 3 {
        return Vec::new();
    }
    clip_poly_z(&step1, z_max, false)
}

fn clip_poly_z(poly: &[[f64; 3]], z_plane: f64, keep_greater: bool) -> Vec<[f64; 3]> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    let inside = |v: [f64; 3]| {
        if keep_greater {
            v[2] >= z_plane
        } else {
            v[2] <= z_plane
        }
    };
    let interp = |u: [f64; 3], v: [f64; 3]| -> [f64; 3] {
        let dz = v[2] - u[2];
        let t = if dz.abs() > 1e-14 {
            ((z_plane - u[2]) / dz).clamp(0.0, 1.0)
        } else {
            0.0
        };
        [u[0] + t * (v[0] - u[0]), u[1] + t * (v[1] - u[1]), z_plane]
    };
    for i in 0..poly.len() {
        let cur = poly[i];
        let nxt = poly[(i + 1) % poly.len()];
        let (ci, ni) = (inside(cur), inside(nxt));
        if ci && ni {
            out.push(nxt);
        } else if ci && !ni {
            out.push(interp(cur, nxt));
        } else if !ci && ni {
            out.push(interp(cur, nxt));
            out.push(nxt);
        }
    }
    out
}

#[test]
fn collapsed_triangles_measure_as_segments_or_points() {
    let (o, x, p) = ([0.0; 3], [1.0, 0.0, 0.0], [0.5, 1.0, 0.0]);
    // Each collapsed edge in turn leaves the segment from o to x.
    for (a, b, c) in [(o, o, x), (o, x, o), (x, o, o), (o, x, x)] {
        let (d2, q) = min_dist_sq_point_to_tri(p, a, b, c);
        assert_eq!(d2, 1.0, "{a:?} {b:?} {c:?}");
        assert_eq!(q, [0.5, 0.0, 0.0]);
    }
    assert_eq!(min_dist_sq_point_to_tri(p, x, x, x), (1.25, x));
}
