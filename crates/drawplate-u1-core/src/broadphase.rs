#![forbid(unsafe_code)]
use crate::mesh3mf::MeshPart3mf;

/// Sweep on X and prune on Y/Z. Inflate by the full relative travel, even
/// when motion is negative or oblique. Return original index order.
pub(crate) fn pairs(parts: &[MeshPart3mf], clearance: f64, travel: &[f64]) -> Vec<(usize, usize)> {
    let mut order: Vec<_> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let pad = clearance + travel.get(i).copied().unwrap_or(0.).abs();
            (i, p.aabb_min.map(|x| x - pad), p.aabb_max.map(|x| x + pad))
        })
        .collect();
    order.sort_unstable_by(|a, b| a.1[0].total_cmp(&b.1[0]).then(a.0.cmp(&b.0)));
    let mut out = vec![];
    for (k, &(i, lo, hi)) in order.iter().enumerate() {
        for &(j, blo, bhi) in &order[k + 1..] {
            if blo[0] > hi[0] {
                break;
            }
            if lo[1] <= bhi[1] && hi[1] >= blo[1] && lo[2] <= bhi[2] && hi[2] >= blo[2] {
                out.push((i.min(j), i.max(j)));
            }
        }
    }
    out.sort_unstable();
    out
}
