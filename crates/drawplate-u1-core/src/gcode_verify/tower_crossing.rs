#![forbid(unsafe_code)]

//! Finds a prime tower printed through a part or its support at the same height.
//!
//! This compares the centre lines of labelled, deposited paths at one height. It is not a general
//! collision check: beads that only rub, skirts and brims are not covered. `unmarked` looks for a
//! tower the file never labels.
//! Paths are kept until printing moves on to another height, so layer comments cannot separate
//! them. The paths of a finished height are forgotten. If a file returns to that height beside
//! the tower, the check cannot compare them and says it is incomplete.
use super::{
    GcodeViolation, Replay, features::FeatureKind, push_repeated, push_violation, record_violation,
    toolpath::ViolationMarker,
};
use std::{collections::BTreeSet, f64::consts::TAU};

mod unmarked;

/// Paths that end this close to the other path only touch it. Slicers round to 1 um.
const TOUCH_UM: f64 = 10.0;
/// Paths on the same line must share at least 0.4 mm before they count as overprinted.
const OVERLAP_UM: f64 = 400.0;
/// Two points rounded to 1 um can sit this far off a slanted line and still belong to it.
const SAME_LINE_UM: f64 = 1.5;
const SAME_Z_UM: f64 = 1.5;
const CELL_UM: i32 = 2_000;
/// One arc command can expand to 16,384 chords, so file size alone does not bound a layer.
const MAX_PATHS_PER_LAYER: usize = 1 << 16;
/// Bound the index separately from cumulative work on large jobs.
const MAX_CELL_ENTRIES: usize = 1 << 20;
/// Each deposited path earns a fixed amount of search work. Total work stays linear in the file.
const START_CREDIT: usize = 4_000_000;
const CREDIT_PER_PATH: usize = 16;
const MAX_CREDIT: usize = 16_000_000;

/// One deposited straight path in whole microns, as `[x, y, z]`.
#[derive(Clone, Copy)]
struct Segment {
    a: [i32; 3],
    b: [i32; 3],
    line: usize,
    /// Layer markers seen before this path. Zero in a file without markers.
    layer: u32,
    /// The layer the preview shows it on.
    shown_layer: u32,
    head: u8,
    support: bool,
    /// The label certainly describes this path.
    sure: bool,
    /// Already compared with every other searched path.
    searched: bool,
}

impl Segment {
    fn heights(&self) -> [i32; 2] {
        [self.a[2].min(self.b[2]), self.a[2].max(self.b[2])]
    }

    fn meets(&self, [[x0, y0], [x1, y1]]: [[i32; 2]; 2]) -> bool {
        let ([ax, ay, _], [bx, by, _]) = (self.a, self.b);
        ax.max(bx) >= x0 && ax.min(bx) <= x1 && ay.max(by) >= y0 && ay.min(by) <= y1
    }
}

/// Heights printed since the last search. Sloped paths share one range, which can only keep
/// paths longer than needed.
#[derive(Default)]
struct Heights {
    flat: BTreeSet<i32>,
    last: Option<i32>,
    slope: Option<[i32; 2]>,
}

impl Heights {
    fn add(&mut self, [lo, hi]: [i32; 2]) {
        if hi - lo > 1 {
            self.slope = Some(self.slope.map_or([lo, hi], |[a, b]| [a.min(lo), b.max(hi)]));
        } else if self.last != Some(lo) {
            self.last = Some(lo);
            self.flat.insert(lo);
        }
    }

    fn absorb(&mut self, other: Self) {
        // `BTreeSet::append` rebuilds the whole set, which is slow when layers are many and short.
        self.flat.extend(other.flat);
        if let Some(range) = other.slope {
            self.add(range);
        }
    }

    fn is_empty(&self) -> bool {
        self.flat.is_empty() && self.slope.is_none()
    }

    /// Whether a new path can meet these. A slope that only starts or ends at a height cannot.
    fn share(&self, [lo, hi]: [i32; 2]) -> bool {
        let flat = if hi - lo > 1 {
            lo + 2..=hi - 2
        } else {
            lo - 1..=hi + 1
        };
        (!flat.is_empty() && self.flat.range(flat).next().is_some())
            || self.slope.is_some_and(|[a, b]| lo < b - 1 && a < hi - 1)
    }
}

/// What the file's labels say about the current path. The volume totals in `features` use
/// stricter rules after a tool change, so these are kept apart.
#[derive(Default)]
struct Labels {
    last: FeatureKind,
    /// Something was printed under the last label.
    used: bool,
    /// The previous head already used the last label, so it may not describe this head.
    doubtful: bool,
    /// The tower block ended, so its label no longer describes what follows.
    ended: bool,
    /// A part, support or unknown label written inside the open tower block.
    inside_block: Option<FeatureKind>,
    /// A layer marker came before the open tower block ended.
    block_split: bool,
    /// The open tower block has printed something.
    block_used: bool,
}

struct Crossing {
    tower: Segment,
    print: Segment,
    at_mm: [f64; 3],
}

pub(super) struct TowerCheck {
    tower: Vec<Segment>,
    print: Vec<Segment>,
    overflowed: bool,
    labels: Labels,
    /// Heights printed on the current layer, and on the unsearched layers before it.
    heights: Heights,
    older_heights: Heights,
    /// Area of every tower path so far, and the finished heights printed inside it.
    tower_area: Option<[[i32; 2]; 2]>,
    finished_tower: Heights,
    finished_print: Heights,
    /// Finished heights printed outside the area. They count as soon as the tower grows.
    finished_away: Heights,
    finished_top: i32,
    /// Highest deposit so far. It separates layers only in files without layer markers.
    top_z_mm: f64,
    credit: usize,
    /// Some layer could not be searched completely.
    pub(super) limited: bool,
    pub(super) unmarked: unmarked::Unmarked,
}

