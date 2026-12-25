#![forbid(unsafe_code)]

//! Lane C. Joins suspicious spots into findings, and measures how far a wall or gap runs up.
//!
//! A rule collects [`Spot`]s layer by layer. When every layer was seen, touching spots become one
//! group, and the height and length of a group decide what it is worth.

use super::types::{Job, Layer, LayerView, MAX_ROWS, NotChecked, Out, Row, STEP};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

/// Rounding allowance for every limit in mm or as a ratio. Rows are kept in f32, and a wall that
/// is exactly on a limit must not fall to either side by chance.
pub(crate) const TOL: f64 = 1e-4;
/// Cosine of 30 degrees: how far two faces may be from parallel and still face each other.
pub(crate) const FACING: f64 = 0.866_025_403_784_438_6;
/// Height a wall must be straight before it can locate another part.
pub(crate) const STRAIGHT: f64 = 1.0;

/// A row with what only its own layer could tell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spot {
    pub row: Row,
    /// Width and depth of the opening the spot lies beside. The depth of a closed opening comes
    /// from its track instead.
    pub beside: [f32; 2],
    /// Head of the nearest line, 0 when unknown.
    pub head: u8,
    /// A line without a label touches it, so no finding may rest on it.
    pub unknown: bool,
    /// The item across the gap, when that is a different one.
    pub other: Option<u16>,
}

impl Spot {
    /// The point across the opening, for a row whose `far` is through the wall behind it.
    pub fn across(&self) -> [f32; 2] {
        let row = &self.row;
        let through = [row.far[0] - row.p[0], row.far[1] - row.p[1]];
        let len = through[0].hypot(through[1]);
        if len < 1e-6 {
            return row.p;
        }
        let step = -self.beside[0] / len;
        [row.p[0] + step * through[0], row.p[1] + step * through[1]]
    }
}

pub(crate) fn wide([x, y]: [f32; 2]) -> [f64; 2] {
    [f64::from(x), f64::from(y)]
}

pub(crate) fn narrow([x, y]: [f64; 2]) -> [f32; 2] {
    [x as f32, y as f32]
}

/// `p` moved by `d` along `n`.
pub(crate) fn along(p: [f64; 2], n: [f64; 2], d: f64) -> [f64; 2] {
    [p[0] + n[0] * d, p[1] + n[1] * d]
}

pub(crate) fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

/// Adds a spot unless the rule has reached its cap. The rule reports `full` when it finishes.
pub(crate) fn keep<T>(spots: &mut Vec<T>, full: &mut bool, spot: T) {
    if spots.len() < MAX_ROWS {
        spots.push(spot);
    } else {
        *full = true;
    }
}

/// The note for a rule that reached its cap.
pub(crate) fn note_full(full: bool, what: &str, out: &mut Out) {
    if full {
        out.not_checked.push(NotChecked::new(
            what,
            "this plate has more suspicious spots than this check can hold, so the upper part was left out.",
        ));
    }
}

// ---------------------------------------------------------------------------------------------
// Straight up
// ---------------------------------------------------------------------------------------------

/// An unbroken height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stack {
    pub high: f64,
    /// The layers at hand ended before the stack did, so it may be taller.
    pub cut_short: bool,
}

/// Counts up and down from layer `at` for as long as `holds` says yes, inside `near`.
pub(crate) fn stacked(
    layers: &[Layer],
    near: Range<usize>,
    at: usize,
    holds: impl Fn(usize) -> bool,
) -> Stack {
    let mut out = Stack {
        high: 0.0,
        cut_short: false,
    };
    if !near.contains(&at) || !holds(at) {
        return out;
    }
    let low = (near.start..at)
        .rev()
        .take_while(|&k| holds(k))
        .last()
        .unwrap_or(at);
    let high = (at + 1..near.end)
        .take_while(|&k| holds(k))
        .last()
        .unwrap_or(at);
    out.high = layers[low..=high].iter().map(|l| l.h).sum();
    out.cut_short =
        (low == near.start && low > 0) || (high + 1 == near.end && near.end < layers.len());
    out
}

