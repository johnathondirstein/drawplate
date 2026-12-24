#![forbid(unsafe_code)]

//! Offline, pure-Rust 6-panel X-ray diagnostics & PNG renderer for Snapmaker U1 `.3mf` plates.
//! Zero `parry3d`/`nalgebra` dependencies. Compiles identically on native and `wasm32`.

mod diagnostics;
mod png_out;
mod raster;
mod scale_buddy;
#[cfg(test)]
mod tests;
mod vec3;

pub use diagnostics::{ScarMapResult, ScarMapSummary, compute_scar_map};

use crate::{geometry::colliding_pairs, mesh3mf::load_3mf_scene_from_bytes};
use serde::Serialize;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use vec3::V;

type Color = [u8; 3];

/// Snapmaker U1 build envelope (`mm`): 270 × 270 × 270 mm with 0.5 mm tolerance for mesh rounding.
pub const U1_BUILD_VOLUME_MM: [f64; 3] = [270.0, 270.0, 270.0];
const BUILD_VOLUME_TOL_MM: f64 = 0.5;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualCompilerReport {
    pub ok: bool,
    pub elapsed_ms: f64,
    pub bodies: Vec<diagnostics::Body>,
    pub colliding_part_pairs: usize,
    pub out_of_bounds_parts: usize,
    pub blocking_issues: Vec<String>,
    pub advisory_issues: Vec<String>,
    pub issues: Vec<String>,
    pub suggested_scale_buddy: &'static str,
}

pub fn preview_sheet_from_bytes(
    bytes: &[u8],
    buddy: &str,
    assembled: bool,
) -> Result<(VisualCompilerReport, Vec<u8>), String> {
    #[cfg(not(target_arch = "wasm32"))]
    let start = Instant::now();
    let scene = load_3mf_scene_from_bytes(bytes)?;
    let loaded = scene.parts.len();
    // Modifiers, negative volumes and support markers never become plastic.
    let (parts, meta): (Vec<_>, Vec<_>) = scene
        .parts
        .into_iter()
        .zip(scene.meta)
        .filter(|(_, m)| m.prints())
        .unzip();
    if parts.is_empty() {
        return Err("3MF contains no printable parts".into());
    }
    let not_printed = loaded - parts.len();
    let bodies = diagnostics::inspect_plate(&parts, &meta, assembled)?;
    let lo = parts
        .iter()
        .fold(V::repeat(f64::INFINITY), |v, p| v.inf(&p.aabb_min.into()));
    let hi = parts.iter().fold(V::repeat(f64::NEG_INFINITY), |v, p| {
        v.sup(&p.aabb_max.into())
    });
    let suggested_scale_buddy = scale_buddy::suggest((hi - lo).max());
    let buddy = match buddy {
        "auto" => suggested_scale_buddy,
        "mug" | "iphone" | "cat" | "hand" | "none" => buddy,
        _ => return Err("Invalid scale buddy".into()),
    };
    // Volumes of one build item may overlap: the slicer merges them into one body.
    let colliding_part_pairs =
        colliding_pairs(&parts, |i, j| meta[i].build_item != meta[j].build_item).len();
    let mut blocking_issues = Vec::new();
    let mut advisory_issues = Vec::new();
    let mut out_of_bounds_parts = 0usize;

    if colliding_part_pairs > 0 {
        blocking_issues.push(format!(
            "{colliding_part_pairs} colliding or overlapping part pair(s)"
        ));
    }
    for (b, m) in bodies.iter().zip(&meta) {
        if !(1..=4).contains(&b.extruder) {
            blocking_issues.push(format!(
                "{} uses unsupported extruder {}",
                b.name, b.extruder
            ));
        }
        if !assembled && !b.fits_u1_bed {
            out_of_bounds_parts += 1;
            let [dx, dy] = m.plate_offset_mm;
            blocking_issues.push(format!(
                "{} extends outside Snapmaker U1 270×270×270 mm build volume (X:{:.1}..{:.1}, Y:{:.1}..{:.1}, Z:{:.1}..{:.1} mm)",
                b.name,
                b.aabb_min_mm[0] - dx, b.aabb_max_mm[0] - dx,
                b.aabb_min_mm[1] - dy, b.aabb_max_mm[1] - dy,
                b.aabb_min_mm[2], b.aabb_max_mm[2],
            ));
        }
        if !assembled && b.stability_grade == "tip_over_risk" {
            blocking_issues.push(format!("{} may tip or floats above the print bed", b.name));
        }
    }
    let ok = blocking_issues.is_empty();
    if not_printed > 0 {
        advisory_issues.push(format!(
            "{not_printed} non-printing volume(s) left out of the checks (modifier, negative, support marker or unprintable item)"
        ));
    }
    for b in &bodies {
        if b.overhang_risk {
            advisory_issues.push(format!("{} has overhangs steeper than 45°", b.name));
        }
        if b.thin_feature_risk {
            advisory_issues.push(format!("{} has a dimension thinner than 1.2 mm", b.name));
        }
        if b.stability_grade == "watch" {
            advisory_issues.push(format!("Check bed adhesion / brim for {}", b.name));
        }
    }
    let mut issues = blocking_issues.clone();
    issues.extend(advisory_issues.iter().cloned());

    let rgb = raster::render(&parts, &bodies, lo, hi, buddy);
    let png = png_out::encode(&rgb);
    #[cfg(not(target_arch = "wasm32"))]
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    #[cfg(target_arch = "wasm32")]
    let elapsed_ms = 0.0;
    Ok((
        VisualCompilerReport {
            ok,
            elapsed_ms,
            bodies,
            colliding_part_pairs,
            out_of_bounds_parts,
            blocking_issues,
            advisory_issues,
            issues,
            suggested_scale_buddy,
        },
        png,
    ))
}
