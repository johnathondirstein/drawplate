//! A file must hold everything it declares, and the report must say where its inputs came from.
use super::super::*;
use crate::profiles::{auto_policy_from_gcode, build_custom_policy, resolve_policy_for_plate};
use drawplate_3mf::sliced::PlateInfo;

const MARKER: &str = ";LAYER_CHANGE\n";
/// One clean PLA line on layer 1, with no headers at all.
const BODY: &str = "G90\nM83\nG28\nM190 S60\nT0\nM109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
    G1 X50 Y50 Z0.2 F6000\nG1 X100 E2 F1200\n";

/// Laid out like a Snapmaker Orca export: header block, executable block, config block.
fn orca_export(layers: usize) -> String {
    let mut out = format!(
        "; HEADER_BLOCK_START\n; total layer number: {layers}\n; HEADER_BLOCK_END\n\
         ; EXECUTABLE_BLOCK_START\nG90\nM83\nG28\nM190 S60\nT0\nM109 S215 T0\n"
    );
    for n in 1..=layers {
        let z = 0.2 * n as f64;
        let (start, end) = if n % 2 == 1 { (50, 100) } else { (100, 50) };
        out += &format!(
            "{MARKER};Z:{z:.2}\n;HEIGHT:0.2\n\
             SET_PRINT_STATS_INFO TOTAL_LAYER={layers} CURRENT_LAYER={n}\n;TYPE:Outer wall\n\
             G1 X{start} Y50 Z{z:.2} F6000\nG1 X{end} E2 F1200\n"
        );
    }
    out + &format!(
        "; EXECUTABLE_BLOCK_END\n; total layers count = {layers}\n; CONFIG_BLOCK_START\n\
         ; before_layer_change_gcode = ;BEFORE_LAYER_CHANGE\\n;[layer_z]\\nG92 E0\n\
         ; layer_change_gcode = ;LAYER_CHANGE\\n;Z:[layer_z]\n; layer_height = 0.2\n\
         ; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\n\
         ; CONFIG_BLOCK_END\n"
    )
}

fn policies(gcode: &str) -> [U1GcodeVerifyPolicy; 2] {
    [
        auto_policy_from_gcode(gcode),
        build_custom_policy(0.4, ["PLA"; 4], true).unwrap(),
    ]
}

/// P0-01: config keys that mention a layer change are settings, not layers.
#[test]
fn intact_export_reports_exactly_its_declared_layers() {
    let gcode = orca_export(120);
    for policy in policies(&gcode) {
        let r = verify_u1_gcode(&gcode, &policy);
        assert_eq!(r.layer_count, 120);
        assert_eq!(r.declared_layer_count, Some(120));
        assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    }
    for (line, is_marker) in [
        (";LAYER_CHANGE", true),
        ("; LAYER_CHANGE  ", true),
        (";CHANGE_LAYER 3", true),
        ("; layer_change_gcode = ;LAYER_CHANGE", false),
        (";LAYER_CHANGE_GCODE", false),
        ("; layer_change = 1", false),
        (";BEFORE_LAYER_CHANGE", false),
    ] {
        let r = verify_u1_gcode(&format!("{BODY}{line}\n"), &U1GcodeVerifyPolicy::default());
        assert_eq!(r.layer_count, 1 + usize::from(is_marker), "{line}");
    }
}

/// P0-01: confirming the nozzle and materials by hand cannot excuse missing layers.
#[test]
fn truncated_and_gapped_exports_fail_under_every_override() {
    let gcode = orca_export(120);
    let parts: Vec<&str> = gcode.split(MARKER).collect();
    assert_eq!(parts.len(), 121);
    let codes = |gcode: &str| {
        policies(gcode).map(|policy| {
            let r = verify_u1_gcode(gcode, &policy);
            assert_eq!(r.verdict, "FAIL");
            assert!(!r.passed);
            r.violation_counts_by_code
        })
    };

    for found in codes(&parts[..2].join(MARKER)) {
        assert!(found.contains_key("PROGRAM_TRUNCATED"), "{found:?}");
        assert!(found.contains_key("LAYER_COUNT_MISMATCH"), "{found:?}");
    }

    // Layer 2 is gone, but the footer and the end marker are still there.
    let gapped = [&parts[..2], &parts[3..]].concat().join(MARKER);
    assert!(gapped.contains("; EXECUTABLE_BLOCK_END"));
    for found in codes(&gapped) {
        for code in [
            "PROGRAM_TRUNCATED",
            "LAYER_COUNT_MISMATCH",
            "LAYER_SEQUENCE_GAP",
        ] {
            assert!(found.contains_key(code), "{code}: {found:?}");
        }
    }

    // Even with every total corrected to 119, the step in Z gives the gap away.
    let relabeled: String = gapped
        .replace("total layer number: 120", "total layer number: 119")
        .replace("total layers count = 120", "total layers count = 119")
        .lines()
        .filter(|line| !line.starts_with("SET_PRINT_STATS_INFO"))
        .map(|line| format!("{line}\n"))
        .collect();
    for found in codes(&relabeled) {
        assert!(found.contains_key("LAYER_SEQUENCE_GAP"), "{found:?}");
        assert!(!found.contains_key("LAYER_COUNT_MISMATCH"), "{found:?}");
    }

    // A one-layer export that stops before its end marker is also cut short.
    let unfinished = orca_export(1);
    let unfinished = unfinished.split("; EXECUTABLE_BLOCK_END").next().unwrap();
    for found in codes(unfinished) {
        assert_eq!(found.keys().collect::<Vec<_>>(), ["PROGRAM_TRUNCATED"]);
    }
}