/// Height over which the item's outline passes within 0.05 mm of `p`, counted up and down from
/// this layer without a break, as far as the window reaches.
pub(crate) fn straight(at: &LayerView<'_>, p: [f64; 2], item: u16) -> f64 {
    let near = at.window.layers();
    stacked(&at.job.paths.layers, near, at.index, |k| {
        at.window.get(k).is_some_and(|slice| {
            !slice.unsound.contains(&item) && slice.edges.distance(p, Some(item), 0.05).is_some()
        })
    })
    .high
}

/// Height over which the gap at `p` still has its facing wall within 0.3 mm of `gap`. Gives a
/// side-open slot its depth. `n` points into the gap.
pub(crate) fn open_height(at: &LayerView<'_>, p: [f64; 2], n: [f64; 2], gap: f64) -> Stack {
    let near = at.window.layers();
    // The near wall may lean or bulge a little into the gap, so the ray starts away from it.
    let off = (gap / 2.0).min(0.3);
    let from = along(p, n, off);
    stacked(&at.job.paths.layers, near, at.index, |k| {
        at.window.get(k).is_some_and(|slice| {
            slice
                .edges
                .entry(from, n, gap - off + 0.3)
                .is_some_and(|hit| (hit.dist + off - gap).abs() <= 0.3)
        })
    })
}

/// What a sample on an outline looks out on.
pub(crate) enum Outlook {
    /// Nothing near enough to make an opening.
    Open,
    /// The gap belongs to the item: its width, and its depth when it is not closed all round.
    Opening { gap: f64, depth: f64 },
    /// Another item stands across the gap.
    Other { gap: f64, item: u16 },
    /// A side-open gap whose depth could not be followed far enough.
    Unsure { gap: f64 },
}

/// Looks from an outline sample into the air in front of it: up to 60 mm across a hole, up to
/// 12 mm across a slot that is open at the side.
pub(crate) fn outlook(
    at: &LayerView<'_>,
    p: [f64; 2],
    n: [f64; 2],
    item: u16,
    hole: bool,
) -> Outlook {
    let reach = if hole { 60.0 } else { 12.0 };
    let Some(hit) = at.slice.edges.entry(p, n, reach) else {
        return Outlook::Open;
    };
    let gap = hit.dist;
    let faces = dot(hit.n, n) <= -FACING;
    if hit.item != item {
        return if faces && gap <= 12.0 {
            Outlook::Other {
                gap,
                item: hit.item,
            }
        } else {
            Outlook::Open
        };
    }
    if hole {
        return Outlook::Opening { gap, depth: 0.0 };
    }
    if !faces {
        return Outlook::Open;
    }
    let depth = open_height(at, p, n, gap);
    if depth.high >= gap / 2.0 - TOL {
        Outlook::Opening {
            gap,
            depth: depth.high,
        }
    } else if depth.cut_short {
        Outlook::Unsure { gap }
    } else {
        Outlook::Open
    }
}

// ---------------------------------------------------------------------------------------------
// Along the wall
// ---------------------------------------------------------------------------------------------

