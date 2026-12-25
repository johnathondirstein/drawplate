#![forbid(unsafe_code)]

//! Tests for what `mod.rs` does itself: windows, refusals, order and exit codes.

use super::testkit::{Mesh, Plan, pack, project, rect, sliced, thing};
use super::types::{Found, Item};
use super::*;
use std::{cell::RefCell, rc::Rc};

/// Notes everything it is shown, to compare with what should have been shown.
struct Recorder {
    seen: Rc<RefCell<Vec<usize>>>,
}

impl Rule for Recorder {
    fn layer(&mut self, at: &LayerView<'_>) {
        let layers = &at.job.paths.layers;
        let i = at.index;
        assert_eq!(at.layer, &layers[i]);
        assert_eq!(at.window.layers(), window(layers, i));
        // `unsound` carries the layer number here, to tell the slices apart.
        assert_eq!(at.slice.unsound, [i as u16]);
        assert_eq!(at.slice.chains.len(), 1);
        for k in at.window.layers() {
            let slice = at.window.get(k).unwrap();
            assert_eq!(slice.unsound, [k as u16]);
            assert_eq!(slice.chains.len(), usize::from(k >= i));
        }
        assert!(at.window.get(at.window.layers().end).is_none());
        let x = |lines: &[super::types::Line]| lines[0].a[0];
        assert_eq!(x(at.lines.lines), i as f32);
        assert_eq!(
            at.below.map(|l| x(l.lines)),
            i.checked_sub(1).map(|k| k as f32)
        );
        assert!(at.paint.iter().all(|s| s.layer as usize == i));
        assert_eq!(at.paint.len(), if i % 2 == 1 { 3 } else { 0 });
        self.seen.borrow_mut().push(i);
    }

    fn finish(self: Box<Self>, _: &Job<'_>, _: &mut Out) {}
}

fn slices(count: usize) -> impl Iterator<Item = Slice> {
    (0..count).map(|i| Slice {
        unsound: vec![i as u16],
        chains: vec![super::types::Chain {
            item: 0,
            samples: 0..0,
            area: 1.0,
            closed: true,
            track: None,
        }],
        ..Slice::default()
    })
}

#[test]
fn every_rule_sees_every_layer_once_with_its_neighbours() {
    for (count, h) in [(1, 0.2), (2, 0.2), (90, 0.2), (150, 0.04)] {
        let mut plan = Plan::new();
        plan.stack(count, h, |p, i| {
            p.label(LineKind::Outer)
                .run(&[[i as f64, 0.0], [i as f64, 5.0]]);
        });
        let paths = plan.paths();
        let paint: Vec<PaintSample> = (0..count)
            .filter(|i| i % 2 == 1)
            .flat_map(|i| [i; 3])
            .map(|i| PaintSample {
                p: [0.0; 3],
                layer: i as u32,
                patch: 0,
                head: 1,
                area: 0.04,
            })
            .collect();
        let settings = Settings::default();
        let job = Job {
            paths: &paths,
            settings: &settings,
            items: &[],
            tracks: &[],
            patches: &[],
        };
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut rules: Vec<Box<dyn Rule>> = vec![Box::new(Recorder { seen: seen.clone() })];
        run_rules(&mut slices(count), &job, &paint, &mut rules).unwrap();
        assert_eq!(*seen.borrow(), (0..count).collect::<Vec<_>>());
        if count > 1 {
            assert!(run_rules(&mut slices(count - 1), &job, &paint, &mut rules).is_err());
        }
    }
}

#[test]
fn the_window_reaches_six_millimetres_and_never_more_than_65_layers() {
    let layers = |tops: &[f64]| -> Vec<Layer> {
        tops.iter()
            .map(|&top| Layer {
                top,
                h: 0.2,
                lines: 0..0,
                support: 0..0,
            })
            .collect()
    };
    let even: Vec<f64> = (1..=100).map(|i| f64::from(i) * 0.25).collect();
    assert_eq!(window(&layers(&even), 0), 0..25);
    assert_eq!(window(&layers(&even), 50), 26..75);
    assert_eq!(window(&layers(&even), 99), 75..100);
    let thin: Vec<f64> = (1..=100).map(|i| f64::from(i) * 0.05).collect();
    assert_eq!(window(&layers(&thin), 50), 18..83);
    // Two parts with layers of their own: the tops are uneven.
    assert_eq!(window(&layers(&[0.2, 0.3, 6.3, 6.4, 20.0]), 1), 0..3);
}

fn line_up(item: u16, shift: f64) -> LineUp {
    LineUp {
        item,
        shift: [shift, 0.0],
        error: 0.01,
        share: 0.9,
        ..LineUp::default()
    }
}

fn plate(items: usize) -> Model {
    Model {
        items: (1..=items)
            .map(|i| Item {
                name: format!("Part {i}"),
                cut: false,
            })
            .collect(),
        ..Model::default()
    }
}

#[test]
fn a_line_up_that_is_not_a_number_never_agrees() {
    assert!(line_up(0, 0.02).agrees().is_ok());
    assert!(
        line_up(0, 0.03)
            .agrees()
            .unwrap_err()
            .contains("0.03 mm apart")
    );
    for broken in [
        LineUp {
            error: 0.031,
            ..line_up(0, 0.0)
        },
        LineUp {
            share: 0.49,
            ..line_up(0, 0.0)
        },
        LineUp {
            share: f64::NAN,
            ..line_up(0, 0.0)
        },
        line_up(0, f64::NAN),
    ] {
        let why = broken.agrees().unwrap_err();
        assert!(!why.contains("mm apart") && !why.contains("NaN"), "{why}");
    }
}

#[test]
fn one_part_that_does_not_match_leaves_the_others_and_half_of_them_stops_the_plate() {
    let mut notes = Vec::new();
    let good = |i| line_up(i, 0.001);
    let items = item_states(
        &plate(3),
        vec![good(2), line_up(1, 0.15), good(0)],
        &mut notes,
    );
    let checked: Vec<bool> = items.iter().map(|i| i.checked).collect();
    assert_eq!(checked, [true, false, true]);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].what, "Everything on Part 2");
    assert!(notes[0].why.contains("0.15 mm apart"));

    notes.clear();
    let items = item_states(&plate(2), vec![good(0), line_up(1, 0.15)], &mut notes);
    assert!(items.iter().all(|i| !i.checked));
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].what, "Everything on this plate");

    // A part without a single cut says nothing about the project being the wrong one.
    notes.clear();
    let items = item_states(&plate(2), vec![good(0)], &mut notes);
    assert!(items[0].checked && !items[1].checked);
    assert_eq!(notes[0].what, "Everything on Part 2");

    notes.clear();
    let own = LineUp {
        skipped: Some([1.0, 3.0]),
        ..good(1)
    };
    let items = item_states(&plate(2), vec![good(0), own], &mut notes);
    assert!(items[0].checked && !items[1].checked);
    assert!(notes[0].why.contains("from 1.0 to 3.0 mm up"));

    notes.clear();
    assert!(item_states(&plate(0), Vec::new(), &mut notes).is_empty());
    assert_eq!(notes.len(), 1);
}