#[test]
fn short_program_without_a_declared_total_still_passes() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let r = verify_u1_gcode(BODY, &policy);
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    assert_eq!((r.layer_count, r.declared_layer_count), (1, None));
}

/// P0-01: the report says what the file declared, what was applied, and what is hidden.
#[test]
fn report_discloses_overrides_and_hidden_details() {
    let gcode =
        format!("; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\n{BODY}");
    let from_file = verify_u1_gcode(&gcode, &auto_policy_from_gcode(&gcode));
    let custom = build_custom_policy(0.6, ["PETG"; 4], true).unwrap();
    let by_hand = verify_u1_gcode(&gcode, &custom);
    let (file, hand) = (
        serde_json::to_value(&from_file).unwrap(),
        serde_json::to_value(&by_hand).unwrap(),
    );
    assert_eq!(file["overrideActive"], false);
    assert_eq!(file["nozzleSource"], "headers");
    assert_eq!(hand["overrideActive"], true);
    assert_eq!(hand["nozzleSource"], "override");
    for report in [&file, &hand] {
        assert_eq!(report["fileDeclaredPolymers"][0], "PLA");
        assert_eq!(report["fileDeclaredNozzleMm"][0], 0.4);
        assert_eq!(report["detailsTruncated"], false);
    }
    for (report, polymer, nozzle_mm) in [(&file, "PLA", 0.4), (&hand, "PETG", 0.6)] {
        assert_eq!(report["appliedPolymers"][0], polymer);
        assert_eq!(report["appliedNozzleMm"][0], nozzle_mm);
    }

    let spikes = format!(
        "{BODY}{}",
        "G1 X50 E2 F30000\nG1 X100 E2 F30000\n".repeat(10)
    );
    let r = verify_u1_gcode(
        &spikes,
        &build_custom_policy(0.4, ["PLA"; 4], true).unwrap(),
    );
    assert_eq!(r.violation_counts_by_code["VOLUMETRIC_OVERFLOW"], 20);
    assert_eq!(r.details_total, r.total_violation_count);
    assert_eq!(r.details_shown, r.violations.len());
    assert!(r.details_truncated && r.details_shown < r.details_total);
}

/// S-04: after a layer-2 marker, nothing changes what layer 1 was printed at.
#[test]
fn layer_one_bed_temperature_is_fixed_once_layer_two_starts() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let layer1_bed = |gcode: &str| {
        verify_u1_gcode(gcode, &policy)
            .bed_thermal_window
            .unwrap()
            .commanded_layer1_bed_c
    };
    for command in ["M140 S55", "M190 S55"] {
        let later =
            format!("{BODY};LAYER_CHANGE\n;TYPE:Outer wall\n{command}\nG1 Z0.4\nG1 X50 E2\n");
        assert_eq!(layer1_bed(&later), Some(60.0), "{command}");
        // Without layer markers, a move this low is still the first layer.
        assert_eq!(
            layer1_bed(&later.replace(MARKER, "")),
            Some(55.0),
            "{command}"
        );
    }
}

/// S-05: a familiar prefix does not make a macro known.
#[test]
fn only_exact_macro_names_are_known() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    for name in [
        "BED_MESH_FAKE",
        "SET_LED_FAKE",
        "TIMELAPSE_FAKE",
        "SET_PURIFIER_FAKE",
        "DEFECT_DETECT_FAKE",
        "EXCLUDE_OBJECT_FAKE",
        "SET_PRINT_STATS_FAKE",
        "SET_FAN_SPEED_FAKE",
        "SET_GCODE_VARIABLE_FAKE",
        "SET_VELOCITY_LIMIT_FAKE",
        "ROUGHLY_CLEAN_NOZZLE_FAKE",
        "SM_PRINT_FAKE",
        "SENSORLESS_HOME_FAKE",
        "DEFECT_DETECTION_FAKE",
    ] {
        let r = verify_u1_gcode(&format!("{BODY}{name}\n"), &policy);
        assert_eq!(r.verdict, "INCOMPLETE", "{name}: {:?}", r.violations);
        assert_eq!(r.unknown_macros_seen, [name]);
    }
    let start = "PRINT_START\nBED_MESH_CALIBRATE\nBED_MESH_PROFILE LOAD=default\n\
        DEFECT_DETECTION_START\nDEFECT_DETECT_NOODLE_FIRST\nDEFECT_DETECTION_DETECT_BED\n\
        SM_PRINT_CHECK_SWITCH_EXTRUDER EXTRUDER=0\nSM_PRINT_AUTO_FEED EXTRUDER=0\n\
        SET_PURIFIER_MODE MODE=1\nTIMELAPSE_START TYPE=0\nSET_LED LED=cavity WHITE=1\n\
        SET_VELOCITY_LIMIT ACCEL=5000\nSET_FAN_SPEED FAN=cavity SPEED=0.5\nROUGHLY_CLEAN_NOZZLE\n";
    let gcode = BODY.replace("T0\nM109", &format!("{start}T0\nM109"))
        + "SET_PRINT_STATS_INFO TOTAL_LAYER=1 CURRENT_LAYER=1\nTIMELAPSE_TAKE_FRAME\n\
           EXCLUDE_OBJECT_END NAME=a\nG1 Z10\nPARK_EXTRUDER\nTIMELAPSE_STOP\nPRINT_END\n";
    let r = verify_u1_gcode(&gcode, &policy);
    assert_eq!(r.unknown_macros_seen, Vec::<String>::new());
    assert!(!r.incomplete_coverage);

    // The commands reported from Snapmaker Orca 2.4.3's stock start and end G-code.
    let gcode = BODY.replace("T0\nM109 S215 T0\n", "PRINT_START\nTIMELAPSE_START TYPE=0\nDEFECT_DETECTION_START\n\
        SET_PRINT_STATS_INFO TOTAL_LAYER=1\nSET_PURIFIER_MODE MODE=1\nDEFECT_DETECT_NOODLE_FIRST\n\
        DEFECT_DETECTION_DETECT_BED\nSET_LED LED=cavity WHITE=1\nBED_MESH_CALIBRATE\n\
        BED_MESH_PROFILE LOAD=default\nSM_PRINT_CHECK_SWITCH_EXTRUDER EXTRUDER=0\n\
        SM_PRINT_EXTRUDER_PREHEAT EXTRUDER=0 TEMP=215\nSM_PRINT_AUTO_FEED EXTRUDER=0\nT0\nM109 S215 T0\n\
        SM_PRINT_FLOW_CALIBRATE EXTRUDER=0\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=0\n")
        + "G1 Z10\nPARK_EXTRUDER\nTIMELAPSE_STOP\nPRINT_END\nDEFECT_DETECTION_END\n\
           MOVE_TO_XY_IDLE_POSITION\nSENSORLESS_HOME_Z\nTIMELAPSE_RENDER\nTURN_OFF_HEATERS\n";
    let r = verify_u1_gcode(&gcode, &policy);
    assert_eq!(r.unknown_macros_seen, Vec::<String>::new());
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
}

