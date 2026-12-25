#![forbid(unsafe_code)]

//! Lane A, tests A1 to A10 of the spec, and the rest of what the readers promise.

use super::model::plate_bodies as load;
use super::paths::{read_paths, read_paths_capped};
use super::settings::{MAX_LINE_BYTES, read_settings};
use super::testkit::Plan;
use super::types::{LineKind, Model, NotChecked, Paths, Settings, SettingsSource};
use std::f64::consts::{PI, TAU};

/// Lane A's model and paint tests (A6 to A9).
mod model_and_paint;

fn settings() -> Settings {
    Settings {
        flow_ratio: vec![0.95; 4],
        filament_diameter: vec![1.75; 4],
        ..Settings::default()
    }
}

fn read(gcode: &str) -> Paths {
    read_paths(gcode.as_bytes(), &settings()).unwrap()
}

fn near(a: impl Into<f64>, b: f64, tolerance: f64) {
    let a = a.into();
    assert!((a - b).abs() <= tolerance, "{a} is not {b}");
}

fn kinds(paths: &Paths, layer: usize) -> Vec<LineKind> {
    paths.lines[paths.layers[layer].lines.clone()]
        .iter()
        .map(|l| l.kind)
        .collect()
}

fn plate_bodies(bytes: &[u8], plate: u32) -> Model {
    load(bytes, plate).unwrap()
}

fn low(body: &super::types::Body) -> [f64; 3] {
    body.verts.iter().fold([f64::MAX; 3], |m, v| {
        std::array::from_fn(|k| m[k].min(v[k]))
    })
}

fn says(notes: &[NotChecked], needle: &str) -> bool {
    notes
        .iter()
        .any(|n| n.what.contains(needle) || n.why.contains(needle))
}

// --- A1 ---------------------------------------------------------------------------------------

#[test]
fn a1_width_and_amount_come_from_e() {
    let gap = |h: f64| h * (1.0 - PI / 4.0);
    for relative in [true, false] {
        for m221 in [None, Some(95.0)] {
            let mut plan = Plan::new();
            plan.relative_e = relative;
            plan.layer(0.2, 0.2);
            if let Some(percent) = m221 {
                plan.raw(&format!("M221 S{percent}"));
            }
            plan.label(LineKind::Outer)
                .run(&[[10.0, 10.0], [20.0, 10.0], [20.0, 17.0]])
                .head(3)
                .label(LineKind::Inner)
                .run(&[[10.0, 30.0], [30.0, 30.0]]);
            let got = read(&plan.gcode());
            let v = plan.block_width(plan.w) * m221.map_or(1.0, |p| p / 100.0);
            assert_eq!(got.lines.len(), 3, "relative {relative}");
            for line in &got.lines {
                near(line.v, v, 2e-3);
                near(line.w, v + gap(0.2), 2e-3);
            }
            assert_eq!([got.lines[0].head, got.lines[2].head], [1, 3]);
            assert_eq!(got.lines[2].kind, LineKind::Inner);
            assert_eq!(got.lines[2].a, [10.0, 30.0]);
            near(got.lw, f64::from(plan.w as f32), 1e-6);
        }
    }
}

#[test]
fn a1_flow_is_divided_out_per_head_and_short_moves_use_the_labelled_width() {
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Outer)
        .run(&[[10.0, 10.0], [20.0, 10.0]])
        .head(2)
        .label(LineKind::Outer)
        .run(&[[10.0, 20.0], [20.0, 20.0]])
        // Too short for its E to mean anything.
        .raw("G1 X50 Y50")
        .raw("G1 X50.1 Y50 E0.09");
    let mut own = settings();
    own.flow_ratio = vec![0.95, 1.0];
    let got = read_paths(plan.gcode().as_bytes(), &own).unwrap();
    near(got.lines[0].v, plan.block_width(plan.w), 1e-3);
    near(got.lines[1].v, plan.block_width(plan.w) * 0.95, 1e-3);
    near(got.lines[2].w, plan.w, 1e-6);
    near(got.lines[2].v, plan.block_width(plan.w), 1e-6);
}

// --- A2 ---------------------------------------------------------------------------------------

