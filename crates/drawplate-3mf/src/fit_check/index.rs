#![forbid(unsafe_code)]

//! Lane B. Rays and boxes on exact outlines and lines.
//!
//! Solid or air is a matter of counting: every outline crossed on the way in adds one, every one
//! on the way out takes one off, and one or more means solid. Overlapping bodies need no joining
//! for that. Each item has a grid of its own, so parts that touch cannot mix up their counts.

use super::section::Loops;
use super::types::{Hit, Line};
use std::collections::BTreeMap;
use std::f64::consts::TAU;

type P = [f64; 2];

/// Gaps and slivers inside one item up to this wide are not real: bodies that touch in a drawing
/// come out of a file a little apart. Rays also start this far from their point, because most of
/// them start exactly on an outline.
pub(super) const TOUCH: f64 = 0.003;
const CELL: f64 = 1.0;
/// A plate has 73,000 cells. Only a broken file needs more, and it gets bigger cells instead.
const MAX_CELLS: f64 = 1_000_000.0;
/// Two bodies often share a face that runs straight through a point a rule asks about. This moves
/// the question off that face, in a direction hardly any face has.
const NUDGE: P = [1.27e-7, 0.83e-7];
/// Nothing on a plate is this far away. Whatever claims to be is left out, or it would need more
/// cells than there is memory.
pub(super) const FAR: f64 = 1e5;
/// Edges are also listed in cells they miss by this much, so rounding cannot lose one.
const SLACK: f64 = 1e-6;

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

