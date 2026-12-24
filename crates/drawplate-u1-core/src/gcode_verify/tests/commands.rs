use super::super::*;
#[test]
fn passes_clean_single_head_06_gcode_with_m109() {
    let gcode = "\
G90
M83
T2
M109 T2 S245
G1 X50 Y50 Z0.24 F6000
G1 X150 Y50 E6.5 F3600
G1 X150 Y80 E1.95 F3600
";
    let mut policy = U1GcodeVerifyPolicy::default();
    policy.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: None,
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    let rep = verify_u1_gcode(gcode, &policy);
    assert!(rep.passed, "expected pass, got {:?}", rep.violations);
    assert!(rep.heads[2].used);
    assert!(!rep.heads[0].used);
    assert!(rep.heads[2].peak_flow_mm3_s > 9.0 && rep.heads[2].peak_flow_mm3_s < 11.0);
}

#[test]
fn catches_mixed_diameter_and_flow_overflow_and_pa_conflict() {
    let gcode = "\
G90
M83
FLOW_APPLY_CALIBRATE_K
SET_PRESSURE_ADVANCE ADVANCE=0.025
T0
M109 T0 S220
G1 X40 Y40 Z0.20 F6000
G1 X90 Y40 E3.0 F4800
T2
M109 T2 S240
G1 X40 Y60 Z0.20 F6000
G1 X90 Y60 E12.0 F9000
";
    let mut policy = U1GcodeVerifyPolicy::default();
    policy.heads[0] = U1HeadVerifySpec {
        diameter_um: Some(400),
        raw_diameter_mm: None,
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 18.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    policy.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: None,
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    policy.firmware_supports_mapped_mixed_nozzles = false;
    let rep = verify_u1_gcode(gcode, &policy);
    assert!(!rep.passed);
    assert!(rep.pa_authority_conflict);
    assert!(
        rep.violations
            .iter()
            .any(|v| v.code == "MIXED_DIAMETER_FIRMWARE_BLOCKED")
    );
    assert!(
        rep.violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );
    assert!(
        rep.violations
            .iter()
            .any(|v| v.code == "PA_AUTHORITY_CONFLICT")
    );
}

#[test]
fn catches_full_circle_arc_out_of_bounds_and_flow_and_rejects_r_arc() {
    let gcode = "\
G90
M83
T0
M109 T0 S220
G1 X10 Y100 Z0.20 F6000
G2 X10 Y100 I-15 J0 E8.0 F3000
G3 X20 Y100 R10 E1.0 F1800
";
    let rep = verify_u1_gcode(gcode, &U1GcodeVerifyPolicy::default());
    assert!(!rep.passed);
    // Full circle centered at X=-5, R=15 sweeps to X=-20 -> OUT_OF_ENVELOPE!
    assert!(
        rep.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "{:?}",
        rep.violations
    );
    assert!(
        rep.violations.iter().any(|v| v.code == "INVALID_ARC"),
        "{:?}",
        rep.violations
    );
    // Full circle must register as extruding on T0 (never disappear with chord=0!)
    assert!(rep.heads[0].used);
    assert!(rep.heads[0].deposited_mm3 > 15.0);
}

#[test]
fn catches_absent_heat_nonblocking_m104_compact_m104_omitted_s_and_a0() {
    // 1. Absent heating fails closed
    let no_heat = "G90\nM83\nT0\nG1 X50 Y50 Z0.2\nG1 X80 Y50 E1.5 F1800\n";
    let r1 = verify_u1_gcode(no_heat, &U1GcodeVerifyPolicy::default());
    assert!(r1.violations.iter().any(|v| v.code == "COLD_EXTRUSION"));

    // 2. Nonblocking M104 alone does not confirm heated state
    let m104_only = "G90\nM83\nT0\nM104S220\nG1 X50 Y50 Z0.2\nG1 X80 Y50 E1.5 F1800\n";
    let r2 = verify_u1_gcode(m104_only, &U1GcodeVerifyPolicy::default());
    assert!(r2.violations.iter().any(|v| v.code == "COLD_EXTRUSION"));

    // 3. Omitted S turns heater off (S=0)
    let omitted_s = "G90\nM83\nT0\nM109S220\nM104\nG1 X50 Y50 Z0.2\nG1 X80 Y50 E1.5 F1800\n";
    let r3 = verify_u1_gcode(omitted_s, &U1GcodeVerifyPolicy::default());
    assert!(r3.violations.iter().any(|v| v.code == "COLD_EXTRUSION"));

    // 4. A0 addresses raw physical head even when logical map remaps T0 -> H3
    let mut remapped = U1GcodeVerifyPolicy::default();
    remapped.logical_to_physical_map = [2, 1, 0, 3];
    remapped.heads[2].diameter_um = Some(600);
    let a0_wrong_head = "G90\nM83\nT0\nM109 T0 A0 S220\nG1 X50 Y50 Z0.2\nG1 X80 Y50 E1.5 F1800\n";
    let r4 = verify_u1_gcode(a0_wrong_head, &remapped);
    assert!(
        r4.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "A0 heated physical H1, not mapped H3"
    );
}

#[test]
fn rounded_wipe_repayment_respects_the_stationary_dust_boundary() {
    let policy = U1GcodeVerifyPolicy::default();
    let start = "G90\nM83\nT0\nM109 T0 S220\nG1 X50 Y50 Z0.25 F3000\nG1 X70 E1 F600\n";
    // Snapmaker Orca 2.4.3 retracts 12 × 0.03196 + 0.02351 + 1.09292 = 1.49995 mm.
    let wipe = "G1 E-.03196 F1800\n".repeat(12) + "G1 E-.02351 F1800\nG1 E-1.09292 F1800\n";
    for (amount, allowed) in [
        ("1.49999", true),
        ("1.5", true),
        // Fifteen words, each off by at most half a last digit: 0.000075 mm in all.
        ("1.50002", true),
        ("1.500026", false),
        ("1.50003", false),
        ("1.501", false),
    ] {
        for repay in [
            format!("G1 E{amount} F1800"),
            format!("SET_GCODE_OFFSET E_ADJUST={amount} MOVE=1 MOVE_SPEED=30"),
        ] {
            let r = verify_u1_gcode(&format!("{start}{wipe}{repay}\n"), &policy);
            assert_eq!(r.passed, allowed, "{repay}: {:?}", r.violations);
            assert_eq!(
                r.violations.iter().any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
                !allowed,
                "{repay}"
            );
        }
    }
    // A stationary feed without retraction or beyond the per-head total still counts.
    for moves in [
        "G1 E.00005 F1800\n".to_string(),
        (wipe + "G1 E1.5 F1800\n").repeat(1001),
    ] {
        let r = verify_u1_gcode(&format!("{start}{moves}"), &policy);
        assert!(r.violations.iter().any(|v| v.code == "VOLUMETRIC_OVERFLOW"));
    }
}

#[test]
fn enforces_g91_relative_e_g92_offset_retract_debt_and_stationary_purge() {
    // G92 X0 after moving to X265 must NOT teleport physical X to 0! Next G1 X10 moves to physical X=275 -> OUT_OF_ENVELOPE
    let g92_escape = "\
G90
M83
T0
M109 T0 S220
G1 X265 Y50 Z0.2 F6000
G92 X0
G1 X10 Y50 E0.5 F1800
";
    let r1 = verify_u1_gcode(g92_escape, &U1GcodeVerifyPolicy::default());
    assert!(
        r1.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "G92 must shift offset, not teleport physical X"
    );

    // Moving unretraction (retract -2.0 then unretract +2.0 while moving) must NOT count as deposited volume!
    let retract_only = "\
G90
M83
T0
M109 T0 S220
G1 X50 Y50 Z0.2 F6000
G1 E-2.0 F1800
G1 X60 Y50 E2.0 F6000
";
    let r2 = verify_u1_gcode(retract_only, &U1GcodeVerifyPolicy::default());
    assert!(r2.passed, "{:?}", r2.violations);
    assert_eq!(
        r2.total_extruding_moves, 0,
        "pure unretraction must not inflate deposition"
    );

    // Stationary positive extrusion beyond retract debt MUST still check heating & flow!
    let cold_purge = "G90\nM83\nT0\nG1 X50 Y50 Z5.0\nG1 E5.0 F300\n";
    let r3 = verify_u1_gcode(cold_purge, &U1GcodeVerifyPolicy::default());
    assert!(r3.violations.iter().any(|v| v.code == "COLD_EXTRUSION"));
}

#[test]
fn enforces_unqualified_nozzle_whitelist_and_negative_z() {
    let gcode = "G90\nM83\nT0\nM109 S220\nG1 X50 Y50 Z-0.2\nG1 X80 Y50 E1.0 F1800\n";
    let mut policy = U1GcodeVerifyPolicy::default();
    policy.heads[0].diameter_um = Some(800);
    let rep = verify_u1_gcode(gcode, &policy);
    assert_eq!(
        (rep.verdict.as_str(), rep.total_violation_count),
        ("INCOMPLETE", 0),
        "{:?}",
        rep.violations
    );
    assert!(
        rep.advisories
            .iter()
            .any(|a| a.code == "UNSUPPORTED_NOZZLE_DIAMETER")
    );
    for supported in [400, 600] {
        policy.heads[0].diameter_um = Some(supported);
        let rep = verify_u1_gcode(gcode, &policy);
        assert_eq!(rep.verdict, "FAIL");
        assert!(rep.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"));
    }
}

/// Stock U1 presets exist for 0.2 and 0.8 mm nozzles. Drawplate has no limits for them, which says
/// nothing against the file.
#[test]
fn a_nozzle_without_limits_is_not_checked_rather_than_unsafe() {
    // At 0.4 mm this file is too fast, too cold on its last line, and travels through its own part.
    let gcode = |nozzle: &str, extra: &str| {
        format!(
            "; nozzle_diameter = {nozzle}\n; filament_type = PLA\n{extra}G28\nG90\nM83\nT0\nM140 S60\nM109 S220\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
         G1 X60 Y60 Z0.2 F9000\nG1 X160 E60 F6000\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z2 F9000\nG1 X160 E9 F1200\n\
         G1 Z0.4 F600\nG1 X60 F9000\nM104 S0\nM109 S100\nG1 Y70 E1 F1200\n"
        )
    };
    let check = |text: &str| {
        let policy = crate::profiles::auto_policy_from_gcode(text);
        let preview = verify_and_extract_toolpath(text, &policy);
        let report = verify_u1_gcode(text, &policy);
        assert_eq!(
            preview.meta.report.violation_counts_by_code,
            report.violation_counts_by_code
        );
        (report, preview)
    };
    for (nozzle, size) in [("0.8", "0.8"), ("0.2,0.2,0.2,0.2", "0.2")] {
        let text = gcode(nozzle, "");
        let (r, preview) = check(&text);
        assert_eq!(
            (
                r.verdict.as_str(),
                r.incomplete_coverage,
                r.total_violation_count
            ),
            ("INCOMPLETE", true, 0)
        );
        assert!(
            r.violations.is_empty()
                && r.violation_counts_by_code.is_empty()
                && !r.pa_authority_conflict
        );
        let said: Vec<_> = r
            .advisories
            .iter()
            .map(|a| (a.code.as_str(), a.detail.as_str()))
            .collect();
        let sentence = format!(
            "Drawplate checks 0.4 and 0.6 mm nozzles. This file is for a {size} mm nozzle, so it was not checked."
        );
        assert_eq!(said, [("UNSUPPORTED_NOZZLE_DIAMETER", sentence.as_str())]);
        assert!(preview.meta.markers.is_empty() && !preview.segments.is_empty());
        assert!(
            preview
                .segments
                .chunks(7)
                .all(|s| s[5] == 0.0 && s[6] < 1.5),
            "no move is drawn as a fault"
        );
        let patch = crate::showcase::suggest_safe_gcode_patch(
            &text,
            &crate::profiles::auto_policy_from_gcode(&text),
        );
        assert!(!patch.changed && patch.patched_gcode == text);
    }
    // The same file for a nozzle Drawplate knows still fails, and shows where.
    let (r, preview) = check(&gcode("0.4", ""));
    assert_eq!(r.verdict, "FAIL");
    for code in [
        "VOLUMETRIC_OVERFLOW",
        "TRAVEL_THROUGH_DEPOSITED_PART",
        "COLD_EXTRUSION",
    ] {
        assert!(
            r.violation_counts_by_code.contains_key(code),
            "{code}: {:?}",
            r.violation_counts_by_code
        );
    }
    assert!(!preview.meta.markers.is_empty());
    // What the file is does not depend on a nozzle: made for another printer, or cut short.
    let (r, _) = check(&gcode(
        "0.8",
        "; printer_model = Prusa MK4\n; total layer number: 9\n",
    ));
    assert_eq!(r.verdict, "FAIL");
    assert_eq!(
        r.violation_counts_by_code.keys().collect::<Vec<_>>(),
        [
            "LAYER_COUNT_MISMATCH",
            "PROGRAM_TRUNCATED",
            "TARGET_PRINTER_MISMATCH"
        ]
    );
}

#[test]
fn catches_astra_pillar_25_travel_through_deposited_wall_before_high_toolchange() {
    // Exact Astra Monograph Pillar 2.5 regression: 10 mm wall X100..120 at Y80,
    // move outside wall, descend to Z1.0, travel straight across X100..120 at Z1.0, then lift to Z11 & switch T1!
    let mut lines = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T0".to_string(),
        "M109 T0 S220".to_string(),
    ];
    for layer in 1..=50 {
        let z = (layer as f64) * 0.2;
        lines.push(format!("G1 X100 Y80 Z{:.2} F6000", z));
        lines.push("G1 X120 Y80 E0.8 F2400".to_string());
    }
    lines.push("G1 X135 Y80 Z10.0 F6000".to_string());
    lines.push("G1 Z1.0 F1200".to_string());
    lines.push("G1 X85 Y80 Z1.0 F6000".to_string()); // Crashes straight through the 10 mm wall!
    lines.push("G1 Z11.0 F1200".to_string());
    lines.push("T1".to_string());

    let rep = verify_u1_gcode(&lines.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(!rep.passed);
    assert!(
        rep.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "must detect low travel through 10 mm deposited wall even when toolchange occurs at Z11: {:?}",
        rep.violations
    );
}

#[test]
fn catches_astra_reaudit_short_crossing_arc_and_vertical_plunge_into_wall() {
    let wall_prefix = || {
        let mut lines = vec![
            "G90".to_string(),
            "M83".to_string(),
            "T0".to_string(),
            "M109 T0 S220".to_string(),
        ];
        for layer in 1..=50 {
            let z = (layer as f64) * 0.2;
            lines.push(format!("G1 X100 Y80 Z{:.2} F6000", z));
            lines.push("G1 X120 Y80 E0.8 F2400".to_string());
        }
        lines
    };

    // Case 1: Short 4 mm crossing X110 Y78 -> Y82 at Z1
    let mut c1 = wall_prefix();
    c1.push("G1 X110 Y78 Z10.0 F6000".into());
    c1.push("G1 Z1.0 F1200".into());
    c1.push("G1 X110 Y82 Z1.0 F6000".into());
    let r1 = verify_u1_gcode(&c1.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        r1.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "short crossing failed: {:?}",
        r1.violations
    );

    // Case 2: Semicircle X100 Y70 -> X120 Y70, I10 J0 at Z1 (sweeps through Y80 wall)
    let mut c2 = wall_prefix();
    c2.push("G1 X100 Y70 Z10.0 F6000".into());
    c2.push("G1 Z1.0 F1200".into());
    c2.push("G2 X120 Y70 I10 J0 F6000".into());
    let r2 = verify_u1_gcode(&c2.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        r2.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "semicircle arc failed: {:?}",
        r2.violations
    );

    // Case 3: Vertical plunge Z10 -> Z1 directly onto the 10 mm wall at X110 Y80
    let mut c3 = wall_prefix();
    c3.push("G1 X110 Y80 Z10.0 F6000".into());
    c3.push("G1 Z1.0 F1200".into());
    let r3 = verify_u1_gcode(&c3.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        r3.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "vertical plunge failed: {:?}",
        r3.violations
    );
}

#[test]
fn catches_set_gcode_offset_turn_off_heaters_m221_rebase_declared_nozzle_and_unexpected_head() {
    // P0-3: SET_GCODE_OFFSET Z_ADJUST=-2 MOVE=1 from Z1 -> Z-1 (OUT_OF_ENVELOPE)
    let offset_crash =
        "G90\nM83\nT0\nM109 T0 S220\nG1 X50 Y50 Z1.0 F3000\nSET_GCODE_OFFSET Z_ADJUST=-2 MOVE=1\n";
    let r_off = verify_u1_gcode(offset_crash, &U1GcodeVerifyPolicy::default());
    assert!(
        r_off.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "SET_GCODE_OFFSET crash missed: {:?}",
        r_off.violations
    );

    // P0-4: TURN_OFF_HEATERS clears thermal authorization
    let turn_off = "G90\nM83\nT0\nM109 T0 S220\nTURN_OFF_HEATERS\nG4 P900000\nG1 X50 Y50 Z0.2\nG1 X80 Y50 E1.0 F1800\n";
    let r_off_heat = verify_u1_gcode(turn_off, &U1GcodeVerifyPolicy::default());
    assert!(
        r_off_heat
            .violations
            .iter()
            .any(|v| v.code == "COLD_EXTRUSION"),
        "TURN_OFF_HEATERS missed: {:?}",
        r_off_heat.violations
    );

    // P1-3: Exact Klipper M221 rebase counterexample (M82, G92 E20, M221 S80, 100mm to E34 at F6000 -> 26.94 mm^3/s > 22)
    let m221_overflow = "G90\nM82\nT0\nM109 T0 S220\nG92 E20\nM221 S80\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E34 F6000\n";
    let r_m221 = verify_u1_gcode(m221_overflow, &U1GcodeVerifyPolicy::default());
    assert!(
        (r_m221.heads[0].peak_flow_mm3_s - 26.94).abs() < 0.05,
        "expected ~26.94 mm3/s, got {}",
        r_m221.heads[0].peak_flow_mm3_s
    );
    assert!(
        r_m221
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "M221 overflow missed: {:?}",
        r_m221.violations
    );

    // P1-1 & P1-2: Indented T2 unexpected head + declared 0.6 mm nozzle against verified 0.4 mm hardware
    let bad_head_and_nozzle = "; nozzle_diameter = 0.6,0.4,0.4,0.4\nG90\nM83\n  T2\nM109 T2 S220\nG1 X50 Y50 Z0.2\nG1 X70 Y50 E1.0 F1800\nT0\nM109 T0 S220\nG1 X80 Y50 E0.5 F1800\n";
    let mut pol = U1GcodeVerifyPolicy::default();
    pol.expected_heads = Some(vec![0]);
    let r_hn = verify_u1_gcode(bad_head_and_nozzle, &pol);
    assert!(
        r_hn.violations
            .iter()
            .any(|v| v.code == "UNEXPECTED_HEAD_USED"),
        "indented T2 missed: {:?}",
        r_hn.violations
    );
    assert!(
        r_hn.violations
            .iter()
            .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH"),
        "0.6 vs 0.4 declared nozzle missed: {:?}",
        r_hn.violations
    );
}

#[test]
fn allows_safely_separated_by_object_second_part_while_catching_local_z_overlap() {
    // P1-7: Object 1 printed at X40..60, Y80 up to Z10.0; Object 2 safely separated at X180..200, Y80 starts at Z0.2!
    let mut lines = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T0".to_string(),
        "M109 T0 S220".to_string(),
    ];
    for layer in 1..=50 {
        let z = (layer as f64) * 0.2;
        lines.push(format!("G1 X40 Y80 Z{:.2} F6000", z));
        lines.push("G1 X60 Y80 E0.8 F2400".to_string());
    }
    // Safe high travel over to Object 2 at Z10.5, descend in empty space to Z0.2, extrude Object 2
    lines.push("G1 X180 Y80 Z10.5 F6000".into());
    lines.push("G1 Z0.2 F1200".into());
    lines.push("G1 X200 Y80 E0.8 F2400".into());
    let ok_rep = verify_u1_gcode(&lines.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        ok_rep.passed,
        "safely separated by_object part must pass: {:?}",
        ok_rep.violations
    );

    // Now extrude back inside Object 1's XY at Z0.6 -> MUST fail NON_MONOTONIC_Z_DESCENT!
    lines.push("G1 Z10.5 F1200".into());
    lines.push("G1 X40 Y80 Z10.5 F6000".into());
    lines.push("G1 Z0.6 F1200".into());
    lines.push("G1 X60 Y80 E0.8 F2400".into());
    let bad_rep = verify_u1_gcode(&lines.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(!bad_rep.passed);
    assert!(
        bad_rep
            .violations
            .iter()
            .any(|v| v.code == "NON_MONOTONIC_Z_DESCENT"
                || v.code == "TRAVEL_THROUGH_DEPOSITED_PART")
    );
}
