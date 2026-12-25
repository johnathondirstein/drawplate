#![forbid(unsafe_code)]

//! Lane B, tests B1 to B6 of the spec, and generated bodies checked against slow, separate maths.

use super::align::line_up;
use super::index::LineIndex;
use super::section::Sweep;
use super::testkit::*;
use super::types::{Body, Layer, Line, LineKind, LineUp, Slice, Track};
use std::f64::consts::{PI, TAU};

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

fn bodies(meshes: &[Mesh]) -> Vec<Body> {
    meshes.iter().map(|m| m.body(0, 1)).collect()
}

/// One cut, 0.1 up.
fn cut(bodies: &[Body]) -> Slice {
    Sweep::new(bodies, &layers(1, 0.2)).next().unwrap()
}

fn flat(outline: &[P], holes: &[Vec<P>]) -> Mesh {
    Mesh::prism(outline, holes, 0.0, 1.0)
}

fn sweep(bodies: &[Body], layers: &[Layer]) -> (Vec<Slice>, Vec<Track>) {
    let mut sweep = Sweep::new(bodies, layers);
    let slices: Vec<Slice> = sweep.by_ref().collect();
    assert_eq!(slices.len(), layers.len());
    (slices, sweep.into_tracks())
}

fn dir(degrees: f64) -> P {
    [degrees.to_radians().cos(), degrees.to_radians().sin()]
}

fn near(got: Option<super::types::Hit>, want: f64) {
    let got = got.unwrap_or_else(|| panic!("nothing found, expected {want}"));
    assert!((got.dist - want).abs() < 1e-6, "{} for {want}", got.dist);
}

fn line(a: P, b: P, v: f64, w: f64, head: u8) -> Line {
    Line {
        a: a.map(|x| x as f32),
        b: b.map(|x| x as f32),
        v: v as f32,
        w: w as f32,
        kind: LineKind::Inner,
        head,
    }
}

// --------------------------------------------------------------------------------------- B1

#[test]
fn overlapping_and_touching_boxes_are_one_solid() {
    // Whole and half numbers put edges on the grid lines and on the cell centres.
    for d in [0.0, 0.5, 0.25, 100.0, -37.5] {
        let block = |x0: f64, y0: f64, x1: f64, y1: f64| {
            Mesh::block([x0 + d, y0 + d, 0.0], [x1 + d, y1 + d, 1.0])
        };
        let at = |x: f64, y: f64| [x + d, y + d];
        let two = cut(&bodies(&[
            block(0.0, 0.0, 10.0, 10.0),
            block(5.0, 5.0, 15.0, 15.0),
        ]));
        for (x, y, solid) in [
            (1.0, 1.0, true),
            (7.0, 7.0, true),
            (12.0, 12.0, true),
            (12.0, 2.0, false),
            (2.0, 12.0, false),
            (-3.0, 2.0, false),
            (99.0, 99.0, false),
        ] {
            assert_eq!(two.edges.solid(at(x, y)), solid, "{x} {y} moved {d}");
        }
        near(two.edges.exit(at(1.0, 7.0), [1.0, 0.0], 60.0, 0), 14.0);
        near(two.edges.entry(at(12.0, 1.0), [-1.0, 0.0], 60.0), 2.0);
        assert!(two.edges.exit(at(1.0, 7.0), [1.0, 0.0], 13.9, 0).is_none());
        // The wall that ends inside the other box is no outline.
        assert!(two.edges.distance(at(10.0, 8.0), None, 1.9).is_none());
        let far = two.edges.distance(at(10.0, 8.0), Some(0), 9.0).unwrap();
        assert!((far - 3.0).abs() < 0.01, "{far}");
        assert_eq!(two.chains.len(), 1);
        assert!((two.chains[0].area - 175.0).abs() < 1e-3);

        for gap in [0.0, 0.001, -0.001] {
            let two = cut(&bodies(&[
                block(0.0, 0.0, 5.0, 4.0),
                block(5.0 + gap, 0.0, 9.0, 4.0),
            ]));
            near(two.edges.exit(at(1.0, 1.0), [1.0, 0.0], 60.0, 0), 8.0);
            assert_eq!(two.chains.len(), 1, "gap {gap}");
            assert!((two.chains[0].area - 36.0).abs() < 0.01);
            assert!(two.edges.distance(at(5.0, 2.0), None, 1.9).is_none());
        }
    }
}

#[test]
fn a_cavity_is_air_and_an_inside_out_box_is_never_solid() {
    let outer = Mesh::block([0.0; 3], [10.0, 10.0, 1.0]);
    let inner = Mesh::block([3.0, 3.0, -1.0], [6.0, 7.0, 2.0]);
    let ring = cut(&bodies(&[outer.with(inner.clone().inside_out())]));
    assert!(ring.edges.solid([1.5, 5.5]) && !ring.edges.solid([4.5, 5.5]));
    near(ring.edges.entry([4.5, 5.5], [1.0, 0.0], 60.0), 1.5);
    near(ring.edges.exit([3.0, 5.5], [-1.0, 0.0], 60.0, 0), 3.0);
    let mut areas: Vec<f64> = ring.chains.iter().map(|c| c.area).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas, [-12.0, 100.0]);
    assert!(!cut(&bodies(&[inner.inside_out()])).edges.solid([4.5, 5.5]));
}

#[test]
fn rays_through_corners_and_along_edges_count_right() {
    let one = cut(&bodies(&[Mesh::block([0.0; 3], [10.0, 10.0, 1.0])]));
    let diagonal = dir(45.0);
    near(one.edges.entry([-1.0, -1.0], diagonal, 60.0), 2f64.sqrt());
    near(one.edges.exit([5.0, 5.0], diagonal, 60.0, 0), 50f64.sqrt());
    // Along the lower side: just inside, just outside, and exactly on it.
    near(one.edges.entry([-1.0, 1e-6], [1.0, 0.0], 60.0), 1.0);
    assert!(one.edges.entry([-1.0, -1e-6], [1.0, 0.0], 60.0).is_none());
    if let Some(hit) = one.edges.entry([-1.0, 0.0], [1.0, 0.0], 60.0) {
        near(Some(hit), 1.0);
    }
    // Past a corner without going in.
    assert!(one.edges.entry([-1.0, 1.0], dir(-45.0), 60.0).is_none());

    // Four boxes meet in one point, which is also a corner of all of them.
    let quarter = |x: f64, y: f64| Mesh::block([x, y, 0.0], [x + 5.0, y + 5.0, 1.0]);
    let four = cut(&bodies(&[
        quarter(0.0, 0.0),
        quarter(5.0, 0.0),
        quarter(0.0, 5.0),
        quarter(5.0, 5.0),
    ]));
    near(
        four.edges.exit([1.0, 1.0], diagonal, 60.0, 0),
        162f64.sqrt(),
    );
    near(four.edges.exit([1.0, 5.0], [1.0, 0.0], 60.0, 0), 9.0);
    assert_eq!(four.chains.len(), 1);
    assert_eq!(four.samples.len(), 267);
}

