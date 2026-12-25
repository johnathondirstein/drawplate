#![forbid(unsafe_code)]

//! Lane C. OPENING_TIGHT: openings that the paths narrow or close.

use super::group::{
    FACING, Outlook, STRAIGHT, Spot, TOL, along, dot, extent, groups, keep, median, narrow,
    note_between, note_full, note_groups, outlook, place, straight, worst_by_opening,
};
use super::types::{
    FitKind, Found, Job, LayerView, LineKind, NotChecked, Out, Row, Rule, Sample, Severity, Unit,
};
use super::words::{Say, finding_of};

/// mm over the full width. Less is slicer rounding.
const CAUTION: f64 = 0.10;
const PROBLEM: f64 = 0.15;
/// Smaller gaps are not openings.
const SMALLEST: f64 = 0.05;
/// Nothing is pushed into a gap below this, but its two sides do join up.
const HAIRLINE: f64 = 0.20;
/// Two parts this close touch.
const TOUCH: f64 = 0.005;

#[derive(Default)]
pub(crate) struct Tight {
    pub(super) spots: Vec<Spot>,
    pub(super) full: bool,
}

/// What must be lost before a gap of this width counts as a problem.
fn limit(gap: f64) -> f64 {
    PROBLEM.min(f64::max(0.08, 0.40 * gap))
}

fn shut(row: &Row) -> bool {
    f64::from(row.amount) >= 0.9 * f64::from(row.size) - TOL
}

fn bad(row: &Row) -> bool {
    shut(row) || f64::from(row.amount) >= limit(f64::from(row.size)) - TOL
}

/// Enough to be collected at all.
fn some(row: &Row) -> bool {
    bad(row) || f64::from(row.amount) >= CAUTION - TOL
}

/// A wall that another part stands right against. There is no gap to measure, and the two parts
/// are never treated as one.
fn touching(at: &LayerView<'_>, s: &Sample) -> Option<Spot> {
    let hit = at.slice.edges.entry(s.p, s.n, TOUCH)?;
    if hit.item == s.item || dot(hit.n, s.n) > -FACING {
        return None;
    }
    Some(Spot {
        row: Row {
            p: narrow(s.p),
            far: narrow(s.p),
            layer: at.index as u32,
            size: TOUCH as f32,
            amount: TOUCH as f32,
            gap: 0.0,
            near_mm: straight(at, s.p, s.item) as f32,
            far_mm: 0.0,
            track: None,
            item: s.item,
            hole: false,
        },
        beside: [0.0; 2],
        head: 0,
        unknown: false,
        other: Some(hit.item),
    })
}

impl Rule for Tight {
    fn layer(&mut self, at: &LayerView<'_>) {
        if at.index == 0 {
            return;
        }
        for (_, s) in at.samples() {
            if let Some(spot) = touching(at, s) {
                keep(&mut self.spots, &mut self.full, spot);
                continue;
            }
            let Some((edge, head)) = at.lines.edge_gap(s.p, 0.0, |_| true) else {
                continue;
            };
            if edge >= -0.02 {
                continue;
            }
            let hole = at.slice.chains[s.chain as usize].is_hole();
            let (gap, depth, other) = match outlook(at, s.p, s.n, s.item, hole) {
                Outlook::Open => continue,
                Outlook::Opening { gap, depth } => (gap, depth, None),
                // Which side of the limit the depth is on is not known, so neither is the answer.
                Outlook::Unsure { gap } => (gap, f64::NAN, None),
                Outlook::Other { gap, item } => (gap, 0.0, Some(item)),
            };
            if gap < SMALLEST {
                continue;
            }
            let (all, first) = at.lines.covered(s.p, s.n, gap);
            let lost = all.min(gap);
            // A ray that slides along a side wall lies under that wall's line for a while.
            let end = along(s.p, s.n, first.min(gap / 2.0));
            if lost < 0.9 * gap && at.slice.edges.distance(end, None, 0.03).is_some() {
                continue;
            }
            let row = Row {
                p: narrow(s.p),
                far: narrow(along(s.p, s.n, gap)),
                layer: at.index as u32,
                size: gap as f32,
                amount: lost as f32,
                gap: edge as f32,
                near_mm: 0.0,
                far_mm: 0.0,
                track: at.slice.chains[s.chain as usize].track,
                item: s.item,
                hole,
            };
            if !some(&row) {
                continue;
            }
            let unlabelled = at
                .lines
                .edge_gap(s.p, 0.0, |l| l.kind == LineKind::Unknown)
                .is_some();
            keep(
                &mut self.spots,
                &mut self.full,
                Spot {
                    row: Row {
                        near_mm: straight(at, s.p, s.item) as f32,
                        ..row
                    },
                    beside: [gap as f32, depth as f32],
                    head,
                    unknown: unlabelled,
                    other,
                },
            );
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        let (layers, lw) = (&job.paths.layers, job.paths.lw);
        let (between, own): (Vec<Spot>, Vec<Spot>) =
            self.spots.into_iter().partition(|s| s.other.is_some());
        let mut told = groups(&between, layers, lw);
        told.retain(|g| matches!(grade(&between, g, job), Grade::Told(_)));
        note_between(&between, &told, job, out);

        let mut told = Vec::new();
        let [mut short, mut leaning, mut blind, mut unsure]: [Vec<Vec<usize>>; 4] =
            Default::default();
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
                Grade::Told(severity) => told.push((severity, clear)),
                Grade::Short => short.push(clear),
                Grade::Leaning => leaning.push(clear),
                Grade::Nothing => {}
            }
        }
        for (severity, track, groups) in worst_by_opening(&own, told, job, |s| s.row.far) {
            tell(&own, &groups, track, severity, job, out);
        }
        let mut note = |groups: &[Vec<usize>], what: &str, why: &str| {
            let note = NotChecked::new(what, why);
            note_groups(&own, groups, layers, note, &mut out.not_checked);
        };
        note(
            &short,
            "Short narrowed bands in openings",
            "they are under 1 mm tall, so this check does not say whether they matter.",
        );
        note(
            &leaning,
            "Narrowed spots beside a leaning or uneven wall",
            "only a straight wall shows how much room another part has.",
        );
        note(&blind, "Narrowed spots", BLIND);
        note(
            &unsure,
            "Narrowed gaps that are open at the side",
            "their depth could not be followed far enough.",
        );
        note_full(self.full, "Some narrowed openings", out);
    }
}

