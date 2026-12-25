#![forbid(unsafe_code)]

//! Lane C, tests C1 to C12 of the spec on whole plates: a mesh, the lines for it, and what the
//! report says. The lines come straight from the plan where nothing depends on the reader.

use super::super::testkit::*;
use super::super::types::*;
use super::super::{check_fit, compare, report};

/// One item per entry, each made of its bodies.
fn run(plan: &Plan, items: &[Vec<Body>], settings: &Settings) -> FitReport {
    let mut paths = plan.paths();
    let model = Model {
        bodies: items.concat(),
        items: (1..=items.len())
            .map(|i| Item {
                name: format!("Part {i}"),
                cut: false,
            })
            .collect(),
        notes: Vec::new(),
    };
    let mut out = Out::default();
    compare(settings, &mut paths, &model, &mut out).unwrap();
    report(settings, &paths, FitMode::Model, Some(1), out)
}

fn one(plan: &Plan, mesh: &Mesh) -> FitReport {
    run(plan, &[vec![mesh.body(0, 1)]], &Settings::default())
}

fn kinds(report: &FitReport) -> Vec<(FitKind, Severity)> {
    report
        .findings
        .iter()
        .map(|f| (f.kind, f.severity))
        .collect()
}

#[track_caller]
fn quiet(report: &FitReport) {
    assert_eq!(kinds(report), [], "{}", report.text());
    assert_eq!(report.exit_code(), 0, "{}", report.text());
}

const C: P = [135.0, 135.0];

fn post() -> Vec<P> {
    circle(C, 2.9, 96)
}

fn socket() -> Vec<P> {
    cross(C, 2.1, 1.4)
}

/// `f` for each of the four quarters of the socket: it gets a function that turns a point of the
/// first quarter into that quarter.
fn quarters(mut f: impl FnMut(&dyn Fn(P) -> P)) {
    for (sin, cos) in [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)] {
        f(&|[x, y]| [C[0] + cos * x - sin * y, C[1] + sin * x + cos * y]);
    }
}

/// One 0.8 mm line that fills the wall at each arm end, and normal lines along the arms.
fn one_line(p: &mut Plan) {
    quarters(|turn| {
        p.w = 0.8;
        p.label(LineKind::Outer)
            .run(&[[2.5, -0.7], [2.5, 0.7]].map(turn));
        // Behind the arms, from just past one arm to just before the next.
        let arc: Vec<P> = (0..=12)
            .map(|i| (27.0 + 3.0 * f64::from(i)).to_radians())
            .map(|t| turn([2.5 * t.cos(), 2.5 * t.sin()]))
            .collect();
        p.label(LineKind::Inner).run(&arc);
        p.w = 0.62;
        p.label(LineKind::Outer)
            .run(&[[1.85, 1.01], [1.01, 1.01]].map(turn))
            .run(&[[1.01, 1.01], [1.01, 1.85]].map(turn));
    });
}

#[test]
fn c1_the_known_socket_with_two_lines_and_with_one() {
    let mesh = Mesh::prism(&post(), &[socket()], 0.0, 4.0);
    let mut two = Plan::new();
    two.stack(20, 0.2, |p, _| {
        p.walls(&post(), &[socket()], 1);
    });
    let settings = Settings {
        arachne: Some(false),
        ..Settings::default()
    };
    let r = run(&two, &[vec![mesh.body(0, 1)]], &settings);
    assert_eq!(
        kinds(&r),
        [(FitKind::Wall, Severity::Problem)],
        "{}",
        r.text()
    );
    let f = &r.findings[0];
    assert_eq!(f.places, 4);
    assert!((1.4..1.6).contains(&f.measured), "{}", f.measured);
    assert!(f.opening.as_ref().unwrap().contains("cross-shaped socket"));
    assert_eq!(r.exit_code(), 1);

    let mut single = Plan::new();
    single.stack(20, 0.2, |p, _| one_line(p));
    let r = one(&single, &mesh);
    assert!(
        r.findings.iter().all(|f| f.kind == FitKind::Corner),
        "{}",
        r.text()
    );
}