impl Default for TowerCheck {
    fn default() -> Self {
        Self {
            tower: Vec::new(),
            print: Vec::new(),
            overflowed: false,
            labels: Labels::default(),
            heights: Heights::default(),
            older_heights: Heights::default(),
            tower_area: None,
            finished_tower: Heights::default(),
            finished_print: Heights::default(),
            finished_away: Heights::default(),
            finished_top: 0,
            top_z_mm: 0.0,
            credit: START_CREDIT,
            limited: false,
            unmarked: Default::default(),
        }
    }
}

impl TowerCheck {
    fn add(&mut self, is_tower: bool, segment: Segment) {
        self.credit = (self.credit + CREDIT_PER_PATH).min(MAX_CREDIT);
        self.heights.add(segment.heights());
        if is_tower {
            let old = self.tower_area.unwrap_or([[i32::MAX; 2], [i32::MIN; 2]]);
            let area = [
                [0, 1].map(|k| old[0][k].min(segment.a[k]).min(segment.b[k])),
                [0, 1].map(|k| old[1][k].max(segment.a[k]).max(segment.b[k])),
            ];
            if area != old {
                self.tower_area = Some(area);
                self.finished_print
                    .absorb(std::mem::take(&mut self.finished_away));
            }
        }
        // Normal jobs only go up, so this costs one comparison.
        if segment.heights()[0] <= self.finished_top + 1 {
            let other = if is_tower {
                &self.finished_print
            } else {
                &self.finished_tower
            };
            self.limited |= other.share(segment.heights())
                && self.tower_area.is_some_and(|area| segment.meets(area));
        }
        let path = if is_tower {
            &mut self.tower
        } else {
            &mut self.print
        };
        if path.len() < MAX_PATHS_PER_LAYER {
            path.push(segment);
        } else {
            self.overflowed = true;
        }
    }

    /// Search the finished height. Keep only the paths of layers from `keep_from` on.
    fn resolve(&mut self, keep_from: u32) -> Option<Crossing> {
        let hit = self.search();
        let area = self.tower_area;
        for (path, near, away) in [
            (&mut self.tower, &mut self.finished_tower, None),
            (
                &mut self.print,
                &mut self.finished_print,
                Some(&mut self.finished_away),
            ),
        ] {
            let mut away = away;
            path.retain_mut(|s| {
                s.searched = true;
                let keep = s.layer >= keep_from;
                if !keep {
                    match &mut away {
                        Some(away) if !area.is_some_and(|area| s.meets(area)) => {
                            away.add(s.heights())
                        }
                        _ => near.add(s.heights()),
                    }
                    self.finished_top = self.finished_top.max(s.heights()[1]);
                }
                keep
            });
        }
        self.overflowed &= !(self.tower.is_empty() && self.print.is_empty());
        self.older_heights = Heights::default();
        hit
    }

    /// The new head's unnamed paths were a purge, as `settle_unnamed` also decides.
    fn drop_doubtful(&mut self) {
        for path in [&mut self.tower, &mut self.print] {
            while path.pop_if(|s| !s.sure && !s.searched).is_some() {}
        }
    }

    /// The earliest tower line that crosses the print, with the earliest print line it crosses.
    /// A crossing between doubtful paths proves nothing, so it only limits the check.
    fn search(&mut self) -> Option<Crossing> {
        if self.tower.is_empty() || self.print.is_empty() {
            return None;
        }
        self.limited |= self.overflowed;
        let grid = Grid::around(&self.tower);
        // On a normal job nothing is near the tower, so the search ends here.
        let near: Vec<usize> = (0..self.print.len())
            .filter(|&j| grid.may_touch(&self.print[j]))
            .collect();
        if near.is_empty() {
            return None;
        }
        let Some(credit) = self.credit.checked_sub(grid.len()) else {
            self.limited = true;
            return None;
        };
        self.credit = credit;
        let mut entries = 0;
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); grid.len()];
        for (i, tower) in self.tower.iter().enumerate() {
            for cell in grid.cells(tower) {
                if self.credit == 0 || entries >= MAX_CELL_ENTRIES {
                    self.limited = true;
                    return None;
                }
                self.credit -= 1;
                entries += 1;
                cells[cell].push(i);
            }
        }
        let mut best: Option<Crossing> = None;
        let mut doubt = false;
        for j in near {
            let print = self.print[j];
            for cell in grid.cells(&print) {
                let cost = 1 + cells[cell].len();
                if self.credit < cost {
                    self.limited = true;
                    return best;
                }
                self.credit -= cost;
                for &i in &cells[cell] {
                    let tower = self.tower[i];
                    let sure = tower.sure && print.sure;
                    if (tower.searched && print.searched)
                        || if sure {
                            best.as_ref().is_some_and(|b| {
                                (b.tower.line, b.print.line) <= (tower.line, print.line)
                            })
                        } else {
                            doubt
                        }
                    {
                        continue;
                    }
                    if let Some(at_mm) = crossing(&self.tower, i, &self.print, j) {
                        if sure {
                            best = Some(Crossing {
                                tower,
                                print,
                                at_mm,
                            });
                        } else {
                            doubt = true;
                        }
                    }
                }
            }
        }
        self.limited |= doubt;
        best
    }
}

/// Square cells over the tower's bounding box.
#[derive(Clone, Copy)]
struct Grid {
    lo: [i32; 2],
    hi: [i32; 2],
    size: [i32; 2],
}