#[test]
fn a_ray_from_a_surface_starts_on_the_side_it_points_to() {
    let ring = circle([50.0, 50.0], 5.0, 64);
    let slice = cut(&bodies(&[flat(&circle([50.0, 50.0], 5.8, 64), &[ring])]));
    assert_eq!(slice.chains.len(), 2);
    for s in &slice.samples {
        let wall = slice.edges.exit(s.p, [-s.n[0], -s.n[1]], 1.24, 0).unwrap();
        assert!((wall.dist - 0.8).abs() < 0.01, "{}", wall.dist);
        let across = slice.edges.entry(s.p, s.n, 60.0);
        if slice.chains[s.chain as usize].is_hole() {
            assert!((across.unwrap().dist - 10.0).abs() < 0.05);
        } else {
            assert!(across.is_none());
        }
        // Where the ray starts in the wrong place the answer is "right here", not "far away".
        near(slice.edges.exit(s.p, s.n, 60.0, 0), 0.0);
        near(slice.edges.entry(s.p, [-s.n[0], -s.n[1]], 60.0), 0.0);
    }
}

#[test]
fn two_items_that_touch_keep_their_own_walls() {
    let block = |x: f64, item| Mesh::block([x, 0.0, 0.0], [x + 0.8, 9.0, 1.0]).body(item, 1);
    let slice = cut(&[block(0.0, 0), block(0.8, 1), block(3.0, 2)]);
    near(slice.edges.exit([0.0, 4.0], [1.0, 0.0], 1.24, 0), 0.8);
    let next = slice.edges.entry([0.8, 4.0], [1.0, 0.0], 60.0).unwrap();
    assert_eq!((next.dist, next.item), (0.0, 1));
    let gap = slice.edges.entry([1.6, 4.0], [1.0, 0.0], 60.0).unwrap();
    assert!((gap.dist - 1.4).abs() < 1e-6 && gap.item == 2);
    assert!((gap.n[0] + 1.0).abs() < 1e-12);
    assert!(slice.edges.solid_in([0.4, 4.0], 0) && !slice.edges.solid_in([0.4, 4.0], 1));
    assert!(slice.edges.solid([0.4, 4.0]) && !slice.edges.solid([2.0, 4.0]));
    assert_eq!(slice.chains.len(), 3);
}

// --------------------------------------------------------------------------------------- cuts

#[test]
fn corners_on_the_cut_uneven_heights_and_hairline_cracks_do_no_harm() {
    // Corners at exactly 0.1, where the cut is.
    let low = Mesh::cone([5.0, 5.0], [4.0, 1.0], 0.0, 0.1, 12);
    let high = Mesh::cone([5.0, 5.0], [1.0, 4.0], 0.1, 0.3, 12);
    let slice = cut(&bodies(&[low.with(high)]));
    assert!(slice.unsound.is_empty());

    // Tops rise, cuts do not: two parts with layers of their own.
    let cone = bodies(&[Mesh::cone([5.0, 5.0], [4.0, 0.0], 0.0, 4.0, 48)]);
    let layer = |top: f64, h: f64| Layer {
        top,
        h,
        lines: 0..0,
        support: 0..0,
    };
    let uneven = [
        layer(0.5, 0.2),
        layer(0.6, 0.6),
        layer(1.0, 0.1),
        layer(1.2, 0.9),
        layer(3.0, 0.2),
        layer(9.0, 0.2),
    ];
    let (slices, _) = sweep(&cone, &uneven);
    for (slice, layer) in slices.iter().zip(&uneven) {
        let r = (4.0 - layer.cut()).max(0.0);
        let got: f64 = slice.chains.iter().map(|c| c.area).sum();
        assert!((got - PI * r * r).abs() < 0.01 * PI * r * r + 1e-9);
    }

    // The same corner written twice, 0.004 apart, is no hole. 0.1 apart is.
    for (crack, torn) in [(0.004, false), (0.1, true)] {
        let mut mesh = Mesh::block([0.0; 3], [10.0, 10.0, 1.0]);
        let side: Vec<usize> = (0..mesh.tris.len())
            .filter(|&i| mesh.centre(i).1[0] > 0.9)
            .collect();
        for i in side {
            for k in 0..3 {
                let v = mesh.verts[mesh.tris[i][k] as usize];
                mesh.tris[i][k] = mesh.verts.len() as u32;
                mesh.verts.push([v[0] + crack, v[1], v[2]]);
            }
        }
        let slice = cut(&bodies(&[mesh]));
        assert_eq!(slice.unsound, vec![0; usize::from(torn)]);
        assert_eq!(slice.chains.len(), usize::from(!torn));
        assert_eq!(slice.edges.solid([5.0, 5.0]), !torn);
        assert!(!slice.edges.solid([15.0, 5.0]));
    }
}

#[test]
fn broken_numbers_never_panic_hang_or_pass_for_a_whole_part() {
    let good = Mesh::block([0.0; 3], [10.0, 10.0, 1.0]);
    for bad in [f64::NAN, f64::INFINITY, -f64::NAN, 1e300, -1e12] {
        for k in 0..3 {
            let mut mesh = good.clone();
            mesh.verts[2][k] = bad;
            let slice = cut(&bodies(&[mesh]));
            // A corner far up or down only makes the box taller there.
            if k < 2 || !bad.is_finite() {
                assert_eq!(slice.unsound, [0], "{bad} in {k}");
                assert!(slice.samples.is_empty() && !slice.edges.solid([5.0, 5.0]));
            }
        }
    }
    let mut mesh = good.clone();
    mesh.tris.last_mut().unwrap()[1] = 99_999;
    assert_eq!(cut(&bodies(&[mesh])).unsound, [0]);
    let odd = [f64::NAN, 1e300, -5.0].map(|top| Layer {
        top,
        h: 0.2,
        lines: 0..0,
        support: 0..0,
    });
    assert_eq!(sweep(&bodies(std::slice::from_ref(&good)), &odd).0.len(), 3);

    // As long as the reader lets a model be, and as thin as a wall can be.
    let long = cut(&bodies(&[Mesh::block([-1e4, 0.0, 0.0], [1e4, 0.05, 1.0])]));
    near(long.edges.exit([0.0, 0.0], [0.0, 1.0], 9.0, 0), 0.05);
    near(long.edges.exit([9_999.0, 0.02], [1.0, 0.0], 9.0, 0), 1.0);

    let edges = cut(&bodies(std::slice::from_ref(&good))).edges;
    let odd = [f64::NAN, f64::INFINITY, 0.0, -1.0, 1e300];
    let dot = line([5.0, 5.0], [5.0, 5.0], 0.5, 0.6, 1);
    let mut lines = vec![dot, line([1.0, 1.0], [9.0, 1.0], 0.5, 0.6, 2)];
    for x in odd {
        lines.push(line([x, 1.0], [2.0, x], 0.5, 0.6, 3));
        lines.push(line([1.0, 2.0], [2.0, 2.0], x, x, 4));
    }
    let index = LineIndex::new(&lines);
    for x in odd {
        for (p, u, reach) in [
            ([x, 5.0], [1.0, 0.0], 9.0),
            ([5.0, 5.0], [x, 0.0], 9.0),
            ([5.0, 5.0], [0.6, 0.8], x),
        ] {
            let _ = (edges.exit(p, u, reach, 0), edges.entry(p, u, reach));
            let _ = (edges.solid(p), edges.distance(p, None, reach.min(50.0)));
            let _ = (edges.disc_solid(p, reach), index.disc_fill(p, reach));
            let _ = (index.covered(p, u, reach), index.box_fill(p, u, reach, 0.3));
            let _ = index.edge_gap(p, reach.min(50.0), |_| true);
        }
    }
    let gap = LineIndex::new(&lines[..2]).edge_gap([5.0, 5.4], 9.0, |_| true);
    assert!((gap.unwrap().0 - 0.1).abs() < 1e-6);
    assert!(LineIndex::new(&[dot]).disc_fill([5.0, 5.0], 1.0) == 0.0);

    // Paths without a line width, or with one that is no number, line up with nothing.
    for lw in [0.0, f64::NAN] {
        let (mesh, plan) = pad(0.0);
        let mut paths = plan.paths();
        paths.lw = lw;
        let parts = bodies(&[mesh]);
        let mut sweep = Sweep::new(&parts, &paths.layers);
        let got = line_up(&mut sweep.by_ref().enumerate(), &paths);
        assert!(got.iter().all(|l| l.agrees().is_err()), "{got:?}");
    }
}

