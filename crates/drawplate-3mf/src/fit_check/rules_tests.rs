#![forbid(unsafe_code)]
// The paths go in as `&mut` once empty layers are added on top of them (lane C in DEVIATIONS.md).
#![allow(clippy::unnecessary_mut_passed)]

//! Lane C, tests C1 to C14 of the spec.
//!
//! This file hands made-up rows to the rules, so it needs no cut model. `plates.rs` runs whole
//! plates: those tests need the lanes named in their `ignore` line.

use super::colour::{Colour, Off, Tally};
use super::corner::{Cell, Corner, Rim};
use super::group::{Ring, Spot, extent, groups, mean_along, pieces, stacked};
use super::lost::{Lost, LostSpot};
use super::testkit::*;
use super::tight::Tight;
use super::types::*;
use super::walls::Walls;

/// Whole plates.
mod plates;
/// Every sentence and the screen.
mod sentences;

use sentences::sample_finding;

// ---------------------------------------------------------------------------------------------
// A plate without a model
// ---------------------------------------------------------------------------------------------

/// Everything a rule may look up when it finishes.
struct Bench {
    paths: Paths,
    settings: Settings,
    items: Vec<ItemState>,
    tracks: Vec<Track>,
    patches: Vec<Patch>,
}

impl Bench {
    fn new(count: usize, h: f64) -> Self {
        let layers = (1..=count)
            .map(|i| Layer {
                top: i as f64 * h,
                h,
                lines: 0..0,
                support: 0..0,
            })
            .collect();
        let item = |name: &str| ItemState {
            name: name.to_owned(),
            checked: true,
            ..ItemState::default()
        };
        Self {
            paths: Paths {
                layers,
                lw: 0.62,
                ..Paths::default()
            },
            settings: Settings::default(),
            items: vec![item("Base"), item("Lid")],
            tracks: Vec::new(),
            patches: Vec::new(),
        }
    }

    fn track(mut self, name: &str, size: f64, depth: f64) -> Self {
        self.tracks.push(Track {
            z: [0.0, depth],
            size: [size, size],
            area: size * size,
            name: name.to_owned(),
            ..Track::default()
        });
        self
    }

    fn finish(&self, rule: impl Rule + 'static) -> Out {
        let mut out = Out::default();
        self.finish_into(rule, &mut out);
        out
    }

    fn finish_into(&self, rule: impl Rule + 'static, out: &mut Out) {
        let job = Job {
            paths: &self.paths,
            settings: &self.settings,
            items: &self.items,
            tracks: &self.tracks,
            patches: &self.patches,
        };
        Box::new(rule).finish(&job, out);
    }
}

/// A spot on the wall of opening 0, straight on both sides.
fn spot(layer: usize, p: P, far: P, size: f64, amount: f64) -> Spot {
    Spot {
        row: Row {
            p: p.map(|x| x as f32),
            far: far.map(|x| x as f32),
            layer: layer as u32,
            size: size as f32,
            amount: amount as f32,
            gap: 0.0,
            near_mm: 9.0,
            far_mm: 9.0,
            track: Some(0),
            item: 0,
            hole: true,
        },
        beside: [4.0, 9.0],
        head: 1,
        unknown: false,
        other: None,
    }
}

/// `count` spots in a row along Y on every layer, on a wall that runs from `x` to `x + size`.
fn wall(layers: std::ops::Range<usize>, at: P, count: usize, size: f64, amount: f64) -> Vec<Spot> {
    layers
        .flat_map(|k| (0..count).map(move |i| (k, at[1] + STEP * i as f64)))
        .map(|(k, y)| spot(k, [at[0], y], [at[0] + size, y], size, amount))
        .collect()
}

fn walls(spots: Vec<Spot>) -> Walls {
    Walls {
        spots,
        ..Walls::default()
    }
}

fn tight(spots: Vec<Spot>) -> Tight {
    Tight {
        spots,
        ..Tight::default()
    }
}

