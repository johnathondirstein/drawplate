#![forbid(unsafe_code)]

//! Lane A, the model and paint half of the input tests.

use super::super::paint::{Node, ONE, children, paint_samples, parse};
use super::super::testkit::{Mesh, Volume, centred, pack, project, thing};
use super::super::types::{Body, Layer};
use super::{load, low, near, plate_bodies, says};

// --- A6, A7 and the model ---------------------------------------------------------------------

pub(super) fn block_at(x: f64, y: f64, z: f64) -> Mesh {
    Mesh::block([x, y, z], [x + 10.0, y + 8.0, z + 2.0])
}

fn two_plates() -> Vec<(String, Vec<u8>)> {
    let things = [
        thing("First", 1, block_at(100.0, 100.0, 0.0), 1),
        thing("Second", 2, block_at(50.0, 60.0, 0.7), 3),
    ];
    project(&things, 2, serde_json::json!({}), false)
}

fn volume(body: &Body) -> f64 {
    let mesh = Mesh {
        verts: body.verts.clone(),
        tris: body.tris.clone(),
        paint: Vec::new(),
    };
    mesh.volume()
}

#[test]
fn a6_each_plate_gets_its_parts_and_offset_without_a_parts_list() {
    let bytes = pack(&two_plates());
    for (plate, name, head, at) in [
        (1, "First", 1, [100.0, 100.0, 0.0]),
        (2, "Second", 3, [50.0, 60.0, 0.0]),
    ] {
        let model = plate_bodies(&bytes, plate);
        assert_eq!(model.bodies.len(), 1);
        assert_eq!(model.items.len(), 1);
        assert_eq!(model.items[0].name, name);
        assert!(!model.items[0].cut && model.notes.is_empty());
        let body = &model.bodies[0];
        assert_eq!((body.item, body.head), (0, head));
        for (got, want) in low(body).into_iter().zip(at) {
            near(got, want, 1e-9);
        }
        near(volume(body), 160.0, 1e-6);
    }
}

#[test]
fn a7_a_missing_model_file_is_an_error() {
    let mut files = two_plates();
    files.retain(|(name, _)| name != "3D/Objects/object_2.model");
    let bytes = pack(&files);
    let error = load(&bytes, 2).unwrap_err();
    assert!(error.contains("missing"), "{error}");
    assert_eq!(plate_bodies(&bytes, 1).bodies.len(), 1);
    assert!(load(&bytes, 0).is_err());
}

#[test]
fn other_volumes_are_noted_and_never_become_bodies() {
    let extra = |subtype| Volume {
        mesh: block_at(100.0, 100.0, -5.0),
        subtype,
        head: 2,
    };
    for (subtype, cut, note) in [
        ("negative_part", true, Some("negative")),
        ("modifier_part", false, Some("modifier")),
        ("support_blocker", false, None),
        ("support_enforcer", false, None),
    ] {
        let mut one = thing("Pad", 1, block_at(100.0, 100.0, 0.0), 1);
        one.volumes.push(extra(subtype));
        let model = plate_bodies(&pack(&project(&[one], 1, serde_json::json!({}), true)), 1);
        assert_eq!(model.bodies.len(), 1, "{subtype}");
        assert_eq!(model.items[0].cut, cut, "{subtype}");
        // The shape below the pad does not decide where the pad stands.
        near(low(&model.bodies[0])[2], 0.0, 1e-9);
        match note {
            Some(word) => assert!(says(&model.notes, word), "{:?}", model.notes),
            None => assert!(model.notes.is_empty()),
        }
    }
}

