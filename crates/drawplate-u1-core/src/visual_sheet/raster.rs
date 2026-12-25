#![forbid(unsafe_code)]

use super::{
    Color, V,
    diagnostics::Body,
    png_out::{Canvas, HEIGHT, WIDTH},
    scale_buddy::Buddy,
};
use crate::{bvh::mesh_triangle, mesh3mf::MeshPart3mf};

struct Camera {
    right: V,
    up: V,
    eye: V,
    offset: V,
    zoom: f64,
}

impl Camera {
    fn fit(index: usize, lo: V, hi: V, buddy: &Buddy) -> Self {
        let eye = match index {
            1 => V::new(-0.72, 1., 0.58),
            2 => V::z(),
            3 => -V::y(),
            4 => V::y(),
            _ => V::new(0.72, -1., 0.58),
        }
        .normalize();
        let right = if index == 2 {
            V::x()
        } else {
            V::z().cross(&eye).normalize()
        };
        let up = eye.cross(&right);
        let mut cam = Self {
            right,
            up,
            eye,
            offset: V::zeros(),
            zoom: 1.,
        };
        let mut min = V::repeat(f64::INFINITY);
        let mut max = -min;
        let mut include = |p: V, r: f64| {
            let v = cam.project(p);
            min = min.inf(&v.add_scalar(-r));
            max = max.sup(&v.add_scalar(r));
        };
        for x in [lo.x, hi.x] {
            for y in [lo.y, hi.y] {
                for z in [lo.z, hi.z] {
                    include(V::new(x, y, z), 0.);
                }
            }
        }
        if index == 2 {
            include(V::zeros(), 0.);
            include(V::new(270., 270., 0.), 0.);
        }
        if index == 3 {
            for &v in buddy.faces.iter().flatten() {
                include(v, 0.);
            }
        }
        let size = max - min;
        cam.zoom = (350. / size.x).min(304. / size.y).min(1e4);
        cam.offset = V::new(200., 207., 0.) - (min + max) * (cam.zoom / 2.);
        cam
    }
    fn project(&self, v: V) -> V {
        self.offset + V::new(v.dot(&self.right), -v.dot(&self.up), v.dot(&self.eye)) * self.zoom
    }
}

fn bed(canvas: &mut Canvas, cam: &Camera, index: usize, lo: V, hi: V) {
    if index == 3 {
        let y = cam.project(V::zeros()).y;
        canvas.line(V::new(16., y, 0.), V::new(384., y, 0.), [115, 127, 137]);
    } else if index <= 2 {
        let (a, b, step) = if index == 2 {
            (V::zeros(), V::repeat(270.), 30.)
        } else {
            let step = (hi - lo).max().max(0.1) / 8.;
            let center = (lo + hi) / 2.;
            (
                center.add_scalar(-12. * step),
                center.add_scalar(12. * step),
                step,
            )
        };
        let n = ((b.x - a.x) / step).round() as usize;
        for i in 0..=n {
            let x = a.x + i as f64 * step;
            let y = a.y + i as f64 * step;
            let color = if index == 2 && (i == 0 || i == n) {
                [115, 127, 137]
            } else {
                [54, 60, 67]
            };
            let p = |x, y| cam.project(V::new(x, y, 0.));
            canvas.line(p(x, a.y), p(x, b.y), color);
            canvas.line(p(a.x, y), p(b.x, y), color);
        }
    }
}

fn shade(base: Color, n: V, cam: &Camera) -> Color {
    let key = (-cam.right + cam.up * 1.6 + cam.eye).normalize();
    let fill = (cam.right + cam.up * 0.4 - cam.eye * 0.25).normalize();
    let highlight = (key + cam.eye).normalize().dot(&n).max(0.).powi(24);
    let light = 0.58 + 0.14 * n.z + 0.36 * key.dot(&n).max(0.) + 0.24 * fill.dot(&n).max(0.);
    // Reflected studio light keeps charcoal edges visible against the dark surround.
    let bounce = if base == material(3) {
        23. + 18. * (1. - n.dot(&cam.eye).abs())
    } else {
        0.
    };
    base.map(|v| (v as f64 * light + 42. * highlight + bounce) as u8)
}

fn material(head: u8) -> Color {
    match head {
        1 => [232, 228, 218],
        2 => [127, 163, 136],
        3 => [62, 66, 74],
        4 => [92, 122, 153],
        _ => [160, 161, 162],
    }
}

type Cuts = Vec<Vec<f64>>;

// Clip to the retained half-space and collect intersections for even/odd cap fill.
fn section(
    tri: [V; 3],
    mid: f64,
    cam: &Camera,
    canvas: &mut Canvas,
    cuts: &mut Cuts,
    color: Color,
) {
    let mut poly = [V::zeros(); 4];
    let mut n = 0;
    let mut first = None;
    for i in 0..3 {
        let (a, b) = (tri[i], tri[(i + 1) % 3]);
        if a.y <= mid {
            poly[n] = cam.project(a);
            n += 1;
        }
        if (a.y <= mid) != (b.y <= mid) {
            let v = cam.project(a + (b - a) * ((mid - a.y) / (b.y - a.y)));
            poly[n] = v;
            n += 1;
            if let Some(u) = first {
                cut_line(cuts, u, v);
            }
            first = Some(v);
        }
    }
    for j in 2..n {
        canvas.triangle([poly[0], poly[j - 1], poly[j]], color);
    }
}