/// Mean of every pair with its neighbours up to one line width each way. `None` is a sample
/// outside the thin stretch: the mean never reads past it. A stretch shorter than one line width
/// has no mean.
pub(crate) fn mean_along(
    values: &[Option<[f64; 2]>],
    closed: bool,
    lw: f64,
) -> Vec<Option<[f64; 2]>> {
    let n = values.len();
    let reach = ((lw / STEP).round() as usize).min(n.saturating_sub(1) / 2);
    let at = |i: usize, step: isize| -> Option<[f64; 2]> {
        let k = i as isize + step;
        if closed {
            values[k.rem_euclid(n as isize) as usize]
        } else {
            *values.get(usize::try_from(k).ok()?)?
        }
    };
    (0..n)
        .map(|i| {
            let mut sum = values[i]?;
            let mut count = 1;
            for sign in [-1, 1] {
                for step in 1..=reach as isize {
                    let Some([a, b]) = at(i, sign * step) else {
                        break;
                    };
                    sum = [sum[0] + a, sum[1] + b];
                    count += 1;
                }
            }
            (count as f64 * STEP >= lw - TOL).then(|| sum.map(|x| x / f64::from(count)))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------------------------

type Key = (u32, [i32; 3]);

/// Number of the cell that `x` falls in. Far outside of any bed all cells are one, so that a
/// broken number cannot run past the end.
pub(crate) fn cell(x: f64, size: f64) -> i32 {
    (x / size).floor().clamp(-1e9, 1e9) as i32
}

/// Numbers of the spots that belong together. Spots join when their cells touch, the point on
/// the other side of the wall or gap included, and never across items. Groups come in the order
/// of their first spot.
pub(crate) fn groups(spots: &[Spot], layers: &[Layer], lw: f64) -> Vec<Vec<usize>> {
    let tallest = layers.iter().map(|l| l.h).fold(0.0, f64::max);
    let cell = lw.max(1.01 * tallest);
    joined(spots.len(), cell, |i| {
        let row = &spots[i].row;
        let z = layers.get(row.layer as usize).map_or(0.0, |l| l.top);
        [row.p, row.far].map(|p| (u32::from(row.item), [f64::from(p[0]), f64::from(p[1]), z]))
    })
}

/// Joins things by the cells that their points fall in. Things of different kind never join.
pub(crate) fn joined<const N: usize>(
    count: usize,
    cell: f64,
    points: impl Fn(usize) -> [(u32, [f64; 3]); N],
) -> Vec<Vec<usize>> {
    let mut root: Vec<u32> = (0..count as u32).collect();
    fn top(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    let mut join = |a: u32, b: u32| {
        let (a, b) = (top(&mut root, a), top(&mut root, b));
        root[a.max(b) as usize] = a.min(b);
    };
    // The first thing in every cell stands for the cell.
    let mut cells: HashMap<Key, u32> = HashMap::new();
    for i in 0..count {
        for (kind, p) in points(i) {
            let key = (kind, p.map(|x| self::cell(x, cell)));
            join(*cells.entry(key).or_insert(i as u32), i as u32);
        }
    }
    for (&(kind, [x, y, z]), &i) in &cells {
        for d in 0..27 {
            let next = [x + d % 3 - 1, y + d / 3 % 3 - 1, z + d / 9 - 1];
            if let Some(&j) = cells.get(&(kind, next)) {
                join(i, j);
            }
        }
    }
    let mut out: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for i in 0..count {
        out.entry(top(&mut root, i as u32)).or_default().push(i);
    }
    out.into_values().collect()
}

/// How far some spots of a group reach.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Extent {
    /// The tallest unbroken stack of layers inside any 3 by 3 block of cells, in mm and layers.
    pub high: f64,
    pub layers: usize,
    /// Spots on the busier face, over the layers, times their distance.
    pub long: f64,
    /// Bottom of the first layer and top of the last.
    pub z: [f64; 2],
}

pub(crate) fn extent(spots: &[Spot], picked: &[usize], layers: &[Layer], lw: f64) -> Extent {
    let mut cells: BTreeMap<[i32; 2], BTreeSet<u32>> = BTreeMap::new();
    let mut faces: BTreeMap<(bool, Option<u32>), usize> = BTreeMap::new();
    let mut all = BTreeSet::new();
    for &i in picked {
        let row = &spots[i].row;
        let cell = row.p.map(|x| self::cell(f64::from(x), lw));
        cells.entry(cell).or_default().insert(row.layer);
        *faces.entry((row.hole, row.track)).or_default() += 1;
        all.insert(row.layer);
    }
    let (Some(&first), Some(&last)) = (all.first(), all.last()) else {
        return Extent::default();
    };
    let mut out = Extent {
        z: span(layers, first, last),
        long: *faces.values().max().unwrap_or(&0) as f64 / all.len() as f64 * STEP,
        ..Extent::default()
    };
    for &[x, y] in cells.keys() {
        let mut block: BTreeSet<u32> = BTreeSet::new();
        for d in 0..9 {
            if let Some(seen) = cells.get(&[x + d % 3 - 1, y + d / 3 - 1]) {
                block.extend(seen);
            }
        }
        let (mut high, mut count, mut before) = (0.0, 0, None);
        for k in block {
            if before != Some(k.wrapping_sub(1)) {
                (high, count) = (0.0, 0);
            }
            high += layers[k as usize].h;
            count += 1;
            before = Some(k);
            if high > out.high {
                (out.high, out.layers) = (high, count);
            }
        }
    }
    out
}

/// Bottom of one layer and top of another.
pub(crate) fn span(layers: &[Layer], first: u32, last: u32) -> [f64; 2] {
    let (first, last) = (&layers[first as usize], &layers[last as usize]);
    [(first.top - first.h).max(0.0), last.top]
}

pub(crate) fn median(values: impl Iterator<Item = f64>) -> f64 {
    percentile(values, 0.5)
}

/// Between two values it takes the point in between, in proportion.
pub(crate) fn percentile(values: impl Iterator<Item = f64>, share: f64) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let Some(last) = values.len().checked_sub(1) else {
        return 0.0;
    };
    let at = share * last as f64;
    let low = at.floor() as usize;
    let (a, b) = (values[low], values[(low + 1).min(last)]);
    if a == b { a } else { a + (b - a) * at.fract() }
}

/// The spot closest to the middle of a group: a real place on the part.
pub(crate) fn middle<'a>(spots: &'a [Spot], picked: &[usize]) -> &'a Spot {
    let row = |i: &usize| &spots[*i].row;
    let mid: [f64; 3] = std::array::from_fn(|k| {
        median(picked.iter().map(|i| match k {
            0 | 1 => f64::from(row(i).p[k]),
            _ => f64::from(row(i).layer),
        }))
    });
    let off = |i: &usize| {
        let r = row(i);
        // A layer counts little: it only settles which of many equal spots is taken.
        (f64::from(r.p[0]) - mid[0]).hypot(f64::from(r.p[1]) - mid[1])
            + 0.01 * (f64::from(r.layer) - mid[2]).abs()
    };
    let best = picked
        .iter()
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .copied()
        .unwrap_or(0);
    &spots[best]
}

