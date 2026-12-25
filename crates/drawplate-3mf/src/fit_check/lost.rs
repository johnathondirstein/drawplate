#![forbid(unsafe_code)]

//! Lane C. DETAIL_LOST: shapes in the model that have no paths.

use super::group::{
    Extent, Place, Spot, TOL, along, extent, groups, keep, median, narrow, note_full, percentile,
    place, smallest_track,
};
use super::types::{Found, Job, LayerView, NotChecked, Out, Row, Rule, Severity, Unit};
use super::words::{LAST_STEPS, SHORT_GAPS, Say, TIPS, finding_of};
use std::collections::BTreeMap;

/// Thinner than this is a crack in the mesh and not a wall.
const SLIVER: f64 = 0.10;
/// Thickest over thinnest, from the 10th to the 90th percentile. More is a tip or a knife edge.
const EVEN: f64 = 1.5;

/// A spot on an outline with no line near it. `row.size` is infinite where the piece is thicker
/// than two lines.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LostSpot {
    pub spot: Spot,
    /// Its whole outline has no lines.
    pub whole: bool,
    /// The item is solid right below and right above this spot.
    pub below: bool,
    pub above: bool,
    /// The layer below holds the same thin shape, at most 0.15 mm thicker.
    pub goes_on: bool,
}

#[derive(Default)]
pub(crate) struct Lost {
    pub(super) spots: Vec<LostSpot>,
    pub(super) full: bool,
}