#[test]
fn c2_extra_plastic_only_in_the_corner_blocks_is_one_caution() {
    let mesh = Mesh::prism(&post(), &[socket()], 0.0, 4.0);
    let mut plan = Plan::new();
    plan.stack(20, 0.2, |p, _| {
        one_line(p);
        p.label(LineKind::Fill);
        quarters(|turn| {
            for shift in [0.0, 0.1] {
                p.run(&[[1.1 + shift, 1.6], [1.6, 1.1 + shift]].map(turn));
            }
        });
    });
    let r = one(&plan, &mesh);
    assert_eq!(
        kinds(&r),
        [(FitKind::Corner, Severity::Caution)],
        "{}",
        r.text()
    );
    assert_eq!((r.exit_code(), r.verdict), (0, FitCheckVerdict::Caution));
}

/// A block beside the part under test, so that the plate goes on above it.
fn tower(top: f64) -> (Vec<P>, Mesh) {
    let outline = rect(60.0, 60.0, 72.0, 72.0);
    (outline.clone(), Mesh::prism(&outline, &[], 0.0, top))
}

fn pins() -> Mesh {
    let mut mesh = Mesh::block([100.0, 100.0, 0.0], [112.0, 112.0, 0.72]);
    for i in 0..9 {
        let c = [104.0 + 2.0 * (i % 3) as f64, 104.0 + 2.0 * (i / 3) as f64];
        mesh = mesh.with(Mesh::prism(&circle(c, 0.25, 16), &[], 0.72, 1.44));
    }
    mesh
}

#[test]
fn c3_nine_unprinted_pins_are_one_finding() {
    let (block, tower) = tower(2.7);
    let mut plan = Plan::new();
    plan.stack(15, 0.18, |p, i| {
        p.solid(&block, &[], 2);
        if i < 4 {
            p.solid(&rect(100.0, 100.0, 112.0, 112.0), &[], 2);
        }
    });
    let items = [vec![pins().body(0, 1)], vec![tower.body(1, 1)]];
    let r = run(&plan, &items, &Settings::default());
    assert_eq!(
        kinds(&r),
        [(FitKind::Shape, Severity::Problem)],
        "{}",
        r.text()
    );
    assert_eq!(r.findings[0].places, 9);
    assert!((r.findings[0].measured - 0.5).abs() < 0.03);
}

/// A 12 mm pad of 1 mm with some shapes on top that have no lines, as the only thing there is.
fn bare_pad(shapes: &[Vec<P>], high: f64) -> FitReport {
    let pad = rect(100.0, 100.0, 112.0, 112.0);
    let mut mesh = Mesh::prism(&pad, &[], 0.0, 1.0);
    for shape in shapes {
        mesh = mesh.with(Mesh::prism(shape, &[], 1.0, 1.0 + high));
    }
    let mut plan = Plan::new();
    plan.stack(5, 0.2, |p, _| {
        p.solid(&pad, &[], 2);
    });
    one(&plan, &mesh)
}

#[test]
fn c3_details_above_the_last_printed_layer_are_lost_and_not_forgotten() {
    let rib = bare_pad(&[rect(102.0, 105.0, 110.0, 105.5)], 3.0);
    assert_eq!(
        kinds(&rib),
        [(FitKind::Shape, Severity::Problem)],
        "{}",
        rib.text()
    );
    assert_eq!(rib.verdict, FitCheckVerdict::Problem);
    assert!(rib.not_checked.is_empty(), "{}", rib.text());

    let ell = vec![
        [102.0, 104.0],
        [104.5, 104.0],
        [104.5, 104.5],
        [102.5, 104.5],
        [102.5, 108.0],
        [102.0, 108.0],
    ];
    let letters = bare_pad(&[ell, rect(107.0, 104.0, 107.5, 108.0)], 0.4);
    assert_eq!(
        letters.verdict,
        FitCheckVerdict::Problem,
        "{}",
        letters.text()
    );
    assert_eq!(letters.findings.iter().map(|f| f.places).sum::<usize>(), 2);
}

#[test]
fn a_top_that_is_only_rounded_off_is_no_loss() {
    let pad = rect(100.0, 100.0, 112.0, 112.0);
    let mut plan = Plan::new();
    plan.stack(10, 0.2, |p, _| {
        p.solid(&pad, &[], 2);
    });
    for top in [1.95, 2.0, 2.07, 2.19] {
        quiet(&one(&plan, &Mesh::prism(&pad, &[], 0.0, top)));
    }
}

