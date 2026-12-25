#![forbid(unsafe_code)]

//! Lane B. Cuts the model at every layer, from the bottom up.
//!
//! A corner counts as up when `z >= cut`, so every triangle gives no edge or one, and neighbours
//! agree about which. Both of them work out a crossing point from the same two corners in the same
//! order. That makes the points equal to the last bit, and edges are linked by comparing points
//! instead of by guessing which ones belong together.

use super::index::{EdgeIndex, FAR, Shell};
use super::outline::{Traced, Tracks, join, trace};
use super::types::{Body, Layer, Slice, Track};
use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

type P = [f64; 2];

/// Cracks in the surface up to this wide are closed. Files round corners to about 0.001 mm.
const CRACK: f64 = 0.005;
/// A layer with more loose ends than this is torn, whatever their distances are.
const MAX_LOOSE: usize = 20_000;

/// Yields exactly one [`Slice`] per layer, in order. The same input gives the same slices and
/// the same track numbers every time, because the plate is swept twice.
pub(crate) struct Sweep<'a> {
    layers: &'a [Layer],
    /// The bodies of each item, items rising.
    items: BTreeMap<u16, Vec<Stack<'a>>>,
    /// The lowest cut from each layer on. Cuts do not always rise with the tops, because layers
    /// differ in height where two parts have layers of their own.
    floor: Vec<f64>,
    next: usize,
    tracks: Tracks,
}

/// The triangles of one body in the order the sweep reaches them.
struct Stack<'a> {
    body: &'a Body,
    order: Vec<u32>,
    next: usize,
    /// Reached, and not yet below every cut that is still to come.
    active: Vec<u32>,
}

impl<'a> Sweep<'a> {
    pub fn new(bodies: &'a [Body], layers: &'a [Layer]) -> Self {
        let mut items: BTreeMap<u16, Vec<Stack<'a>>> = BTreeMap::new();
        for body in bodies {
            items
                .entry(body.item as u16)
                .or_default()
                .push(Stack::new(body));
        }
        let mut floor: Vec<f64> = layers.iter().map(Layer::cut).collect();
        for i in (1..floor.len()).rev() {
            floor[i - 1] = floor[i - 1].min(floor[i]);
        }
        Self {
            layers,
            items,
            floor,
            next: 0,
            tracks: Tracks::default(),
        }
    }

    /// The openings followed so far, all of them once the sweep has ended. `Chain::track` is an
    /// index into this list.
    pub fn into_tracks(self) -> Vec<Track> {
        self.tracks.finish(self.layers)
    }
}

impl Iterator for Sweep<'_> {
    type Item = Slice;

    fn next(&mut self) -> Option<Slice> {
        let at = self.next;
        let layer = self.layers.get(at)?;
        self.next += 1;
        let mut slice = Slice::default();
        let mut traced = Traced::default();
        let mut shells = Vec::new();
        for (&item, stacks) in &mut self.items {
            let mut loops = Loops::default();
            let mut sound = true;
            for stack in stacks {
                // No short cut here: every stack has to move on to this layer.
                sound &= loops.link(&stack.cut(layer.cut(), self.floor[at]));
            }
            if !sound {
                // A torn outline says nothing about solid and air, so it stays out of the index.
                slice.unsound.push(item);
            } else if !loops.ends.is_empty() {
                let mut shell = Shell::new(item, &loops);
                if trace(&mut shell, &loops, &mut traced) {
                    shells.push(shell);
                } else {
                    slice.unsound.push(item);
                }
            }
        }
        self.tracks
            .follow(at as u32, &mut traced, &slice.unsound, self.layers);
        (slice.samples, slice.chains) = (traced.samples, traced.chains);
        slice.edges = EdgeIndex::new(shells);
        Some(slice)
    }
}

impl<'a> Stack<'a> {
    fn new(body: &'a Body) -> Self {
        let mut keyed: Vec<(f64, u32)> = body
            .tris
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                // Leaving a broken triangle out tears the surface, and that is reported.
                t.iter()
                    .all(|&i| body.verts.get(i as usize).is_some_and(|v| v[2].is_finite()))
            })
            .map(|(i, t)| {
                let [a, b, c] = t.map(|k| body.verts[k as usize][2]);
                (a.min(b).min(c), i as u32)
            })
            .collect();
        keyed.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        Self {
            body,
            order: keyed.into_iter().map(|k| k.1).collect(),
            next: 0,
            active: Vec::new(),
        }
    }

    /// The edges at height `z`, with material on their left. No later cut is below `floor`.
    fn cut(&mut self, z: f64, floor: f64) -> Vec<[P; 2]> {
        let Body { verts, tris, .. } = self.body;
        let corners = |i: u32| tris[i as usize].map(|k| &verts[k as usize]);
        while let Some(&i) = self.order.get(self.next)
            && corners(i).iter().any(|v| v[2] < z)
        {
            self.active.push(i);
            self.next += 1;
        }
        let mut edges = Vec::new();
        self.active.retain(|&i| {
            let t = corners(i);
            let up = t.map(|v| v[2] >= z);
            if up[0] != up[1] || up[1] != up[2] {
                let (mut from, mut to) = ([0.0; 2], [0.0; 2]);
                for k in 0..3 {
                    let n = (k + 1) % 3;
                    // Seen from outside, the corners run counter-clockwise. Going down through
                    // the cut is then where the edge starts, and going up is where it ends.
                    if up[k] && !up[n] {
                        from = crossing(t[k], t[n], z);
                    } else if !up[k] && up[n] {
                        to = crossing(t[k], t[n], z);
                    }
                }
                if from != to {
                    edges.push([from, to]);
                }
            }
            t.iter().any(|v| v[2] >= floor)
        });
        edges
    }
}