// ---------------------------------------------------------------------------------------------
// Openings
// ---------------------------------------------------------------------------------------------

/// Where a finding is, in the words and numbers it reports.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Place {
    pub at: [f64; 2],
    pub z: [f64; 2],
    pub head: u8,
    pub places: usize,
    pub opening: Option<String>,
    pub track: Option<u32>,
    pub item: u16,
}

/// The smallest closed opening that some spots touch.
pub(crate) fn smallest_track(spots: &[Spot], picked: &[usize], job: &Job<'_>) -> Option<u32> {
    let area = |t: &u32| {
        job.tracks
            .get(*t as usize)
            .map_or(f64::MAX, |t| t.area.abs())
    };
    let tracks: BTreeSet<u32> = picked.iter().filter_map(|&i| spots[i].row.track).collect();
    tracks
        .into_iter()
        .min_by(|a, b| area(a).total_cmp(&area(b)))
}

/// Joins groups that lie beside the same opening: by track, or for a slot that is open at the
/// side, by touching it from either side. `across` gives the point on its other side.
fn by_opening(
    spots: &[Spot],
    groups: Vec<Vec<usize>>,
    job: &Job<'_>,
    across: impl Fn(&Spot) -> [f32; 2],
) -> Vec<(Option<u32>, Vec<Vec<usize>>)> {
    let mut closed: BTreeMap<u32, Vec<Vec<usize>>> = BTreeMap::new();
    let mut open: Vec<Vec<usize>> = Vec::new();
    for group in groups {
        match smallest_track(spots, &group, job) {
            Some(track) => closed.entry(track).or_default().push(group),
            None => open.push(group),
        }
    }
    let flat: Vec<(usize, usize)> = open
        .iter()
        .enumerate()
        .flat_map(|(g, group)| group.iter().map(move |&i| (g, i)))
        .collect();
    let layers = &job.paths.layers;
    let tallest = layers.iter().map(|l| l.h).fold(0.0, f64::max);
    let cell = (2.0 * job.paths.lw).max(1.01 * tallest);
    let touching = joined(flat.len(), cell, |k| {
        let spot = &spots[flat[k].1];
        let z = layers.get(spot.row.layer as usize).map_or(0.0, |l| l.top);
        [spot.row.p, across(spot)].map(|p| {
            (
                u32::from(spot.row.item),
                [f64::from(p[0]), f64::from(p[1]), z],
            )
        })
    });
    // Groups are whole already, so joining their spots can only join groups.
    let mut owner: Vec<usize> = (0..open.len()).collect();
    for set in touching {
        let mut members: BTreeSet<usize> = set.iter().map(|&k| owner[flat[k].0]).collect();
        if let Some(first) = members.pop_first() {
            for o in &mut owner {
                if members.contains(o) {
                    *o = first;
                }
            }
        }
    }
    let mut slots: BTreeMap<usize, Vec<Vec<usize>>> = BTreeMap::new();
    for (g, group) in open.into_iter().enumerate() {
        slots.entry(owner[g]).or_default().push(group);
    }
    closed
        .into_iter()
        .map(|(track, groups)| (Some(track), groups))
        .chain(slots.into_values().map(|groups| (None, groups)))
        .collect()
}

