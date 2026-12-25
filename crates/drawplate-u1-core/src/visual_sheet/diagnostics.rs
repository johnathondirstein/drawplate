#![forbid(unsafe_code)]

use super::{BUILD_VOLUME_TOL_MM, U1_BUILD_VOLUME_MM, V};
use crate::bvh::{MeshBvh, mesh_triangle};
use crate::geometry::{CONTACT_TOL_MM, parts_touch};
use crate::mesh3mf::{MeshPart3mf, PartMeta3mf};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;

/// Height band around the bed plane that counts as bed contact.
const BED_BAND_MM: f64 = 0.15;

/// Diagnostics for one printed part. Contact area, height and overhangs are the part's own.
/// Footprint span, height ratio and stability grade describe the whole assembly it is joined to,
/// because a cap printed on a base stands or falls with that base.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    pub name: String,
    pub extruder: u8,
    pub aabb_min_mm: [f64; 3],
    pub aabb_max_mm: [f64; 3],
    pub size_mm: [f64; 3],
    pub volume_cm3: f64,
    pub com_mm: [f64; 3],
    pub bed_contact_area_mm2: f64,
    pub bed_footprint_min_span_mm: f64,
    pub height_mm: f64,
    pub height_to_base_ratio: f64,
    pub stability_grade: &'static str,
    pub max_overhang_deg: f64,
    pub overhang_gt45_tris: usize,
    pub overhang_risk: bool,
    pub thin_feature_risk: bool,
    pub fits_u1_bed: bool,
}

/// Extent and bed contact of one part, or of several parts joined into one assembly.
#[derive(Clone, Copy)]
struct Footing {
    lo: V,
    hi: V,
    contact_area: f64,
    contact_lo: V,
    contact_hi: V,
}

impl Footing {
    fn join(self, o: Self) -> Self {
        Self {
            lo: self.lo.inf(&o.lo),
            hi: self.hi.sup(&o.hi),
            contact_area: self.contact_area + o.contact_area,
            contact_lo: self.contact_lo.inf(&o.contact_lo),
            contact_hi: self.contact_hi.sup(&o.contact_hi),
        }
    }

    /// Footprint span, height-to-base ratio and stability grade.
    fn grade(&self, assembled: bool) -> (f64, f64, &'static str) {
        let size = self.hi - self.lo;
        let area = self.contact_area;
        let no_contact = area <= 1e-6;
        let ungrounded = !assembled && (self.lo.z.abs() > BED_BAND_MM || no_contact);
        let base = if ungrounded || no_contact {
            size
        } else {
            self.contact_hi - self.contact_lo
        };
        let span = base.x.min(base.y);
        let height = size.z;
        let ratio = height / span.max(0.5);
        let grade = if assembled {
            if ratio >= 4.0 || (area < 120.0 && height > 25.0) {
                "watch"
            } else {
                "stable"
            }
        } else if ungrounded || ratio >= 4.0 || (area < 120.0 && height > 25.0) {
            "tip_over_risk"
        } else if ratio >= 2.5 || (area < 250.0 && height > 20.0) {
            "watch"
        } else {
            "stable"
        };
        (span, ratio, grade)
    }
}

struct Measured {
    footing: Footing,
    volume6: f64,
    com: V,
    max_overhang_deg: f64,
    overhang_tris: usize,
}

/// Measures one part. `seated` reports faces that rest on another part of the same assembly.
fn measure(p: &MeshPart3mf, assembled: bool, seated: impl Fn([V; 3]) -> bool) -> Measured {
    let origin = V::from(p.aabb_min);
    let mut footing = Footing {
        lo: origin,
        hi: V::from(p.aabb_max),
        contact_area: 0.0,
        contact_lo: V::repeat(f64::INFINITY),
        contact_hi: V::repeat(f64::NEG_INFINITY),
    };
    let mut moment = V::zeros();
    let mut volume6 = 0.0;
    let mut max_overhang_deg = 0.0f64;
    let mut overhang_tris = 0usize;

    // Plate mode measures contact on the physical build plate Z ≈ 0 mm, NOT the part's own min-Z.
    let bed_plane_z = if assembled { origin.z } else { 0.0 };

    for &t in &p.tris {
        let Some(tri) = mesh_triangle(&p.verts, t).map(|corners| corners.map(V::from)) else {
            continue;
        };
        let [a, b, c] = tri;
        let normal = (b - a).cross(&(c - a));
        let six = (a - origin).dot(&normal);
        volume6 += six;
        moment += (origin + a + b + c) * six;
        if normal.z >= 0.0 {
            continue;
        }
        let max_z = a.z.max(b.z).max(c.z);
        let min_z = a.z.min(b.z).min(c.z);
        if max_z <= bed_plane_z + BED_BAND_MM && min_z >= bed_plane_z - BED_BAND_MM {
            footing.contact_area += normal.norm() / 2.0;
            for v in tri {
                footing.contact_lo = footing.contact_lo.inf(&v);
                footing.contact_hi = footing.contact_hi.sup(&v);
            }
            continue;
        }
        let angle = (-normal.z).atan2(normal.x.hypot(normal.y)).to_degrees();
        let steep = angle > 45.0;
        if steep && seated(tri) {
            continue;
        }
        max_overhang_deg = max_overhang_deg.max(angle);
        overhang_tris += usize::from(steep);
    }
    let com = if volume6.abs() > 1e-10 {
        moment / (4.0 * volume6)
    } else {
        let mut finite_n = 0usize;
        let sum = p
            .verts
            .iter()
            .filter(|v| v.iter().all(|x| x.is_finite()))
            .inspect(|_| finite_n += 1)
            .map(|v| V::from(*v))
            .sum::<V>();
        sum / finite_n.max(1) as f64
    };
    Measured {
        footing,
        volume6,
        com,
        max_overhang_deg,
        overhang_tris,
    }
}