/// Where the mesh edge between two corners passes `z`. The order of the corners does not matter,
/// not even in the last bit.
fn crossing(a: &[f64; 3], b: &[f64; 3], z: f64) -> P {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    // `a + (b - a)` need not be `b`, so a corner on the cut is returned as it is.
    let point = if a[2] == z {
        [a[0], a[1]]
    } else if b[2] == z {
        [b[0], b[1]]
    } else {
        let t = (z - a[2]) / (b[2] - a[2]);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    };
    // Turns -0.0 into 0.0, which would have other bits.
    point.map(|x| x + 0.0)
}

/// Closed outlines, one after the other. The last point of each one leads back to its first.
#[derive(Default)]
pub(super) struct Loops {
    pub points: Vec<P>,
    /// Where each outline ends in `points`.
    pub ends: Vec<usize>,
}

impl Loops {
    pub fn iter(&self) -> impl Iterator<Item = &[P]> {
        let mut from = 0;
        self.ends.iter().map(move |&end| {
            let ring = &self.points[from..end];
            from = end;
            ring
        })
    }

    /// Adds the outlines of one body. False when they do not close, so the surface is torn.
    fn link(&mut self, edges: &[[P; 2]]) -> bool {
        const NONE: u32 = u32::MAX;
        let key = |p: P| p.map(f64::to_bits);
        // The last edge that starts at a point, and per edge the one before it at the same point.
        let mut last: HashMap<[u64; 2], u32, BuildHasherDefault<Mix>> =
            HashMap::with_capacity_and_hasher(edges.len(), BuildHasherDefault::default());
        let mut same = vec![NONE; edges.len()];
        for (i, edge) in edges.iter().enumerate() {
            if !edge.iter().flatten().all(|x| x.abs() <= FAR) {
                return false;
            }
            if let Some(before) = last.insert(key(edge[0]), i as u32) {
                same[i] = before;
            }
        }
        let mut used = vec![false; edges.len()];
        let mut loose: Vec<Vec<P>> = Vec::new();
        for seed in 0..edges.len() {
            if used[seed] {
                continue;
            }
            used[seed] = true;
            let first = self.points.len();
            self.points.push(edges[seed][0]);
            let mut end = edges[seed][1];
            while end != edges[seed][0] {
                self.points.push(end);
                let Some(slot) = last.get_mut(&key(end)) else {
                    break;
                };
                while *slot != NONE && used[*slot as usize] {
                    *slot = same[*slot as usize];
                }
                if *slot == NONE {
                    break;
                }
                used[*slot as usize] = true;
                end = edges[*slot as usize][1];
            }
            if end == edges[seed][0] {
                self.ends.push(self.points.len());
            } else {
                loose.push(self.points.split_off(first));
            }
        }
        if loose.is_empty() {
            return true;
        }
        if loose.len() > MAX_LOOSE {
            return false;
        }

        // Second try for the ends that are left: the nearest start.
        let starts: Vec<P> = loose.iter().map(|l| l[0]).collect();
        let stops: Vec<P> = loose.iter().map(|l| l[l.len() - 1]).collect();
        let Some(next) = join(&stops, &starts, CRACK) else {
            return false;
        };
        if next.iter().any(Option::is_none) {
            return false;
        }
        let mut done = vec![false; loose.len()];
        for seed in 0..loose.len() {
            let mut at = seed;
            if done[seed] {
                continue;
            }
            while !done[at] {
                done[at] = true;
                self.points.append(&mut loose[at]);
                at = next[at].unwrap_or(at);
            }
            self.ends.push(self.points.len());
        }
        true
    }
}

/// Points are spread well enough by one multiplication. The standard hasher is built against
/// chosen keys and takes most of the time of a cut.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u64(&mut self, x: u64) {
        let m = (self.0 ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = m ^ (m >> 32);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}
