//! Close the newly exposed Z cuts of individual tool volumes. Sweep all
//! contours at a height together so holes and disconnected islands survive.
//! Every extra point in a boundary edge is also inserted in its wall triangle.

use std::collections::{BTreeMap, BTreeSet, HashMap};

type Edge = (u32, u32);
type Row = BTreeMap<i64, u32>;
type Point = [f32; 3];
type Tri = [u32; 3];

fn grid(value: f32) -> i64 {
    (value as f64 * 10_000.).round() as i64
}

pub(super) fn cap_horizontal_seams(vertices: &mut Vec<Point>, tris: &mut Vec<Tri>) {
    // The exposed edges run in the opposite direction to their mating cap.
    let mut open = BTreeSet::new();
    for &[a, b, c] in tris.iter() {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            let z = grid(vertices[a as usize][2]);
            if z == grid(vertices[b as usize][2]) && !open.remove(&(z, a, b)) {
                open.insert((z, b, a));
            }
        }
    }
    let mut planes = BTreeMap::<i64, Vec<Edge>>::new();
    for (z, a, b) in open {
        planes.entry(z).or_default().push((a, b));
    }
    let mut splits = HashMap::new();
    let mut caps = Vec::new();
    for edges in planes.values() {
        sweep(vertices, edges, &mut caps, &mut splits);
    }
    if !splits.is_empty() {
        let original = std::mem::take(tris);
        for tri in original {
            let mut outline = Vec::new();
            let mut split_edges = 0;
            let mut apex = 0;
            for i in 0..3 {
                let a = tri[i];
                let b = tri[(i + 1) % 3];
                let (lo, hi) = if vertices[a as usize][1] < vertices[b as usize][1] {
                    (a, b)
                } else {
                    (b, a)
                };
                if let Some(inner) = splits.get(&(lo, hi)) {
                    split_edges += 1;
                    apex = tri[(i + 2) % 3];
                    if outline.is_empty() {
                        outline.extend_from_slice(&tri[..i]);
                    }
                    outline.push(a);
                    if lo == a {
                        outline.extend(inner);
                    } else {
                        outline.extend(inner.iter().rev());
                    }
                } else if !outline.is_empty() {
                    outline.push(a);
                }
            }
            if outline.is_empty() {
                tris.push(tri);
            } else if split_edges == 1 {
                // The apex already lies off the split edge, so one fan from it
                // preserves every sub-edge without an extra centroid.
                for i in 0..outline.len() {
                    let a = outline[i];
                    let b = outline[(i + 1) % outline.len()];
                    if a != apex && b != apex {
                        tris.push([apex, a, b]);
                    }
                }
            } else {
                // A general triangle may have more than one cut edge.
                let centre = vertices.len() as u32;
                vertices.push(std::array::from_fn(|k| {
                    tri.iter().map(|&i| vertices[i as usize][k]).sum::<f32>() / 3.
                }));
                for i in 0..outline.len() {
                    tris.push([outline[i], outline[(i + 1) % outline.len()], centre]);
                }
            }
        }
    }
    tris.extend(caps);
}

struct Strip {
    y0: i64,
    y1: i64,
    bottom: [i64; 2],
    top: [i64; 2],
    upward: bool,
}