/// Two public slices carry `DELAY_OFF=0` alone on a line, split from `SET_PURIFIER_MODE`.
#[test]
fn a_setting_split_from_its_command_is_a_note_and_an_unknown_command_is_not() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let check = |line: &str| {
        verify_u1_gcode(
            &BODY.replace(
                "T0\nM109",
                &format!("SET_PURIFIER_MODE MODE=1 FAN_SPEED=0.6\n{line}\nT0\nM109"),
            ),
            &policy,
        )
    };
    for line in [
        "        DELAY_OFF=0\t\t",
        "delay_off=0 ; split",
        "ALARM_TEMP=45",
    ] {
        let r = check(line);
        assert_eq!(
            (r.verdict.as_str(), r.unknown_macros_seen.len()),
            ("PASS", 0),
            "{line}: {:?}",
            r.violations
        );
        let note = r
            .advisories
            .iter()
            .find(|a| a.code == "STRAY_SETTING_LINE")
            .unwrap();
        assert!(
            note.detail.contains(line.split(';').next().unwrap().trim()),
            "{}",
            note.detail
        );
    }
    // The printer reads each of these as a command, or may have one of that name.
    for line in [
        "DELAY_OFF",
        "DELAY_OFF 0",
        "MY_MACRO DELAY_OFF=0",
        "DELAY_OFF=0 MODE=1",
        "N=G28",
        "T1_X=0",
        "M84X=1",
        "X=0",
    ] {
        let r = check(line);
        assert_eq!(
            r.advisory_counts_by_code.get("STRAY_SETTING_LINE"),
            None,
            "{line}"
        );
    }
    for line in [
        "DELAY_OFF",
        "MY_MACRO DELAY_OFF=0",
        "DELAY_OFF=0 MODE=1",
        "T1_X=0",
    ] {
        assert_ne!(check(line).verdict, "PASS", "{line}");
    }
}

/// B-01: stock Orca 2.4.3 cleans with a discard at the start and checks for defects on every layer.
#[test]
fn stock_orca_243_clean_and_per_layer_defect_macros_are_known() {
    let gcode = orca_export(3)
        .replace("T0\nM109", "ROUGHLY_CLEAN_NOZZLE_WITH_DISCARD\nT0\nM109")
        .replace(MARKER, &format!("DEFECT_DETECTION_DETECT\n{MARKER}"));
    assert_eq!(gcode.matches("DEFECT_DETECTION_DETECT\n").count(), 3);
    for policy in policies(&gcode) {
        let r = verify_u1_gcode(&gcode, &policy);
        assert_eq!(r.unknown_macros_seen, Vec::<String>::new());
        assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
        for fake in [
            "DEFECT_DETECTION_DETECT_FAKE",
            "ROUGHLY_CLEAN_NOZZLE_WITH_DISCARD_FAKE",
        ] {
            let r = verify_u1_gcode(&format!("{gcode}{fake}\n"), &policy);
            assert_eq!(
                (r.verdict.as_str(), r.unknown_macros_seen),
                ("INCOMPLETE", vec![fake.to_owned()])
            );
        }
    }
}