// --------------------------------------------------------------------------------------- B2

#[test]
fn plastic_in_a_tilted_box_is_exact() {
    for (turn, c) in [(0.0, [10.5, 10.5]), (33.0, [200.2, 131.7])] {
        let (t, n) = (dir(turn), dir(turn + 90.0));
        let at = |along: f64, across: f64| {
            [
                c[0] + along * t[0] + across * n[0],
                c[1] + along * t[1] + across * n[1],
            ]
        };
        let along = line(at(-7.0, 0.1), at(7.0, 0.1), 0.6, 0.64, 1);
        let through = line(at(0.1, -3.0), at(0.1, 3.0), 0.5, 0.54, 1);
        let twin = line(at(-7.0, -0.1), at(7.0, -0.1), 0.6, 0.64, 1);
        let leaves = line(at(0.1, 0.0), at(5.0, 0.0), 0.6, 0.64, 1);
        let beside = line(at(-7.0, 0.5), at(7.0, 0.5), 0.6, 0.64, 1);
        for (lines, want) in [
            (vec![along], 0.6),
            (vec![through], 0.5 * 0.8 / 0.6),
            (vec![along, twin], 1.2),
            (vec![leaves], 0.6 * 0.2 / 0.6),
            (vec![along, beside, through], 0.6 + 0.5 * 0.8 / 0.6),
            (vec![beside], 0.0),
            (vec![], 0.0),
        ] {
            let got = LineIndex::new(&lines).box_fill(c, n, 0.4, 0.3);
            assert!((got - want).abs() < 2e-4, "{got} for {want}");
        }

        let r = 0.62;
        for d in [0.0f64, 0.3, 0.61, 0.7] {
            let one = [line(at(-7.0, d), at(7.0, d), 0.6, 0.64, 1)];
            let want = 0.6 * 2.0 * (r * r - d * d).max(0.0).sqrt();
            let got = LineIndex::new(&one).disc_fill(c, r);
            assert!((got - want).abs() < 2e-4, "{got} for {want}");
        }
        let half = [line(at(0.0, 0.0), at(7.0, 0.0), 0.6, 0.64, 1)];
        assert!((LineIndex::new(&half).disc_fill(c, r) - 0.6 * r).abs() < 2e-4);
    }
}

#[test]
fn rounded_lines_cover_a_ray_once_and_the_nearest_edge_names_its_head() {
    let lines = [
        line([-5.0, 0.0], [5.0, 0.0], 0.5, 0.6, 2),
        line([-5.0, 0.4], [5.0, 0.4], 0.5, 0.6, 3),
        line([-5.0, 2.0], [5.0, 2.0], 0.5, 0.6, 4),
    ];
    let index = LineIndex::new(&lines);
    let near = |(a, b): (f64, f64), (c, d): (f64, f64)| {
        assert!(
            (a - c).abs() < 1e-6 && (b - d).abs() < 1e-6,
            "{a} {b} for {c} {d}"
        );
    };
    near(index.covered([0.5, 0.0], [0.0, 1.0], 9.0), (1.3, 0.7));
    near(index.covered([0.5, 0.0], [0.0, 1.0], 1.8), (0.8, 0.7));
    near(index.covered([0.5, 1.0], [0.0, 1.0], 9.0), (0.6, 0.0));
    // Past the round end, straight through it and beside it.
    near(index.covered([5.0, 2.0], [1.0, 0.0], 9.0), (0.3, 0.3));
    let chord = (0.3f64 * 0.3 - 0.2 * 0.2).sqrt();
    near(index.covered([5.2, 2.0], [0.0, 1.0], 9.0), (chord, chord));
    near(index.covered([0.0, 9.0], [1.0, 0.0], 9.0), (0.0, 0.0));

    let gap = |p, reach| index.edge_gap(p, reach, |_| true);
    let (d, head) = gap([1.0, 1.0], 1.0).unwrap();
    assert!((d - 0.3).abs() < 1e-6 && head == 3);
    let (d, head) = gap([1.0, 0.1], 1.0).unwrap();
    assert!((d + 0.2).abs() < 1e-6 && head == 2);
    let (d, _) = gap([8.3, 6.0], 9.0).unwrap();
    assert!((d - (3.3f64.hypot(4.0) - 0.3)).abs() < 1e-6);
    assert!(gap([1.0, 1.0], 0.29).is_none());
    let other = index.edge_gap([1.0, 1.0], 1.0, |l| l.head == 4).unwrap();
    assert!((other.0 - 0.7).abs() < 1e-6 && other.1 == 4);
    assert!(
        LineIndex::new(&[])
            .edge_gap([0.0; 2], 9.0, |_| true)
            .is_none()
    );

    // One very wide line far away must not hide behind the others.
    let wide = [lines[0], line([0.0, 20.0], [9.0, 20.0], 9.9, 10.0, 1)];
    let (d, head) = LineIndex::new(&wide)
        .edge_gap([4.0, 14.5], 0.6, |_| true)
        .unwrap();
    assert!((d - 0.5).abs() < 1e-6 && head == 1);
}

