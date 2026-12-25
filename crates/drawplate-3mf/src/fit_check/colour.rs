#![forbid(unsafe_code)]

//! Lane C. DETAIL_LOST: painted details on the wrong head. Only runs when more than one head is in play.

use super::group::{Place, TOL, joined, keep, median, note_full};
use super::index::LineIndex;
use super::types::{
    Found, Job, LayerView, NotChecked, Out, PaintSample, Patch, Rule, Severity, Unit,
};
use super::words::{CRUMBS, SPECKS, Say, colour_name, finding_of};
use std::collections::{BTreeMap, BTreeSet};

/// mm2. About a dot of 0.25 mm.
const SMALLEST: f64 = 0.05;
/// Part of a patch that must be lost before the whole patch is.
const HALF: f64 = 0.5;

/// mm2 of a patch that were looked at, and that its own head does not draw.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Tally {
    pub total: f64,
    pub lost: f64,
}

/// A spot that another head draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Off {
    pub patch: u32,
    pub p: [f32; 3],
    pub layer: u32,
    pub area: f32,
    /// 0 when no line lies there at all.
    pub got: u8,
    /// The right head is over one line width away.
    pub far: bool,
}

#[derive(Default)]
pub(crate) struct Colour {
    pub(super) tallies: BTreeMap<u32, Tally>,
    pub(super) off: Vec<Off>,
    pub(super) full: bool,
}

/// Distance to the nearest line of the wanted head and of any other, and which other. A line
/// whose head the file never named gets the benefit of the doubt.
fn look(lines: &LineIndex<'_>, s: &PaintSample, reach: f64) -> (f64, f64, u8) {
    let p = [f64::from(s.p[0]), f64::from(s.p[1])];
    let own = lines.edge_gap(p, reach, |l| l.head == s.head || l.head == 0);
    let other = lines.edge_gap(p, reach, |l| l.head != s.head && l.head != 0);
    let (other, head) = other.unwrap_or((f64::INFINITY, 0));
    (own.map_or(f64::INFINITY, |(gap, _)| gap), other, head)
}