#[test]
fn colour_is_only_skipped_when_model_and_paths_both_have_one() {
    let one = |head: u8| {
        let mut plan = Plan::new();
        plan.stack(1, 0.2, |p, _| {
            p.head(head).walls(&rect(0.0, 0.0, 9.0, 9.0), &[], 1);
        });
        plan.paths()
    };
    let block = Mesh::block([0.0; 3], [9.0; 3]);
    let model = |mesh: &Mesh| Model {
        bodies: vec![mesh.body(0, 1)],
        ..Model::default()
    };
    assert!(one_colour(&model(&block), &one(1)));
    let top = |paint| block.clone().painted(paint, |_, n| n[2] > 0.9);
    // The paint asks for a second head that never prints. That must be looked at.
    assert!(!one_colour(&model(&top("8")), &one(1)));
    assert!(!one_colour(&model(&top("8421")), &one(1)));
    assert!(one_colour(&model(&top("4")), &one(1)));
    // One head each, but not the same one: the whole part has the wrong color.
    assert!(!one_colour(&model(&block), &one(2)));
    let mut unsaid = one(1);
    unsaid.lines.iter_mut().for_each(|l| l.head = 0);
    assert!(one_colour(&model(&block), &unsaid));
    let mut two = one(1);
    two.lines[0].head = 2;
    assert!(!one_colour(&model(&block), &two));
}

fn finding(code: FitCode, kind: FitKind, severity: Severity, measured: f64, x: f64) -> Found {
    Found {
        track: Some(7),
        item: 0,
        finding: FitFinding {
            code,
            kind,
            severity,
            x_mm: x,
            y_mm: 0.0,
            z_from_mm: 0.0,
            z_to_mm: 1.0,
            head: Some(1),
            measured,
            limit: 1.0,
            unit: Unit::Ratio,
            places: 1,
            opening: None,
            message: String::new(),
            fix: String::new(),
        },
    }
}

fn verdict_of(out: Out) -> (FitReport, u8) {
    let report = report(
        &Settings::default(),
        &Plan::new().paths(),
        FitMode::Model,
        Some(1),
        out,
    );
    let code = report.exit_code();
    (report, code)
}