#[test]
fn c3_a_short_bar_is_not_taken_for_a_tip() {
    let (block, tower) = tower(2.0);
    let mut plan = Plan::new();
    let pad = rect(100.0, 100.0, 112.0, 112.0);
    plan.stack(10, 0.2, |p, i| {
        p.solid(&block, &[], 2);
        if i < 5 {
            p.solid(&pad, &[], 2);
        }
    });
    // Seen from its short ends this bar is 1 mm thick.
    let bar = Mesh::prism(&rect(105.0, 105.0, 105.4, 106.0), &[], 1.0, 1.6);
    let part = Mesh::prism(&pad, &[], 0.0, 1.0).with(bar);
    let items = [vec![part.body(0, 1)], vec![tower.body(1, 1)]];
    let r = run(&plan, &items, &Settings::default());
    assert_eq!(
        kinds(&r),
        [(FitKind::Shape, Severity::Problem)],
        "{}",
        r.text()
    );
    assert!((r.findings[0].measured - 0.4).abs() < 0.01);
}

#[test]
fn c4_a_cone_a_flat_needle_and_a_last_step_stay_quiet() {
    let (block, tower) = tower(9.0);
    let cone = Mesh::cone([105.0, 105.0], [3.0, 0.0], 0.0, 8.0, 48);
    let mut plan = Plan::new();
    plan.stack(45, 0.2, |p, i| {
        p.solid(&block, &[], 2);
        let r = 3.0 * (1.0 - (i as f64 + 0.5) * 0.2 / 8.0);
        if r > 1.0 {
            p.walls(&circle([105.0, 105.0], r, 48), &[], 1);
        } else if r > 0.31 {
            p.label(LineKind::Outer)
                .ring(&circle([105.0, 105.0], r - 0.31 + 1e-3, 48));
        }
    });
    let items = [vec![cone.body(0, 1)], vec![tower.body(1, 1)]];
    quiet(&run(&plan, &items, &Settings::default()));

    // A needle 1 mm high that lies on a pad and runs out from 1.24 mm to nothing.
    let pad = rect(100.0, 100.0, 116.0, 112.0);
    let needle = vec![[102.0, 105.0], [114.0, 105.62], [102.0, 106.24]];
    let mesh = Mesh::prism(&pad, &[], 0.0, 1.0).with(Mesh::prism(&needle, &[], 1.0, 2.0));
    let mut plan = Plan::new();
    plan.stack(10, 0.2, |p, i| {
        if i < 5 {
            p.solid(&pad, &[], 2);
        } else {
            // Two lines where it is wide, one down to 0.4 mm.
            p.label(LineKind::Outer);
            let edge = |x: f64| (114.0 - x) / 12.0 * 0.62;
            for (from, to) in [(102.31, 108.0), (108.0, 110.2)] {
                let y = |x: f64| (edge(x) - 0.31).max(0.0);
                p.run(&[[from, 105.62 + y(from)], [to, 105.62 + y(to)]]);
                p.run(&[[from, 105.62 - y(from)], [to, 105.62 - y(to)]]);
            }
            p.run(&[[102.31, 105.31], [102.31, 105.93]]);
        }
    });
    let r = one(&plan, &mesh);
    assert!(
        r.findings.iter().all(|f| f.code != FitCode::DetailLost),
        "{}",
        r.text()
    );
    assert!(!r.skipped_small.is_empty());

    // A rib whose last step is 0.1 mm thinner and not printed any more.
    let (block, tower) = self::tower(4.0);
    let rib = rect(102.0, 105.0, 114.0, 105.7);
    let mesh = Mesh::prism(&rib, &[], 0.0, 2.0).with(Mesh::prism(
        &rect(102.0, 105.05, 114.0, 105.65),
        &[],
        2.0,
        2.6,
    ));
    let mut plan = Plan::new();
    plan.stack(20, 0.2, |p, i| {
        p.solid(&block, &[], 2);
        if i < 10 {
            p.w = 0.7;
            p.label(LineKind::Outer)
                .run(&[[102.3, 105.35], [113.7, 105.35]]);
            p.w = 0.62;
        }
    });
    let items = [vec![mesh.body(0, 1)], vec![tower.body(1, 1)]];
    quiet(&run(&plan, &items, &Settings::default()));
}