impl Rule for Lost {
    fn layer(&mut self, at: &LayerView<'_>) {
        let set = at.job.settings;
        let squashed = set.elephant_foot > 0.0 && at.index < set.elephant_foot_layers;
        if at.index == 0 || squashed {
            return;
        }
        let lw = at.job.paths.lw;
        for chain in &at.slice.chains {
            if !at.checks_shape(chain.item) {
                continue;
            }
            let samples = &at.slice.samples[chain.samples.clone()];
            // No line within reach counts as lost: a layer may have no lines at all.
            let edges: Vec<f64> = samples
                .iter()
                .map(|s| {
                    at.lines
                        .edge_gap(s.p, lw / 2.0, |_| true)
                        .map_or(f64::INFINITY, |(edge, _)| edge)
                })
                .collect();
            if !edges.iter().any(|&e| e > lw / 2.0) {
                continue;
            }
            let whole = edges.iter().all(|&e| e > lw / 4.0);
            let hole = chain.is_hole();
            for (s, &edge) in samples.iter().zip(&edges) {
                if edge <= lw / 2.0 {
                    continue;
                }
                let chord = chord(at, s.p, s.n.map(|x| -x), s.item, 2.0 * lw);
                if chord.is_none() && (!whole || hole) {
                    continue;
                }
                let middle = along(s.p, s.n, -chord.unwrap_or(lw).min(lw) / 2.0);
                let near = |k: Option<usize>| k.and_then(|k| at.window.get(k));
                let solid = |k| near(k).is_some_and(|l| l.edges.solid_in(middle, s.item));
                let under = at.index.checked_sub(1);
                let below = solid(under);
                let goes_on = below
                    && chord.is_some_and(|here| {
                        let there = near(under).and_then(|l| {
                            let ahead = l.edges.exit(middle, s.n, 4.0 * lw, s.item)?;
                            let back = s.n.map(|x| -x);
                            let behind = l.edges.exit(middle, back, 4.0 * lw, s.item)?;
                            Some(ahead.dist + behind.dist)
                        });
                        there.is_some_and(|there| there <= here + 0.15 + TOL)
                    });
                let thick = chord.map(|c| c.min(crosswise(at, middle, s.n, s.item, c)));
                let row = Row {
                    p: narrow(s.p),
                    far: narrow(along(s.p, s.n, -chord.unwrap_or(0.0))),
                    layer: at.index as u32,
                    size: thick.unwrap_or(f64::INFINITY) as f32,
                    amount: 0.0,
                    gap: edge as f32,
                    near_mm: 0.0,
                    far_mm: 0.0,
                    track: chain.track,
                    item: s.item,
                    hole,
                };
                keep(
                    &mut self.spots,
                    &mut self.full,
                    LostSpot {
                        spot: Spot {
                            row,
                            beside: [0.0; 2],
                            head: 0,
                            unknown: false,
                            other: None,
                        },
                        whole,
                        below,
                        above: solid(Some(at.index + 1)),
                        goes_on,
                    },
                );
            }
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        let lw = job.paths.lw;
        let spots: Vec<Spot> = self.spots.iter().map(|s| s.spot.clone()).collect();
        let mut pieces: Vec<Piece> = Vec::new();
        let mut gaps: BTreeMap<u32, Vec<Vec<usize>>> = BTreeMap::new();
        let mut small: BTreeMap<&str, Vec<(f64, Vec<usize>)>> = BTreeMap::new();
        for group in groups(&spots, &job.paths.layers, lw) {
            let piece = Piece::new(&self.spots, &spots, group, job);
            match piece.grade(&self.spots, &spots, job) {
                Grade::Shape | Grade::Skin => pieces.push(piece),
                Grade::Gap(track) => gaps.entry(track).or_default().push(piece.group),
                Grade::Small(what) => small
                    .entry(what)
                    .or_default()
                    .push((piece.size[0], piece.group)),
                Grade::Nothing => {}
            }
        }

        for (track, groups) in gaps {
            let place = place(&spots, &groups, Some(track), job);
            let thick = thickness(&spots, &groups.concat());
            let say = Say::OpeningWall {
                name: place.opening.as_deref().unwrap_or_default(),
                places: place.places,
                thick,
                lw,
            };
            push(&say, &place, thick, lw, out);
        }
        // Equal pieces of one item are told once.
        while !pieces.is_empty() {
            let first = pieces.remove(0);
            let (same, rest): (Vec<_>, Vec<_>) = pieces.into_iter().partition(|p| first.like(p));
            pieces = rest;
            let count = 1 + same.len();
            let groups: Vec<Vec<usize>> = [&first]
                .into_iter()
                .chain(&same)
                .map(|p| p.group.clone())
                .collect();
            let mut place = place(&spots, &groups, first.track, job);
            if first.track.is_none() {
                place.opening = None;
            }
            let (thick, high) = (first.thick, first.high);
            let say = if !first.whole {
                let long = first.size[0];
                Say::Skin { thick, long, lw }
            } else if thick > lw {
                Say::BigShape {
                    count,
                    size: first.size,
                    high,
                }
            } else {
                Say::Shape {
                    count,
                    thick,
                    high,
                    lw,
                }
            };
            push(&say, &place, thick, lw, out);
        }
        for (what, groups) in small {
            let count = groups.len();
            let Some((_, biggest)) = groups.into_iter().rev().max_by(|a, b| a.0.total_cmp(&b.0))
            else {
                continue;
            };
            let place = place(&spots, &[biggest], None, job);
            let note = NotChecked::new(what, "too small to report.");
            out.skipped_small
                .push(note.at(count, [place.at[0], place.at[1], place.z[0]]));
        }
        note_full(self.full, "Some missing details", out);
    }
}

fn push(say: &Say<'_>, place: &Place, thick: f64, lw: f64, out: &mut Out) {
    out.findings.push(Found {
        track: place.track,
        item: place.item,
        finding: finding_of(say, Severity::Problem, place, thick, lw, Unit::Mm),
    });
}

/// How far the item goes on from `p` along `u`, if it ends within `reach`.
fn chord(at: &LayerView<'_>, p: [f64; 2], u: [f64; 2], item: u16, reach: f64) -> Option<f64> {
    at.slice.edges.exit(p, u, reach, item).map(|hit| hit.dist)
}

/// Width of the item at `middle` at a right angle to `n`, or `most` when it is more. Seen from
/// the short end of a bar, the bar looks as thick as it is long. This finds the real thickness.
fn crosswise(at: &LayerView<'_>, middle: [f64; 2], n: [f64; 2], item: u16, most: f64) -> f64 {
    let side = [-n[1], n[0]];
    let one = |u| at.slice.edges.exit(middle, u, most, item).map(|h| h.dist);
    match (one(side), one(side.map(|x| -x))) {
        (Some(a), Some(b)) => (a + b).min(most),
        _ => most,
    }
}

fn thicknesses<'a>(spots: &'a [Spot], group: &'a [usize]) -> impl Iterator<Item = f64> + 'a {
    group
        .iter()
        .map(|&i| f64::from(spots[i].row.size))
        .filter(|t| t.is_finite())
}

fn thickness(spots: &[Spot], group: &[usize]) -> f64 {
    median(thicknesses(spots, group))
}

/// Spots that hang together and have no lines.
struct Piece {
    group: Vec<usize>,
    whole: bool,
    thick: f64,
    high: f64,
    layers: usize,
    /// Longer and shorter side of the box around it.
    size: [f64; 2],
    track: Option<u32>,
    item: u16,
}

enum Grade {
    Shape,
    Skin,
    /// A gap in the wall of an opening.
    Gap(u32),
    Small(&'static str),
    Nothing,
}

impl Piece {
    fn new(all: &[LostSpot], spots: &[Spot], group: Vec<usize>, job: &Job<'_>) -> Self {
        let row = |i: usize| &spots[i].row;
        let mut layers: Vec<u32> = group.iter().map(|&i| row(i).layer).collect();
        layers.sort_unstable();
        layers.dedup();
        let side = |k: usize| {
            let of = || group.iter().map(|&i| f64::from(row(i).p[k]));
            of().fold(f64::MIN, f64::max) - of().fold(f64::MAX, f64::min)
        };
        let whole = 2 * group.iter().filter(|&&i| all[i].whole).count() >= group.len();
        let size = if whole {
            let (a, b) = (side(0), side(1));
            [a.max(b), a.min(b)]
        } else {
            // Every sample stands for one step of outline.
            [side(0).hypot(side(1)) + super::types::STEP, 0.0]
        };
        let thick = match thickness(spots, &group) {
            t if t > 0.0 => t,
            _ => size[1],
        };
        Self {
            whole,
            thick,
            high: layers.iter().map(|&k| job.paths.layers[k as usize].h).sum(),
            layers: layers.len(),
            size,
            track: smallest_track(spots, &group, job),
            item: group.first().map_or(0, |&i| row(i).item),
            group,
        }
    }