#[test]
fn the_exit_code_follows_the_worst_thing_in_the_report() {
    use FitCheckVerdict as V;
    let note = || vec![NotChecked::new("a", "b")];
    let wall = |severity| {
        vec![finding(
            FitCode::ThinWallOverfilled,
            FitKind::Wall,
            severity,
            1.3,
            0.0,
        )]
    };
    for (findings, not_checked, verdict, code) in [
        (vec![], vec![], V::Clear, 0),
        (wall(Severity::Caution), vec![], V::Caution, 0),
        (wall(Severity::Caution), note(), V::NotChecked, 2),
        (vec![], note(), V::NotChecked, 2),
        (wall(Severity::Problem), note(), V::Problem, 1),
        (wall(Severity::Problem), vec![], V::Problem, 1),
    ] {
        let out = Out {
            findings,
            not_checked,
            skipped_small: note(),
        };
        let (report, exit) = verdict_of(out);
        assert_eq!((report.verdict, exit), (verdict, code));
        assert_eq!(report.scope.len(), 4);
    }
}

#[test]
fn findings_come_worst_first_and_equal_notes_are_joined() {
    use {FitCode::*, FitKind::*, Severity::*};
    let mut out = Out {
        findings: vec![
            finding(ThinWallOverfilled, Wall, Caution, 9.0, 1.0),
            finding(DetailLost, Shape, Problem, 0.8, 2.0),
            finding(DetailLost, Shape, Problem, 0.2, 3.0),
            finding(ThinWallOverfilled, Wall, Problem, 1.3, 4.0),
            finding(ThinWallOverfilled, Wall, Problem, 1.6, 5.0),
        ],
        ..Out::default()
    };
    assert!(out.has_problem(7) && !out.has_problem(1));
    out.not_checked = vec![
        NotChecked::new("a", "b").at(2, [1.0, 2.0, 3.0]),
        NotChecked::new("a", "c"),
        NotChecked::new("a", "b").at(3, [4.0, 5.0, 6.0]),
    ];
    let (report, _) = verdict_of(out);
    let order: Vec<f64> = report.findings.iter().map(|f| f.x_mm).collect();
    assert_eq!(order, [5.0, 4.0, 3.0, 2.0, 1.0]);
    assert_eq!(report.not_checked.len(), 2);
    assert_eq!(report.not_checked[0].count, 5);
    assert_eq!(report.not_checked[0].x_mm, Some(1.0));
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["findings"][0]["code"], "THIN_WALL_OVERFILLED");
    assert_eq!(json["findings"][0]["zFromMm"], 0.0);
    assert_eq!(json["verdict"], "problem");
    assert_eq!(json["mode"], "model");
}

#[test]
fn a_plate_that_cannot_be_compared_is_refused_with_a_reason() {
    let paths = {
        let mut plan = Plan::new();
        plan.stack(1, 0.2, |p, _| {
            p.walls(&rect(0.0, 0.0, 9.0, 9.0), &[], 1);
        });
        plan.paths()
    };
    let with = |spiral, raft_layers| Settings {
        spiral,
        raft_layers,
        ..Settings::default()
    };
    assert!(refusal(&with(false, 0), &paths).is_none());
    for (settings, word) in [(with(true, 0), "spiral"), (with(false, 2), "raft")] {
        let report = check(&settings, &mut paths.clone(), Some(&[]), Some(1)).unwrap();
        assert_eq!(report.exit_code(), 2);
        assert!(report.not_checked[0].why.contains(word));
    }
    let empty = check(&with(false, 0), &mut Paths::default(), None, None).unwrap();
    assert_eq!((empty.exit_code(), empty.mode), (2, FitMode::PathsOnly));
}

#[test]
fn several_plates_without_a_number_are_never_checked_as_one() {
    let block = Mesh::block([10.0, 10.0, 0.0], [20.0, 20.0, 5.0]);
    let things = [thing("One", 1, block.clone(), 1), thing("Two", 2, block, 1)];
    let files = project(&things, 2, serde_json::json!({}), true);
    let project = pack(&files);
    let gcode = Plan::new().gcode();
    let archive = pack(&sliced(files, &[(1, gcode.clone()), (2, gcode.clone())]));
    let err = check_fit(&archive, &FitOptions::default()).unwrap_err();
    assert!(err.contains("Nothing was checked"), "{err}");
    let options = FitOptions {
        project: Some(&project),
        plate: None,
    };
    let err = check_fit(gcode.as_bytes(), &options).unwrap_err();
    assert!(err.contains("The project holds 2 plates"), "{err}");
}

#[test]
fn a_flow_setting_with_one_value_stands_for_every_head() {
    let settings = Settings {
        flow_ratio: vec![0.95],
        filament_diameter: vec![1.75, 1.75, 2.85],
        ..Settings::default()
    };
    assert_eq!([settings.flow(1), settings.flow(4)], [0.95, 0.95]);
    assert_eq!([settings.diameter(3), settings.diameter(4)], [2.85, 1.75]);
    assert_eq!(Settings::default().flow(2), 1.0);
}