impl Rule for Colour {
    fn layer(&mut self, at: &LayerView<'_>) {
        let lw = at.job.paths.lw;
        for s in at.paint {
            let patch = at.job.patches.get(s.patch as usize);
            if !patch.is_some_and(|p| at.checks_shape(p.item)) {
                continue;
            }
            let mut seen = look(at.lines, s, 2.0 * lw);
            if seen.0.min(seen.1) > lw / 4.0
                && let Some(below) = at.below
            {
                let lower = look(below, s, 2.0 * lw);
                if lower.0.min(lower.1) < seen.0.min(seen.1) {
                    seen = lower;
                }
            }
            let (own, other, head) = seen;
            let tally = self.tallies.entry(s.patch).or_default();
            tally.total += f64::from(s.area);
            if own > lw / 2.0 && other < own {
                tally.lost += f64::from(s.area);
                let spot = Off {
                    patch: s.patch,
                    p: s.p,
                    layer: s.layer,
                    area: s.area,
                    got: if other <= lw / 2.0 { head } else { 0 },
                    far: own > lw,
                };
                keep(&mut self.off, &mut self.full, spot);
            }
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        let used: BTreeSet<u8> = job.paths.lines.iter().map(|l| l.head).collect();
        let mut by_patch: BTreeMap<u32, Vec<Off>> = BTreeMap::new();
        for spot in self.off {
            by_patch.entry(spot.patch).or_default().push(spot);
        }
        // Count, area of the biggest and where that is.
        let mut small: BTreeMap<&str, (usize, f64, [f64; 3])> = BTreeMap::new();
        for (number, spots) in by_patch {
            let (Some(patch), Some(tally)) = (
                job.patches.get(number as usize),
                self.tallies.get(&number).filter(|t| t.total > 0.0),
            ) else {
                continue;
            };
            let share = tally.lost / tally.total;
            if share >= HALF - TOL {
                let too_small = if patch.area < SMALLEST {
                    Some(SPECKS)
                } else {
                    patch.crumb.then_some(CRUMBS)
                };
                if let Some(what) = too_small {
                    let entry = small.entry(what).or_insert((0, 0.0, patch.at));
                    entry.0 += 1;
                    if patch.area > entry.1 {
                        (entry.1, entry.2) = (patch.area, patch.at);
                    }
                    continue;
                }
                tell(&spots, patch, None, share.min(1.0), &used, job, out);
                continue;
            }
            for (area, arm) in arms(&spots, job) {
                tell(&arm, patch, Some(area), area, &used, job, out);
            }
        }
        for (what, (count, _, at)) in small {
            out.skipped_small
                .push(NotChecked::new(what, "too small to report.").at(count, at));
        }
        note_full(self.full, "Some painted details", out);
    }
}

/// Smallest lost part of a patch that is more than a ragged edge.
fn smallest_part(lw: f64) -> f64 {
    4.0 * lw * lw
}

/// Joined lost areas of a patch that is right for the most part.
fn arms(spots: &[Off], job: &Job<'_>) -> Vec<(f64, Vec<Off>)> {
    let far: Vec<Off> = spots.iter().copied().filter(|s| s.far).collect();
    let tallest = job.paths.layers.iter().map(|l| l.h).fold(0.0, f64::max);
    let cell = job.paths.lw.max(1.01 * tallest);
    joined(far.len(), cell, |i| [(0, far[i].p.map(f64::from))])
        .into_iter()
        .filter_map(|group| {
            let arm: Vec<Off> = group.into_iter().map(|i| far[i]).collect();
            let area: f64 = arm.iter().map(|s| f64::from(s.area)).sum();
            let layers: BTreeSet<u32> = arm.iter().map(|s| s.layer).collect();
            let [low, high] = heights(&arm);
            // A band one layer high on a wall is a rounded border. A flat face is not a band.
            let band = layers.len() < 2 && high - low > 0.02;
            (area >= smallest_part(job.paths.lw) - TOL && !band).then_some((area, arm))
        })
        .collect()
}

fn heights(spots: &[Off]) -> [f64; 2] {
    let z = || spots.iter().map(|s| f64::from(s.p[2]));
    [z().fold(f64::MAX, f64::min), z().fold(f64::MIN, f64::max)]
}

/// `part` is the lost area when the rest of the patch is right.
fn tell(
    spots: &[Off],
    patch: &Patch,
    part: Option<f64>,
    measured: f64,
    used: &BTreeSet<u8>,
    job: &Job<'_>,
    out: &mut Out,
) {
    let mut heads: BTreeMap<u8, f64> = BTreeMap::new();
    for s in spots {
        *heads.entry(s.got).or_default() += f64::from(s.area);
    }
    let got = heads
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(0, |(head, _)| *head);
    let mid: [f64; 3] = std::array::from_fn(|k| median(spots.iter().map(|s| f64::from(s.p[k]))));
    let off = |s: &Off| -> f64 { (0..3).map(|k| (f64::from(s.p[k]) - mid[k]).powi(2)).sum() };
    let Some(spot) = spots.iter().min_by(|a, b| off(a).total_cmp(&off(b))) else {
        return;
    };
    let say = Say::Colour {
        colour: job
            .settings
            .colours
            .get(usize::from(patch.head.max(1)) - 1)
            .and_then(|c| colour_name(c)),
        part,
        size: patch.size,
        z: f64::from(spot.p[2]),
        want: patch.head,
        got: (got > 0).then_some(got),
        used: used.contains(&patch.head),
    };
    let place = Place {
        at: [f64::from(spot.p[0]), f64::from(spot.p[1])],
        z: heights(spots),
        head: patch.head,
        places: 1,
        item: patch.item,
        ..Place::default()
    };
    let (limit, unit) = match part {
        Some(_) => (smallest_part(job.paths.lw), Unit::Mm2),
        None => (HALF, Unit::Share),
    };
    out.findings.push(Found {
        track: None,
        item: patch.item,
        finding: finding_of(&say, Severity::Problem, &place, measured, limit, unit),
    });
}