impl Grid {
    fn around(paths: &[Segment]) -> Self {
        let first = paths.first().map_or([0; 3], |s| s.a);
        let (mut lo, mut hi) = ([first[0], first[1]], [first[0], first[1]]);
        for s in paths {
            for k in 0..2 {
                lo[k] = lo[k].min(s.a[k]).min(s.b[k]);
                hi[k] = hi[k].max(s.a[k]).max(s.b[k]);
            }
        }
        Self {
            lo,
            hi,
            size: [0, 1].map(|k| (hi[k] - lo[k]) / CELL_UM + 1),
        }
    }

    fn len(&self) -> usize {
        self.size[0] as usize * self.size[1] as usize
    }

    fn may_touch(&self, s: &Segment) -> bool {
        let ([ax, ay, _], [bx, by, _]) = (s.a, s.b);
        !((ax < self.lo[0] && bx < self.lo[0])
            || (ax > self.hi[0] && bx > self.hi[0])
            || (ay < self.lo[1] && by < self.lo[1])
            || (ay > self.hi[1] && by > self.hi[1]))
    }

    fn index(&self, k: usize, um: i32) -> i32 {
        ((um - self.lo[k]) / CELL_UM).clamp(0, self.size[k] - 1)
    }

    /// Every cell the path passes through, one column at a time, so a long diagonal stays cheap.
    fn cells(self, s: &Segment) -> impl Iterator<Item = usize> + use<> {
        let (l, r) = if s.a[0] <= s.b[0] {
            (s.a, s.b)
        } else {
            (s.b, s.a)
        };
        (self.index(0, l[0])..=self.index(0, r[0])).flat_map(move |column| {
            let edge = self.lo[0] + column * CELL_UM;
            let y_at = |x: i32| {
                l[1] as f64 + f64::from(r[1] - l[1]) * f64::from(x - l[0]) / f64::from(r[0] - l[0])
            };
            let (y0, y1) = if l[0] == r[0] {
                (f64::from(l[1]), f64::from(r[1]))
            } else {
                (y_at(l[0].max(edge)), y_at(r[0].min(edge + CELL_UM)))
            };
            let (first, last) = (y0.min(y1).floor() as i32 - 1, y0.max(y1).ceil() as i32 + 1);
            (self.index(1, first)..=self.index(1, last))
                .map(move |row| (row * self.size[0] + column) as usize)
        })
    }
}

fn delta(from: [i32; 3], to: [i32; 3]) -> [i64; 2] {
    [
        i64::from(to[0]) - i64::from(from[0]),
        i64::from(to[1]) - i64::from(from[1]),
    ]
}

fn cross(p: [i64; 2], q: [i64; 2]) -> i64 {
    p[0] * q[1] - p[1] * q[0]
}

/// Where tower path `i` and print path `j` run through each other at one height, in mm.
fn crossing(tower: &[Segment], i: usize, print: &[Segment], j: usize) -> Option<[f64; 3]> {
    let (t, p) = (&tower[i], &print[j]);
    let (u, v, gap) = (delta(t.a, t.b), delta(p.a, p.b), delta(t.a, p.a));
    let d = cross(u, v);
    let shared = shared_length(t, p);
    if shared > 0.0 && shared < OVERLAP_UM {
        // Short moves can add up to a longer overlap.
        let (t, p) = (straight_run(tower, i), straight_run(print, j));
        if shared_length(&t, &p) >= OVERLAP_UM {
            return crossing(&[t], 0, &[p], 0);
        }
    }
    let overprints = shared >= OVERLAP_UM;
    let (along_t, along_p) = if overprints {
        let (start, end) = (place(t, p.a).0, place(t, p.b).0);
        let middle = (start.min(end).max(0.0) + start.max(end).min(1.0)) / 2.0;
        (middle, (middle - start) / (end - start))
    } else if d == 0 {
        return None;
    } else {
        // Exact integers decide contact, so a path cannot slip between two joined segments.
        let (tn, pn) = (cross(gap, v), cross(gap, u));
        let span = d.min(0)..=d.max(0);
        if !span.contains(&tn) || !span.contains(&pn) {
            return None;
        }
        (tn as f64 / d as f64, pn as f64 / d as f64)
    };
    let z = |s: &Segment, f: f64| f64::from(s.a[2]) + f * f64::from(s.b[2] - s.a[2]);
    if (z(t, along_t) - z(p, along_p)).abs() > SAME_Z_UM {
        return None;
    }
    let at = [
        f64::from(t.a[0]) + along_t * u[0] as f64,
        f64::from(t.a[1]) + along_t * u[1] as f64,
    ];
    if !overprints
        && !separates(
            [ray(tower, i, false, at, p)?, ray(tower, i, true, at, p)?],
            [ray(print, j, false, at, t)?, ray(print, j, true, at, t)?],
        )
    {
        return None;
    }
    Some([at[0] / 1000.0, at[1] / 1000.0, z(t, along_t) / 1000.0])
}

/// Where `q` falls along `s` (0 at its start, 1 at its end), and how far off its line in microns.
fn place(s: &Segment, q: [i32; 3]) -> (f64, f64) {
    let (u, w) = (delta(s.a, s.b), delta(s.a, q));
    let square = (u[0] * u[0] + u[1] * u[1]) as f64;
    (
        (u[0] * w[0] + u[1] * w[1]) as f64 / square,
        cross(u, w).abs() as f64 / square.sqrt(),
    )
}

/// How far `p` runs along `t` on the same line, in microns.
fn shared_length(t: &Segment, p: &Segment) -> f64 {
    let ((start, off_start), (end, off_end)) = (place(t, p.a), place(t, p.b));
    if off_start.max(off_end) > SAME_LINE_UM {
        return 0.0;
    }
    let u = delta(t.a, t.b);
    (start.max(end).min(1.0) - start.min(end).max(0.0)).max(0.0) * (u[0] as f64).hypot(u[1] as f64)
}