/// One entry per opening, with the groups that got its worst grade. The lowest grade is the worst.
/// Milder groups beside the same opening are left out: the worst one speaks for it.
pub(crate) fn worst_by_opening<G: Ord + Copy>(
    spots: &[Spot],
    told: Vec<(G, Vec<usize>)>,
    job: &Job<'_>,
    across: impl Fn(&Spot) -> [f32; 2],
) -> Vec<(G, Option<u32>, Vec<Vec<usize>>)> {
    // No two groups share a spot, so the first one names the group.
    let grades: BTreeMap<Option<usize>, G> =
        told.iter().map(|(g, i)| (i.first().copied(), *g)).collect();
    let groups = told.into_iter().map(|(_, group)| group).collect();
    let grade = |group: &Vec<usize>| grades.get(&group.first().copied()).copied();
    by_opening(spots, groups, job, across)
        .into_iter()
        .filter_map(|(track, mut groups)| {
            let worst = groups.iter().filter_map(grade).min()?;
            groups.retain(|g| grade(g) == Some(worst));
            Some((worst, track, groups))
        })
        .collect()
}

/// Name of an opening: that of its track, or the width of the gap.
pub(crate) fn opening_name(
    spots: &[Spot],
    picked: &[usize],
    track: Option<u32>,
    job: &Job<'_>,
) -> String {
    if let Some(track) = track.and_then(|t| job.tracks.get(t as usize))
        && !track.name.is_empty()
    {
        return track.name.clone();
    }
    if picked.iter().any(|&i| spots[i].row.hole) {
        return "opening".to_owned();
    }
    let gap = median(picked.iter().map(|&i| f64::from(spots[i].beside[0])));
    gap_name(gap)
}

pub(crate) fn gap_name(gap: f64) -> String {
    let digits = match gap {
        ..0.95 => 2,
        ..9.95 => 1,
        _ => 0,
    };
    format!("{gap:.digits$} mm gap between two walls")
}

/// The place of several groups beside one opening. `groups` must not be empty.
pub(crate) fn place(
    spots: &[Spot],
    groups: &[Vec<usize>],
    track: Option<u32>,
    job: &Job<'_>,
) -> Place {
    let biggest = groups
        .iter()
        .rev()
        .max_by_key(|g| g.len())
        .map_or(&[][..], Vec::as_slice);
    let all = groups.concat();
    let spot = middle(spots, biggest);
    let layer = |i: &usize| spots[*i].row.layer;
    let first = all.iter().map(layer).min().unwrap_or(0);
    let last = all.iter().map(layer).max().unwrap_or(0);
    Place {
        at: wide(spot.row.p),
        z: span(&job.paths.layers, first, last),
        head: spot.head,
        places: groups.len(),
        opening: Some(opening_name(spots, &all, track, job)),
        track,
        item: spot.row.item,
    }
}