/// ENGINE-P0-5: a point that no triangle uses is not part of the shape.
#[test]
fn spare_points_do_not_move_a_part_or_its_paint() {
    let block = block_at(100.0, 100.0, 0.0).painted("8", |_, n| n[2] > 0.9);
    for z in [-50.0, 80.0] {
        // One spare point before the real ones, so that every corner number shifts, and one after.
        let mut mesh = block.clone();
        mesh.verts.insert(0, [0.0, 0.0, z]);
        mesh.verts.push([200.0, 200.0, z]);
        for t in &mut mesh.tris {
            *t = t.map(|i| i + 1);
        }
        let one = thing("Pad", 1, mesh, 1);
        let model = plate_bodies(&pack(&project(&[one], 1, serde_json::json!({}), true)), 1);
        let body = &model.bodies[0];
        assert_eq!(body.verts.len(), block.verts.len());
        assert_eq!(body.tris, block.tris);
        assert_eq!(body.paint, block.body(0, 1).paint);
        for (got, want) in low(body).into_iter().zip([100.0, 100.0, 0.0]) {
            near(got, want, 1e-9);
        }
        let top = body.verts.iter().map(|v| v[2]).fold(0.0, f64::max);
        near(top, 2.0, 1e-9);
    }
}

/// ENGINE-P0-5: each item stands on the bed by itself, unless it was pushed into it.
#[test]
fn sunk_items_keep_their_height_and_the_others_are_set_down() {
    let bottoms = |bytes: &[u8]| -> Vec<f64> {
        let model = plate_bodies(bytes, 1);
        assert_eq!(model.bodies.len(), 5);
        model.bodies.iter().map(|body| low(body)[2]).collect()
    };
    let mut stacked = thing("Stacked", 1, block_at(150.0, 50.0, 0.5), 1);
    stacked.volumes.push(Volume {
        mesh: block_at(150.0, 50.0, 3.0),
        subtype: "normal_part",
        head: 2,
    });
    let things = [
        thing("Sunk", 1, block_at(50.0, 50.0, -1.25), 1),
        thing("Floating", 1, block_at(100.0, 50.0, 0.7), 1),
        // Off by a rounding error, not pushed in.
        thing("Rounded", 1, block_at(100.0, 100.0, -0.0004), 1),
        stacked,
    ];
    let mut files = project(&things, 1, serde_json::json!({}), true);
    for (got, want) in bottoms(&pack(&files))
        .into_iter()
        .zip([-1.25, 0.0, 0.0, 0.0, 2.5])
    {
        near(got, want, 1e-9);
    }
    // Without a slicer's settings this is a drawing, often centred on its origin.
    files.retain(|(name, _)| name != "Metadata/project_settings.config");
    for (got, want) in bottoms(&pack(&files))
        .into_iter()
        .zip([0.0, 0.0, 0.0, 0.0, 2.5])
    {
        near(got, want, 1e-9);
    }
}

#[test]
fn paint_below_the_bed_is_not_looked_for() {
    let body = Mesh::block([10.0, 10.0, -1.0], [16.0, 16.0, 1.0])
        .painted("8", |_, n| n[2].abs() < 0.5)
        .body(0, 1);
    let (samples, patches, _) = paint_samples(&[body], &layers(5, 0.2), 0.62);
    assert!(samples.iter().all(|s| s.p[2] >= -1e-6));
    // The top, and the upper half of the four sides. The bottom is under the bed.
    assert_eq!(patches.len(), 2, "{patches:?}");
    let area = |head: u8| {
        let mine = patches.iter().filter(|p| p.head == head);
        mine.map(|p| p.area).sum::<f64>()
    };
    near(area(1), 36.0, 1e-6);
    near(area(2), 24.0, 2.0);
}

