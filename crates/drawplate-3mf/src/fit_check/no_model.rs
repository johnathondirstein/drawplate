#![forbid(unsafe_code)]

//! Lane C. The two rules that work on paths alone.

use super::brim::{bits, patches, smallest};
use super::group::{
    FACING, Place, Ring, Spot, TOL, along, dot, extent, groups, keep, median, narrow, note_full,
    place, span, wide,
};
use super::index::LineIndex;
use super::types::{
    Found, Line, LineKind, MAX_ROWS, NotChecked, Out, Paths, Row, STEP, Settings, Severity, Unit,
};
use super::walls::{PROBLEM, PROBLEM_MM};
use super::words::{Say, finding_of};
use std::collections::HashMap;

/// Always leaves a `not_checked` entry, so a check without a model can never end clean.
pub(crate) fn check(paths: &Paths, settings: &Settings, out: &mut Out) {
    brim(paths, out);
    if settings.fuzzy_skin {
        out.not_checked.push(NotChecked::new(
            "Overfilled walls",
            "fuzzy skin moves the walls on purpose.",
        ));
    } else {
        overfill(paths, settings, out);
        out.not_checked.push(NotChecked::new(
            "Some overfilled walls",
            "without the model only walls made of two outer lines can be judged.",
        ));
    }
    out.not_checked.push(NotChecked::new(
        "Lost details and closed or narrowed openings",
        "checking these needs the model. Add --project with the .3mf you sliced.",
    ));
}

fn is_wall(line: &Line) -> bool {
    matches!(line.kind, LineKind::Outer | LineKind::Overhang)
}

/// Outer wall lines that follow on each other and come back to their start within one line.
fn loops(lines: &[Line], lw: f64) -> Vec<Ring> {
    let mut out = Vec::new();
    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut close = |points: &mut Vec<[f64; 2]>| {
        if let [a, .., b] = points[..]
            && points.len() > 3
            && (a[0] - b[0]).hypot(a[1] - b[1]) <= lw
        {
            out.push(Ring::new(points));
        }
        points.clear();
    };
    for line in lines {
        let (a, b) = (wide(line.a), wide(line.b));
        let goes_on = is_wall(line)
            && points
                .last()
                .is_some_and(|p| (p[0] - a[0]).hypot(p[1] - a[1]) <= 0.01);
        if !goes_on {
            close(&mut points);
            if is_wall(line) {
                points.push(a);
            }
        }
        if is_wall(line) {
            points.push(b);
        }
    }
    close(&mut points);
    out
}

fn brim(paths: &Paths, out: &mut Out) {
    let Some(first) = paths.layers.first().filter(|_| !paths.brim.is_empty()) else {
        return;
    };
    let lw = paths.lw;
    let loops = loops(&paths.lines[first.lines.clone()], lw);
    let inside: Vec<_> = bits(&paths.brim, |p| {
        loops.iter().any(|l| l.holds(p)).then_some(0)
    })
    .collect();
    for (area, places, bit) in patches(&inside, lw).into_values() {
        let name = "opening";
        let place = Place {
            at: bit.at,
            z: span(&paths.layers, 0, 0),
            head: bit.head,
            places,
            opening: Some(name.to_owned()),
            ..Place::default()
        };
        let say = Say::Brim { name, area };
        out.findings.push(Found {
            track: None,
            item: 0,
            finding: finding_of(
                &say,
                Severity::Problem,
                &place,
                area,
                smallest(lw),
                Unit::Mm2,
            ),
        });
    }
}

