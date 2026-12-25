#![forbid(unsafe_code)]

//! Checks the test shapes and slices themselves.

use super::testkit::*;
use super::types::LineKind;
use std::f64::consts::PI;

/// Every side is used once in each direction.
fn is_closed(mesh: &Mesh) -> bool {
    let mut sides = std::collections::BTreeMap::new();
    for t in &mesh.tris {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *sides.entry((a.min(b), a.max(b))).or_insert(0) += if a < b { 1 } else { -1 };
        }
    }
    sides.values().all(|n| *n == 0)
}

#[test]
fn meshes_are_closed_and_have_the_right_volume() {
    let post = circle([10.0, 10.0], 2.9, 48);
    let holes = [cross([10.0, 10.0], 2.1, 1.4)];
    let socket = Mesh::prism(&post, &holes, 0.0, 4.0);
    let expected = 4.0 * (area(&post) - area(&holes[0]));
    assert!(is_closed(&socket));
    assert!((socket.volume() - expected).abs() < 1e-9);
    assert!((area(&holes[0]) - (4.0 * 2.1 * 1.4 - 1.4 * 1.4)).abs() < 1e-9);

    let many: Vec<Vec<P>> = (0..9)
        .map(|i| {
            circle(
                [3.0 + 4.0 * (i % 3) as f64, 3.0 + 4.0 * (i / 3) as f64],
                1.0,
                16,
            )
        })
        .collect();
    let plate = Mesh::prism(&rect(0.0, 0.0, 14.0, 14.0), &many, 1.0, 2.0);
    assert!(is_closed(&plate));
    assert!((plate.volume() - (196.0 - 9.0 * area(&many[0]))).abs() < 1e-9);

    let cone = Mesh::cone([0.0, 0.0], [3.0, 0.0], 0.0, 8.0, 32);
    assert!(is_closed(&cone) && cone.paint.len() == cone.tris.len());
    let base = area(&circle([0.0, 0.0], 3.0, 32));
    assert!((cone.volume() - base * 8.0 / 3.0).abs() < 1e-9);

    let block = Mesh::block([0.0; 3], [1.0; 3]);
    assert!((block.clone().inside_out().volume() + 1.0).abs() < 1e-12);
    assert!(!is_closed(&block.torn(|c| c[2] > 0.99)));
}

#[test]
fn a_grown_outline_moves_every_side_by_the_same_distance() {
    let c = cross([5.0, 5.0], 2.1, 1.4);
    let wide = cross([5.0, 5.0], 2.4, 2.0);
    for (got, want) in grow(&c, 0.3).iter().zip(&wide) {
        assert!((got[0] - want[0]).abs() < 1e-12 && (got[1] - want[1]).abs() < 1e-12);
    }
}

#[test]
fn a_solid_layer_lays_as_much_plastic_as_the_model_has_room_for() {
    let outline = rect(100.0, 100.0, 120.0, 112.0);
    let holes = [circle([110.0, 106.0], 2.0, 48)];
    let mut plan = Plan::new();
    plan.stack(3, 0.2, |p, _| {
        p.solid(&outline, &holes, 2);
    });
    let paths = plan.paths();
    assert_eq!(paths.layers.len(), 3);
    assert_eq!(paths.lw, 0.62);
    let laid: f64 = paths.lines[paths.layers[1].lines.clone()]
        .iter()
        .map(|l| f64::from(l.v) * f64::from((l.b[0] - l.a[0]).hypot(l.b[1] - l.a[1])))
        .sum();
    let room = area(&outline) - area(&holes[0]);
    assert!((laid / room - 1.0).abs() < 0.03, "{laid} in {room}");
}

/// The G-code is read by the walker the other checks use, so its amounts are checked against
/// something this kit did not write.
#[test]
fn the_gcode_commands_the_plastic_the_plan_says() {
    use crate::my_u1_fit::{Step, Walker};
    for relative_e in [true, false] {
        let mut plan = Plan::new();
        plan.relative_e = relative_e;
        plan.stack(2, 0.2, |p, _| {
            p.head(2)
                .walls(&rect(100.0, 100.0, 120.0, 110.0), &[], 1)
                .label(LineKind::Support)
                .run(&[[90.0, 90.0], [95.0, 90.0]]);
        });
        let paths = plan.paths();
        assert_eq!((paths.lines.len(), paths.support.len()), (8, 2));
        assert!(paths.lines.iter().all(|l| l.head == 2));
        let laid: f64 = paths
            .lines
            .iter()
            .chain(&paths.support)
            .map(|l| f64::from(l.v) * f64::from((l.b[0] - l.a[0]).hypot(l.b[1] - l.a[1])))
            .sum::<f64>()
            * 0.2;
        let gcode = plan.gcode();
        let mut walker = Walker::default();
        let mut e = 0.0;
        for line in gcode.lines() {
            if let Step::Move(m) = walker.step(line)
                && m.deposits()
            {
                e += m.e_mm;
            }
        }
        let pushed = e * PI / 4.0 * 1.75 * 1.75 / 0.95;
        assert!((pushed / laid - 1.0).abs() < 1e-3, "{pushed} for {laid}");
        assert_eq!((walker.tool, walker.layer), (Some(1), Some(1)));
    }
}

#[test]
fn a_project_loads_with_its_plates_paint_and_purposes() {
    use crate::mesh3mf::{PartSubtype3mf, load_plate_scene};
    let block = Mesh::block([10.0, 10.0, 0.0], [20.0, 20.0, 5.0]);
    let mut cut = thing("Lid", 2, block.clone(), 3);
    cut.volumes.push(Volume {
        mesh: Mesh::block([12.0, 12.0, 0.0], [14.0, 14.0, 5.0]),
        subtype: "negative_part",
        head: 3,
    });
    let base = thing(
        "Base",
        1,
        block
            .painted("8", |_, n| n[2] > 0.9)
            .painted("8421", |_, n| n[2] < -0.9),
        1,
    );
    for listed in [true, false] {
        let files = project(
            &[base.clone(), cut.clone()],
            2,
            serde_json::json!({}),
            listed,
        );
        let bytes = pack(&sliced(files, &[(1, Plan::new().gcode())]));
        let first = load_plate_scene(&bytes, 0).unwrap();
        assert_eq!(first.item_names[&0], "Base");
        assert_eq!(first.split_paint[0].len(), 2);
        assert_eq!(
            first.scene.triangle_paint[0]
                .iter()
                .filter(|p| **p == 2)
                .count(),
            2
        );
        let second = load_plate_scene(&bytes, 1).unwrap();
        assert_eq!(second.scene.parts.len(), 2);
        assert_eq!(second.scene.parts[0].extruder, 3);
        assert_eq!(second.scene.meta[1].subtype, PartSubtype3mf::Negative);
        assert_eq!(second.scene.meta[0].plate_offset_mm, [324.0, 0.0]);
        assert_eq!(second.scene.parts[0].aabb_min, [334.0, 10.0, 0.0]);
        assert_eq!(crate::sliced::select_plate(&bytes, None).unwrap().index, 1);
    }
}
