use super::*;
use crate::profiles::*;
use crate::showcase::*;

const START: &str = "M83\nM109 S220\nG1 X10 Y50 Z0.2 F3000\n";

#[test]
fn raw_feed_at_double_and_half_speed() {
    let p = preset_policy(U1ProfilePreset::U1Hardened06);
    for (s, f, safe) in [(200, 2700, 840), (50, 10800, 3360)] {
        let input = format!("M83\nT3\nM109 S233\nG1 X10 Y50 Z0.24\nM220 S{s}\nG1 X40 F{f}E1.7769");
        let patch = suggest_safe_gcode_patch(&input, &p);
        let preview = verify_and_extract_toolpath(&input, &p);
        assert_eq!(
            preview.meta.markers[0].candidate_safe_feedrate_mm_min,
            Some(safe)
        );
        assert!(patch.patched_gcode.contains(&format!("F{safe}E1.7769")));
        assert!(patch.after_report.passed && patch.after_report.heads[3].peak_flow_mm3_s < 4.2);
    }
}

#[test]
fn tiny_feed_never_increases() {
    let p = U1GcodeVerifyPolicy::default();
    for (s, expected) in [(1000, Some(35)), (100000, None)] {
        let input = format!("{START}M220 S{s}\nG1 E1 F50");
        let patch = suggest_safe_gcode_patch(&input, &p);
        assert_eq!(patch.changed, expected.is_some());
        if let Some(f) = expected {
            assert!(patch.patched_gcode.contains(&format!("F{f}")));
        }
    }
}

#[test]
fn all_overflows_survive_display_limit() {
    let p = U1GcodeVerifyPolicy::default();
    let input = format!("{START}{}", "G1 X20 E2 F6000\nG1 X10 E2 F6000\n".repeat(10));
    assert_eq!(verify_u1_gcode(&input, &p).violations.len(), 8);
    let patch = suggest_safe_gcode_patch(&input, &p);
    assert_eq!(patch.changes.len(), 20);
    assert!(patch.after_report.passed);
}

#[test]
fn crlf_checksum_and_modal_restore() {
    let p = U1GcodeVerifyPolicy::default();
    let start = START.replace('\n', "\r\n");
    assert_eq!(suggest_safe_gcode_patch(&start, &p).patched_gcode, start);
    let input = format!("{start}N4 G1 X20 E2*57 ; keep\r\n; comment\r\nG1 X80 E1");
    let patch = suggest_safe_gcode_patch(&input, &p);
    assert_eq!(patch.changes.len(), 2);
    assert!(patch.patched_gcode.contains("G1 F3000"));
    assert!(patch.patched_gcode.contains("; keep"));
    assert!(!patch.patched_gcode.contains("*57"));
    assert_eq!(patch.patched_gcode.matches("\r\n").count(), 6);
    assert!(patch.patched_gcode.ends_with("G1 X80 E1"));
    assert!(patch.after_report.passed);
}

#[test]
fn background_wait_follows_switch_and_repeats_after_standby() {
    let p = U1GcodeVerifyPolicy::default();
    let input = format!(
        "{START}G1 X30 E1\nM104 S220 T1\nG1 X50 E1\nG1 Z1\nT1\nG1 X70 E1\nM104 S0\nM104S220\nG1 X90 E1"
    );
    let patch = suggest_safe_gcode_patch(&input, &p);
    assert!(patch.patched_gcode.contains("T1\nM109 S220"));
    assert_eq!(patch.changes.len(), 2);
    assert!(patch.after_report.passed);
}

#[test]
fn compact_mapped_and_physical_waits() {
    let p = U1GcodeVerifyPolicy {
        logical_to_physical_map: [1, 0, 2, 3],
        ..Default::default()
    };
    for commands in [
        "T1\nM104S220T0A0",
        "T0A0\nM104S220",
        "T1\nM104S220T1",
        "T1\nM104 S220",
    ] {
        let input = format!("{commands}\nG1 X10 Y50 Z0.2\nG1 X30 E1");
        let patch = suggest_safe_gcode_patch(&input, &p);
        assert!(patch.after_report.passed, "{}", patch.patched_gcode);
        assert_eq!(patch.after_report.heads[1].max_temp_target_c, 0.0);
    }
}

#[test]
fn polymer_temperature_endpoints() {
    for (name, lo, hi) in [
        ("PC", 255, 300),
        ("PLA", 185, 245),
        ("PETG", 220, 270),
        ("PETG-CF", 230, 280),
        ("TPU", 200, 255),
        ("PEBA", 210, 265),
        ("ABS", 230, 280),
        ("ASA", 235, 285),
        ("PA", 240, 300),
        ("PVA", 180, 240),
    ] {
        let nominal = parse_polymer_kind(name).unwrap().nozzle_nominal_c();
        assert!((lo..=hi).contains(&nominal));
        let p = build_custom_policy(0.4, [name; 4], true).unwrap();
        for temp in [lo - 1, lo, hi, hi + 1] {
            let r = verify_u1_gcode(&format!("M109 S{temp}\nG1 X10 Y50 Z0.2\nG1 X30 E1"), &p);
            assert_eq!(r.passed, (lo..=hi).contains(&temp), "{name} {temp}");
        }
    }
}

#[test]
fn confirmed_heat_tracks_cumulative_rise_and_wait_floor() {
    let p = U1GcodeVerifyPolicy::default();
    for (prefix, pass) in [
        ("M109 S200\nM104 S215", true),
        ("M109 S200\nM104 S210\nM104 S216", false),
        (
            "M104 S220\nTEMPERATURE_WAIT SENSOR=extruder MINIMUM=200",
            false,
        ),
        (
            "M104 S220\nTEMPERATURE_WAIT SENSOR=extruder MINIMUM=205",
            true,
        ),
        (
            "M109 S200\nSET_HEATER_TEMPERATURE HEATER=extruder TARGET=230",
            false,
        ),
    ] {
        let r = verify_u1_gcode(&format!("{prefix}\nG1 X10 Y50 Z0.2\nG1 X30 E1"), &p);
        assert_eq!(r.passed, pass, "{prefix}");
    }
}

#[test]
fn wait_never_creates_or_raises_target() {
    let bed = verify_u1_gcode(
        "TEMPERATURE_WAIT SENSOR=heater_bed MINIMUM=55",
        &Default::default(),
    );
    assert!(
        bed.violation_counts_by_code
            .contains_key("WAIT_WITHOUT_HEAT")
    );
    for t in [0, 195] {
        let r = verify_u1_gcode(
            &format!("M104 S{t}\nTEMPERATURE_WAIT SENSOR=extruder MINIMUM=200"),
            &Default::default(),
        );
        assert_eq!(r.heads[0].max_temp_target_c, t as f64);
        assert!(r.violation_counts_by_code.contains_key("WAIT_WITHOUT_HEAT"));
    }
}

#[test]
fn sequential_carriage_clearance() {
    for x in [64, 180] {
        let input = format!(
            "M83\nM109 S220\nG1 X60 Y60 Z50\nG1 Y100 E1\nG1 X{x} Y80 Z50.5\nG1 Z0.2\nG1 X{} E0.8 F2400",
            x + 20
        );
        let r = verify_u1_gcode(&input, &Default::default());
        assert_eq!(r.passed, x == 180);
        if x == 64 {
            assert_eq!(r.violation_counts_by_code["CARRIAGE_CLEARANCE"], 2);
        }
    }
}

