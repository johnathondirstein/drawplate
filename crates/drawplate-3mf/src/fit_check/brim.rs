#![forbid(unsafe_code)]

//! Lane C. BRIM_IN_OPENING: brim laid where something has to go in. Reads `Paths::brim` on layer 0.
//!
//! It looks at the brim lines and never at the brim setting, because the two can disagree
//! (Snapmaker/OrcaSlicer#1003). Support inside an opening is noted here too: that also has to
//! come out, but whether it does cannot be told from the paths.

use super::group::{FACING, Place, Ring, TOL, dot, joined, median, pieces, span};
use super::types::{Found, Job, LayerView, Line, NotChecked, Out, Rule, Severity, Unit};
use super::words::{Say, finding_of};
use std::{collections::BTreeMap, f64::consts::PI};

/// Widest gap between two walls that counts as an opening when it is open at the side.
const WIDEST_GAP: f64 = 12.0;

#[derive(Default)]
pub(crate) struct Brim {
    found: Vec<Found>,
    /// By track: mm2 of support inside, on how many layers, and where it starts.
    support: BTreeMap<u32, (f64, usize, [f64; 3])>,
}

/// A bit of brim that has to come out.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bit {
    pub at: [f64; 2],
    pub area: f64,
    pub head: u8,
    /// Bits of different openings never join.
    pub opening: u32,
}

/// The smallest amount worth a word, in mm2 in one joined patch.
pub(crate) fn smallest(lw: f64) -> f64 {
    2.0 * lw * lw
}

/// Joined patches of brim that are big enough, by opening: the area, how many there are, and
/// the bit in the middle of the biggest.
pub(crate) fn patches(bits: &[Bit], lw: f64) -> BTreeMap<u32, (f64, usize, Bit)> {
    let area = |group: &[usize]| group.iter().map(|&i| bits[i].area).sum::<f64>();
    let mut out: BTreeMap<u32, (f64, usize, Bit, f64)> = BTreeMap::new();
    for group in joined(bits.len(), 2.0 * lw, |i| {
        [(bits[i].opening, [bits[i].at[0], bits[i].at[1], 0.0])]
    }) {
        let size = area(&group);
        if size < smallest(lw) - TOL {
            continue;
        }
        let mid: [f64; 2] = std::array::from_fn(|k| median(group.iter().map(|&i| bits[i].at[k])));
        let off = |b: &Bit| (b.at[0] - mid[0]).hypot(b.at[1] - mid[1]);
        let Some(bit) = group
            .iter()
            .map(|&i| bits[i])
            .min_by(|a, b| off(a).total_cmp(&off(b)))
        else {
            continue;
        };
        let entry = out.entry(bit.opening).or_insert((0.0, 0, bit, 0.0));
        entry.0 += size;
        entry.1 += 1;
        if size > entry.3 {
            (entry.2, entry.3) = (bit, size);
        }
    }
    out.into_iter()
        .map(|(k, (area, count, bit, _))| (k, (area, count, bit)))
        .collect()
}

/// Brim lines as bits of at most 0.25 mm. `opening` says where a bit lies, if it counts.
pub(crate) fn bits<'a>(
    brim: &'a [Line],
    opening: impl Fn([f64; 2]) -> Option<u32> + 'a,
) -> impl Iterator<Item = Bit> + 'a {
    brim.iter().flat_map(move |line| {
        let bits: Vec<Bit> = pieces(line.a, line.b, 0.25)
            .filter_map(|(at, len)| {
                Some(Bit {
                    at,
                    area: len * f64::from(line.v),
                    head: line.head,
                    opening: opening(at)?,
                })
            })
            .collect();
        bits
    })
}

/// Stands for "inside, but in no opening that has a name".
const UNNAMED: u32 = u32::MAX;

struct Hole {
    ring: Ring,
    track: Option<u32>,
    item: u16,
}

/// The openings of a layer that are closed all round.
fn holes(at: &LayerView<'_>, checks: impl Fn(u16) -> bool) -> Vec<Hole> {
    rings(at, true, checks)
        .map(|(ring, track, item)| Hole { ring, track, item })
        .collect()
}

fn rings<'a>(
    at: &'a LayerView<'_>,
    hole: bool,
    checks: impl Fn(u16) -> bool + 'a,
) -> impl Iterator<Item = (Ring, Option<u32>, u16)> + 'a {
    at.slice
        .chains
        .iter()
        .filter(move |c| c.closed && c.is_hole() == hole && checks(c.item))
        .map(|c| {
            let points: Vec<[f64; 2]> = at.slice.samples[c.samples.clone()]
                .iter()
                .map(|s| s.p)
                .collect();
            (Ring::new(&points), c.track, c.item)
        })
}

fn innermost(holes: &[Hole], p: [f64; 2]) -> Option<&Hole> {
    holes
        .iter()
        .filter(|h| h.ring.holds(p))
        .min_by(|a, b| a.ring.area().total_cmp(&b.ring.area()))
}