/// Path `i` with the joined moves that continue it in a straight line, at most 16 each way.
fn straight_run(path: &[Segment], i: usize) -> Segment {
    let mut run = path[i];
    for next in path[i + 1..].iter().take(16) {
        let longer = Segment { b: next.b, ..run };
        if next.a != run.b || !continues(&longer, run.b) {
            break;
        }
        run = longer;
    }
    for before in path[..i].iter().rev().take(16) {
        let longer = Segment { a: before.a, ..run };
        if before.b != run.a || !continues(&longer, run.a) {
            break;
        }
        run = longer;
    }
    run
}

/// The joint lies on the longer line, between its ends.
fn continues(line: &Segment, joint: [i32; 3]) -> bool {
    let (along, off) = place(line, joint);
    (0.0..=1.0).contains(&along) && off <= SAME_LINE_UM
}

/// The direction in which a path leaves the `other` path, following joined segments past the
/// contact point and along any short shared stretch. `None` means it ends there and only touches.
fn ray(
    path: &[Segment],
    mut i: usize,
    forward: bool,
    at: [f64; 2],
    other: &Segment,
) -> Option<[f64; 2]> {
    for _ in 0..16 {
        let end = if forward { path[i].b } else { path[i].a };
        let away = [f64::from(end[0]) - at[0], f64::from(end[1]) - at[1]];
        if away[0].hypot(away[1]) > TOUCH_UM {
            let (along, off) = place(other, end);
            if off > SAME_LINE_UM {
                return Some(away);
            }
            if !(0.0..=1.0).contains(&along) {
                return None;
            }
        }
        i = if forward { i + 1 } else { i.checked_sub(1)? };
        let joined = path.get(i)?;
        if (if forward { joined.a } else { joined.b }) != end {
            return None;
        }
    }
    None
}

/// Two paths through one point cross when each leaves on a different side of the other.
/// This also settles contact at a corner, where a plain segment test sees only endpoints.
fn separates(a: [[f64; 2]; 2], b: [[f64; 2]; 2]) -> bool {
    let turn = |r: [f64; 2]| {
        let p = a[0];
        (p[0] * r[1] - p[1] * r[0])
            .atan2(p[0] * r[0] + p[1] * r[1])
            .rem_euclid(TAU)
    };
    let side = turn(a[1]);
    (turn(b[0]) < side) != (turn(b[1]) < side)
}

fn microns([x, y, z]: [f64; 3]) -> Option<[i32; 3]> {
    // Paths off the bed already fail OUT_OF_ENVELOPE. The bound keeps the products exact.
    let bed = 0.0..=300.0;
    let um = |mm: f64| (mm * 1000.0).round() as i32;
    (bed.contains(&x) && bed.contains(&y) && bed.contains(&z)).then(|| [um(x), um(y), um(z)])
}

impl Replay {
    /// The feature a deposit belongs to. A tower block outranks any label written before it.
    /// Orca often labels the tower only once, and a T command inside the block clears that label.
    pub(super) fn deposited_feature(&self) -> FeatureKind {
        if self.tower_block {
            self.tower_check
                .labels
                .inside_block
                .unwrap_or(FeatureKind::PrimeTower)
        } else {
            self.current_feature
        }
    }

    pub(super) fn note_tower_block(&mut self, open: bool) {
        self.tower_block = open;
        let labels = &mut self.tower_check.labels;
        labels.ended |= !open;
        (labels.inside_block, labels.block_split, labels.block_used) = (None, false, false);
    }

    /// The slicer named `current_feature`.
    pub(super) fn note_tower_label(&mut self) {
        let kind = self.current_feature;
        if self.tower_check.labels.doubtful && !kind.is_model() {
            self.tower_check.drop_doubtful();
        }
        let labels = &mut self.tower_check.labels;
        (labels.last, labels.used, labels.doubtful, labels.ended) = (kind, false, false, false);
        if self.tower_block {
            // The tower's own brim and purge are part of it.
            let of_tower = matches!(
                kind,
                FeatureKind::PrimeTower | FeatureKind::BrimOrSkirt | FeatureKind::Other
            );
            labels.inside_block = (!of_tower).then_some(kind);
        }
    }

    pub(super) fn note_tower_switch(&mut self) {
        let labels = &mut self.tower_check.labels;
        labels.doubtful |= labels.used;
        self.tower_check.unmarked.start_run(false);
    }

    /// A new layer ends the tower's label, but not the paths it printed at this height.
    pub(super) fn note_tower_layer(&mut self) {
        let check = &mut self.tower_check;
        check.labels.block_split |= self.tower_block;
        check.unmarked.start_run(false);
        check
            .older_heights
            .absorb(std::mem::take(&mut check.heights));
    }

    pub(super) fn end_tower_label(&mut self) {
        let last = &mut self.tower_check.labels.last;
        if *last == FeatureKind::PrimeTower {
            *last = FeatureKind::Other;
        }
    }

