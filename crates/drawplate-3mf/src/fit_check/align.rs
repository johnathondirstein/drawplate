#![forbid(unsafe_code)]

//! Lane B. Do these paths belong to this model?
//!
//! The distance from an outline to the edge of the nearest line is about 0 everywhere when they
//! do. A model that is moved gives a distance that depends on which way the outline faces, and
//! the X-Y compensation settings give one that does not. Fitting both at once tells them apart.

use super::index::LineIndex;
use super::types::{Layer, LineUp, Paths, Slice};
use std::collections::BTreeMap;

/// Samples on thick material that make the thin ones unnecessary, half a millimetre apart.
const ENOUGH: usize = 60;
/// Every third outline sample is used, about 0.5 mm apart.
const EVERY: usize = 3;
/// Small parts have too few of those, so all samples are kept up to here.
const SMALL: usize = EVERY * 600;
/// Fewer distances than this prove nothing.
const FEWEST: usize = 20;

#[derive(Clone, Copy)]
struct Spot {
    n: [f32; 2],
    /// Outline to line edge. Not a number when no line is near.
    gap: f32,
    hole: bool,
    thick: bool,
}

/// What one item has at one height.
struct Height {
    layer: usize,
    printed: bool,
    samples: usize,
    /// Samples on material too thick to be left out for being thin.
    thick: usize,
}

#[derive(Default)]
struct Found {
    spots: Vec<Spot>,
    /// Samples seen above the first layer, and whether every one of them is still in `spots`.
    seen: usize,
    thinned: bool,
    heights: Vec<Height>,
}

/// One entry per item that has samples above the first layer. The limits are in
/// [`LineUp::agrees`]. Also finds items with layers of their own ([`LineUp::skipped`]).
pub(crate) fn line_up(
    slices: &mut dyn Iterator<Item = (usize, Slice)>,
    paths: &Paths,
) -> Vec<LineUp> {
    let lw = paths.lw;
    let mut items: BTreeMap<u16, Found> = BTreeMap::new();
    for (at, slice) in slices {
        let Some(layer) = paths.layers.get(at) else {
            break;
        };
        let lines = LineIndex::new(&paths.lines[layer.lines.clone()]);
        for chain in &slice.chains {
            let found = items.entry(chain.item).or_default();
            if found.heights.last().is_none_or(|h| h.layer != at) {
                found.heights.push(Height {
                    layer: at,
                    printed: false,
                    samples: 0,
                    thick: 0,
                });
            }
            for s in &slice.samples[chain.samples.clone()] {
                // The first layer is squashed on purpose, so it only counts as printed or not.
                if at > 0 {
                    found.seen += 1;
                    if found.thinned && !(found.seen - 1).is_multiple_of(EVERY) {
                        continue;
                    }
                }
                let gap = lines.edge_gap(s.p, lw, |_| true).map(|g| g.0);
                let back = [-s.n[0], -s.n[1]];
                let thick = slice.edges.exit(s.p, back, 2.0 * lw, chain.item).is_none();
                if let Some(height) = found.heights.last_mut() {
                    height.printed |= gap.is_some();
                    height.samples += 1;
                    height.thick += usize::from(thick);
                }
                if at == 0 {
                    continue;
                }
                found.spots.push(Spot {
                    n: s.n.map(|x| x as f32),
                    gap: gap.unwrap_or(f64::NAN) as f32,
                    hole: chain.is_hole(),
                    thick,
                });
                if !found.thinned && found.spots.len() > SMALL {
                    found.thinned = true;
                    let mut i = 0;
                    found.spots.retain(|_| {
                        i += 1;
                        (i - 1) % EVERY == 0
                    });
                }
            }
        }
    }
    items
        .into_iter()
        .filter(|(_, found)| !found.spots.is_empty())
        .map(|(item, found)| LineUp {
            item,
            skipped: skipped(&found.heights, &paths.layers),
            ..found.fit(lw)
        })
        .collect()
}

