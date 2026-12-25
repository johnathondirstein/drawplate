#![forbid(unsafe_code)]

//! Lane C. THIN_WALL_OVERFILLED: walls with more plastic than room.

use super::group::{
    Extent, FACING, Outlook, STRAIGHT, Spot, TOL, along, dot, extent, groups, keep, mean_along,
    median, narrow, note_between, note_full, note_groups, outlook, place, straight,
    worst_by_opening,
};
use super::tight::BLIND;
use super::types::{Found, Job, LayerView, LineKind, NotChecked, Out, Row, Rule, Severity, Unit};
use super::words::{Say, finding_of};

/// Plastic over room. A rounded line explains about the first tenth.
pub(crate) const CAUTION: f64 = 1.10;
pub(crate) const PROBLEM: f64 = 1.25;
/// mm of plastic without room, over the full width.
const CAUTION_MM: f64 = 0.08;
pub(crate) const PROBLEM_MM: f64 = 0.10;

#[derive(Default)]
pub(crate) struct Walls {
    pub(super) spots: Vec<Spot>,
    pub(super) full: bool,
}

fn ratio(row: &Row) -> f64 {
    f64::from(row.amount) / f64::from(row.size)
}

fn surplus(row: &Row) -> f64 {
    f64::from(row.amount) - f64::from(row.size)
}

fn heavy(row: &Row) -> bool {
    ratio(row) >= PROBLEM - TOL && surplus(row) >= PROBLEM_MM - TOL
}

/// Enough to be collected at all.
fn full(row: &Row) -> bool {
    ratio(row) >= CAUTION - TOL && surplus(row) >= CAUTION_MM - TOL
}

impl Rule for Walls {
    fn layer(&mut self, at: &LayerView<'_>) {
        if at.index == 0 {
            return;
        }
        let lw = at.job.paths.lw;
        for chain in &at.slice.chains {
            if !at.checks_shape(chain.item) {
                continue;
            }
            let samples = &at.slice.samples[chain.samples.clone()];
            // Plastic and room across the wall, wherever it is thin.
            let across: Vec<Option<[f64; 2]>> = samples
                .iter()
                .map(|s| {
                    let back = s.n.map(|x| -x);
                    let hit = at.slice.edges.exit(s.p, back, 2.0 * lw, s.item)?;
                    let thick = hit.dist;
                    (dot(hit.n, back) >= FACING && thick > 0.10).then(|| {
                        let middle = along(s.p, back, thick / 2.0);
                        let laid = at
                            .lines
                            .box_fill(middle, s.n, thick / 2.0 + 0.002, lw / 2.0);
                        [laid, thick]
                    })
                })
                .collect();
            let hole = chain.is_hole();
            for (i, mean) in mean_along(&across, chain.closed, lw)
                .into_iter()
                .enumerate()
            {
                let (Some([laid, room]), Some([_, thick])) = (mean, across[i]) else {
                    continue;
                };
                if laid < (CAUTION - TOL) * room || laid - room < CAUTION_MM - TOL {
                    continue;
                }
                let s = &samples[i];
                let (gap, depth, other) = match outlook(at, s.p, s.n, s.item, hole) {
                    Outlook::Open => continue,
                    Outlook::Opening { gap, depth } => (gap, depth, None),
                    Outlook::Unsure { gap } => (gap, f64::NAN, None),
                    Outlook::Other { gap, item } => (gap, 0.0, Some(item)),
                };
                let far = along(s.p, s.n, -thick);
                let middle = along(s.p, s.n, -thick / 2.0);
                let near = at.lines.edge_gap(middle, lw, |_| true);
                keep(
                    &mut self.spots,
                    &mut self.full,
                    Spot {
                        row: Row {
                            p: narrow(s.p),
                            far: narrow(far),
                            layer: at.index as u32,
                            size: room as f32,
                            amount: laid as f32,
                            gap: near.map_or(0.0, |(gap, _)| gap as f32),
                            near_mm: straight(at, s.p, s.item) as f32,
                            far_mm: straight(at, far, s.item) as f32,
                            track: chain.track,
                            item: s.item,
                            hole,
                        },
                        beside: [gap as f32, depth as f32],
                        head: near.map_or(0, |(_, head)| head),
                        unknown: at
                            .lines
                            .edge_gap(middle, thick / 2.0, |l| l.kind == LineKind::Unknown)
                            .is_some(),
                        other,
                    },
                );
            }
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        let (layers, lw) = (&job.paths.layers, job.paths.lw);
        let (between, own): (Vec<Spot>, Vec<Spot>) =
            self.spots.into_iter().partition(|s| s.other.is_some());
        let mut told = groups(&between, layers, lw);
        told.retain(|g| {
            matches!(
                grade(&between, g, job),
                Grade::Problem | Grade::Band | Grade::Little
            )
        });
        note_between(&between, &told, job, out);

        let mut told = Vec::new();
        let [mut leaning, mut blind, mut unsure]: [Vec<Vec<usize>>; 3] = Default::default();
        for group in groups(&own, layers, lw) {
            let sure = |i: &usize| !own[*i].unknown && !own[*i].beside[1].is_nan();
            let clear: Vec<usize> = group.iter().copied().filter(sure).collect();
            let (all, seen) = (grade(&own, &group, job), grade(&own, &clear, job));
            if all != seen {
                if group.iter().any(|&i| own[i].unknown) {
                    blind.push(group);
                } else {
                    unsure.push(group);
                }
            }
            match seen {
                Grade::Problem | Grade::Band | Grade::Little => told.push((seen, clear)),
                Grade::Leaning => leaning.push(clear),
                Grade::Nothing => {}
            }
        }
        // One finding per opening, told by the worst of its walls.
        for (grade, track, groups) in worst_by_opening(&own, told, job, Spot::across) {
            tell(&own, &groups, track, grade, job, out);
        }
        let mut note = |groups: &[Vec<usize>], what: &str, why: &str| {
            let note = NotChecked::new(what, why);
            note_groups(&own, groups, layers, note, &mut out.not_checked);
        };
        note(
            &leaning,
            "Spots with extra plastic beside a leaning or uneven wall",
            "only a straight wall shows how much room another part has.",
        );
        note(&blind, "Walls with extra plastic", BLIND);
        note(
            &unsure,
            "Walls with extra plastic beside a gap that is open at the side",
            "the depth of the gap could not be followed far enough.",
        );
        note_full(self.full, "Some overfilled walls", out);
    }
}

/// Worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Grade {
    Problem,
    /// Clearly too much, but only for a short height or length.
    Band,
    Little,
    Leaning,
    Nothing,
}

