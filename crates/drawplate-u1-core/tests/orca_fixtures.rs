use drawplate_u1_core::{
    build_custom_policy, verify_and_extract_toolpath_bytes, verify_u1_gcode_bytes,
};
use std::path::PathBuf;

/// These fixtures are the first 2 layers of 20-layer Orca exports.
fn raw_fixture(name: &str) -> String {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("../../fixtures/gcode");
    path.push(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

/// The same excerpt, declaring the 2 layers it holds, so tests can check everything else.
fn fixture_bytes(name: &str) -> Vec<u8> {
    let raw = raw_fixture(name);
    for declared in ["; total layer number: 20\n", "TOTAL_LAYER=20 "] {
        assert_eq!(raw.matches(declared).count(), 1, "{name}: {declared}");
    }
    raw.replace("; total layer number: 20\n", "; total layer number: 2\n")
        .replace("TOTAL_LAYER=20 ", "TOTAL_LAYER=2 ")
        .into_bytes()
}

/// P0-01: a cut-down export fails even when its nozzle and materials are confirmed by hand.
#[test]
fn raw_excerpts_are_rejected_as_truncated() {
    for (name, polymer) in [
        ("pla-06.gcode", "PLA"),
        ("petg-06.gcode", "PETG"),
        ("petgcf-06.gcode", "PETG-CF"),
    ] {
        let policy = build_custom_policy(0.6, [polymer; 4], true).unwrap();
        let r = verify_u1_gcode_bytes(raw_fixture(name).as_bytes(), &policy);
        assert_eq!(r.verdict, "FAIL", "{name}");
        assert_eq!(
            (r.layer_count, r.declared_layer_count),
            (2, Some(20)),
            "{name}"
        );
        assert_eq!(
            r.violation_counts_by_code,
            [
                ("LAYER_COUNT_MISMATCH".into(), 1),
                ("PROGRAM_TRUNCATED".into(), 1)
            ]
            .into(),
            "{name}"
        );
    }
}

#[test]
fn orca_242_single_head_pla_passes_and_extracts_toolpath() {
    let bytes = fixture_bytes("pla-06.gcode");
    let policy = build_custom_policy(0.6, ["PLA", "PETG", "PLA", "TPU"], true).expect("policy");
    let preview = verify_and_extract_toolpath_bytes(&bytes, &policy);
    let rep = &preview.meta.report;
    assert!(rep.violation_counts_by_code.is_empty());
    assert_eq!(
        rep.verdict, "PASS",
        "PLA fixture violations: {:?}",
        rep.violations
    );
    assert!(rep.passed);
    assert!(rep.heads[0].used);
    assert!(!rep.heads[1].used);
    assert!(preview.meta.retained_segments > 0);
    assert!(!preview.meta.layer_z_mm.is_empty());
}

#[test]
fn orca_242_single_head_petg_and_petgcf_pass_at_80c_bed_even_with_idle_pla_bays() {
    let petg_policy =
        build_custom_policy(0.6, ["PETG", "PLA", "PLA", "TPU"], true).expect("policy");
    let rep_petg = verify_u1_gcode_bytes(&fixture_bytes("petg-06.gcode"), &petg_policy);
    assert!(rep_petg.violation_counts_by_code.is_empty());
    assert_eq!(
        rep_petg.verdict, "PASS",
        "PETG-only 80 C bed must pass when idle bays hold PLA/TPU: {:?}",
        rep_petg.violations
    );
    assert!((rep_petg.effective_max_bed_temp_c - 85.0).abs() < 0.1);

    let cf_policy =
        build_custom_policy(0.6, ["PETG-CF", "PLA", "PLA", "TPU"], true).expect("policy");
    let rep_cf = verify_u1_gcode_bytes(&fixture_bytes("petgcf-06.gcode"), &cf_policy);
    assert!(rep_cf.violation_counts_by_code.is_empty());
    assert_eq!(
        rep_cf.verdict, "PASS",
        "PETG-CF-only 80 C bed must pass when idle bays hold PLA/TPU: {:?}",
        rep_cf.violations
    );
}

#[test]
fn orca_242_mixed_pla_petg_at_80c_bed_flags_pla_bed_softening_hazard() {
    let mixed_policy =
        build_custom_policy(0.6, ["PLA", "PETG", "PLA", "TPU"], true).expect("policy");
    let preview =
        verify_and_extract_toolpath_bytes(&fixture_bytes("mixed-06.gcode"), &mixed_policy);
    let rep = &preview.meta.report;
    assert_eq!(rep.verdict, "FAIL");
    assert_eq!(
        rep.violation_counts_by_code,
        [
            ("EXCESSIVE_TEMPERATURE".into(), 2),
            ("IMPOSSIBLE_BED_WINDOW".into(), 1)
        ]
        .into()
    );
    assert_eq!(
        rep.violations
            .iter()
            .filter(|v| v.code == "EXCESSIVE_TEMPERATURE")
            .map(|v| v.line)
            .collect::<Vec<_>>(),
        [29, 30]
    );
    let win = rep
        .bed_thermal_window
        .as_ref()
        .expect("Layer-1 bed window summary");
    assert!(!win.feasible);
    assert_eq!((win.required_min_c, win.allowed_max_c), (70, 65));
    assert!(rep.heads[0].used && rep.heads[1].used);
    assert!(
        !preview.meta.markers.is_empty(),
        "Clickable violation markers must be populated for mixed-06.gcode"
    );
}

#[test]
fn mixed_tpu_clamps_every_tower_overflow() {
    let input = String::from_utf8(fixture_bytes("mixed-06.gcode")).unwrap();
    let p = build_custom_policy(0.6, ["PLA", "TPU", "PLA", "TPU"], true).unwrap();
    let r = drawplate_u1_core::verify_u1_gcode(&input, &p);
    let patch = drawplate_u1_core::suggest_safe_gcode_patch(&input, &p);
    let count = r.violation_counts_by_code["VOLUMETRIC_OVERFLOW"];
    assert_eq!(
        r.violation_counts_by_code,
        [
            ("EXCESSIVE_TEMPERATURE".into(), 2),
            ("VOLUMETRIC_OVERFLOW".into(), 110)
        ]
        .into()
    );
    assert_eq!(
        patch
            .changes
            .iter()
            .filter(|d| d.code == "VOLUMETRIC_OVERFLOW")
            .count(),
        count
    );
    assert_eq!(
        patch.after_report.violation_counts_by_code,
        [("EXCESSIVE_TEMPERATURE".into(), 2)].into()
    );
}

#[test]
fn mixed_background_preheat_waits_only_after_t1_pickup() {
    let input = String::from_utf8(fixture_bytes("mixed-06.gcode"))
        .unwrap()
        .replace("M109 S255 T1", "");
    let p = build_custom_policy(0.6, ["PLA", "PETG", "PLA", "TPU"], true).unwrap();
    let patch = drawplate_u1_core::suggest_safe_gcode_patch(&input, &p);
    assert_eq!(patch.changes.len(), 1);
    assert!(
        patch
            .patched_gcode
            .contains("T1\nM109 S255 T1 A0\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1")
    );
    assert_eq!(
        patch.after_report.violation_counts_by_code,
        [
            ("EXCESSIVE_TEMPERATURE".into(), 2),
            ("IMPOSSIBLE_BED_WINDOW".into(), 1)
        ]
        .into()
    );
}

#[test]
fn petg_density_is_not_a_material_declaration() {
    use drawplate_u1_core::profiles::resolve_policy_for_gcode;
    let input = String::from_utf8(fixture_bytes("petg-06.gcode")).unwrap();
    for nozzle in [None, Some(0.6)] {
        let p = resolve_policy_for_gcode(&input, None, nozzle, None).unwrap();
        let r = drawplate_u1_core::verify_u1_gcode(&input, &p);
        assert_eq!(r.verdict, "INCOMPLETE", "{:?}", r.violations);
        assert_eq!(r.material_sources[0], "missing");
        assert!(r.advisories.iter().any(|a| a.code == "MISSING_MATERIAL"));
    }
    let p = build_custom_policy(0.6, ["PETG"; 4], true).unwrap();
    assert_eq!(
        drawplate_u1_core::verify_u1_gcode(&input, &p).material_sources[0],
        "user-confirmed"
    );
    let declared = format!("; filament_type = PETG\n; nozzle_diameter = 0.6\n{input}");
    let p = drawplate_u1_core::auto_policy_from_gcode(&declared);
    let r = drawplate_u1_core::verify_u1_gcode(&declared, &p);
    assert!(r.passed);
    assert_eq!(r.material_sources[0], "detected");
}