fn kinds(out: &Out) -> Vec<(FitKind, Severity)> {
    out.findings
        .iter()
        .map(|f| (f.finding.kind, f.finding.severity))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Grouping
// ---------------------------------------------------------------------------------------------

#[test]
fn spots_join_when_they_touch_and_never_across_items() {
    let bench = Bench::new(20, 0.2);
    let layers = &bench.paths.layers;
    let mut spots = wall(1..6, [10.0, 10.0], 5, 0.8, 1.1);
    spots.extend(wall(1..6, [14.0, 10.0], 5, 0.8, 1.1));
    // The same place again, 2 mm higher.
    spots.extend(wall(16..18, [10.0, 10.0], 5, 0.8, 1.1));
    assert_eq!(groups(&spots, layers, 0.62).len(), 3);
    // The other face of the first wall belongs to it, although it is over one cell away.
    let mut back = wall(1..6, [10.8, 10.0], 5, -0.8, 1.1);
    back.iter_mut().for_each(|s| s.row.size = 0.8);
    spots.extend(back.clone());
    assert_eq!(groups(&spots, layers, 0.62).len(), 3);
    back.iter_mut().for_each(|s| s.row.item = 1);
    spots.extend(back);
    assert_eq!(groups(&spots, layers, 0.62).len(), 4);
}

#[test]
fn height_and_length_are_those_of_the_wall_and_not_of_the_box_around_it() {
    let bench = Bench::new(40, 0.2);
    let layers = &bench.paths.layers;
    let all = |spots: &[Spot]| (0..spots.len()).collect::<Vec<_>>();
    let spots = wall(3..8, [10.0, 10.0], 8, 0.8, 1.1);
    let e = extent(&spots, &all(&spots), layers, 0.62);
    assert!((e.high - 1.0).abs() < 1e-9 && e.layers == 5);
    assert!((e.long - 1.2).abs() < 1e-9);
    assert!((e.z[0] - 0.6).abs() < 1e-9 && (e.z[1] - 1.6).abs() < 1e-9);
    // Two faces are not twice as long.
    let mut both = spots.clone();
    both.extend(spots.iter().cloned().map(|mut s| {
        s.row.track = None;
        s.row.hole = false;
        s
    }));
    assert!((extent(&both, &all(&both), layers, 0.62).long - 1.2).abs() < 1e-9);
    // One missing layer breaks the stack.
    let mut broken = wall(3..6, [10.0, 10.0], 8, 0.8, 1.1);
    broken.extend(wall(7..11, [10.0, 10.0], 8, 0.8, 1.1));
    let e = extent(&broken, &all(&broken), layers, 0.62);
    assert!((e.high - 0.8).abs() < 1e-9 && e.layers == 4);
    // A line that climbs sideways is long and tall, but no spot of it is tall.
    let climb: Vec<Spot> = (1..30)
        .flat_map(|k| wall(k..k + 1, [10.0, 10.0 + 0.6 * k as f64], 3, 0.8, 1.1))
        .collect();
    assert!(extent(&climb, &all(&climb), layers, 0.62).high < 1.0);
}

#[test]
fn a_straight_stretch_stops_at_the_first_break_and_says_when_it_was_cut_short() {
    let layers = Bench::new(50, 0.2).paths.layers;
    let run = stacked(&layers, 0..50, 20, |k| (18..24).contains(&k));
    assert!((run.high - 1.2).abs() < 1e-9 && !run.cut_short);
    let run = stacked(&layers, 10..31, 20, |_| true);
    assert!((run.high - 4.2).abs() < 1e-9 && run.cut_short);
    // The bed and the top of the print are real ends.
    let run = stacked(&layers, 0..50, 20, |_| true);
    assert!((run.high - 10.0).abs() < 1e-9 && !run.cut_short);
    assert_eq!(stacked(&layers, 0..50, 20, |k| k != 20).high, 0.0);
}

#[test]
fn the_mean_along_a_wall_never_reads_past_its_thin_stretch() {
    let v = |x: f64| Some([x, 1.0]);
    // Two samples of 5 next to a long stretch of 1, with a gap in between.
    let mut values = vec![v(1.0); 12];
    values.extend([None, v(5.0), v(5.0)]);
    let open = mean_along(&values, false, 0.62);
    assert_eq!(open[4], v(1.0));
    // Too short to average over one line width.
    assert_eq!((open[12], open[13]), (None, None));
    // Closed: the end runs on into the start.
    let ring = mean_along(&values, true, 0.62);
    assert!(ring[13].is_some_and(|m| m[0] > 1.0) && ring[0].is_some_and(|m| m[0] > 1.0));
    assert_eq!(ring[6], v(1.0));
    let few = vec![v(2.0); 5];
    assert_eq!(mean_along(&few, true, 0.62)[0], v(2.0));
    assert!(mean_along(&[], true, 0.62).is_empty());
}

#[test]
fn a_ring_knows_its_inside() {
    let ring = Ring::new(&cross([10.0, 10.0], 2.1, 1.4));
    assert!(ring.holds([10.0, 10.0]) && ring.holds([12.0, 10.5]) && ring.holds([9.5, 8.0]));
    assert!(!ring.holds([11.5, 11.5]) && !ring.holds([12.2, 10.0]) && !ring.holds([10.0, 40.0]));
    assert!((ring.area() - (4.0 * 2.1 * 1.4 - 1.4 * 1.4)).abs() < 1e-9);
}

/// Whatever a broken file holds, the answer may not be a crash or take forever.
#[test]
fn broken_numbers_neither_crash_nor_hang() {
    for x in [f64::NAN, f64::INFINITY, 1e30, -1e30, 1e9] {
        let ring = Ring::new(&[[0.0, 0.0], [5.0, x], [x, 3.0], [0.0, 5.0]]);
        ring.holds([1.0, 1.0]);
        ring.holds([x, x]);
        assert!(pieces([0.0; 2], [x as f32, 0.0], 0.15).count() <= 20_000);
        let bench = Bench::new(20, 0.2).track("6.0 mm square socket", 6.0, 4.0);
        for lw in [0.62, 0.0, f64::NAN] {
            let mut bench = Bench::new(20, 0.2).track("6.0 mm square socket", 6.0, 4.0);
            bench.paths.lw = lw;
            let mut spots = wall(1..20, [10.0, 10.0], 12, 0.8, 1.16);
            spots.extend(wall(1..20, [x, 10.0], 12, 0.8, 1.16));
            spots.extend(wall(1..20, [30.0, 10.0], 12, x, x));
            bench.finish(walls(spots.clone()));
            bench.finish(tight(spots));
            let mut bar = piece(4..8, &rect(10.0, 10.0, 10.5, 13.0), x);
            bar[7].spot.row.p[0] = x as f32;
            bench.finish(lost(bar));
        }
        let out = bench.finish(walls(wall(1..20, [x, 10.0], 12, 0.8, 1.16)));
        assert!(out.findings.iter().all(|f| f.finding.measured.is_finite()));
    }
    assert!(!Ring::new(&[]).holds([0.0, 0.0]));
    // A line that starts where it ends.
    assert_eq!(pieces([1.0; 2], [1.0; 2], 0.15).count(), 1);
}

// ---------------------------------------------------------------------------------------------
// Overfilled walls
// ---------------------------------------------------------------------------------------------

/// The four arm ends of the known socket, 5 spots each.
fn arm_ends(layers: std::ops::Range<usize>) -> Vec<Spot> {
    let mut spots = Vec::new();
    for turn in 0..4 {
        for mut s in wall(layers.clone(), [2.1, -0.6], 9, 0.77, 1.15) {
            for p in [&mut s.row.p, &mut s.row.far] {
                for _ in 0..turn {
                    *p = [-p[1], p[0]];
                }
                *p = [p[0] + 135.0, p[1] + 135.0];
            }
            spots.push(s);
        }
    }
    spots
}

#[test]
fn c1_two_lines_in_the_arm_ends_are_one_problem_with_four_places() {
    let mut bench = Bench::new(20, 0.2).track("4.2 mm cross-shaped socket", 4.2, 4.0);
    bench.settings.arachne = Some(false);
    let out = bench.finish(walls(arm_ends(1..20)));
    assert_eq!(kinds(&out), [(FitKind::Wall, Severity::Problem)]);
    assert!(out.not_checked.is_empty());
    let f = &out.findings[0].finding;
    assert_eq!((f.places, f.head, f.unit), (4, Some(1), Unit::Ratio));
    assert!((f.measured - 1.15 / 0.77).abs() < 1e-4 && f.limit == 1.25);
    assert_eq!(f.opening.as_deref(), Some("4.2 mm cross-shaped socket"));
    assert_eq!(
        f.message,
        "The wall beside the 4.2 mm cross-shaped socket has room for 0.77 mm of plastic, but the paths lay 1.15 mm there, in 4 places, from 0.2 to 4.0 mm up. The extra can push into the opening."
    );
    assert!(f.fix.starts_with("Try the Arachne wall generator"));
    // A real spot on one of the four walls, not the middle of the socket.
    assert!(((f.x_mm - 135.0).hypot(f.y_mm - 135.0)) > 2.0);
    bench.settings.arachne = Some(true);
    let out = bench.finish(walls(arm_ends(1..20)));
    assert!(!out.findings[0].finding.fix.contains("Arachne"));
}

#[test]
fn c6_the_height_against_the_depth_of_the_opening_decides_on_a_bumpy_wall() {
    let bumpy = |layers: std::ops::Range<usize>| {
        let mut spots = wall(layers, [10.0, 10.0], 12, 0.8, 1.16);
        spots.iter_mut().for_each(|s| s.row.far_mm = 0.36);
        walls(spots)
    };
    let shallow = Bench::new(33, 0.18).track("6.0 mm round hole", 6.0, 5.94);
    let out = shallow.finish(bumpy(1..33));
    assert_eq!(kinds(&out), [(FitKind::Wall, Severity::Problem)]);

    // The same 1.1 mm is nothing much in a hole 20 mm deep. The depth is that of the opening.
    let deep = Bench::new(100, 0.22).track("6.0 mm round hole", 6.0, 20.0);
    let out = deep.finish(bumpy(40..45));
    assert_eq!(kinds(&out), [(FitKind::ShortBand, Severity::Caution)]);
    assert!(
        out.findings[0]
            .finding
            .message
            .starts_with("For 1.1 mm of height, the wall beside the 6.0 mm round hole gets 1.45")
    );

    let flat = Bench::new(33, 0.18).track("6.0 mm square socket", 6.0, 5.94);
    let out = flat.finish(walls(wall(8..13, [10.0, 10.0], 30, 0.8, 1.16)));
    assert_eq!(kinds(&out), [(FitKind::ShortBand, Severity::Caution)]);
    // Two layers are no band, even thick ones.
    let thick = Bench::new(33, 0.3).track("6.0 mm square socket", 6.0, 9.0);
    let out = thick.finish(walls(wall(8..10, [10.0, 10.0], 30, 0.8, 1.16)));
    assert!(out.findings.is_empty());
}

#[test]
fn a_little_too_much_is_a_caution_and_the_usual_tenth_is_nothing() {
    let bench = Bench::new(20, 0.2).track("6.0 mm square socket", 6.0, 4.0);
    let one = |amount: f64| bench.finish(walls(wall(1..20, [10.0, 10.0], 12, 0.8, amount)));
    let out = one(0.94);
    assert_eq!(kinds(&out), [(FitKind::Wall, Severity::Caution)]);
    assert_eq!(out.findings[0].finding.limit, 1.10);
    assert!(
        out.findings[0]
            .finding
            .message
            .contains("(0.80 mm of room, 0.94 mm laid)")
    );
    assert!(one(0.87).findings.is_empty());
    assert_eq!(kinds(&one(1.0)), [(FitKind::Wall, Severity::Problem)]);
    // Enough by the ratio, but only 0.06 mm of plastic.
    let thin = bench.finish(walls(wall(1..20, [10.0, 10.0], 12, 0.2, 0.26)));
    assert!(thin.findings.is_empty());
    // One short stretch of 0.6 mm is a caution, a dab of 0.3 mm is nothing.
    let short = |n| bench.finish(walls(wall(1..20, [10.0, 10.0], n, 0.8, 1.16)));
    assert_eq!(short(4).findings[0].finding.severity, Severity::Caution);
    assert!(short(2).findings.is_empty());
}

#[test]
fn a_wall_between_two_openings_is_told_once_from_the_smaller_one() {
    let bench = Bench::new(20, 0.2)
        .track("12.0 mm square socket", 12.0, 4.0)
        .track("3.0 mm round hole", 3.0, 4.0);
    let mut spots = wall(1..20, [10.0, 10.0], 12, 0.8, 1.16);
    let mut back = wall(1..20, [10.8, 10.0], 12, -0.8, 1.16);
    for s in &mut back {
        (s.row.size, s.row.track) = (0.8, Some(1));
    }
    spots.extend(back);
    let out = bench.finish(walls(spots));
    assert_eq!(out.findings.len(), 1);
    assert_eq!(out.findings[0].track, Some(1));
    assert_eq!(out.findings[0].finding.places, 1);
}

#[test]
fn the_two_walls_of_an_open_slot_are_one_finding() {
    let bench = Bench::new(20, 0.2);
    // The slot runs from x 10 to x 15. Its walls lie outside of that.
    let mut spots = wall(1..20, [10.0, 10.0], 12, -0.8, 1.16);
    spots.extend(wall(1..20, [15.0, 10.0], 12, 0.8, 1.16));
    for s in &mut spots {
        (s.row.track, s.row.hole, s.row.size, s.beside) = (None, false, 0.8, [5.0, 4.0]);
    }
    let out = bench.finish(walls(spots));
    assert_eq!(out.findings.len(), 1);
    let f = &out.findings[0].finding;
    assert_eq!(f.places, 2);
    assert_eq!(f.opening.as_deref(), Some("5.0 mm gap between two walls"));
}

/// The worse wall of an open slot speaks for the slot.
#[test]
fn an_open_slot_with_two_unequal_walls_is_still_one_finding() {
    let bench = Bench::new(20, 0.2);
    let open = |mut s: Spot| {
        (s.row.track, s.row.hole, s.beside) = (None, false, [5.0, 4.0]);
        s.row.size = s.row.size.abs();
        s
    };
    let mut spots = wall(1..20, [10.0, 10.0], 12, -0.8, 1.16);
    spots.extend(wall(1..20, [15.0, 10.0], 12, 0.8, 0.94));
    let out = bench.finish(walls(spots.into_iter().map(open).collect()));
    assert_eq!(kinds(&out), [(FitKind::Wall, Severity::Problem)]);
    assert_eq!(out.findings[0].finding.places, 1);
    // Two stretches of one gap, 1 mm apart: one loses 0.4 mm and the other 0.1 mm.
    let mut spots = wall(1..20, [10.2, 10.1], 8, 5.0, 0.4);
    spots.extend(wall(1..20, [10.2, 12.2], 8, 5.0, 0.1));
    let out = bench.finish(tight(spots.into_iter().map(open).collect()));
    assert_eq!(kinds(&out), [(FitKind::Narrowed, Severity::Problem)]);
}

#[test]
fn what_cannot_be_judged_is_said_and_not_dropped() {
    let bench = Bench::new(20, 0.2).track("6.0 mm square socket", 6.0, 4.0);
    let with = |f: fn(&mut Spot)| {
        let mut spots = wall(1..20, [10.0, 10.0], 12, 0.8, 1.16);
        spots.iter_mut().for_each(f);
        bench.finish(walls(spots))
    };
    let leaning = with(|s| s.row.near_mm = 0.4);
    assert!(leaning.findings.is_empty());
    assert_eq!(leaning.not_checked.len(), 1);
    assert!(
        leaning.not_checked[0]
            .what
            .contains("leaning or uneven wall")
    );
    assert!(leaning.not_checked[0].x_mm.is_some());

    let unlabelled = with(|s| s.unknown = true);
    assert!(unlabelled.findings.is_empty());
    assert_eq!(unlabelled.not_checked.len(), 1);

    let between = with(|s| s.other = Some(1));
    assert!(between.findings.is_empty());
    assert_eq!(between.not_checked[0].what, "The gap between Base and Lid");

    let mut full = walls(Vec::new());
    full.full = true;
    assert_eq!(bench.finish(full).not_checked.len(), 1);
}

// ---------------------------------------------------------------------------------------------
// Narrowed openings
// ---------------------------------------------------------------------------------------------

#[test]
fn c7_a_tenth_is_a_caution_and_more_is_a_problem() {
    let mut bench = Bench::new(20, 0.2).track("4.0 mm round hole", 4.0, 4.0);
    let one = |bench: &Bench, gap: f64, lost: f64| {
        bench.finish(tight(wall(1..20, [10.0, 10.0], 12, gap, lost)))
    };
    let narrowed = |s| vec![(FitKind::Narrowed, s)];
    assert_eq!(kinds(&one(&bench, 4.0, 0.10)), narrowed(Severity::Caution));
    assert_eq!(kinds(&one(&bench, 4.0, 0.15)), narrowed(Severity::Problem));
    let out = one(&bench, 4.0, 0.40);
    assert_eq!(kinds(&out), narrowed(Severity::Problem));
    let f = &out.findings[0].finding;
    assert_eq!(
        f.message,
        "The 4.0 mm round hole is drawn 4.00 mm wide, but the paths leave 3.60 mm, from 0.2 to 4.0 mm up. What goes in there may not fit."
    );
    assert!(f.fix.contains("0.40 mm wider"));
    assert!((f.measured - 0.4).abs() < 1e-6 && f.unit == Unit::Mm);

    // A narrow slot reaches its limit sooner.
    assert_eq!(kinds(&one(&bench, 0.25, 0.10)), narrowed(Severity::Problem));
    let shut = one(&bench, 0.4, 0.4);
    assert_eq!(kinds(&shut), [(FitKind::Closed, Severity::Problem)]);
    assert!(shut.findings[0].finding.fix.contains("0.62 mm"));
    let hair = one(&bench, 0.07, 0.07);
    assert_eq!(kinds(&hair), [(FitKind::Hairline, Severity::Caution)]);
    assert!(
        hair.findings[0]
            .finding
            .message
            .starts_with("A 0.07 mm gap here is closed")
    );

    // The setting is only named when the holes really moved by that much.
    bench.settings.hole_compensation = -0.2;
    bench.items[0].line_up = Some(LineUp {
        c_hole: Some(-0.198),
        ..LineUp::default()
    });
    let fix = &one(&bench, 4.0, 0.4).findings[0].finding.fix;
    assert!(
        fix.starts_with("X-Y hole compensation is -0.20 mm"),
        "{fix}"
    );
    bench.items[0].line_up.as_mut().unwrap().c_hole = Some(0.0);
    let fix = &one(&bench, 4.0, 0.4).findings[0].finding.fix;
    assert!(!fix.contains("compensation"), "{fix}");
}

#[test]
fn a_short_or_leaning_narrow_spot_goes_to_not_checked() {
    let bench = Bench::new(20, 0.2).track("4.0 mm round hole", 4.0, 4.0);
    let band = bench.finish(tight(wall(5..9, [10.0, 10.0], 12, 4.0, 0.3)));
    assert!(band.findings.is_empty());
    assert!(band.not_checked[0].what.contains("hort narrowed bands"));
    let two = bench.finish(tight(wall(5..7, [10.0, 10.0], 12, 4.0, 0.3)));
    assert!(two.findings.is_empty() && two.not_checked.is_empty());
    let mut spots = wall(1..20, [10.0, 10.0], 12, 4.0, 0.3);
    spots.iter_mut().for_each(|s| s.row.near_mm = 0.4);
    let leaning = bench.finish(tight(spots));
    assert!(leaning.findings.is_empty() && leaning.not_checked.len() == 1);
    // One dab of plastic is no narrowed opening.
    let dab = bench.finish(tight(wall(1..20, [10.0, 10.0], 2, 4.0, 0.3)));
    assert!(dab.findings.is_empty());
}

// ---------------------------------------------------------------------------------------------
// Lost shapes
// ---------------------------------------------------------------------------------------------

/// The outline of a small unprinted shape on every layer.
fn piece(layers: std::ops::Range<usize>, outline: &[P], thick: f64) -> Vec<LostSpot> {
    let mut spots = Vec::new();
    for k in layers {
        for i in 0..outline.len() {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let count = (len / STEP).round().max(1.0) as usize;
            for j in 0..count {
                let t = (j as f64 + 0.5) / count as f64;
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let mut s = spot(k, p, p, thick, 0.0);
                (s.row.track, s.row.hole) = (None, false);
                spots.push(LostSpot {
                    spot: s,
                    whole: true,
                    below: true,
                    above: false,
                    goes_on: false,
                });
            }
        }
    }
    spots
}

fn lost(spots: Vec<LostSpot>) -> Lost {
    Lost {
        spots,
        ..Lost::default()
    }
}

#[test]
fn c3_nine_pins_are_one_finding_and_low_letters_count() {
    let bench = Bench::new(12, 0.18);
    let mut spots = Vec::new();
    for i in 0..9 {
        let c = [10.0 + 2.0 * (i % 3) as f64, 10.0 + 2.0 * (i / 3) as f64];
        spots.extend(piece(4..8, &circle(c, 0.25, 12), 0.5));
    }
    let out = bench.finish(lost(spots));
    assert_eq!(kinds(&out), [(FitKind::Shape, Severity::Problem)]);
    let f = &out.findings[0].finding;
    assert_eq!(f.places, 9);
    assert_eq!(
        f.message,
        "9 raised details about 0.50 mm thick and 0.7 mm tall are in the model but have no paths."
    );
    assert!(f.fix.contains("0.62 mm line"));
    assert!((f.measured, f.limit) == (0.5, 0.62));

    let low = Bench::new(12, 0.2);
    let bar = rect(10.0, 10.0, 10.5, 13.0);
    let out = low.finish(lost(piece(6..8, &bar, 0.5)));
    assert_eq!(kinds(&out), [(FitKind::Shape, Severity::Problem)]);
    assert!(
        out.findings[0]
            .finding
            .message
            .starts_with("A raised detail about 0.50 mm thick")
    );
    // One layer is less than this check promises to see.
    assert!(low.finish(lost(piece(6..7, &bar, 0.5))).findings.is_empty());
}

#[test]
fn a_thick_shape_without_paths_is_not_called_too_thin() {
    let bench = Bench::new(30, 0.2);
    let spots = piece(6..20, &rect(10.0, 10.0, 15.0, 13.0), f64::INFINITY);
    let out = bench.finish(lost(spots));
    assert_eq!(kinds(&out), [(FitKind::Shape, Severity::Problem)]);
    let f = &out.findings[0].finding;
    assert!(
        !f.fix.contains("too thin") && f.message.contains("5.0 by 3.0 mm"),
        "{f:?}"
    );
    assert!(f.measured.is_finite());
}

#[test]
fn c4_tips_and_last_steps_stay_quiet_but_are_counted() {
    let bench = Bench::new(30, 0.2);
    let mut tip = Vec::new();
    for k in 0..4 {
        let d = 0.6 - 0.15 * k as f64;
        tip.extend(piece(10 + k..11 + k, &circle([10.0, 10.0], d / 2.0, 12), d));
    }
    let out = bench.finish(lost(tip));
    assert!(out.findings.is_empty() && out.not_checked.is_empty());
    assert_eq!(out.skipped_small.len(), 1);
    assert_eq!(out.skipped_small[0].count, 1);

    let mut step = piece(10..13, &rect(10.0, 10.0, 10.5, 16.0), 0.5);
    step.iter_mut().for_each(|s| s.goes_on = true);
    let out = bench.finish(lost(step));
    assert!(out.findings.is_empty() && out.skipped_small.len() == 1);

    let mut start = piece(10..13, &rect(10.0, 10.0, 10.5, 16.0), 0.5);
    start
        .iter_mut()
        .for_each(|s| (s.below, s.above) = (false, true));
    assert!(bench.finish(lost(start)).findings.is_empty());

    let sliver = piece(10..20, &rect(10.0, 10.0, 10.05, 16.0), 0.05);
    let out = bench.finish(lost(sliver));
    assert!(out.findings.is_empty());
}

#[test]
fn c5_a_missing_stretch_is_a_skin_and_a_short_one_beside_a_hole_is_a_gap() {
    let bench = Bench::new(30, 0.18).track("6.0 mm round hole", 6.0, 5.4);
    let stretch = |layers: std::ops::Range<usize>, long: f64, hole: bool| {
        let mut spots = Vec::new();
        for (x, own) in [(10.0, hole), (10.12, false)] {
            for s in wall(
                layers.clone(),
                [x, 10.0],
                (long / STEP).round() as usize,
                0.12,
                0.0,
            ) {
                let mut s = s;
                (s.row.track, s.row.hole) = (own.then_some(0), own);
                spots.push(LostSpot {
                    spot: s,
                    whole: false,
                    below: true,
                    above: true,
                    goes_on: false,
                });
            }
        }
        lost(spots)
    };
    let out = bench.finish(stretch(1..11, 2.0, false));
    assert_eq!(kinds(&out), [(FitKind::Skin, Severity::Problem)]);
    let message = &out.findings[0].finding.message;
    assert!(
        message.starts_with("A thin wall here, 0.12 mm thick and 2."),
        "{message}"
    );
    let out = bench.finish(stretch(1..11, 1.0, true));
    assert_eq!(kinds(&out), [(FitKind::OpeningWall, Severity::Problem)]);
    assert!(out.has_problem(0));
    let out = bench.finish(stretch(1..11, 1.0, false));
    assert!(out.findings.is_empty() && out.skipped_small.len() == 1);
}

// ---------------------------------------------------------------------------------------------
// Corners and colours
// ---------------------------------------------------------------------------------------------

/// An opening whose rim cells hold `full` of the room on every layer they were seen.
fn rim(layers: u32, cells: &[f32]) -> Corner {
    let mut corner = Corner::default();
    let rim = corner.rims.entry(0).or_insert_with(Rim::default);
    rim.layers = (1..=layers).collect();
    for (i, &ratio) in cells.iter().enumerate() {
        rim.cells.insert(
            [i as i32, 0],
            Cell {
                seen: (1..=layers).map(|k| (k, ratio)).collect(),
                at: [100.0 + i as f32, 100.0],
                unknown: false,
                ..Cell::default()
            },
        );
    }
    corner
}

#[test]
fn c2_a_pile_up_in_the_corners_is_one_caution_and_gives_way_to_a_problem() {
    let bench = Bench::new(20, 0.2).track("4.2 mm cross-shaped socket", 4.2, 4.0);
    let cells = [1.0, 1.0, 1.0, 1.4, 1.65, 1.0, 1.0, 1.0, 1.0, 1.0];
    let out = bench.finish(rim(19, &cells));
    assert_eq!(kinds(&out), [(FitKind::Corner, Severity::Caution)]);
    let f = &out.findings[0].finding;
    assert!((f.measured - 0.2).abs() < 1e-9 && f.message.contains("up to 1.65 times"));
    assert_eq!(f.x_mm, 104.0);
    assert!(bench.finish(rim(19, &cells[..4])).findings.len() == 1);
    assert!(bench.finish(rim(19, &[1.0; 10])).findings.is_empty());
    assert!(bench.finish(rim(4, &cells)).findings.is_empty());

    let mut out = bench.finish(walls(arm_ends(1..20)));
    bench.finish_into(rim(19, &cells), &mut out);
    assert_eq!(kinds(&out), [(FitKind::Wall, Severity::Problem)]);
    // Brim has nothing to do with it.
    let mut out = Out::default();
    out.findings.push(Found {
        track: Some(0),
        item: 0,
        finding: sample_finding(FitCode::BrimInOpening, FitKind::Closed),
    });
    bench.finish_into(rim(19, &cells), &mut out);
    assert_eq!(out.findings.len(), 2);
}

fn patch(head: u8, area: f64, crumb: bool) -> Patch {
    Patch {
        head,
        area,
        size: [2.0, 1.5],
        item: 0,
        at: [10.0, 10.0, 2.0],
        crumb,
    }
}

fn off(patch: u32, x: f32, layer: u32, got: u8) -> Off {
    Off {
        patch,
        p: [x, 10.0, 0.2 * layer as f32],
        layer,
        area: 0.04,
        got,
        far: true,
    }
}

#[test]
fn c10_a_detail_on_the_wrong_head_names_both_heads() {
    let mut bench = Bench::new(20, 0.2);
    bench.settings.colours = ["#FFFFFF", "#FF7F1A"].map(str::to_owned).to_vec();
    let line = |head| Line {
        a: [0.0; 2],
        b: [1.0; 2],
        v: 0.5,
        w: 0.6,
        kind: LineKind::Outer,
        head,
    };
    bench.paths.lines = vec![line(1), line(2)];
    bench.patches = vec![patch(2, 3.0, false)];
    let colour = |total: f64, off: Vec<Off>| {
        let lost = off.iter().map(|o| f64::from(o.area)).sum();
        Colour {
            tallies: [(0, Tally { total, lost })].into(),
            off,
            ..Colour::default()
        }
    };
    let dots = |n: u32, got| {
        (0..n)
            .map(|i| off(0, 10.0 + 0.1 * i as f32, 9, got))
            .collect()
    };
    let out = bench.finish(colour(0.08, dots(2, 1)));
    assert_eq!(kinds(&out), [(FitKind::Colour, Severity::Problem)]);
    let f = &out.findings[0].finding;
    assert_eq!(
        f.message,
        "The orange detail about 2.0 by 1.5 mm, 1.8 mm up, should be printed by head 2, but head 1 prints it."
    );
    assert_eq!((f.head, f.unit), (Some(2), Unit::Share));

    let bare = bench.finish(colour(0.08, dots(2, 0)));
    assert!(
        bare.findings[0]
            .finding
            .message
            .ends_with("but nothing prints it.")
    );
    // A ragged edge of a patch that is mostly right.
    assert!(bench.finish(colour(5.0, dots(5, 1))).findings.is_empty());
    // A whole arm of it is not an edge: 45 spots of 0.04 mm2 on several layers.
    let arm = (0..45)
        .map(|i| off(0, 10.0 + 0.1 * (i % 9) as f32, 5 + i / 9, 1))
        .collect();
    let out = bench.finish(colour(9.0, arm));
    assert_eq!(out.findings[0].finding.unit, Unit::Mm2);
    // The same area one layer high on a wall is a rounded border.
    let band = (0..45)
        .map(|i| {
            let mut o = off(0, 10.0 + 0.1 * i as f32, 5, 1);
            o.p[2] += 0.004 * i as f32;
            o
        })
        .collect();
    assert!(bench.finish(colour(9.0, band)).findings.is_empty());

    bench.paths.lines.pop();
    let out = bench.finish(colour(0.08, dots(2, 1)));
    assert!(
        out.findings[0]
            .finding
            .message
            .ends_with("Head 2 prints nothing on this plate.")
    );

    for small in [patch(2, 0.04, false), patch(2, 0.2, true)] {
        bench.patches = vec![small];
        let out = bench.finish(colour(0.08, dots(2, 1)));
        assert!(out.findings.is_empty() && out.skipped_small.len() == 1);
    }
}

// ---------------------------------------------------------------------------------------------
// Without a model
// ---------------------------------------------------------------------------------------------

/// A square cavity of 16 mm with brim inside, or outside of the part when `out` is set.
fn brimmed(out: bool) -> Plan {
    let (outline, hole) = (
        centred([100.0, 100.0], 24.0, 24.0),
        centred([100.0, 100.0], 16.0, 16.0),
    );
    let mut plan = Plan::new();
    plan.stack(6, 0.2, |p, i| {
        p.solid(&outline, std::slice::from_ref(&hole), 2);
        if i == 0 {
            p.label(LineKind::Brim);
            for k in 0..4 {
                let d = 0.5 + 0.6 * k as f64;
                p.ring(&if out {
                    grow(&outline, d)
                } else {
                    grow(&hole, -d)
                });
            }
        }
    });
    plan
}

#[test]
fn c12_without_a_model_brim_is_found_and_nothing_ends_clean() {
    let settings = Settings::default();
    let found = super::check(&settings, &mut brimmed(false).paths(), None, None).unwrap();
    assert_eq!((found.exit_code(), found.mode), (1, FitMode::PathsOnly));
    assert_eq!(found.findings.len(), 1);
    assert_eq!(found.findings[0].kind, FitKind::Closed);
    // Four rings of roughly 58 mm.
    assert!((100.0..150.0).contains(&found.findings[0].measured));

    let clean = super::check(&settings, &mut brimmed(true).paths(), None, None).unwrap();
    assert!(clean.findings.is_empty());
    assert_eq!(clean.exit_code(), 2);
    assert!(
        clean
            .not_checked
            .iter()
            .any(|n| n.why.contains("--project"))
    );
}