    /// Remember a deposited path if the file labels it as tower, part or support.
    pub(super) fn track_tower(&mut self, start: [f64; 3], end: [f64; 3], line: usize) {
        self.track_unmarked(start, end, line);
        let labels = &mut self.tower_check.labels;
        let (feature, sure) = if self.tower_block {
            labels.block_used = true;
            if labels.inside_block.is_some() || labels.block_split {
                // The block says tower and the file also says otherwise.
                self.tower_check.limited = true;
                return;
            }
            (FeatureKind::PrimeTower, true)
        } else {
            labels.used = true;
            (labels.last, !labels.doubtful)
        };
        let is_tower = match feature {
            FeatureKind::PrimeTower if self.tower_block || !labels.ended => true,
            FeatureKind::Model
            | FeatureKind::OverhangWall
            | FeatureKind::SupportBody
            | FeatureKind::SupportInterface => false,
            _ => return,
        };
        let (Some(a), Some(b)) = (microns(start), microns(end)) else {
            return;
        };
        if a[..2] == b[..2] {
            return;
        }
        let layer = self.current_layer as u32;
        let segment = Segment {
            a,
            b,
            line,
            layer,
            shown_layer: self
                .recorder
                .as_ref()
                .map_or(layer, |r| r.current_layer_number(self.current_layer) as u32),
            head: self.active_phys_tool as u8 + 1,
            support: matches!(
                feature,
                FeatureKind::SupportBody | FeatureKind::SupportInterface
            ),
            sure,
            searched: false,
        };
        let top = start[2].max(end[2]);
        if self.current_layer == 0 && top > self.tower_check.top_z_mm + 0.001 {
            // Without layer comments, rising above every path starts a layer. A slope that
            // begins lower can still cross them.
            if !self.tower_check.heights.share(segment.heights()) {
                self.check_tower(u32::MAX);
                self.tower_check.heights = Heights::default();
            }
            self.tower_check.top_z_mm = top;
        }
        // Layer comments do not matter. Printing at a new height ends the comparison.
        if !self.tower_check.older_heights.is_empty()
            && !self.tower_check.older_heights.share(segment.heights())
        {
            self.check_tower(layer);
        }
        self.tower_check.add(is_tower, segment);
    }

    /// Report at most one crossing for the height that just ended, then forget every layer
    /// before `keep_from`.
    fn check_tower(&mut self, keep_from: u32) {
        let Some(Crossing {
            tower,
            print,
            at_mm: [x, y, z],
        }) = self.tower_check.resolve(keep_from)
        else {
            return;
        };
        // The later of the two moves is the one that prints into the other.
        let last = if tower.line > print.line {
            tower
        } else {
            print
        };
        let layer = if last.layer > 0 {
            format!(" on layer {}", last.layer)
        } else {
            String::new()
        };
        let finding = GcodeViolation {
            line: last.line,
            code: "PRIME_TOWER_CROSSES_PART".into(),
            detail: format!(
                "The prime tower (line {}, Head {}) and a {} path (line {}, Head {}) print through each other at X{x:.2} Y{y:.2} Z{z:.2}{layer}. In Snapmaker Orca, move the prime tower clear of every part and support, then slice and export again.",
                tower.line,
                tower.head,
                if print.support { "support" } else { "part" },
                print.line,
                print.head
            ),
            toolhead: Some(last.head.into()),
            ..Default::default()
        };
        self.mark_crossing(&last, [x, y, z], &finding.detail);
        record_violation(&mut self.violations, finding);
    }

