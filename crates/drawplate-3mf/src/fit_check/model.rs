#![forbid(unsafe_code)]

//! Lane A. The solid meshes on one plate.

use super::types::{Body, Item, Model, NotChecked};
use crate::mesh3mf::{PartSubtype3mf, PlateScene, load_plate_scene};
use std::collections::BTreeMap;

/// An item that starts lower than this was pushed into the bed. Less is rounding.
const SUNK_MM: f64 = -1e-3;

/// `plate` is the slicer's number, counted from 1. `load_plate_scene` counts from 0.
///
/// Every item stands on the bed. In a slicer project an item that starts below the bed keeps its
/// height, because only what is above the bed is printed. A plain model file has no bed yet, so
/// its items are always set down.
///
/// Leaves out items that are not printable. Modifiers, negative volumes and support shapes never
/// become bodies: they end up in `notes` and in `Item::cut`.
pub(crate) fn plate_bodies(bytes: &[u8], plate: u32) -> Result<Model, String> {
    let index = (plate as usize)
        .checked_sub(1)
        .ok_or("Plates count from 1.")?;
    let PlateScene {
        scene,
        split_paint,
        mirrored,
        item_names,
        is_project,
    } = load_plate_scene(bytes, index)?;

    let mut model = Model::default();
    // Item numbers count printed items only, in the order the project lists them.
    let mut numbers = BTreeMap::new();
    for (part, meta) in scene.parts.iter().zip(&scene.meta) {
        if meta.prints() && !part.tris.is_empty() {
            numbers.entry(meta.build_item).or_insert_with(|| {
                item_names
                    .get(&meta.build_item)
                    .filter(|name| !name.trim().is_empty())
                    .cloned()
                    .unwrap_or_else(|| part.name.clone())
            });
        }
    }
    let numbers: BTreeMap<usize, usize> = numbers
        .into_iter()
        .enumerate()
        .map(|(number, (build_item, name))| {
            model.items.push(Item { name, cut: false });
            (build_item, number)
        })
        .collect();

    let parts = scene
        .parts
        .into_iter()
        .zip(scene.meta)
        .zip(scene.triangle_paint.into_iter().zip(split_paint))
        .zip(mirrored);
    let mut lowest = vec![f64::INFINITY; model.items.len()];
    for (((part, meta), (paint, split)), swapped) in parts {
        if !meta.printable {
            continue;
        }
        let item = numbers.get(&meta.build_item).copied();
        match meta.subtype {
            PartSubtype3mf::Normal => {}
            PartSubtype3mf::Negative => {
                if let Some(item) = item {
                    model.items[item].cut = true;
                }
                continue;
            }
            PartSubtype3mf::Modifier => {
                model.notes.push(NotChecked::new(
                    "Colors set by a modifier shape",
                    "modifier shapes are not followed, so what they change was not checked.",
                ));
                continue;
            }
            // Support shapes and meshes marked as something other than a solid print nothing.
            _ => continue,
        }
        let Some(item) = item.filter(|_| !part.tris.is_empty()) else {
            continue;
        };
        let mut body = Body {
            item,
            head: part.extruder,
            verts: part.verts,
            tris: part.tris,
            paint,
            split,
            swapped,
        };
        drop_spare_points(&mut body);
        let [x, y] = meta.plate_offset_mm;
        for v in &mut body.verts {
            v[0] -= x;
            v[1] -= y;
            // Grids are built over these, so they have to be believable.
            if !v.iter().all(|c| c.abs() <= 1e4) {
                return Err("The model has a point far outside any printer.".to_owned());
            }
            lowest[item] = lowest[item].min(v[2]);
        }
        if signed_volume(&body) < 0.0 {
            for t in &mut body.tris {
                t.swap(1, 2);
            }
            body.swapped = !body.swapped;
        }
        model.bodies.push(body);
    }
    for body in &mut model.bodies {
        let bottom = lowest[body.item];
        if is_project && bottom < SUNK_MM {
            continue;
        }
        for v in &mut body.verts {
            v[2] -= bottom;
        }
    }
    for item in model.items.iter().filter(|i| i.cut) {
        model.notes.push(NotChecked::new(
            format!("Openings, thin walls and painted details on {}", item.name),
            "it is cut by a negative shape, which this check does not subtract.",
        ));
    }
    Ok(model)
}

/// Removes the points that no triangle uses. They print nothing, but would count for how low and
/// how high a part reaches. Triangles and points keep their order, which the paint relies on.
fn drop_spare_points(body: &mut Body) {
    let mut used = vec![false; body.verts.len()];
    for &i in body.tris.iter().flatten() {
        used[i as usize] = true;
    }
    if used.iter().all(|&u| u) {
        return;
    }
    let mut kept = 0u32;
    let moved: Vec<u32> = used
        .iter()
        .map(|&u| {
            let to = kept;
            kept += u32::from(u);
            to
        })
        .collect();
    for i in body.tris.iter_mut().flatten() {
        *i = moved[*i as usize];
    }
    let mut used = used.into_iter();
    body.verts.retain(|_| used.next().unwrap_or(false));
}

/// Six times the volume inside the surface, negative when it faces inward.
fn signed_volume(body: &Body) -> f64 {
    let Some(&origin) = body.verts.first() else {
        return 0.0;
    };
    body.tris
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| {
                let v = body.verts[i as usize];
                [v[0] - origin[0], v[1] - origin[1], v[2] - origin[2]]
            });
            a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum()
}