#[test]
fn a2_brim_labels_do_not_leak_into_the_next_layer_or_head() {
    use LineKind::{Outer, Unknown};
    let row = |y: f64| [[10.0, y], [20.0, y]];
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Brim)
        .run(&row(1.0))
        .layer(0.4, 0.2)
        .run(&row(2.0))
        .label(Outer)
        .run(&row(3.0))
        .layer(0.6, 0.2)
        .run(&row(4.0))
        .head(2)
        .run(&row(5.0))
        .layer(0.8, 0.2)
        .raw(";TYPE:Skirt")
        .run(&row(6.0))
        .layer(1.0, 0.2)
        .run(&row(7.0))
        // The same head again is no change.
        .head(2)
        .label(Outer)
        .run(&row(8.0))
        .head(2)
        .run(&row(9.0));
    let got = read(&plan.gcode());
    // The first layer holds brim only, so it is no part layer.
    // The layer with a skirt only is no part layer either.
    assert_eq!(got.layers.len(), 3);
    assert_eq!(kinds(&got, 0), [Unknown, Outer]);
    assert_eq!(kinds(&got, 1), [Outer, Unknown]);
    // The skirt label does not reach the layer above it.
    assert_eq!(kinds(&got, 2), [Unknown, Outer, Outer]);
    assert_eq!(got.brim.len(), 1);
}

#[test]
fn a2_towers_skirts_and_ironing_are_not_part_plastic() {
    let row = |y: f64| [[10.0, y], [20.0, y]];
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2).label(LineKind::Outer).run(&row(1.0));
    for label in ["Custom", "Prime tower", "Wipe tower", "Skirt", "Ironing"] {
        plan.raw(&format!(";TYPE:{label}")).run(&row(2.0));
    }
    plan.label(LineKind::Fill)
        .raw("; WIPE_TOWER_START")
        .run(&row(3.0))
        .raw("; WIPE_TOWER_END")
        .run(&row(4.0));
    let got = read(&plan.gcode());
    assert_eq!(kinds(&got, 0), [LineKind::Outer, LineKind::Fill]);
    assert!(got.brim.is_empty() && got.support.is_empty());
}

// --- A3 ---------------------------------------------------------------------------------------

#[test]
fn a3_support_with_its_own_layer_heights_makes_no_part_layers() {
    let row = |y: f64| [[10.0, y], [20.0, y]];
    let mut plan = Plan::new();
    for (top, kind, y) in [
        (0.2, LineKind::Outer, 1.0),
        (0.3, LineKind::Support, 2.0),
        (0.4, LineKind::Outer, 3.0),
        (0.5, LineKind::Support, 4.0),
        (0.6, LineKind::Outer, 5.0),
        (0.9, LineKind::Support, 6.0),
    ] {
        plan.layer(top, 0.1).label(kind).run(&row(y));
    }
    let got = read(&plan.gcode());
    let tops: Vec<f64> = got.layers.iter().map(|l| l.top).collect();
    assert_eq!(tops, [0.2, 0.4, 0.6]);
    let held: Vec<Vec<f32>> = got
        .layers
        .iter()
        .map(|l| {
            got.support[l.support.clone()]
                .iter()
                .map(|s| s.a[1])
                .collect()
        })
        .collect();
    assert_eq!(held, [vec![], vec![2.0], vec![4.0]]);
    assert_eq!(got.layers, plan.paths().layers);
}

#[test]
fn a3_print_by_object_merges_equal_tops_into_rising_layers() {
    let mut plan = Plan::new();
    for y in [1.0, 40.0] {
        for i in 0..3 {
            plan.layer(f64::from(i + 1) * 0.2, 0.2)
                .label(LineKind::Outer)
                .run(&[[10.0, y + f64::from(i)], [20.0, y + f64::from(i)]]);
        }
    }
    let got = read(&plan.gcode());
    assert_eq!(got.layers.len(), 3);
    for (i, layer) in got.layers.iter().enumerate() {
        near(layer.top, 0.2 * (i + 1) as f64, 1e-9);
        let ys: Vec<f32> = got.lines[layer.lines.clone()]
            .iter()
            .map(|l| l.a[1])
            .collect();
        assert_eq!(ys, [1.0 + i as f32, 40.0 + i as f32]);
    }
}

// --- A4 ---------------------------------------------------------------------------------------

