//! D12 straight pull experiment. X runs down the bore, Z starts at the bed.
use crate::u1_assembly::{MultiBodyVolumePart, build_multibody_with_layers};
use drawplate_contracts::{DesignDoc, FilamentKind, MeshBuffers, NozzleMaterial};

type Point = [f64; 3];
const RADIUS: f64 = 6.0;
const HALF: f64 = 7.2;
const END: f64 = 12.0;
const LAYER: f64 = 0.24;
const SPINE: f64 = 0.62; // half width

// Five columns, top row first. Square corners avoid diagonal point contacts.
const LETTERS: [[u8; 7]; 4] = [
    [31, 17, 17, 31, 17, 17, 17],
    [30, 19, 19, 30, 19, 19, 30],
    [31, 16, 16, 16, 16, 16, 31],
    [30, 19, 17, 17, 17, 19, 30],
];

#[derive(Default)]
struct Surface(Vec<Point>);

impl Surface {
    fn quad(&mut self, [a, b, c, d]: [Point; 4]) {
        self.0.extend([a, b, c, a, c, d]);
    }

    fn part(self, y: f64, label: String, extruder: u8, doc: &DesignDoc) -> MultiBodyVolumePart {
        let slot = &doc.printer_profile.effective_toolheads()[usize::from(extruder - 1)];
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        let mut positions = Vec::with_capacity(self.0.len() * 3);
        let mut volume = 0.;
        for &[a, b, c] in self.0.as_chunks::<3>().0 {
            volume += (a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.;
            for [x, v, z] in [a, b, c] {
                for (i, value) in [x, v + y, z].into_iter().enumerate() {
                    let value = value as f32;
                    lo[i] = lo[i].min(value);
                    hi[i] = hi[i].max(value);
                    positions.push(value);
                }
            }
        }
        MultiBodyVolumePart {
            label,
            extruder,
            filament: slot.filament,
            color_hex: slot.color_hex.clone(),
            z_range_mm: [lo[2].into(), hi[2].into()],
            sparse_infill_density_pct: None,
            sparse_infill_pattern: None,
            mesh: MeshBuffers {
                indices: (0..self.0.len() as u32).collect(),
                positions,
                bounds_min_mm: lo,
                bounds_max_mm: hi,
                volume_mm3: volume,
                estimated_grams: volume * slot.filament.density_g_cm3() / 1000.,
                estimated_minutes: 0,
                watertight: true,
                normals: vec![],
                triangle_tools: vec![],
                overhang_class: vec![],
                z_shear_risk: vec![],
                wall_thickness_um: vec![],
                face_ids: vec![],
            },
        }
    }
}

fn shell(letter: [u8; 7]) -> Surface {
    let mut s = Surface::default();
    const SIDE: usize = 18;
    const N: usize = SIDE * 4;
    let outer = |x, i: usize| {
        let t = -HALF + 2. * HALF * (i % SIDE) as f64 / SIDE as f64;
        let (y, z) = match (i / SIDE) % 4 {
            0 => (HALF, t),
            1 => (-t, HALF),
            2 => (-HALF, -t),
            _ => (t, -HALF),
        };
        [x, y, z + HALF]
    };
    let inner = |x, i: usize| {
        let a = std::f64::consts::TAU * (i % N) as f64 / N as f64 - std::f64::consts::FRAC_PI_4;
        [x, RADIUS * a.cos(), HALF + RADIUS * a.sin()]
    };
    // The outer skin alone is split along X for the engraved lettering.
    let xs = [-END, -2., -1.2, -0.4, 0.4, 1.2, 2., END];
    let cut = |col: usize, i: usize| {
        (1..=5).contains(&col) && (23..30).contains(&i) && letter[i - 23] & (1 << (5 - col)) != 0
    };
    for i in 0..N {
        let j = i + 1;
        s.quad([inner(-END, i), inner(END, i), inner(END, j), inner(-END, j)]);
        s.quad([outer(END, i), outer(END, j), inner(END, j), inner(END, i)]);
        s.quad([
            outer(-END, j),
            outer(-END, i),
            inner(-END, i),
            inner(-END, j),
        ]);
        for (col, pair) in xs.windows(2).enumerate() {
            let [x, u] = [pair[0], pair[1]];
            let high = [outer(x, i), outer(x, j), outer(u, j), outer(u, i)];
            if !cut(col, i) {
                s.quad(high);
                continue;
            }
            let low = high.map(|[x, y, z]| [x, y, z - 2. * LAYER]);
            s.quad(low);
            for (a, neighbor) in [
                cut(col - 1, i),
                cut(col, j),
                cut(col + 1, i),
                cut(col, i - 1),
            ]
            .into_iter()
            .enumerate()
            {
                let b = (a + 1) % 4;
                if !neighbor {
                    s.quad([low[b], low[a], high[a], high[b]]);
                }
            }
        }
    }
    s
}

// Loft matching trapezoids along X. Emit only boundary faces, including the two
// pad ends above the uninterrupted spine. Shared edges weld at serialization.
fn band(s: &mut Surface, a: [Point; 4], b: [Point; 4], caps: [bool; 2], faces: [bool; 4]) {
    if caps[0] {
        let mut rev = a;
        rev.reverse();
        s.quad(rev);
    }
    if caps[1] {
        s.quad(b);
    }
    for (i, show) in faces.into_iter().enumerate() {
        let j = (i + 1) % 4;
        if show {
            s.quad([a[i], a[j], b[j], b[i]]);
        }
    }
}

fn ribbon(width: f64, gap: f64) -> Surface {
    let mut s = Surface::default();
    let pad = width / 2.;
    let roof = HALF + RADIUS - LAYER - gap;
    let shoulder = roof - LAYER - (pad - SPINE);
    // A 2 mm foot fits the bore at Z=1.30, below the first in-bore slice at 1.32.
    // Thicken the external grip down to the bed, tapering before the inlet.
    let section = |x: f64, level: usize| {
        let profile = if x <= -14. {
            [
                (1.8, 0.),
                (1.8, 0.72),
                (1.8, shoulder),
                (pad, roof - LAYER),
                (pad, roof),
            ]
        } else {
            [
                (1., 1.30),
                (SPINE, 1.92),
                (SPINE, shoulder),
                (pad, roof - LAYER),
                (pad, roof),
            ]
        };
        let (w, z) = profile[level];
        let (v, h) = profile[level + 1];
        [[x, -w, z], [x, w, z], [x, v, h], [x, -v, h]]
    };
    let xs = [-20., -14., -12.5, -END, -10., -6., -2., 2., 6., 10., END];
    for (i, pair) in xs.windows(2).enumerate() {
        let (x, u) = (pair[0], pair[1]);
        let has_pad = matches!(i, 4 | 6 | 8);
        let layers = if has_pad { 4 } else { 2 };
        for k in 0..layers {
            band(
                &mut s,
                section(x, k),
                section(u, k),
                [i == 0 || k >= 2, u == END || k >= 2],
                [k == 0, true, k + 1 == layers, true],
            );
        }
    }
    s
}

pub fn test_plate_abcd_d12() -> Vec<u8> {
    let mut doc = DesignDoc::empty();
    doc.printer_profile.nozzle_um = 600;
    doc.printer_profile.layer_height_um = 240;
    let mut heads = doc.printer_profile.effective_toolheads();
    for (h, kind) in heads.iter_mut().zip([
        FilamentKind::PLA,
        FilamentKind::PETG,
        FilamentKind::PLA,
        FilamentKind::TPU,
    ]) {
        h.filament = kind;
        h.nozzle_material = NozzleMaterial::HardenedSteel;
        h.max_volumetric_flow_mm3_s = kind.max_safe_flow_mm3_s(600);
    }
    doc.printer_profile.toolheads = Some(heads);
    let mut parts = Vec::new();
    for (i, letter) in LETTERS.into_iter().enumerate() {
        let name = (b'A' + i as u8) as char;
        let y = (1.5 - i as f64) * 24.;
        parts.push(shell(letter).part(y, format!("{name} PLA duct"), 1, &doc));
        if let Some(&(pad, gap)) = [(3., 0.), (2., 0.), (3., LAYER)].get(i) {
            parts.push(ribbon(pad, gap).part(
                y,
                format!("{name} PETG {pad} mm pads, {gap:.2} mm gap"),
                2,
                &doc,
            ));
        }
    }
    build_multibody_with_layers(&doc, Some("Ripcord ABCD D12"), &parts, false, true)
}