#[test]
fn solid_area_in_a_circle_follows_the_formulas() {
    let slice = cut(&bodies(&[Mesh::block([0.0; 3], [20.0, 20.0, 1.0])]));
    let r = 0.62f64;
    let whole = PI * r * r;
    let near = |c: P, want: f64| {
        let got = slice.edges.disc_solid(c, r);
        assert!((got - want).abs() < 0.013, "{got} for {want}");
    };
    near([10.2, 10.3], whole);
    near([0.0, 0.0], whole / 4.0);
    near([30.0, 30.0], 0.0);
    for d in [0.0f64, 0.2, 0.5] {
        let cap = r * r * (d / r).acos() - d * (r * r - d * d).sqrt();
        near([d, 10.0], whole - cap);
        near([-d, 10.0], cap);
    }
    // The wall between a cross socket and the outside of its post, against tiny squares.
    let holes = [cross([135.0, 135.0], 2.1, 1.4)];
    let post = circle([135.0, 135.0], 2.9, 96);
    let socket = cut(&bodies(&[flat(&post, &holes)]));
    for c in [[137.4, 135.0], [136.1, 136.2], [135.9, 136.6]] {
        let step = 0.005;
        let mut want = 0.0;
        for i in -130..130 {
            for k in -130..130 {
                let d = [(f64::from(i) + 0.5) * step, (f64::from(k) + 0.5) * step];
                let p = [c[0] + d[0], c[1] + d[1]];
                if d[0].hypot(d[1]) < r && inside(&post, p) && !inside(&holes[0], p) {
                    want += step * step;
                }
            }
        }
        let got = socket.edges.disc_solid(c, r);
        assert!((got - want).abs() < 0.02, "{got} for {want}");
    }
}

// --------------------------------------------------------------------------------------- B3

/// Open to the right: 10 by 10 with a slot 6 high that starts at x = 2.
fn cup(x: f64, y: f64) -> Vec<P> {
    [
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 2.0],
        [2.0, 2.0],
        [2.0, 8.0],
        [10.0, 8.0],
        [10.0, 10.0],
        [0.0, 10.0],
    ]
    .map(|p| [p[0] + x, p[1] + y])
    .to_vec()
}

#[test]
fn overlapping_bodies_that_form_a_socket_give_one_hole() {
    let lid = |x: f64| rect(x, -0.5, x + 3.0, 10.5);
    for x in [9.0, 9.999, 10.0, 10.002] {
        let parts = bodies(&[
            Mesh::prism(&cup(0.0, 0.0), &[], 0.0, 4.0),
            Mesh::prism(&lid(x), &[], 0.0, 4.0),
        ]);
        let (slices, tracks) = sweep(&parts, &layers(20, 0.2));
        for slice in &slices {
            let holes: Vec<_> = slice.chains.iter().filter(|c| c.is_hole()).collect();
            assert_eq!((slice.chains.len(), holes.len()), (2, 1), "lid at {x}");
            assert!((holes[0].area + 6.0 * (x - 2.0)).abs() < 0.03);
            assert_eq!(holes[0].track, Some(0));
        }
        assert_eq!(tracks.len(), 1);
        assert_eq!((tracks[0].first, tracks[0].last), (0, 19));
        assert!((tracks[0].depth() - 4.0).abs() < 1e-9);
    }
}

#[test]
fn two_items_never_form_an_opening_together() {
    for gap in [0.5, 0.002, 0.0] {
        let slice = cut(&[
            flat(&cup(0.0, 0.0), &[]).body(0, 1),
            Mesh::block([10.0 + gap, 0.0, 0.0], [13.0, 10.0, 1.0]).body(1, 1),
        ]);
        assert!(slice.chains.iter().all(|c| c.closed && !c.is_hole()));
        assert_eq!(slice.chains.len(), 2);
    }
}

#[test]
fn thin_walls_that_run_into_other_bodies_are_joined_at_the_right_corners() {
    // Every wall here is 0.2 mm, so four corners lie closer together than the 0.35 mm that
    // sampled runs would have to be joined over.
    let bar = |x0: f64, y0: f64, x1: f64, y1: f64| flat(&rect(x0, y0, x1, y1), &[]);
    let slice = cut(&bodies(&[
        bar(0.0, 0.0, 6.0, 0.2),
        bar(0.0, 3.0, 6.0, 3.2),
        bar(1.0, -1.0, 1.2, 4.0),
        bar(1.4, -1.0, 1.6, 4.0),
        bar(4.0, -1.0, 4.2, 4.0),
    ]));
    assert!(slice.chains.iter().all(|c| c.closed));
    let mut holes: Vec<f64> = slice
        .chains
        .iter()
        .filter(|c| c.is_hole())
        .map(|c| -c.area)
        .collect();
    holes.sort_by(f64::total_cmp);
    assert_eq!(holes.len(), 2);
    assert!((holes[0] - 0.2 * 2.8).abs() < 1e-3 && (holes[1] - 2.4 * 2.8).abs() < 1e-3);
    let solid: f64 = slice.chains.iter().map(|c| c.area).sum();
    assert!((solid - (2.0 * 1.2 + 3.0 * 1.0 - 6.0 * 0.04)).abs() < 1e-3);
}

// --------------------------------------------------------------------------------------- B4

#[test]
fn openings_are_named_by_size_and_shape() {
    let c = [50.0, 50.0];
    let turned = |points: Vec<P>, degrees: f64| -> Vec<P> {
        let u = dir(degrees);
        points
            .iter()
            .map(|p| [p[0] - c[0], p[1] - c[1]])
            .map(|p| {
                [
                    c[0] + p[0] * u[0] - p[1] * u[1],
                    c[1] + p[0] * u[1] + p[1] * u[0],
                ]
            })
            .collect()
    };
    let ell = [
        [48.0, 48.0],
        [52.0, 48.0],
        [52.0, 49.0],
        [49.0, 49.0],
        [49.0, 52.0],
        [48.0, 52.0],
    ];
    let hexagon = circle(c, 5.5 / 3f64.sqrt(), 6);
    for (hole, name) in [
        (cross(c, 2.1, 1.4), "4.2 mm cross-shaped socket"),
        (circle(c, 2.0, 48), "4.0 mm round hole"),
        (centred(c, 6.0, 6.0), "6.0 mm square socket"),
        (centred(c, 16.0, 16.0), "16 mm square socket"),
        (centred(c, 6.0, 4.0), "6.0 by 4.0 mm rectangular socket"),
        (centred(c, 0.4, 5.0), "5.0 by 0.4 mm slot"),
        (centred(c, 5.0, 0.07), "5.0 by 0.07 mm slot"),
        (hexagon, "6.4 by 5.5 mm opening"),
        (ell.to_vec(), "4.0 mm shaped opening"),
    ] {
        for degrees in [0.0, 27.0] {
            let block = flat(&circle(c, 15.0, 32), &[turned(hole.clone(), degrees)]);
            let (slices, tracks) = sweep(&bodies(&[block]), &layers(5, 0.2));
            assert_eq!(tracks.len(), 1, "{name}");
            assert_eq!(tracks[0].name, name);
            assert!((tracks[0].area - area(&hole)).abs() < 1e-6);
            assert_eq!(slices[3].chains.iter().filter(|c| c.is_hole()).count(), 1);
        }
    }
    let cavity = flat(&centred(c, 24.0, 24.0), &[centred(c, 16.0, 16.0)]);
    let post = flat(&circle(c, 2.9, 48), &[cross(c, 2.1, 1.4)]);
    let floor = Mesh::block([40.0, 40.0, -1.0], [60.0, 60.0, 0.05]);
    let (_, tracks) = sweep(&bodies(&[cavity, post, floor]), &layers(5, 0.2));
    let names: Vec<&str> = tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "16 mm square socket around a post",
            "4.2 mm cross-shaped socket"
        ]
    );
}

