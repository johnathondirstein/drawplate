#![forbid(unsafe_code)]

//! Plan the park in build coordinates. The nozzle stays lifted during travel.
//! This only establishes a clear endpoint, not clearance of a physical toolhead.
use drawplate_contracts::{DesignDoc, MeshBuffers};

const INSET: f64 = 8.0;

pub fn needs_park(doc: &DesignDoc) -> bool {
    doc.printer_profile.id != "bambu_p3c" && !doc.insert_pauses.is_empty()
}

/// U1 coordinates, origin at the front left. Offsets in mm are from bed centre,
/// just like the build transforms in plate.rs and u1_assembly.rs.
pub fn insert_park<'a>(
    bed_um: [i64; 3],
    parts: impl IntoIterator<Item = (&'a MeshBuffers, [f64; 2])>,
) -> Option<[u16; 2]> {
    if bed_um[0] != 270_000 || bed_um[1] != 270_000 {
        return None;
    }
    let mut choices = vec![[262, 262], [8, 262], [262, 8], [8, 8]];
    for (mesh, offset) in parts {
        choices.retain(|p| {
            (0..2).any(|i| {
                let center = bed_um[i] as f64 / 2000.0 + offset[i];
                let lo = center + mesh.bounds_min_mm[i] as f64;
                let hi = center + mesh.bounds_max_mm[i] as f64;
                let pos = p[i] as f64;
                pos < lo - INSET || pos > hi + INSET
            })
        });
    }
    choices.first().copied()
}