/// B-02: homing Z by macro forgets the height exactly as `G28 Z` does.
#[test]
fn sensorless_home_z_forgets_z_like_g28_z() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let check = |home: &str, then: &str| {
        verify_u1_gcode(&format!("{BODY}G1 Z20\n{home}\n{then}\n"), &policy)
    };
    for (then, code) in [
        ("G1 X50", "TRAVEL_THROUGH_DEPOSITED_PART"),
        ("G1 X50 E2 F1200", "UNKNOWN_ORIGIN_MOTION"),
        ("G91\nG1 Z1", "UNKNOWN_ORIGIN_MOTION"),
        ("MOVE_TO_XY_IDLE_POSITION", "TRAVEL_THROUGH_DEPOSITED_PART"),
        ("PARK_EXTRUDER", "TRAVEL_THROUGH_DEPOSITED_PART"),
    ] {
        let homed = check("SENSORLESS_HOME_Z", then);
        assert_eq!(homed.verdict, "FAIL", "{then}");
        assert!(
            homed.violation_counts_by_code.contains_key(code),
            "{then}: {:?}",
            homed.violations
        );
        assert_eq!(
            homed.violation_counts_by_code,
            check("G28 Z", then).violation_counts_by_code,
            "{then}"
        );
        assert_eq!(homed.unknown_macros_seen, Vec::<String>::new());
    }
    // Without the macro the height is still known, and an absolute Z move makes it known again.
    assert_eq!(check("G4 P0", "G1 X50").verdict, "PASS");
    for home in ["SENSORLESS_HOME_Z", "G28 Z"] {
        let r = check(home, "G1 Z20\nG1 X50");
        assert_eq!(r.verdict, "PASS", "{home}: {:?}", r.violations);
    }
}

/// A-03: a stationary remainder counted at the end of the file follows the same display rule.
#[test]
fn stationary_flow_flushed_at_the_end_never_shows_more_than_its_cap() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let cap = policy.heads[0].qualified_flow_mm3_s;
    for (over, overflows) in [(FLOW_EPSILON_MM3_S / 2.0, false), (0.5, true)] {
        // 0.0005 mm stays below the 0.001 mm that would count it before the end.
        let feed = (cap + over) / FILAMENT_175_AREA_MM2 * 60.0;
        let r = verify_u1_gcode(&format!("{BODY}G1 E0.0005 F{feed:.6}\n"), &policy);
        let head = &r.heads[0];
        assert!(
            head.peak_stationary_flow_mm3_s > cap * 0.99,
            "the remainder must be counted"
        );
        assert_eq!(
            head.peak_stationary_flow_mm3_s > cap,
            overflows,
            "{}",
            head.peak_stationary_flow_mm3_s
        );
        assert_eq!(
            head.peak_flow_mm3_s > cap,
            overflows,
            "{}",
            head.peak_flow_mm3_s
        );
        assert_eq!(
            r.violation_counts_by_code
                .contains_key("VOLUMETRIC_OVERFLOW"),
            overflows,
            "{:?}",
            r.violations
        );
    }
}

/// CG-04: a move that passes on rounding shows at most its cap. Only a real overflow shows more.
#[test]
fn preview_ratio_exceeds_one_only_when_an_overflow_is_reported() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let cap = policy.heads[0].qualified_flow_mm3_s;
    // A 0.1 mm move whose E rounds up to 0.1% over the cap, then a long one 1% over it, which is
    // allowed but noted, then one 4% over it.
    let e = |mm: f64, over: f64| cap * over * (mm / 50.0) / FILAMENT_175_AREA_MM2;
    let rounded = format!("{BODY}G1 X100.1 E{:.5} F3000\n", e(0.1, 1.001));
    let near = format!("{rounded}G1 X50 E{:.5}\n", e(50.1, 1.01));
    let real = format!("{near}G1 X100 E{:.5}\n", e(50.0, 1.04));
    for (gcode, overflows, noted) in [(&rounded, 0, 0), (&near, 0, 1), (&real, 1, 1)] {
        let data = verify_and_extract_toolpath(gcode, &policy);
        let report = &data.meta.report;
        let count = report
            .violation_counts_by_code
            .get("VOLUMETRIC_OVERFLOW")
            .copied()
            .unwrap_or(0);
        assert_eq!(count, overflows, "{:?}", report.violations);
        assert_eq!(
            report
                .advisory_counts_by_code
                .get("FLOW_AT_LIMIT")
                .copied()
                .unwrap_or(0),
            noted
        );
        let high = data
            .segments
            .iter()
            .skip(5)
            .step_by(7)
            .filter(|&&ratio| ratio > 1.0)
            .count();
        assert_eq!(high, overflows);
        let head = &report.heads[0];
        assert_eq!(
            head.peak_flow_mm3_s > cap,
            overflows > 0,
            "{}",
            head.peak_flow_mm3_s
        );
        assert_eq!(head.peak_moving_flow_mm3_s > cap, overflows > 0);
        assert!(
            head.peak_flow_mm3_s > cap * 0.95,
            "the short move must reach the cap"
        );
    }
}

/// Carbon #10: neither encoding may be read as one long comment or as unnamed binary data.
#[test]
fn utf16_and_bare_cr_files_are_invalid_with_their_own_reason() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    for (bom, units) in [
        (
            [0xff, 0xfe],
            BODY.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>(),
        ),
        (
            [0xfe, 0xff],
            BODY.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        ),
    ] {
        let r = verify_u1_gcode_bytes(&[&bom[..], &units].concat(), &policy);
        assert_eq!(r.verdict, "INVALID");
        assert!(
            r.violations[0].detail.contains("UTF-16"),
            "{}",
            r.violations[0].detail
        );
    }
    // B-03: one CR on its own is enough, wherever it is and whatever the other lines end with.
    let bare_cr = format!("; note\n{BODY}").replace('\n', "\r");
    let smuggled = format!("{BODY}; safe\rM104 S500\n");
    let in_crlf = smuggled.replace('\n', "\r\n");
    for bad in [
        &bare_cr,
        &smuggled,
        &in_crlf,
        "; safe\rM104 S500\n",
        "G1 X10\r",
        "G28\nG1 X10\r",
        "G28\r\r\n",
        "\r",
    ] {
        let r = verify_u1_gcode_bytes(bad.as_bytes(), &policy);
        assert_eq!(
            (r.verdict.as_str(), r.violations[0].code.as_str()),
            ("INVALID", "UNSUPPORTED_LINE_ENDINGS"),
            "{bad:?}"
        );
        let preview = verify_and_extract_toolpath_bytes(bad.as_bytes(), &policy);
        assert_eq!(preview.meta.report.verdict, "INVALID", "{bad:?}");
    }
    for good in [
        BODY.to_owned(),
        BODY.replace('\n', "\r\n"),
        format!("\u{feff}{BODY}"),
    ] {
        assert_eq!(
            verify_u1_gcode_bytes(good.as_bytes(), &policy).verdict,
            "PASS"
        );
    }
}