#[test]
fn an_opening_is_followed_to_its_full_depth_and_both_sweeps_agree() {
    let c = [20.0, 20.0];
    let slab =
        |hole: Vec<P>, z0: f64, z1: f64| Mesh::prism(&centred(c, 20.0, 20.0), &[hole], z0, z1);
    // Round below, square above: two openings. A second hole starts later and leans.
    let parts = bodies(&[
        slab(circle(c, 2.0, 32), 0.0, 2.0),
        slab(centred(c, 8.0, 8.0), 2.0, 5.0),
        Mesh::prism(
            &centred([50.0, 20.0], 9.0, 9.0),
            &[circle([50.0, 20.0], 3.0, 24)],
            1.0,
            4.0,
        )
        .mapped(|v| [v[0] + 0.5 * v[2], v[1], v[2]]),
    ]);
    let plan = layers(25, 0.2);
    let (slices, tracks) = sweep(&parts, &plan);
    let ranges: Vec<(u32, u32)> = tracks.iter().map(|t| (t.first, t.last)).collect();
    assert_eq!(ranges, [(0, 9), (5, 19), (10, 24)]);
    assert!((tracks[1].z[0] - 1.0).abs() < 1e-9 && (tracks[1].z[1] - 4.0).abs() < 1e-9);
    assert!((tracks[1].at[0] - 51.25).abs() < 0.06);
    let (again, same) = sweep(&parts, &plan);
    assert_eq!(tracks, same);
    for (a, b) in slices.iter().zip(&again) {
        assert_eq!((&a.chains, &a.samples), (&b.chains, &b.samples));
    }
}

// --------------------------------------------------------------------------------------- B5

#[test]
fn a_torn_surface_is_named_and_raises_nothing() {
    let c = [10.0, 10.0];
    let socket = Mesh::prism(&centred(c, 12.0, 12.0), &[centred(c, 6.0, 6.0)], 0.0, 2.0);
    let above = Mesh::prism(&centred(c, 12.0, 12.0), &[centred(c, 6.0, 6.0)], 2.0, 4.0);
    // One triangle of one wall is missing in the lower half.
    let torn = socket.torn(|p| p[0] > 15.9 && p[2] > 1.0);
    let other = Mesh::block([30.0, 0.0, 0.0], [40.0, 10.0, 4.0]);
    let parts = [torn.body(0, 1), above.body(0, 1), other.body(1, 1)];
    let (slices, tracks) = sweep(&parts, &layers(20, 0.2));
    for (i, slice) in slices.iter().enumerate() {
        assert_eq!(slice.unsound, if i < 10 { vec![0] } else { vec![] });
        assert_eq!(slice.samples.iter().any(|s| s.item == 0), i >= 10);
        assert!(slice.samples.iter().any(|s| s.item == 1));
        assert!(!slice.edges.solid([25.0, 5.0]) && slice.edges.solid([35.0, 5.0]));
    }
    assert_eq!(tracks.len(), 1);

    // An opening goes on above a few torn layers.
    let long = Mesh::prism(&centred(c, 12.0, 12.0), &[centred(c, 6.0, 6.0)], 0.0, 4.0);
    let patch = Mesh::block([30.0, 30.0, 1.0], [31.0, 31.0, 2.0]).torn(|p| p[0] > 30.99);
    let (slices, tracks) = sweep(&bodies(&[long, patch]), &layers(20, 0.2));
    assert_eq!(slices.iter().filter(|s| !s.unsound.is_empty()).count(), 5);
    assert_eq!(tracks.len(), 1);
    assert_eq!((tracks[0].first, tracks[0].last), (0, 19));
}

// --------------------------------------------------------------------------------------- B6

fn line_ups(parts: &[Body], plan: &Plan) -> Vec<LineUp> {
    let paths = plan.paths();
    let mut sweep = Sweep::new(parts, &paths.layers);
    line_up(&mut sweep.by_ref().enumerate(), &paths)
}

/// A pad with a round and a square hole, and how it is drawn with its holes `extra` wider.
fn pad(extra: f64) -> (Mesh, Plan) {
    let outline = rect(100.0, 100.0, 130.0, 120.0);
    let holes = [
        circle([108.0, 110.0], 3.0, 48),
        centred([120.0, 110.0], 6.0, 6.0),
    ];
    let mesh = Mesh::prism(&outline, &holes, 0.0, 3.0);
    let drawn = holes.map(|h| grow(&h, extra));
    let mut plan = Plan::new();
    plan.stack(15, 0.2, |p, _| {
        p.solid(&outline, &drawn, 2);
    });
    (mesh, plan)
}

#[test]
fn a_moved_model_is_refused_and_the_true_one_passes() {
    let (mesh, plan) = pad(0.0);
    let fits = &line_ups(&bodies(std::slice::from_ref(&mesh)), &plan)[0];
    assert!(fits.agrees().is_ok(), "{fits:?}");
    assert!(fits.share > 0.95 && fits.error < 0.01 && fits.skipped.is_none());
    for shift in [0.03, 0.05, 0.15, 0.25] {
        for angle in [0.0, 90.0, 200.0] {
            let d = dir(angle).map(|x| x * shift);
            let moved = mesh.clone().moved([d[0], d[1], 0.0]);
            let got = &line_ups(&bodies(&[moved]), &plan)[0];
            assert!(got.agrees().is_err(), "moved {shift}: {got:?}");
            if shift < 0.2 {
                assert!(
                    (got.shift[0] - d[0]).hypot(got.shift[1] - d[1]) < 0.01,
                    "{got:?}"
                );
            }
        }
    }
}

#[test]
fn hole_compensation_is_no_mismatch() {
    for extra in [-0.2, 0.1] {
        let (mesh, plan) = pad(extra);
        let got = &line_ups(&bodies(&[mesh]), &plan)[0];
        assert!(got.agrees().is_ok(), "{got:?}");
        assert!(got.c_outer.unwrap().abs() < 0.02, "{got:?}");
        assert!((got.c_hole.unwrap() - extra).abs() < 0.02, "{got:?}");
    }
    let solid = Mesh::block([0.0; 3], [9.0, 9.0, 1.0]);
    let mut plan = Plan::new();
    plan.stack(5, 0.2, |p, _| {
        p.solid(&rect(0.0, 0.0, 9.0, 9.0), &[], 2);
    });
    let got = &line_ups(&bodies(&[solid]), &plan)[0];
    assert!(got.agrees().is_ok() && got.c_hole.is_none(), "{got:?}");
}