#[test]
fn a4_a_bridge_height_does_not_change_the_layer() {
    let mut plan = Plan::new();
    plan.layer(0.18, 0.18)
        .label(LineKind::Outer)
        .run(&[[10.0, 10.0], [15.0, 10.0]])
        .layer(0.36, 0.18)
        .run(&[[10.0, 10.0], [15.0, 10.0]])
        .raw(";TYPE:Internal Bridge")
        .raw(";HEIGHT:0.6")
        .raw("G1 X10 Y20");
    // Far more bridge than wall, so that a median would take the wrong one.
    for i in 0..10 {
        plan.raw(&format!("G1 X{} Y20 E2", if i % 2 == 0 { 60 } else { 10 }));
    }
    let got = read(&plan.gcode());
    near(got.layers[1].h, 0.18, 1e-9);
    near(got.layers[1].cut(), 0.27, 1e-9);
    let bridge = got.lines.last().unwrap();
    let area = 2.0 * (PI / 4.0 * 1.75 * 1.75) / (50.0 * 0.95);
    near(bridge.v, area / 0.18, 1e-4);
    near(bridge.w, area / 0.6 + 0.6 * (1.0 - PI / 4.0), 1e-4);
}

#[test]
fn a4_a_layer_without_walls_takes_its_height_from_the_tops() {
    let mut plan = Plan::new();
    plan.layer(0.25, 0.25)
        .label(LineKind::Outer)
        .run(&[[10.0, 10.0], [20.0, 10.0]])
        .layer(0.43, 0.6)
        .label(LineKind::Fill)
        .run(&[[10.0, 10.0], [20.0, 10.0]]);
    let got = read(&plan.gcode());
    near(got.layers[0].h, 0.25, 1e-9);
    near(got.layers[1].h, 0.18, 1e-9);
}

// --- A5 ---------------------------------------------------------------------------------------

#[test]
fn a5_arcs_follow_the_circle_in_short_pieces() {
    let arc = |command: &str| {
        let mut plan = Plan::new();
        plan.layer(0.2, 0.2)
            .label(LineKind::Outer)
            .raw("G1 X15 Y10")
            .raw(command);
        read(&plan.gcode())
    };
    // A full turn of radius 5 about (10, 10).
    let got = arc("G2 X15 Y10 I-5 J0 E1.0");
    let mut length = 0.0;
    for (i, line) in got.lines.iter().enumerate() {
        let [a, b] = [line.a.map(f64::from), line.b.map(f64::from)];
        let piece = (b[0] - a[0]).hypot(b[1] - a[1]);
        assert!(piece <= 0.3 + 1e-6, "piece of {piece}");
        length += piece;
        for p in [a, b] {
            near((p[0] - 10.0).hypot(p[1] - 10.0), 5.0, 1e-3);
        }
        if i > 0 {
            assert_eq!(line.a, got.lines[i - 1].b);
        }
        near(
            line.v,
            1.0 * (PI / 4.0 * 1.75 * 1.75) / (TAU * 5.0 * 0.95) / 0.2,
            1e-3,
        );
    }
    near(length, TAU * 5.0, 0.01);
    assert_eq!(got.lines.last().unwrap().b, [15.0, 10.0]);
    // Half circles: clockwise goes below the centre, the other way above it.
    for (word, up) in [("G2", false), ("G3", true)] {
        let got = arc(&format!("{word} X5 Y10 I-5 J0 E0.5"));
        let side = if up { 1.0 } else { -1.0 };
        assert!(
            got.lines.iter().all(|l| side * (l.b[1] - 10.0) > -1e-3),
            "{word}"
        );
        assert!(
            got.lines.iter().any(|l| side * (l.b[1] - 10.0) > 4.99),
            "{word}"
        );
        assert_eq!(got.lines.last().unwrap().b, [5.0, 10.0]);
    }
    // A small circle must not be cut inside its outline by more than the slicer's own rounding.
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Outer)
        .raw("G1 X11 Y10")
        .raw("G3 X11 Y10 I-1 J0 E0.2");
    for line in &read(&plan.gcode()).lines {
        let mid = [0, 1].map(|k| f64::from(line.a[k] + line.b[k]) / 2.0);
        near((mid[0] - 10.0).hypot(mid[1] - 10.0), 1.0, 0.006);
    }
}