pub(super) fn turn(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

pub(super) fn ahead(p: P, u: P, t: f64) -> P {
    [p[0] + t * u[0], p[1] + t * u[1]]
}

pub(super) fn far(a: P, b: P) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// Unit normal to the right of an edge. Material is on the left, so it points into the air.
pub(super) fn outward([a, b]: [P; 2]) -> P {
    let len = far(a, b);
    if len == 0.0 {
        [0.0, 0.0]
    } else {
        [(b[1] - a[1]) / len, (a[0] - b[0]) / len]
    }
}

/// `p` is on the left of `a -> b`. A point exactly on the edge counts as right, always.
fn left(a: P, b: P, p: P) -> bool {
    turn(sub(b, a), sub(p, a)) > 0.0
}

fn nudged(p: P) -> P {
    [p[0] + NUDGE[0], p[1] + NUDGE[1]]
}

/// How the count changes on the way from `p` to `q` because of one edge. Only signs are compared,
/// so a corner that two edges share is on the same side for both.
fn step(p: P, q: P, [a, b]: [P; 2]) -> i32 {
    let (sa, sb) = (left(p, q, a), left(p, q, b));
    if sa == sb || left(a, b, p) == left(a, b, q) {
        0
    } else if sa {
        1
    } else {
        -1
    }
}

/// Squares with the numbers of everything that passes through them.
#[derive(Debug, Default)]
struct Grid {
    at: P,
    cell: f64,
    cols: usize,
    rows: usize,
    start: Vec<u32>,
    ids: Vec<u32>,
}

impl Grid {
    fn new(items: impl Iterator<Item = [P; 2]> + Clone) -> Self {
        let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
        let real = |item: &[P; 2]| item.iter().flatten().all(|x| x.abs() <= FAR);
        for p in items.clone().filter(real).flatten() {
            for k in 0..2 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
        if low[0] > high[0] {
            return Self::default();
        }
        let n = items.clone().filter(real).count();
        if n == 0 {
            return Self::default();
        }
        let cap = 8usize.saturating_mul(n).saturating_add(100_000);
        let size = [high[0] - low[0] + 1.0, high[1] - low[1] + 1.0];
        let mut cell = CELL
            .max((size[0] * size[1] / MAX_CELLS).sqrt())
            .max(size[0].max(size[1]) / 4_000.0);
        let (mut grid, mut start) = loop {
            // An odd offset, so that round numbers do not end up on the borders and the centres.
            let at = [low[0] - 0.371_746_593 * cell, low[1] - 0.413_928_147 * cell];
            let count = |k: usize| ((high[k] + 0.01 - at[k]) / cell) as usize + 1;
            let grid = Self {
                at,
                cell,
                cols: count(0),
                rows: count(1),
                ..Self::default()
            };
            let mut start = vec![0u32; grid.cols * grid.rows + 1];
            let mut total = 0usize;
            for item in items.clone().filter(real) {
                grid.touched(item, SLACK, |c| {
                    start[c + 1] += 1;
                    total = total.saturating_add(1);
                });
            }
            if total <= cap || (grid.cols <= 1 && grid.rows <= 1) {
                break (grid, start);
            }
            cell *= 2.0;
        };
        for i in 1..start.len() {
            start[i] += start[i - 1];
        }
        let mut fill = start.clone();
        let mut ids = vec![0; start[start.len() - 1] as usize];
        for (i, item) in items.enumerate().filter(|(_, item)| real(item)) {
            grid.touched(item, SLACK, |c| {
                ids[fill[c] as usize] = i as u32;
                fill[c] += 1;
            });
        }
        (grid.start, grid.ids) = (start, ids);
        grid
    }

    /// Column or row, which may lie outside the grid.
    fn index(&self, k: usize, x: f64) -> isize {
        ((x - self.at[k]) / self.cell).floor() as isize
    }

    fn cell_at(&self, p: P) -> Option<[usize; 2]> {
        let c = usize::try_from(self.index(0, p[0])).ok()?;
        let r = usize::try_from(self.index(1, p[1])).ok()?;
        (c < self.cols && r < self.rows).then_some([c, r])
    }

    fn centre(&self, [c, r]: [usize; 2]) -> P {
        [
            self.at[0] + (c as f64 + 0.5) * self.cell,
            self.at[1] + (r as f64 + 0.5) * self.cell,
        ]
    }

    fn ids(&self, cell: usize) -> &[u32] {
        &self.ids[self.start[cell] as usize..self.start[cell + 1] as usize]
    }

    /// Every cell that the straight line from `a` to `b` comes within `slack` of, once.
    fn touched(&self, [a, b]: [P; 2], slack: f64, mut on: impl FnMut(usize)) {
        if self.rows == 0 {
            return;
        }
        let d = sub(b, a);
        let rows = self.index(1, a[1].min(b[1]) - slack).max(0)
            ..=self
                .index(1, a[1].max(b[1]) + slack)
                .min(self.rows as isize - 1);
        for r in rows {
            // The part of the line inside this row.
            let low = self.at[1] + r as f64 * self.cell - slack;
            let mut part = [0.0, 1.0];
            clip(&mut part, a[1], d[1], low, low + self.cell + 2.0 * slack);
            let x = part.map(|t| a[0] + t * d[0]);
            let cols = self.index(0, x[0].min(x[1]) - slack).max(0)
                ..=self
                    .index(0, x[0].max(x[1]) + slack)
                    .min(self.cols as isize - 1);
            for c in cols {
                on(r as usize * self.cols + c as usize);
            }
        }
    }

    /// The numbers in all cells that touch a square, each number once.
    fn within(&self, p: P, reach: f64) -> Vec<u32> {
        let mut out = Vec::new();
        if self.rows == 0 {
            return out;
        }
        let span = |k: usize, count: usize| {
            self.index(k, p[k] - reach).max(0)..=self.index(k, p[k] + reach).min(count as isize - 1)
        };
        let mut cells = 0;
        for r in span(1, self.rows) {
            for c in span(0, self.cols) {
                out.extend(self.ids(r as usize * self.cols + c as usize));
                cells += 1;
            }
        }
        if cells > 1 {
            out.sort_unstable();
            out.dedup();
        }
        out
    }
}

/// Narrows the stretch `t` to where `x + t * d` lies between `low` and `high`. An empty stretch
/// has its end before its start.
fn clip(t: &mut [f64; 2], x: f64, d: f64, low: f64, high: f64) {
    if d.abs() < 1e-12 {
        if x < low || x > high {
            *t = [1.0, 0.0];
        }
        return;
    }
    let (a, b) = ((low - x) / d, (high - x) / d);
    t[0] = t[0].max(a.min(b));
    t[1] = t[1].min(a.max(b));
}

/// What a ray meets, in order.
enum Met {
    /// Distance, change of the count, edge.
    Edge(f64, i32, u32),
    /// Nothing else up to here.
    Clear(f64),
}

/// The outlines of one item, and which parts of them are buried in another of its bodies.
#[derive(Debug)]
pub(super) struct Shell {
    pub item: u16,
    pub edges: Vec<[P; 2]>,
    /// The parts of an edge that face air, for edges that do not do so all along.
    pub parts: BTreeMap<u32, Vec<[P; 2]>>,
    grid: Grid,
    /// The count at the centre of every cell.
    centres: Vec<i16>,
}

impl Shell {
    pub fn new(item: u16, loops: &Loops) -> Self {
        let mut edges = Vec::with_capacity(loops.points.len());
        for ring in loops.iter() {
            edges.extend((0..ring.len()).map(|i| [ring[i], ring[(i + 1) % ring.len()]]));
        }
        let grid = Grid::new(edges.iter().copied());
        let mut shell = Self {
            item,
            edges,
            parts: BTreeMap::new(),
            grid,
            centres: Vec::new(),
        };
        shell.count_centres();
        shell
    }

    /// Walks along the middle of every row, from the air on the left.
    fn count_centres(&mut self) {
        let grid = &self.grid;
        let mut change = vec![0i32; grid.cols * grid.rows];
        for &[a, b] in &self.edges {
            let rows = grid.index(1, a[1].min(b[1])).max(0)
                ..=grid.index(1, a[1].max(b[1])).min(grid.rows as isize - 1);
            for r in rows {
                let r = r as usize;
                let y = grid.centre([0, r])[1];
                let enters = a[1] > y;
                if enters == (b[1] > y) {
                    continue;
                }
                let x = a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]);
                let guess = ((x - grid.at[0]) / grid.cell - 0.5).ceil();
                // The first centre past the edge, by the same test that `step` uses.
                let past = |c: usize| left(a, b, grid.centre([c, r])) == enters;
                let mut c = guess.max(0.0) as usize;
                while c > 0 && past(c - 1) {
                    c -= 1;
                }
                while c < grid.cols && !past(c) {
                    c += 1;
                }
                if c < grid.cols {
                    change[r * grid.cols + c] += if enters { 1 } else { -1 };
                }
            }
        }
        for row in change.chunks_mut(grid.cols.max(1)) {
            for c in 1..row.len() {
                row[c] += row[c - 1];
            }
        }
        self.centres = change
            .into_iter()
            .map(|w| w.clamp(-30_000, 30_000) as i16)
            .collect();
    }

    pub fn count(&self, p: P) -> i32 {
        let Some(cell) = self.grid.cell_at(p) else {
            return 0;
        };
        let (from, cell) = (self.grid.centre(cell), cell[1] * self.grid.cols + cell[0]);
        let changes = self.grid.ids(cell).iter();
        i32::from(self.centres[cell])
            + changes
                .map(|&i| step(from, p, self.edges[i as usize]))
                .sum::<i32>()
    }

    /// Edges that may come within `slack` of another edge. Some appear more than once.
    pub fn beside(&self, edge: [P; 2], slack: f64, mut on: impl FnMut(u32, [P; 2])) {
        let [a, b] = edge;
        let low = [a[0].min(b[0]) - slack, a[1].min(b[1]) - slack];
        let high = [a[0].max(b[0]) + slack, a[1].max(b[1]) + slack];
        self.grid.touched(edge, slack, |cell| {
            for &i in self.grid.ids(cell) {
                let [c, d] = self.edges[i as usize];
                if (0..2).all(|k| c[k].min(d[k]) <= high[k] && c[k].max(d[k]) >= low[k]) {
                    on(i, [c, d]);
                }
            }
        });
    }

    /// Follows a ray until `on` returns true or `reach` is passed.
    fn follow(&self, p: P, u: P, reach: f64, mut on: impl FnMut(Met) -> bool) {
        let grid = &self.grid;
        let mut inside = [0.0, reach];
        for (k, count) in [grid.cols, grid.rows].into_iter().enumerate() {
            let high = grid.at[k] + count as f64 * grid.cell;
            clip(&mut inside, p[k], u[k], grid.at[k], high);
        }
        if inside[0] > inside[1] || grid.rows == 0 {
            on(Met::Clear(reach));
            return;
        }
        let first = ahead(p, u, inside[0]);
        let index = |k: usize, count: usize| grid.index(k, first[k]).clamp(0, count as isize - 1);
        let mut cell = [index(0, grid.cols), index(1, grid.rows)];
        let mut from = f64::MIN;
        let mut met: Vec<(f64, i32, u32)> = Vec::new();
        loop {
            // Where the ray leaves this cell, and over which side.
            let border = |k: usize| {
                let side = cell[k] + isize::from(u[k] > 0.0);
                if u[k] == 0.0 {
                    f64::MAX
                } else {
                    (grid.at[k] + side as f64 * grid.cell - p[k]) / u[k]
                }
            };
            let borders = [border(0), border(1)];
            let over = usize::from(borders[1] < borders[0]);
            let to = borders[over].min(inside[1]);
            met.clear();
            for &i in grid.ids(cell[1] as usize * grid.cols + cell[0] as usize) {
                let [a, b] = self.edges[i as usize];
                let (qa, qb) = (turn(u, sub(a, p)), turn(u, sub(b, p)));
                let enters = qa > 0.0;
                // Going in ends on the left of the edge, so a ray that is there already has it
                // behind.
                if enters == (qb > 0.0) || left(a, b, p) == enters {
                    continue;
                }
                let t = (turn(sub(a, p), sub(b, a)) / turn(u, sub(b, a))).max(0.0);
                // The next cell lists the edges on the border too.
                if t > from && t <= to {
                    met.push((t, if enters { 1 } else { -1 }, i));
                }
            }
            met.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
            for &(t, change, i) in &met {
                if on(Met::Edge(t, change, i)) {
                    return;
                }
            }
            if to >= inside[1] {
                on(Met::Clear(reach));
                return;
            }
            if on(Met::Clear(to)) {
                return;
            }
            from = to;
            cell[over] += if u[over] > 0.0 { 1 } else { -1 };
            if cell[over] < 0 || cell[over] >= [grid.cols, grid.rows][over] as isize {
                on(Met::Clear(reach));
                return;
            }
        }
    }

    /// The first place where solid becomes air, or the other way round, and stays so for more
    /// than [`TOUCH`]. A ray that starts on the other side already has its answer at 0.
    fn change(&self, p: P, u: P, reach: f64, to_solid: bool) -> Option<Hit> {
        let start = nudged(ahead(p, u, TOUCH));
        let mut count = self.count(start);
        if (count >= 1) == to_solid {
            return Some(Hit {
                dist: 0.0,
                n: if to_solid { [-u[0], -u[1]] } else { u },
                item: self.item,
            });
        }
        let mut found: Option<(f64, u32)> = None;
        self.follow(start, u, reach, |met| {
            let (Met::Edge(t, ..) | Met::Clear(t)) = met;
            if found.is_some_and(|(at, _)| t - at >= TOUCH) {
                return true;
            }
            if let Met::Edge(t, change, i) = met {
                count += change;
                if (count >= 1) == to_solid {
                    found.get_or_insert((t, i));
                } else {
                    found = None;
                }
            }
            false
        });
        let (t, i) = found?;
        (t + TOUCH <= reach).then(|| Hit {
            dist: t + TOUCH,
            n: outward(self.edges[i as usize]),
            item: self.item,
        })
    }

    fn distance(&self, p: P, reach: f64) -> Option<f64> {
        let mut near = f64::MAX;
        let mut radius = reach.min(self.grid.cell);
        loop {
            for i in self.grid.within(p, radius) {
                match self.parts.get(&i) {
                    None => near = near.min(to_line(p, self.edges[i as usize])),
                    Some(parts) => {
                        for &part in parts {
                            near = near.min(to_line(p, part));
                        }
                    }
                }
            }
            if near <= radius || radius >= reach {
                return (near <= reach).then_some(near);
            }
            radius = (2.0 * radius).min(reach);
        }
    }
}

