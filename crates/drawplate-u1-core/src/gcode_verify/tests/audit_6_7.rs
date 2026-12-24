use super::super::*;
#[test]
fn catches_all_astra_audit6_counterexamples_and_valid_boundaries() {
    let mut pol = U1GcodeVerifyPolicy::default();
    pol.heads = [
        U1HeadVerifySpec {
            diameter_um: Some(400),
            raw_diameter_mm: Some(0.4),
            raw_diameter_min_mm: Some(0.4),
            raw_diameter_max_mm: Some(0.4),
            qualified_flow_mm3_s: 15.0,
            density_g_cm3: 1.24,
            max_bed_temp_c: 100.0,
        },
        U1HeadVerifySpec {
            diameter_um: Some(400),
            raw_diameter_mm: Some(0.4),
            raw_diameter_min_mm: Some(0.4),
            raw_diameter_max_mm: Some(0.4),
            qualified_flow_mm3_s: 15.0,
            density_g_cm3: 1.24,
            max_bed_temp_c: 100.0,
        },
        U1HeadVerifySpec {
            diameter_um: Some(600),
            raw_diameter_mm: Some(0.6),
            raw_diameter_min_mm: Some(0.6),
            raw_diameter_max_mm: Some(0.6),
            qualified_flow_mm3_s: 16.0,
            density_g_cm3: 1.24,
            max_bed_temp_c: 100.0,
        },
        U1HeadVerifySpec {
            diameter_um: Some(600),
            raw_diameter_mm: Some(0.6),
            raw_diameter_min_mm: Some(0.6),
            raw_diameter_max_mm: Some(0.6),
            qualified_flow_mm3_s: 16.0,
            density_g_cm3: 1.24,
            max_bed_temp_c: 100.0,
        },
    ];
    pol.require_declared_nozzle = true;
    let hdr = "; nozzle_diameter = 0.6,0.6,0.6,0.6\nM190 S60\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\n";

    // P0-01: Cross-head RESTORE uses single scalar saved active E
    let r1 = verify_u1_gcode(
        &format!(
            "{hdr}M82\nG1 E-4 F600\nSAVE_GCODE_STATE\nACTIVATE_EXTRUDER EXTRUDER=extruder3\nM109 T3 S220\nRESTORE_GCODE_STATE\nG1 X120 E5 F6000\n"
        ),
        &pol,
    );
    assert!(
        r1.heads[3].peak_flow_mm3_s > 21.0
            && r1
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "A6 P0-01 missed: peak={}",
        r1.heads[3].peak_flow_mm3_s
    );

    // P0-02: Partial unretraction splits move at debt exhaustion point (linear & arc)
    let r2a = verify_u1_gcode(&format!("{hdr}G1 E-4 F600\nG1 X120 E9 F6000\n"), &pol);
    assert!(
        r2a.heads[2].peak_flow_mm3_s > 21.0
            && r2a
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "A6 P0-02a missed: peak={}",
        r2a.heads[2].peak_flow_mm3_s
    );
    let r2b = verify_u1_gcode(&format!("{hdr}G1 E-2 F600\nG3 I5 E3 F6000\n"), &pol);
    assert!(
        r2b.heads[2].peak_flow_mm3_s > 22.0
            && r2b
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "A6 P0-02b missed: peak={}",
        r2b.heads[2].peak_flow_mm3_s
    );

    // P0-03: Near-collinear G3 endpoint != start is NOT a full circle
    let r3 = verify_u1_gcode(&format!("{hdr}G3 I5 X20.01 E0.01 F600\n"), &pol);
    assert!(
        r3.heads[2].peak_flow_mm3_s > 23.0
            && r3
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "A6 P0-03 missed: peak={}",
        r3.heads[2].peak_flow_mm3_s
    );

    // P0-04: Global deposited height tracks intermediate G18 arc crest (Z15)
    let r4 = verify_u1_gcode(
        &format!("{hdr}G1 Z10\nG18\nG2 X30 Y80 I5 E1 F600\nG1 Z11\nG28 X\n"),
        &pol,
    );
    assert!(
        r4.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "A6 P0-04 missed: {:?}",
        r4.violations
    );

    // P0-06: Partial homing G28 Y followed by orthogonal SET_GCODE_OFFSET X_ADJUST=2 MOVE=1
    let r6 = verify_u1_gcode(
        &format!(
            "{hdr}G1 X120 E1 F600\nG1 Z1\nG28 Y\nG1 Z0.01\nSET_GCODE_OFFSET X_ADJUST=2 MOVE=1\n"
        ),
        &pol,
    );
    assert!(
        r6.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "A6 P0-06 missed: {:?}",
        r6.violations
    );

    // P0-07: Native manual-clean & idle X_OFFSET=800 rejected
    let r7a = verify_u1_gcode(
        &format!(
            "{hdr}G1 X120 E1 F600\nMOVE_TO_MANUAL_CLEAN_NOZZLE_POSITION_EXTRUDER2 X=120 Y=20 Z=0\n"
        ),
        &pol,
    );
    assert!(
        r7a.violations
            .iter()
            .any(|v| v.code == "UNSUPPORTED_MOTION_COMMAND"),
        "A6 P0-07a missed"
    );
    let r7b = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nG1 Z1\nMOVE_TO_XY_IDLE_POSITION_EXTRUDER2 X_OFFSET=800\n"),
        &pol,
    );
    assert!(
        r7b.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "A6 P0-07b missed"
    );

    // P0-08: PICK_EXTRUDER T=2 selector override rejected & PARK_EXTRUDER2 low clearance rejected
    let r8 = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nPARK_EXTRUDER2\nPICK_EXTRUDER T=2\n"),
        &pol,
    );
    assert!(
        r8.violations.iter().any(|v| v.code == "INVALID_TOOL_INDEX"),
        "A6 P0-08a missed"
    );
    assert!(
        r8.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "A6 P0-08b missed"
    );

    // P0-09: Signed Klipper N-1 prefix
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 X120 E1 F600\nN-1 G1 X300\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "A6 P0-09a missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 X120 E1 F600\nN-1 M109 S500\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_TEMPERATURE"),
        "A6 P0-09b missed"
    );

    // P1-01: Negative RESTORE EXTRUDE, MOVE_ACCEL=0, SET_GCODE_OFFSET MOVE_SPEED=0, G1 Xfoo
    assert!(
        verify_u1_gcode(
            &format!(
                "{hdr}G1 X120 E1 F600\nSAVE_GCODE_STATE\nRESTORE_GCODE_STATE MOVE=1 EXTRUDE=-1\n"
            ),
            &pol
        )
        .violations
        .iter()
        .any(|v| v.code == "INVALID_RESTORE_PARAM"),
        "A6 P1-01a missed"
    );
    assert!(
        verify_u1_gcode(
            &format!(
                "{hdr}G1 X120 E1 F600\nSAVE_GCODE_STATE\nRESTORE_GCODE_STATE MOVE=1 MOVE_ACCEL=0\n"
            ),
            &pol
        )
        .violations
        .iter()
        .any(|v| v.code == "INVALID_RESTORE_PARAM"),
        "A6 P1-01b missed"
    );
    assert!(
        verify_u1_gcode(
            &format!("{hdr}G1 X120 E1 F600\nSET_GCODE_OFFSET X=1 MOVE=1 MOVE_SPEED=0\n"),
            &pol
        )
        .violations
        .iter()
        .any(|v| v.code == "INVALID_MOTION_PARAM"),
        "A6 P1-01c missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 Xfoo\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "MALFORMED_GCODE_PARAM"),
        "A6 P1-01d missed"
    );

    // P1-04: Stock firmware compares used physical H3 (0.6) against declared[0] (0.4) -> blocked!
    let r_stock = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1 F1800\n",
        &pol,
    );
    assert!(
        r_stock
            .violations
            .iter()
            .any(|v| v.code == "MIXED_DIAMETER_FIRMWARE_BLOCKED"),
        "A6 P1-04 missed: {:?}",
        r_stock.violations
    );

    // P1-05: Order-independent mapped logical->physical pairs
    let mut map_pol = pol.clone();
    map_pol.logical_to_physical_map = [2, 1, 0, 3];
    map_pol.firmware_supports_mapped_mixed_nozzles = true;
    let r_ord1 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT0\nM109 T0 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1 F1800\nG1 Z1\nT0A0\nM109 T0 S220 A0\nG1 X20 E1 F600\n",
        &map_pol,
    );
    assert!(
        r_ord1
            .violations
            .iter()
            .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH"),
        "A6 P1-05 missed: {:?}",
        r_ord1.violations
    );

    // P1-07: Stationary purge has moving_deposited_mm3 == 0.0
    let r_stat = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nG1 Z0.8\nT3\nM109 T3 S220\nG1 E1 F60\n"),
        &pol,
    );
    assert!(
        r_stat.heads[3].deposited_mm3 > 2.0 && r_stat.heads[3].moving_deposited_mm3 == 0.0,
        "A6 P1-07 missed"
    );

    // P1-11: Exact 0.16 mm dip at Z0.40 -> Z0.24 PASSES (no IEEE-754 false rejection)
    let r_dip = verify_u1_gcode(
        &format!("{hdr}G1 Z0.4\nG1 X120 E1 F600\nG1 Z0.24\nG1 X20\n"),
        &pol,
    );
    assert!(
        r_dip.passed,
        "A6 P1-11 exact 0.16 mm dip false reject: {:?}",
        r_dip.violations
    );

    // P1-12: Default Klipper startup feedrate is 25 mm/s (1500 mm/min) -> 14.43 mm3/s PASSES
    let r_feed = verify_u1_gcode(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2\nG1 X30 E2.4\n",
        &pol,
    );
    assert!(
        r_feed.passed && (r_feed.heads[2].peak_flow_mm3_s - 14.4317).abs() < 0.02,
        "A6 P1-12 startup feed mismatch: peak={}, v={:?}",
        r_feed.heads[2].peak_flow_mm3_s,
        r_feed.violations
    );
}