fn sweep(
    vertices: &mut Vec<Point>,
    edges: &[Edge],
    caps: &mut Vec<Tri>,
    splits: &mut HashMap<Edge, Vec<u32>>,
) {
    let mut rows = BTreeMap::<i64, Row>::new();
    let mut starts = BTreeMap::<i64, Vec<(u32, u32, bool)>>::new();
    let mut balance = HashMap::<u32, i32>::new();
    for &(a, b) in edges {
        *balance.entry(a).or_default() += 1;
        *balance.entry(b).or_default() -= 1;
        let [x, y, _] = vertices[a as usize].map(grid);
        let yb = grid(vertices[b as usize][1]);
        rows.entry(y).or_default().insert(x, a);
        if y != yb {
            let edge = if y < yb { (a, b, false) } else { (b, a, true) };
            starts.entry(y.min(yb)).or_default().push(edge);
        }
    }
    // Never turn a non-horizontal painted surface into a spurious volume.
    if balance.values().any(|&d| d != 0) {
        return;
    }
    let levels: Vec<_> = rows.keys().copied().collect();
    let mut active: Vec<(u32, u32, bool)> = Vec::new();
    let mut strips = Vec::<Strip>::new();
    let mut last = HashMap::<[Edge; 2], usize>::new();
    for pair in levels.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        active.retain(|&(_, hi, _)| grid(vertices[hi as usize][1]) > y0);
        active.extend(starts.remove(&y0).unwrap_or_default());
        let mut spans = Vec::with_capacity(active.len());
        for &(lo, hi, up) in &active {
            let [ax, ay, _] = vertices[lo as usize].map(grid);
            let [bx, by, _] = vertices[hi as usize].map(grid);
            let x_at =
                |y| ax + (((bx - ax) as f64 * (y - ay) as f64) / (by - ay) as f64).round() as i64;
            let (x0, x1) = (x_at(y0), x_at(y1));
            spans.push((x0, x1, up, (lo, hi)));
        }
        spans.sort_unstable_by_key(|s| s.0 + s.1);
        for pair in spans.as_chunks::<2>().0 {
            let [left, right] = *pair;
            if left.0 > right.0 || left.1 > right.1 {
                // Intersecting (non-simple) contour.
                continue;
            }
            let key = [left.3, right.3];
            let top = [left.1, right.1];
            // A sweep event in a distant cell must not split this strip.
            // Continue until at least one of its two bounding edges changes.
            if let Some(&index) = last.get(&key)
                && strips[index].y1 == y0
            {
                strips[index].y1 = y1;
                strips[index].top = top;
                continue;
            }
            last.insert(key, strips.len());
            strips.push(Strip {
                y0,
                y1,
                bottom: [left.0, right.0],
                top,
                upward: left.2,
            });
            // A through edge changing neighbors needs one new wall vertex,
            // shared by the ending strip and the starting strip.
            for &(x, _, _, edge @ (lo, _)) in pair {
                if grid(vertices[lo as usize][1]) < y0 {
                    let id = *rows.get_mut(&y0).unwrap().entry(x).or_insert_with(|| {
                        let id = vertices.len() as u32;
                        vertices.push([
                            x as f32 / 10_000.,
                            y0 as f32 / 10_000.,
                            vertices[lo as usize][2],
                        ]);
                        id
                    });
                    splits.entry(edge).or_default().push(id);
                }
            }
        }
    }
    for strip in strips {
        let row = |y, [lo, hi]: [i64; 2]| {
            rows[&y]
                .range(lo..=hi)
                .map(|(_, &id)| id)
                .collect::<Vec<_>>()
        };
        let lower = row(strip.y0, strip.bottom);
        let upper = row(strip.y1, strip.top);
        let (mut i, mut j) = (0, 0);
        while i + 1 < lower.len() || j + 1 < upper.len() {
            let mut tri = if i + 1 < lower.len()
                && (j + 1 == upper.len()
                    || vertices[lower[i + 1] as usize][0] <= vertices[upper[j + 1] as usize][0])
            {
                i += 1;
                [lower[i - 1], lower[i], upper[j]]
            } else {
                j += 1;
                [lower[i], upper[j], upper[j - 1]]
            };
            if !strip.upward {
                tri.swap(1, 2);
            }
            caps.push(tri);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staggered_separate_bodies_do_not_subdivide_each_other() {
        let mut vertices = Vec::new();
        let mut tris = Vec::new();
        for i in 0..24 {
            let base = vertices.len() as u32;
            let x = 3. * i as f32;
            let y = 0.07 * i as f32;
            for z in [0., 1.] {
                vertices.extend([
                    [x, y, z],
                    [x + 2., y, z],
                    [x + 2., y + 4., z],
                    [x, y + 4., z],
                ]);
            }
            for k in 0..4 {
                let a = base + k;
                let b = base + (k + 1) % 4;
                tris.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
            }
        }
        cap_horizontal_seams(&mut vertices, &mut tris);
        assert_eq!(vertices.len(), 24 * 8);
        assert_eq!(tris.len(), 24 * 12);
        let mut edges = BTreeSet::new();
        for [a, b, c] in tris {
            for edge in [(a, b), (b, c), (c, a)] {
                assert!(edges.insert(edge));
            }
        }
        assert!(edges.iter().all(|&(a, b)| edges.contains(&(b, a))));
    }
}