#[test]
fn mirrored_and_inside_out_parts_face_outward_and_say_how() {
    let mirrored = |mesh: Mesh| {
        let mut one = thing("M", 1, mesh, 1);
        one.turn = [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        one
    };
    // Mirrored by the placement, x flips about the bed origin.
    let cases = [
        (thing("P", 1, block_at(30.0, 30.0, 0.0), 1), false),
        (
            thing("I", 1, block_at(30.0, 30.0, 0.0).inside_out(), 1),
            true,
        ),
        (mirrored(block_at(-40.0, 30.0, 0.0)), true),
        (mirrored(block_at(-40.0, 30.0, 0.0).inside_out()), false),
    ];
    for (one, swapped) in cases {
        let name = one.name.clone();
        let file_tris = one.volumes[0].mesh.tris.clone();
        let model = plate_bodies(&pack(&project(&[one], 1, serde_json::json!({}), true)), 1);
        let body = &model.bodies[0];
        near(volume(body), 160.0, 1e-6);
        assert_eq!(body.swapped, swapped, "{name} {body:?}");
        let [a, b, c] = body.tris[0];
        let in_file = if body.swapped { [a, c, b] } else { [a, b, c] };
        assert_eq!(in_file, file_tris[0], "{name}");
    }
}

// --- A8 ---------------------------------------------------------------------------------------

/// Nibbles in reading order, written the way files store them: last first.
fn raw(nibbles: &[u8]) -> String {
    nibbles
        .iter()
        .rev()
        .map(|&n| {
            char::from_digit(u32::from(n), 16)
                .unwrap()
                .to_ascii_uppercase()
        })
        .collect()
}

const FACE: [[u32; 3]; 3] = [[ONE, 0, 0], [0, ONE, 0], [0, 0, ONE]];

/// Share of the face, from barycentric corners.
fn share(t: [[u32; 3]; 3]) -> f64 {
    let p = t.map(|c| {
        [
            f64::from(c[1]) / f64::from(ONE),
            f64::from(c[2]) / f64::from(ONE),
        ]
    });
    ((p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0])).abs()
}

