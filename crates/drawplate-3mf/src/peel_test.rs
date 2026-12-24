#![forbid(unsafe_code)]

//! "Drawplate Overhang Bridge": an original 68 x 30 x 24 mm part printed twice, once with normal
//! supports and once with easy-peel supports, so the undersides can be compared by hand.

use crate::bambu_transpiler::BambuConvertReport;
use crate::stl::{StlConvertOptions, convert_stl_bytes};

// Every face lies on these planes, so neighbouring faces always share whole edges.
const X: [f32; 5] = [0.0, 14.0, 24.0, 54.0, 68.0];
const Y: [f32; 4] = [0.0, 6.0, 24.0, 30.0];
const Z: [f32; 5] = [0.0, 12.0, 18.0, 20.0, 24.0];
const CELLS: [usize; 3] = [X.len() - 1, Y.len() - 1, Z.len() - 1];

/// Whether a grid cell is inside the part.
fn solid([x, y, z]: [usize; 3]) -> bool {
    match z {
        // Two base pillars, 40 mm apart.
        0 => x == 0 || x == 3,
        // The bridge deck, whose 40 x 30 mm underside hangs over the bed.
        1 => true,
        // The upper lip, and its overhang 2 mm above the deck.
        2 => x == 0,
        _ => x == 0 || (x == 1 && y == 1),
    }
}

/// Outward-facing triangles of the part, two for each exposed cell face.
fn triangles() -> Vec<([f32; 3], [[f32; 3]; 3])> {
    let point = |[x, y, z]: [usize; 3]| [X[x], Y[y], Z[z]];
    let mut out = Vec::new();
    for x in 0..CELLS[0] {
        for y in 0..CELLS[1] {
            for z in 0..CELLS[2] {
                let cell = [x, y, z];
                if !solid(cell) {
                    continue;
                }
                for axis in 0..3 {
                    for upper in [false, true] {
                        let at_edge = if upper {
                            cell[axis] + 1 == CELLS[axis]
                        } else {
                            cell[axis] == 0
                        };
                        if !at_edge {
                            let mut next = cell;
                            next[axis] = if upper {
                                cell[axis] + 1
                            } else {
                                cell[axis] - 1
                            };
                            if solid(next) {
                                continue;
                            }
                        }
                        // `u` cross `v` points along `axis`.
                        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                        let corner = |du: usize, dv: usize| {
                            let mut c = cell;
                            c[axis] += usize::from(upper);
                            c[u] += du;
                            c[v] += dv;
                            point(c)
                        };
                        let mut quad = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
                        if !upper {
                            quad.reverse();
                        }
                        let mut normal = [0.0; 3];
                        normal[axis] = if upper { 1.0 } else { -1.0 };
                        let [a, b, c, d] = quad;
                        out.push((normal, [a, b, c]));
                        out.push((normal, [a, c, d]));
                    }
                }
            }
        }
    }
    out
}

/// The overhang bridge as a binary STL in millimetres, standing flat on `Z = 0`.
pub fn build_peel_test_stl() -> Vec<u8> {
    let triangles = triangles();
    let mut out = Vec::with_capacity(84 + triangles.len() * 50);
    out.extend_from_slice(b"Drawplate Overhang Bridge");
    out.resize(80, 0);
    out.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
    for (normal, corners) in triangles {
        for value in normal.into_iter().chain(corners.into_iter().flatten()) {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out
}

/// Builds the matched pair for Head 1: Part A with normal supports and Part B with easy-peel
/// supports. Returns `(a_3mf, b_3mf, a_report, b_report)`.
///
/// Check `release_support` on the second report. When no free head holds a release polymer,
/// `applied` is false and both parts use normal supports.
pub fn build_peel_test_pair(
    nozzle_mm: f64,
    polymers: [String; 4],
) -> Result<(Vec<u8>, Vec<u8>, BambuConvertReport, BambuConvertReport), String> {
    let stl = build_peel_test_stl();
    let mut opts = StlConvertOptions {
        nozzle_mm: Some(nozzle_mm),
        polymers: Some(polymers),
        target_head: Some(1),
        enable_supports: true,
        ..StlConvertOptions::default()
    };
    let (a, _) = convert_stl_bytes(&stl, &opts)?;
    opts.zero_scar_supports = true;
    let (b, _) = convert_stl_bytes(&stl, &opts)?;
    Ok((a.output_bytes.clone(), b.output_bytes.clone(), a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn overhang_bridge_is_watertight_outward_and_has_both_support_zones() {
        let mut edges = BTreeSet::new();
        let (mut volume, mut over_bed, mut over_part) = (0.0f32, 0.0f32, 0.0f32);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (normal, [a, b, c]) in triangles() {
            for (from, to) in [(a, b), (b, c), (c, a)] {
                assert!(edges.insert((from.map(f32::to_bits), to.map(f32::to_bits))));
            }
            let sub = |p: [f32; 3], q: [f32; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
            let cross = |p: [f32; 3], q: [f32; 3]| {
                [
                    p[1] * q[2] - p[2] * q[1],
                    p[2] * q[0] - p[0] * q[2],
                    p[0] * q[1] - p[1] * q[0],
                ]
            };
            let dot = |p: [f32; 3], q: [f32; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
            let doubled = cross(sub(b, a), sub(c, a));
            assert!(
                dot(doubled, normal) > 0.0,
                "winding disagrees with the normal"
            );
            volume += dot(a, cross(b, c)) / 6.0;
            if normal[2] < 0.0 && a[2] == 12.0 {
                over_bed += -doubled[2] / 2.0;
            } else if normal[2] < 0.0 && a[2] == 20.0 {
                over_part += -doubled[2] / 2.0;
            }
            for p in [a, b, c] {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        for (from, to) in &edges {
            assert!(edges.contains(&(*to, *from)), "open edge");
        }
        assert_eq!((lo, hi), ([0.0; 3], [68.0, 30.0, 24.0]));
        assert!((volume - 25_560.0).abs() < 1.0, "{volume}");
        assert_eq!((over_bed, over_part), (1200.0, 180.0));
        assert_eq!(crate::stl::kind(&build_peel_test_stl()), Some("stl_binary"));
    }

    #[test]
    fn matched_pair_differs_only_in_support_settings() {
        for (polymers, head) in [
            (["PLA", "PETG", "PLA", "TPU"], "2"),
            (["PLA", "PLA", "PLA", "PETG"], "4"),
        ] {
            let (a, b, a_report, b_report) =
                build_peel_test_pair(0.6, polymers.map(str::to_owned)).unwrap();
            let a = crate::inspect_3mf_zip(&a).unwrap();
            let b = crate::inspect_3mf_zip(&b).unwrap();
            for name in ["3D/3dmodel.model", "Metadata/model_settings.config"] {
                assert_eq!(a[name], b[name], "{name}");
            }
            let settings = |files: &std::collections::BTreeMap<String, String>| {
                serde_json::from_str::<serde_json::Value>(
                    &files["Metadata/project_settings.config"],
                )
                .unwrap()
            };
            let (a, b) = (settings(&a), settings(&b));
            for ps in [&a, &b] {
                assert_eq!(ps["enable_support"], "1");
                assert_eq!(ps["nozzle_diameter"][0], "0.60");
            }
            assert_eq!(a["support_interface_filament"], "0");
            assert_eq!(a["support_top_z_distance"], "0.2");
            assert_eq!(b["support_interface_filament"], head);
            assert_eq!(b["support_top_z_distance"], "0");
            assert!(a_report.release_support.is_none());
            assert!(b_report.release_support.unwrap().applied);
        }
    }
}