/// Until an axis is sent somewhere, the numbers kept for it say nothing about where the head is.
#[test]
fn an_offset_move_from_an_unknown_place_hits_nothing() {
    let p = U1GcodeVerifyPolicy::default();
    for z in ["0.05", "-0.05"] {
        let input = format!("SET_GCODE_OFFSET Z={z} MOVE=1\nG28\n{START}G1 X30 E1");
        let counts = verify_u1_gcode(&input, &p).violation_counts_by_code;
        assert!(!counts.contains_key("CARRIAGE_CLEARANCE"), "{counts:?}");
        assert!(!counts.contains_key("OUT_OF_ENVELOPE"), "{counts:?}");
    }
    // Coming down beside the tall wall is one hit. The offset is a second only from a known place.
    for (before, hits) in [
        ("", 2),
        ("G28 X Y\n", 1),
        ("G28 Z\n", 1),
        ("PARK_EXTRUDER\n", 1),
    ] {
        let input = format!(
            "M83\nM109 S220\nG1 X60 Y60 Z50\nG1 Y100 E1\nG1 X64 Y80 Z50.5\nG1 Z0.2\n{before}SET_GCODE_OFFSET Z=0.05 MOVE=1"
        );
        let counts = verify_u1_gcode(&input, &p).violation_counts_by_code;
        assert_eq!(counts["CARRIAGE_CLEARANCE"], hits, "{before}");
    }
}

#[test]
fn tokens_and_unknown_material_coverage() {
    for name in ["SPARKLE PLA", "Transparent PLA"] {
        assert_eq!(
            parse_polymer_kind(name),
            Some(drawplate_contracts::FilamentKind::PLA)
        );
    }
    for name in ["PP", "HIPS"] {
        let input = format!("; filament_type = {name}\n{START}G1 X30 E1");
        assert_eq!(
            verify_u1_gcode(&input, &auto_policy_from_gcode(&input)).verdict,
            "INCOMPLETE"
        );
    }
}

#[test]
fn bom_and_orca_flow_limits() {
    let input = "\u{feff}; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;TPU;PLA\n; filament_max_volumetric_speed = 99;11;99;0\nM109 S220\nG1 X10 Y50 Z0.2\nG1 X30 E1";
    let p = auto_policy_from_gcode(input);
    assert_eq!(
        p.heads.map(|h| h.qualified_flow_mm3_s),
        [18.0, 11.0, 4.2, 18.0]
    );
    assert!(
        verify_u1_gcode(input, &preset_policy(U1ProfilePreset::U1Stock04))
            .violation_counts_by_code
            .contains_key("DECLARED_NOZZLE_MISMATCH")
    );
}

/// The policy and the replay have to agree on what the file declares.
#[test]
fn a_declared_nozzle_counts_in_any_case_and_with_either_separator() {
    for key in [
        "; nozzle_diameter =",
        "; NOZZLE_DIAMETER =",
        "; Nozzle_Diameter:",
        "\u{feff}; NOZZLE_DIAMETER =",
    ] {
        let input = format!("{key} 0.6,0.6,0.6,0.6\n{START}G1 X30 E1");
        assert_eq!(
            auto_policy_from_gcode(&input).heads[0].diameter_um,
            Some(600),
            "{key}"
        );
        let r = verify_u1_gcode(&input, &preset_policy(U1ProfilePreset::U1Stock04));
        assert_eq!(r.file_declared_nozzle_mm, [0.6; 4], "{key}");
        assert!(
            r.violation_counts_by_code
                .contains_key("DECLARED_NOZZLE_MISMATCH"),
            "{key}"
        );
    }
}

#[test]
fn bed_hardware_ceiling() {
    let p = build_custom_policy(0.6, ["ABS"; 4], true).unwrap();
    let r = verify_u1_gcode("M190 S105\nM109 S260\nG1 X10 Y50 Z0.2\nG1 X30 E1", &p);
    assert_eq!(r.effective_max_bed_temp_c, 100.0);
    assert!(
        r.violation_counts_by_code
            .contains_key("EXCESSIVE_TEMPERATURE")
    );
}

#[test]
fn snapmaker_macro_effects() {
    let p = U1GcodeVerifyPolicy::default();
    assert_eq!(verify_u1_gcode("SM_ANYTHING", &p).verdict, "INCOMPLETE");
    let r = verify_u1_gcode(
        &format!("{START}SM_PRINT_EXTRUDER_PREHEAT EXTRUDER=0 TEMP=140\nG1 X30 E1"),
        &p,
    );
    assert!(r.violation_counts_by_code.contains_key("COLD_EXTRUSION"));
    let r = verify_u1_gcode(
        &format!(
            "{START}G1 E-10\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=0\nG1 X10 Y50 Z0.2\nG1 X50 E8 F5400"
        ),
        &p,
    );
    assert!(
        r.violation_counts_by_code
            .contains_key("VOLUMETRIC_OVERFLOW")
    );
    // Real Snapmaker Orca 2.4.2 multi-pickup sequence: second SM_PRINT_PREEXTRUDE_FILAMENT
    // on an already-primed head preserves its 10 mm park retract debt for G1 E10 F1800.
    let orca_re_pickup = "M83\nG28\nT0\nM109 S215 T0\nG1 X10 Y10 Z0.2 F3000\nG1 X20 E0.5 F1200\n\
        G1 E-10 F1800\nG91\nG1 Z1.5 F600\nG90\nT1\nM109 S240 T1\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n\
        G1 X40 Y40 F3000\nG1 Z0.2 F600\nG1 X50 E0.5 F1200\nG1 E-10 F1800\n\
        G91\nG1 Z1.5 F600\nG90\nT0\nM109 S215 T0\nG1 X10 Y10 F3000\nG1 Z0.4 F600\nG1 E10 F1800\nG1 X20 E0.5 F1200\nG1 E-10 F1800\n\
        G91\nG1 Z1.5 F600\nG90\nT1\nM109 S240 T1\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n\
        G1 X40 Y40 F3000\nG1 Z0.4 F600\nG1 E10 F1800\nG1 X50 E0.5 F1200\n";
    let r2 = verify_u1_gcode(orca_re_pickup, &p);
    assert!(
        r2.passed,
        "expected Snapmaker Orca re-pickup sequence to pass, got: {:?}",
        r2.violations
    );
}

#[test]
fn scarf_descent_uses_layer_height() {
    for (z, pass) in [(0.3, true), (0.26, false)] {
        let input = format!(
            "; layer_height = 0.3\nM83\nM109 S220\nG1 X10 Y50 Z0.6\nG1 X40 E1\nG1 X20 Z{z} E1"
        );
        assert_eq!(verify_u1_gcode(&input, &Default::default()).passed, pass);
    }
}

#[test]
fn first_layer_bed_transition_only() {
    let stats = format!(
        "M190 S65\nSET_PRINT_STATS_INFO CURRENT_LAYER=1\n{START}G1 X30 E1\nSET_PRINT_STATS_INFO CURRENT_LAYER=2\nSET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=55\nG1 X60 E1"
    );
    let r = verify_u1_gcode(&stats, &Default::default());
    assert!(r.passed && r.advisories.iter().any(|a| a.code == "BED_TEMP_DROP"));
    for (temp, pass) in [(60, true), (55, true), (50, true), (45, false)] {
        let input = format!(
            "M190 S65\n;LAYER_CHANGE\n{START}G1 X30 E1\n;LAYER_CHANGE\nM140 S{temp}\nG1 X60 E1"
        );
        let r = verify_u1_gcode(&input, &Default::default());
        assert_eq!(r.passed, pass);
        assert_eq!(r.advisories.iter().any(|a| a.code == "BED_TEMP_DROP"), pass);
    }
}

