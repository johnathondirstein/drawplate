#![forbid(unsafe_code)]

//! Lane A. Painted areas and the spots they are checked at.
//!
//! A face painted in pieces is a tree. Each split node cuts its triangle into two to four smaller
//! ones at the middles of its sides. Which corner is which was worked out from the colours of our
//! own files over shared edges and verified across all 27 1-, 2- and 3-side split cases on
//! Snapmaker Orca 2.4.3, never from slicer code.

use super::types::{Body, Layer, NotChecked, PaintSample, Patch};
use std::collections::{BTreeMap, HashMap};

/// Samples per mm2, and the fewest a patch gets.
const DENSITY: f64 = 25.0;
const LEAST: usize = 60;
/// Samples for one plate. A surface too large for that is sampled thinner.
const MAX_SAMPLES: usize = 400_000;
/// Deepest split of one face, and the most pieces one face or one plate may unfold into.
const MAX_DEPTH: usize = 24;
const MAX_FACE_LEAVES: usize = 4_096;
const MAX_PLATE_LEAVES: usize = if cfg!(target_family = "wasm") {
    1_000_000
} else {
    4_000_000
};
/// Smallest painted area worth a word.
const SMALLEST_MM2: f64 = 0.05;
/// How far outside the surface a spot is tested for being buried.
const OUTSIDE_MM: f64 = 0.003;

/// One whole face side, in barycentric units. Every split halves it.
pub(super) const ONE: u32 = 1 << MAX_DEPTH;

/// A triangle inside a face: three corners by their share of the face's three corners.
type Tri = [[u32; 3]; 3];
type Point = [f64; 3];

const FACE: Tri = [[ONE, 0, 0], [0, ONE, 0], [0, 0, ONE]];

/// A paint string as a tree. `children` are in the order they are read.
#[derive(Debug)]
pub(super) enum Node {
    /// 0 is unpainted, else a filament slot.
    Leaf(u32),
    Split {
        sides: u8,
        special: u8,
        children: Vec<Node>,
    },
}

/// The string is read from its right-hand end, one hex digit per node.
pub(super) fn parse(raw: &str) -> Result<Node, String> {
    fn node(
        digits: &mut impl Iterator<Item = char>,
        depth: usize,
        leaves: &mut usize,
    ) -> Result<Node, String> {
        let mut next = || {
            digits
                .next()
                .and_then(|c| c.to_digit(16))
                .ok_or("a paint string ends early or is not hexadecimal".to_owned())
        };
        let code = next()?;
        let (sides, high) = ((code & 3) as u8, code >> 2);
        if sides == 0 {
            *leaves += 1;
            if *leaves > MAX_FACE_LEAVES {
                return Err("a paint string splits a face into too many pieces".to_owned());
            }
            let mut state = high;
            if state == 3 {
                loop {
                    let more = next()?;
                    state = state.saturating_add(more);
                    if more != 15 {
                        break;
                    }
                }
            }
            return Ok(Node::Leaf(state));
        }
        if depth >= MAX_DEPTH {
            return Err("a paint string splits a face too often".to_owned());
        }
        let children = (0..=sides)
            .map(|_| node(digits, depth + 1, leaves))
            .collect::<Result<_, _>>()?;
        Ok(Node::Split {
            sides,
            special: high as u8,
            children,
        })
    }
    let mut digits = raw.trim().chars().rev();
    let mut leaves = 0usize;
    let tree = node(&mut digits, 0, &mut leaves)?;
    // Zeros after the tree are padding. Anything else means it was misread.
    if digits.any(|c| c != '0') {
        return Err("a paint string has data after its tree".to_owned());
    }
    Ok(tree)
}

/// The smaller triangles of a split, in table order. The first child read is the last of these.
pub(super) fn children(tri: Tri, sides: u8, special: u8) -> Vec<Tri> {
    let s = usize::from(special) % 3;
    let (a, b, c) = (tri[s], tri[(s + 1) % 3], tri[(s + 2) % 3]);
    let mid = |p: [u32; 3], q: [u32; 3]| std::array::from_fn(|k| (p[k] + q[k]) / 2);
    let (ab, bc, ac) = (mid(a, b), mid(b, c), mid(a, c));
    match sides {
        1 => vec![[a, b, bc], [bc, c, a]],
        2 => vec![[a, ab, ac], [ab, b, ac], [b, c, ac]],
        _ => vec![[a, ab, ac], [ab, b, bc], [bc, c, ac], [ab, bc, ac]],
    }
}