#[test]
fn thin_walls_without_paths_do_not_refuse_the_part() {
    let outline = rect(100.0, 100.0, 130.0, 120.0);
    let tower = rect(150.0, 100.0, 158.0, 108.0);
    for ribs in [4, 1] {
        let mut mesh = Mesh::prism(&outline, &[], 0.0, 1.0);
        for i in 0..ribs {
            let x = 105.0 + 5.0 * f64::from(i);
            mesh = mesh.with(Mesh::block([x, 101.0, 0.5], [x + 0.3, 119.0, 7.0]));
        }
        let parts = [
            mesh.body(0, 1),
            Mesh::prism(&tower, &[], 0.0, 7.0).body(1, 1),
        ];
        let mut plan = Plan::new();
        plan.stack(35, 0.2, |p, i| {
            p.solid(&tower, &[], 2);
            if i < 5 {
                p.solid(&outline, &[], 2);
            }
        });
        let got = line_ups(&parts, &plan);
        assert_eq!(got.len(), 2);
        for item in &got {
            assert!(item.agrees().is_ok() && item.skipped.is_none(), "{item:?}");
        }
        assert!(got[0].thick_samples >= 60);
    }
}

#[test]
fn a_part_with_layers_of_its_own_is_told_from_a_lost_piece() {
    let (one, two) = (rect(0.0, 0.0, 9.0, 9.0), rect(20.0, 0.0, 29.0, 9.0));
    let block = |r: &[P], z1| Mesh::prism(r, &[], 0.0, z1);
    // 0.2 and 0.3 mm layers side by side.
    let parts = [block(&one, 2.4).body(0, 1), block(&two, 2.4).body(1, 1)];
    let mut plan = Plan::new();
    for i in 2..=24 {
        let top = f64::from(i) / 10.0;
        if i % 2 == 0 {
            plan.layer(top, 0.2).solid(&one, &[], 2);
        } else if i % 3 == 0 {
            plan.layer(top, 0.3);
        }
        if i % 3 == 0 {
            plan.solid(&two, &[], 2);
        }
    }
    let got = line_ups(&parts, &plan);
    assert!(got.iter().all(|l| l.skipped.is_some()), "{got:?}");

    // A thin neck between two blocks that has no paths is a loss. So is a rib on top.
    let hourglass = block(&one, 1.0)
        .with(Mesh::block([3.0, 4.0, 1.0], [6.0, 4.3, 2.0]))
        .with(Mesh::prism(&one, &[], 2.0, 3.0))
        .with(Mesh::block([3.0, 4.0, 3.0], [6.0, 4.3, 4.0]));
    let parts = [hourglass.body(0, 1), block(&two, 4.0).body(1, 1)];
    let mut plan = Plan::new();
    plan.stack(20, 0.2, |p, i| {
        p.solid(&two, &[], 2);
        if i < 5 || (10..15).contains(&i) {
            p.solid(&one, &[], 2);
        }
    });
    let got = line_ups(&parts, &plan);
    assert!(got.iter().all(|l| l.skipped.is_none()), "{got:?}");
    assert!(got.iter().all(|l| l.agrees().is_ok()), "{got:?}");
}

// --------------------------------------------------------------------------------------- generated

/// Even-odd, on purpose not the way the index counts.
fn inside(ring: &[P], p: P) -> bool {
    (0..ring.len())
        .map(|i| (ring[i], ring[(i + 1) % ring.len()]))
        .filter(|(a, b)| {
            (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1])
        })
        .count()
        % 2
        == 1
}

/// Generated plates per test.
const CASES: u64 = if cfg!(debug_assertions) { 400 } else { 2_000 };

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
    fn pick(&mut self, n: usize) -> usize {
        ((self.next() * n as f64) as usize).min(n - 1)
    }
}

/// Outlines with their holes, each one a body of its own.
type Shapes = Vec<(Vec<P>, Vec<Vec<P>>)>;

fn shapes(kind: usize, rng: &mut Rng) -> Shapes {
    let count = 2 + rng.pick(9);
    (0..count)
        .map(|_| match kind {
            // Everything on a half millimetre raster: flush faces, shared corners, twins.
            0 | 1 => {
                let mut at = |n: usize| rng.pick(n) as f64 * 0.5;
                let (x, y, w, h) = (at(20), at(20), 0.5 + at(14), 0.5 + at(14));
                (rect(x, y, x + w, y + h), vec![])
            }
            // Bars at any angle, some of them thinner than a line.
            2 => {
                let (c, u) = (
                    [rng.range(0.0, 10.0), rng.range(0.0, 10.0)],
                    dir(rng.range(0.0, 360.0)),
                );
                let thin = 0.05 + 1.45 * rng.next().powi(2);
                let (l, w) = (rng.range(1.0, 6.0), thin);
                let ring = [[-l, -w], [l, -w], [l, w], [-l, w]].map(|p| {
                    [
                        c[0] + p[0] * u[0] - p[1] * u[1],
                        c[1] + p[0] * u[1] + p[1] * u[0],
                    ]
                });
                (ring.to_vec(), vec![])
            }
            // Tubes and discs.
            _ => {
                let c = [rng.range(0.0, 10.0), rng.range(0.0, 10.0)];
                let (r, n) = (rng.range(0.5, 5.0), 3 + rng.pick(60));
                let hole = circle(c, r * rng.range(0.3, 0.8), 3 + rng.pick(60));
                let hollow = rng.pick(3) > 0
                    && hole
                        .iter()
                        .all(|&p| inside(&grow(&circle(c, r, n), -0.05), p));
                (circle(c, r, n), if hollow { vec![hole] } else { vec![] })
            }
        })
        .collect()
}

/// The same plate, turned and moved. Faces that were flush now differ in their last digits.
fn placed(shapes: &Shapes, degrees: f64, by: P) -> Shapes {
    let u = dir(degrees);
    let put = |p: &P| {
        [
            by[0] + p[0] * u[0] - p[1] * u[1],
            by[1] + p[0] * u[1] + p[1] * u[0],
        ]
    };
    let ring = |r: &Vec<P>| -> Vec<P> { r.iter().map(put).collect() };
    shapes
        .iter()
        .map(|(o, holes)| (ring(o), holes.iter().map(ring).collect()))
        .collect()
}

/// Moves every corner by as little as a file rounds, so faces are only nearly flush.
fn noisy(shapes: &Shapes, rng: &mut Rng) -> Shapes {
    let mut ring = |r: &Vec<P>| -> Vec<P> {
        let mut near = |x: f64| x + rng.range(-1e-5, 1e-5);
        r.iter().map(|p| p.map(&mut near)).collect()
    };
    shapes
        .iter()
        .map(|(o, holes)| (ring(o), holes.iter().map(&mut ring).collect()))
        .collect()
}

fn is_solid(shapes: &Shapes, p: P) -> bool {
    let winding: i32 = shapes
        .iter()
        .map(|(o, holes)| {
            i32::from(inside(o, p)) - holes.iter().map(|h| i32::from(inside(h, p))).sum::<i32>()
        })
        .sum();
    winding >= 1
}

struct Truth {
    area: f64,
    solids: usize,
    holes: usize,
    /// Nothing narrower than 0.02 anywhere, so the counts are beyond doubt.
    clear: bool,
}