#[test]
fn c5_an_unprinted_skin_between_two_blocks_is_one_finding() {
    let (a, b) = (
        rect(100.0, 100.0, 108.0, 108.0),
        rect(110.5, 100.0, 118.5, 108.0),
    );
    let outline = vec![
        [100.0, 100.0],
        [108.0, 100.0],
        [108.0, 104.0],
        [110.5, 104.0],
        [110.5, 100.0],
        [118.5, 100.0],
        [118.5, 108.0],
        [110.5, 108.0],
        [110.5, 104.12],
        [108.0, 104.12],
        [108.0, 108.0],
        [100.0, 108.0],
    ];
    let mut plan = Plan::new();
    plan.stack(10, 0.18, |p, _| {
        p.solid(&a, &[], 2).solid(&b, &[], 2);
    });
    let r = one(&plan, &Mesh::prism(&outline, &[], 0.0, 1.8));
    assert_eq!(
        kinds(&r),
        [(FitKind::Skin, Severity::Problem)],
        "{}",
        r.text()
    );
    assert!((r.findings[0].measured - 0.12).abs() < 0.005);
}

/// A 6 mm bore. `outside(i)` is the outer radius of layer `i`, `two(i)` says whether it gets two
/// lines or one that fits.
fn bore(count: usize, h: f64, outside: fn(usize) -> f64, two: fn(usize) -> bool) -> FitReport {
    let hole = circle(C, 3.0, 96);
    let mut mesh = Mesh::default();
    let mut from = 0;
    while from < count {
        let to = (from..count)
            .find(|&k| outside(k) != outside(from))
            .unwrap_or(count);
        let ring = circle(C, outside(from), 96);
        let z = |k: usize| k as f64 * h;
        mesh = mesh.with(Mesh::prism(
            &ring,
            std::slice::from_ref(&hole),
            z(from),
            z(to),
        ));
        from = to;
    }
    let mut plan = Plan::new();
    plan.stack(count, h, |p, i| {
        let r = outside(i);
        p.label(LineKind::Outer);
        if two(i) {
            p.ring(&circle(C, r - 0.31, 96)).ring(&circle(C, 3.31, 96));
        } else {
            p.w = r - 3.0;
            p.ring(&circle(C, (r + 3.0) / 2.0, 96));
            p.w = 0.62;
        }
    });
    one(&plan, &mesh)
}

#[test]
fn c6_bores_with_a_bumpy_outside_and_with_a_short_band() {
    let bumpy = |i: usize| {
        if (i / 2).is_multiple_of(2) {
            3.74
        } else {
            3.86
        }
    };
    let r = bore(33, 0.18, bumpy, |_| true);
    assert_eq!(
        kinds(&r),
        [(FitKind::Wall, Severity::Problem)],
        "{}",
        r.text()
    );
    assert!(
        r.findings[0]
            .opening
            .as_ref()
            .unwrap()
            .contains("round hole")
    );

    let r = bore(91, 0.22, bumpy, |i| (40..45).contains(&i));
    assert_eq!(
        kinds(&r),
        [(FitKind::ShortBand, Severity::Caution)],
        "{}",
        r.text()
    );

    let r = bore(33, 0.18, |_| 3.8, |i| (8..13).contains(&i));
    assert_eq!(
        kinds(&r),
        [(FitKind::ShortBand, Severity::Caution)],
        "{}",
        r.text()
    );
    assert_eq!(r.exit_code(), 0);
    quiet(&bore(33, 0.18, |_| 3.8, |_| false));
}

/// A 14 mm block with a 4 mm hole whose lines leave `less` mm less than drawn.
fn holed(less: f64, settings: &Settings) -> FitReport {
    let outline = centred(C, 14.0, 14.0);
    let hole = circle(C, 2.0, 48);
    let mut plan = Plan::new();
    plan.stack(15, 0.2, |p, _| {
        p.solid(&outline, &[grow(&hole, -less / 2.0)], 2);
    });
    let mesh = Mesh::prism(&outline, &[hole], 0.0, 3.0);
    run(&plan, &[vec![mesh.body(0, 1)]], settings)
}

