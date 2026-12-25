#![forbid(unsafe_code)]

//! Lane B. Samples along the outlines, chains around overlapping bodies, and opening tracks.
//!
//! Every edge is cut where another edge crosses the line just outside it, so each piece faces
//! either air or solid all along. The pieces that face air are the outline. Where two bodies
//! cross, the ends of their outlines lie within about 0.006 mm of each other, whatever the angle,
//! so ends are joined to the nearest start and nothing is guessed over a longer distance.

use super::index::{Shell, TOUCH, ahead, far, outward, turn};
use super::section::Loops;
use super::types::{Chain, Layer, STEP, Sample, Track};
use std::{f64::consts::TAU, ops::Range};

type P = [f64; 2];

/// Two faces this close, looking the same way, are one face drawn twice.
const SAME: f64 = 1e-8;
/// Loose ends of an outline are joined over this at most. A buried stretch no longer than this is
/// a corner or a needle tip, and the outline runs straight on over it.
const JOIN: f64 = 0.012;
/// For the few ends that find nothing that near: corners right beside a crossing.
const JOIN_LAST: f64 = 0.05;
/// Smaller outlines are leftovers of rounding.
const MIN_AREA: f64 = 1e-4;
/// Safety caps against degenerate cross-sections and huge multi-instance perimeters.
const MAX_JOIN_STEPS: usize = 500_000;
const MAX_RUNS: usize = 20_000;
const MAX_LAYER_SAMPLES: usize = if cfg!(target_family = "wasm") {
    300_000
} else {
    500_000
};

