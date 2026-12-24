use drawplate_3mf::{inspect_3mf_zip, ripcord::test_plate_abcd_d12};
use drawplate_u1_core::{
    geometry::count_colliding_pairs,
    mesh3mf::{MeshPart3mf, load_3mf_parts_from_bytes},
};
use std::collections::HashSet;

fn check_manifold(p: &MeshPart3mf) {
    let mut edges = HashSet::new();
    let mut signed_volume = 0.;
    for &[i, j, k] in &p.tris {
        for edge in [(i, j), (j, k), (k, i)] {
            assert!(edges.insert(edge), "repeated directed edge on {}", p.name);
        }
        let [a, b, c] = [i, j, k].map(|v| p.verts[v as usize]);
        let mut normal = [0.; 3];
        for m in 0..3 {
            let (u, v) = ((m + 1) % 3, (m + 2) % 3);
            normal[m] = (b[u] - a[u]) * (c[v] - a[v]) - (b[v] - a[v]) * (c[u] - a[u]);
            signed_volume += normal[m] * a[m] / 6.;
        }
        assert!(normal.iter().any(|n| n.abs() > 1e-9));
    }
    assert!(signed_volume > 0., "inward normals on {}", p.name);
    assert!(
        edges.iter().all(|&(i, j)| edges.contains(&(j, i))),
        "open mesh on {}",
        p.name
    );
}

#[test]
fn reopen_screening_plate() {
    let bytes = test_plate_abcd_d12();
    // Migrate only the historical key names and superseded object overrides.
    // Compare the entire archive, including entry order.
    let historical = include_bytes!("../../../fixtures/ripcord/test_plate_abcd_d12.3mf");
    let names = drawplate_3mf::zip_entry_names(historical).unwrap();
    let mut expected = inspect_3mf_zip(historical).unwrap();
    let pack = |files: &std::collections::BTreeMap<String, String>| {
        let entries: Vec<_> = names
            .iter()
            .map(|n| (n.as_str(), files[n].as_bytes()))
            .collect();
        drawplate_3mf::write_pkzip_stored_bytes(&entries)
    };
    assert!(pack(&expected) == historical.as_slice());
    let config = expected
        .get_mut("Metadata/project_settings.config")
        .unwrap();
    let mut settings: serde_json::Value = serde_json::from_str(config).unwrap();
    let map = settings.as_object_mut().unwrap();
    assert_eq!(map.remove("prime_tower_wall_type").unwrap(), "rib");
    assert!(
        map.insert("wipe_tower_wall_type".into(), "rib".into())
            .is_none()
    );
    for suffix in ["ams_zones", "flush_advisory"] {
        let value = map.remove(&format!("caliber_{suffix}")).unwrap();
        assert!(map.insert(format!("drawplate_{suffix}"), value).is_none());
    }
    *config = settings.to_string();
    let model = expected.get_mut("Metadata/model_settings.config").unwrap();
    let overrides = r#"    <metadata key="ironing_type" value="no ironing"/>
    <metadata key="ironing_flow" value="10%"/>
    <metadata key="override_filament_scarf_seam_setting" value="1"/>
    <metadata key="seam_slope_type" value="all"/>
    <metadata key="seam_slope_conditional" value="1"/>
    <metadata key="seam_slope_start_height" value="10%"/>
    <metadata key="seam_slope_min_length" value="15"/>
    <metadata key="seam_slope_steps" value="10"/>
    <metadata key="seam_slope_gap" value="0%"/>
"#;
    assert_eq!(model.matches(overrides).count(), 1);
    *model = model.replace(overrides, "");
    // Nobody measured this swap time, so no file states it any more.
    let key = "swap_time_sec";
    let guess = format!("    <metadata key=\"{key}\" value=\"5\"/>\n");
    assert_eq!(model.matches(&guess).count(), 1);
    *model = model.replace(&guess, "");
    assert!(
        bytes == pack(&expected),
        "unexpected screening plate change"
    );
    let parts = load_3mf_parts_from_bytes(&bytes).unwrap();
    assert_eq!(
        parts.iter().map(|p| p.extruder).collect::<Vec<_>>(),
        [1, 2, 1, 2, 1, 2, 1]
    );
    assert_eq!(count_colliding_pairs(&parts), 0);
    for p in &parts {
        check_manifold(p);
        assert!(p.verts.iter().flatten().all(|v| (0.0..=270.).contains(v)));
        assert_eq!(p.aabb_min[2], 0.);
    }
    for (i, shell) in parts.iter().step_by(2).enumerate() {
        let cy = (shell.aabb_max[1] + shell.aabb_min[1]) / 2.;
        assert_eq!(shell.aabb_max[0] - shell.aabb_min[0], 24.);
        assert_eq!(shell.aabb_max[2], 14.4);
        assert!((shell.aabb_max[1] - cy - 7.2).abs() < 1e-6);
        for x in [123., 147.] {
            let ring = shell
                .verts
                .iter()
                .filter(|v| v[0] == x && ((v[1] - cy).hypot(v[2] - 7.2) - 6.).abs() < 0.0001);
            assert_eq!(ring.count(), 72);
        }
        if i == 3 {
            continue;
        }
        let ribbon = &parts[2 * i + 1];
        let top = [12.96, 12.96, 12.72][i];
        assert_eq!(ribbon.aabb_max[2], top);
        let mut xs = Vec::new();
        for &[x, y, z] in &ribbon.verts {
            if x >= 123. {
                assert!((y - cy).hypot(z - 7.2) < 6.);
            }
            if z == top {
                assert!(((y - cy).abs() - [1.5, 1., 1.5][i]).abs() < 1e-5);
                xs.push(x);
            }
        }
        xs.sort_by(f64::total_cmp);
        xs.dedup();
        assert_eq!(xs, [125., 129., 133., 137., 141., 145.]);
    }
    let files = inspect_3mf_zip(&bytes).unwrap();
    let settings: serde_json::Value =
        serde_json::from_str(&files["Metadata/project_settings.config"]).unwrap();
    for (key, val) in [
        ("printer_settings_id", "Snapmaker U1 (0.6 nozzle)"),
        ("layer_height", "0.24"),
        ("initial_layer_print_height", "0.24"),
        ("adaptive_layer_height", "0"),
        ("ironing_type", "no ironing"),
        ("enable_support", "0"),
    ] {
        assert_eq!(settings[key], val);
    }
    assert_eq!(
        settings["filament_type"],
        serde_json::json!(["PLA", "PETG", "PLA", "TPU"])
    );
    assert_eq!(
        settings["filament_adhesiveness_category"],
        serde_json::json!(["100", "300", "100", "600"])
    );
}