/// Distance from a point to a straight piece.
fn to_line(p: P, [a, b]: [P; 2]) -> f64 {
    let d = sub(b, a);
    let long = dot(d, d);
    let t = if long > 0.0 {
        (dot(sub(p, a), d) / long).clamp(0.0, 1.0)
    } else {
        0.0
    };
    far(p, ahead(a, d, t))
}

/// The outline edges of one layer. The default is an empty layer, all air. An item whose surface
/// is torn at this height is not in it.
#[derive(Debug, Default)]
pub(crate) struct EdgeIndex {
    shells: Vec<Shell>,
}

impl EdgeIndex {
    /// `shells` must come with items rising.
    pub(super) fn new(shells: Vec<Shell>) -> Self {
        Self { shells }
    }

    fn shell(&self, item: u16) -> Option<&Shell> {
        let at = self.shells.binary_search_by_key(&item, |s| s.item).ok()?;
        Some(&self.shells[at])
    }

    /// Inside any item.
    pub fn solid(&self, p: P) -> bool {
        self.shells.iter().any(|s| s.count(nudged(p)) >= 1)
    }

    /// Inside this item, whatever touches or overlaps it.
    pub fn solid_in(&self, p: P, item: u16) -> bool {
        self.shell(item).is_some_and(|s| s.count(nudged(p)) >= 1)
    }