/// Carbon #7: by-object printing starts each object at the bed again. That is not a gap.
#[test]
fn sequential_objects_restart_z_without_a_layer_gap() {
    let policy = build_custom_policy(0.4, ["PLA"; 4], true).unwrap();
    let export = |skip: Option<(usize, usize)>, restart_index: bool| {
        let total = 8 - usize::from(skip.is_some());
        let mut out =
            format!("; total layer number: {total}\nG90\nM83\nG28\nM190 S60\nT0\nM109 S215 T0\n");
        let mut index = 0;
        for object in 0..2 {
            if restart_index {
                index = 0;
            }
            out += &format!("G1 Z5 F6000\nEXCLUDE_OBJECT_START NAME=part_{object}\n");
            for layer in 1..=4 {
                if skip == Some((object, layer)) {
                    continue;
                }
                index += 1;
                let (z, y) = (0.2 * layer as f64, 50 + 100 * object);
                out += &format!(
                    "{MARKER};Z:{z:.2}\n;HEIGHT:0.2\nSET_PRINT_STATS_INFO CURRENT_LAYER={index}\n;TYPE:Outer wall\n\
                     G1 X50 Y{y} F6000\nG1 Z{z:.2}\nG1 X100 E2 F1200\nG1 Z5 F6000\n"
                );
            }
            out += &format!("EXCLUDE_OBJECT_END NAME=part_{object}\n");
        }
        out
    };
    for restart_index in [false, true] {
        let r = verify_u1_gcode(&export(None, restart_index), &policy);
        assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
        assert_eq!(r.layer_count, 8);
        // A layer missing inside either object is still found.
        for object in 0..2 {
            let r = verify_u1_gcode(&export(Some((object, 2)), restart_index), &policy);
            assert_eq!(
                r.violation_counts_by_code,
                [("LAYER_SEQUENCE_GAP".into(), 1)].into(),
                "object {object}"
            );
        }
    }
}

#[test]
fn explicit_foreign_targets_block_even_when_the_owner_supplies_u1_materials() {
    let verify = |target: &str| {
        let gcode = format!("; nozzle_diameter = 0.4\n; filament_type = PLA\n{BODY}{target}\n");
        policies(&gcode).map(|policy| verify_u1_gcode(&gcode, &policy))
    };
    for target in [
        "",
        "; printer_model = ",
        "; printer_model = Unknown",
        "; printer_settings_id = My production profile",
        "; printer_model = Snapmaker U1",
        "; printer_settings_id = My U1 (0.4 nozzle)",
        "; printer_model = \"snapmaker_u1\"",
        "; printer_settings_id = Snapmaker U1 (0.6 nozzle)",
    ] {
        for r in verify(target) {
            assert_eq!(r.verdict, "PASS", "{target}: {:?}", r.violations);
        }
    }
    for target in [
        "; printer_model = Bambu Lab P1S",
        "; printer_settings_id = Original Prusa MK4 0.4 nozzle",
        "; printer_model = Bambu Lab P1S (U1 project)",
        "; printer_settings_id = Snapmaker J1s",
        "; printer_model = Snapmaker U10",
        "; PRINTER_SETTINGS_ID: Snapmaker U10 (0.4 nozzle)",
        "; printer_model = Snapmaker U1\n; printer_model = Bambu Lab P1S",
        "; printer_model = Snapmaker J1\n; printer_settings_id = Snapmaker U1 (0.4 nozzle)",
        "; printer_model = Bambu Lab P1S\n; printer_settings_id = Bambu Lab P1S",
    ] {
        for r in verify(target) {
            assert_eq!(r.verdict, "FAIL", "{target}");
            assert_eq!(
                r.violation_counts_by_code.get("TARGET_PRINTER_MISMATCH"),
                Some(&1),
                "{target}"
            );
        }
    }
}