    /// The move is over, so the usual per-line marker cannot place this finding.
    fn mark_crossing(&mut self, last: &Segment, [x_mm, y_mm, z_mm]: [f64; 3], detail: &str) {
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.push_marker(ViolationMarker {
                line: last.line,
                layer: last.shown_layer as usize,
                x_mm,
                y_mm,
                z_mm,
                code: "PRIME_TOWER_CROSSES_PART".into(),
                head: last.head.into(),
                heater: None,
                limit_c: None,
                detail: detail.to_owned(),
                snippet: String::new(),
                candidate_safe_feedrate_mm_min: None,
            });
        }
    }

    /// Search what is left at the end of the file.
    pub(super) fn finish_tower(&mut self) {
        // The file stopped inside a tower block that had already printed something.
        self.tower_check.limited |= self.tower_block && self.tower_check.labels.block_used;
        self.check_tower(u32::MAX);
        self.finish_unmarked();
    }

    /// Never pass a file whose tower could not be searched completely.
    pub(super) fn note_tower_limit(&mut self) -> bool {
        if self.tower_check.limited {
            push_violation(&mut self.advisories, 0, "TOWER_CHECK_LIMITED",
                "The prime tower check could not cover every path. Look for overlaps in Orca's preview before printing.".into());
        }
        self.tower_check.limited
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode_verify::{
        U1GcodeVerifyPolicy, U1GcodeVerifyReport, verify_and_extract_toolpath, verify_u1_gcode,
    };

    const CODE: &str = "PRIME_TOWER_CROSSES_PART";
    const HEAD: &str =
        "M83\nG28\nT0\nM109 S215\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 Z0.2 F600\n";
    /// A tower line along Y60 and a wall along X60. They meet at X60 Y60.
    const TOWER: &str = "G1 X50 Y60 F6000\n;TYPE:Prime tower\nG1 X70 E0.7 F1200\n";
    const WALL: &str = "G1 X60 Y50 F6000\n;TYPE:Outer wall\nG1 Y70 E0.7 F1200\n";

    const BLANK: Segment = Segment {
        a: [0; 3],
        b: [0; 3],
        line: 0,
        layer: 1,
        shown_layer: 1,
        head: 1,
        support: false,
        sure: true,
        searched: false,
    };

    fn report(body: &str) -> U1GcodeVerifyReport {
        verify_u1_gcode(&format!("{HEAD}{body}"), &U1GcodeVerifyPolicy::default())
    }

    fn blocks(body: &str) -> U1GcodeVerifyReport {
        let r = report(body);
        assert_eq!(r.verdict, "FAIL", "{body}");
        assert_eq!(
            r.violation_counts_by_code,
            [(CODE.to_owned(), 1)].into(),
            "{body}"
        );
        r
    }

    fn passes(body: &str) {
        let r = report(body);
        assert_eq!(
            r.verdict, "PASS",
            "{body}\n{:?} {:?}",
            r.violations, r.advisories
        );
    }

    #[test]
    fn either_print_order_names_both_lines_and_the_place() {
        for (body, line, tower, wall) in [
            (format!("{TOWER}{WALL}"), 14, 11, 14),
            (format!("{WALL}{TOWER}"), 14, 14, 11),
        ] {
            let r = blocks(&body);
            let v = &r.violations[0];
            assert_eq!((v.line, v.toolhead), (line, Some(1)));
            for part in [
                format!("tower (line {tower},"),
                format!("part path (line {wall},"),
                "X60.00 Y60.00 Z0.20 on layer 1".into(),
            ] {
                assert!(v.detail.contains(&part), "{part}: {}", v.detail);
            }
        }
        let support = blocks(&format!(
            "{TOWER}{}",
            WALL.replace("Outer wall", "Support interface")
        ));
        assert!(support.violations[0].detail.contains("a support path"));
    }

    #[test]
    fn preview_marker_sits_on_the_crossing() {
        let gcode = format!("{HEAD}{TOWER}{WALL};LAYER_CHANGE\n");
        let meta = verify_and_extract_toolpath(&gcode, &U1GcodeVerifyPolicy::default()).meta;
        let marks: Vec<_> = meta
            .markers
            .iter()
            .map(|m| (m.code.as_str(), m.line, m.layer, m.x_mm, m.y_mm))
            .collect();
        assert_eq!(marks, [(CODE, 14, 1, 60.0, 60.0)]);
    }

    #[test]
    fn crossings_survive_arcs_tools_offsets_and_joined_segments() {
        let switch = "G1 Z1 F600\nT1\nM109 S215\nG1 Z0.2 F600\n";
        for body in [
            // The arc's far side meets the wall.
            format!("{}G1 X60 Y65 F6000\n;TYPE:Outer wall\nG1 Y75 E0.35 F1200\n", TOWER.replace("G1 X70 E0.7", "G2 X70 Y60 I10 J0 E1.1")),
            format!("{}G1 X60 Y45 F6000\n;TYPE:Outer wall\nG1 Y55 E0.35 F1200\n", TOWER.replace("G1 X70 E0.7", "G3 X70 Y60 I10 J0 E1.1")),
            // Another head finishes the tower inside its block, without a new label.
            format!("G1 X50 Y40 F6000\n;TYPE:Prime tower\n; WIPE_TOWER_START\nG1 X70 E0.7 F1200\n{switch}G1 X50 Y60 F6000\nG1 X70 E0.7 F1200\n; WIPE_TOWER_END\n{WALL}"),
            format!("{TOWER}{switch}{WALL}"),
            // Absolute extrusion, shifted coordinates and relative motion.
            format!("{TOWER}M82\nG92 E0\n{WALL}"),
            format!("{TOWER}G1 X60 Y50 F6000\nG92 X0 Y0\n;TYPE:Outer wall\nG1 Y20 E0.7 F1200\n"),
            format!("{TOWER}G1 X60 Y50 F6000\n;TYPE:Outer wall\nG91\nG1 Y20 E0.7 F1200\nG90\n"),
            format!("{TOWER}G1 X60 Y50 F6000\n;TYPE:Outer wall\nSET_GCODE_OFFSET Y=20 E=0.7 MOVE=1 MOVE_SPEED=20\n"),
            // Retract, hop and prime before the wall.
            format!("{TOWER}G1 E-1 F1800\nG1 Z0.6 F6000\nG1 X60 Y50\nG1 Z0.2\nG1 E1 F1800\n;TYPE:Outer wall\nG1 Y70 E0.7 F1200\n"),
            // The wall, the tower, or both have a corner exactly on the crossing.
            format!("{TOWER}{}", WALL.replace("G1 Y70 E0.7", "G1 Y60 E0.35 F1200\nG1 Y70 E0.35")),
            format!("{}{WALL}", TOWER.replace("G1 X70 E0.7", "G1 X60 E0.35 F1200\nG1 X70 E0.35")),
            format!("{}{}", TOWER.replace("G1 X70 E0.7", "G1 X60 E0.35 F1200\nG1 X70 E0.35"), WALL.replace("G1 Y70 E0.7", "G1 Y60 E0.35 F1200\nG1 Y70 E0.35")),
            // The wall enters through the corner of a square tower.
            "G1 X60 Y70 F6000\n;TYPE:Prime tower\nG1 Y60 E0.35 F1200\nG1 X70 E0.35\nG1 X50 Y50 F6000\n;TYPE:Inner wall\nG1 X65 Y65 E0.7 F1200\n".to_string(),
            // The wall runs along the tower line itself.
            format!("{TOWER}G1 X55 Y60 F6000\n;TYPE:Inner wall\nG1 X65 E0.35 F1200\n"),
        ] {
            blocks(&body);
        }
    }

    #[test]
    fn each_affected_layer_counts_once_including_the_last() {
        let layer = format!(";LAYER_CHANGE\nG1 Z0.4 F600\n{TOWER}{WALL}");
        let r = report(&format!("{TOWER}{WALL}{WALL}{layer}"));
        assert_eq!(r.violation_counts_by_code, [(CODE.to_owned(), 2)].into());
        // Without layer markers the deposited height separates the layers.
        let bare =
            format!("{HEAD}{TOWER}{WALL}G1 Z0.4 F600\n{TOWER}").replace(";LAYER_CHANGE\n", "");
        let r = verify_u1_gcode(&bare, &U1GcodeVerifyPolicy::default());
        assert_eq!(r.violation_counts_by_code, [(CODE.to_owned(), 1)].into());
    }

    #[test]
    fn valid_neighbours_are_never_blocked() {
        let wall_from = |start: &str, moves: &str| {
            format!("{TOWER}G1 {start} F6000\n;TYPE:Outer wall\n{moves}")
        };
        for body in [
            // A close pass, a wall ending on the tower, a corner touching it, and shared line ends.
            wall_from("X60 Y60.05", "G1 Y70 E0.35 F1200\n"),
            wall_from("X60 Y60", "G1 Y70 E0.35 F1200\n"),
            wall_from("X60 Y50", "G1 Y60 E0.35 F1200\n"),
            wall_from("X58 Y50", "G1 X60 Y60 E0.35 F1200\nG1 X62 Y50 E0.35\n"),
            wall_from("X70 Y60", "G1 X80 E0.35 F1200\n"),
            wall_from("X70 Y50", "G1 Y70 E0.7 F1200\n"),
            wall_from("X50 Y60.05", "G1 X70 E0.7 F1200\n"),
            // An arc whose top only grazes the tower.
            wall_from("X55 Y55", "G2 X65 Y55 I5 J0 E0.55 F1200\n"),
            // The same place at another height.
            wall_from("X60 Y50 Z0.25", "G1 Y70 E0.7 F1200\n"),
            format!("{TOWER};LAYER_CHANGE\nG1 Z0.4 F600\n{WALL}"),
            // Travel, and an unretraction that lays nothing until it is past the tower.
            wall_from("X60 Y50", "G1 Y70 F6000\n"),
            format!("{TOWER}G1 E-1 F1800\nG1 X60 Y50 F6000\n;TYPE:Outer wall\nG1 Y70 E1.2 F1200\n"),
            // Outside the block, the old tower label no longer applies.
            format!("{WALL}G1 X50 Y40 F6000\n;TYPE:Prime tower\n; WIPE_TOWER_START\nG1 X70 E0.7 F1200\n; WIPE_TOWER_END\nG1 X50 Y60 F6000\nG1 X70 E0.7 F1200\n"),
            // The boxes overlap, but the wall passes the tower's corner.
            "G1 X50 Y70 F6000\n;TYPE:Prime tower\nG1 Y50 E0.7 F1200\nG1 X70 E0.7\nG1 X40 Y58 F6000\n;TYPE:Outer wall\nG1 X58 Y40 E0.9 F1200\n".into(),
        ] {
            passes(&body);
        }
        for role in ["Skirt", "Brim", "Custom", "Prime tower", "Unknown"] {
            passes(&format!("{TOWER}{}", WALL.replace("Outer wall", role)));
        }
    }

    /// A wall may run a short way along the tower line. Only the side it leaves on matters.
    #[test]
    fn a_short_jog_along_the_tower_counts_only_when_it_passes_through() {
        let slanted = "G1 X50 Y60 F6000\n;TYPE:Prime tower\nG1 X70 Y67 E0.7 F1200\n";
        let mut wrong = Vec::new();
        for (from, to) in [(50, 50), (70, 70), (50, 70), (70, 50)] {
            let through = from != to;
            for jog in ["60.3", "59.7"] {
                let wall = format!(
                    "G1 X60 Y{from} F6000\n;TYPE:Outer wall\nG1 Y60 E0.35 F1200\nG1 X{jog} E0.011\nG1 Y{to} E0.35\n"
                );
                wrong.extend(
                    (report(&format!("{TOWER}{wall}")).passed == through)
                        .then(|| format!("level {from} {to} {jog}")),
                );
                // On a slanted tower, rounding puts the jog up to half a micron off the line.
                let y = if jog == "60.3" { "63.605" } else { "63.395" };
                let wall = wall
                    .replace("G1 Y60 ", "G1 Y63.5 ")
                    .replace(&format!("G1 X{jog} "), &format!("G1 X{jog} Y{y} "));
                wrong.extend(
                    (report(&format!("{slanted}{wall}")).passed == through)
                        .then(|| format!("slanted {from} {to} {jog}")),
                );
                let wall = wall.replace("63.605", "63.606").replace("63.395", "63.394");
                wrong.extend(
                    (report(&format!("{slanted}{wall}")).passed == through)
                        .then(|| format!("rounded {from} {to} {jog}")),
                );
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
        // A slanted wall printed along a slanted tower is still overprinting.
        blocks(&format!(
            "{slanted}G1 X55 Y61.751 F6000\n;TYPE:Inner wall\nG1 X65 Y65.249 E0.35 F1200\n"
        ));
    }

    /// A textbook side test, written separately from the code under test. `trim` shortens both ends.
    fn plainly_cross(s: &Segment, q: &Segment, trim: f64) -> bool {
        let ends = |s: &Segment| {
            let [ax, ay, bx, by] = [s.a[0], s.a[1], s.b[0], s.b[1]].map(f64::from);
            let f = trim / (bx - ax).hypot(by - ay);
            (f < 0.4).then_some([
                (ax + f * (bx - ax), ay + f * (by - ay)),
                (bx - f * (bx - ax), by - f * (by - ay)),
            ])
        };
        let (Some([a, b]), Some([c, d])) = (ends(s), ends(q)) else {
            return false;
        };
        let side = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
            (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
        };
        side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
    }

    /// Crossing angles and cell borders must not matter.
    #[test]
    fn grid_and_contact_rules_agree_with_a_plain_side_test() {
        let mut seed = 7_u64;
        let mut next = |n: i32| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as i32 % n
        };
        let (mut hits, mut misses) = (0, 0);
        for round in 0..3_000 {
            let reach = [900, 6_000, 60_000][round % 3];
            let mut path = |count: usize| -> Vec<Segment> {
                (0..count)
                    .map(|line| {
                        let a = [100_000 + next(20_000), 100_000 + next(20_000), 200];
                        let b = [
                            a[0] + next(2 * reach) - reach,
                            a[1] + next(2 * reach) - reach,
                            200,
                        ];
                        Segment {
                            a,
                            b,
                            line,
                            ..BLANK
                        }
                    })
                    .collect()
            };
            let (tower, print) = (path(4), path(4));
            for (i, j) in (0..4).flat_map(|i| (0..4).map(move |j| (i, j))) {
                let found = crossing(&tower, i, &print, j).is_some();
                assert!(
                    found || !plainly_cross(&tower[i], &print[j], 12.0),
                    "missed in round {round}"
                );
                assert!(
                    !found || plainly_cross(&tower[i], &print[j], 0.0),
                    "invented in round {round}"
                );
            }
            let direct = (0..4)
                .flat_map(|i| (0..4).map(move |j| (i, j)))
                .find(|&(i, j)| crossing(&tower, i, &print, j).is_some());
            let mut check = TowerCheck {
                tower,
                print,
                ..Default::default()
            };
            assert_eq!(
                check
                    .resolve(u32::MAX)
                    .map(|c| (c.tower.line, c.print.line)),
                direct,
                "round {round}"
            );
            if direct.is_some() {
                hits += 1
            } else {
                misses += 1
            }
        }
        assert!(hits > 300 && misses > 300, "{hits} {misses}");
    }

    #[test]
    fn work_is_free_when_apart_and_bounded_when_dense() {
        let row = |x: i32, y: i32| Segment {
            a: [x, y, 200],
            b: [x + 1_000, y, 200],
            line: 1,
            ..BLANK
        };
        let fill = |x: i32| {
            let mut check = TowerCheck::default();
            for n in 0..3_000 {
                check.add(true, row(50_000, 50_000 + 8 * (n % 240)));
                check.add(false, row(x, 50_004 + 8 * (n % 240)));
            }
            check
        };
        let mut apart = fill(60_000);
        let credit = apart.credit;
        assert!(apart.resolve(u32::MAX).is_none() && apart.credit == credit && !apart.limited);
        // Nine million pairs share one cell. The search stops and says so.
        let mut dense = fill(50_000);
        assert!(dense.resolve(u32::MAX).is_none() && dense.limited);
        assert!(dense.tower.is_empty() && dense.print.is_empty());
    }

    #[test]
    fn path_cap_never_leaves_a_tower_unchecked_with_a_pass() {
        let mut check = TowerCheck::default();
        let run = Segment {
            a: [50_000, 55_000, 200],
            b: [51_000, 55_000, 200],
            line: 1,
            ..BLANK
        };
        for _ in 0..=MAX_PATHS_PER_LAYER {
            check.add(false, run);
        }
        check.add(
            true,
            Segment {
                a: [80_000, 75_000, 200],
                b: [81_000, 75_000, 200],
                ..run
            },
        );
        assert_eq!(check.print.len(), MAX_PATHS_PER_LAYER);
        assert!(check.resolve(u32::MAX).is_none() && check.limited);
    }

    /// A wide, nearly empty tower needs a large grid, so the grid itself must cost credit.
    #[test]
    fn many_sparse_wide_layers_stay_bounded() {
        let mut check = TowerCheck::default();
        let mut layers = 0;
        while !check.limited && layers < 2_000 {
            let z = 200 + layers * 100;
            for (is_tower, a, b) in [
                (true, [10_000, 10_000, z], [260_000, 10_000, z]),
                (true, [10_000, 10_000, z], [10_000, 260_000, z]),
                (false, [100_000, 100_000, z], [101_000, 100_000, z]),
            ] {
                check.add(
                    is_tower,
                    Segment {
                        a,
                        b,
                        line: 1,
                        ..BLANK
                    },
                );
            }
            assert!(check.resolve(u32::MAX).is_none());
            layers += 1;
        }
        assert!(check.limited && layers > 100, "{layers}");
    }

    /// Heights decide what is kept. Ramps that only touch a finished layer must not chain layers.
    #[test]
    fn finished_heights_are_forgotten() {
        let policy = U1GcodeVerifyPolicy::default();
        let mut state = Replay::new(&policy, Default::default(), false);
        let mut kept = 0;
        let body: String = (1..400).map(|n| {
            let (old, new) = (0.2 * f64::from(n), 0.2 * f64::from(n + 1));
            format!(";LAYER_CHANGE\n;TYPE:Prime tower\nG1 X50 Y60 Z{old:.1} F6000\nG1 X70 E0.7 F1200\n\
                 ;TYPE:Outer wall\nG1 X100 Y50 F6000\nG1 Y70 Z{new:.1} E0.7 F1200\nG1 Y90 E0.7\n")
        }).collect();
        for (i, line) in format!("{HEAD}{body}").lines().enumerate() {
            state.process(line, i + 1, &policy);
            kept = kept.max(state.tower_check.tower.len() + state.tower_check.print.len());
        }
        assert!((3..=8).contains(&kept), "{kept}");
        let mut heights = Heights::default();
        heights.add([200, 200]);
        assert!(heights.share([201, 201]) && !heights.share([202, 202]));
        assert!(
            heights.share([100, 300]) && !heights.share([200, 400]) && !heights.share([0, 200])
        );
        heights.add([400, 600]);
        assert!(
            heights.share([500, 500])
                && heights.share([300, 402])
                && !heights.share([600, 800])
                && !heights.share([400, 400])
        );
    }

    #[test]
    fn an_unfinished_search_is_incomplete_not_a_pass_or_a_block() {
        let gcode = format!("{HEAD}{TOWER}");
        let policy = U1GcodeVerifyPolicy::default();
        let mut state = Replay::new(&policy, Default::default(), false);
        for (i, line) in gcode.lines().enumerate() {
            state.process(line, i + 1, &policy);
        }
        state.tower_check.limited = true;
        let r = state.finish(&policy);
        assert_eq!(
            (r.verdict.as_str(), r.total_violation_count),
            ("INCOMPLETE", 0)
        );
        assert!(r.advisories.iter().any(|a| a.code == "TOWER_CHECK_LIMITED"));
    }
}