/// The pieces of one face.
#[derive(Default)]
struct Pieces {
    /// Triangle and head.
    known: Vec<(Tri, u8)>,
    /// Painted with a filament slot above 4.
    slot: Vec<Tri>,
}

/// 0 for a slot the printer has no head for.
fn head_of(state: u32, own: u8) -> u8 {
    match state {
        0 => own,
        1..=4 => state as u8,
        _ => 0,
    }
}

fn pieces(node: &Node, tri: Tri, own: u8, out: &mut Pieces) {
    match node {
        Node::Leaf(state) => match head_of(*state, own) {
            0 => out.slot.push(tri),
            head => out.known.push((tri, head)),
        },
        Node::Split {
            sides,
            special,
            children: kids,
        } => {
            for (kid, at) in kids
                .iter()
                .zip(children(tri, *sides, *special).iter().rev())
            {
                pieces(kid, *at, own, out);
            }
        }
    }
}

/// One triangle of one head.
struct Leaf {
    p: [[f32; 3]; 3],
    body: u32,
    face: u32,
    area: f32,
    head: u8,
}

/// A mesh edge between two faces, or a normalized line inside one face.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LineKey {
    MeshEdge(u64, u64),
    FaceLine { face: u64, dx: i32, dy: i32, c: i64 },
}

/// Part of a side shared between leaves: a mesh edge, or a line inside one face.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Side {
    line: LineKey,
    head: u8,
    from: u32,
    to: u32,
    leaf: u32,
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Area that could not be told apart, and the largest spot of it.
#[derive(Default)]
struct Gap {
    area: f64,
    count: usize,
    largest: (f64, Point),
}

impl Gap {
    fn add(&mut self, corners: [Point; 3]) {
        let area = cross(corners).1;
        self.area += area;
        self.count += 1;
        if area > self.largest.0 {
            self.largest = (area, mean(corners));
        }
    }