#[test]
fn a8_every_split_kind_and_side_covers_the_face_once() {
    for sides in 1..=3 {
        for special in 0..3 {
            let got = children(FACE, sides, special);
            assert_eq!(got.len(), usize::from(sides) + 1);
            near(got.iter().map(|&t| share(t)).sum::<f64>(), 1.0, 1e-9);
            assert!(got.iter().all(|&t| share(t) > 0.2));
            // A point inside one child is inside no other.
            for i in 1..20 {
                for j in 1..20 - i {
                    let p = [f64::from(i) / 20.0 + 0.001_3, f64::from(j) / 20.0 + 0.000_7];
                    let inside = got
                        .iter()
                        .filter(|t| {
                            let q = t.map(|c| {
                                [
                                    f64::from(c[1]) / f64::from(ONE),
                                    f64::from(c[2]) / f64::from(ONE),
                                ]
                            });
                            let side = |a: [f64; 2], b: [f64; 2]| {
                                (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
                            };
                            let s = [side(q[0], q[1]), side(q[1], q[2]), side(q[2], q[0])];
                            s.iter().all(|&v| v > 0.0) || s.iter().all(|&v| v < 0.0)
                        })
                        .count();
                    assert_eq!(inside, 1, "{sides} {special} {p:?}");
                }
            }
        }
    }
}

#[test]
fn a8_the_corners_follow_the_table() {
    let [a, b, c] = FACE;
    let mid = |p: [u32; 3], q: [u32; 3]| std::array::from_fn(|k| (p[k] + q[k]) / 2);
    let (ab, bc, ac) = (mid(a, b), mid(b, c), mid(a, c));
    assert_eq!(children(FACE, 1, 0), [[a, b, bc], [bc, c, a]]);
    assert_eq!(children(FACE, 2, 0), [[a, ab, ac], [ab, b, ac], [b, c, ac]]);
    assert_eq!(
        children(FACE, 3, 0),
        [[a, ab, ac], [ab, b, bc], [bc, c, ac], [ab, bc, ac]]
    );
    // The special side renames the corners.
    assert_eq!(children(FACE, 1, 1), [[b, c, ac], [ac, a, b]]);
    assert_eq!(children(FACE, 1, 2), [[c, a, ab], [ab, b, c]]);
}

#[test]
fn a8_the_first_child_read_is_the_last_of_the_table() {
    // Three sides split: the children read are states 1, 2, 3, 4.
    let tree = parse(&raw(&[3, 4, 8, 12, 0, 12, 1])).unwrap();
    let Node::Split { children: kids, .. } = tree else {
        panic!("not split")
    };
    let states: Vec<u32> = kids
        .iter()
        .map(|k| match k {
            Node::Leaf(state) => *state,
            Node::Split { .. } => panic!("split again"),
        })
        .collect();
    assert_eq!(states, [1, 2, 3, 4]);
    for bad in ["3", "443", "G", "1443000001"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert!(parse(&"3".repeat(100_000)).is_err());
}

fn layers(count: usize, h: f64) -> Vec<Layer> {
    (1..=count)
        .map(|i| Layer {
            top: i as f64 * h,
            h,
            lines: 0..0,
            support: 0..0,
        })
        .collect()
}

/// A 6 by 6 by 2 block on head 1, the second top face painted with `paint`.
fn painted_block(paint: &str) -> Body {
    Mesh::prism(&centred([20.0, 20.0], 6.0, 6.0), &[], 0.0, 2.0)
        .painted(paint, |c, n| n[2] > 0.9 && c[0] > 20.0)
        .body(0, 1)
}

#[test]
fn a8_the_three_side_middle_lands_in_the_middle() {
    // Only the child read first is head 2. That is the middle one.
    let body = painted_block(&raw(&[3, 8, 0, 0, 0]));
    let (_, patches, notes) = paint_samples(std::slice::from_ref(&body), &layers(10, 0.2), 0.62);
    assert!(notes.is_empty(), "{notes:?}");
    let patch = patches.iter().find(|p| p.head == 2).unwrap();
    let face = body
        .paint
        .iter()
        .position(|&p| p == 255)
        .map(|i| body.tris[i].map(|v| body.verts[v as usize]))
        .unwrap();
    let centre: [f64; 3] = std::array::from_fn(|k| (face[0][k] + face[1][k] + face[2][k]) / 3.0);
    for k in 0..3 {
        near(patch.at[k], centre[k], 0.35);
    }
    near(patch.area, 18.0 / 4.0, 1e-6);
    let whole: f64 = patches.iter().map(|p| p.area).sum();
    near(whole, 36.0 * 2.0 + 6.0 * 2.0 * 4.0, 1e-6);
}

#[test]
fn a_swapped_body_unfolds_in_the_files_corner_order() {
    // Head 2 on the child at corner A of the file's order, which is the last one read.
    let paint = raw(&[3, 0, 0, 0, 8]);
    let straight = painted_block(&paint);
    let mut swapped = straight.clone();
    for t in &mut swapped.tris {
        t.swap(1, 2);
    }
    // The same surface, now said to be in file order only after swapping back.
    swapped.swapped = true;
    for body in [&straight, &swapped] {
        let (_, patches, _) = paint_samples(std::slice::from_ref(body), &layers(10, 0.2), 0.62);
        let at = patches.iter().find(|p| p.head == 2).unwrap().at;
        let face = straight
            .paint
            .iter()
            .position(|&p| p == 255)
            .map(|i| straight.tris[i].map(|v| straight.verts[v as usize]))
            .unwrap();
        let want: [f64; 3] =
            std::array::from_fn(|k| (4.0 * face[0][k] + face[1][k] + face[2][k]) / 6.0);
        for k in 0..3 {
            near(at[k], want[k], 0.35);
        }
    }
}

#[test]
fn split_and_whole_faces_of_one_head_make_one_patch() {
    // One whole top face and, beside it, the other one painted in four pieces of the same head.
    let mesh = Mesh::prism(&centred([20.0, 20.0], 6.0, 6.0), &[], 0.0, 2.0);
    let top: Vec<usize> = (0..mesh.tris.len())
        .filter(|&i| mesh.centre(i).1[2] > 0.9)
        .collect();
    assert_eq!(top.len(), 2);
    let mut mesh = mesh;
    mesh.paint[top[0]] = "8".to_owned();
    mesh.paint[top[1]] = raw(&[3, 8, 8, 8, 8]);
    let (samples, patches, _) = paint_samples(&[mesh.body(0, 1)], &layers(10, 0.2), 0.62);
    let twos: Vec<_> = patches.iter().filter(|p| p.head == 2).collect();
    assert_eq!(twos.len(), 1, "{patches:?}");
    near(twos[0].area, 36.0, 1e-6);
    near(twos[0].size[0], 6.0, 0.4);
    near(twos[0].size[1], 6.0, 0.4);
    let id = patches.iter().position(|p| p.head == 2).unwrap() as u32;
    let mine: Vec<_> = samples.iter().filter(|s| s.patch == id).collect();
    assert_eq!(mine.len(), 900);
    near(
        mine.iter().map(|s| f64::from(s.area)).sum::<f64>(),
        36.0,
        1e-3,
    );
    // The top face looks up: the last layer cut below it.
    assert!(mine.iter().all(|s| s.layer == 9 && s.head == 2));
    let again = paint_samples(&[mesh.body(0, 1)], &layers(10, 0.2), 0.62).0;
    assert_eq!(samples, again, "runs must repeat");
}

#[test]
fn down_faces_side_faces_and_repeated_vertices() {
    let mesh =
        Mesh::block([10.0, 10.0, 0.0], [14.0, 14.0, 1.0]).painted("8", |_, n| n[2].abs() < 0.5);
    // Every triangle gets corners of its own, as some exports write them.
    let mut loose = mesh.clone();
    loose.verts = mesh
        .tris
        .iter()
        .flat_map(|t| t.map(|v| mesh.verts[v as usize]))
        .collect();
    loose.tris = (0..mesh.tris.len() as u32)
        .map(|i| [3 * i, 3 * i + 1, 3 * i + 2])
        .collect();
    for mesh in [mesh, loose] {
        let (samples, patches, _) = paint_samples(&[mesh.body(0, 1)], &layers(5, 0.2), 0.62);
        // Top, bottom, and the four sides joined round.
        assert_eq!(patches.len(), 3, "{patches:?}");
        for sample in &samples {
            let z = f64::from(sample.p[2]);
            let want = if z < 1e-6 {
                0
            } else if z > 1.0 - 1e-6 {
                4
            } else {
                ((z / 0.2).ceil() as u32).saturating_sub(1)
            };
            assert_eq!(sample.layer, want, "z {z}");
        }
    }
}

#[test]
fn samples_inside_another_body_are_dropped() {
    let pad = Mesh::block([10.0, 10.0, 0.0], [20.0, 20.0, 2.0]);
    let post = Mesh::block([13.0, 13.0, 1.0], [17.0, 17.0, 4.0]);
    // The same two shells as two bodies and as one mesh.
    let apart = vec![pad.clone().body(0, 1), post.clone().body(0, 2)];
    let together = vec![pad.clone().with(post.clone()).body(0, 1)];
    for bodies in [apart, together] {
        let (samples, patches, _) = paint_samples(&bodies, &layers(20, 0.2), 0.62);
        assert!(!samples.iter().any(|s| {
            let [x, y, z] = s.p.map(f64::from);
            x > 13.0 && x < 17.0 && y > 13.0 && y < 17.0 && z > 1.001 && z < 1.999
        }));
        // Under the post the pad top is buried, and so is the post's lower part.
        assert!(!samples.iter().any(|s| {
            let [x, y, z] = s.p.map(f64::from);
            (z - 2.0).abs() < 1e-6 && x > 13.01 && x < 16.99 && y > 13.01 && y < 16.99
        }));
        let area: f64 = patches.iter().map(|p| p.area).sum();
        let seen = 200.0 + 80.0 - 16.0 + 4.0 * 4.0 * 2.0 + 16.0;
        near(area, seen, 0.03 * seen);
    }
    // Another printed object does not hide anything.
    let apart = [pad.body(0, 1), post.body(1, 2)];
    let (_, patches, _) = paint_samples(&apart, &layers(20, 0.2), 0.62);
    near(
        patches.iter().map(|p| p.area).sum::<f64>(),
        280.0 + 80.0,
        1e-3,
    );
}

#[test]
fn a_small_patch_beside_a_bigger_one_of_its_head_is_a_crumb() {
    // Two dots on a top face: one next to a painted pad, one far from it.
    let top = |x0: f64, side: f64| Mesh::block([x0, 10.0, 0.0], [x0 + side, 10.0 + side, 0.2]);
    let dot = |x0: f64| top(x0, 0.3).painted("8", |_, n| n[2] > 0.9);
    let pad = top(10.0, 4.0).painted("8", |_, n| n[2] > 0.9);
    let bodies = [pad.body(0, 1), dot(14.5).body(0, 1), dot(40.0).body(0, 1)];
    let (samples, patches, _) = paint_samples(&bodies, &layers(1, 0.2), 0.62);
    let dots: Vec<_> = patches
        .iter()
        .filter(|p| p.head == 2 && p.area < 1.0)
        .collect();
    assert_eq!(dots.len(), 2);
    let crumbs: Vec<f64> = dots.iter().filter(|p| p.crumb).map(|p| p.at[0]).collect();
    assert_eq!(crumbs.len(), 1);
    near(crumbs[0], 14.65, 0.2);
    // Small patches still get at least 60 samples.
    let id = patches.iter().position(|p| p.head == 2 && p.crumb).unwrap() as u32;
    assert_eq!(samples.iter().filter(|s| s.patch == id).count(), 60);
}

// --- A9 ---------------------------------------------------------------------------------------

#[test]
fn a9_unpainted_parts_give_no_paint_note() {
    let bodies = [
        block_at(10.0, 10.0, 0.0).body(0, 1),
        block_at(40.0, 10.0, 0.0).body(1, 2),
    ];
    let (samples, patches, notes) = paint_samples(&bodies, &layers(10, 0.2), 0.62);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(patches.len(), 2);
    assert_eq!([patches[0].head, patches[1].head], [1, 2]);
    assert!(
        samples
            .iter()
            .all(|s| s.head == patches[s.patch as usize].head)
    );
}

#[test]
fn one_and_two_side_splits_unfold_to_their_proven_areas() {
    for (codes, share_of_face) in [
        (&[1u8, 8, 0][..], 0.5),
        (&[2, 8, 0, 0], 0.5),
        (&[2, 0, 8, 0], 0.25),
    ] {
        let (_, patches, notes) =
            paint_samples(&[painted_block(&raw(codes))], &layers(10, 0.2), 0.62);
        assert!(notes.is_empty(), "{notes:?}");
        let head2 = patches.iter().find(|p| p.head == 2).unwrap().area;
        near(head2, 18.0 * share_of_face, 1e-6);
        near(patches.iter().map(|p| p.area).sum::<f64>(), 120.0, 1e-6);
    }
    for sides in [1u8, 2] {
        let same: Vec<u8> = std::iter::once(sides)
            .chain(std::iter::repeat_n(8, usize::from(sides) + 1))
            .collect();
        let (_, patches, notes) =
            paint_samples(&[painted_block(&raw(&same))], &layers(10, 0.2), 0.62);
        assert!(notes.is_empty(), "{notes:?}");
        near(
            patches.iter().find(|p| p.head == 2).unwrap().area,
            18.0,
            1e-6,
        );
    }
}

#[test]
fn slots_above_four_and_broken_strings_are_not_guessed() {
    for (paint, word) in [("2C", "slot"), ("3", "read")] {
        let (_, patches, notes) = paint_samples(&[painted_block(paint)], &layers(10, 0.2), 0.62);
        assert!(says(&notes, word), "{notes:?}");
        assert!(patches.iter().all(|p| p.head == 1), "{patches:?}");
    }
}

#[test]
fn a_very_large_surface_is_sampled_thinner_and_says_so() {
    let big = Mesh::block([0.0, 0.0, 0.0], [260.0, 260.0, 50.0]).body(0, 1);
    let (samples, patches, notes) = paint_samples(&[big], &layers(250, 0.2), 0.62);
    assert!(samples.len() <= 400_000, "{}", samples.len());
    near(patches.iter().map(|p| p.area).sum::<f64>(), 187_200.0, 1.0);
    assert!(says(&notes, "large"), "{notes:?}");
    let mid = Mesh::block([0.0, 0.0, 0.0], [60.0, 60.0, 20.0]).body(0, 1);
    let (samples, _, notes) = paint_samples(&[mid], &layers(100, 0.2), 0.62);
    assert!(
        notes.is_empty() && samples.len() == 300_000,
        "{}",
        samples.len()
    );
}

#[test]
fn where_two_parts_share_a_surface_and_ask_for_two_heads_it_is_left_open() {
    let pad = Mesh::block([10.0, 10.0, 0.0], [20.0, 20.0, 2.0]);
    let inlay = Mesh::block([13.0, 13.0, 1.0], [17.0, 17.0, 2.0]);
    let under = |s: &&super::super::types::PaintSample| {
        let [x, y, z] = s.p.map(f64::from);
        (z - 2.0).abs() < 1e-6 && x > 13.01 && x < 16.99 && y > 13.01 && y < 16.99
    };
    let bodies = [pad.body(0, 1), inlay.body(0, 2)];
    let (samples, patches, notes) = paint_samples(&bodies, &layers(10, 0.2), 0.62);
    assert_eq!(samples.iter().filter(under).count(), 0);
    assert!(patches.iter().all(|p| p.head == 1), "{patches:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(says(&notes, "share a surface"), "{notes:?}");
    assert!(notes[0].z_mm.is_some_and(|z| (z - 2.0).abs() < 1e-6));
    // Both parts were sampled there: twice the 16 mm2.
    let area: f64 = notes[0].what.split(' ').next().unwrap().parse().unwrap();
    near(area, 32.0, 2.0);
    // With one head there is nothing to decide, and the surface is judged once.
    let bodies = [pad.body(0, 2), inlay.body(0, 2)];
    let (samples, patches, notes) = paint_samples(&bodies, &layers(10, 0.2), 0.62);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(samples.iter().filter(under).count() > 0);
    near(patches.iter().map(|p| p.area).sum::<f64>(), 280.0, 5.0);
}

#[test]
fn a_part_far_outside_any_printer_is_an_error() {
    let far = block_at(100.0, 100.0, 0.0).moved([1.0e6, 0.0, 0.0]);
    let one = thing("Far", 1, block_at(100.0, 100.0, 0.0).with(far), 1);
    let bytes = pack(&project(&[one], 1, serde_json::json!({}), true));
    let error = load(&bytes, 1).unwrap_err();
    assert!(error.contains("outside"), "{error}");
}

#[test]
fn runaway_split_paint_trees_are_refused_without_blowing_up() {
    // Build a 4-way split tree of depth 7 (4^7 = 16,384 leaves > MAX_FACE_LEAVES = 4,096).
    fn deep_hex(depth: usize) -> String {
        if depth == 0 {
            return "4".to_owned();
        }
        let child = deep_hex(depth - 1);
        format!("{child}{child}{child}{child}3")
    }
    let huge = deep_hex(7);
    let mut body = Mesh::block([0.0, 0.0, 0.0], [10.0, 10.0, 2.0]).body(0, 1);
    body.paint[0] = u8::MAX;
    body.split.push((0, huge.into_boxed_str()));
    let (_, _, notes) = paint_samples(&[body], &layers(10, 0.2), 0.42);
    assert!(says(&notes, "could not be read"), "{notes:?}");
}