/// Points that must all be carried for a face to count as seated: the centre, the corners and
/// the edge midpoints. The outer ones are pulled in slightly so flush outlines still match.
fn seat_samples([a, b, c]: [V; 3]) -> [V; 7] {
    let center = (a + b + c) / 3.0;
    let inset = |v: V| v + (center - v) * 0.02;
    [
        center,
        inset(a),
        inset(b),
        inset(c),
        inset((a + b) / 2.0),
        inset((b + c) / 2.0),
        inset((c + a) / 2.0),
    ]
}

fn carries(below: &MeshBvh, p: [f64; 3]) -> bool {
    below.min_distance_to_point(p, 2.0 * CONTACT_TOL_MM) <= CONTACT_TOL_MM || below.point_in_mesh(p)
}

/// Joins the footings of parts that touch, directly or through other parts.
fn assembly_footings(measured: &[Measured], touching: &[Vec<usize>]) -> Vec<Footing> {
    let mut out: Vec<Footing> = measured.iter().map(|m| m.footing).collect();
    let mut seen = vec![false; measured.len()];
    for start in 0..measured.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut joined = measured[start].footing;
        let mut group = vec![start];
        let mut queue = vec![start];
        while let Some(i) = queue.pop() {
            for &j in &touching[i] {
                if !seen[j] {
                    seen[j] = true;
                    joined = joined.join(measured[j].footing);
                    group.push(j);
                    queue.push(j);
                }
            }
        }
        for i in group {
            out[i] = joined;
        }
    }
    out
}

/// Inspects the printed parts of a plate. Parts of one build item that touch are graded as one
/// assembly, and faces seated on such a neighbour are not overhangs.
pub(super) fn inspect_plate(
    parts: &[MeshPart3mf],
    meta: &[PartMeta3mf],
    assembled: bool,
) -> Result<Vec<Body>, String> {
    for p in parts {
        if p.verts
            .iter()
            .flatten()
            .any(|x| !x.is_finite() || x.abs() > 1e8)
        {
            return Err(format!("Invalid coordinates in {}", p.name));
        }
    }
    let trees: Vec<OnceCell<MeshBvh>> = parts.iter().map(|_| OnceCell::new()).collect();
    let tree = |i: usize| trees[i].get_or_init(|| MeshBvh::build(&parts[i].verts, &parts[i].tris));
    let mut touching: Vec<Vec<usize>> = vec![Vec::new(); parts.len()];
    for (i, j) in crate::broadphase::pairs(parts, CONTACT_TOL_MM, &[]) {
        if meta[i].build_item == meta[j].build_item
            && parts_touch(&parts[i], tree(i), &parts[j], tree(j))
        {
            touching[i].push(j);
            touching[j].push(i);
        }
    }

    let measured: Vec<Measured> = parts
        .iter()
        .zip(&touching)
        .map(|(p, neighbours)| {
            measure(p, assembled, |tri| {
                seat_samples(tri)
                    .into_iter()
                    .all(|q| neighbours.iter().any(|&j| carries(tree(j), q.into())))
            })
        })
        .collect();
    let footings = if assembled {
        measured.iter().map(|m| m.footing).collect()
    } else {
        assembly_footings(&measured, &touching)
    };

    Ok(parts
        .iter()
        .zip(meta)
        .zip(measured.iter().zip(&footings))
        .map(|((p, meta), (m, footing))| {
            let size = V::from(p.aabb_max) - V::from(p.aabb_min);
            let (span, ratio, grade) = footing.grade(assembled);
            let [dx, dy] = meta.plate_offset_mm;
            let offset = [dx, dy, 0.0];
            let fits_u1_bed = (0..3).all(|k| {
                p.aabb_min[k] - offset[k] >= -BUILD_VOLUME_TOL_MM
                    && p.aabb_max[k] - offset[k] <= U1_BUILD_VOLUME_MM[k] + BUILD_VOLUME_TOL_MM
            });
            Body {
                name: p.name.clone(),
                extruder: p.extruder,
                aabb_min_mm: p.aabb_min,
                aabb_max_mm: p.aabb_max,
                size_mm: size.into(),
                volume_cm3: m.volume6.abs() / 6000.0,
                com_mm: m.com.into(),
                bed_contact_area_mm2: m.footing.contact_area,
                bed_footprint_min_span_mm: span,
                height_mm: size.z,
                height_to_base_ratio: ratio,
                stability_grade: grade,
                max_overhang_deg: m.max_overhang_deg,
                overhang_gt45_tris: m.overhang_tris,
                overhang_risk: m.overhang_tris > 0,
                thin_feature_risk: size.min() < 1.2,
                fits_u1_bed,
            }
        })
        .collect())
}