    /// Distance from `p` until this item ends. Another item behind the face does not count, so a
    /// thin wall stays thin where two parts touch. `u` has length 1. 0 when `p` is not in the
    /// item, or on its outline with `u` pointing out.
    pub fn exit(&self, p: P, u: P, reach: f64, item: u16) -> Option<Hit> {
        match self.shell(item) {
            Some(shell) => shell.change(p, u, reach, false),
            None => Some(Hit {
                dist: 0.0,
                n: u,
                item,
            }),
        }
    }

    /// Distance from `p` until any item begins. `Hit::item` says which. `u` has length 1. 0 when
    /// something solid is there already, such as another item that touches this one.
    pub fn entry(&self, p: P, u: P, reach: f64) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        for shell in &self.shells {
            let reach = best.map_or(reach, |b| b.dist);
            if let Some(hit) = shell.change(p, u, reach, true)
                && best.is_none_or(|b| hit.dist < b.dist)
            {
                best = Some(hit);
            }
        }
        best
    }

    /// Distance to the nearest outline of one item, or of any, if it is within `reach`. Walls
    /// buried inside another body of the same item are no outline.
    pub fn distance(&self, p: P, item: Option<u16>, reach: f64) -> Option<f64> {
        let shells = self
            .shells
            .iter()
            .filter(|s| item.is_none_or(|i| i == s.item));
        shells
            .filter_map(|s| s.distance(p, reach))
            .min_by(f64::total_cmp)
    }

    /// Solid area of any item inside a circle, from 24 rays.
    pub fn disc_solid(&self, c: P, r: f64) -> f64 {
        const RAYS: usize = 24;
        let c = nudged(c);
        let mut sum = 0.0;
        let mut solid: Vec<[f64; 2]> = Vec::new();
        for k in 0..RAYS {
            // Half a step off the axes, along which most walls run.
            let angle = TAU * (k as f64 + 0.5) / RAYS as f64;
            let u = [angle.cos(), angle.sin()];
            solid.clear();
            for shell in &self.shells {
                let mut count = shell.count(c);
                let mut since = (count >= 1).then_some(0.0);
                shell.follow(c, u, r, |met| {
                    if let Met::Edge(t, change, _) = met {
                        count += change;
                        if count < 1 {
                            solid.extend(since.take().map(|s| [s, t]));
                        } else if since.is_none() {
                            since = Some(t);
                        }
                    }
                    false
                });
                solid.extend(since.map(|s| [s, r]));
            }
            sum += joined(&mut solid)
                .map(|[a, b]| (b * b - a * a) / 2.0)
                .sum::<f64>();
        }
        sum * TAU / RAYS as f64
    }
}