/// Why a spot under a line without a label is left open.
pub(crate) const BLIND: &str =
    "the file does not say what kind of line lies there, so they were not judged.";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Grade {
    Told(Severity),
    /// Straight and narrowed, for less than 1 mm of height.
    Short,
    Leaning,
    Nothing,
}

fn grade(spots: &[Spot], group: &[usize], job: &Job<'_>) -> Grade {
    let (layers, lw) = (&job.paths.layers, job.paths.lw);
    let measure = |pick: &dyn Fn(&Row) -> bool| {
        let picked: Vec<usize> = group
            .iter()
            .copied()
            .filter(|&i| pick(&spots[i].row))
            .collect();
        extent(spots, &picked, layers, lw)
    };
    let is_straight = |row: &Row| f64::from(row.near_mm) >= STRAIGHT - TOL;
    let hard = measure(&|row| is_straight(row) && bad(row));
    let any = measure(&|row| is_straight(row) && some(row));
    let lean = measure(&|row| !is_straight(row) && f64::from(row.amount) >= PROBLEM - TOL);
    let long = |e: &super::group::Extent| e.long >= lw - TOL;
    if hard.high >= 1.0 - TOL && long(&hard) {
        Grade::Told(Severity::Problem)
    } else if any.high >= 1.0 - TOL && long(&any) {
        Grade::Told(Severity::Caution)
    } else if any.high >= 0.5 - TOL && long(&any) {
        Grade::Short
    } else if lean.high >= 0.5 - TOL && long(&lean) {
        Grade::Leaning
    } else {
        Grade::Nothing
    }
}

/// One finding for everything that narrows one opening.
fn tell(
    spots: &[Spot],
    groups: &[Vec<usize>],
    track: Option<u32>,
    severity: Severity,
    job: &Job<'_>,
    out: &mut Out,
) {
    // Only the rows that made it a finding give its numbers.
    let groups: Vec<Vec<usize>> = groups
        .iter()
        .map(|g| {
            let counts = |i: &usize| {
                let row = &spots[*i].row;
                f64::from(row.near_mm) >= STRAIGHT - TOL
                    && (bad(row) || severity == Severity::Caution && some(row))
            };
            g.iter().copied().filter(counts).collect()
        })
        .collect();
    let all = groups.concat();
    let of = |value: fn(&Row) -> f32| median(all.iter().map(|&i| f64::from(value(&spots[i].row))));
    let (gap, lost) = (of(|r| r.size), of(|r| r.amount));
    let place = place(spots, &groups, track, job);
    let name = place.opening.clone().unwrap_or_default();
    let lw = job.paths.lw;
    let filled = 2 * all.iter().filter(|&&i| shut(&spots[i].row)).count() > all.len();
    let say = if gap < HAIRLINE {
        Say::Hairline { gap, lw }
    } else if filled {
        Say::Shut {
            name: &name,
            z: place.z,
            lw,
        }
    } else {
        Say::Narrowed {
            name: &name,
            drawn: gap,
            left: gap - lost,
            z: place.z,
            compensation: compensation(job, place.item, track.is_some()),
        }
    };
    let severity = match say.kind().1 {
        FitKind::Hairline => Severity::Caution,
        _ => severity,
    };
    let least = match severity {
        Severity::Problem => limit(gap),
        Severity::Caution => CAUTION.min(limit(gap)),
    };
    out.findings.push(Found {
        track: place.track,
        item: place.item,
        finding: finding_of(&say, severity, &place, lost, least, Unit::Mm),
    });
}

/// The hole compensation of the file, when the holes of this item really moved by that much.
fn compensation(job: &Job<'_>, item: u16, hole: bool) -> Option<f64> {
    let set = job.settings.hole_compensation;
    let moved = job.items.get(usize::from(item))?.line_up.as_ref()?.c_hole?;
    (hole && set < -0.01 && (moved - set).abs() <= 0.05).then_some(set)
}