/// Same precedence as `drawplate_3mf::sliced::inspect`: a preset only stands in for a missing model.
#[test]
fn printer_model_outranks_the_preset_name_in_either_header_order() {
    let mismatches = |headers: [&str; 2]| {
        let [a, b] = headers;
        [
            format!("{a}\n{b}\n{BODY}"),
            format!("{b}\n{a}\n{BODY}"),
            format!("{a}\n{BODY}{b}\n"),
            format!("{b}\n{BODY}{a}\n"),
        ]
        .map(|body| {
            let gcode = format!("; nozzle_diameter = 0.4\n; filament_type = PLA\n{body}");
            let r = verify_u1_gcode(&gcode, &auto_policy_from_gcode(&gcode));
            let count = r
                .violation_counts_by_code
                .get("TARGET_PRINTER_MISMATCH")
                .copied()
                .unwrap_or(0);
            assert_eq!(
                r.verdict,
                if count == 0 { "PASS" } else { "FAIL" },
                "{headers:?}: {:?}",
                r.violations
            );
            count
        })
    };
    const U1: &str = "; printer_model = Snapmaker U1";
    const X1C: &str = "; printer_model = Bambu Lab X1 Carbon";
    for preset in [
        "; printer_settings_id = \"A1 quality U1 0.4\"",
        "; printer_settings_id = \"Bambu speed U1 0.4\"",
        "; printer_settings_id = Bambu Lab P1S 0.4 nozzle",
    ] {
        assert_eq!(mismatches([U1, preset]), [0; 4], "{preset}");
        // With no usable model, the preset is the only evidence.
        for model in ["", "; printer_model = ", "; printer_model = Unknown"] {
            assert_eq!(mismatches([model, preset]), [1; 4], "{model} {preset}");
        }
    }
    for other in [
        "; printer_settings_id = Snapmaker U1 (0.4 nozzle)",
        "; printer_settings_id = Bambu Lab X1 Carbon",
        U1,
    ] {
        assert_eq!(mismatches([X1C, other]), [1; 4], "{other}");
    }
}

/// The app shows the first violation as the headline, so a late decision must keep its place.
#[test]
fn a_foreign_printer_header_still_leads_the_violations_that_follow_it() {
    let gcode = format!(
        "; printer_model = Bambu Lab X1 Carbon\n; nozzle_diameter = 0.4\n; filament_type = PLA\n; total layer number: 999\n{BODY}M104 S900\n"
    );
    let r = verify_u1_gcode(&gcode, &auto_policy_from_gcode(&gcode));
    let found: Vec<_> = r
        .violations
        .iter()
        .map(|v| (v.line, v.code.as_str()))
        .collect();
    assert_eq!(found[0], (1, "TARGET_PRINTER_MISMATCH"), "{found:?}");
    assert!(
        found
            .iter()
            .any(|&(line, code)| line > 1 && code == "EXCESSIVE_TEMPERATURE"),
        "{found:?}"
    );
}

#[test]
fn only_conflicts_on_printing_heads_require_material_confirmation() {
    let check = |headers: &str| {
        let gcode = format!("; nozzle_diameter = 0.4\n{headers}\n{BODY}");
        verify_u1_gcode(&gcode, &auto_policy_from_gcode(&gcode))
    };
    for headers in [
        "; filament_type = PLA;PETG\n; filament_settings_id = Generic PLA;Generic TPU",
        "; filament_type = PLA;PETG\n; filament_type = PLA;TPU",
        "; filament_type = PLA\n; filament_type = pla",
        "; filament_type = PLA\n; filament_settings_id = Support for PETG",
        "; filament_type = PLA\n; filament_settings_id = My favorite spool",
    ] {
        let r = check(headers);
        assert_eq!(r.verdict, "PASS", "{headers}: {:?}", r.advisories);
        assert!(
            !r.advisories
                .iter()
                .any(|a| a.code == "MATERIAL_HEADER_CONFLICT")
        );
    }
    for headers in [
        "; filament_type = PLA\n; filament_settings_id = Generic TPU",
        "; filament_type = PLA\n; filament_type = PETG",
        "; filament_type = PLA\n; filament_settings_id = Generic PLA\n; filament_settings_id = Generic TPU",
        "; filament_settings_id = Generic PLA\n; filament_settings_id = Generic TPU",
    ] {
        let r = check(headers);
        assert_eq!(r.verdict, "INCOMPLETE", "{headers}");
        assert!(r.incomplete_coverage);
        assert!(
            r.advisories
                .iter()
                .any(|a| a.code == "MATERIAL_HEADER_CONFLICT" && a.detail.contains("Head 1"))
        );
    }
}

#[test]
fn confirming_material_reruns_the_limits_and_preserves_the_file_declaration() {
    let gcode = format!(
        "; nozzle_diameter = 0.6\n; filament_type = PLA\n; filament_settings_id = Generic TPU @Snapmaker U1\n{}",
        BODY.replace("F1200", "F3600")
    );
    let check = |preset, nozzle, polymers| {
        let p = resolve_policy_for_plate(&gcode, preset, nozzle, polymers, None).unwrap();
        verify_u1_gcode(&gcode, &p)
    };
    for held in [
        check(None, None, None),
        check(None, Some(0.6), None),
        check(Some("u1-0.6-hardened"), None, None),
    ] {
        assert_eq!(held.verdict, "INCOMPLETE");
    }
    for (chosen, verdict) in [("PLA", "PASS"), ("TPU", "FAIL")] {
        let r = check(None, Some(0.6), Some([chosen; 4]));
        assert_eq!(r.verdict, verdict, "{:?}", r.violations);
        assert!(r.override_active);
        assert_eq!(r.file_declared_polymers, ["PLA"]);
        assert_eq!(r.applied_polymers[0], chosen);
        assert!(
            r.advisories
                .iter()
                .any(|a| a.code == "MATERIAL_OVERRIDE" && a.detail.contains(chosen))
        );
        assert!(
            !r.advisories
                .iter()
                .any(|a| a.code == "MATERIAL_HEADER_CONFLICT")
        );
        assert_eq!(
            r.violation_counts_by_code
                .contains_key("VOLUMETRIC_OVERFLOW"),
            chosen == "TPU"
        );
    }
}