/// One note for many groups: how many there are, and where the biggest is.
pub(crate) fn note_groups(
    spots: &[Spot],
    groups: &[Vec<usize>],
    layers: &[Layer],
    note: NotChecked,
    out: &mut Vec<NotChecked>,
) {
    if let Some(biggest) = groups.iter().rev().max_by_key(|g| g.len()) {
        let row = &middle(spots, biggest).row;
        let [x, y] = wide(row.p);
        let z = layers.get(row.layer as usize).map_or(0.0, |l| l.top);
        out.push(note.at(groups.len(), [x, y, z]));
    }
}

/// One note per pair of items with something suspicious between them.
pub(crate) fn note_between(spots: &[Spot], groups: &[Vec<usize>], job: &Job<'_>, out: &mut Out) {
    let mut pairs: BTreeMap<[u16; 2], Vec<Vec<usize>>> = BTreeMap::new();
    for group in groups {
        let Some(&first) = group.first() else {
            continue;
        };
        let (a, b) = (spots[first].row.item, spots[first].other);
        let b = b.unwrap_or(a);
        pairs
            .entry([a.min(b), a.max(b)])
            .or_default()
            .push(group.clone());
    }
    let name = |i: u16| {
        job.items
            .get(usize::from(i))
            .map_or("another part", |i| i.name.as_str())
    };
    for ([a, b], groups) in pairs {
        let what = format!("The gap between {} and {}", name(a), name(b));
        let note = NotChecked::new(what, "they are separate parts.");
        note_groups(
            spots,
            &groups,
            &job.paths.layers,
            note,
            &mut out.not_checked,
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Inside or outside
// ---------------------------------------------------------------------------------------------

/// A closed outline that answers quickly whether it holds a point.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ring {
    /// Sides by the rows they pass through.
    rows: Vec<Vec<[[f64; 2]; 2]>>,
    /// Height of a row: 1 mm, or more for an outline that no bed could hold.
    row: f64,
    low: [f64; 2],
    high: [f64; 2],
    area: f64,
}

impl Ring {
    pub fn new(points: &[[f64; 2]]) -> Self {
        let mut out = Self {
            low: [f64::MAX; 2],
            high: [f64::MIN; 2],
            ..Self::default()
        };
        for p in points {
            for k in 0..2 {
                out.low[k] = out.low[k].min(p[k]);
                out.high[k] = out.high[k].max(p[k]);
            }
        }
        let high = out.high[1] - out.low[1];
        let broken = points.iter().flatten().any(|x| !x.is_finite());
        if points.len() < 3 || broken || !high.is_finite() {
            return Self::default();
        }
        out.row = (high / 2000.0).max(1.0);
        let row = |y: f64| ((y - out.low[1]) / out.row).max(0.0) as usize;
        out.rows = vec![Vec::new(); row(out.high[1]) + 1];
        for (i, &a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            out.area += (a[0] * b[1] - a[1] * b[0]) / 2.0;
            for sides in &mut out.rows[row(a[1].min(b[1]))..=row(a[1].max(b[1]))] {
                sides.push([a, b]);
            }
        }
        out
    }

    /// Without a sign.
    pub fn area(&self) -> f64 {
        self.area.abs()
    }

    pub fn holds(&self, [x, y]: [f64; 2]) -> bool {
        if x < self.low[0] || x > self.high[0] || y < self.low[1] || y > self.high[1] {
            return false;
        }
        let Some(sides) = self.rows.get(((y - self.low[1]) / self.row) as usize) else {
            return false;
        };
        sides
            .iter()
            .filter(|[a, b]| {
                (a[1] > y) != (b[1] > y) && x < a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1])
            })
            .count()
            % 2
            == 1
    }
}

/// The middle points of a line cut into pieces no longer than `most`, and the length of each.
pub(crate) fn pieces(a: [f32; 2], b: [f32; 2], most: f64) -> impl Iterator<Item = ([f64; 2], f64)> {
    let (a, b) = (wide(a), wide(b));
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    // No bed holds a line this long. A broken file may ask for one and must not take forever.
    let count = (len / most).ceil().clamp(1.0, 20_000.0) as usize;
    (0..count).map(move |i| {
        let t = (i as f64 + 0.5) / count as f64;
        (
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
            len / count as f64,
        )
    })
}