#[test]
fn catches_all_astra_audit7_counterexamples_and_valid_boundaries() {
    let mut pol = U1GcodeVerifyPolicy::default();
    pol.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: Some(0.600),
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    pol.heads[3] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: Some(0.600),
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    let hdr =
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\n";

    // P0-03a: Clockwise collinear arc sweeps -2*pi and hits X30 wall at Z1
    let r3a = verify_u1_gcode(
        &format!(
            "{hdr}G1 X30 Y16 Z1\nG1 Y24 E1 F600\nG1 Z2\nG1 X20 Y20\nG1 Z0.2\nG2 I5 X20.01 F600\n"
        ),
        &pol,
    );
    assert!(
        r3a.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "A7 P0-03a missed: {:?}",
        r3a.violations
    );
    // P0-03b: Exact endpoint equality (no 1e-9 full-circle manufacture)
    let r3b = verify_u1_gcode(&format!("{hdr}G3 I5 X20.0000000005 E0.1 F600\n"), &pol);
    assert!(
        r3b.violations.iter().any(|v| v.code == "VOLUMETRIC_OVERFLOW" || v.code == "EXCESSIVE_EXTRUDE_CROSS_SECTION"),
        "A7 P0-03b missed: {:?}",
        r3b.violations
    );

    // P0-06: Implicit-endpoint arc after G28 Y & G91 relative move after G28 X
    let r6a = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nG1 Z1\nG28 Y\nG1 Z0.01\nG18\nG2 K5 F600\n"),
        &pol,
    );
    assert!(
        r6a.violations.iter().any(|v| v.code == "UNKNOWN_ORIGIN_MOTION" || v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "A7 P0-06a missed: {:?}",
        r6a.violations
    );
    let r6b = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nG1 Z1\nG28 X\nG91\nG1 X150\n"),
        &pol,
    );
    assert!(
        r6b.violations
            .iter()
            .any(|v| v.code == "UNKNOWN_ORIGIN_MOTION"),
        "A7 P0-06b missed: {:?}",
        r6b.violations
    );

    // P0-07: MOVE_TO_PARK_CALIBRATION_POINT & MOVE_TO_XY_IDLE_POSITION negative Z_OFFSET
    let r7a = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nMOVE_TO_PARK_CALIBRATION_POINT\n"),
        &pol,
    );
    assert!(
        r7a.violations
            .iter()
            .any(|v| v.code == "UNSUPPORTED_MOTION_COMMAND"),
        "A7 P0-07a missed"
    );
    let r7b = verify_u1_gcode(
        &format!(
            "{hdr}G1 X120 E1 F600\nG1 Z1\nMOVE_TO_XY_IDLE_POSITION_EXTRUDER2 Z_OFFSET=-0.25\nG91\nG1 Z-0.2\nG90\nT3\n"
        ),
        &pol,
    );
    assert!(
        r7b.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "A7 P0-07b missed: {:?}",
        r7b.violations
    );

    // P0-08: PARK_EXTRUDER2 blocks subsequent extrusion until PICK/T<k>
    let r8 = verify_u1_gcode(
        &format!(
            "{hdr}G1 X120 E1 F600\nG1 Z1\nPARK_EXTRUDER2\nG1 X20 Y20 Z0.2 F600\nG1 X120 E1 F600\n"
        ),
        &pol,
    );
    assert!(
        r8.violations.iter().any(|v| v.code == "EXTRUDER_PARKED"),
        "A7 P0-08 missed: {:?}",
        r8.violations
    );

    // P0-09: Bare N and punctuation-prefixed line numbers
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 X120 E1 F600\nN G1 X300\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "A7 P0-09a missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 X120 E1 F600\nN:1 G1 X300\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "A7 P0-09b missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 X120 E1 F600\nN M109 S500\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_TEMPERATURE"),
        "A7 P0-09c missed"
    );

    // P0-11: Quoted extended parameter `"X_ADJUST=200"`
    let r11 = verify_u1_gcode(
        &format!("{hdr}G1 X120 E1 F600\nSET_GCODE_OFFSET \"X_ADJUST=200\" MOVE=1\n"),
        &pol,
    );
    assert!(
        r11.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "A7 P0-11 missed: {:?}",
        r11.violations
    );

    // P0-12: Mid-print BED_MESH_CALIBRATE rejected after deposition
    let r12 = verify_u1_gcode(
        &format!(
            "{hdr}G1 X120 E1 F600\nBED_MESH_CALIBRATE MESH_MIN=20,20 MESH_MAX=120,120 PROBE_COUNT=5,5\n"
        ),
        &pol,
    );
    assert!(
        r12.violations
            .iter()
            .any(|v| v.code == "UNSAFE_MIDPRINT_CALIBRATION"),
        "A7 P0-12 missed: {:?}",
        r12.violations
    );

    // P1-01: Malformed MOVE, offset axes, G92, and trailing punctuation
    assert!(
        verify_u1_gcode(
            &format!("{hdr}SAVE_GCODE_STATE\nRESTORE_GCODE_STATE MOVE=foo\n"),
            &pol
        )
        .violations
        .iter()
        .any(|v| v.code == "INVALID_RESTORE_PARAM"),
        "A7 P1-01a missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}SET_GCODE_OFFSET X=oops MOVE=1\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "INVALID_MOTION_PARAM"),
        "A7 P1-01b missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}G92 Efoo\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "MALFORMED_GCODE_PARAM"),
        "A7 P1-01c missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}G1 X120!\n"), &pol)
            .violations
            .iter()
            .any(|v| v.code == "MALFORMED_GCODE_PARAM"),
        "A7 P1-01d missed"
    );

    // P1-04: Exact IEEE-754 > 0.001 check (0.599 vs 0.600 rejected) & filament_used header check
    let r_p104a = verify_u1_gcode(
        "; nozzle_diameter = 0.599,0.6,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1 F600\n",
        &pol,
    );
    assert!(
        r_p104a
            .violations
            .iter()
            .any(|v| v.code == "MIXED_DIAMETER_FIRMWARE_BLOCKED"),
        "A7 P1-04a missed: {:?}",
        r_p104a.violations
    );
    let r_p104b = verify_u1_gcode(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament used [g] = 1.0, 0.0, 2.0, 0.0\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1 F600\n",
        &pol,
    );
    assert!(
        r_p104b
            .violations
            .iter()
            .any(|v| v.code == "MIXED_DIAMETER_FIRMWARE_BLOCKED"),
        "A7 P1-04b missed: {:?}",
        r_p104b.violations
    );

    // P1-07: Z-only extrusion & startup prime do NOT count as moving body deposition
    let r_zonly = verify_u1_gcode(&format!("{hdr}G1 Z5 E0.5 F60\n"), &pol);
    assert_eq!(
        r_zonly.heads[2].moving_deposited_mm3, 0.0,
        "A7 P1-07 Z-only counted as moving body"
    );
    let r_prime = verify_u1_gcode(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; MACHINE_START_GCODE\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1 F600\n; MACHINE_END_GCODE\nM104 S0\n",
        &pol,
    );
    assert_eq!(
        r_prime.heads[2].moving_deposited_mm3, 0.0,
        "A7 P1-07 startup prime counted as body"
    );

    // P1-11: High-Z exact 0.16 mm / 0.22 mm clearance boundaries PASS (f64 occ_grid)
    let r_z64 = verify_u1_gcode(
        &format!("{hdr}G1 Z64.01\nG1 X120 E1 F600\nG1 Z63.85\nG1 X20\n"),
        &pol,
    );
    assert!(
        r_z64.passed,
        "A7 P1-11 Z64.01->Z63.85 false reject: {:?}",
        r_z64.violations
    );
    let r_z260 = verify_u1_gcode(
        &format!("{hdr}G1 Z260.10\nG1 X120 E1 F600\nG1 Z259.94\nG1 X20\n"),
        &pol,
    );
    assert!(
        r_z260.passed,
        "A7 P1-11 Z260.10->Z259.94 false reject: {:?}",
        r_z260.violations
    );

    // P1-14: Rising full-circle helix PASSES (no self-collision)
    let r_hel1 = verify_u1_gcode(&format!("{hdr}G3 I5 Z0.5 E1 F600\n"), &pol);
    assert!(
        r_hel1.passed,
        "A7 P1-14 G3 I5 Z0.5 false reject: {:?}",
        r_hel1.violations
    );
    let r_hel2 = verify_u1_gcode(&format!("{hdr}G3 I1 Z5 E1 F600\n"), &pol);
    assert!(
        r_hel2.passed,
        "A7 P1-14 G3 I1 Z5 false reject: {:?}",
        r_hel2.violations
    );

    // P1-18: Klipper max_extrude_cross_section & max_extrude_only_distance
    let r_xsec = verify_u1_gcode(&format!("{hdr}G1 X21 E5 F60\n"), &pol);
    assert!(
        r_xsec
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_EXTRUDE_CROSS_SECTION"),
        "A7 P1-18a missed: {:?}",
        r_xsec.violations
    );
    let r_eonly = verify_u1_gcode(&format!("{hdr}G1 E-500 F600\n"), &pol);
    assert!(
        r_eonly
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_EXTRUDE_ONLY_DISTANCE"),
        "A7 P1-18b missed: {:?}",
        r_eonly.violations
    );
}