    fn note(&self, what: &str, why: &str) -> Option<NotChecked> {
        let digits = usize::from(self.area < 10.0);
        (self.count > 0).then(|| {
            NotChecked::new(format!("{:.digits$} mm2 {what}", self.area), why)
                .at(self.count, self.largest.1)
        })
    }
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] - b[k])
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn times(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Unit normal and area of a triangle. A flat one has a zero normal.
fn cross([a, b, c]: [Point; 3]) -> (Point, f64) {
    let n = times(sub(b, a), sub(c, a));
    let length = dot(n, n).sqrt();
    if length > 0.0 {
        (n.map(|v| v / length), length / 2.0)
    } else {
        ([0.0; 3], 0.0)
    }
}

fn mean(corners: [Point; 3]) -> Point {
    std::array::from_fn(|k| (corners[0][k] + corners[1][k] + corners[2][k]) / 3.0)
}

fn corners(body: &Body, face: usize) -> [Point; 3] {
    body.tris[face].map(|v| body.verts[v as usize])
}

/// Only called when the model or the paths use more than one head. Samples buried inside another
/// body are left out: test that against the meshes, since no cut is at hand here.
pub(crate) fn paint_samples(
    bodies: &[Body],
    layers: &[Layer],
    lw: f64,
) -> (Vec<PaintSample>, Vec<Patch>, Vec<NotChecked>) {
    let mut notes = Vec::new();
    if layers.is_empty() {
        return Default::default();
    }
    let (leaves, patch_of, count) = patches_of(bodies, &mut notes);

    // Leaves of each patch, in the order they were made.
    let mut members = vec![Vec::new(); count];
    for (leaf, &patch) in patch_of.iter().enumerate() {
        members[patch as usize].push(leaf);
    }
    let areas: Vec<f64> = members
        .iter()
        .map(|m| m.iter().map(|&l| f64::from(leaves[l].area)).sum())
        .collect();
    let density = density(&areas);

    let items = bodies.iter().map(|b| b.item + 1).max().unwrap_or(0);
    let solids: Vec<Solid> = (0..items).map(|i| Solid::new(bodies, i)).collect();
    let cuts: Vec<f64> = layers.iter().map(Layer::cut).collect();
    let last = layers.len() - 1;

    let mut samples = Vec::new();
    let mut patches = Vec::new();
    let (mut thinned, mut skipped) = (Gap::default(), 0);
    let mut contested = Gap::default();
    for (number, mine) in members.iter().enumerate() {
        let total = areas[number];
        let wanted = wanted(total, density);
        if samples.len() + wanted > MAX_SAMPLES {
            skipped += 1;
            continue;
        }
        let first = &leaves[mine[0]];
        let item = bodies[first.body as usize].item;
        let each = total / wanted as f64;
        let id = patches.len() as u32;
        let from = samples.len();
        let (mut at, mut reached) = (0, f64::from(leaves[mine[0]].area));
        for k in 0..wanted {
            // Evenly by area along the patch, and inside a leaf by a fixed sequence.
            let target = (k as f64 + 0.5) * each;
            while reached < target && at + 1 < mine.len() {
                at += 1;
                reached += f64::from(leaves[mine[at]].area);
            }
            let leaf = &leaves[mine[at]];
            let p = leaf.p.map(|c| c.map(f64::from));
            let step = |a: f64| (0.5 + a * (k + 1) as f64).fract();
            let (mut u, mut v) = (step(0.754_877_666_246_692_8), step(0.569_840_290_998_053_2));
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let spot: Point = std::array::from_fn(|k| {
                p[0][k] + u * (p[1][k] - p[0][k]) + v * (p[2][k] - p[0][k])
            });
            // Nothing below the bed is printed.
            if spot[2] < -1e-6 {
                continue;
            }
            let body = &bodies[leaf.body as usize];
            let n = cross(corners(body, leaf.face as usize)).0;
            let outside: Point = std::array::from_fn(|k| spot[k] + OUTSIDE_MM * n[k]);
            if solids[body.item].holds(outside) {
                continue;
            }
            // Another part just behind the spot, and not in front of it, shares this surface.
            let inside: Point = std::array::from_fn(|k| spot[k] - OUTSIDE_MM * n[k]);
            let others = solids[body.item].others(inside, leaf.body);
            if others
                .iter()
                .any(|&o| bodies[o as usize].head != first.head)
            {
                contested.area += each;
                contested.count += 1;
                if contested.largest.0 == 0.0 {
                    contested.largest = (each, spot);
                }
                continue;
            }
            // With one head there is no question which. It is judged once.
            if others.iter().any(|&o| o > leaf.body) {
                continue;
            }
            let z = spot[2];
            let layer = if n[2] > 0.3 {
                cuts.partition_point(|&c| c < z).saturating_sub(1)
            } else if n[2] < -0.3 {
                cuts.partition_point(|&c| c <= z).min(last)
            } else {
                layers.partition_point(|l| l.top < z - 1e-6).min(last)
            };
            samples.push(PaintSample {
                p: spot.map(|v| v as f32),
                layer: layer as u32,
                patch: id,
                head: first.head,
                area: each as f32,
            });
        }
        let kept = &samples[from..];
        if kept.is_empty() {
            continue;
        }
        if each > (lw * lw).max(1.0 / DENSITY) {
            thinned.area += total;
            thinned.count += 1;
            if total > thinned.largest.0 {
                thinned.largest = (total, kept[0].p.map(f64::from));
            }
        }
        let centre: Point = std::array::from_fn(|k| {
            kept.iter().map(|s| f64::from(s.p[k])).sum::<f64>() / kept.len() as f64
        });
        let spot = kept
            .iter()
            .map(|s| s.p.map(f64::from))
            .min_by(|&a, &b| {
                let far = |p| dot(sub(p, centre), sub(p, centre));
                far(a).total_cmp(&far(b))
            })
            .unwrap_or(centre);
        patches.push(Patch {
            head: first.head,
            area: each * kept.len() as f64,
            size: size(bodies, &leaves, mine),
            item: item as u16,
            at: spot,
            crumb: false,
        });
    }
    mark_crumbs(&mut patches, &samples, lw);
    if contested.area >= SMALLEST_MM2 {
        notes.extend(contested.note(
            "where two parts share a surface",
            "they ask for different heads there, and which one wins has not been proven.",
        ));
    }
    notes.extend(thinned.note(
        "of large colored surfaces",
        "they are sampled thinly, so a small stray patch of another color in them could be missed.",
    ));
    if skipped > 0 {
        let mut note = NotChecked::new(
            "Some painted areas",
            "there are too many of them to check them all.",
        );
        note.count = skipped;
        notes.push(note);
    }
    (samples, patches, notes)
}

/// Cuts every face into pieces of one head and joins the pieces into patches. Returns the pieces,
/// the patch of each and the number of patches.
fn patches_of(bodies: &[Body], notes: &mut Vec<NotChecked>) -> (Vec<Leaf>, Vec<u32>, usize) {
    let mut leaves: Vec<Leaf> = Vec::new();
    let mut sides: Vec<Side> = Vec::new();
    let (mut slot, mut unread, mut too_many) = (Gap::default(), Gap::default(), Gap::default());
    let (mut points, mut faces) = (0u64, 0u64);
    for (number, body) in bodies.iter().enumerate() {
        // Some files give every triangle corners of its own, so corners are matched by place.
        let mut seen = HashMap::new();
        let ids: Vec<u64> = body
            .verts
            .iter()
            .map(|v| {
                let next = points + seen.len() as u64;
                *seen.entry(v.map(|c| (c + 0.0).to_bits())).or_insert(next)
            })
            .collect();
        points += seen.len() as u64;

        for face in 0..body.tris.len() {
            faces += 1;
            let [a, mut b, mut c] = body.tris[face];
            if body.swapped {
                std::mem::swap(&mut b, &mut c);
            }
            // The corners in the file's order, which paint strings count by.
            let order = [a, b, c];
            let p = order.map(|v| body.verts[v as usize]);
            if p.iter().all(|c| c[2] < -1e-6) {
                continue;
            }
            let area = cross(p).1;
            if area <= 0.0 {
                continue;
            }
            let place = |tri: Tri| -> [Point; 3] {
                tri.map(|w| {
                    std::array::from_fn(|k| {
                        (0..3).map(|i| f64::from(w[i]) * p[i][k]).sum::<f64>() / f64::from(ONE)
                    })
                })
            };
            let mut cut = Pieces::default();
            match body.paint.get(face).copied().unwrap_or(0) {
                0 => cut.known.push((FACE, body.head)),
                head @ 1..=4 => cut.known.push((FACE, head)),
                _ => {
                    let raw = body
                        .split
                        .binary_search_by_key(&(face as u32), |s| s.0)
                        .map(|i| &*body.split[i].1);
                    match raw.ok().map(parse) {
                        Some(Ok(tree)) => pieces(&tree, FACE, body.head, &mut cut),
                        _ => unread.add(p),
                    }
                }
            }
            cut.slot.iter().for_each(|&t| slot.add(place(t)));
            if leaves.len().saturating_add(cut.known.len()) > MAX_PLATE_LEAVES {
                for (tri, _) in cut.known {
                    too_many.add(place(tri));
                }
                continue;
            }
            for (tri, head) in cut.known {
                let at = place(tri);
                let leaf = leaves.len() as u32;
                leaves.push(Leaf {
                    p: at.map(|c| c.map(|v| v as f32)),
                    body: number as u32,
                    face: face as u32,
                    area: cross(at).1 as f32,
                    head,
                });
                for k in 0..3 {
                    let (u, v) = (tri[k], tri[(k + 1) % 3]);
                    let (line, along) = if let Some(axis) = (0..3).find(|&i| u[i] == 0 && v[i] == 0)
                    {
                        let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
                        let (x, y) = (ids[order[i] as usize], ids[order[j] as usize]);
                        // Counted from the lower corner, so both faces of an edge agree.
                        let high = if x < y { j } else { i };
                        (LineKey::MeshEdge(x.min(y), x.max(y)), high)
                    } else {
                        let (mut dx, mut dy) = (
                            i64::from(v[0]) - i64::from(u[0]),
                            i64::from(v[1]) - i64::from(u[1]),
                        );
                        let g = gcd(dx.unsigned_abs(), dy.unsigned_abs());
                        if g == 0 {
                            continue;
                        }
                        dx /= g as i64;
                        dy /= g as i64;
                        if dx < 0 || (dx == 0 && dy < 0) {
                            (dx, dy) = (-dx, -dy);
                        }
                        let c = dx * i64::from(u[1]) - dy * i64::from(u[0]);
                        let along = usize::from(dx == 0);
                        (
                            LineKey::FaceLine {
                                face: faces,
                                dx: dx as i32,
                                dy: dy as i32,
                                c,
                            },
                            along,
                        )
                    };
                    sides.push(Side {
                        line,
                        head,
                        from: u[along].min(v[along]),
                        to: u[along].max(v[along]),
                        leaf,
                    });
                }
            }
        }
    }
    notes.extend(slot.note(
        "painted with a filament slot above 4",
        "the printer has four heads and the model does not say which one prints it.",
    ));
    notes.extend(unread.note("of painted surface", "its paint could not be read."));
    notes.extend(too_many.note(
        "of painted surface",
        "the plate has too many painted pieces to check in full.",
    ));

    // Join pieces of one head whose sides overlap.
    sides.sort_unstable();
    let mut root: Vec<u32> = (0..leaves.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    let mut run: Option<(&Side, u32)> = None;
    for side in &sides {
        match &mut run {
            Some((first, to))
                if (first.line, first.head) == (side.line, side.head) && side.from < *to =>
            {
                let (a, b) = (find(&mut root, first.leaf), find(&mut root, side.leaf));
                root[a.max(b) as usize] = a.min(b);
                *to = (*to).max(side.to);
            }
            _ => run = Some((side, side.to)),
        }
    }
    let mut count = 0;
    let mut patch_of = vec![0u32; leaves.len()];
    for i in 0..leaves.len() {
        let top = find(&mut root, i as u32) as usize;
        if top == i {
            patch_of[i] = count;
            count += 1;
        } else {
            patch_of[i] = patch_of[top];
        }
    }
    (leaves, patch_of, count as usize)
}

fn wanted(area: f64, density: f64) -> usize {
    ((area * density).round() as usize).max(LEAST)
}

/// The full density, or the highest one that fits all patches into the sample limit.
fn density(areas: &[f64]) -> f64 {
    let total = |d: f64| areas.iter().map(|&a| wanted(a, d)).sum::<usize>();
    if total(DENSITY) <= MAX_SAMPLES {
        return DENSITY;
    }
    let (mut low, mut high) = (0.0, DENSITY);
    for _ in 0..30 {
        let middle = (low + high) / 2.0;
        if total(middle) <= MAX_SAMPLES {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Longer and shorter side of the smallest box around a patch, seen face on. A patch that wraps
/// round a body has no face, so its two longest extents stand in.
fn size(bodies: &[Body], leaves: &[Leaf], mine: &[usize]) -> [f64; 2] {
    let mut normal = [0.0; 3];
    let mut total = 0.0;
    for &l in mine {
        let leaf = &leaves[l];
        let n = cross(corners(&bodies[leaf.body as usize], leaf.face as usize)).0;
        let area = f64::from(leaf.area);
        normal = std::array::from_fn(|k| normal[k] + area * n[k]);
        total += area;
    }
    let points = || {
        mine.iter()
            .flat_map(|&l| leaves[l].p)
            .map(|p| p.map(f64::from))
    };
    let length = dot(normal, normal).sqrt();
    if length < 0.5 * total {
        let (low, high) = points().fold(([f64::MAX; 3], [f64::MIN; 3]), |(l, h), p| {
            (
                std::array::from_fn(|k| l[k].min(p[k])),
                std::array::from_fn(|k| h[k].max(p[k])),
            )
        });
        let mut sides = sub(high, low);
        sides.sort_by(|a, b| b.total_cmp(a));
        return [sides[0], sides[1]];
    }
    // Two directions across the face.
    let n = normal.map(|v| v / length);
    let aside = if n[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = times(n, aside);
    let u = u.map(|v| v / dot(u, u).sqrt());
    let v = times(n, u);
    let mut flat: Vec<[f64; 2]> = points().map(|p| [dot(p, u), dot(p, v)]).collect();
    smallest_box(&mut flat)
}

fn smallest_box(points: &mut Vec<[f64; 2]>) -> [f64; 2] {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    let turn = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut hull: Vec<[f64; 2]> = Vec::new();
    for pass in 0..2 {
        let from = hull.len();
        let each: Box<dyn Iterator<Item = &[f64; 2]>> = if pass == 0 {
            Box::new(points.iter())
        } else {
            Box::new(points.iter().rev())
        };
        for &p in each {
            while hull.len() >= from + 2
                && turn(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    let mut best = (f64::MAX, [0.0; 2]);
    // A very round outline has many sides that differ by nothing worth knowing.
    let stride = (hull.len() / 256).max(1);
    for i in (0..hull.len()).step_by(stride) {
        let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        if length <= 0.0 {
            continue;
        }
        let d = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
        let mut low = [f64::MAX; 2];
        let mut high = [f64::MIN; 2];
        for p in &hull {
            let q = [p[0] * d[0] + p[1] * d[1], p[1] * d[0] - p[0] * d[1]];
            low = std::array::from_fn(|k| low[k].min(q[k]));
            high = std::array::from_fn(|k| high[k].max(q[k]));
        }
        let [x, y] = [high[0] - low[0], high[1] - low[1]];
        if x * y < best.0 {
            best = (x * y, [x.max(y), x.min(y)]);
        }
    }
    best.1
}

/// Marks patches under one line width square that lie within two line widths of a bigger patch of
/// the same head on the same item.
fn mark_crumbs(patches: &mut [Patch], samples: &[PaintSample], lw: f64) {
    let small = |p: &Patch| p.area < lw * lw;
    if lw <= 0.0 || !patches.iter().any(small) {
        return;
    }
    let reach = 2.0 * lw;
    let cell = |p: [f32; 3]| p.map(|v| (f64::from(v) / reach).floor() as i32);
    let mut grid: BTreeMap<[i32; 3], Vec<usize>> = BTreeMap::new();
    for (i, s) in samples.iter().enumerate() {
        grid.entry(cell(s.p)).or_default().push(i);
    }
    let mut crumbs = vec![false; patches.len()];
    for s in samples {
        let id = s.patch as usize;
        let mine = &patches[id];
        if crumbs[id] || !small(mine) {
            continue;
        }
        let [x, y, z] = cell(s.p);
        crumbs[id] = (0..27).any(|k| {
            let near = [x + k / 9 - 1, y + k / 3 % 3 - 1, z + k % 3 - 1];
            grid.get(&near).is_some_and(|list| {
                list.iter().any(|&j| {
                    let other = &samples[j];
                    let theirs = &patches[other.patch as usize];
                    let d = sub(other.p.map(f64::from), s.p.map(f64::from));
                    theirs.head == mine.head
                        && theirs.item == mine.item
                        && theirs.area > mine.area
                        && dot(d, d) < reach * reach
                })
            })
        });
    }
    for (patch, crumb) in patches.iter_mut().zip(crumbs) {
        patch.crumb = crumb;
    }
}

/// All triangles of one item, gridded in X and Y, to ask whether a spot is inside it.
struct Solid<'a> {
    bodies: &'a [Body],
    low: [f64; 2],
    cell: f64,
    /// Lists of triangles by column and row.
    cells: HashMap<(usize, usize), Vec<(u32, u32)>>,
    /// The item is made of more than one body.
    several: bool,
}

impl<'a> Solid<'a> {
    fn new(bodies: &'a [Body], item: usize) -> Self {
        let mine = || bodies.iter().enumerate().filter(|(_, b)| b.item == item);
        let (low, high) =
            mine()
                .flat_map(|(_, b)| &b.verts)
                .fold(([f64::MAX; 2], [f64::MIN; 2]), |(l, h), v| {
                    (
                        [l[0].min(v[0]), l[1].min(v[1])],
                        [h[0].max(v[0]), h[1].max(v[1])],
                    )
                });
        let triangles: usize = mine().map(|(_, b)| b.tris.len()).sum();
        let span = [(high[0] - low[0]).max(0.0), (high[1] - low[1]).max(0.0)];
        let mut cell = (span[0] * span[1] / triangles.max(1) as f64)
            .sqrt()
            .clamp(0.25, 4.0);
        let range = |cell: f64, b: &Body, face: usize| {
            let p = corners(b, face);
            [0, 1].map(|k| {
                let min = p[0][k].min(p[1][k]).min(p[2][k]);
                let max = p[0][k].max(p[1][k]).max(p[2][k]);
                [min, max].map(|v| ((v - low[k]) / cell) as usize)
            })
        };
        // Long thin triangles reach many cells. Coarser cells keep the lists short.
        let cap = 8usize.saturating_mul(triangles).saturating_add(100_000);
        let max_cell = span[0].max(span[1]).max(4.0);
        loop {
            let entries = mine()
                .flat_map(|(_, b)| (0..b.tris.len()).map(move |f| range(cell, b, f)))
                .fold(0usize, |acc, [x, y]| {
                    let count = (x[1] - x[0] + 1).saturating_mul(y[1] - y[0] + 1);
                    acc.saturating_add(count)
                });
            if entries <= cap || cell >= max_cell {
                break;
            }
            cell *= 2.0;
        }
        let mut cells: HashMap<(usize, usize), Vec<(u32, u32)>> = HashMap::new();
        for (number, body) in mine() {
            for face in 0..body.tris.len() {
                let [x, y] = range(cell, body, face);
                for row in y[0]..=y[1] {
                    for column in x[0]..=x[1] {
                        cells
                            .entry((column, row))
                            .or_default()
                            .push((number as u32, face as u32));
                    }
                }
            }
        }
        Self {
            bodies,
            low,
            cell,
            cells,
            several: mine().nth(1).is_some(),
        }
    }

    /// True when `p` is inside the item.
    fn holds(&self, p: Point) -> bool {
        let mut winding = 0;
        self.crossings(p, |_, sign| winding += sign);
        winding >= 1
    }

    /// The bodies other than `own` that `p` is inside of.
    fn others(&self, p: Point, own: u32) -> Vec<u32> {
        let mut out = Vec::new();
        if !self.several {
            return out;
        }
        // Crossings come body by body, since that is the order the cells were filled in.
        let (mut body, mut winding) = (own, 0);
        self.crossings(p, |next, sign| {
            if next != body {
                if body != own && winding >= 1 {
                    out.push(body);
                }
                (body, winding) = (next, 0);
            }
            winding += sign;
        });
        if body != own && winding >= 1 {
            out.push(body);
        }
        out
    }

    /// Calls `hit` for every surface above `p`: 1 for leaving a body there, -1 for entering one.
    fn crossings(&self, p: Point, mut hit: impl FnMut(u32, i32)) {
        // Off any round number, so that a ray seldom runs along an edge.
        let q = [p[0] + 1.3e-7, p[1] + 0.7e-7];
        let at = [0, 1].map(|k| (q[k] - self.low[k]) / self.cell);
        if at[0] < 0.0 || at[1] < 0.0 {
            return;
        }
        let Some(list) = self.cells.get(&(at[0] as usize, at[1] as usize)) else {
            return;
        };
        for &(body, face) in list {
            let t = corners(&self.bodies[body as usize], face as usize);
            // The side of each edge, computed from the same end by both triangles that share it.
            let side = |a: Point, b: Point| {
                let (from, to, sign) = if (a[0], a[1]) <= (b[0], b[1]) {
                    (a, b, 1.0)
                } else {
                    (b, a, -1.0)
                };
                sign * ((to[0] - from[0]) * (q[1] - from[1]) - (to[1] - from[1]) * (q[0] - from[0]))
            };
            let s = [side(t[1], t[2]), side(t[2], t[0]), side(t[0], t[1])];
            let up = s.iter().all(|&v| v > 0.0);
            if !up && !s.iter().all(|&v| v < 0.0) {
                continue;
            }
            let total = s[0] + s[1] + s[2];
            let z = (s[0] * t[0][2] + s[1] * t[1][2] + s[2] * t[2][2]) / total;
            if z > p[2] {
                hit(body, if up { 1 } else { -1 });
            }
        }
    }
}