    /// The first test that matches decides.
    fn grade(&self, all: &[LostSpot], spots: &[Spot], job: &Job<'_>) -> Grade {
        let lw = job.paths.lw;
        if self.layers < 2 || self.high < 0.3 - TOL {
            return Grade::Nothing;
        }
        let known = thicknesses(spots, &self.group).count();
        if known > 0 && self.thick < SLIVER {
            return Grade::Nothing;
        }
        let thin = percentile(thicknesses(spots, &self.group), 0.1);
        let thick = percentile(thicknesses(spots, &self.group), 0.9);
        if thick > EVEN * thin + TOL {
            return Grade::Small(TIPS);
        }
        if self.whole {
            let layer = |i: &usize| spots[*i].row.layer;
            let low = self.group.iter().map(layer).min();
            let top = self.group.iter().map(layer).max();
            let share = |of: Option<u32>, says: fn(&LostSpot) -> bool| {
                let on: Vec<&usize> = self.group.iter().filter(|i| Some(layer(i)) == of).collect();
                on.iter().filter(|i| says(&all[***i])).count() as f64 / on.len().max(1) as f64
            };
            return if share(low, |s| s.goes_on) >= 0.25 {
                Grade::Small(LAST_STEPS)
            } else if share(low, |s| s.below) < 0.5 && share(top, |s| s.above) >= 0.5 {
                // The start of an overhang: the next layers do print.
                Grade::Nothing
            } else {
                Grade::Shape
            };
        }
        if self.size[0] >= 3.0 * lw - TOL {
            return Grade::Skin;
        }
        if let Some(track) = self.track {
            let beside: Vec<usize> = self
                .group
                .iter()
                .copied()
                .filter(|&i| spots[i].row.hole)
                .collect();
            let Extent { high, long, .. } = extent(spots, &beside, &job.paths.layers, lw);
            if high >= 1.0 - TOL && long >= lw - TOL {
                return Grade::Gap(track);
            }
        }
        Grade::Small(SHORT_GAPS)
    }

    /// The same shape on the same item, within a tenth.
    fn like(&self, other: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() <= 0.1 * a.max(b) + 0.02;
        self.whole
            && other.whole
            && self.item == other.item
            && near(self.thick, other.thick)
            && near(self.high, other.high)
            && near(self.size[0], other.size[0])
            && near(self.size[1], other.size[1])
    }
}