#[test]
fn nozzle_06_quantized_xy_micro_bead_and_bead_width() {
    let mut pol = U1GcodeVerifyPolicy::default();
    for h in &mut pol.heads {
        h.diameter_um = Some(600);
        h.qualified_flow_mm3_s = 14.0;
    }
    // This head uses the 0.6 mm PETG profile (250 C, 14 mm³/s).
    pol.head_polymers[1] = "PETG".into();
    // 0.6 mm nozzle 1-ULP 0.001 mm XY rounding quantization step (E0.00006 <= 0.00010) passes cleanly!
    let gcode_ok = "; nozzle_diameter = 0.6,0.6,0.6,0.6\nG90\nM83\nT1\nM109 T1 S250\nG1 X136.618 Y212.954 Z0.24 F3120\nG1 X136.618 Y212.954 E0.00006\n";
    let rep_ok = verify_u1_gcode(gcode_ok, &pol);
    assert!(
        rep_ok.passed,
        "0.6 mm quantized XY micro-bead falsely rejected: {:?}",
        rep_ok.violations
    );

    // True stationary blob (E0.002 at F3120) STILL fails volumetric overflow!
    let gcode_blob = "; nozzle_diameter = 0.6,0.6,0.6,0.6\nG90\nM83\nT1\nM109 T1 S250\nG1 X136.618 Y212.954 Z0.24 F3120\nG1 X136.618 Y212.954 E0.002\n";
    let rep_blob = verify_u1_gcode(gcode_blob, &pol);
    assert!(
        rep_blob
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "0.6 mm stationary blob missed: {:?}",
        rep_blob.violations
    );

    // 0.6 mm nozzle uses 0.55 mm bead half-width (catches travel plunge 0.50 mm off center of a 1.0 mm Arachne wall)
    assert_eq!(bead_half_width_for_nozzle(Some(600)), 0.55);
    assert_eq!(bead_half_width_for_nozzle(Some(400)), 0.40);
}