/// Pairs every end with a start within `reach`, nearest pairs first. Each start is used once.
pub(super) fn join(ends: &[P], starts: &[P], reach: f64) -> Option<Vec<Option<usize>>> {
    let mut by_x: Vec<usize> = (0..starts.len()).collect();
    by_x.sort_by(|&a, &b| starts[a][0].total_cmp(&starts[b][0]));
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    let mut steps = 0usize;
    for (i, &end) in ends.iter().enumerate() {
        let from = by_x.partition_point(|&k| starts[k][0] < end[0] - reach);
        for &k in &by_x[from..] {
            if starts[k][0] > end[0] + reach {
                break;
            }
            steps += 1;
            if steps > MAX_JOIN_STEPS {
                return None;
            }
            let d = far(end, starts[k]);
            if d <= reach {
                pairs.push((d, i, k));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut out = vec![None; ends.len()];
    let mut taken = vec![false; starts.len()];
    for (_, end, start) in pairs {
        if out[end].is_none() && !taken[start] {
            out[end] = Some(start);
            taken[start] = true;
        }
    }
    Some(out)
}

/// The parts of one edge that face air, as distances from its start.
fn facing_air(shell: &Shell, id: u32, out: &mut Vec<[f64; 2]>) {
    let edge = shell.edges[id as usize];
    let ([a, b], n) = (edge, outward(edge));
    let len = far(a, b);
    let d = [-n[1], n[0]];
    // Everything nearby, seen from this edge: how far along it, and how far outside.
    let mut cuts = vec![0.0, len];
    let mut twins: Vec<[P; 2]> = Vec::new();
    let mut company = false;
    shell.beside(edge, 2.0 * TOUCH, |other, points| {
        if other == id {
            return;
        }
        let [p, q] = points.map(|p| {
            let from = [p[0] - a[0], p[1] - a[1]];
            [
                from[0] * d[0] + from[1] * d[1],
                from[0] * n[0] + from[1] * n[1],
            ]
        });
        for line in [-TOUCH, -SAME, SAME, TOUCH] {
            if (p[1] > line) != (q[1] > line) {
                cuts.push(p[0] + (q[0] - p[0]) * (line - p[1]) / (q[1] - p[1]));
            }
        }
        if p[1].abs() <= 2.0 * SAME {
            cuts.push(p[0]);
        }
        let next = points[0] == b || points[1] == a;
        company |= !next && p[1].min(q[1]) <= TOUCH && p[1].max(q[1]) >= -TOUCH;
        // Of two equal faces the one with the lower number stays.
        if other < id && q[0] > p[0] && p[1].min(q[1]) <= SAME && p[1].max(q[1]) >= -SAME {
            twins.push([p, q]);
        }
    });
    cuts.retain(|x| (0.0..=len).contains(x));
    cuts.sort_by(f64::total_cmp);
    for pair in cuts.windows(2) {
        let [from, to] = [pair[0], pair[1]];
        if to - from < 1e-9 {
            continue;
        }
        let half = (from + to) / 2.0;
        let middle = ahead(a, d, half);
        let count = |off: f64| shell.count(ahead(middle, n, off));
        let outside = count(TOUCH);
        let mut air = outside < 1;
        if air && (company || outside < 0) {
            let twin = twins.iter().any(|[p, q]| {
                let off = p[1] + (q[1] - p[1]) * (half - p[0]) / (q[0] - p[0]);
                p[0] < half && q[0] > half && off.abs() <= SAME
            });
            air = !twin && count(SAME) < 1 && count(-TOUCH) >= 1;
        }
        if air {
            match out.last_mut() {
                Some(last) if last[1] == from => last[1] = to,
                _ => out.push([from, to]),
            }
        }
    }
}

/// The outlines of one layer, of every item so far.
#[derive(Default)]
pub(super) struct Traced {
    pub samples: Vec<Sample>,
    pub chains: Vec<Chain>,
    /// The straight pieces of every chain.
    pieces: Vec<Vec<[P; 2]>>,
}

/// Finds the outline of one item: adds its chains and samples, and tells the shell which parts
/// of its edges are buried. Returns `false` when the layer's outline exceeds safety limits.
pub(super) fn trace(shell: &mut Shell, loops: &Loops, out: &mut Traced) -> bool {
    let (s0, c0, p0) = (out.samples.len(), out.chains.len(), out.pieces.len());
    let rollback = |out: &mut Traced| {
        out.samples.truncate(s0);
        out.chains.truncate(c0);
        out.pieces.truncate(p0);
        false
    };
    let mut runs: Vec<Vec<[P; 2]>> = Vec::new();
    let mut buried: Vec<(u32, Vec<[P; 2]>)> = Vec::new();
    let mut from = 0;
    let mut parts = Vec::new();
    for &end in &loops.ends {
        let ids = from as u32..end as u32;
        from = end;
        let whole = runs_of(shell, ids, &mut parts, &mut runs, &mut buried);
        if let Some(ring) = whole
            && !out.add(shell.item, ring, true)
        {
            return rollback(out);
        }
        if runs.len() > MAX_RUNS {
            return rollback(out);
        }
    }
    if runs.is_empty() {
        shell.parts.extend(buried);
        return true;
    }

    let starts: Vec<P> = runs.iter().map(|r| r[0][0]).collect();
    let ends: Vec<P> = runs.iter().map(|r| r[r.len() - 1][1]).collect();
    let Some(mut next) = join(&ends, &starts, JOIN) else {
        return rollback(out);
    };
    let mut free = vec![true; runs.len()];
    next.iter().flatten().for_each(|&k| free[k] = false);
    let loose: Vec<usize> = (0..runs.len()).filter(|&i| next[i].is_none()).collect();
    let open: Vec<usize> = (0..runs.len()).filter(|&i| free[i]).collect();
    let pick = |from: &[P], ids: &[usize]| -> Vec<P> { ids.iter().map(|&i| from[i]).collect() };
    let Some(late) = join(&pick(&ends, &loose), &pick(&starts, &open), JOIN_LAST) else {
        return rollback(out);
    };
    for (&i, start) in loose.iter().zip(late) {
        next[i] = start.map(|k| open[k]);
    }
    let mut first = vec![true; runs.len()];
    next.iter().flatten().for_each(|&k| first[k] = false);
    let mut done = vec![false; runs.len()];
    // Open chains from their first run on, then the rings.
    let order = (0..runs.len())
        .filter(|&i| first[i])
        .chain((0..runs.len()).filter(|&i| !first[i]));
    for seed in order {
        let (mut at, mut chain) = (Some(seed), Vec::new());
        while let Some(i) = at.filter(|&i| !done[i]) {
            done[i] = true;
            chain.append(&mut runs[i]);
            at = next[i];
        }
        if !chain.is_empty() && !out.add(shell.item, chain, !first[seed]) {
            return rollback(out);
        }
    }
    shell.parts.extend(buried);
    true
}

/// Splits one closed outline into runs that face air. Returns the outline itself when it does so
/// all the way round.
fn runs_of(
    shell: &Shell,
    ids: Range<u32>,
    parts: &mut Vec<[f64; 2]>,
    runs: &mut Vec<Vec<[P; 2]>>,
    buried: &mut Vec<(u32, Vec<[P; 2]>)>,
) -> Option<Vec<[P; 2]>> {
    // Stretches as (edge, from, to, distance along the outline up to `from`).
    let mut open: Vec<(u32, f64, f64, f64)> = Vec::new();
    let mut along = 0.0;
    for id in ids.clone() {
        let [a, b] = shell.edges[id as usize];
        let len = far(a, b);
        if len > 0.0 {
            parts.clear();
            facing_air(shell, id, parts);
            open.extend(parts.iter().map(|p| (id, p[0], p[1], along + p[0])));
        }
        along += len;
    }
    let Some(&(.., last)) = open.last() else {
        buried.extend(ids.map(|id| (id, Vec::new())));
        return None;
    };
    // Buried length before every stretch, round the corner of the outline too.
    let mut before = last + open[open.len() - 1].2 - open[open.len() - 1].1 - along;
    let gaps: Vec<f64> = open
        .iter()
        .map(|&(_, from, to, at)| {
            let gap = at - before;
            before = at + to - from;
            gap
        })
        .collect();
    let piece = |id: u32, from: f64, to: f64| {
        let [a, b] = shell.edges[id as usize];
        let len = far(a, b);
        let on = |x: f64| {
            if x <= 0.0 {
                a
            } else if x >= len {
                b
            } else {
                let t = x / len;
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            }
        };
        [on(from), on(to)]
    };
    let pieces: Vec<[P; 2]> = open.iter().map(|o| piece(o.0, o.1, o.2)).collect();

    // Edges that are not whole, but for the bits that are bridged below.
    if gaps.iter().any(|&g| g > JOIN) {
        let mut at = 0;
        for id in ids {
            let count = open[at..].iter().take_while(|o| o.0 == id).count();
            let [a, b] = shell.edges[id as usize];
            let kept: f64 = open[at..at + count].iter().map(|o| o.2 - o.1).sum();
            if kept < far(a, b) - TOUCH {
                buried.push((id, pieces[at..at + count].to_vec()));
            }
            at += count;
        }
    }

    let Some(start) = gaps.iter().position(|&g| g > JOIN) else {
        return Some(pieces);
    };
    for k in 0..pieces.len() {
        let i = (start + k) % pieces.len();
        if gaps[i] > JOIN {
            runs.push(Vec::new());
        }
        if let Some(run) = runs.last_mut() {
            run.push(pieces[i]);
        }
    }
    None
}

/// Straight pieces from end to start, small jumps included.
fn signed_area(pieces: &[[P; 2]]) -> f64 {
    let o = pieces[0][0];
    let from = |p: P| [p[0] - o[0], p[1] - o[1]];
    let corners = || pieces.iter().flatten().map(|&p| from(p));
    corners()
        .zip(corners().skip(1).chain([[0.0; 2]]))
        .map(|(a, b)| turn(a, b))
        .sum::<f64>()
        / 2.0
}

impl Traced {
    fn add(&mut self, item: u16, pieces: Vec<[P; 2]>, closed: bool) -> bool {
        let area = signed_area(&pieces);
        let total: f64 = pieces.iter().map(|&[a, b]| far(a, b)).sum();
        if (closed && area.abs() < MIN_AREA) || total < JOIN {
            return true;
        }
        let count = ((total / STEP).round() as usize).max(if closed { 3 } else { 1 });
        if self.samples.len().saturating_add(count) > MAX_LAYER_SAMPLES {
            return false;
        }
        let step = total / count as f64;
        let (from, chain) = (self.samples.len(), self.chains.len() as u32);
        let (mut made, mut passed) = (0, 0.0);
        for &piece in &pieces {
            let [a, b] = piece;
            let len = far(a, b);
            while made < count {
                let at = (made as f64 + 0.5) * step - passed;
                if at > len {
                    break;
                }
                // A sample exactly in an inner corner would look along the other wall.
                let inset = TOUCH.min(len / 2.0);
                let at = at.clamp(inset, len - inset);
                let n = outward(piece);
                self.samples.push(Sample {
                    p: ahead(a, [-n[1], n[0]], at),
                    n,
                    item,
                    chain,
                });
                made += 1;
            }
            passed += len;
        }
        self.chains.push(Chain {
            item,
            samples: from..self.samples.len(),
            area,
            closed,
            track: None,
        });
        self.pieces.push(pieces);
        true
    }
}

// ---------------------------------------------------------------------------------------------
// Openings
// ---------------------------------------------------------------------------------------------

/// How far the middle of an opening may move from one layer to the next.
const MOVE: f64 = 0.5;
/// How much of its area an opening must keep from one layer to the next.
const KEEP: f64 = 0.7;

/// What an opening looks like at one height.
#[derive(Clone, Copy)]
struct Look {
    layer: u32,
    /// Middle of the smallest box around it, and its sides, the longer one first.
    at: P,
    size: [f64; 2],
    area: f64,
    form: Form,
    post: bool,
}

#[derive(Clone, Copy)]
enum Form {
    Cross,
    Shaped,
    Round,
    Slot,
    Square,
    Rectangle,
    Plain,
}

/// Openings followed from layer to layer.
#[derive(Default)]
pub(super) struct Tracks {
    /// Filled in when an opening ends. The place in the list is given out when it starts.
    tracks: Vec<Track>,
    open: Vec<Open>,
}

struct Open {
    id: u32,
    item: u16,
    looks: Vec<Look>,
}

impl Open {
    fn last(&self) -> &Look {
        &self.looks[self.looks.len() - 1]
    }
}

impl Tracks {
    /// Joins the holes of this layer to the openings below and starts new ones for the rest.
    /// An opening waits while its item is torn.
    pub fn follow(&mut self, layer: u32, traced: &mut Traced, unsound: &[u16], layers: &[Layer]) {
        let holes: Vec<usize> = (0..traced.chains.len())
            .filter(|&i| traced.chains[i].is_hole())
            .collect();
        let looks: Vec<Look> = holes.iter().map(|&i| look(layer, i, traced)).collect();
        self.open.sort_by(|a, b| {
            a.last().at[0]
                .total_cmp(&b.last().at[0])
                .then(a.id.cmp(&b.id))
        });
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        let mut steps = 0usize;
        'holes: for (h, look) in looks.iter().enumerate() {
            let item = traced.chains[holes[h]].item;
            let from = self
                .open
                .partition_point(|o| o.last().at[0] < look.at[0] - MOVE);
            for (o, open) in self.open.iter().enumerate().skip(from) {
                let last = open.last();
                if last.at[0] > look.at[0] + MOVE {
                    break;
                }
                steps += 1;
                if steps > MAX_JOIN_STEPS {
                    break 'holes;
                }
                let moved = far(last.at, look.at);
                let kept = last.area.min(look.area) / last.area.max(look.area);
                if open.item == item && moved <= MOVE && kept >= KEEP {
                    pairs.push((moved, h, o));
                }
            }
        }
        // Same place first. Where several fit, the closest in size.
        let change =
            |&(_, h, o): &(f64, usize, usize)| (looks[h].area - self.open[o].last().area).abs();
        pairs.sort_by(|a, b| {
            let near = |p: &(f64, usize, usize)| (p.0 * 100.0).round();
            near(a)
                .total_cmp(&near(b))
                .then(change(a).total_cmp(&change(b)))
                .then((a.1, a.2).cmp(&(b.1, b.2)))
        });
        let mut found = vec![None; looks.len()];
        let mut used = vec![false; self.open.len()];
        for (_, h, o) in pairs {
            if found[h].is_none() && !used[o] {
                found[h] = Some(o);
                used[o] = true;
            }
        }
        for (h, look) in looks.into_iter().enumerate() {
            let chain = &mut traced.chains[holes[h]];
            if let Some(o) = found[h] {
                self.open[o].looks.push(look);
                chain.track = Some(self.open[o].id);
            } else {
                let id = self.tracks.len() as u32;
                chain.track = Some(id);
                self.tracks.push(Track::default());
                self.open.push(Open {
                    id,
                    item: chain.item,
                    looks: vec![look],
                });
            }
        }
        used.resize(self.open.len(), true);
        let mut at = used.iter();
        let tracks = &mut self.tracks;
        self.open.retain(|open| {
            let goes_on = at.next() == Some(&true) || unsound.contains(&open.item);
            if !goes_on {
                tracks[open.id as usize] = track(open, layers);
            }
            goes_on
        });
    }

    pub fn finish(mut self, layers: &[Layer]) -> Vec<Track> {
        for open in &self.open {
            self.tracks[open.id as usize] = track(open, layers);
        }
        self.tracks
    }
}

fn track(open: &Open, layers: &[Layer]) -> Track {
    let layer = |look: &Look| &layers[look.layer as usize];
    let (first, last) = (&open.looks[0], open.last());
    let z = [layer(first).top - layer(first).h, layer(last).top];
    let middle = (z[0] + z[1]) / 2.0;
    let off = |look: &&Look| (layer(look).cut() - middle).abs();
    let look = open
        .looks
        .iter()
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .unwrap_or(first);
    Track {
        item: open.item,
        first: first.layer,
        last: last.layer,
        z,
        at: look.at,
        size: look.size,
        area: look.area,
        name: name(look),
    }
}

fn look(layer: u32, chain: usize, traced: &Traced) -> Look {
    let pieces = &traced.pieces[chain];
    let points: Vec<P> = pieces.iter().flatten().copied().collect();
    let area = traced.chains[chain].area.abs();
    let hull = hull(&points);
    let (at, size) = smallest_box(pieces, &hull);
    let around: f64 = (0..points.len())
        .map(|i| far(points[i], points[(i + 1) % points.len()]))
        .sum();
    let [a, b] = size;
    let full = area / ring_area(&hull);
    let form = if full < 0.8 {
        if a <= 1.15 * b && dents(&points, &hull, 0.1 * b) == 4 {
            Form::Cross
        } else {
            Form::Shaped
        }
    } else if 4.0 * std::f64::consts::PI * area / (around * around) > 0.93 && a <= 1.1 * b {
        Form::Round
    } else if a > 2.5 * b {
        Form::Slot
    } else if area > 0.93 * a * b {
        if a <= 1.05 * b {
            Form::Square
        } else {
            Form::Rectangle
        }
    } else {
        Form::Plain
    };
    let item = traced.chains[chain].item;
    let post = (0..traced.chains.len()).any(|i| {
        let other = &traced.chains[i];
        other.item == item
            && other.closed
            && !other.is_hole()
            && far(traced.pieces[i][0][0], at) <= a + b
            && within(&points, traced.pieces[i][0][0])
    });
    Look {
        layer,
        at,
        size,
        area,
        form,
        post,
    }
}

/// Size first, so two openings on one part can be told apart.
fn name(look: &Look) -> String {
    let mm = |x: f64| {
        let short = if x < 0.195 {
            format!("{x:.2}")
        } else {
            format!("{x:.1}")
        };
        match short.strip_suffix(".0") {
            Some(whole) if x >= 9.95 => whole.to_owned(),
            _ => short,
        }
    };
    let [a, b] = look.size;
    let size = if a <= 1.05 * b || matches!(look.form, Form::Round) {
        mm(a)
    } else {
        format!("{} by {}", mm(a), mm(b))
    };
    let what = match look.form {
        Form::Cross => "cross-shaped socket",
        Form::Shaped => "shaped opening",
        Form::Round => "round hole",
        Form::Slot => "slot",
        Form::Square => "square socket",
        Form::Rectangle => "rectangular socket",
        Form::Plain => "opening",
    };
    let post = if look.post { " around a post" } else { "" };
    format!("{size} mm {what}{post}")
}

fn ring_area(ring: &[P]) -> f64 {
    let from = |p: P| [p[0] - ring[0][0], p[1] - ring[0][1]];
    (1..ring.len().max(1))
        .map(|i| turn(from(ring[i - 1]), from(ring[i])))
        .sum::<f64>()
        / 2.0
}

/// Even-odd, over the corners of one outline.
fn within(ring: &[P], p: P) -> bool {
    let mut odd = false;
    let mut a = ring[ring.len() - 1];
    for &b in ring {
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1])
        {
            odd = !odd;
        }
        a = b;
    }
    odd
}