/// The rows of a group that `pick` accepts.
fn pick(spots: &[Spot], group: &[usize], pick: impl Fn(&Row) -> bool) -> Vec<usize> {
    let keep = |i: &usize| pick(&spots[*i].row);
    group.iter().copied().filter(keep).collect()
}

fn near_straight(row: &Row) -> bool {
    f64::from(row.near_mm) >= STRAIGHT - TOL
}

fn grade(spots: &[Spot], group: &[usize], job: &Job<'_>) -> Grade {
    let (layers, lw) = (&job.paths.layers, job.paths.lw);
    let measure =
        |f: &dyn Fn(&Row) -> bool| -> Extent { extent(spots, &pick(spots, group, f), layers, lw) };
    let hard = measure(&|r| near_straight(r) && heavy(r));
    let smooth =
        measure(&|r| near_straight(r) && heavy(r) && f64::from(r.far_mm) >= STRAIGHT - TOL);
    let any = measure(&|r| near_straight(r) && full(r));
    let lean = measure(&|r| !near_straight(r) && heavy(r));
    let long = 1.5 * lw - TOL;
    if smooth.high >= 1.0 - TOL && smooth.long >= long
        || hard.high >= (depth(spots, group, job) / 2.0).max(1.0) - TOL && hard.long >= long
    {
        Grade::Problem
    } else if hard.high >= 0.5 - TOL && hard.layers >= 3 && hard.long >= 0.5 * lw - TOL {
        Grade::Band
    } else if any.high >= 1.0 - TOL && any.long >= lw - TOL {
        Grade::Little
    } else if lean.high >= 0.5 - TOL && lean.long >= 0.5 * lw - TOL {
        Grade::Leaning
    } else {
        Grade::Nothing
    }
}

/// Depth of the opening the group lies beside. Never the height of the wall itself: a short bump
/// is all of its own height.
fn depth(spots: &[Spot], group: &[usize], job: &Job<'_>) -> f64 {
    match super::group::smallest_track(spots, group, job) {
        Some(track) => job.tracks[track as usize].depth(),
        None => group
            .iter()
            .map(|&i| f64::from(spots[i].beside[1]))
            .fold(0.0, f64::max),
    }
}

/// One finding for all the walls around one opening that got the same grade.
fn tell(
    spots: &[Spot],
    groups: &[Vec<usize>],
    track: Option<u32>,
    grade: Grade,
    job: &Job<'_>,
    out: &mut Out,
) {
    // Only the rows that made it a finding give its numbers.
    let counts = |r: &Row| near_straight(r) && (heavy(r) || grade == Grade::Little && full(r));
    let groups: Vec<Vec<usize>> = groups.iter().map(|g| pick(spots, g, counts)).collect();
    let all = groups.concat();
    let of = |value: &dyn Fn(&Row) -> f64| median(all.iter().map(|&i| value(&spots[i].row)));
    let (room, laid) = (of(&|r| f64::from(r.size)), of(&|r| f64::from(r.amount)));
    let measured = of(&ratio);
    let place = place(spots, &groups, track, job);
    let name = place.opening.clone().unwrap_or_default();
    let (say, severity, limit) = match grade {
        Grade::Problem => (
            Say::Wall {
                name: &name,
                room,
                laid,
                places: place.places,
                z: place.z,
                arachne: job.settings.arachne,
            },
            Severity::Problem,
            PROBLEM,
        ),
        Grade::Band => {
            let high = groups
                .iter()
                .map(|g| extent(spots, g, &job.paths.layers, job.paths.lw).high)
                .fold(0.0, f64::max);
            (
                Say::ShortBand {
                    name: &name,
                    high,
                    ratio: measured,
                },
                Severity::Caution,
                PROBLEM,
            )
        }
        _ => (
            Say::WallLittle {
                name: &name,
                room,
                laid,
            },
            Severity::Caution,
            CAUTION,
        ),
    };
    out.findings.push(Found {
        track: place.track,
        item: place.item,
        finding: finding_of(&say, severity, &place, measured, limit, Unit::Ratio),
    });
}