impl Brim {
    fn first_layer(&mut self, at: &LayerView<'_>) {
        let job = at.job;
        let lw = job.paths.lw;
        let outer: Vec<Ring> = rings(at, false, |i| at.checks(i)).map(|r| r.0).collect();
        let holes = holes(at, |i| at.checks(i));
        let edges = &at.slice.edges;
        let closed = |p: [f64; 2]| outer.iter().any(|r| r.holds(p)) && !edges.solid(p);
        let z = span(&job.paths.layers, 0, 0);

        let inside: Vec<Bit> = bits(&job.paths.brim, |p| {
            closed(p).then(|| {
                innermost(&holes, p)
                    .and_then(|h| h.track)
                    .unwrap_or(UNNAMED)
            })
        })
        .collect();
        for (track, (area, places, bit)) in patches(&inside, lw) {
            let track = Some(track).filter(|&t| t != UNNAMED);
            let name = track
                .and_then(|t| job.tracks.get(t as usize))
                .map(|t| t.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "opening".to_owned());
            let place = Place {
                at: bit.at,
                z,
                head: bit.head,
                places,
                item: innermost(&holes, bit.at).map_or(0, |h| h.item),
                track,
                opening: Some(name.clone()),
            };
            let say = Say::Brim { name: &name, area };
            self.found
                .push(found(&say, Severity::Problem, &place, area, lw));
        }

        // Narrowest gap across a point whose two walls face each other, and whose walls they are.
        let gap = |p: [f64; 2]| -> Option<(f64, u16)> {
            (0..8)
                .filter_map(|k| {
                    let (sin, cos) = (PI * f64::from(k) / 8.0).sin_cos();
                    let wall = |u: [f64; 2]| {
                        edges
                            .entry(p, u, WIDEST_GAP)
                            .filter(|h| dot(h.n, u) <= -FACING)
                    };
                    let (a, b) = (wall([cos, sin])?, wall([-cos, -sin])?);
                    let gap = a.dist + b.dist;
                    // Two parts side by side are no opening. Their brims come off anyway.
                    (a.item == b.item && gap <= WIDEST_GAP && at.checks(a.item))
                        .then_some((gap, a.item))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let between: Vec<Bit> = bits(&job.paths.brim, |p| {
            if closed(p) || edges.solid(p) {
                return None;
            }
            gap(p).map(|(_, item)| u32::from(item))
        })
        .collect();
        for group in joined(between.len(), 2.0 * lw, |i| {
            let b = &between[i];
            [(b.opening, [b.at[0], b.at[1], 0.0])]
        }) {
            let slot: Vec<Bit> = group.iter().map(|&i| between[i]).collect();
            for (item, (area, places, bit)) in patches(&slot, lw) {
                let width = median(slot.iter().filter_map(|b| gap(b.at)).map(|g| g.0));
                let place = Place {
                    at: bit.at,
                    z,
                    head: bit.head,
                    places,
                    item: item as u16,
                    track: None,
                    opening: Some(super::group::gap_name(width)),
                };
                let say = Say::BrimInGap { gap: width };
                self.found
                    .push(found(&say, Severity::Caution, &place, area, lw));
            }
        }
    }
}

fn found(say: &Say<'_>, severity: Severity, place: &Place, area: f64, lw: f64) -> Found {
    Found {
        track: place.track,
        item: place.item,
        finding: finding_of(say, severity, place, area, smallest(lw), Unit::Mm2),
    }
}

impl Rule for Brim {
    fn layer(&mut self, at: &LayerView<'_>) {
        if at.index == 0 && !at.job.paths.brim.is_empty() {
            self.first_layer(at);
        }
        if at.support.lines.is_empty() {
            return;
        }
        let mut holes = holes(at, |i| at.checks_shape(i));
        holes.retain(|h| {
            h.track
                .and_then(|t| at.job.tracks.get(t as usize))
                .is_some_and(|t| t.size[0] <= 60.0)
        });
        if holes.is_empty() {
            return;
        }
        let mut here: BTreeMap<u32, (f64, [f64; 2])> = BTreeMap::new();
        for line in at.support.lines {
            for (p, len) in pieces(line.a, line.b, 1.0) {
                if let Some(track) = innermost(&holes, p).and_then(|h| h.track)
                    && !at.slice.edges.solid(p)
                {
                    here.entry(track).or_insert((0.0, p)).0 += len * f64::from(line.v);
                }
            }
        }
        for (track, (area, [x, y])) in here {
            let entry = self
                .support
                .entry(track)
                .or_insert((0.0, 0, [x, y, at.layer.top]));
            entry.0 += area;
            entry.1 += 1;
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        out.findings.extend(self.found);
        for (track, (area, _, at)) in self.support {
            if area >= smallest(job.paths.lw) - TOL {
                let what = format!("Support inside the {}", job.tracks[track as usize].name);
                out.not_checked
                    .push(NotChecked::new(what, "check that you can reach it.").at(1, at));
            }
        }
    }
}