#[test]
fn c7_holes_narrower_by_a_tenth_and_more_and_a_closed_slit() {
    let plain = Settings::default();
    quiet(&holed(0.0, &plain));
    quiet(&holed(0.06, &plain));
    for (less, severity) in [
        (0.10, Severity::Caution),
        (0.15, Severity::Problem),
        (0.40, Severity::Problem),
    ] {
        let r = holed(less, &plain);
        assert_eq!(
            kinds(&r),
            [(FitKind::Narrowed, severity)],
            "{less}: {}",
            r.text()
        );
        assert!((r.findings[0].measured - less).abs() < 0.01);
        assert!(r.findings[0].message.contains("4.0 mm round hole"));
        assert!(r.not_checked.is_empty(), "{}", r.text());
    }
    let set = Settings {
        hole_compensation: -0.2,
        ..Settings::default()
    };
    assert!(
        holed(0.4, &set).findings[0]
            .fix
            .contains("compensation is -0.20 mm")
    );

    let outline = centred(C, 14.0, 14.0);
    let slit = centred(C, 6.0, 0.07);
    let mut plan = Plan::new();
    plan.stack(15, 0.2, |p, _| {
        p.solid(&outline, &[], 2);
    });
    let r = one(&plan, &Mesh::prism(&outline, &[slit], 0.0, 3.0));
    assert_eq!(
        kinds(&r),
        [(FitKind::Hairline, Severity::Caution)],
        "{}",
        r.text()
    );
}

/// A part with 5 rings of brim along `edge`, drawn where `keep` says so.
fn brimmed(outline: &[P], holes: &[Vec<P>], brim: &[Vec<P>]) -> FitReport {
    let mut plan = Plan::new();
    plan.stack(20, 0.2, |p, i| {
        p.solid(outline, holes, 2);
        if i == 0 {
            p.label(LineKind::Brim);
            for run in brim {
                p.run(run);
            }
        }
    });
    one(&plan, &Mesh::prism(outline, holes, 0.0, 4.0))
}

#[test]
fn c8_brim_in_a_cavity_and_in_open_slots_but_not_around_a_corner() {
    let outline = centred(C, 24.0, 24.0);
    let cavity = centred(C, 16.0, 16.0);
    let mut rings: Vec<Vec<P>> = (0..4)
        .map(|k| grow(&cavity, -0.5 - 0.6 * k as f64))
        .collect();
    rings.iter_mut().for_each(|r| r.push(r[0]));
    let r = brimmed(&outline, &[cavity], &rings);
    assert_eq!(
        kinds(&r),
        [(FitKind::Closed, Severity::Problem)],
        "{}",
        r.text()
    );
    assert_eq!(r.findings[0].code, FitCode::BrimInOpening);
    assert!(
        r.findings[0].message.contains("16 mm square socket"),
        "{}",
        r.text()
    );

    for (gap, name) in [(5.0, " 5.0 mm gap"), (10.0, " 10 mm gap")] {
        // A U with its slot open at the top. The brim runs down into the slot.
        let (x0, x1) = (100.0, 100.0 + gap);
        let u = vec![
            [x0 - 4.0, 100.0],
            [x1 + 4.0, 100.0],
            [x1 + 4.0, 116.0],
            [x1, 116.0],
            [x1, 104.0],
            [x0, 104.0],
            [x0, 116.0],
            [x0 - 4.0, 116.0],
        ];
        let lines: Vec<Vec<P>> = (0..3)
            .map(|k| x0 + 0.5 + 0.6 * k as f64)
            .map(|x| vec![[x, 105.0], [x, 115.0]])
            .collect();
        let r = brimmed(&u, &[], &lines);
        assert_eq!(
            kinds(&r),
            [(FitKind::SideOpen, Severity::Caution)],
            "{}",
            r.text()
        );
        assert!(r.findings[0].message.contains(name), "{}", r.text());
        assert_eq!(r.exit_code(), 0);
    }

    let ell = vec![
        [100.0, 100.0],
        [120.0, 100.0],
        [120.0, 104.0],
        [104.0, 104.0],
        [104.0, 120.0],
        [100.0, 120.0],
    ];
    let lines: Vec<Vec<P>> = (0..4)
        .map(|k| 104.5 + 0.6 * k as f64)
        .map(|d| vec![[d, 120.0], [d, d], [120.0, d]])
        .collect();
    quiet(&brimmed(&ell, &[], &lines));
}