/// Cuts the plane into strips in which no two edges cross, so that every stretch of solid and of
/// air is a trapezoid. Areas are exact, and pieces are joined over the strip borders.
fn truth(shapes: &Shapes) -> Truth {
    let sides: Vec<(P, P)> = shapes
        .iter()
        .flat_map(|(o, holes)| std::iter::once(o).chain(holes))
        .flat_map(|r| (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()])))
        .collect();
    let mut ys: Vec<f64> = sides.iter().map(|s| s.0[1]).collect();
    for (i, (a, b)) in sides.iter().enumerate() {
        for (c, d) in &sides[i + 1..] {
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
            let den = u[0] * v[1] - u[1] * v[0];
            let w = [c[0] - a[0], c[1] - a[1]];
            let (t, s) = (
                (w[0] * v[1] - w[1] * v[0]) / den,
                (w[0] * u[1] - w[1] * u[0]) / den,
            );
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&s) {
                ys.push(a[1] + t * u[1]);
            }
        }
    }
    // Below and above everything there is air that joins what is open that way.
    ys.extend([-1e3, 1e3]);
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let mut out = Truth {
        area: 0.0,
        solids: 0,
        holes: 0,
        clear: true,
    };
    // Per strip: stretches as (solid, [left, right] at the bottom, the same at the top, group).
    let mut groups: Vec<usize> = Vec::new();
    fn root(groups: &mut [usize], mut i: usize) -> usize {
        while groups[i] != i {
            groups[i] = groups[groups[i]];
            i = groups[i];
        }
        i
    }
    // Solid or not, and the area.
    let mut kinds: Vec<(bool, f64)> = Vec::new();
    let mut below: Vec<(bool, P, usize)> = Vec::new();
    for strip in ys.windows(2) {
        let (lo, hi) = (strip[0], strip[1]);
        let mid = (lo + hi) / 2.0;
        let x_at =
            |s: &(P, P), y: f64| s.0[0] + (s.1[0] - s.0[0]) * (y - s.0[1]) / (s.1[1] - s.0[1]);
        let mut hits: Vec<&(P, P)> = sides
            .iter()
            .filter(|s| (s.0[1] > mid) != (s.1[1] > mid))
            .collect();
        hits.sort_by(|a, b| x_at(a, mid).total_cmp(&x_at(b, mid)));
        // Stretches: from side to side, equal neighbours joined.
        let mut runs: Vec<(bool, P, P)> = vec![(false, [-1e3; 2], [1e3; 2])];
        for pair in hits.windows(2) {
            let (l, r) = (x_at(pair[0], mid), x_at(pair[1], mid));
            if r - l < 1e-9 {
                continue;
            }
            let solid = is_solid(shapes, [(l + r) / 2.0, mid]);
            let start = [x_at(pair[0], lo), x_at(pair[0], hi)];
            let last = runs.last_mut().unwrap();
            if last.0 != solid {
                last.2 = start;
                runs.push((solid, start, [1e3; 2]));
            }
        }
        if let (true, Some(last)) = (runs.last().unwrap().0, hits.last()) {
            let end = [x_at(last, lo), x_at(last, hi)];
            runs.last_mut().unwrap().2 = end;
            runs.push((false, end, [1e3; 2]));
        }
        let mut here = Vec::new();
        for (solid, l, r) in runs {
            let width = (r[0] - l[0]).max(r[1] - l[1]);
            out.clear &= width >= 0.02 || hi - lo < 1e-6;
            let area = (hi - lo) * (r[0] - l[0] + r[1] - l[1]) / 2.0;
            out.area += if solid { area } else { 0.0 };
            let id = groups.len();
            groups.push(id);
            kinds.push((solid, area));
            for (kind, span, other) in &below {
                let shared = span[1].min(r[0]) - span[0].max(l[0]);
                if *kind == solid {
                    out.clear &= shared.abs() >= 0.02;
                    if shared > 1e-9 {
                        let (a, b) = (root(&mut groups, id), root(&mut groups, *other));
                        groups[a.max(b)] = a.min(b);
                    }
                }
            }
            here.push((solid, [l[1], r[1]], id));
        }
        // The outside left of the first strip and right of the last are one.
        let outside = here[here.len() - 1].2;
        let (a, b) = (root(&mut groups, here[0].2), root(&mut groups, outside));
        groups[a.max(b)] = a.min(b);
        below = here;
    }
    for i in 0..groups.len() {
        let of = root(&mut groups, i);
        if of != i {
            kinds[of].1 += kinds[i].1;
        }
    }
    for (i, &(is_solid_group, area)) in kinds.iter().enumerate().take(groups.len()) {
        if root(&mut groups, i) == i {
            out.clear &= area > 0.01;
            if is_solid_group {
                out.solids += 1;
            } else {
                out.holes += 1;
            }
        }
    }
    // The outside is air too.
    out.holes = out.holes.saturating_sub(1);
    out
}

/// What is wrong with the outlines of some generated bodies, if anything.
fn fault(shapes: &Shapes, truth: &Truth) -> Option<String> {
    let meshes: Vec<Mesh> = shapes.iter().map(|(o, h)| flat(o, h)).collect();
    let slice = cut(&bodies(&meshes));
    if !slice.unsound.is_empty() {
        return Some("torn".to_owned());
    }
    for c in &slice.chains {
        let own = &slice.samples[c.samples.clone()];
        if !c.closed {
            let ends = [own[0].p, own[own.len() - 1].p];
            return Some(format!("an open chain between {ends:?}"));
        }
        assert!(own.iter().all(|s| slice.chains[s.chain as usize] == *c));
    }
    let area: f64 = slice.chains.iter().map(|c| c.area).sum();
    if (area - truth.area).abs() > 0.03 {
        return Some(format!("an area of {area} for {}", truth.area));
    }
    for s in &slice.samples {
        let off = |d: f64| [s.p[0] + d * s.n[0], s.p[1] + d * s.n[1]];
        if slice.edges.solid(off(0.0029)) || !slice.edges.solid(off(-0.0029)) {
            return Some(format!("a sample off the outline: {s:?}"));
        }
        let gap = slice.edges.distance(s.p, Some(0), 1.0);
        if gap.is_none_or(|g| g > 1e-6) {
            return Some(format!("{gap:?} from a sample to its outline"));
        }
    }
    let holes = slice.chains.iter().filter(|c| c.is_hole()).count();
    let got = (slice.chains.len() - holes, holes);
    (truth.clear && got != (truth.solids, truth.holes)).then(|| {
        format!(
            "{got:?} outlines and holes for {:?}",
            (truth.solids, truth.holes)
        )
    })
}