/// Where support scars would land at a given overhang threshold.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScarMapSummary {
    pub threshold_deg: f64,
    pub bed_area_cm2: f64,
    pub model_area_cm2: f64,
    pub total_area_cm2: f64,
    pub bed_tris: usize,
    pub model_tris: usize,
}

/// `classes` holds one entry per triangle in `parts` then `tris` order:
/// 0 clean, 1 support reaches the bed, 2 support lands on the model. A triangle with a missing or
/// non-finite corner has no face to scar, so it keeps its place as a 0.
#[derive(Debug, Clone)]
pub struct ScarMapResult {
    pub classes: Vec<u8>,
    pub summary: ScarMapSummary,
}

/// Classifies every downward face steeper than `threshold_deg` (90 is a flat ceiling).
pub fn compute_scar_map(parts: &[MeshPart3mf], threshold_deg: f64) -> ScarMapResult {
    let trees: Vec<MeshBvh> = parts
        .iter()
        .map(|p| MeshBvh::build(&p.verts, &p.tris))
        .collect();
    let mut classes = Vec::with_capacity(parts.iter().map(|p| p.tris.len()).sum());
    let (mut bed_area, mut model_area) = (0.0f64, 0.0f64);
    let (mut bed_tris, mut model_tris) = (0usize, 0usize);

    for (i, p) in parts.iter().enumerate() {
        for &t in &p.tris {
            let Some(tri) = mesh_triangle(&p.verts, t).map(|corners| corners.map(V::from)) else {
                classes.push(0);
                continue;
            };
            let [a, b, c] = tri;
            let normal = (b - a).cross(&(c - a));
            let angle = (-normal.z).atan2(normal.x.hypot(normal.y)).to_degrees();
            let seated = || {
                seat_samples(tri).into_iter().all(|q| {
                    trees.iter().enumerate().any(|(j, tree)| {
                        (j != i && carries(tree, q.into()))
                            || tree.ray_hits_upward_any(
                                [q.x, q.y, q.z + 1e-4],
                                [0.0, 0.0, -1.0],
                                0.0,
                                CONTACT_TOL_MM + 2e-4,
                            )
                    })
                })
            };
            if normal.z >= 0.0
                || a.z.max(b.z).max(c.z) <= BED_BAND_MM
                || angle <= threshold_deg + 0.5
                || seated()
            {
                classes.push(0);
                continue;
            }
            let center = (a + b + c) / 3.0;
            let origin = [center.x, center.y, center.z];
            let reach = (center.z + 1e-3).max(0.0);
            let area_cm2 = 0.5 * normal.norm() / 100.0;
            if trees
                .iter()
                .any(|tree| tree.ray_hits_any(origin, [0.0, 0.0, -1.0], 1e-3, reach))
            {
                classes.push(2);
                model_area += area_cm2;
                model_tris += 1;
            } else {
                classes.push(1);
                bed_area += area_cm2;
                bed_tris += 1;
            }
        }
    }

    let round = |x: f64| (x * 100.0).round() / 100.0;
    ScarMapResult {
        classes,
        summary: ScarMapSummary {
            threshold_deg,
            bed_area_cm2: round(bed_area),
            model_area_cm2: round(model_area),
            total_area_cm2: round(bed_area + model_area),
            bed_tris,
            model_tris,
        },
    }
}

/// Inspects one part on its own.
#[cfg(test)]
pub(super) fn inspect(p: &MeshPart3mf, assembled: bool) -> Result<Body, String> {
    let meta = [PartMeta3mf::default()];
    Ok(inspect_plate(std::slice::from_ref(p), &meta, assembled)?.remove(0))
}

