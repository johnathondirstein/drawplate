#![forbid(unsafe_code)]
use super::{MeshPart3mf, compute_aabb};

pub fn translate_mesh_part(part: &MeshPart3mf, delta: [f64; 3]) -> MeshPart3mf {
    let verts: Vec<[f64; 3]> = part
        .verts
        .iter()
        .map(|v| [v[0] + delta[0], v[1] + delta[1], v[2] + delta[2]])
        .collect();
    let (aabb_min, aabb_max) = compute_aabb(&verts);
    let mut next = part.clone();
    next.verts = verts;
    next.aabb_min = aabb_min;
    next.aabb_max = aabb_max;
    next
}

pub fn rotate_mesh_part_around_axis(
    part: &MeshPart3mf,
    origin: [f64; 3],
    axis: [f64; 3],
    angle_deg: f64,
) -> MeshPart3mf {
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let u = if len > 1e-12 {
        [axis[0] / len, axis[1] / len, axis[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    };
    let th = angle_deg.to_radians();
    let c = th.cos();
    let s = th.sin();
    let verts: Vec<[f64; 3]> = part
        .verts
        .iter()
        .map(|v| {
            let p = [v[0] - origin[0], v[1] - origin[1], v[2] - origin[2]];
            let dot = u[0] * p[0] + u[1] * p[1] + u[2] * p[2];
            let cross = [
                u[1] * p[2] - u[2] * p[1],
                u[2] * p[0] - u[0] * p[2],
                u[0] * p[1] - u[1] * p[0],
            ];
            [
                origin[0] + p[0] * c + cross[0] * s + u[0] * dot * (1.0 - c),
                origin[1] + p[1] * c + cross[1] * s + u[1] * dot * (1.0 - c),
                origin[2] + p[2] * c + cross[2] * s + u[2] * dot * (1.0 - c),
            ]
        })
        .collect();
    let (aabb_min, aabb_max) = compute_aabb(&verts);
    let mut next = part.clone();
    next.verts = verts;
    next.aabb_min = aabb_min;
    next.aabb_max = aabb_max;
    next
}