#[test]
fn pa_conflict_order_head_and_line() {
    let program = |calibrate: &str, tail: &str| {
        let input = format!(
            "SET_PRESSURE_ADVANCE ADVANCE=0.03\n{calibrate} EXTRUDER=0\nSET_PRESSURE_ADVANCE EXTRUDER=extruder1 ADVANCE=0.03{tail}"
        );
        verify_u1_gcode(&input, &Default::default())
    };
    let override_head_1 = "\nSET_PRESSURE_ADVANCE ADVANCE=0.02";
    assert!(program("FLOW_APPLY_CALIBRATE_K", "").passed);
    let r = program("FLOW_APPLY_CALIBRATE_K", override_head_1);
    assert!(r.pa_authority_conflict);
    assert_eq!(
        (r.violations[0].code.as_str(), r.violations[0].line),
        ("PA_AUTHORITY_CONFLICT", 4)
    );
    // The printer calibrates or takes the file's value, never both.
    let r = program("SM_PRINT_FLOW_CALIBRATE", override_head_1);
    assert!(r.passed && !r.pa_authority_conflict, "{:?}", r.violations);
    // A calibrate line in between does not settle a conflict the file already set up.
    let r = program(
        "FLOW_APPLY_CALIBRATE_K",
        "\nSM_PRINT_FLOW_CALIBRATE EXTRUDER=0\nSET_PRESSURE_ADVANCE ADVANCE=0.02",
    );
    assert_eq!(r.violations[0].line, 5);
}

#[test]
fn resolver_snaps_and_rejects_conflicts() {
    assert_eq!(
        build_custom_policy(0.405, ["PLA"; 4], true).unwrap().heads[0].raw_diameter_mm,
        Some(0.4)
    );
    assert!(resolve_policy_for_gcode("", Some("u1-0.4-stock"), Some(0.6), None).is_err());
}

#[test]
fn invalid_feed_is_never_replaced_by_a_higher_word() {
    let input = format!("{START}G1 X20 E2 F0");
    assert!(!suggest_safe_gcode_patch(&input, &Default::default()).changed);
}

#[test]
fn default_pla_bed_and_late_layer_two_drop() {
    let p = U1GcodeVerifyPolicy::default();
    let r = verify_u1_gcode(&format!("M190 S80\n{START}G1 X30 E1"), &p);
    assert_eq!(r.effective_max_bed_temp_c, 65.0);
    let r = verify_u1_gcode(
        &format!(
            "M190 S65\n;LAYER_CHANGE\n{START}G1 X30 E1\n;LAYER_CHANGE\nG1 X50 E1\nM140 S55\nG1 X70 E1"
        ),
        &p,
    );
    assert!(r.violation_counts_by_code.contains_key("BED_TEMP_DROP"));
}

#[test]
fn preextrude_requires_confirmed_heat() {
    let input = "T0\nM104 S220\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=0";
    let p = U1GcodeVerifyPolicy::default();
    assert!(
        verify_u1_gcode(input, &p)
            .violation_counts_by_code
            .contains_key("COLD_EXTRUSION")
    );
    assert!(suggest_safe_gcode_patch(input, &p).after_report.passed);
}

#[test]
fn named_tpu_presets_and_slicer_limits() {
    for (nz, showcase) in [(0.4, 3.5), (0.6, 4.2)] {
        let p = build_custom_policy(nz, ["TPU95A"; 4], true).unwrap();
        assert_eq!(p.heads[0].qualified_flow_mm3_s, showcase);
        for name in ["Generic TPU", "Snapmaker TPU 90A"] {
            let input = format!(
                "; nozzle_diameter = {nz}\n; filament_type = TPU95A\n; filament_settings_id = {name} @Snapmaker U1\n{START}G1 X30 E1 F1700"
            );
            let custom = build_custom_policy(nz, [name; 4], true).unwrap();
            assert_eq!(custom.heads[0].qualified_flow_mm3_s, 3.2);
            for policy in [auto_policy_from_gcode(&input), p.clone()] {
                let r = verify_u1_gcode(&input, &policy);
                assert_eq!(r.head_flow_caps_mm3_s[0], 3.2);
                assert_eq!(r.violation_counts_by_code["VOLUMETRIC_OVERFLOW"], 1);
                let limited = format!("{input}\n; filament_max_volumetric_speed = 2.75;0;NaN;30");
                let patched = suggest_safe_gcode_patch(&limited, &policy);
                assert_eq!(patched.after_report.head_flow_caps_mm3_s[0], 2.75);
                assert!(patched.after_report.passed);
            }
        }
    }
}

#[test]
fn high_flow_tpu_preset_honors_snapmaker_cap() {
    for (nz, hf_cap, safe_f, over_f) in [(0.4, 9.0, 4200, 5000), (0.6, 12.0, 5600, 6600)] {
        let safe_gcode = format!(
            "; nozzle_diameter = {nz}\n; filament_type = TPU\n; filament_max_volumetric_speed = {hf_cap}\n; filament_settings_id = \"Snapmaker TPU 95A HF @Snapmaker U1\"\n{START}G1 X30 E1 F{safe_f}"
        );
        let over_gcode = format!(
            "; nozzle_diameter = {nz}\n; filament_type = TPU\n; filament_settings_id = \"Snapmaker TPU 95A HF @Snapmaker U1\"\n{START}G1 X30 E1 F{over_f}"
        );
        // Picking the HF material, or reading the materials from the file, unlocks the HF cap.
        let custom = build_custom_policy(nz, ["TPU 95A HF"; 4], true).unwrap();
        for policy in [auto_policy_from_gcode(&safe_gcode), custom.clone()] {
            let r = verify_u1_gcode(&safe_gcode, &policy);
            assert_eq!(r.head_flow_caps_mm3_s[0], hf_cap);
            assert!(
                r.passed,
                "stock HF TPU within {hf_cap} mm^3/s must pass: {:?}",
                r.violations
            );
        }
        let r_over = verify_u1_gcode(&over_gcode, &auto_policy_from_gcode(&over_gcode));
        assert_eq!(r_over.head_flow_caps_mm3_s[0], hf_cap);
        assert_eq!(r_over.violation_counts_by_code["VOLUMETRIC_OVERFLOW"], 1);

        // Explicit lower slicer cap still tightens HF TPU regardless of header order.
        let tightened = format!("{over_gcode}\n; filament_max_volumetric_speed = 6.5");
        let patched = suggest_safe_gcode_patch(&tightened, &auto_policy_from_gcode(&tightened));
        assert_eq!(patched.after_report.head_flow_caps_mm3_s[0], 6.5);
        assert!(patched.after_report.passed);
    }

    // Real Snapmaker Orca 2.4.3 multi-material header order: scalar MVS (slot 0) +
    // filament_settings_id BEFORE generic filament_type must honor official @U1 caps
    // without capping Head 3 PLA or clobbering Head 4 HF TPU.
    let orca243 = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
; filament_max_volumetric_speed = 14\n\
; filament_settings_id = \"Snapmaker PETG-CF @U1 0.6 nozzle\";\"Snapmaker PETG HF @U1 0.6 nozzle\";\"Snapmaker PLA Matte @U1 0.6 nozzle\";\"Snapmaker TPU 95A HF @U1 0.6 nozzle\"\n\
; filament_type = PETG-CF;PETG;PLA;TPU\n\
G28\nM190 S60\nG90\nM83\nT2\nM109 S215 T2\nG1 X10 Y50 Z0.24\nG1 X30 E1 F6000\n";
    let r = verify_u1_gcode(orca243, &auto_policy_from_gcode(orca243));
    assert_eq!(r.head_flow_caps_mm3_s, [14.0, 20.0, 20.0, 12.0]);
    assert!(
        r.passed,
        "Orca 2.4.3 multi-head PLA Matte + PETG HF + HF TPU must pass: {:?}",
        r.violations
    );
}