/// Corners of the tightest outline without dents, counter-clockwise.
fn hull(points: &[P]) -> Vec<P> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    sorted.dedup();
    let mut out: Vec<P> = Vec::new();
    let mut half = |points: &mut dyn Iterator<Item = &P>| {
        let base = out.len();
        for &p in points {
            while let [.., a, b] = out[base..]
                && turn([b[0] - a[0], b[1] - a[1]], [p[0] - b[0], p[1] - b[1]]) <= 0.0
            {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
    };
    half(&mut sorted.iter());
    half(&mut sorted.iter().rev());
    out
}

/// Middle and sides of the box around an opening. The box follows the direction most of the
/// outline runs in. Only a shape without one gets the smallest box of all: around a cross that
/// one stands on its corner and is smaller than the arms are long.
fn smallest_box(pieces: &[[P; 2]], hull: &[P]) -> (P, [f64; 2]) {
    let boxed = |angle: f64| {
        let u: P = [angle.cos(), angle.sin()];
        let span = |v: P| {
            hull.iter()
                .map(|p| p[0] * v[0] + p[1] * v[1])
                .fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(x), h.max(x)))
        };
        let v = [-u[1], u[0]];
        let ((l0, h0), (l1, h1)) = (span(u), span(v));
        let (x, y) = ((l0 + h0) / 2.0, (l1 + h1) / 2.0);
        let at = [x * u[0] + y * v[0], x * u[1] + y * v[1]];
        let (w, h) = (h0 - l0, h1 - l1);
        (at, [w.max(h), w.min(h)])
    };
    // Directions that differ by a quarter turn count as one, so angles are taken four times.
    let mut degrees = [[0.0f64; 3]; 90];
    let mut total = 0.0;
    for &[a, b] in pieces {
        let len = far(a, b);
        if len > 0.0 {
            let turned = (b[1] - a[1]).atan2(b[0] - a[0]).rem_euclid(TAU / 4.0);
            let bin = &mut degrees[(turned.to_degrees() as usize).min(89)];
            bin[0] += len;
            bin[1] += len * (4.0 * turned).cos();
            bin[2] += len * (4.0 * turned).sin();
            total += len;
        }
    }
    let around = |i: usize| -> [f64; 3] {
        let bins = [(i + 89) % 90, i, (i + 1) % 90].map(|k| degrees[k]);
        std::array::from_fn(|k| bins.iter().map(|b| b[k]).sum())
    };
    let [len, x, y] = (0..90)
        .map(around)
        .max_by(|a, b| a[0].total_cmp(&b[0]))
        .unwrap_or_default();
    if len > 0.35 * total {
        return boxed(y.atan2(x) / 4.0);
    }
    (0..hull.len())
        .map(|i| (hull[i], hull[(i + 1) % hull.len()]))
        .map(|(a, b)| boxed((b[1] - a[1]).atan2(b[0] - a[0])))
        .min_by(|a, b| (a.1[0] * a.1[1]).total_cmp(&(b.1[0] * b.1[1])))
        .unwrap_or_else(|| boxed(0.0))
}

/// How many dents deeper than `depth` an outline has: a cross has four, an L has one.
fn dents(points: &[P], hull: &[P], depth: f64) -> usize {
    let corner = |p: &P| hull.contains(p);
    let Some(start) = points.iter().position(corner) else {
        return 0;
    };
    let (mut count, mut from, mut deepest) = (0, points[start], 0.0f64);
    let mut inside: Vec<P> = Vec::new();
    for k in 1..=points.len() {
        let p = points[(start + k) % points.len()];
        if !corner(&p) {
            inside.push(p);
            continue;
        }
        let len = far(from, p);
        for q in inside.drain(..) {
            let off = turn(
                [p[0] - from[0], p[1] - from[1]],
                [q[0] - from[0], q[1] - from[1]],
            );
            deepest = deepest.max(off.abs() / len.max(1e-9));
        }
        count += usize::from(deepest > depth);
        (from, deepest) = (p, 0.0);
    }
    count
}
