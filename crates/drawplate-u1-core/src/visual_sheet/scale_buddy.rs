#![forbid(unsafe_code)]

use super::V;
use std::f64::consts::{PI, TAU};

pub(super) fn suggest(span: f64) -> &'static str {
    if span > 260. {
        "cat"
    } else if span > 90. {
        "mug"
    } else if span > 45. {
        "iphone"
    } else {
        "hand"
    }
}

// All reference surfaces are in millimetres, with their feet at Z=0.
#[derive(Default)]
pub(super) struct Buddy {
    pub faces: Vec<[V; 3]>,
    pub label: &'static str,
}

impl Buddy {
    fn quad(&mut self, a: V, b: V, c: V, d: V) {
        self.faces.extend([[a, b, c], [a, c, d]]);
    }

    fn surface(&mut self, n: usize, m: usize, point: impl Fn(f64, f64) -> V) {
        for i in 0..n {
            let (u, s) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
            for j in 0..m {
                let (v, t) = (j as f64 / m as f64, (j + 1) as f64 / m as f64);
                self.quad(point(u, v), point(s, v), point(s, t), point(u, t));
            }
        }
    }

    fn oval(&mut self, center: V, r: V) {
        self.surface(40, 20, |u, v| {
            let (sy, cx) = (u * TAU).sin_cos();
            let (z, w) = ((v - 0.5) * PI).sin_cos();
            center + V::new(cx * w, sy * w, z).component_mul(&r)
        });
    }

    fn mug(&mut self) {
        self.label = "MUG  95 MM";
        self.surface(64, 1, |u, v| {
            V::new(41. * (TAU * u).cos(), 41. * (TAU * u).sin(), 95. * v)
        });
        self.surface(32, 16, |u, v| {
            let angle = PI * (u - 0.5);
            let (s, c) = (TAU * v).sin_cos();
            V::new(
                39. + (24. + 5. * c) * angle.cos(),
                5. * s,
                49. + (29. + 5. * c) * angle.sin(),
            )
        });
    }

    fn phone(&mut self) {
        self.label = "IPHONE  147 MM";
        for y in [-4., 4.] {
            let center = V::new(0., y, 73.5);
            let mut rim = Vec::new();
            for i in 0..4 {
                let x = if i == 0 || i == 3 { 27.5 } else { -27.5 };
                let z = if i < 2 { 139. } else { 8. };
                for j in 0..=8 {
                    let (s, c) = ((i * 8 + j) as f64 * TAU / 32.).sin_cos();
                    rim.push(V::new(x + 8. * c, y, z + 8. * s));
                }
            }
            for i in 0..rim.len() {
                let (a, b) = (rim[i], rim[(i + 1) % rim.len()]);
                if y < 0. {
                    self.faces.push([center, a, b]);
                    let depth = V::y() * 8.;
                    self.quad(a, a + depth, b + depth, b);
                } else {
                    self.faces.push([center, b, a]);
                }
            }
        }
    }

    fn cat(&mut self) {
        self.label = "CAT  340 MM";
        self.surface(64, 20, |u, v| {
            let (s, c) = (TAU * u).sin_cos();
            let (z, r) = (v * PI * 0.5).sin_cos();
            V::new(12. + 158. * c * r, 120. * s * r, 142. * z)
        });
        self.oval(V::new(-105., -55., 71.), V::new(65., 61., 65.));
        for sign in [-1., 1.] {
            self.surface(20, 1, |u, v| {
                V::new(
                    -105. + sign * (32. + 18. * v) + 26. * (TAU * u).cos() * (1. - v),
                    -55. + 20. * (TAU * u).sin() * (1. - v),
                    106. + 64. * v,
                )
            });
        }
        self.oval(V::new(13., -95., 24.), V::new(125., 25., 24.));
    }

    // Join successive elliptical sections (height, centre X, half width, half depth).
    fn loft(&mut self, sections: &[[f64; 4]]) {
        for pair in sections.windows(2) {
            self.surface(32, 1, |u, v| {
                let [z, x, w, d] = pair[v as usize];
                let (s, c) = (u * TAU).sin_cos();
                V::new(x + w * c, d * s, z)
            });
        }
    }

    fn hand(&mut self) {
        self.label = "HAND  185 MM";
        self.loft(&[
            [0., 53., 25., 11.],
            [21., 51., 27., 12.],
            [48., 49., 33., 14.],
            [80., 51., 34., 13.],
            [99., 50., 32., 11.],
            [110., 44., 26., 6.],
        ]);
        for (x, top, lean) in [
            (25., 171., -2.),
            (43., 185., -1.),
            (60., 175., 1.),
            (76., 151., 2.),
        ] {
            self.loft(&[
                [84., x, 9., 11.],
                [108., x, 8., 9.],
                [top - 24., x + lean, 7.5, 8.],
                [top - 7., x + lean, 6.5, 6.5],
                [top - 2., x + lean, 5., 5.],
                [top, x + lean, 0., 0.],
            ]);
        }
        self.loft(&[
            [23., 31., 3., 4.],
            [48., 22., 10., 12.],
            [72., 12., 10., 10.],
            [91., 8., 8., 9.],
            [98., 8., 6., 5.],
            [101., 9., 0., 0.],
        ]);
    }

    pub fn new(kind: &str, right: f64, span: f64) -> Self {
        let mut b = Self::default();
        match kind {
            "cat" => b.cat(),
            "mug" => b.mug(),
            "iphone" => b.phone(),
            "hand" => b.hand(),
            _ => return b,
        }
        let left = b
            .faces
            .iter()
            .flatten()
            .map(|v| v.x)
            .fold(f64::INFINITY, f64::min);
        for v in b.faces.iter_mut().flatten() {
            v.x += right + span.mul_add(0.08, 10.) - left;
        }
        b
    }
}