#[test]
fn generated_bodies_join_into_the_true_outlines() {
    let (mut clear, mut faults) = (0, Vec::new());
    let cases = CASES;
    for case in 0..cases {
        let mut rng = Rng(case);
        let mut shapes = shapes((case % 4) as usize, &mut rng);
        let mut real = truth(&shapes);
        if case % 4 == 1 {
            shapes = noisy(&shapes, &mut rng);
        } else if case % 4 > 1 {
            // Bodies that only just meet, or only just miss, may be counted either way.
            for d in [-0.007, 0.007] {
                let grown: Shapes = shapes
                    .iter()
                    .map(|(o, h)| (grow(o, d), h.iter().map(|h| grow(h, -d)).collect()))
                    .collect();
                let other = truth(&grown);
                real.clear &= (other.solids, other.holes) == (real.solids, real.holes);
            }
        }
        if case % 8 > 3 {
            let by = [rng.range(0.0, 250.0), rng.range(0.0, 250.0)];
            shapes = placed(&shapes, rng.range(0.0, 360.0), by);
        }
        clear += usize::from(real.clear);
        faults.extend(fault(&shapes, &real).map(|f| format!("case {case}: {f}")));
    }
    let some = &faults[..faults.len().min(12)];
    assert!(faults.is_empty(), "{} of {cases}: {some:#?}", faults.len());
    assert!(clear as u64 > cases / 4, "only {clear} could be counted");
}

#[test]
fn rays_agree_with_a_slow_count_on_generated_bodies() {
    for case in 0..CASES / 5 {
        let mut rng = Rng(case + 10_000);
        let shapes = shapes((case % 4) as usize, &mut rng);
        let meshes: Vec<Mesh> = shapes.iter().map(|(o, h)| flat(o, h)).collect();
        let edges = cut(&bodies(&meshes)).edges;
        for _ in 0..40 {
            let p = [rng.range(-3.0, 18.0), rng.range(-3.0, 18.0)];
            let u = dir(rng.range(0.0, TAU).to_degrees());
            let solid = is_solid(&shapes, p);
            assert_eq!(edges.solid(p), solid, "case {case} at {p:?}");
            // Every place where the ray meets a side, then the first lasting change.
            let mut stops: Vec<f64> = shapes
                .iter()
                .flat_map(|(o, h)| std::iter::once(o).chain(h))
                .flat_map(|r| (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()])))
                .filter_map(|(a, b)| {
                    let v = [b[0] - a[0], b[1] - a[1]];
                    let w = [a[0] - p[0], a[1] - p[1]];
                    let den = u[0] * v[1] - u[1] * v[0];
                    let s = (w[0] * u[1] - w[1] * u[0]) / den;
                    let t = (w[0] * v[1] - w[1] * v[0]) / den;
                    ((0.0..=1.0).contains(&s) && t > 0.0).then_some(t)
                })
                .collect();
            stops.push(99.0);
            stops.sort_by(f64::total_cmp);
            // Too close to a side for the two to mean the same thing.
            if stops[0] < 0.004 {
                continue;
            }
            let mut want = None;
            for (i, pair) in stops.windows(2).enumerate() {
                let m = (pair[0] + pair[1]) / 2.0;
                let changed = is_solid(&shapes, [p[0] + m * u[0], p[1] + m * u[1]]) != solid;
                match want {
                    None if changed => want = Some((pair[0], i)),
                    Some((t, _)) if !changed && pair[0] - t < 0.003 => want = None,
                    Some((t, _)) if pair[0] - t > 0.003 => break,
                    _ => {}
                }
            }
            let want = want.map(|w| w.0).filter(|&t| t <= 12.0);
            let got = if solid {
                edges.exit(p, u, 12.0, 0)
            } else {
                edges.entry(p, u, 12.0)
            };
            match (got, want) {
                (None, None) => {}
                (Some(g), Some(w)) => {
                    let facing = g.n[0] * u[0] + g.n[1] * u[1];
                    assert!((facing > 0.0) == solid);
                    // A ray that grazes a side feels every rounding of its start.
                    let off = (g.dist - w).abs() * facing.abs();
                    assert!(off < 2e-7, "case {case}: {} for {w}", g.dist);
                }
                _ => panic!("case {case} from {p:?} along {u:?}: {got:?} for {want:?}"),
            }
        }
    }
}
#[test]
fn extreme_aspect_and_degenerate_inputs_never_oom_or_panic() {
    let huge_thin = [
        line([-9.5e4, 0.0], [9.5e4, 0.0], 0.5, 0.6, 1),
        line([-1.0e10, 0.0], [1.0e10, 0.0], 0.5, 0.6, 1),
        line([f64::NAN, 0.0], [1.0, 1.0], 0.5, 0.6, 1),
        line([5.0, 5.0], [5.0, 5.0], 0.5, 0.6, 1),
    ];
    let idx = LineIndex::new(&huge_thin);
    assert!(idx.disc_fill([0.0, 0.0], 0.5).is_finite());
    let degenerate_mesh = Mesh {
        verts: vec![
            [-9.5e4, 0.0, 0.0],
            [9.5e4, 0.0, 0.0],
            [0.0, 1e-4, 2.0],
            [1.0e12, 0.0, 1.0],
        ],
        tris: vec![[0, 1, 2], [0, 0, 2], [0, 1, 3]],
        paint: Vec::new(),
    };
    let slice = cut(&bodies(&[degenerate_mesh]));
    assert!(!slice.edges.solid([500.0, 500.0]));

    // Long diagonal segments coarsen Grid cells rather than blowing up ids.
    let diagonals: Vec<_> = (0..5_000)
        .map(|i| {
            let off = i as f64 * 1e-4;
            line([0.0, off], [1_000.0, 1_000.0 + off], 0.5, 0.4, 1)
        })
        .collect();
    let diag_idx = LineIndex::new(&diagonals);
    assert!(diag_idx.disc_fill([500.0, 500.0], 1.0).is_finite());

    // Huge multi-body outline perimeter hits MAX_LAYER_SAMPLES and marks the item unsound.
    let huge_boxes: Vec<_> = (0..60)
        .map(|i| {
            let d = i as f64 * 10.0;
            Mesh::block(
                [-9_500.0 + d, -9_500.0 + d, 0.0],
                [9_500.0 - d, 9_500.0 - d, 2.0],
            )
        })
        .collect();
    let huge_slice = cut(&bodies(&huge_boxes));
    assert!(huge_slice.unsound.contains(&0));
    assert!(huge_slice.samples.is_empty());

    // Clustered loose ends trip MAX_JOIN_STEPS instead of materializing O(N^2) pairs.
    let clustered = vec![[0.0, 0.0]; 1_000];
    assert!(super::outline::join(&clustered, &clustered, 0.05).is_none());

    // Stacked outer walls in paths-only mode cap per-cell wall lists and report notChecked.
    let mut gcode = String::from(
        "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;WIDTH:0.4\n;TYPE:Outer wall\n\
         G1 X0 Y0\nG1 X10 Y0 E0.2\nG1 X10 Y10 E0.2\nG1 X0 Y10 E0.2\nG1 X0 Y0 E0.2\n\
         ;LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\n;TYPE:Outer wall\n",
    );
    for i in 0..200 {
        let y = 5.0 + (i % 2) as f64 * 0.1;
        gcode.push_str(&format!("G1 X2 Y{y:.2}\nG1 X3 Y{y:.2} E0.03\n"));
    }
    let rep = super::check_fit(gcode.as_bytes(), &super::types::FitOptions::default()).unwrap();
    assert_eq!(rep.verdict, super::types::FitCheckVerdict::NotChecked);
}