/// E02: a free-form preset comment never raises a cap the user confirmed.
#[test]
fn e02_header_presets_never_raise_a_user_confirmed_flow_cap() {
    for (nz, name, ceiling) in [
        (0.4, "TPU", 3.5),
        (0.6, "TPU", 4.2),
        (0.4, "Generic TPU", 3.2),
        (0.6, "Generic TPU", 3.2),
        (0.6, "Snapmaker TPU 90A", 3.2),
    ] {
        let policy = build_custom_policy(nz, [name; 4], true).unwrap();
        for header in [
            "; filament_settings_id = Snapmaker TPU 95A HF @Snapmaker U1",
            "; filament_type = TPU 95A HF",
            "; filament_type = TPU\n; filament_settings_id = my TPU HF tune\n; filament_max_volumetric_speed = 12",
            "; filament_settings_id = Snapmaker TPU",
        ] {
            let input = format!("; nozzle_diameter = {nz}\n{header}\n{START}G1 X30 E1 F5000");
            let r = verify_u1_gcode(&input, &policy);
            assert_eq!(
                r.head_flow_caps_mm3_s, [ceiling; 4],
                "{name} raised by {header}"
            );
            assert_eq!(
                r.violation_counts_by_code["VOLUMETRIC_OVERFLOW"], 1,
                "{name} {header}"
            );
            let resolved =
                resolve_policy_for_gcode(&input, None, Some(nz), Some([name; 4])).unwrap();
            assert_eq!(resolved.heads[0].qualified_flow_mm3_s, ceiling);
        }
    }
    // The same rule holds for a named profile and for other polymers.
    let input = format!(
        "; filament_settings_id = Snapmaker PLA Matte;Snapmaker PETG HF;Snapmaker PLA Matte;Snapmaker TPU 95A HF\n{START}G1 X30 E1"
    );
    let preset = preset_policy(U1ProfilePreset::U1Hardened06);
    let caps = preset.heads.map(|h| h.qualified_flow_mm3_s);
    assert_eq!(verify_u1_gcode(&input, &preset).head_flow_caps_mm3_s, caps);
    // A comment may still lower the confirmed cap.
    let lower = format!("; filament_max_volumetric_speed = 2;2;2;2\n{input}");
    assert_eq!(
        verify_u1_gcode(&lower, &preset).head_flow_caps_mm3_s,
        [2.0; 4]
    );
}

/// E08: `E` straight after the digits of another word starts the extruder word.
#[test]
fn e08_compact_extruder_word_is_never_read_as_an_exponent() {
    let parse = |line: &str| {
        let (_, words, malformed, _) = super::words::parse_classic_line(line).unwrap();
        assert!(malformed.is_empty(), "{line}: {malformed:?}");
        words
            .into_iter()
            .map(|(k, v, _)| (k, v))
            .collect::<Vec<_>>()
    };
    assert_eq!(parse("G1 X300E-1"), [('X', 300.0), ('E', -1.0)]);
    assert_eq!(parse("G1 X300e+2"), [('X', 300.0), ('E', 2.0)]);
    assert_eq!(parse("G1 X30e1"), [('X', 30.0), ('E', 1.0)]);
    assert_eq!(
        parse("G1Y12.5E-0.8F1800"),
        [('Y', 12.5), ('E', -0.8), ('F', 1800.0)]
    );
    assert_eq!(
        parse("G1 Z2E1 F1200E-2"),
        [('Z', 2.0), ('E', 1.0), ('F', 1200.0), ('E', -2.0)]
    );
    // The E word itself may still carry an exponent.
    assert_eq!(parse("G1 X10 E1e-5"), [('X', 10.0), ('E', 1e-5)]);

    let p = U1GcodeVerifyPolicy::default();
    for axis in ["X", "Y"] {
        let r = verify_u1_gcode(&format!("{START}G1 {axis}300E-1"), &p);
        assert!(
            r.violation_counts_by_code.contains_key("OUT_OF_ENVELOPE"),
            "{:?}",
            r.violations
        );
    }
    let r = verify_u1_gcode(&format!("{START}G1 X30e1"), &p);
    assert!(r.passed, "{:?}", r.violations);
    assert!((r.heads[0].deposited_mm3 - FILAMENT_175_AREA_MM2).abs() < 1e-9);
}

#[test]
fn orca_243_unload_ramming_and_named_presets_are_verified_accurately() {
    // 1. Official Snapmaker PLA Matte @U1 0.6 nozzle printing at 18.8 mm^3/s + 40 mm^3/s tip-shaping unload pulse PASSES.
    let valid_ram = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
; filament_settings_id = \"Snapmaker PETG-CF @U1 0.6 nozzle\";\"Snapmaker PETG HF @U1 0.6 nozzle\";\"Snapmaker PLA Matte @U1 0.6 nozzle\";\"Snapmaker TPU 95A HF @U1 0.6 nozzle\"\n\
; filament_type = PETG-CF;PETG;PLA;TPU\n\
G28\nM190 S60\nG90\nM83\nT2\nM109 S215 T2\n\
;TYPE:Outer wall\n\
G1 X10 Y50 Z0.24 F6000\n\
G1 X30 E1.298 F7200\n\
; WIPE_TOWER_START\n\
;TYPE:Prime tower\n\
; CP TOOLCHANGE UNLOAD\n\
G1 X20.919 Y238.519 F6904\n\
G1 X44.919 E3.4688\n\
G1 Y240.319\n\
G1 X20.919 E3.4688\n\
;WIPE_START\n\
G1 E-0.5 F1800\n\
;WIPE_END\n\
; WIPE_TOWER_END\n";
    let r = verify_u1_gcode(valid_ram, &auto_policy_from_gcode(valid_ram));
    assert!(
        r.passed,
        "Valid Snapmaker Orca 2.4.3 unload ramming must pass: {:?}",
        r.violations
    );
    assert!(
        r.heads[2].peak_flow_mm3_s < 20.0,
        "Printing peak flow ({:.2}) must not be polluted by valid unload ramming pulse",
        r.heads[2].peak_flow_mm3_s
    );

    // 2. Spoofing excessive extrusion (> 25 mm^3) inside '; CP TOOLCHANGE UNLOAD' MUST FAIL.
    let spoof_ram = valid_ram.replace(
        "G1 X20.919 E3.4688\n",
        "G1 X20.919 E3.4688\nG1 Y242.119\nG1 X44.919 E3.4688\nG1 Y243.919\nG1 X20.919 E3.4688\n",
    );
    let r_spoof = verify_u1_gcode(&spoof_ram, &auto_policy_from_gcode(&spoof_ram));
    assert!(
        r_spoof
            .violation_counts_by_code
            .contains_key("VOLUMETRIC_OVERFLOW"),
        "Excessive volume under CP TOOLCHANGE UNLOAD must fail"
    );

    // 3. Unsafe TPU 90A ramming (20 mm^3/s > 5 mm^3/s TPU ramming ceiling) MUST FAIL.
    let tpu_ram = "\
; nozzle_diameter = 0.6\n\
; filament_settings_id = \"Snapmaker TPU 90A @U1 0.6 nozzle\"\n\
; filament_type = TPU\n\
G28\nM190 S35\nG90\nM83\nT0\nM109 S220 T0\n\
; WIPE_TOWER_START\n\
;TYPE:Prime tower\n\
; CP TOOLCHANGE UNLOAD\n\
G1 X20 Y220 Z0.24 F3452\n\
G1 X44 E3.4688\n\
;WIPE_START\n\
; WIPE_TOWER_END\n";
    let r_tpu = verify_u1_gcode(tpu_ram, &auto_policy_from_gcode(tpu_ram));
    assert_eq!(
        r_tpu.violation_counts_by_code.get("VOLUMETRIC_OVERFLOW"),
        Some(&1)
    );

    // 4. Prime tower spike outside CP TOOLCHANGE UNLOAD (e.g., after CP TOOLCHANGE WIPE) MUST STILL FAIL.
    let wipe_spike = "\
; nozzle_diameter = 0.6\n\
; filament_settings_id = \"Snapmaker PLA Matte @U1 0.6 nozzle\"\n\
; filament_type = PLA\n\
G28\nM190 S60\nG90\nM83\nT0\nM109 S215 T0\n\
; WIPE_TOWER_START\n\
;TYPE:Prime tower\n\
; CP TOOLCHANGE WIPE\n\
G1 X20 Y220 Z0.24 F6904\n\
G1 X44 E3.4688\n\
; WIPE_TOWER_END\n";
    let r_wipe = verify_u1_gcode(wipe_spike, &auto_policy_from_gcode(wipe_spike));
    assert_eq!(
        r_wipe.violation_counts_by_code.get("VOLUMETRIC_OVERFLOW"),
        Some(&1)
    );
}