/// S-06: a material name that disagrees with its preset is reported, never silently chosen.
#[test]
fn material_header_conflicts_and_recognized_presets_are_reported() {
    let check = |headers: &str| {
        let gcode = format!("; nozzle_diameter = 0.4\n{headers}{BODY}");
        verify_u1_gcode(&gcode, &auto_policy_from_gcode(&gcode))
    };
    let conflicts = |r: &U1GcodeVerifyReport| {
        r.advisories
            .iter()
            .filter(|a| a.code == "MATERIAL_HEADER_CONFLICT")
            .count()
    };
    for (headers, expected) in [
        (
            "; filament_type = PLA\n; filament_settings_id = Snapmaker PLA Matte @Snapmaker U1\n",
            0,
        ),
        (
            "; filament_type = PLA\n; filament_settings_id = my favorite spool\n",
            0,
        ),
        ("; filament_type = PLA\n; filament_type = PLA\n", 0),
        (
            "; filament_type = PETG\n; filament_settings_id = Snapmaker PLA Matte @Snapmaker U1\n",
            1,
        ),
        ("; filament_type = PLA\n; filament_type = PETG\n", 1),
    ] {
        let r = check(headers);
        assert_eq!(conflicts(&r), expected, "{headers}: {:?}", r.advisories);
    }

    for (preset, cap) in [
        ("TPU 90A", Some(3.2)),
        ("Snapmaker TPU 90A @Snapmaker U1", Some(3.2)),
        ("Generic TPU", Some(3.2)),
        ("TPU 85A", Some(3.2)),
        ("TPU 80A", Some(3.2)),
        ("TPU 95A", None),
        ("Snapmaker TPU 95A HF @Snapmaker U1", Some(9.0)),
        ("my TPU HF tune", None),
        ("TPU 95A HF Pro Max", None),
    ] {
        let r = check(&format!(
            "; filament_type = TPU\n; filament_settings_id = {preset}\n"
        ));
        assert_eq!(
            r.recognized_presets[0].as_deref(),
            cap.map(|_| preset),
            "{preset}"
        );
        let generic =
            build_custom_policy(0.4, ["TPU"; 4], true).unwrap().heads[0].qualified_flow_mm3_s;
        assert_eq!(
            r.head_flow_caps_mm3_s[0],
            cap.unwrap_or(generic),
            "{preset}"
        );
    }
}

/// S-07: the preview never exceeds its cap, and says exactly how much it left out.
#[test]
fn preview_cap_holds_when_most_moves_are_violations() {
    let policy = U1GcodeVerifyPolicy::default();
    let preview = |moves: usize, layers: usize, is_violation: fn(usize) -> bool| {
        let mut recorder = toolpath::ToolpathRecorder::new();
        for i in 0..moves {
            let layer = i * layers / moves + 1;
            let flag = if is_violation(i) { 2.0 } else { 0.0 };
            recorder.record_segment(
                layer,
                0.2 * layer as f64,
                [0.0, 0.0, 10.0, 0.0, 0.0, 1.0, flag],
                toolpath::Drawn::Part,
            );
        }
        let data = recorder.finish(verify_u1_gcode("G28\n", &policy));
        assert_eq!(data.meta.total_segments, moves);
        assert_eq!(data.meta.total_segments_seen, moves);
        assert!(
            data.meta.retained_segments <= MAX_TOOLPATH_SEGMENTS,
            "{}",
            data.meta.retained_segments
        );
        assert_eq!(data.segments.len(), data.meta.retained_segments * 7);
        assert_eq!(data.meta.decimated, data.meta.retained_segments < moves);
        data
    };

    let mostly_bad = preview(600_000, 10, |i| i % 6 != 0);
    assert!(mostly_bad.meta.retained_segments > MAX_TOOLPATH_SEGMENTS / 4);
    let offsets = &mostly_bad.meta.layer_segment_offsets;
    assert_eq!(offsets.len(), 11);
    assert!(
        offsets.windows(2).all(|w| w[0] < w[1]),
        "every layer keeps some moves"
    );

    // One violation on each of 200,000 layers cannot get around the cap.
    preview(200_000, 200_000, |_| true);

    // Below the cap every violation stays, and only ordinary moves are thinned.
    let some_bad = preview(400_000, 10, |i| i % 4 == 0);
    let kept = some_bad
        .segments
        .iter()
        .skip(6)
        .step_by(7)
        .filter(|&&flag| flag > 1.5)
        .count();
    assert_eq!(kept, 100_000);
}