/// A block of head 1 and a block of head 2, and a dot on the first one that is head 2's.
fn dotted(dot_head: u8) -> FitReport {
    let (a, b) = (
        rect(100.0, 100.0, 110.0, 110.0),
        rect(120.0, 100.0, 130.0, 110.0),
    );
    let dot = circle([105.0, 105.0], 0.15, 16);
    let mut plan = Plan::new();
    plan.stack(12, 0.2, |p, i| {
        if i < 10 {
            p.head(1).solid(&a, &[], 2).head(2).solid(&b, &[], 2);
        } else {
            p.head(dot_head).label(LineKind::Outer);
            p.w = 0.3;
            p.run(&[[104.95, 105.0], [105.05, 105.0]]);
            p.w = 0.62;
        }
    });
    let settings = Settings {
        colours: vec!["#FFFFFF".to_owned(), "#000000".to_owned()],
        ..Settings::default()
    };
    let items = [
        vec![
            Mesh::prism(&a, &[], 0.0, 2.0).body(0, 1),
            Mesh::prism(&dot, &[], 2.0, 2.4).body(0, 2),
        ],
        vec![Mesh::prism(&b, &[], 0.0, 2.0).body(1, 2)],
    ];
    run(&plan, &items, &settings)
}

#[test]
fn c10_an_eye_dot_on_the_wrong_head_is_named_with_both_heads() {
    quiet(&dotted(2));
    let r = dotted(1);
    assert_eq!(
        kinds(&r),
        [(FitKind::Colour, Severity::Problem)],
        "{}",
        r.text()
    );
    let message = &r.findings[0].message;
    assert!(message.starts_with("The black detail"), "{message}");
    assert!(
        message.contains("by head 2, but head 1 prints it."),
        "{message}"
    );
}

/// A sliced archive with one plate.
fn archive(things: &[Thing], plan: &Plan) -> Vec<u8> {
    let settings = serde_json::json!({
        "wall_generator": "classic",
        "filament_flow_ratio": ["0.95", "0.95", "0.95", "0.95"],
        "filament_diameter": ["1.75", "1.75", "1.75", "1.75"],
        "filament_colour": ["#FFFFFF", "#FF7F1A", "#000000", "#00FF00"],
        "nozzle_diameter": ["0.6", "0.6", "0.6", "0.6"],
    });
    pack(&sliced(
        project(things, 1, settings, true),
        &[(1, plan.gcode())],
    ))
}

fn solid_block(count: usize) -> (Mesh, Plan) {
    let outline = rect(100.0, 100.0, 112.0, 112.0);
    let mut plan = Plan::new();
    plan.stack(count, 0.2, |p, _| {
        p.solid(&outline, &[], 2);
    });
    (Mesh::prism(&outline, &[], 0.0, count as f64 * 0.2), plan)
}

#[test]
fn c9_a_brushed_patch_on_a_slice_with_one_head_is_a_problem() {
    let (block, plan) = solid_block(10);
    // Three of the four pieces of each top face are for head 2.
    let brushed = block.clone().painted("08883", |_, n| n[2] > 0.9);
    let file = archive(&[thing("Sign", 1, brushed, 1)], &plan);
    let r = check_fit(&file, &FitOptions::default()).unwrap();
    assert_eq!(r.exit_code(), 1, "{}", r.text());
    assert!(r.findings.iter().all(|f| f.kind == FitKind::Colour));
    let message = &r.findings[0].message;
    assert!(message.contains("orange") && message.contains("by head 2, but head 1"));
    assert!(
        message.ends_with("Head 2 prints nothing on this plate."),
        "{message}"
    );

    let plain = archive(&[thing("Sign", 1, block, 1)], &plan);
    quiet(&check_fit(&plain, &FitOptions::default()).unwrap());
}