#[test]
fn required_heads_must_deposit_outside_tower() {
    let p = U1GcodeVerifyPolicy {
        expected_heads: Some(vec![0, 1]),
        ..Default::default()
    };
    let input = format!("{START}G1 X30 E1\nT1\nM109 S220\n;TYPE:Prime tower\nG1 X60 E1\n");
    let r = verify_u1_gcode(&input, &p);
    assert_eq!(r.violation_counts_by_code["MISSING_HEAD_DEPOSITION"], 1);
    let r = verify_u1_gcode(&format!("{input};TYPE:Outer wall\nG1 X90 E1"), &p);
    assert!(
        !r.violation_counts_by_code
            .contains_key("MISSING_HEAD_DEPOSITION")
    );
}

#[test]
fn tower_reset_restoration_is_per_head_and_must_precede_model() {
    let p = Default::default();
    let reset = "SM_PRINT_FLOW_CALIBRATE EXTRUDER=0\n; WIPE_TOWER_START\nSET_PRESSURE_ADVANCE ADVANCE=0\n; WIPE_TOWER_END\n";
    let model = format!("{START}G1 X30 E1\n");
    for suffix in [
        model.clone(),
        format!("SET_PRESSURE_ADVANCE EXTRUDER=extruder1 ADVANCE=0.02\n{model}"),
        format!("{model}FLOW_APPLY_CALIBRATE_K"),
        // This line does nothing when calibration is off, which is when the reset took effect.
        format!("SM_PRINT_FLOW_CALIBRATE EXTRUDER=0\n{model}"),
        // Support counts too, although it is not model material.
        format!("{START};TYPE:Support\nG1 X30 E1\n"),
    ] {
        let r = verify_u1_gcode(&format!("{reset}{suffix}"), &p);
        assert_eq!(r.violation_counts_by_code["PA_TOWER_RESET"], 1, "{suffix}");
    }
    // Orca resets the last head after its final line. Nothing prints with that value.
    let other_head = format!("{START}T1\nM109 S220\nG1 X30 E1\n");
    for suffix in [
        "",
        "SET_PRESSURE_ADVANCE EXTRUDER=extruder1 ADVANCE=0.02",
        "G1 E-1.5 F1800\nPRINT_END",
        &other_head,
    ] {
        let r = verify_u1_gcode(&format!("{model}{reset}{suffix}"), &p);
        assert!(
            !r.violation_counts_by_code.contains_key("PA_TOWER_RESET"),
            "{suffix}"
        );
        assert!(!r.pa_authority_conflict);
    }
    for suffix in [
        "FLOW_APPLY_CALIBRATE_K",
        "SET_PRESSURE_ADVANCE ADVANCE=0.02",
    ] {
        let r = verify_u1_gcode(&format!("{reset}{suffix}"), &p);
        assert!(r.passed);
        assert!(
            r.advisories
                .iter()
                .any(|a| a.code == "PA_TOWER_RESET_RESTORED")
        );
    }
}

#[test]
fn cruise_is_informational_and_bed_limit_names_hardware() {
    for name in ["ABS", "ASA", "PC", "PA"] {
        let p = build_custom_policy(0.6, [name; 4], false).unwrap();
        let r = verify_u1_gcode("SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO=0.5\nM140 S101", &p);
        assert_eq!(r.total_violation_count, 1);
        assert!(r.violations[0].detail.contains("100 C hardware"));
        assert!(
            r.advisories
                .iter()
                .any(|a| a.code == "FIRMWARE_CRUISE_RATIO_INFO")
        );
    }
}

#[test]
fn heater_findings_and_markers_identify_the_inactive_nozzle_and_bed() {
    let p = preset_policy(U1ProfilePreset::U1Stock04);
    let preview = verify_and_extract_toolpath("M104 T2 S500\nM140 S150\nM140 S95\n", &p);
    for (line, heater, head) in [(1, "nozzle", Some(3)), (2, "bed", None), (3, "bed", None)] {
        let v = preview
            .meta
            .report
            .violations
            .iter()
            .find(|v| v.line == line && v.code == "EXCESSIVE_TEMPERATURE")
            .unwrap();
        assert_eq!(v.heater.as_deref(), Some(heater));
        assert_eq!(v.toolhead, head);
        let marker = preview
            .meta
            .markers
            .iter()
            .find(|m| m.line == line && m.code == v.code)
            .unwrap();
        assert_eq!(marker.head, head.unwrap_or(0));
        assert_eq!(marker.heater, v.heater);
        assert_eq!(marker.limit_c, v.limit_c);
        let limit = v.limit_c.unwrap();
        match line {
            1 => assert!((200.0..=300.0).contains(&limit)),
            2 => assert_eq!(limit, 100.0),
            _ => assert!(limit < 95.0),
        }
    }
}