/// P0-05: caller, then G-code headers, then the archive's settings, then INCOMPLETE.
#[test]
fn archive_settings_only_fill_what_the_gcode_omits() {
    let plate = PlateInfo {
        nozzles_mm: vec![0.6; 4],
        polymers: ["PLA", "PETG", "PLA", "TPU"].map(str::to_owned).to_vec(),
        ..Default::default()
    };
    let resolve = |gcode: &str,
                   nozzle: Option<f64>,
                   polymers: Option<[&str; 4]>,
                   plate: Option<&PlateInfo>| {
        let policy = resolve_policy_for_plate(gcode, None, nozzle, polymers, plate).unwrap();
        verify_u1_gcode(gcode, &policy)
    };

    let archive = resolve(BODY, None, None, Some(&plate));
    assert_eq!(archive.verdict, "PASS", "{:?}", archive.violations);
    assert_eq!(archive.nozzle_source, "archive");
    assert_eq!(archive.applied_nozzle_mm, [Some(0.6); 4]);
    assert_eq!(archive.material_sources[0], "archive");
    assert!(!archive.override_active && archive.file_declared_nozzle_mm.is_empty());

    let declared = format!("; nozzle_diameter = 0.4,0.4,0.4,0.4\n{BODY}");
    let headers = resolve(&declared, None, None, Some(&plate));
    assert_eq!(
        (headers.nozzle_source.as_str(), headers.applied_nozzle_mm[0]),
        ("headers", Some(0.4))
    );
    assert_eq!(headers.applied_polymers[1], "PETG");

    let caller = resolve(BODY, Some(0.4), Some(["PLA"; 4]), Some(&plate));
    assert!(caller.override_active);
    assert_eq!(
        (
            caller.applied_nozzle_mm[0],
            caller.applied_polymers[1].as_str()
        ),
        (Some(0.4), "PLA")
    );

    // Nothing states a nozzle, so nothing is assumed.
    let no_nozzle = PlateInfo {
        nozzles_mm: Vec::new(),
        ..plate.clone()
    };
    for source in [None, Some(&no_nozzle)] {
        let missing = resolve(BODY, None, None, source);
        assert_eq!(missing.verdict, "INCOMPLETE");
        assert_eq!(missing.applied_nozzle_mm[0], None);
        assert!(
            missing
                .advisories
                .iter()
                .any(|a| a.code == "MISSING_NOZZLE")
        );
    }
}

#[test]
fn sequential_part_on_the_bed_does_not_inherit_the_first_parts_thermal_window() {
    let g = "M83\nG28\nT0\nM109 S250\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n\
        G1 X50 Y50 Z0.2 F600\n;TYPE:Outer wall\nG1 X60 E0.4 F1200\n\
        ;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 Z5 F600\nT1\nM109 S220\n\
        G1 X150 Y150 F6000\nG1 Z0.2 F600\n;TYPE:Outer wall\nG1 X160 E0.4 F1200\n";
    let mut p = U1GcodeVerifyPolicy::default();
    p.head_polymers[0] = "PETG-CF".into();
    p.head_polymers[1] = "TPU".into();
    let r = verify_u1_gcode(g, &p);
    assert_eq!(r.bed_thermal_window.unwrap().layer1_model_heads, [1, 2]);
    assert!(r.layer1_bounds_mm.unwrap()[2] >= 160.0);
    let normal = g
        .replace(";Z:0.2\n;HEIGHT:0.2\nG1 Z5", ";Z:0.4\n;HEIGHT:0.2\nG1 Z5")
        .replace("G1 Z0.2 F600\n", "G1 Z0.4 F600\n");
    let r = verify_u1_gcode(&normal, &p);
    assert_eq!(r.bed_thermal_window.unwrap().layer1_model_heads, [1]);
    assert!(r.layer1_bounds_mm.unwrap()[2] < 100.0);
}

/// Printing by object, the second object's first layer is the file's eleventh.
#[test]
fn an_object_started_after_ten_layers_still_rests_on_the_bed() {
    let mut p = U1GcodeVerifyPolicy::default();
    p.head_polymers[0] = "PETG-CF".into();
    p.head_polymers[1] = "TPU".into();
    let print = |second: &str| {
        let mut g = String::from("; print_sequence = by object\nM83\nG28\nT0\nM109 S250\n");
        for n in 1..=10_u8 {
            let z = 0.2 * f64::from(n);
            g += &format!(
                ";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\nG1 X50 Y50 Z{z:.1} F600\n;TYPE:Outer wall\nG1 X60 E0.4 F1200\n"
            );
        }
        g += &format!(
            ";LAYER_CHANGE\n{second}G1 Z7 F600\nT1\nM109 S220\nG1 X150 Y150 F6000\nG1 Z0.2 F600\n;TYPE:Outer wall\nG1 X160 E0.4 F1200\n"
        );
        verify_u1_gcode(&g, &p)
    };
    for second in [";Z:0.2\n;HEIGHT:0.2\n", ";Z:0.2\n"] {
        let r = print(second);
        assert!(r.layer1_bounds_mm.unwrap()[2] >= 160.0, "{second}");
        assert!(
            r.violation_counts_by_code
                .contains_key("IMPOSSIBLE_BED_WINDOW"),
            "{second}"
        );
        assert_eq!(
            r.bed_thermal_window.unwrap().layer1_model_heads,
            [1, 2],
            "{second}"
        );
    }
    // A thin layer that starts above the plate is not a first layer.
    let r = print(";Z:0.2\n;HEIGHT:0.1\n");
    assert_eq!(r.bed_thermal_window.unwrap().layer1_model_heads, [1]);
}

#[test]
fn separators_in_quoted_names_preserve_all_four_head_assignments() {
    let line = r#""Snapmaker PLA, red";"PLA; white";PETG;TPU"#;
    let names: Vec<_> = crate::profiles::fields(line).collect();
    assert_eq!(names, ["Snapmaker PLA, red", "PLA; white", "PETG", "TPU"]);
    let gcode = format!(
        "; nozzle_diameter = 0.4\n; filament_type = PLA;PLA;PETG;TPU\n; filament_settings_id = {line}\n{BODY}"
    );
    let policy = auto_policy_from_gcode(&gcode);
    let r = verify_u1_gcode(&gcode, &policy);
    assert!(
        !r.advisories
            .iter()
            .any(|a| a.code == "MATERIAL_HEADER_CONFLICT")
    );
    assert_eq!(r.head_polymers, ["PLA", "PLA", "PETG", "TPU"]);
}