/// Stretches in rising order, with the ones that overlap or meet made into one.
fn joined(spans: &mut [[f64; 2]]) -> impl Iterator<Item = [f64; 2]> + '_ {
    spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    let mut at = 0;
    std::iter::from_fn(move || {
        let [from, mut to] = *spans.get(at)?;
        at += 1;
        while let Some(next) = spans.get(at)
            && next[0] <= to + 1e-9
        {
            to = to.max(next[1]);
            at += 1;
        }
        Some([from, to])
    })
}

/// Lines wider than this are kept apart. They are misread or very rare, and one of them would
/// make every search on the layer wide.
const WIDE: f64 = 2.0;

/// The lines of one layer: part lines with `Unknown` among them, or support lines.
#[derive(Debug)]
pub(crate) struct LineIndex<'a> {
    pub lines: &'a [Line],
    grid: Grid,
    /// Half the width of the widest line in the grid.
    margin: f64,
    wide: Vec<u32>,
}

fn ends(line: &Line) -> [P; 2] {
    [line.a.map(f64::from), line.b.map(f64::from)]
}

impl<'a> LineIndex<'a> {
    pub fn new(lines: &'a [Line]) -> Self {
        let width = |l: &Line| f64::from(l.w.max(l.v));
        let normal = lines.iter().map(width).filter(|&w| w <= WIDE);
        Self {
            lines,
            // The numbers in the grid are places in `lines`, so wide ones are in it as well.
            grid: Grid::new(lines.iter().map(ends)),
            margin: normal.fold(0.0, f64::max) / 2.0,
            wide: (0..lines.len() as u32)
                .filter(|&i| width(&lines[i as usize]) > WIDE)
                .collect(),
        }
    }