#[test]
fn a5_radius_arcs_and_unknown_starts_are_said_out_loud() {
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Outer)
        .run(&[[10.0, 10.0], [20.0, 10.0]])
        .raw("G2 X10 Y10 R6 E0.4")
        .raw("G3 X20 Y10 R6 E0.4");
    let got = read(&plan.gcode());
    assert_eq!(got.lines.len(), 1);
    assert_eq!(got.notes.len(), 1, "{:?}", got.notes);
    assert!(says(&got.notes, "radius"));
    assert_eq!(got.notes[0].count, 2);

    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Outer)
        .run(&[[10.0, 10.0], [20.0, 10.0]])
        .raw("G28")
        .raw("G1 X30 Y30 E1");
    let got = read(&plan.gcode());
    assert_eq!(got.lines.len(), 1);
    assert!(says(&got.notes, "start"), "{:?}", got.notes);
}

#[test]
fn no_labels_or_no_part_lines_stops_the_plate() {
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2).run(&[[10.0, 10.0], [20.0, 10.0]]);
    assert!(read(&plan.gcode()).stop.is_some());
    let got = read("G90\nM83\nG1 X1 Y1\nG1 X5 Y1 E1\n");
    assert!(got.stop.is_some() && got.lines.is_empty());
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Brim)
        .run(&[[10.0, 10.0], [20.0, 10.0]]);
    let got = read(&plan.gcode());
    assert!(got.layers.is_empty() && got.lw > 0.0);
}

// --- A10 --------------------------------------------------------------------------------------

#[test]
fn a10_over_the_line_cap_nothing_is_checked() {
    let row = |y: f64| [[10.0, y], [20.0, y]];
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Brim)
        .run(&row(1.0))
        .label(LineKind::Support)
        .run(&row(2.0))
        .label(LineKind::Outer)
        .run(&row(3.0))
        .run(&row(4.0))
        .run(&row(5.0));
    let gcode = plan.gcode();
    let at_cap = read_paths_capped(gcode.as_bytes(), &settings(), 5).unwrap();
    assert!(at_cap.stop.is_none());
    let over = read_paths_capped(gcode.as_bytes(), &settings(), 4).unwrap();
    let stop = over.stop.expect("a stop");
    assert!(stop.what.contains("Everything"), "{stop:?}");
    assert!(over.lines.is_empty() && over.brim.is_empty() && over.support.is_empty());
}

// --- Settings ---------------------------------------------------------------------------------

fn from(source: &SettingsSource<'_>, gcode: &str) -> Settings {
    read_settings(source, &mut gcode.as_bytes()).unwrap()
}

const FOOTER: &str = "G28\n; CONFIG_BLOCK_START\n; nozzle_diameter = 0.4,0.4\n; wall_generator = arachne\n; filament_flow_ratio = 0.98,0.97\n; filament_diameter = 1.75,1.75\n; min_bead_width = 85%\n; xy_hole_compensation = -0.1\n; xy_contour_compensation = 0.05\n; elefant_foot_compensation = 0.2\n; elefant_foot_compensation_layers = 2\n; spiral_mode = 1\n; raft_layers = 3\n; fuzzy_skin = external\n; filament_colour = #FF0000;#00FF00\n; CONFIG_BLOCK_END\n";

#[test]
fn the_footer_gives_every_setting() {
    let got = from(&SettingsSource::default(), FOOTER);
    assert_eq!(got.nozzle_mm, [0.4, 0.4]);
    assert_eq!(got.arachne, Some(true));
    assert_eq!(got.flow_ratio, [0.98, 0.97]);
    assert_eq!(got.filament_diameter, [1.75, 1.75]);
    near(got.min_bead_width_mm.unwrap(), 0.34, 1e-9);
    assert_eq!(
        (got.hole_compensation, got.contour_compensation),
        (-0.1, 0.05)
    );
    assert_eq!((got.elephant_foot, got.elephant_foot_layers), (0.2, 2));
    assert!(got.spiral && got.fuzzy_skin);
    assert_eq!(got.raft_layers, 3);
    assert_eq!(got.colours, ["#FF0000", "#00FF00"]);
    assert!(got.notes.is_empty(), "{:?}", got.notes);
}