#[test]
fn p0_1_all_polymer_pei_squish_and_elephant_foot_brim_detach() {
    let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
; filament_type = PLA;PETG;PLA;TPU\n\
; initial_layer_line_width = 0.62\n\
; brim_type = outer_only\n\
; brim_width = 4\n\
; brim_object_gap = 0.08\n\
; elefant_foot_compensation = 0.15\n\
G28\nM190 S60\nG90\nM83\nT2\nM109 S215 T2\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X40 Y40 Z0.28 F1200\nG1 X100 Y40 E3.0\n";
    let p = build_custom_policy(0.6, ["PLA", "PETG", "PLA", "TPU"], true).unwrap();
    let r = verify_u1_gcode(gcode, &p);
    assert!(r.passed);
    assert!(r.advisories.iter().any(|a| a.code == "WEAK_PEI_SQUISH"));
    assert!(
        !r.advisories
            .iter()
            .any(|a| a.code == "ELEPHANT_FOOT_BRIM_DETACH")
    );

    // Fixed adhesion headers pass cleanly on PLA
    let ok = gcode
        .replace(
            "initial_layer_line_width = 0.62",
            "initial_layer_line_width = 0.72",
        )
        .replace(
            "elefant_foot_compensation = 0.15",
            "elefant_foot_compensation = 0",
        )
        .replace("brim_object_gap = 0.08", "brim_object_gap = 0.06");
    let r_ok = verify_u1_gcode(&ok, &p);
    assert!(
        r_ok.passed,
        "expected fixed PLA adhesion headers to pass, got: {:?}",
        r_ok.violations
    );
}

#[test]
fn p0_2_phantom_multi_extruder_volume_is_a_note_and_never_says_to_remove_material() {
    let mut gcode = String::from(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
         ; filament_type = PETG-CF;PETG;PLA;TPU\n\
         G28\nM190 S80\nG90\nM83\nT0\nM109 S250 T0\nM109 S240 T1\n\
         ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.28 F1200\n",
    );
    // Substantial Head 1 model deposition (~1200 mm^3)
    for i in 0..20 {
        let y = 50.0 + (i as f64) * 2.0;
        gcode.push_str(&format!(
            "G1 X50 Y{y:.1} Z0.28 F3000\nG1 X200 Y{y:.1} E25.0 F1200\n"
        ));
    }
    // Stray Head 2 specks across 4 pickups (~10 mm^3 model total, 0 support interface).
    // Every swap is lifted and every layer rests on the one below, so nothing else is wrong with it.
    for layer in 1..=4 {
        let z = 0.28 + f64::from(layer) * 0.20;
        let hop = z + 2.0;
        gcode.push_str(&format!(
            ";LAYER_CHANGE\nG1 Z{hop:.2} F600\nT1\nG1 X180 Y180 F3000\nG1 Z{z:.2} F600\n;TYPE:Prime tower\nG1 X200 E5.0 F1200\n\
             G1 Z{hop:.2} F600\nG1 X80 Y80 F3000\nG1 Z{z:.2} F600\n;TYPE:Outer wall\nG1 X85 E0.8 F1200\n\
             G1 Z{hop:.2} F600\nT0\nG1 X50 Y50 F3000\nG1 Z{z:.2} F600\n;TYPE:Outer wall\nG1 X100 E5.0 F1200\n"
        ));
    }
    let p = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
    let r = verify_u1_gcode(&gcode, &p);
    // The file cannot show intent and it is not a fault either way, so it passes with a note.
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    assert_eq!(
        r.advisory_counts_by_code
            .get("PHANTOM_MULTI_EXTRUDER_VOLUME"),
        Some(&1),
        "{:?}",
        r.advisory_counts_by_code
    );
    // The advice must not tell anyone to remove material.
    let finding = r
        .advisories
        .iter()
        .find(|v| v.code == "PHANTOM_MULTI_EXTRUDER_VOLUME")
        .unwrap();
    assert!(
        finding.detail.starts_with("Head 2 prints only ")
            && finding.detail.contains("nothing needs changing"),
        "{}",
        finding.detail
    );
    for word in ["strip", "merge", "stray", "remove", "delete", "waste"] {
        assert!(
            !finding.detail.to_lowercase().contains(word),
            "{word}: {}",
            finding.detail
        );
    }
}

/// The shape of a real stock slice that used to fail: four parts, and the smallest one on its own head.
#[test]
fn a_small_part_on_its_own_head_passes_with_a_note() {
    let mut gcode = String::from(
        "; nozzle_diameter = 0.4,0.4,0.4,0.4\n\
         ; filament_type = PLA;PLA;PLA;PLA\n\
         ; layer_height = 0.2\n\
         G28\nM190 S60\nG90\nM83\n\
         M109 S215 T0\nM109 S215 T1\nM109 S215 T2\nM109 S215 T3\n",
    );
    for layer in 1..=27 {
        let z = f64::from(layer) * 0.2;
        gcode.push_str(&format!(";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.2\n"));
        // Three big parts, then the small one. Each head goes to the prime tower first.
        for (head, x, len) in [(0, 40, 40), (1, 100, 40), (2, 160, 40), (3, 220, 8)] {
            let hop = z + 2.0;
            gcode.push_str(&format!(
                "G1 Z{hop:.2} F600\nT{head}\nG1 X{} Y200 F6000\nG1 Z{z:.2} F600\n;TYPE:Prime tower\nG1 X{} E1 F1200\n\
                 G1 Z{hop:.2} F600\nG1 X{x} Y60 F6000\nG1 Z{z:.2} F600\n;TYPE:Outer wall\n",
                60 + head * 30,
                80 + head * 30
            ));
            let lines = if head == 3 { 1 } else { 5 };
            for row in 0..lines {
                let y = 60.0 + f64::from(row) * 0.42;
                gcode.push_str(&format!(
                    "G1 X{x} Y{y:.2} F6000\nG1 X{} E{:.3} F1200\n",
                    x + len,
                    f64::from(len) * 0.035
                ));
            }
        }
    }
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let r = verify_u1_gcode(&gcode, &policy);
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    let notes: Vec<_> = r
        .advisories
        .iter()
        .filter(|a| a.code == "PHANTOM_MULTI_EXTRUDER_VOLUME")
        .collect();
    assert_eq!(notes.len(), 1, "{:?}", r.advisories);
    assert!(
        notes[0].detail.starts_with("Head 4 prints only ")
            && notes[0].detail.contains("is picked up 27 times.")
            && notes[0]
                .detail
                .contains("If this small detail is meant to use Head 4, nothing needs changing."),
        "{}",
        notes[0].detail
    );
}

#[test]
fn p0_3_cold_core_swap_budget_and_unsupported_overhang_guards() {
    // 1. Cold-core intrusion at X=11 mm with Orca headers warns unless allow_full_bed=true
    let cold = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
; initial_layer_line_width = 0.72\n\
G28\nM190 S60\nG90\nM83\nT0\nM109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X11 Y15 Z0.28 F1200\nG1 X60 Y15 E3.0\n";
    let mut p = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
    let r_cold = verify_u1_gcode(cold, &p);
    assert!(
        r_cold.passed
            && r_cold
                .advisories
                .iter()
                .any(|a| a.code == "COLD_CORE_INTRUSION")
    );
    p.allow_full_bed = true;
    assert!(
        !verify_u1_gcode(cold, &p)
            .advisories
            .iter()
            .any(|a| a.code == "COLD_CORE_INTRUSION")
    );

    // 2. Unsupported overhang wall at Z=0.60 mm with enable_support=0 fails
    let mut ovh = String::from(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
         ; initial_layer_line_width = 0.72\n\
         ; enable_support = 0\n\
         ; layer_height = 0.20\n\
         G28\nM190 S60\nG90\nM83\nT0\nM109 S215 T0\n\
         ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X40 Y40 Z0.28 F1200\nG1 X80 Y40 E3.0\n\
         ;LAYER_CHANGE\n;TYPE:Overhang wall\nG1 X40 Y70 Z0.68 F1200\n",
    );
    for i in 0..4 {
        let y = 70.0 + (i as f64) * 2.0;
        ovh.push_str(&format!(
            "G1 X40 Y{y:.1} Z0.68 F3000\nG1 X90 Y{y:.1} E4.0 F1200\n"
        ));
    }
    let p_norm = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
    let r_ovh = verify_u1_gcode(&ovh, &p_norm);
    assert!(
        r_ovh
            .violation_counts_by_code
            .contains_key("UNSUPPORTED_OVERHANG_NO_SUPPORT"),
        "expected UNSUPPORTED_OVERHANG_NO_SUPPORT, got: {:?}",
        r_ovh.violation_counts_by_code
    );
}

