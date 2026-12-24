use super::super::*;
#[test]
fn catches_all_astra_reaudit2_p0_and_p1_counterexamples() {
    // P0-A1: 9x9 diagonal bead-boundary plunge sweep around (110.01, 80.01) on wall (100.1,89.5)->(119.5,70.1)
    let mut diag_wall = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T2".to_string(),
        "M109 T2 S220".to_string(),
    ];
    for layer in 1..=50 {
        let z = (layer as f64) * 0.2;
        diag_wall.push(format!("G1 X100.1 Y89.5 Z{:.2} F6000", z));
        diag_wall.push("G1 X119.5 Y70.1 E1.55 F2400".to_string());
    }
    let mut mixed_pol = U1GcodeVerifyPolicy::default();
    mixed_pol.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: None,
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    for ix in -4..=4 {
        for iy in -4..=4 {
            let px = 110.01 + (ix as f64) * 0.01;
            let py = 80.01 + (iy as f64) * 0.01;
            let perp = ((px + py) - 189.6).abs() / 2.0_f64.sqrt();
            if perp <= BEAD_HALF_WIDTH_MM {
                let mut g = diag_wall.clone();
                g.push(format!("G1 X{:.3} Y{:.3} Z10.0 F6000", px, py));
                g.push("G1 Z1.0 F1200".into());
                let rep = verify_u1_gcode(&g.join("\n"), &mixed_pol);
                assert!(
                    rep.violations
                        .iter()
                        .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
                    "diagonal plunge at ({:.3},{:.3}) perp={:.4}mm missed: {:?}",
                    px,
                    py,
                    perp,
                    rep.violations
                );
            }
        }
    }

    // P0-A2: No blanket Y<=3.5 blind zone for a 10 mm wall at Y=3.0
    let mut y3_wall = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T0".to_string(),
        "M109 T0 S220".to_string(),
    ];
    for layer in 1..=50 {
        y3_wall.push(format!("G1 X100 Y3.0 Z{:.2} F6000", (layer as f64) * 0.2));
        y3_wall.push("G1 X120 Y3.0 E0.8 F2400".into());
    }
    y3_wall.push("G1 X110 Y2.0 Z10.0 F6000".into());
    y3_wall.push("G1 Z1.0 F1200".into());
    y3_wall.push("G1 X110 Y4.5 Z1.0 F6000".into());
    let r_y3 = verify_u1_gcode(&y3_wall.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        r_y3.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "Y=3.0 wall blind zone!"
    );

    // P0-C: Quoted and numbered SET_GCODE_OFFSET
    for cmd in [
        "SET_GCODE_OFFSET Z_ADJUST=\"-2\" MOVE=1",
        "SET_GCODE_OFFSET Z_ADJUST='-2' MOVE=1",
        "N10 SET_GCODE_OFFSET Z_ADJUST=-2 MOVE=1",
    ] {
        let g = format!("G90\nM83\nT0\nM109 T0 S220\nG1 X50 Y50 Z1 F3000\n{}\n", cmd);
        let r = verify_u1_gcode(&g, &U1GcodeVerifyPolicy::default());
        assert!(
            r.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
            "offset bypass on {}: {:?}",
            cmd,
            r.violations
        );
    }

    // P0-D: Single-quoted SET_HEATER_TEMPERATURE and numbered TURN_OFF_HEATERS
    for shutdown in [
        "SET_HEATER_TEMPERATURE HEATER='extruder' TARGET=0",
        "N12 TURN_OFF_HEATERS",
    ] {
        let g = format!(
            "G90\nM83\nT0\nM109 T0 S220\n{}\nG4 P900000\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E1 F6000\n",
            shutdown
        );
        let r = verify_u1_gcode(&g, &U1GcodeVerifyPolicy::default());
        assert!(
            r.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
            "shutdown bypass on {}: {:?}",
            shutdown,
            r.violations
        );
    }

    // P0-E: SAVE_GCODE_STATE / RESTORE_GCODE_STATE MOVE=1 through wall AND restored G91 negative Z
    let mut restore_wall = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T0".to_string(),
        "M109 T0 S220".to_string(),
    ];
    for layer in 1..=50 {
        restore_wall.push(format!("G1 X100 Y80 Z{:.2} F6000", (layer as f64) * 0.2));
        restore_wall.push("G1 X120 Y80 E0.8 F2400".into());
    }
    restore_wall.extend([
        "G1 X110 Y78 Z10".into(),
        "G1 Z1".into(),
        "SAVE_GCODE_STATE NAME=low".into(),
        "G1 Z11".into(),
        "G1 Y82".into(),
        "G1 Z1".into(),
        "RESTORE_GCODE_STATE NAME=low MOVE=1".into(),
    ]);
    let r_rest = verify_u1_gcode(&restore_wall.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        r_rest
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "RESTORE_GCODE_STATE wall crash missed: {:?}",
        r_rest.violations
    );

    let restore_g91 = "G91\nSAVE_GCODE_STATE NAME=rel\nG90\nG1 X50 Y50 Z1 F3000\nRESTORE_GCODE_STATE NAME=rel\nG1 Z-2 F1200\n";
    let r_g91 = verify_u1_gcode(restore_g91, &U1GcodeVerifyPolicy::default());
    assert!(
        r_g91.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
        "RESTORE_GCODE_STATE G91 negative Z missed: {:?}",
        r_g91.violations
    );

    // P0-F1: SET_GCODE_OFFSET E_ADJUST=5 MOVE=1 MOVE_SPEED=10 (cold + flow overflow)
    let e_adj = "G90\nM83\nG1 X50 Y50 Z1 F3000\nSET_GCODE_OFFSET E_ADJUST=5 MOVE=1 MOVE_SPEED=10\n";
    let r_eadj = verify_u1_gcode(e_adj, &U1GcodeVerifyPolicy::default());
    assert!(
        r_eadj.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "E_ADJUST cold missed: {:?}",
        r_eadj.violations
    );
    assert!(
        r_eadj
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "E_ADJUST flow missed: {:?}",
        r_eadj.violations
    );
    assert!(r_eadj.heads[0].deposited_mm3 > 10.0);

    // P0-F2: 100 x G1 E0.02 F600 cold micro-extrusions
    let mut micro = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T0".to_string(),
        "G1 X50 Y50 Z1 F3000".to_string(),
    ];
    for _ in 0..100 {
        micro.push("G1 E0.02 F600".into());
    }
    let r_micro = verify_u1_gcode(&micro.join("\n"), &U1GcodeVerifyPolicy::default());
    assert!(
        r_micro
            .violations
            .iter()
            .any(|v| v.code == "COLD_EXTRUSION"),
        "100x E0.02 cold missed"
    );
    assert!(
        r_micro.heads[0].deposited_mm3 > 4.5,
        "expected ~4.81 mm3, got {}",
        r_micro.heads[0].deposited_mm3
    );

    // P1-A: Malformed / missing index / conflicting duplicate / required ; nozzle_diameter
    for header in [
        "; nozzle_diameter = 0.4,,0.4,0.6",
        "; nozzle_diameter = 0.4,0.4",
        "; nozzle_diameter = 0.4,0.4,0.4,unknown",
        "; nozzle_diameter = 0.4,0.4,0.4,0.4\n; nozzle_diameter = 0.4,0.4,0.6,0.6",
    ] {
        let g = format!(
            "{}\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2\nG1 X60 Y20 E1.0 F1800\n",
            header
        );
        let r = verify_u1_gcode(&g, &mixed_pol);
        assert!(
            r.violations
                .iter()
                .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH"),
            "header '{}' passed: {:?}",
            header,
            r.violations
        );
    }
    let mut req_decl_pol = mixed_pol.clone();
    req_decl_pol.require_declared_nozzle = true;
    let r_nodecl = verify_u1_gcode(
        "G90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2\nG1 X60 Y20 E1.0 F1800\n",
        &req_decl_pol,
    );
    assert!(
        r_nodecl
            .violations
            .iter()
            .any(|v| v.code == "MISSING_DECLARED_NOZZLE"),
        "missing declaration passed: {:?}",
        r_nodecl.violations
    );

    // P1-B: Bare M221 resets to 100% AND M221 S400 scales to 400%
    let bare_m221 =
        "G90\nM83\nT0\nM109 T0 S220\nM221 S50\nM221\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E8 F6000\n";
    let r_bare = verify_u1_gcode(bare_m221, &U1GcodeVerifyPolicy::default());
    assert!(
        (r_bare.heads[0].peak_flow_mm3_s - 19.24).abs() < 0.1,
        "bare M221 peak={}",
        r_bare.heads[0].peak_flow_mm3_s
    );
    assert!(
        r_bare
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    let s400_m221 =
        "G90\nM83\nT0\nM109 T0 S220\nM221 S400\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E2 F6000\n";
    let r_400 = verify_u1_gcode(s400_m221, &U1GcodeVerifyPolicy::default());
    assert!(
        (r_400.heads[0].peak_flow_mm3_s - 19.24).abs() < 0.1,
        "M221 S400 peak={}",
        r_400.heads[0].peak_flow_mm3_s
    );
    assert!(
        r_400
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    // P1-C: Duplicate parameters retain LAST value
    let dup_s = "G90\nM83\nT0\nM109 T0 S220 S0\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E1 F6000\n";
    let r_dups = verify_u1_gcode(dup_s, &U1GcodeVerifyPolicy::default());
    assert!(
        r_dups.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "M109 S220 S0 passed"
    );

    let dup_e = "G90\nM83\nT0\nM109 T0 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E1 E8 F6000\n";
    let r_dupe = verify_u1_gcode(dup_e, &U1GcodeVerifyPolicy::default());
    assert!(
        (r_dupe.heads[0].peak_flow_mm3_s - 19.24).abs() < 0.1,
        "E1 E8 peak={}",
        r_dupe.heads[0].peak_flow_mm3_s
    );
    assert!(
        r_dupe
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    // P1-D: Standalone default ceiling is 15.0 mm^3/s (blocks 16.84 mm^3/s)
    let flow_168 = "G90\nM83\nT0\nM109 T0 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E7.0 F6000\n";
    let r_168 = verify_u1_gcode(flow_168, &U1GcodeVerifyPolicy::default());
    assert!(
        r_168
            .violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW"),
        "16.84 mm3/s passed standalone default"
    );
}

#[test]
fn catches_all_astra_audit3_p0_and_p1_counterexamples() {
    let mut mixed_pol = U1GcodeVerifyPolicy::default();
    mixed_pol.heads[2] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: None,
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };
    mixed_pol.heads[3] = U1HeadVerifySpec {
        diameter_um: Some(600),
        raw_diameter_mm: None,
        raw_diameter_min_mm: None,
        raw_diameter_max_mm: None,
        qualified_flow_mm3_s: 16.0,
        density_g_cm3: 1.24,
        max_bed_temp_c: 100.0,
    };

    let horiz_wall = || {
        let mut lines = vec![
            "; nozzle_diameter = 0.4,0.4,0.6,0.6".to_string(),
            "G90".to_string(),
            "M83".to_string(),
            "T2".to_string(),
            "M109 T2 S220".to_string(),
        ];
        for layer in 1..=50 {
            lines.push(format!("G1 X100 Y80 Z{:.2} F6000", (layer as f64) * 0.2));
            lines.push("G1 X120 Y80 E0.8 F2400".into());
        }
        lines
    };

    // P0-A1a: Unequal-radius arc G3 X110 Y82 I0 J-1 across Y80 wall
    let mut a1a = horiz_wall();
    a1a.extend([
        "G1 X110 Y78 Z10".into(),
        "G1 Z1".into(),
        "G3 X110 Y82 I0 J-1".into(),
    ]);
    let r_a1a = verify_u1_gcode(&a1a.join("\n"), &mixed_pol);
    assert!(
        r_a1a
            .violations
            .iter()
            .any(|v| v.code == "INVALID_ARC" || v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "{:?}",
        r_a1a.violations
    );

    // P0-A1b: Geometrically valid 1.948 mm semicircle whose chords cross Y80 wall
    let mut a1b = horiz_wall();
    a1b.extend([
        "G1 X100 Y79.38 Z10".into(),
        "G1 Z1".into(),
        "G2 X100 Y80.62 I0 J0.62".into(),
    ]);
    let r_a1b = verify_u1_gcode(&a1b.join("\n"), &mixed_pol);
    assert!(
        r_a1b
            .violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "Klipper chord missed: {:?}",
        r_a1b.violations
    );

    // P0-A2: Partial homing G28 X preserves Y and Z so subsequent G1 Y82 hits Y80 wall
    let mut a2 = horiz_wall();
    a2.extend([
        "G1 X110 Y78 Z10".into(),
        "G1 Z1".into(),
        "G28 X".into(),
        "G1 X110".into(),
        "G1 Y82".into(),
    ]);
    let r_a2 = verify_u1_gcode(&a2.join("\n"), &mixed_pol);
    assert!(
        r_a2.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "G28 X disabled collision: {:?}",
        r_a2.violations
    );

    // P0-C/E: Compact line numbers, embedded quotes, # comments, compact RESTORE_GCODE_STATE
    for cmd in [
        "N10SET_GCODE_OFFSET Z_ADJUST=-2 MOVE=1",
        "SET_GCODE_OFFSET Z_ADJUST=-\"2\" MOVE=1",
        "SET_GCODE_OFFSET Z_ADJUST=-2 MOVE=1 # MOVE=0",
    ] {
        let g = format!("G90\nM83\nT0\nM109 T0 S220\nG1 X50 Y50 Z1 F3000\n{}\n", cmd);
        let r = verify_u1_gcode(&g, &U1GcodeVerifyPolicy::default());
        assert!(
            r.violations.iter().any(|v| v.code == "OUT_OF_ENVELOPE"),
            "syntax bypass on {}: {:?}",
            cmd,
            r.violations
        );
    }
    let mut rest_compact = horiz_wall();
    rest_compact.extend([
        "G1 X110 Y78 Z10".into(),
        "G1 Z1".into(),
        "SAVE_GCODE_STATE NAME=low".into(),
        "G1 Z11".into(),
        "G1 Y82".into(),
        "G1 Z1".into(),
        "N20RESTORE_GCODE_STATE NAME=low MOVE=1".into(),
    ]);
    let r_rc = verify_u1_gcode(&rest_compact.join("\n"), &mixed_pol);
    assert!(
        r_rc.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART"),
        "N20RESTORE_GCODE_STATE missed: {:?}",
        r_rc.violations
    );

    // P0-D1: INNER_HEAT_TO_LOADED_FILAMENT_TEMP explicit cooling (WAIT=1 and WAIT=0) + N12TURN_OFF_HEATERS
    for cool in [
        "INNER_HEAT_TO_LOADED_FILAMENT_TEMP T=2 S=0 WAIT=1",
        "INNER_HEAT_TO_LOADED_FILAMENT_TEMP T=2 S=220 DELTA=-120 WAIT=0",
        "N12TURN_OFF_HEATERS",
    ] {
        let g = format!(
            "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\n{}\nG4 P900000\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E1 F6000\n",
            cool
        );
        let r = verify_u1_gcode(&g, &mixed_pol);
        assert!(
            r.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
            "cooling missed on {}: {:?}",
            cool,
            r.violations
        );
    }

    // P0-D2: ACTIVATE_EXTRUDER switches physical head (cold + unexpected head)
    let act_ext = "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nACTIVATE_EXTRUDER EXTRUDER=extruder\nG1 X120 Y20 E1 F6000\n";
    let mut h3_only = mixed_pol.clone();
    h3_only.expected_heads = Some(vec![2]);
    let r_act = verify_u1_gcode(act_ext, &h3_only);
    assert!(
        r_act.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "ACTIVATE_EXTRUDER cold missed: {:?}",
        r_act.violations
    );
    assert!(
        r_act
            .violations
            .iter()
            .any(|v| v.code == "UNEXPECTED_HEAD_USED"),
        "ACTIVATE_EXTRUDER unexpected head missed: {:?}",
        r_act.violations
    );

    // P0-F1: 500x (G1 E-0.01 F600; G1 E0.014 F600) hidden cold extrusion
    let mut repay_cheat = vec![
        "G90".to_string(),
        "M83".to_string(),
        "T2".to_string(),
        "G1 X20 Y20 Z0.2 F6000".to_string(),
    ];
    for _ in 0..500 {
        repay_cheat.push("G1 E-0.01 F600".into());
        repay_cheat.push("G1 E0.014 F600".into());
    }
    let mut req_decl = mixed_pol.clone();
    req_decl.require_declared_nozzle = true;
    let r_rc2 = verify_u1_gcode(&repay_cheat.join("\n"), &req_decl);
    assert!(
        r_rc2.violations.iter().any(|v| v.code == "COLD_EXTRUSION"),
        "repay cheat cold missed"
    );
    assert!(
        r_rc2
            .violations
            .iter()
            .any(|v| v.code == "MISSING_DECLARED_NOZZLE"),
        "repay cheat missing nozzle missed"
    );
    assert!(r_rc2.heads[2].used && r_rc2.heads[2].deposited_mm3 > 4.5);

    // P0-F2: 300x (G1 E0.004 F600; G1 E0.002 F60) must preserve F600 peak flow (24.05 mm3/s)
    let mut speed_cheat = vec![
        "; nozzle_diameter = 0.4,0.4,0.6,0.6".to_string(),
        "G90".to_string(),
        "M83".to_string(),
        "T2".to_string(),
        "M109 T2 S220".to_string(),
        "G1 X20 Y20 Z0.2 F6000".to_string(),
    ];
    for _ in 0..300 {
        speed_cheat.push("G1 E0.004 F600".into());
        speed_cheat.push("G1 E0.002 F60".into());
    }
    let r_sc = verify_u1_gcode(&speed_cheat.join("\n"), &mixed_pol);
    assert!(
        r_sc.heads[2].peak_flow_mm3_s > 23.5,
        "expected ~24.05 mm3/s, got {}",
        r_sc.heads[2].peak_flow_mm3_s
    );
    assert!(
        r_sc.violations
            .iter()
            .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    // P1-A: No singleton broadcast for T2 & exact IEEE-754 0.001 mm float comparison (0.599 / 0.60149 rejected, 0.6009 accepted)
    let singleton_t2 = "; nozzle_diameter = 0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2\nG1 X60 Y20 E1.0 F1800\n";
    assert!(
        verify_u1_gcode(singleton_t2, &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH")
    );
    let off_tol = "; nozzle_diameter = 0.4,0.4,0.60149,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2\nG1 X60 Y20 E1.0 F1800\n";
    assert!(
        verify_u1_gcode(off_tol, &mixed_pol)
            .violations
            .iter()
            .any(|v| v.code == "DECLARED_NOZZLE_MISMATCH")
    );
    let on_tol = "; nozzle_diameter = 0.6,0.6,0.6009,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2\nG1 X60 Y20 E1.0 F1800\n";
    assert!(verify_u1_gcode(on_tol, &mixed_pol).passed);

    // P1-B: Bare M220 retains factor, M220 B/R saves/restores, tool switch T3 resets M221 to 1.0
    let bare_m220 = "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nM220 S200\nM220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E5 F6000\n";
    let r_m220 = verify_u1_gcode(bare_m220, &mixed_pol);
    assert!(
        r_m220.heads[2].peak_flow_mm3_s > 23.5
            && r_m220
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    let br_m220 = "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nM220 S200\nM220 B S50\nM220 R\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E5 F6000\n";
    let r_br = verify_u1_gcode(br_m220, &mixed_pol);
    assert!(
        r_br.heads[2].peak_flow_mm3_s > 23.5
            && r_br
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );

    let t_reset_m221 = "; nozzle_diameter = 0.4,0.4,0.6,0.6\nG90\nM83\nT2\nM109 T2 S220\nG1 X20 Y20 Z0.2 F6000\nG1 X120 Y20 E1 F1800\nG1 Z3\nM221 S50\nT3\nM109 T3 S220\nG1 X20 Y20 E10 F6000\n";
    let r_tr = verify_u1_gcode(t_reset_m221, &mixed_pol);
    assert!(
        r_tr.heads[3].peak_flow_mm3_s > 23.5
            && r_tr
                .violations
                .iter()
                .any(|v| v.code == "VOLUMETRIC_OVERFLOW")
    );
}