/// Ratchet (2026-12-23): a real Snapmaker Orca 2.4.3 slice for a 0.6 mm nozzle, PLA limited to
/// 12 mm^3/s, ended an inner wall with a move whose start and end round to the same X and Y.
/// It was billed over exactly 0.001 mm and read 12.82 mm^3/s, which failed the whole file.
/// Two points that print as the same 3-decimal text can be up to sqrt(2) * 0.001 mm apart,
/// so the lowest flow the text allows is under the limit and the move must pass.
#[test]
fn zero_length_rounding_move_at_the_flow_limit_passes() {
    let mut pol = U1GcodeVerifyPolicy::default();
    for h in &mut pol.heads {
        h.diameter_um = Some(600);
        h.qualified_flow_mm3_s = 12.0;
    }
    pol.head_polymers[2] = "PLA".into();
    let hdr = "; nozzle_diameter = 0.6,0.6,0.6,0.6\nG90\nM83\nT2\nM109 T2 S215\nG1 X149.021 Y101.478 Z0.54 F30000\nG1 F5330.39\n";
    // The three lines as the slicer wrote them. The wall itself runs at 12.0 mm^3/s.
    let wall = "G1 X182.022 Y101.478 E1.85325\nG1 X182.022 Y102.278 E.04493\nG1 X187.748 Y102.278 E.32157\n";
    let real = verify_u1_gcode(&format!("{hdr}{wall}G1 X187.748 Y102.278 E.00006\n"), &pol);
    assert!(
        !real
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "rounding move at the limit falsely rejected: {:?}",
        real.violations
    );
    assert!(
        real.passed,
        "real wall ending falsely rejected: {:?}",
        real.violations
    );
    // A move that passes only because of rounding must not raise the reported peak over the limit.
    assert!(
        real.heads[2].peak_moving_flow_mm3_s <= 12.0 + 1e-6,
        "peak reads over the limit: {}",
        real.heads[2].peak_moving_flow_mm3_s
    );

    // The allowance is only the rounding of the text. For the most plastic a rounding move may carry
    // (0.0001 mm), the edge at a 12 mm^3/s limit sits between F4440 (11.96) and F4500 (12.12).
    let edge = |feed: &str| {
        verify_u1_gcode(
            &format!("{hdr}{wall}G1 F{feed}\nG1 X187.748 Y102.278 E.0001\n"),
            &pol,
        )
    };
    let under = edge("4440");
    assert!(
        under.passed,
        "rounding move just under the limit rejected: {:?}",
        under.violations
    );
    let over = edge("4500");
    let hit = over
        .violations
        .iter()
        .find(|v| v.code == "VOLUMETRIC_OVERFLOW");
    // The message names the judged flow, which also proves the move took the rounding-move path
    // and not the stationary-blob path (that one would read about 180).
    assert!(
        hit.is_some_and(|v| v.detail.contains("12.12")),
        "rounding move just over the limit missed or misreported: {:?}",
        over.violations
    );
    // A feed no rounding can explain still fails.
    let fast = edge("30000");
    assert!(
        fast.violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "fast zero-length blob missed: {:?}",
        fast.violations
    );

    // Reporting stays honest when the file names a flow limit for its first filament only: the
    // limit in force is then higher than the usual one the report prints. A passing rounding move
    // must not show a peak above that usual limit.
    let first_only = "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\n; filament_max_volumetric_speed = 12\nG90\nM83\nT2\nM109 T2 S215\nG1 X149.021 Y101.478 Z0.54 F30000\nG1 F5330.39\nG1 X182.022 Y101.478 E1.85325\nG1 X187.748 Y101.478 E.32155\nG1 X187.748 Y101.478 E.0001\n";
    let mut auto = U1GcodeVerifyPolicy::default();
    for h in &mut auto.heads {
        h.diameter_um = Some(600);
    }
    let shown = verify_u1_gcode(first_only, &auto);
    assert!(
        !shown
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "first-filament-only case rejected: {:?}",
        shown.violations
    );
    assert!(
        shown.heads[2].peak_moving_flow_mm3_s < 14.4,
        "rounding move shown at its billed flow, not its judged flow: {}",
        shown.heads[2].peak_moving_flow_mm3_s
    );
}