#[test]
fn active_brim_warns_about_large_gap_without_elephant_foot_header() {
    let gcode = "; brim_type = outer_only\n; brim_width = 4\n; brim_object_gap = 0.20\n\
        G28\nM190 S60\nM83\nM109 S215\n;LAYER_CHANGE\nG1 X40 Y40 Z0.24 F1200\nG1 X100 E3";
    let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
    let report = verify_u1_gcode(gcode, &policy);
    assert!(
        report.passed
            && !report
                .advisories
                .iter()
                .any(|a| a.code == "ELEPHANT_FOOT_BRIM_DETACH")
    );
    for role in ["Brim", "Skirt"] {
        let with_brim = format!("{gcode}\n;TYPE:{role}\nG1 X150 E1");
        let r = verify_u1_gcode(&with_brim, &policy);
        assert!(
            r.passed
                && r.advisories
                    .iter()
                    .any(|a| a.code == "ELEPHANT_FOOT_BRIM_DETACH")
        );
    }
    assert!(verify_u1_gcode(&gcode.replace("0.20", "0.08"), &policy).passed);
    assert!(verify_u1_gcode(&gcode.replace("outer_only", "no_brim"), &policy).passed);
}

#[test]
fn ordinary_nozzle_and_filament_headers_guard_layer_one_without_config_block() {
    let gcode = "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\n\
        G28\nM190 S60\nM83\nM109 S215\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
        G1 X9.45 Y50 Z0.24 F1200\nG1 X60 E3";
    let mut policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
    let report = verify_u1_gcode(gcode, &policy);
    assert!(
        report.passed
            && report
                .advisories
                .iter()
                .any(|a| a.code == "COLD_CORE_INTRUSION")
    );
    policy.allow_full_bed = true;
    assert!(verify_u1_gcode(gcode, &policy).passed);
}

#[test]
fn tower_materials_core_exclusion_and_swap_advice() {
    let p = build_custom_policy(0.6, ["PLA", "PETG", "PLA", "PLA"], true).unwrap();
    let mut code = String::from(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\nG28\nM190 S60\nM83\nT0\nM109 T0 S215\nM109 T1 S240\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X40 Y40 Z0.24 F1200\nG1 X100 E2\n;TYPE:Prime tower\nG1 X15 Y220\nG1 X35 E1\nG1 Z1\nT1\n;TYPE:Prime tower\nG1 X15 E1\nG1 Z2\n",
    );
    let single = verify_u1_gcode(&code.replace("X15 E1", "X15"), &p);
    assert!(
        !single
            .advisories
            .iter()
            .any(|a| a.code == "PRIME_TOWER_MIXED_MATERIAL_RISK")
    );
    code.push_str(&"T0\nT1\n".repeat(32));
    let r = verify_u1_gcode(&code, &p);
    assert!(r.passed, "{:?}", r.violations);
    for code in ["EXCESSIVE_SWAP_BUDGET", "PRIME_TOWER_MIXED_MATERIAL_RISK"] {
        assert!(r.advisories.iter().any(|a| a.code == code), "{code}");
    }
    // Plain words, and no order to change a print that is meant to be like this.
    let swaps = r
        .advisories
        .iter()
        .find(|a| a.code == "EXCESSIVE_SWAP_BUDGET")
        .unwrap();
    assert_eq!(
        swaps.detail,
        "This print changes heads 65 times, more than the 60 Drawplate treats as usual. Each change adds time. If that is what you want, nothing needs changing. Pass --allow-high-swaps to silence this note."
    );
    assert!(!r.advisories.iter().any(|a| a.code == "COLD_CORE_INTRUSION"));
}

/// Many multi-head files have no prime tower, so the note must not say the changes cost tower plastic.
#[test]
fn many_head_changes_without_a_tower_never_mention_one() {
    let p = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let mut code = String::from(
        "; nozzle_diameter = 0.4,0.4,0.4,0.4\n; enable_prime_tower = 0\nG28\nM190 S60\nG90\nM83\nM109 S215 T0\nM109 S215 T1\n",
    );
    for layer in 1..=35 {
        let z = f64::from(layer) * 0.2;
        code.push_str(&format!(";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.2\n"));
        for (head, x) in [(0, 40), (1, 160)] {
            code.push_str(&format!(
                "G1 Z{:.2} F600\nT{head}\nG1 X{x} Y60 F6000\nG1 Z{z:.2} F600\n;TYPE:Outer wall\nG1 X{} E2.1 F1200\n",
                z + 2.0,
                x + 60,
            ));
        }
    }
    let r = verify_u1_gcode(&code, &p);
    assert!(r.passed, "{:?}", r.violations);
    assert!(r.toolchange_count > 60, "{}", r.toolchange_count);
    let features = r.feature_extrusion.as_ref().unwrap();
    assert!(features.heads.iter().all(|h| h.prime_tower_mm3 == 0.0));
    let note = r
        .advisories
        .iter()
        .find(|a| a.code == "EXCESSIVE_SWAP_BUDGET")
        .unwrap();
    assert!(
        !note.detail.to_lowercase().contains("tower"),
        "{}",
        note.detail
    );
}

#[test]
fn petg_model_with_pla_interface_passes_at_assembly_bed_target() {
    let mut doc = drawplate_contracts::DesignDoc::empty();
    doc.printer_profile.filament = drawplate_contracts::FilamentKind::PETG;
    let zones = drawplate_3mf::derive_ams_zones(&doc, true);
    let laws = drawplate_3mf::compute_u1_survival_laws(&doc, &zones, true);
    assert_eq!(laws.zero_scar_support_extruder, Some(4));
    let policy = build_custom_policy(0.4, ["PETG", "PETG", "TPU", "PLA"], true).unwrap();
    let verify = |bed: u16| {
        let code = format!(
            "G28\nM190 S{bed}\nM83\nT0\nM109 S245\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
             G1 X40 Y40 Z0.2 F1200\nG1 X100 E2\n;LAYER_CHANGE\nG1 Z2\n\
             T3\nM109 S215\nG1 Z0.4\n;TYPE:Support interface\nG1 X40 E2 F1200"
        );
        verify_u1_gcode(&code, &policy)
    };
    let report = verify(laws.reconciled_bed_temp_c);
    assert!(report.passed, "{:?}", report.violations);
    assert!(
        report
            .advisories
            .iter()
            .any(|a| a.code == "BED_ADHESION_RISK")
    );
    assert_eq!(
        report.bed_thermal_window.unwrap().commanded_layer1_bed_c,
        Some(65.0)
    );
    assert!(
        verify(68)
            .violations
            .iter()
            .any(|v| v.limit_c == Some(65.0))
    );
}