    /// Every line that may come within `reach` of `p`, once.
    fn near(&self, p: P, reach: f64) -> impl Iterator<Item = &'a Line> + '_ {
        let mut ids = self.grid.within(p, reach);
        if !self.wide.is_empty() {
            ids.extend(&self.wide);
            ids.sort_unstable();
            ids.dedup();
        }
        ids.into_iter().map(|i| &self.lines[i as usize])
    }

    /// Distance to the edge of the nearest line that `keep` accepts, and that line's head.
    /// Negative means under plastic. `None` when none is within `reach`.
    pub fn edge_gap(&self, p: P, reach: f64, keep: impl Fn(&Line) -> bool) -> Option<(f64, u8)> {
        self.near(p, reach + self.margin)
            .filter(|l| keep(l))
            .map(|l| (to_line(p, ends(l)) - f64::from(l.w) / 2.0, l.head))
            .filter(|g| g.0 <= reach)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Plastic across a box, in mm of solid wall. `n` points across the wall, `half_t` is half
    /// the box along `n` and `half_l` half of it along the wall.
    pub fn box_fill(&self, c: P, n: P, half_t: f64, half_l: f64) -> f64 {
        let along = [-n[1], n[0]];
        let plastic: f64 = self
            .near(c, half_t.hypot(half_l))
            .map(|l| {
                let [a, b] = ends(l);
                let (from, d) = (sub(a, c), sub(b, a));
                let mut part = [0.0, 1.0];
                clip(&mut part, dot(from, n), dot(d, n), -half_t, half_t);
                clip(&mut part, dot(from, along), dot(d, along), -half_l, half_l);
                f64::from(l.v) * far(a, b) * (part[1] - part[0]).max(0.0)
            })
            .sum();
        plastic / (2.0 * half_l)
    }

    /// Plastic inside a circle, in mm2 of solid.
    pub fn disc_fill(&self, c: P, r: f64) -> f64 {
        self.near(c, r)
            .map(|l| {
                let [a, b] = ends(l);
                let len = far(a, b);
                if len == 0.0 {
                    return 0.0;
                }
                let [from, to] = chord(c, r, a, sub(b, a).map(|x| x / len)).unwrap_or_default();
                f64::from(l.v) * (to.min(len) - from.max(0.0)).max(0.0)
            })
            .sum()
    }

    /// Length of a ray that lies under rounded lines, overlaps counted once, and where the first
    /// covered stretch from `p` ends (0 when the ray starts in air). `u` has length 1.
    pub fn covered(&self, p: P, u: P, reach: f64) -> (f64, f64) {
        let mut ids: Vec<u32> = self.wide.clone();
        self.grid
            .touched([p, ahead(p, u, reach)], self.margin, |cell| {
                ids.extend(self.grid.ids(cell));
            });
        ids.sort_unstable();
        ids.dedup();
        let mut spans: Vec<[f64; 2]> = ids
            .iter()
            .filter_map(|&i| under(&self.lines[i as usize], p, u))
            .map(|[a, b]| [a.max(0.0), b.min(reach)])
            .filter(|[a, b]| b > a)
            .collect();
        let (mut sum, mut first) = (0.0, 0.0);
        for [a, b] in joined(&mut spans) {
            sum += b - a;
            if a <= 1e-9 {
                first = b;
            }
        }
        (sum, first)
    }
}

/// Where the straight line `p + t u` is inside a circle.
fn chord(c: P, r: f64, p: P, u: P) -> Option<[f64; 2]> {
    let from = sub(c, p);
    let (middle, off) = (dot(from, u), turn(u, from));
    let half = (r * r - off * off).max(0.0).sqrt();
    (half > 0.0).then_some([middle - half, middle + half])
}

/// Where the straight line `p + t u` is under one rounded line. The shape has no dents, so that
/// is a single stretch.
fn under(line: &Line, p: P, u: P) -> Option<[f64; 2]> {
    let ([a, b], r) = (ends(line), f64::from(line.w) / 2.0);
    let len = far(a, b);
    let mut spans = [chord(a, r, p, u), chord(b, r, p, u), None];
    if len > 0.0 {
        let d = sub(b, a).map(|x| x / len);
        let from = sub(p, a);
        let mut t = [f64::MIN, f64::MAX];
        clip(&mut t, dot(from, d), dot(u, d), 0.0, len);
        clip(&mut t, turn(d, from), turn(d, u), -r, r);
        spans[2] = (t[0] < t[1]).then_some(t);
    }
    spans
        .into_iter()
        .flatten()
        .reduce(|x, y| [x[0].min(y[0]), x[1].max(y[1])])
}
