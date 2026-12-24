use super::super::*;
#[test]
fn catches_all_astra_audit4_p0_and_p1_counterexamples() {
    let mut mixed_pol = U1GcodeVerifyPolicy::default();
    mixed_pol.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: Some(0.601),
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    mixed_pol.heads[3] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: Some(0.600),
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    mixed_pol.firmware_supports_mapped_mixed_nozzles = true;

    // P0-01: Deposited arc chord must be rasterized into occ_grid
    let mut chord_wall = vec![
        "; nozzle_diameter = 0.4,0.4,0.6,0.6".to_string(),
        "G90".into(),
        "M83".into(),
        "T2".into(),
        "M109 T2 S220".into(),
    ];
    for l in 1..=50 {
        chord_wall.push(format!("G1 X100 Y79.505 Z{:.2} F6000", l as f64 * 0.2));
        chord_wall.push("G2 X100 Y80.745 I0 J0.62 E0.08 F600".into());
    }
    chord_wall.push("G1 X100 Y80.125 F6000".into());
    chord_wall.push("G1 Z1 F6000".into());
    let r_p01 = verify_u1_gcode(&chord_wall.join("\n"), &mixed_pol);
    assert!(
        r_p01
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-01 missed: {:?}",
        r_p01.violations
    );

    // P0-02: Helical 3D segmentation + chord-based flow. The U1 drives this 2.01 mm helix as four
    // chords, 1.96 mm in all: 16.67 mm^3/s against 16 + 3%. By the curve it would be 16.27 and pass.
    let helical = "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG2 X20 Y21.24 I0 J0.62 Z0.7 E0.136 F6000\n";
    let r_p02 = verify_u1_gcode(helical, &mixed_pol);
    assert!(
        r_p02.heads[2].peak_flow_mm3_s > 16.6,
        "expected ~16.67 mm3/s, got {}",
        r_p02.heads[2].peak_flow_mm3_s
    );
    assert!(
        r_p02
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    // P0-03: RESTORE_GCODE_STATE preserves current SET_GCODE_OFFSET
    let r_p03 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nSAVE_GCODE_STATE\nSET_GCODE_OFFSET X=10\nRESTORE_GCODE_STATE\nG1 X265\n",
        &mixed_pol,
    );
    assert!(
        r_p03.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "P0-03 missed"
    );

    // Build 10 mm Y80 wall for P0-04, P0-05, P0-06
    let mut wall = vec![
        "; nozzle_diameter = 0.4,0.4,0.6,0.6".to_string(),
        "G90".into(),
        "M83".into(),
        "T2".into(),
        "M109 T2 S220".into(),
    ];
    for l in 1..=50 {
        wall.push(format!("G1 X100 Y80 Z{:.2} F6000", l as f64 * 0.2));
        wall.push("G1 X120 Y80 E0.8 F2400".into());
    }
    let wall_str = wall.join("\n");

    // P0-04: RESTORE_GCODE_STATE MOVE=1 XY_FIRST=1 crosses wall at Z=1
    let xy_first = format!(
        "{wall_str}\nG1 X110 Y78 Z31 F6000\nSAVE_GCODE_STATE\nG1 Y82\nG1 Z1\nRESTORE_GCODE_STATE MOVE=1 XY_FIRST=1\n"
    );
    assert!(
        verify_u1_gcode(&xy_first, &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-04 missed"
    );

    // P0-05: Mid-print G28 Y at Z=1 followed by G1 Y82
    let post_home = format!("{wall_str}\nG1 X110 Y78 Z10 F6000\nG1 Z1\nG28 Y\nG1 Y82\n");
    assert!(
        verify_u1_gcode(&post_home, &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-05 missed"
    );

    // P0-06: 0.4 mm multi-layer penetration (Z=9.6 across 10.0 mm wall)
    let pen_04 = format!("{wall_str}\nG1 X110 Y78 Z10.2 F6000\nG1 Z9.6\nG1 Y82\n");
    assert!(
        verify_u1_gcode(&pen_04, &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-06 missed"
    );

    // P0-08: Cold RESTORE_GCODE_STATE MOVE=1 EXTRUDE=2 MOVE_SPEED=10
    let r_p08 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nG1 X20 Y20 Z0.2 F6000\nSAVE_GCODE_STATE\nRESTORE_GCODE_STATE MOVE=1 EXTRUDE=2 MOVE_SPEED=10\n",
        &mixed_pol,
    );
    assert!(
        r_p08.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "P0-08 missed"
    );
    assert!(r_p08.heads[2].used && r_p08.heads[2].deposited_mm3 > 4.5);

    // P0-09: Omitted-S cooling via INNER_HEAT_TO_LOADED_FILAMENT_TEMP DELTA=-60 WAIT=0
    let r_p09 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S260\nINNER_HEAT_TO_LOADED_FILAMENT_TEMP T=2 DELTA=-60 WAIT=0\nG4 P900000\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1 F1800\n",
        &mixed_pol,
    );
    assert!(
        r_p09.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "P0-09 missed"
    );

    // P0-10: Upper thermal limits (nozzle > 300 C, bed > 100 C)
    assert!(
        verify_u1_gcode("M109 T2 S500\n", &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_TEMPERATURE")
    );
    assert!(
        verify_u1_gcode("M140 S150\n", &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_TEMPERATURE")
    );

    // P0-11: ACTIVATE_EXTRUDER on already-active extruder preserves M221 S200
    let r_p11 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nM221 S200\nACTIVATE_EXTRUDER EXTRUDER=extruder2\nG1 X120 E5 F6000\n",
        &mixed_pol,
    );
    assert!(
        r_p11.heads[2].peak_flow_mm3_s > 23.5
            && r_p11
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-11 missed"
    );

    // P0-12: ACTIVATE_EXTRUDER roundtrip rebases E origin so E5 is +5 mm cold extrusion
    let r_p12 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM82\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E5 F6000\nG1 Z1\nACTIVATE_EXTRUDER EXTRUDER=extruder3\nACTIVATE_EXTRUDER EXTRUDER=extruder2\nTURN_OFF_HEATERS\nG4 P900000\nG1 X20 E5 F6000\n",
        &mixed_pol,
    );
    assert!(
        r_p12.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "P0-12 missed"
    );

    // P0-13: Combined M220 B R restores backup (200%)
    let r_p13 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nM220 S200\nM220 B S50\nM220 B R\nG1 X120 E5 F6000\n",
        &mixed_pol,
    );
    assert!(
        r_p13.heads[2].peak_flow_mm3_s > 23.5
            && r_p13
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-13 missed"
    );

    // P0-14: Repeated stationary X20 Y20 E0.0001 F600 must be rejected
    let mut p14 = vec![
        "; nozzle_diameter = 0.4,0.4,0.6,0.6".to_string(),
        "G90".into(),
        "M83".into(),
        "T2".into(),
        "M109 T2 S220".into(),
        "G1 X20 Y20 Z0.2 F6000".into(),
    ];
    for _ in 0..200 {
        p14.push("G1 X20.000 Y20.000 E0.0001 F600".into());
    }
    assert!(
        verify_u1_gcode(&p14.join("\n"), &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-14 missed"
    );

    // P0-15: Cold G1 E0.0001 F600 and alternating X20/X20.001 E0.000001 both caught
    assert!(
        verify_u1_gcode(
            "G90\nM83\nT2\nG1 X20 Y20 Z0.2 F6000\nG1 E0.0001 F600\n",
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "COLD_EXTRUSION"),
        "P0-15a missed"
    );
    assert!(
        verify_u1_gcode(
            "G90\nM83\nT2\nG1 X20 Y20 Z0.2 F6000\nG1 X20.001 E0.000001 F600\n",
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "COLD_EXTRUSION"),
        "P0-15b missed"
    );

    // P0-16: Cold retract repayment (G1 E-1 / TURN_OFF_HEATERS / G1 E1) caught
    let r_p16 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 E-1 F600\nTURN_OFF_HEATERS\nG4 P900000\nG1 E1 F600\n",
        &mixed_pol,
    );
    assert!(
        r_p16.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "P0-16 missed"
    );

    // P0-17: Parser parity (`G 1 X300`, `G1 X20 # X300`, `SET_GCODE_OFFSET "Z_ADJUST"=-2 MOVE=1`)
    assert!(
        verify_u1_gcode("G90\nG 1 X300 Y20 Z0.2\n", &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "P0-17a missed"
    );
    assert!(
        verify_u1_gcode("G90\nG1 X20 Y20 Z0.2 # X300\n", &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "P0-17b missed"
    );
    assert!(
        verify_u1_gcode(
            "G90\nG1 X50 Y50 Z1\nSET_GCODE_OFFSET \"Z_ADJUST\"=-2 MOVE=1\n",
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "P0-17c missed"
    );

    // P0-18: PARK_EXTRUDER2 / PICK_EXTRUDER3 and SET_EXTRUDER_ROTATION_DISTANCE
    let mut h3_only = mixed_pol.clone();
    h3_only.expected_heads = Some(vec![2]);
    let r_p18a = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nPARK_EXTRUDER2\nPICK_EXTRUDER3\nG1 X120 E1 F600\n",
        &h3_only,
    );
    assert!(
        r_p18a
            .violations
            .iter()
            .any(|v| v.code == "UNEXPECTED_HEAD_USED"),
        "P0-18a missed"
    );
    assert!(
        verify_u1_gcode(
            "SET_EXTRUDER_ROTATION_DISTANCE EXTRUDER=extruder2 DISTANCE=1\n",
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "UNSUPPORTED_EXTRUSION_OVERRIDE"),
        "P0-18b missed"
    );

    // P1-09: Raw physical diameter 0.601 vs declared 0.599 rejected (0.002 mm > 0.001 mm)
    let r_p109 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.599,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X60 E1 F1800\n",
        &mixed_pol,
    );
    assert!(
        r_p109
            .violations
            .iter()
            .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH"),
        "P1-09 missed"
    );
}

#[test]
fn catches_all_astra_audit5_p0_and_p1_counterexamples() {
    let mut mixed_pol = U1GcodeVerifyPolicy::default();
    mixed_pol.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: Some(0.600),
        raw_diameter_min_mm: Some(0.600),
        raw_diameter_max_mm: Some(0.6009),
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    mixed_pol.heads[3] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: Some(0.600),
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    mixed_pol.firmware_supports_mapped_mixed_nozzles = true;
    let hdr =
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\n";

    // P0-01a: RESTORE retains current G92 XYZ offset (X265 -> physical X285)
    let r1a = verify_u1_gcode(
        &format!("{hdr}SAVE_GCODE_STATE\nG92 X0\nRESTORE_GCODE_STATE\nG1 X265\n"),
        &mixed_pol,
    );
    assert!(
        r1a.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "P0-01a missed: {:?}",
        r1a.violations
    );

    // P0-01b: RESTORE retains current G92 E offset (11 mm -> 26.46 mm3/s)
    let r1b = verify_u1_gcode(
        &format!("{hdr}M82\nSAVE_GCODE_STATE\nG92 E-10\nRESTORE_GCODE_STATE\nG1 X120 E1 F6000\n"),
        &mixed_pol,
    );
    assert!(
        r1b.heads[2].peak_flow_mm3_s > 26.0
            && r1b
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-01b missed: peak={}",
        r1b.heads[2].peak_flow_mm3_s
    );

    // P0-02: M220 B S200 / M220 B R / M220 R -> 200% (24.05 mm3/s)
    let r2 = verify_u1_gcode(
        &format!("{hdr}M220 B S200\nM220 B R\nM220 R\nG1 X120 E5 F6000\n"),
        &mixed_pol,
    );
    assert!(
        r2.heads[2].peak_flow_mm3_s > 23.5
            && r2
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-02 missed: peak={}",
        r2.heads[2].peak_flow_mm3_s
    );

    // P0-03: Zero-length arc chord G3 I0.15 E0.5 F600 -> 24.05 mm3/s stationary. The circle is
    // 0.94 mm around, so at 0.5 mm steps it is one chord that ends where it started.
    let r3 = verify_u1_gcode(&format!("{hdr}G3 I0.15 E0.5 F600\n"), &mixed_pol);
    assert!(
        r3.heads[2].peak_flow_mm3_s > 23.5
            && r3
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-03 missed: peak={}",
        r3.heads[2].peak_flow_mm3_s
    );

    // P0-04: RESTORE EXTRUDE=4 repays E-4 debt once, so next G1 X120 E9 F6000 is 21.65 mm3/s
    let r4 = verify_u1_gcode(
        &format!(
            "{hdr}G1 E-4 F600\nSAVE_GCODE_STATE\nRESTORE_GCODE_STATE MOVE=1 EXTRUDE=4 MOVE_SPEED=3\nG1 X120 E9 F6000\n"
        ),
        &mixed_pol,
    );
    assert!(
        r4.heads[2].peak_flow_mm3_s > 21.0
            && r4
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P0-04 missed: peak={}",
        r4.heads[2].peak_flow_mm3_s
    );

    // P0-05a: Five 0.1 mm layers (Z0.5) crossed at Z0.1 -> caught (no < 0.60 blind zone!)
    let mut low_wall = vec![hdr.to_string()];
    for l in 1..=5 {
        low_wall.push(format!("G1 X100 Y80 Z{:.2} F6000", l as f64 * 0.1));
        low_wall.push("G1 X120 Y80 E0.4 F2400".into());
    }
    low_wall.extend([
        "G1 X110 Y78 F6000".into(),
        "G1 Z0.1".into(),
        "G1 Y82".into(),
    ]);
    assert!(
        verify_u1_gcode(&low_wall.join("\n"), &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-05a missed"
    );

    // P0-05b: 100 layers of 0.1 mm (Z10.0) crossed at Z9.8 -> caught (0.20 mm > TRAVEL_CLEARANCE_TOLERANCE_MM 0.16 mm)
    let mut thin_wall = vec![hdr.to_string()];
    for l in 1..=100 {
        thin_wall.push(format!("G1 X100 Y80 Z{:.2} F6000", l as f64 * 0.1));
        thin_wall.push("G1 X120 Y80 E0.4 F2400".into());
    }
    let thin_wall_str = thin_wall.join("\n");
    assert!(
        verify_u1_gcode(
            &format!("{thin_wall_str}\nG1 X110 Y78 F6000\nG1 Z9.8\nG1 Y82\n"),
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-05b missed"
    );

    // P0-06a & P0-06b: Post-home G28 Y followed by RESTORE MOVE=1 XY_FIRST=1 or SET_GCODE_OFFSET Y_ADJUST=5 MOVE=1 at Z1
    let r6a = verify_u1_gcode(
        &format!(
            "{thin_wall_str}\nG1 X110 Y78 Z12 F6000\nSAVE_GCODE_STATE\nG28 Y\nG1 Z1\nRESTORE_GCODE_STATE MOVE=1 XY_FIRST=1\n"
        ),
        &mixed_pol,
    );
    assert!(
        r6a.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-06a missed"
    );
    let r6b = verify_u1_gcode(
        &format!(
            "{thin_wall_str}\nG1 X110 Y78 Z12 F6000\nG28 Y\nG1 Z1\nSET_GCODE_OFFSET Y_ADJUST=5 MOVE=1\n"
        ),
        &mixed_pol,
    );
    assert!(
        r6b.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "P0-06b missed"
    );

    // P0-08: Implicit INNER_HEAT_TO_LOADED_FILAMENT_TEMP DELTA=100 WAIT=1 rejected
    let r8 = verify_u1_gcode(
        "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nINNER_HEAT_TO_LOADED_FILAMENT_TEMP T=2 DELTA=100 WAIT=1\nG1 X20 Y20 Z0.2 F6000\nG1 X120 E1\n",
        &mixed_pol,
    );
    assert!(
        r8.violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_TEMPERATURE"),
        "P0-08 missed: {:?}",
        r8.violations
    );
    assert!(
        r8.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "P0-08 cold missed"
    );

    // P0-09: Spaced line numbering `N 12 G1 X300` and `N 12 M109 S500`
    assert!(
        verify_u1_gcode(&format!("{hdr}N 12 G1 X300\n"), &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE"),
        "P0-09a missed"
    );
    assert!(
        verify_u1_gcode(&format!("{hdr}N 12 M109 S500\n"), &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "EXCESSIVE_TEMPERATURE"),
        "P0-09b missed"
    );

    // P0-10a & P0-10b: Bare PICK_EXTRUDER maps to H1; MOVE_TO_XY_IDLE_POSITION_EXTRUDER2 rejected
    let mut h3_only = mixed_pol.clone();
    h3_only.expected_heads = Some(vec![2]);
    let r10a = verify_u1_gcode(
        &format!("{hdr}PARK_EXTRUDER2\nPICK_EXTRUDER\nG1 X120 E1 F600\n"),
        &h3_only,
    );
    assert!(
        r10a.violations
            .iter()
            .any(|v| v.code == "UNEXPECTED_HEAD_USED"),
        "P0-10a missed: {:?}",
        r10a.violations
    );
    let r10b = verify_u1_gcode(
        &format!("{hdr}G28\nG1 X20 Y20 Z0.2\nMOVE_TO_XY_IDLE_POSITION_EXTRUDER2 Z_OFFSET=-2\n"),
        &mixed_pol,
    );
    assert!(
        r10b.violations
            .iter()
            .any(|v| v.code == "OUT_OF_ENVELOPE" || v.code == "UNSUPPORTED_MOTION_COMMAND"),
        "P0-10b missed: {:?}",
        r10b.violations
    );

    // P1-01: Cold retraction G1 E-1 F600 rejected
    let r_p101 = verify_u1_gcode("G90\nM83\nT2\nG1 X20 Y20 Z0.2\nG1 E-1 F600\n", &mixed_pol);
    assert!(
        r_p101.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "P1-01 missed"
    );

    // P1-02: Missing RESTORE state and EXTRUDE=21 > 20 mm rejected
    assert!(
        verify_u1_gcode(
            &format!("{hdr}RESTORE_GCODE_STATE NAME=missing MOVE=1\n"),
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "UNKNOWN_GCODE_STATE"),
        "P1-02a missed"
    );
    assert!(
        verify_u1_gcode(
            &format!("{hdr}SAVE_GCODE_STATE\nRESTORE_GCODE_STATE MOVE=1 EXTRUDE=21 MOVE_SPEED=2\n"),
            &mixed_pol
        )
        .violations
        .iter()
        .any(|v| v.code == "INVALID_RESTORE_PARAM"),
        "P1-02b missed"
    );

    // P1-03: no silent margin. 16.24 mm3/s against 16.0 is inside the 3% that slicer rounding can
    // add, so it is said out loud with the real number. Just past that it is rejected.
    let near = verify_u1_gcode(&format!("{hdr}G1 X120 E6.75 F6000\n"), &mixed_pol);
    assert!(
        near.advisories
            .iter()
            .any(|a| a.code == "FLOW_AT_LIMIT" && a.detail.contains("16.24")),
        "P1-03 silent: {:?}",
        near.advisories
    );
    let r_p103 = verify_u1_gcode(&format!("{hdr}G1 X120 E6.88 F6000\n"), &mixed_pol);
    assert!(
        r_p103
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "P1-03 missed: peak={}",
        r_p103.heads[2].peak_flow_mm3_s
    );

    // P1-06: Sloped ramp deposition interpolated per cell (crossing near low start passes!)
    let r_p106 = verify_u1_gcode(
        &format!("{hdr}G1 X120 Z5 E5 F600\nG1 Y30\nG1 X21\nG1 Z1\nG1 Y20\n"),
        &mixed_pol,
    );
    assert!(
        r_p106.passed,
        "P1-06 false positive on sloped ramp: {:?}",
        r_p106.violations
    );

    // P1-11: Combined hardware range [0.600, 0.601] + declared 0.599 rejected (spread 0.002 > 0.001)
    let r_p111 = verify_u1_gcode(
        "; nozzle_diameter = 0.6,0.6,0.599,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X60 E1 F1800\n",
        &mixed_pol,
    );
    assert!(
        r_p111
            .violations
            .iter()
            .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH"),
        "P1-11 missed: {:?}",
        r_p111.violations
    );
}