#[test]
fn explicit_zero_bed_is_an_adhesion_advisory() {
    let p = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
    for bed in ["M190 S0", ""] {
        let r = verify_u1_gcode(
            &format!(
                "G28\n{bed}\nM83\nM109 S215\n;LAYER_CHANGE\nG1 X40 Y40 Z0.24 F1200\nG1 X100 E2"
            ),
            &p,
        );
        assert!(r.passed);
        assert_eq!(
            r.advisories.iter().any(|a| a.code == "BED_ADHESION_RISK"),
            !bed.is_empty()
        );
        assert_eq!(
            r.bed_thermal_window.unwrap().commanded_layer1_bed_c,
            (!bed.is_empty()).then_some(0.0)
        );
    }
}

#[test]
fn support_settings_in_the_footer_guard_the_same_overhang_as_the_header() {
    let part = "; filament_type = PLA\n; nozzle_diameter = 0.4\nM83\nM109 S220\n\
        ;LAYER_CHANGE\nG1 X35 Y40 Z0.2 F1200\n;TYPE:External perimeter\nG1 X70 E1\n\
        ;LAYER_CHANGE\nG1 X35 Y90 Z0.4\n;TYPE:Overhang wall\nG1 X100 E2\n";
    let setting = "; enable_support = 0\n";
    let input = |prefix: &str, suffix: &str| format!("{prefix}{part}{suffix}");
    let rule = "UNSUPPORTED_OVERHANG_NO_SUPPORT";
    for file in [
        input(setting, "\n"),
        input("\n", setting),
        input(setting, "; ENABLE_SUPPORT = false\n"),
        input("\n", "; enable_support: false\n"),
    ] {
        let policy = auto_policy_from_gcode(&file);
        let report = verify_u1_gcode(&file, &policy);
        let preview = verify_and_extract_toolpath(&file, &policy);
        let (audit, _) = U1GcodeVerifyReport::verify_for_run_audit(&file, &policy);
        for r in [&report, &preview.meta.report, &audit] {
            assert_eq!(r.verdict, "FAIL");
            assert_eq!(r.violation_counts_by_code.get(rule), Some(&1));
        }
    }
    for suffix in ["", "; enable_support = 1\n", "; enable_support = true\n"] {
        let file = input("", suffix);
        let report = verify_u1_gcode(&file, &auto_policy_from_gcode(&file));
        assert!(!report.violation_counts_by_code.contains_key(rule));
    }
    for suffix in [
        "; enable_support = 1\n",
        "; enable_support = apples\n",
        "; enable_support =\n",
        "; enable_support = '0\"\n",
        "; enable_support = \"0\n",
    ] {
        let file = input(setting, suffix);
        let report = verify_u1_gcode(&file, &auto_policy_from_gcode(&file));
        assert_eq!(report.verdict, "INCOMPLETE");
        assert!(
            report
                .advisories
                .iter()
                .any(|v| v.code == "SUPPORT_SETTING_CONFLICT")
        );
        assert!(!report.violation_counts_by_code.contains_key(rule));
    }
}

/// Typed `PEBA` is the one PEBA preset Snapmaker publishes, so a stock slice of it gets that limit.
#[test]
fn a_typed_material_with_one_stock_preset_gets_that_presets_limit() {
    for (nz, stock, showcase, feed_at_stock) in [(0.4, 5.0, 4.5, 2_400), (0.6, 15.0, 5.5, 7_200)] {
        // A 20 mm line that takes 1 mm of filament flows at feed * 0.002 mm^3/s.
        let file = |preset: &str, feed: u32| {
            format!(
                "; nozzle_diameter = {nz}\n; filament_type = PEBA\n; filament_settings_id = \"{preset}\"\n{START}G1 X30 E1 F{feed}"
            )
        };
        let cap = |typed: &str, text: &str| {
            let policy = resolve_policy_for_gcode(text, None, Some(nz), Some([typed; 4])).unwrap();
            let report = verify_u1_gcode(text, &policy);
            (
                report.head_flow_caps_mm3_s[0],
                report
                    .violation_counts_by_code
                    .contains_key("VOLUMETRIC_OVERFLOW"),
            )
        };
        let preset = "Snapmaker PEBA 90A @U1 0.4 nozzle";
        assert_eq!(
            cap("PEBA", &file(preset, feed_at_stock)),
            (stock, false),
            "{nz}"
        );
        assert_eq!(
            cap("PEBA", &file(preset, feed_at_stock + 700)),
            (stock, true),
            "over the stock limit"
        );
        // A grade the person typed, a preset nobody publishes, and another soft material stay low.
        assert_eq!(cap("PEBA 95A", &file(preset, feed_at_stock)).0, showcase);
        assert_eq!(
            cap("PEBA", &file("My PEBA 90A tune", feed_at_stock)).0,
            showcase
        );
        assert!(cap("TPU", &file(preset, feed_at_stock)).0 < 4.3);
        // The file's own lower limit still counts.
        let slow = format!(
            "{}\n; filament_max_volumetric_speed = 2.75",
            file(preset, feed_at_stock)
        );
        assert_eq!(cap("PEBA", &slow), (2.75, true));
    }

    // ABS has one Snapmaker U1 preset too. A "Generic" one raises nothing.
    for (preset, cap) in [("Snapmaker ABS @U1", 15.0), ("Generic ABS @U1", 13.0)] {
        let text = format!(
            "; nozzle_diameter = 0.4\n; filament_type = ABS\n; filament_settings_id = \"{preset}\"\n{START}G1 X30 E1 F600"
        );
        let policy = resolve_policy_for_gcode(&text, None, Some(0.4), Some(["ABS"; 4])).unwrap();
        assert_eq!(
            verify_u1_gcode(&text, &policy).head_flow_caps_mm3_s[0],
            cap,
            "{preset}"
        );
    }
}

#[test]
fn offset_move_after_z_only_homing_catches_xy_sweep_and_pick_extruder_rejects_extruder_override() {
    let policy = U1GcodeVerifyPolicy::default();
    let base = "G28\nM190 S60\nG90\nM83\nT0\nM109 S215 T0\nG1 X50 Y50 Z0.2 F1800\nG1 X80 Y50 E1.2\nG1 Z10 F600\nG28 Z\n";
    let safe_z_offset = format!("{base}SET_GCODE_OFFSET Z=0.05 MOVE=1\n");
    let r_z = verify_u1_gcode(&safe_z_offset, &policy);
    assert!(
        r_z.passed,
        "pure vertical Z offset after G28 Z must not false-alarm: {:?}",
        r_z.violations
    );

    let bad_xy_offset = format!("{base}SET_GCODE_OFFSET X=10 MOVE=1\n");
    let r_xy = verify_u1_gcode(&bad_xy_offset, &policy);
    assert!(
        r_xy.violation_counts_by_code
            .contains_key("TRAVEL_THROUGH_DEPOSITED_PART"),
        "lateral XY offset sweep at unknown Z after G28 Z must fail: {:?}",
        r_xy.violations
    );

    for selector in ["EXTRUDER=extruder2", "TOOL=2"] {
        let bad_pick = format!(
            "G28\nM190 S60\nG90\nM83\nM109 S215 T0\nPICK_EXTRUDER {selector}\nG1 X50 Y50 Z0.2 F1800\nG1 X60 Y50 E0.5\n"
        );
        let r_pick = verify_u1_gcode(&bad_pick, &policy);
        assert!(
            r_pick
                .violation_counts_by_code
                .contains_key("INVALID_TOOL_INDEX"),
            "{selector} must be rejected on PICK_EXTRUDER: {:?}",
            r_pick.violations
        );
    }
}