impl Found {
    fn fit(&self, lw: f64) -> LineUp {
        let thick_samples = self.spots.iter().filter(|s| s.thick).count();
        // Thin walls may be lost or widened. That is a finding and no reason to refuse the part,
        // so they only count where there is little else.
        let enough = if self.thinned { ENOUGH } else { ENOUGH * EVERY };
        let used = |s: &&Spot| thick_samples < enough || s.thick;
        let near: Vec<&Spot> = self
            .spots
            .iter()
            .filter(used)
            .filter(|s| f64::from(s.gap).abs() < lw)
            .collect();
        let share = near.len() as f64 / self.spots.iter().filter(used).count() as f64;
        let mut out = LineUp {
            error: f64::INFINITY,
            share,
            thick_samples,
            ..LineUp::default()
        };
        if near.len() < FEWEST {
            return out;
        }
        let mut weights = vec![1.0; near.len()];
        let mut x = [0.0; 4];
        let mut errors = Vec::new();
        for _ in 0..8 {
            x = least_squares(&near, &weights);
            errors = near
                .iter()
                .map(|s| (value(s) - guess(s, &x)).abs())
                .collect();
            for (w, e) in weights.iter_mut().zip(&errors) {
                *w = 1.0 / e.max(0.005);
            }
        }
        errors.sort_by(f64::total_cmp);
        let half = errors.len() / 2;
        out.error = if errors.len() % 2 == 1 {
            errors[half]
        } else {
            (errors[half - 1] + errors[half]) / 2.0
        };
        out.shift = [x[0], x[1]];
        out.c_outer = near.iter().any(|s| !s.hole).then_some(x[2]);
        out.c_hole = near.iter().any(|s| s.hole).then_some(x[3]);
        out
    }
}

fn value(s: &Spot) -> f64 {
    f64::from(s.gap)
}

fn terms(s: &Spot) -> [f64; 4] {
    let hole = f64::from(u8::from(s.hole));
    [f64::from(s.n[0]), f64::from(s.n[1]), 1.0 - hole, hole]
}

fn guess(s: &Spot, x: &[f64; 4]) -> f64 {
    terms(s).iter().zip(x).map(|(a, b)| a * b).sum()
}

/// Solves for shift and both offsets. `weights` are the squares of what each row is scaled by.
fn least_squares(rows: &[&Spot], weights: &[f64]) -> [f64; 4] {
    let mut m = [[0.0; 5]; 4];
    for (s, w) in rows.iter().zip(weights) {
        let t = terms(s);
        for i in 0..4 {
            for k in 0..4 {
                m[i][k] += w * t[i] * t[k];
            }
            m[i][4] += w * t[i] * value(s);
        }
    }
    // A trace of damping keeps a term at 0 when nothing depends on it, such as the offset of
    // holes on a part without holes.
    let scale = 1e-9 * (0..4).map(|i| m[i][i]).sum::<f64>();
    for (i, row) in m.iter_mut().enumerate() {
        row[i] += scale;
    }
    for i in 0..4 {
        let best = (i..4)
            .max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs()))
            .unwrap_or(i);
        m.swap(i, best);
        let pivot = m[i];
        for (k, row) in m.iter_mut().enumerate() {
            if k != i {
                let f = row[i] / pivot[i];
                for (a, b) in row.iter_mut().zip(&pivot) {
                    *a -= f * b;
                }
            }
        }
    }
    std::array::from_fn(|i| m[i][4] / m[i][i])
}

/// Heights without lines between two printed layers of an item, when that is because its layers
/// have other heights than the rest of the plate. A thin piece without paths is a loss instead.
fn skipped(heights: &[Height], layers: &[Layer]) -> Option<[f64; 2]> {
    let mut out: Option<[f64; 2]> = None;
    let printed: Vec<usize> = (0..heights.len()).filter(|&i| heights[i].printed).collect();
    for pair in printed.windows(2) {
        let empty = &heights[pair[0] + 1..pair[1]];
        let Some(first) = empty.first().map(|h| &layers[h.layer]) else {
            continue;
        };
        // The next line of the item reaches down past the empty layers, so nothing is missing.
        // The ends of a thin rib look thick, so one thick sample proves nothing.
        let above = &layers[heights[pair[1]].layer];
        let filled = above.top - above.h <= first.cut();
        if filled || empty.iter().any(|h| 2 * h.thick > h.samples) {
            let last = &layers[empty[empty.len() - 1].layer];
            let from = out.map_or(first.top - first.h, |o| o[0]);
            out = Some([from, last.top]);
        }
    }
    out
}
