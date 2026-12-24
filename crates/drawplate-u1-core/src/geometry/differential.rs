#![forbid(unsafe_code)]
use super::{parts_collide, parts_collide_oracle};
use crate::bvh::MeshBvh;
use crate::clearance::symmetric_bvh_min_gap;
use crate::mesh3mf::{
    MeshPart3mf, load_3mf_parts, load_3mf_parts_from_bytes, rotate_mesh_part_around_axis,
    translate_mesh_part,
};
use crate::tri_dist::{bvh_min_tri_tri_dist, tri_tri_dist_sq};

fn compare(a: &MeshPart3mf, b: &MeshPart3mf) -> bool {
    let ta = MeshBvh::build(&a.verts, &a.tris);
    let tb = MeshBvh::build(&b.verts, &b.tris);
    let found = parts_collide(&ta, &tb);
    assert_eq!(found, parts_collide_oracle(a, b), "{} / {}", a.name, b.name);
    let gap = symmetric_bvh_min_gap(a, &tb, b, &ta, 1.2);
    let old = bvh_min_tri_tri_dist(a, &tb, b, 1.45);
    assert!(
        (gap - old).abs() <= 1e-6,
        "{} / {}: {gap} != {old}",
        a.name,
        b.name
    );
    if a.tris.len() * b.tris.len() <= 4096 {
        let mut brute = 1.45_f64.powi(2);
        for i in 0..a.tris.len() {
            for j in 0..b.tris.len() {
                brute = brute.min(tri_tri_dist_sq(ta.triangle(i), tb.triangle(j)));
            }
        }
        assert!((gap - brute.sqrt()).abs() <= 1e-6);
    }
    found
}

#[test]
fn seeded_3mf_collision_and_gap_differential() {
    let mut seed = 0x4c31_2ab5_u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f64 / u32::MAX as f64
    };
    let mut hits = 0;
    for bytes in [
        crate::tests::cube_3mf(),
        drawplate_3mf::write_pkzip_stored_bytes(&[(
            "3D/3dmodel.model",
            crate::tests::inch_model().as_bytes(),
        )]),
    ] {
        let a = &load_3mf_parts_from_bytes(&bytes).unwrap()[0];
        let size = a.aabb_max[0] - a.aabb_min[0];
        for gap in [-0.051, -0.05, -0.01, 0., 0.001, 1.2, 1.21, 100.] {
            compare(a, &translate_mesh_part(a, [size + gap, 0., 0.]));
        }
        for _ in 0..96 {
            let rotated = rotate_mesh_part_around_axis(
                a,
                a.aabb_min,
                [random(), random(), random()],
                360. * random(),
            );
            let b = translate_mesh_part(
                &rotated,
                std::array::from_fn(|_| (random() - 0.5) * size * 2.5),
            );
            hits += usize::from(compare(a, &b));
        }
    }
    assert!(hits > 0 && hits < 192);

    // Candidate archives are local artifacts. Exercise a whole mesh from
    // every archive when a fixture inventory is supplied.
    if let Some(dir) = std::env::var_os("DRAWPLATE_FIXTURES") {
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "3mf"))
            .collect();
        paths.sort();
        assert!(!paths.is_empty());
        for path in &paths {
            let mut parts = load_3mf_parts(path).unwrap();
            parts.sort_by_key(|p| p.tris.len());
            let a = &parts[0];
            let b = parts.get(1).unwrap_or(a);
            compare(a, b);
            let offset = std::array::from_fn(|k| a.aabb_min[k] - b.aabb_min[k] + random());
            let moved = translate_mesh_part(b, offset);
            compare(
                a,
                &rotate_mesh_part_around_axis(&moved, a.aabb_min, [1., 2., 3.], 30. * random()),
            );
        }
        println!(
            "Compared original and transformed pairs from {} candidate archives",
            paths.len()
        );
    }
}

#[test]
fn broadphase_keeps_near_misses_and_negative_travel() {
    let a = crate::tests::make_box_mesh("a", 1, 0., 1., 0., 1., 0., 1.);
    let b = translate_mesh_part(&a, [2.19999, 0., 0.]);
    let c = translate_mesh_part(&a, [100., 0., 0.]);
    let parts = [a, b, c];
    assert_eq!(crate::broadphase::pairs(&parts, 1.2, &[]), [(0, 1)]);
    assert_eq!(
        crate::broadphase::pairs(&parts, 1.2, &[0., 0., -98.]),
        [(0, 1), (0, 2), (1, 2)]
    );
    let trees: Vec<_> = parts
        .iter()
        .map(|p| MeshBvh::build(&p.verts, &p.tris))
        .collect();
    let gap = symmetric_bvh_min_gap(&parts[0], &trees[2], &parts[2], &trees[0], 1.2);
    assert!(gap.is_finite() && gap >= 1.2);
}