#[cfg(test)]
mod scar_tests {
    use super::*;
    use crate::tests::make_box_mesh;

    #[test]
    fn ceiling_over_air_scars_the_bed() {
        let slab = make_box_mesh("Slab", 1, 0., 20., 0., 10., 12., 18.);
        let map = compute_scar_map(&[slab], 45.0);
        assert_eq!(map.classes, [1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(map.summary.bed_area_cm2, 2.0);
        assert_eq!(map.summary.model_area_cm2, 0.0);
        assert_eq!((map.summary.bed_tris, map.summary.model_tris), (2, 0));
    }

    #[test]
    fn damaged_triangles_keep_their_place_and_scar_nothing() {
        let mut slab = make_box_mesh("Slab", 1, 0., 20., 0., 10., 12., 18.);
        slab.verts.push([f64::NAN, 0.0, 12.0]);
        slab.tris.insert(1, [0, 2, 1_000]);
        slab.tris.push([0, 8, 1]);
        let map = compute_scar_map(&[slab], 45.0);
        assert_eq!(map.classes, [1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(map.summary.bed_area_cm2, 2.0);
        assert_eq!((map.summary.bed_tris, map.summary.model_tris), (2, 0));
    }

    #[test]
    fn ceiling_over_a_slab_scars_the_model() {
        let lower = make_box_mesh("Lower", 1, 0., 20., 0., 10., 12., 18.);
        let upper = make_box_mesh("Upper", 1, 5., 15., 2., 8., 20., 22.);
        let map = compute_scar_map(&[lower, upper], 45.0);
        assert_eq!(map.classes.len(), 24);
        assert_eq!(map.classes[12..14], [2, 2]);
        assert_eq!(map.summary.model_area_cm2, 0.6);
        assert_eq!(map.summary.bed_area_cm2, 2.0);
        assert_eq!(map.summary.total_area_cm2, 2.6);
    }

    #[test]
    fn faces_on_the_bed_or_seated_on_a_part_are_clean() {
        let lower = make_box_mesh("Lower", 1, 0., 10., 0., 10., 0., 5.);
        let upper = make_box_mesh("Upper", 1, 0., 10., 0., 10., 5., 9.);
        let map = compute_scar_map(&[lower, upper], 45.0);
        assert!(map.classes.iter().all(|&c| c == 0));
        assert_eq!(map.summary.total_area_cm2, 0.0);
    }

    #[test]
    fn stacked_subshell_in_same_mesh_part_is_seated_not_a_scar() {
        // Two shells inside one MeshPart3mf separated by 0.06 mm (within CONTACT_TOL_MM = 0.10 mm),
        // matching multi-shell exports like nozzle-caddy collars on a chassis.
        let mut combined = make_box_mesh("Chassis", 1, 0., 20., 0., 20., 0., 12.);
        let collar = make_box_mesh("Collar", 1, 4., 16., 4., 16., 12.06, 18.);
        let base_len = combined.verts.len() as u32;
        combined.verts.extend(collar.verts);
        combined
            .tris
            .extend(collar.tris.into_iter().map(|t| t.map(|i| i + base_len)));
        let map = compute_scar_map(&[combined], 45.0);
        assert!(
            map.classes.iter().all(|&c| c == 0),
            "expected 0 scars, got {:?}",
            map.summary
        );
        assert_eq!(map.summary.total_area_cm2, 0.0);
    }

    #[test]
    fn inspect_and_render_sheet_skip_damaged_triangle_indices_and_nan_vertices() {
        let mut oob = make_box_mesh("Damaged", 1, 0., 20., 0., 20., 0., 15.);
        oob.tris.push([0, 1, 999_999]);
        let body = super::inspect(&oob, false).expect("OOB triangle skipped without panic");
        assert!(body.volume_cm3 > 5.0);

        let mut with_nan = oob;
        with_nan.verts.push([5.0, 5.0, f64::NAN]);
        with_nan.tris.push([0, 1, (with_nan.verts.len() - 1) as u32]);
        let rgb = super::super::raster::render(
            &[with_nan],
            &[body],
            V::new(0., 0., 0.),
            V::new(20., 20., 15.),
            "none",
        );
        assert!(!rgb.is_empty());

        // Stale tight `lo..hi` bounds that project midplane section cuts past X=399 / Y=399
        // must clamp cleanly inside the 400x400 single-panel canvas without panicking.
        let wide = make_box_mesh("Wide", 1, -500., 500., -10., 10., -500., 500.);
        let wide_body = super::inspect(&wide, false).unwrap();
        let clipped = super::super::raster::render(
            &[wide],
            &[wide_body],
            V::new(-1., -1., -1.),
            V::new(1., 1., 1.),
            "none",
        );
        assert!(!clipped.is_empty());
    }
}