#[test]
fn c11_everything_that_was_skipped_is_named() {
    let (block, plan) = solid_block(10);
    let with = |subtype: &'static str| {
        let mut part = thing("Case", 1, block.clone(), 1);
        part.volumes.push(Volume {
            mesh: Mesh::block([104.0, 104.0, 1.0], [106.0, 106.0, 9.0]),
            subtype,
            head: 2,
        });
        check_fit(&archive(&[part], &plan), &FitOptions::default()).unwrap()
    };
    let cut = with("negative_part");
    assert!(
        cut.not_checked.iter().any(|n| n.what.contains("Case")),
        "{}",
        cut.text()
    );
    assert_eq!(cut.exit_code(), 2);
    let modified = with("modifier_part");
    assert!(
        modified
            .not_checked
            .iter()
            .any(|n| n.what.contains("modifier")),
        "{}",
        modified.text()
    );

    // Support that stands in a round hole.
    let outline = centred(C, 14.0, 14.0);
    let hole = circle(C, 4.0, 48);
    let mut plan = Plan::new();
    plan.stack(10, 0.2, |p, _| {
        p.solid(&outline, std::slice::from_ref(&hole), 2)
            .label(LineKind::Support);
        for k in 0..4 {
            let x = C[0] - 1.5 + f64::from(k);
            p.run(&[[x, C[1] - 2.0], [x, C[1] + 2.0]]);
        }
    });
    let r = one(&plan, &Mesh::prism(&outline, &[hole], 0.0, 2.0));
    assert!(r.findings.is_empty(), "{}", r.text());
    assert_eq!(
        r.not_checked[0].what,
        "Support inside the 8.0 mm round hole"
    );

    // Two parts 0.3 mm apart whose lines close half of that.
    let (a, b) = (
        rect(100.0, 100.0, 110.0, 110.0),
        rect(110.3, 100.0, 120.3, 110.0),
    );
    let mut plan = Plan::new();
    plan.stack(10, 0.2, |p, _| {
        p.solid(&grow(&a, 0.15), &[], 2).solid(&b, &[], 2);
    });
    let items = [
        vec![Mesh::prism(&a, &[], 0.0, 2.0).body(0, 1)],
        vec![Mesh::prism(&b, &[], 0.0, 2.0).body(1, 1)],
    ];
    let r = run(&plan, &items, &Settings::default());
    assert!(r.findings.is_empty(), "{}", r.text());
    assert!(
        r.not_checked
            .iter()
            .any(|n| n.what == "The gap between Part 1 and Part 2"),
        "{}",
        r.text()
    );
}

#[test]
fn two_parts_that_touch_are_named() {
    let (a, b) = (
        rect(100.0, 100.0, 110.0, 110.0),
        rect(110.0, 100.0, 120.0, 110.0),
    );
    let mut plan = Plan::new();
    plan.stack(10, 0.2, |p, _| {
        p.solid(&a, &[], 2).solid(&b, &[], 2);
    });
    let items = [
        vec![Mesh::prism(&a, &[], 0.0, 2.0).body(0, 1)],
        vec![Mesh::prism(&b, &[], 0.0, 2.0).body(1, 1)],
    ];
    let r = run(&plan, &items, &Settings::default());
    assert!(r.findings.is_empty(), "{}", r.text());
    assert_eq!(r.not_checked[0].what, "The gap between Part 1 and Part 2");
}

#[test]
fn c12_the_known_socket_is_found_without_its_model() {
    let mut plan = Plan::new();
    plan.stack(20, 0.2, |p, _| {
        p.walls(&post(), &[socket()], 1);
    });
    let settings = Settings::default();
    let r = super::super::check(&settings, &mut plan.paths(), None, None).unwrap();
    assert!(!r.findings.is_empty(), "{}", r.text());
    assert!(
        r.findings
            .iter()
            .all(|f| (f.kind, f.severity) == (FitKind::Wall, Severity::Problem))
    );
    assert!((1.4..1.7).contains(&r.findings[0].measured), "{}", r.text());

    // A slot between two walls of one line each is no wall.
    let mut plan = Plan::new();
    let frame = centred(C, 20.0, 20.0);
    let slot = centred(C, 10.0, 1.0);
    plan.stack(20, 0.2, |p, _| {
        p.solid(&frame, std::slice::from_ref(&slot), 2);
    });
    let r = super::super::check(&settings, &mut plan.paths(), None, None).unwrap();
    assert!(r.findings.is_empty(), "{}", r.text());
    assert_eq!(r.exit_code(), 2);
}