/// ENGINE-P1-8: some slicers part every list with `;`. Read as one entry, such a list is not a
/// number, and the flow and diameter would quietly fall back to 1.00 and 1.75.
#[test]
fn number_lists_may_be_parted_with_semicolons() {
    let footer = FOOTER
        .replace("0.4,0.4", "0.4;0.6")
        .replace("0.98,0.97", "0.98;0.97; 0.95")
        .replace("1.75,1.75", "1.75;2.85,1.75");
    let got = from(&SettingsSource::default(), &footer);
    assert_eq!(got.nozzle_mm, [0.4, 0.6]);
    assert_eq!(got.flow_ratio, [0.98, 0.97, 0.95]);
    assert_eq!(got.filament_diameter, [1.75, 2.85, 1.75]);
    assert_eq!(got.colours, ["#FF0000", "#00FF00"]);
    assert!(got.notes.is_empty(), "{:?}", got.notes);
    // One string in the project settings follows the same rule.
    let source = SettingsSource {
        project: Some(r#"{"filament_flow_ratio":"0.9;0.8"}"#),
        ..SettingsSource::default()
    };
    assert_eq!(from(&source, "").flow_ratio, [0.9, 0.8]);
}

/// ENGINE-P1-9: a file without line ends is refused instead of being held in memory whole.
#[test]
fn a_line_without_an_end_is_an_error() {
    let read_both = |gcode: &[u8]| {
        let own = read_settings(&SettingsSource::default(), &mut { gcode }).map(|_| ());
        (own, read_paths(gcode, &settings()).map(|_| ()))
    };
    let mut plan = Plan::new();
    plan.layer(0.2, 0.2)
        .label(LineKind::Outer)
        .run(&[[10.0, 10.0], [20.0, 10.0]]);
    let gcode = plan.gcode();
    // The longest line that is read, with and without a line end after it, and one byte more.
    let filled = |bytes: usize| format!("{gcode};{}", "x".repeat(bytes - 1));
    for fine in [
        filled(MAX_LINE_BYTES),
        filled(MAX_LINE_BYTES - 1) + "\nG28",
        String::new(),
    ] {
        assert_eq!(read_both(fine.as_bytes()), (Ok(()), Ok(())));
    }
    for long in [
        filled(MAX_LINE_BYTES + 1),
        filled(MAX_LINE_BYTES) + "\nG28\n",
        "G1 X1 ".repeat(MAX_LINE_BYTES),
    ] {
        let (settings, paths) = read_both(long.as_bytes());
        for error in [settings.unwrap_err(), paths.unwrap_err()] {
            assert!(error.contains("more than 256 KB"), "{error}");
        }
    }
}

#[test]
fn the_archive_wins_over_the_footer() {
    let project = r##"{"nozzle_diameter":["0.6"],"wall_generator":"classic","filament_flow_ratio":["0.95","0.95"],"filament_diameter":["1.75"],"min_bead_width":"0.3","xy_hole_compensation":"0","xy_contour_compensation":"0","elefant_foot_compensation":"0.15","elefant_foot_compensation_layers":"1","spiral_mode":"0","raft_layers":"0","fuzzy_skin":"none","filament_colour":["#606068",""]}"##;
    let source = SettingsSource {
        project: Some(project),
        ..SettingsSource::default()
    };
    let got = from(&source, FOOTER);
    assert_eq!(got.nozzle_mm, [0.6]);
    assert_eq!(got.arachne, Some(false));
    assert_eq!(got.flow_ratio, [0.95, 0.95]);
    assert_eq!(got.min_bead_width_mm, Some(0.3));
    assert_eq!(got.hole_compensation, 0.0);
    assert!(!got.spiral && !got.fuzzy_skin);
    assert_eq!(got.colours, ["#606068", ""]);

    let got = from(&SettingsSource::default(), "G28\n");
    assert!(says(&got.notes, "flow"), "{:?}", got.notes);
    assert!(says(&got.notes, "diameter"), "{:?}", got.notes);
    assert_eq!(
        (got.flow(1), got.diameter(1), got.arachne),
        (1.0, 1.75, None)
    );
}

#[test]
fn an_object_on_the_plate_overrides_and_one_on_another_plate_does_not() {
    let objects = |lists: bool| {
        let instance = |id: u32| {
            if lists {
                format!(
                    r#"<model_instance><metadata key="object_id" value="{id}"/></model_instance>"#
                )
            } else {
                String::new()
            }
        };
        format!(
            r#"<config><object id="2"><metadata key="xy_hole_compensation" value="-0.2"/><part id="1"><metadata key="elefant_foot_compensation" value="0.3"/></part></object><object id="4"><metadata key="fuzzy_skin" value="all"/><metadata key="raft_layers" value="2"/><metadata key="wall_generator" value="arachne"/><metadata key="spiral_mode" value="1"/></object><plate><metadata key="plater_id" value="1"/>{}</plate><plate><metadata key="plater_id" value="2"/>{}</plate></config>"#,
            instance(2),
            instance(4)
        )
    };
    let project = r#"{"wall_generator":"classic","fuzzy_skin":"none","xy_hole_compensation":"0","elefant_foot_compensation":"0.15","raft_layers":"0","spiral_mode":"0","filament_flow_ratio":["1"],"filament_diameter":["1.75"]}"#;
    let read = |plate: u32, lists: bool| {
        let objects = objects(lists);
        from(
            &SettingsSource {
                project: Some(project),
                objects: Some(&objects),
                plate: Some(plate),
            },
            "",
        )
    };
    let first = read(1, true);
    assert_eq!(first.hole_compensation, -0.2);
    assert_eq!(first.elephant_foot, 0.3);
    assert_eq!(first.arachne, Some(false));
    assert!(!first.fuzzy_skin && !first.spiral && first.raft_layers == 0);
    let second = read(2, true);
    assert_eq!(second.hole_compensation, 0.0);
    assert!(second.fuzzy_skin && second.spiral && second.raft_layers == 2);
    assert_eq!(second.arachne, Some(true));
    // Plates that list nothing: any object may be on this one.
    let unknown = read(1, false);
    assert!(unknown.fuzzy_skin && unknown.hole_compensation == -0.2);
    assert_eq!(unknown.arachne, None);
}

// --- Hostile numbers --------------------------------------------------------------------------

#[test]
fn absurd_numbers_never_reach_the_geometry() {
    let sound = |paths: &Paths| {
        assert!(paths.lw.is_finite() && paths.lw >= 0.05, "lw {}", paths.lw);
        assert!(paths.layers.iter().all(|l| l.h >= 1e-3 && l.top <= 1e4));
        for line in &paths.lines {
            let all = [line.a[0], line.a[1], line.b[0], line.b[1], line.v, line.w];
            assert!(
                all.iter().all(|v| v.is_finite() && v.abs() <= 1e4),
                "{line:?}"
            );
        }
    };
    // Heights of next to nothing, as a line height and as a layer.
    let got = read(
        "M83\n;LAYER_CHANGE\n;Z:0.00001\nG1 X1 Y1\n;TYPE:Outer wall\nG1 X9 Y1 E1\n\
         ;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.00001\nG1 X9 Y9 E1\n",
    );
    sound(&got);
    assert_eq!(got.lines.len(), 1);
    // Two Z readings that round to the same layer never give a zero height or Inf/NaN.
    let got = read(
        "M83\n;LAYER_CHANGE\n;Z:1.00000\nG1 X1 Y1\n;TYPE:Outer wall\nG1 X9 Y1 E0.0001\n\
         ;LAYER_CHANGE\n;Z:1.00001\nG1 X9 Y9 E0.0001\n",
    );
    sound(&got);
    // Coordinates and amounts no printer has are dropped, and said so. G-code has no exponents,
    // so they are written out.
    let got = read(
        "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 X1 Y1\n;TYPE:Outer wall\n\
         G1 X9 Y1 E1\nG1 X1000000000 Y1 E1\nG1 X9 Y1 E1\nG1 X9 Y9 E1000000000000\n",
    );
    sound(&got);
    assert_eq!(got.lines.len(), 1);
    assert!(says(&got.notes, "outside"), "{:?}", got.notes);
    // A radius too large to bend: a note or a straight piece, never a hang.
    let got = read(
        "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 X1 Y1\n;TYPE:Outer wall\n\
         G1 X9 Y1 E1\nG2 X1 Y1 I100000000000000000000 J0 E1\n",
    );
    sound(&got);
    assert!(got.stop.is_some() || !got.notes.is_empty() || got.lines.len() > 1);
    // A nozzle of nothing and no widths still give a line width.
    let mut own = settings();
    own.nozzle_mm = vec![0.0];
    let got = read_paths(&b"M83\n"[..], &own).unwrap();
    sound(&got);
}
