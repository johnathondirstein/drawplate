#![forbid(unsafe_code)]

use crate::bvh::{MeshBvh, aabb_overlap_3d};
use crate::mesh3mf::MeshPart3mf;
use crate::tri_dist::{dist_sq_aabb_aabb, tri_tri_dist_sq};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadPairMeasuredGap {
    pub head_a: u8,
    pub head_b: u8,
    pub part_a: String,
    pub part_b: String,
    pub is_flush_seat: bool,
    pub min_gap_mm: f64,
    pub contact_span_mm: f64,
    #[serde(skip)]
    pub exact_gap_mm: Option<f64>,
    #[serde(skip)]
    pub exact_span_mm: Option<f64>,
}

#[inline]
fn point_in_padded_aabb(p: [f64; 3], mn: [f64; 3], mx: [f64; 3], pad: f64) -> bool {
    p[0] >= mn[0] - pad
        && p[0] <= mx[0] + pad
        && p[1] >= mn[1] - pad
        && p[1] <= mx[1] + pad
        && p[2] >= mn[2] - pad
        && p[2] <= mx[2] + pad
}

fn matches_flush_pair(name_a: &str, name_b: &str, flush_pairs: &[[String; 2]]) -> bool {
    let la = name_a.to_ascii_lowercase();
    let lb = name_b.to_ascii_lowercase();
    flush_pairs.iter().any(|[p0, p1]| {
        let q0 = p0.to_ascii_lowercase();
        let q1 = p1.to_ascii_lowercase();
        (la.contains(&q0) && lb.contains(&q1)) || (la.contains(&q1) && lb.contains(&q0))
    })
}

/// Measure real minimum surface clearance across EVERY adjacent distinct-head part pair.
/// All pairs are returned so span-dependent shrinkage is evaluated per joint before reduction.
pub fn measure_adjacent_head_pair_gaps(
    assembled: &[MeshPart3mf],
    bvhs: &[MeshBvh],
    proximity_cutoff_mm: f64,
    flush_pairs: &[[String; 2]],
) -> Vec<HeadPairMeasuredGap> {
    let pairs = crate::broadphase::pairs(assembled, proximity_cutoff_mm, &[]);
    adjacent(
        assembled,
        bvhs,
        proximity_cutoff_mm,
        flush_pairs,
        &pairs,
        |_, _| {},
    )
}

pub(crate) fn adjacent(
    assembled: &[MeshPart3mf],
    bvhs: &[MeshBvh],
    pad: f64,
    flush_pairs: &[[String; 2]],
    pairs: &[(usize, usize)],
    mut liaison: impl FnMut(usize, usize),
) -> Vec<HeadPairMeasuredGap> {
    let mut out = Vec::new();
    for &(i, j) in pairs {
        let (a, b) = (&assembled[i], &assembled[j]);
        let amn = a.aabb_min.map(|x| x - pad);
        let amx = a.aabb_max.map(|x| x + pad);
        if !aabb_overlap_3d(amn, amx, b.aabb_min, b.aabb_max) {
            continue;
        }
        let d_ab = symmetric_bvh_min_gap(a, &bvhs[j], b, &bvhs[i], pad);
        if !d_ab.is_finite() || d_ab > pad {
            continue;
        }
        liaison(i, j);
        if a.extruder == b.extruder {
            continue;
        }
        let ix_dx = (a.aabb_max[0].min(b.aabb_max[0]) - a.aabb_min[0].max(b.aabb_min[0])).max(0.0);
        let ix_dy = (a.aabb_max[1].min(b.aabb_max[1]) - a.aabb_min[1].max(b.aabb_min[1])).max(0.0);
        let ix_dz = (a.aabb_max[2].min(b.aabb_max[2]) - a.aabb_min[2].max(b.aabb_min[2])).max(0.0);
        let contact_span = (ix_dx * ix_dx + ix_dy * ix_dy + ix_dz * ix_dz)
            .sqrt()
            .clamp(12.0, 120.0);
        let is_flush = matches_flush_pair(&a.name, &b.name, flush_pairs);
        let (ha, hb, pa, pb) = if a.extruder <= b.extruder {
            (a.extruder, b.extruder, &a.name, &b.name)
        } else {
            (b.extruder, a.extruder, &b.name, &a.name)
        };
        out.push(HeadPairMeasuredGap {
            head_a: ha,
            head_b: hb,
            part_a: pa.clone(),
            part_b: pb.clone(),
            is_flush_seat: is_flush,
            min_gap_mm: (d_ab * 100_000.0).round() / 100_000.0,
            contact_span_mm: (contact_span * 100.0).round() / 100.0,
            exact_gap_mm: Some(d_ab),
            exact_span_mm: Some(contact_span),
        });
    }

    out.sort_by(|a, b| {
        (a.head_a, a.head_b, a.is_flush_seat, &a.part_a, &a.part_b).cmp(&(
            b.head_a,
            b.head_b,
            b.is_flush_seat,
            &b.part_a,
            &b.part_b,
        ))
    });
    out
}

pub(crate) fn symmetric_bvh_min_gap(
    a: &MeshPart3mf,
    bvh_b: &MeshBvh,
    b: &MeshPart3mf,
    bvh_a: &MeshBvh,
    cutoff: f64,
) -> f64 {
    let mut best = cutoff + 0.5;
    for &v in &a.verts {
        if point_in_padded_aabb(v, b.aabb_min, b.aabb_max, cutoff) {
            let d = bvh_b.min_distance_to_point(v, best);
            if d < best {
                best = d;
            }
        }
    }
    for &v in &b.verts {
        if point_in_padded_aabb(v, a.aabb_min, a.aabb_max, cutoff) {
            let d = bvh_a.min_distance_to_point(v, best);
            if d < best {
                best = d;
            }
        }
    }
    // Preserve the old finite cutoff sentinel even when both roots prune.
    let mut best_sq = best.min(cutoff + 0.25).powi(2);
    bvh_a.visit_pairs(
        bvh_b,
        &mut best_sq,
        |&limit, (lo, hi), (blo, bhi)| dist_sq_aabb_aabb(lo, hi, blo, bhi) < limit,
        |limit, i, j| {
            *limit = limit.min(tri_tri_dist_sq(bvh_a.triangle(i), bvh_b.triangle(j)));
            *limit == 0.0
        },
    );
    best.min(best_sq.sqrt())
}