/// Walls of two outer lines that lie closer together than one line is wide. Those cannot be the
/// two sides of a slot, so together they are one wall.
fn overfill(paths: &Paths, settings: &Settings, out: &mut Out) {
    let lw = paths.lw;
    let mut spots = Vec::new();
    let mut full = false;
    for (k, layer) in paths.layers.iter().enumerate().skip(1) {
        if full {
            break;
        }
        let lines = &paths.lines[layer.lines.clone()];
        let pairs = close_pairs(lines, lw, &mut full);
        if pairs.is_empty() {
            continue;
        }
        let index = LineIndex::new(lines);
        let loops = loops(lines, lw);
        for pair in pairs {
            let Pair {
                from,
                n,
                thick,
                line,
                first,
            } = pair;
            let air = |p| index.edge_gap(p, 0.03, |_| true).is_none();
            let opening = along(from, n, -0.08);
            // Air on both sides, and an opening on this one.
            if !loops.iter().any(|l| l.holds(opening))
                || !air(opening)
                || !air(along(from, n, thick + 0.08))
            {
                continue;
            }
            let middle = along(from, n, thick / 2.0);
            let laid = index.box_fill(middle, n, thick / 2.0 + 0.002, lw / 2.0);
            let unlabelled = |l: &Line| l.kind == LineKind::Unknown;
            if laid < (PROBLEM - TOL) * thick
                || laid - thick < PROBLEM_MM - TOL
                || index.edge_gap(middle, thick / 2.0, unlabelled).is_some()
            {
                continue;
            }
            let spot = Spot {
                row: Row {
                    p: narrow(from),
                    far: narrow(along(from, n, thick)),
                    layer: k as u32,
                    size: thick as f32,
                    amount: laid as f32,
                    gap: 0.0,
                    near_mm: 0.0,
                    far_mm: 0.0,
                    track: None,
                    item: 0,
                    // Only tells the two faces of the wall apart.
                    hole: first,
                },
                beside: [0.0; 2],
                head: line.head,
                unknown: false,
                other: None,
            };
            keep(&mut spots, &mut full, spot);
        }
    }

    let job = super::types::Job {
        paths,
        settings,
        items: &[],
        tracks: &[],
        patches: &[],
    };
    for group in groups(&spots, &paths.layers, lw) {
        let e = extent(&spots, &group, &paths.layers, lw);
        if e.high < 1.0 - TOL || e.long < 1.5 * lw - TOL {
            continue;
        }
        let of = |value: &dyn Fn(&Row) -> f64| median(group.iter().map(|&i| value(&spots[i].row)));
        let room = of(&|r| f64::from(r.size));
        let laid = of(&|r| f64::from(r.amount));
        let ratio = of(&|r| f64::from(r.amount) / f64::from(r.size));
        let mut place = place(&spots, std::slice::from_ref(&group), None, &job);
        let name = "opening";
        place.opening = Some(name.to_owned());
        let say = Say::Wall {
            name,
            room,
            laid,
            places: 1,
            z: place.z,
            arachne: settings.arachne,
        };
        out.findings.push(Found {
            track: None,
            item: 0,
            finding: finding_of(&say, Severity::Problem, &place, ratio, PROBLEM, Unit::Ratio),
        });
    }
    note_full(full, "Some overfilled walls", out);
}

/// Two outer lines side by side, seen from a spot on the outside of one of them.
struct Pair<'a> {
    from: [f64; 2],
    /// Towards the other line.
    n: [f64; 2],
    /// From outer edge to outer edge.
    thick: f64,
    line: &'a Line,
    /// The line comes before its partner in the file.
    first: bool,
}

/// Every spot, [`STEP`] apart, on an outer wall line that has another one nearly parallel to it
/// and closer than 0.95 line widths.
fn close_pairs<'a>(lines: &'a [Line], lw: f64, full: &mut bool) -> Vec<Pair<'a>> {
    const MAX_CELL_WALLS: usize = 64;
    let cell = |p: [f64; 2]| p.map(|x| super::group::cell(x, lw));
    let mut grid: HashMap<[i32; 2], Vec<u32>> = HashMap::new();
    let walls = || lines.iter().enumerate().filter(|(_, l)| is_wall(l));
    for (i, line) in walls() {
        for (p, _) in super::group::pieces(line.a, line.b, lw / 4.0) {
            let seen = grid.entry(cell(p)).or_default();
            if seen.last() != Some(&(i as u32)) {
                if seen.len() >= MAX_CELL_WALLS {
                    *full = true;
                } else {
                    seen.push(i as u32);
                }
            }
        }
    }
    let direction = |line: &Line| {
        let (a, b) = (wide(line.a), wide(line.b));
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        (len > 1e-6).then(|| ([(b[0] - a[0]) / len, (b[1] - a[1]) / len], len))
    };
    let mut out = Vec::new();
    let mut near: Vec<u32> = Vec::new();
    for (i, line) in walls() {
        let Some((d, _)) = direction(line) else {
            continue;
        };
        for (p, _) in super::group::pieces(line.a, line.b, STEP) {
            let [x, y] = cell(p);
            near.clear();
            for k in 0..9 {
                if let Some(seen) = grid.get(&[x + k % 3 - 1, y + k / 3 - 1]) {
                    near.extend(seen);
                }
            }
            near.sort_unstable();
            near.dedup();
            for &j in &near {
                let other = &lines[j as usize];
                let Some((e, len)) = direction(other).filter(|_| j as usize != i) else {
                    continue;
                };
                let a = wide(other.a);
                let r = [p[0] - a[0], p[1] - a[1]];
                let reach = dot(r, e);
                // Signed distance of `p` to the left of the other line.
                let side = e[0] * r[1] - e[1] * r[0];
                if dot(d, e).abs() < FACING
                    || !(0.0..=len).contains(&reach)
                    || side.abs() <= 0.02
                    || side.abs() >= 0.95 * lw
                {
                    continue;
                }
                let n = [e[1] * side.signum(), -e[0] * side.signum()];
                let half = f64::from(line.w) / 2.0;
                out.push(Pair {
                    from: along(p, n, -half),
                    n,
                    thick: side.abs() + half + f64::from(other.w) / 2.0,
                    line,
                    first: i < j as usize,
                });
                if out.len() >= MAX_ROWS {
                    *full = true;
                    return out;
                }
            }
        }
    }
    out
}