fn cut_line(cuts: &mut Cuts, a: V, b: V) {
    if !a.x.is_finite() || !a.y.is_finite() || !b.x.is_finite() || !b.y.is_finite() {
        return;
    }
    let (a, b) = if a.y < b.y { (a, b) } else { (b, a) };
    let y0 = (a.y.ceil().max(0.0) as usize).min(cuts.len());
    let y1 = (b.y.ceil().max(0.0) as usize).min(cuts.len());
    if y0 >= y1 {
        return;
    }
    for (offset, row) in cuts[y0..y1].iter_mut().enumerate() {
        let y = y0 + offset;
        row.push(a.x + (b.x - a.x) * (y as f64 - a.y) / (b.y - a.y));
    }
}

fn fill_cuts(canvas: &mut Canvas, cuts: &mut Cuts) {
    const PANEL_MAX_X: usize = 399;
    for (y, row) in cuts.iter_mut().enumerate() {
        row.sort_by(f64::total_cmp);
        for pair in row.as_chunks::<2>().0 {
            if !pair[0].is_finite() || !pair[1].is_finite() {
                continue;
            }
            let a = (pair[0].round().max(0.0) as usize).min(PANEL_MAX_X);
            let b = (pair[1].round().max(0.0) as usize).min(PANEL_MAX_X);
            if a <= b {
                canvas.cut_span(y, a, b);
            }
        }
        row.clear();
    }
}

fn panel(
    index: usize,
    parts: &[MeshPart3mf],
    bodies: &[Body],
    lo: V,
    hi: V,
    buddy: &Buddy,
) -> Vec<Color> {
    let cam = Camera::fit(index, lo, hi, buddy);
    let mut canvas = Canvas::new();
    bed(&mut canvas, &cam, index, lo, hi);
    let mid = (lo.y + hi.y) * 0.5;
    let mut cuts = vec![Vec::new(); 400];
    let mut order: Vec<_> = parts.iter().zip(bodies).collect();
    if index == 5 {
        order.sort_by_key(|(_, b)| b.stability_grade == "tip_over_risk" || b.overhang_risk);
    }
    for (p, body) in order {
        let tip = body.stability_grade == "tip_over_risk";
        let risk = tip || body.overhang_risk;
        let base = if index == 5 && risk {
            if tip { [252, 78, 64] } else { [255, 173, 61] }
        } else {
            material(body.extruder)
        };
        for &t in &p.tris {
            let Some(tri) = mesh_triangle(&p.verts, t).map(|corners| corners.map(V::from)) else {
                continue;
            };
            let [a, b, c] = tri;
            let Some(n) = (b - a).cross(&(c - a)).try_normalize(1e-12) else {
                continue;
            };
            let back = n.dot(&cam.eye) < 0.;
            if index == 4 {
                // A midplane can fall in the assembly gap between two wall halves.
                // Tint adjacent seam faces without changing the clipping plane.
                let color = if back {
                    shade([220, 102, 63], -n, &cam)
                } else if tri.iter().all(|v| (v.y - mid).abs() <= 0.15) {
                    [244, 148, 84]
                } else {
                    shade(base, n, &cam)
                };
                section(tri, mid, &cam, &mut canvas, &mut cuts, color);
            } else {
                canvas.triangle(tri.map(|v| cam.project(v)), shade(base, n, &cam));
            }
        }
        if index == 4 {
            fill_cuts(&mut canvas, &mut cuts);
        }
        if index == 5 && !risk {
            canvas.resolve(0.32, Some([165, 181, 190]));
        }
    }
    canvas.resolve(1., None);
    let mut legend = "";
    if index == 3 {
        for &[a, b, c] in &buddy.faces {
            let Some(n) = (b - a).cross(&(c - a)).try_normalize(1e-10) else {
                continue;
            };
            canvas.triangle(
                [a, b, c].map(|v| cam.project(v)),
                shade([112, 199, 201], n, &cam),
            );
        }
        canvas.resolve(0.48, Some([145, 221, 217]));
        legend = buddy.label;
    }
    canvas.finish(index, legend)
}

pub(super) fn render(
    parts: &[MeshPart3mf],
    bodies: &[Body],
    lo: V,
    hi: V,
    kind: &str,
) -> Vec<Color> {
    let buddy = Buddy::new(kind, hi.x, (hi - lo).max());
    let mut rgb = vec![[0; 3]; WIDTH * HEIGHT];
    for i in 0..6 {
        let pixels = panel(i, parts, bodies, lo, hi, &buddy);
        for (y, row) in pixels.as_chunks::<400>().0.iter().enumerate() {
            let offset = (i / 3 * 400 + y) * WIDTH + i % 3 * 400;
            rgb[offset..offset + 400].copy_from_slice(row);
        }
    }
    rgb
}
