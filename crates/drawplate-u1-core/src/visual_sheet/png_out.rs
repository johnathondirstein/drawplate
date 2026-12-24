#![forbid(unsafe_code)]

use drawplate_3mf::crc32_ieee;

pub(super) const WIDTH: usize = 1200;
pub(super) const HEIGHT: usize = 800;

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    png.extend(crc32_ieee(&png[start..]).to_be_bytes());
}

pub(super) fn encode(rgb: &[[u8; 3]]) -> Vec<u8> {
    assert_eq!(rgb.len(), WIDTH * HEIGHT);
    let mut raw = Vec::with_capacity(rgb.len() * 3 + HEIGHT);
    for row in rgb.as_chunks::<WIDTH>().0 {
        raw.push(0);
        raw.extend_from_slice(row.as_flattened());
    }
    let mut zlib = Vec::with_capacity(raw.len() + 256);
    zlib.extend([0x78, 0x01]);
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(block) = blocks.next() {
        zlib.push(u8::from(blocks.peek().is_none()));
        let len = block.len() as u16;
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    // 5552 bytes is the largest safe run between reductions for u32.
    for run in raw.chunks(5552) {
        for &byte in run {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut png = Vec::with_capacity(zlib.len() + 57);
    png.extend(b"\x89PNG\r\n\x1a\n");
    let mut header = Vec::new();
    header.extend((WIDTH as u32).to_be_bytes());
    header.extend((HEIGHT as u32).to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

// Five columns, low bit at the cap line.
fn glyph(c: char) -> [u8; 5] {
    match c {
        'A' => [126, 9, 9, 9, 126],
        'B' => [127, 73, 73, 73, 54],
        'C' => [62, 65, 65, 65, 34],
        'D' => [127, 65, 65, 34, 28],
        'E' => [127, 73, 73, 73, 65],
        'F' => [127, 9, 9, 9, 1],
        'G' => [62, 65, 73, 73, 122],
        'H' => [127, 8, 8, 8, 127],
        'I' => [65, 65, 127, 65, 65],
        'J' => [32, 64, 65, 63, 1],
        'K' => [127, 8, 20, 34, 65],
        'L' => [127, 64, 64, 64, 64],
        'M' => [127, 2, 12, 2, 127],
        'N' => [127, 4, 8, 16, 127],
        'O' => [62, 65, 65, 65, 62],
        'P' => [127, 9, 9, 9, 6],
        'Q' => [62, 65, 81, 33, 94],
        'R' => [127, 9, 25, 41, 70],
        'S' => [70, 73, 73, 73, 49],
        'T' => [1, 1, 127, 1, 1],
        'U' => [63, 64, 64, 64, 63],
        'V' => [31, 32, 64, 32, 31],
        'W' => [63, 64, 56, 64, 63],
        'X' => [99, 20, 8, 20, 99],
        'Y' => [7, 8, 112, 8, 7],
        'Z' => [97, 81, 73, 69, 67],
        '0' => [62, 81, 73, 69, 62],
        '1' => [0, 66, 127, 64, 0],
        '2' => [66, 97, 81, 73, 70],
        '3' => [34, 65, 73, 73, 54],
        '4' => [24, 20, 18, 127, 16],
        '5' => [39, 69, 69, 69, 57],
        '6' => [62, 73, 73, 73, 48],
        '7' => [1, 1, 113, 9, 7],
        '8' => [54, 73, 73, 73, 54],
        '9' => [6, 73, 73, 73, 62],
        '/' => [64, 48, 8, 6, 1],
        '+' => [8, 8, 62, 8, 8],
        '-' => [8; 5],
        _ => [0; 5],
    }
}

pub(super) fn label(
    pixels: &mut [[u8; 3]],
    x: usize,
    y: usize,
    size: usize,
    text: &str,
    color: [u8; 3],
) {
    for (i, c) in text.chars().enumerate() {
        for (col, bits) in glyph(c).iter().enumerate() {
            for row in 0..7 * size {
                if bits & (1 << (row / size)) != 0 {
                    let at = (y + row) * 400 + x + (i * 6 + col) * size;
                    pixels[at..at + size].fill(color);
                }
            }
        }
    }
}

use super::{Color, V};
pub(super) struct Canvas {
    pub rgb: Vec<Color>,
    depth: Vec<f64>,
    layer: Vec<Color>,
}

fn blend(a: Color, b: Color, t: f64) -> Color {
    std::array::from_fn(|i| (a[i] as f64 * (1. - t) + b[i] as f64 * t) as u8)
}

impl Canvas {
    pub fn new() -> Self {
        let mut rgb = Vec::with_capacity(160000);
        for y in 0..400 {
            let t = y as f64 / 400.;
            rgb.extend([blend([24, 27, 32], [43, 48, 54], t); 400]);
        }
        Self {
            rgb,
            depth: vec![f64::NEG_INFINITY; 160000],
            layer: vec![[0; 3]; 160000],
        }
    }

    pub fn cut_span(&mut self, y: usize, a: usize, b: usize) {
        let start = y * 400 + a;
        let end = y * 400 + b;
        self.layer[start..=end].fill([255, 169, 93]);
        self.layer[start] = [255, 216, 160];
        self.layer[end] = [255, 216, 160];
        // The section plane faces the camera and is in front of all retained geometry.
        self.depth[start..=end].fill(f64::MAX);
    }

    // Composite the nearest surface once so triangulation never changes opacity.
    pub fn resolve(&mut self, alpha: f64, outline: Option<Color>) {
        for i in 401..159599 {
            if !self.depth[i].is_finite() {
                continue;
            }
            let edge = outline.filter(|_| {
                [i - 1, i + 1, i - 400, i + 400]
                    .iter()
                    .any(|&j| !self.depth[j].is_finite())
            });
            self.rgb[i] = edge.unwrap_or_else(|| blend(self.rgb[i], self.layer[i], alpha));
        }
        self.depth.fill(f64::NEG_INFINITY);
    }

    pub fn line(&mut self, a: V, b: V, color: Color) {
        let d = b - a;
        let n = d.x.abs().max(d.y.abs()).ceil().max(1.);
        // Clip long grid lines before stepping through the visible pixels.
        let (mut lo, mut hi) = (0f64, 1f64);
        for k in 0..2 {
            if d[k] == 0. {
                continue;
            }
            let u = -a[k] / d[k];
            let v = (399. - a[k]) / d[k];
            lo = lo.max(u.min(v));
            hi = hi.min(u.max(v));
        }
        if lo > hi {
            return;
        }
        let count = ((hi - lo) * n).ceil() as usize;
        for i in 0..=count {
            let v = a + d * (lo + i as f64 / n);
            let (x, y) = (v.x.round(), v.y.round());
            if (1.0..399.).contains(&x) && (39.0..392.).contains(&y) {
                self.rgb[y as usize * 400 + x as usize] = color;
            }
        }
    }

    pub fn triangle(&mut self, [a, b, c]: [V; 3], color: Color) {
        let lo = a.inf(&b).inf(&c);
        let hi = a.sup(&b).sup(&c);
        let u = b - a;
        let v = c - a;
        let det = u.x * v.y - u.y * v.x;
        if det.abs() < 1e-9 {
            return;
        }
        let inv = det.recip();
        for y in lo.y.ceil().max(1.) as usize..=hi.y.min(398.) as usize {
            let dy = y as f64 - a.y;
            for x in lo.x.ceil().max(1.) as usize..=hi.x.min(398.) as usize {
                let dx = x as f64 - a.x;
                let s = (dx * v.y - dy * v.x) * inv;
                let t = (dy * u.x - dx * u.y) * inv;
                if s < -1e-8 || t < -1e-8 || s + t > 1.00000001 {
                    continue;
                }
                let z = a.z + u.z * s + v.z * t;
                let i = y * 400 + x;
                if z > self.depth[i] {
                    self.depth[i] = z;
                    self.layer[i] = color;
                }
            }
        }
    }

    pub fn finish(mut self, index: usize, legend: &str) -> Vec<Color> {
        let ink = [225, 230, 232];
        let accent = [141, 196, 192];
        let title = [
            "FRONT 3/4",
            "REAR 3/4",
            "TOP PLAN",
            "SIDE + SCALE",
            "MID-SECTION",
            "X-RAY + RISKS",
        ][index];
        label(&mut self.rgb, 16, 16, 2, title, ink);
        label(
            &mut self.rgb,
            360,
            16,
            2,
            &format!("0{}", index + 1),
            accent,
        );
        label(&mut self.rgb, 16, 376, 1, legend, accent);
        if index == 5 {
            for (x, text, color) in [
                (16, "TIP RISK", [255, 116, 98]),
                (88, "OVERHANG", [255, 188, 94]),
            ] {
                label(&mut self.rgb, x, 376, 1, text, color);
            }
        }
        for j in 0..400 {
            self.rgb[j] = [88, 94, 102];
            self.rgb[j * 400] = [88, 94, 102];
            if index % 3 == 2 {
                self.rgb[j * 400 + 399] = [88, 94, 102];
            }
            if index >= 3 {
                self.rgb[399 * 400 + j] = [88, 94, 102];
            }
        }
        self.rgb
    }
}
