//! Dangerous files that Drawplate used to pass, reduced to the lines that did it.
//! Each rule is paired with the nearest ordinary file that must still pass.

use drawplate_u1_core::{
    U1GcodeVerifyReport, auto_policy_from_gcode, verify_and_extract_toolpath, verify_u1_gcode,
};

fn check(gcode: &str) -> U1GcodeVerifyReport {
    let policy = auto_policy_from_gcode(gcode);
    let report = verify_u1_gcode(gcode, &policy);
    // The preview replays the file on its own and must agree.
    let preview = verify_and_extract_toolpath(gcode, &policy);
    assert_eq!(
        preview.meta.report.violation_counts_by_code,
        report.violation_counts_by_code
    );
    report
}

fn assert_passes(gcode: &str, why: &str) {
    let r = check(gcode);
    assert_eq!(r.verdict, "PASS", "{why}: {:?}", r.violations);
}

/// The file fails, and `code` is the only finding. Returns its line and message.
fn only(gcode: &str, code: &str) -> (usize, String) {
    let r = check(gcode);
    assert_eq!(r.verdict, "FAIL", "{code}");
    assert_eq!(
        r.violation_counts_by_code.keys().collect::<Vec<_>>(),
        [code],
        "{:?}",
        r.violations
    );
    (r.violations[0].line, r.violations[0].detail.clone())
}

const LAYERS: usize = 10;
/// Four 20 mm walls of 0.67 mm each, ten times.
const BOX_MM: f64 = 4.0 * 0.67 * LAYERS as f64;

/// A sliced 20 mm box, ten 0.2 mm layers from `bottom`. `at(i)` is written right after layer i's
/// walls, with the nozzle standing on them.
fn box_from(bottom: f64, at: impl Fn(usize) -> &'static str) -> String {
    let mut g = String::from(
        "; HEADER_BLOCK_START\n; total layer number: 10\n; HEADER_BLOCK_END\n; EXECUTABLE_BLOCK_START\n\
         G90\nM83\nG28\nM140 S60\nM190 S60\nT0\nM109 T0 S215\n",
    );
    for i in 0..LAYERS {
        let z = bottom + 0.2 * (i + 1) as f64;
        g += &format!(
            ";LAYER_CHANGE\n;Z:{z:.3}\n;HEIGHT:0.2\nG1 Z{:.3} F9000\nG1 X100 Y100 F18000\nG1 Z{z:.3} F9000\n;TYPE:Inner wall\n\
             G1 X120 Y100 E0.67 F3000\nG1 X120 Y120 E0.67\nG1 X100 Y120 E0.67\nG1 X100 Y100 E0.67\n{}",
            z + 0.4,
            at(i)
        );
    }
    g + "G1 E-1 F1800\nG1 Z20 F900\nM104 S0\nM140 S0\nM84\n; EXECUTABLE_BLOCK_END\n\
         ; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\n; printer_model = Snapmaker U1\n; enable_support = 0\n"
}

/// `line` after layer 5.
fn box_with(line: &'static str) -> String {
    box_from(0.0, |i| if i == 4 { line } else { "" })
}

#[test]
fn the_plain_box_passes() {
    assert_passes(&box_with(""), "nothing added");
}

#[test]
fn filament_that_does_not_match_the_slicers_own_total_fails() {
    let code = "FILAMENT_AMOUNT_MISMATCH";
    let with = |line, mm: &str| format!("{}; filament used [mm] = {mm}\n", box_with(line));
    let true_total = format!("{BOX_MM:.2}, 0.00, 0.00, 0.00");
    assert_passes(&with("", &true_total), "the slicer's own total");
    for (line, word) in [
        ("M221 S140\n", "% more"),
        ("M221 S90\n", "% less"),
        ("G1 E-3 F900\n", "% less"),
    ] {
        let (_, said) = only(&with(line, &true_total), code);
        assert!(said.contains("26.8 mm") && said.contains(word), "{said}");
    }
    // The margin is 3% either way.
    for (total, passes) in [
        (BOX_MM / 1.029, true),
        (BOX_MM / 0.971, true),
        (BOX_MM / 1.032, false),
        (BOX_MM / 0.968, false),
    ] {
        assert_eq!(
            check(&with("", &format!("{total:.4}"))).passed,
            passes,
            "{total}"
        );
    }
    // Nothing to compare: no line, an unreadable line, no filament at all, or two totals that disagree.
    for total in ["", "about 9 m", "0.00", "5.00\n; filament used [mm] = 9.00"] {
        assert_passes(&with("", total), total);
    }
    assert_passes(&box_with("M221 S95\n"), "no total to compare with");
}

/// People tune flow with `M221` in the filament's start G-code. The slicer's total leaves it out.
#[test]
fn a_flow_multiplier_from_the_files_own_settings_is_not_a_mismatch() {
    let code = "FILAMENT_AMOUNT_MISMATCH";
    let sliced = |command: &str, settings: &str| {
        let g = box_with("").replacen(";LAYER_CHANGE", &format!("{command}\n;LAYER_CHANGE"), 1);
        format!("{g}; filament used [mm] = {BOX_MM:.2}\n{settings}\n")
    };
    const TUNED: &str =
        r#"; filament_start_gcode = "; filament start gcode\nM221 S95\n";"M221 S95""#;
    assert_passes(&sliced("M221 S95", TUNED), "the filament's own flow");
    assert_passes(
        &sliced(
            "M221 S95",
            r#"; machine_start_gcode = G28\n  m221 s95.0 ; tuned\nG90"#,
        ),
        "the printer's own flow",
    );
    // The same line without the setting, another value, a comment, or a value that is no tuning.
    for (command, settings, says) in [
        ("M221 S95", "", "to 95% with M221"),
        ("M221 S90", TUNED, "to 90% with M221"),
        (
            "M221 S95",
            r#"; filament_start_gcode = "; M221 S95""#,
            "to 95% with M221",
        ),
        (
            "M221 S50",
            r#"; filament_start_gcode = "M221 S50""#,
            "to 50% with M221",
        ),
        ("G1 E-3 F900", TUNED, "does not say why"),
    ] {
        let (_, said) = only(&sliced(command, settings), code);
        assert!(
            said.contains(says) && !said.contains("changed the file"),
            "{said}"
        );
    }
    // The multiplier explains its own share and nothing more.
    only(
        &sliced("M221 S95", TUNED).replace("G1 X120 Y100 E0.67", "G1 X120 Y100 E0.9"),
        code,
    );
    assert_passes(&box_with("M221 S95\n"), "no total to compare with");
}

/// The stock U1 start pulls 2 mm back and the purge line pays it back while moving. The slicer
/// counts the whole purge line, so on a tiny part those 2 mm are more than 3% of the total.
#[test]
fn the_stock_start_pull_back_is_not_missing_filament() {
    const PURGE_MM: f64 = 15.0;
    let start = "G1 E-2 F1200\nG1 Z0.2 F9000\nG1 X85 Y1 F18000\nG1 X185 E15 F360\nG1 Z1.5 F9000\n;LAYER_CHANGE";
    let tiny = |total: f64| {
        format!(
            "{}; filament used [mm] = {total:.2}\n",
            box_with("").replacen(";LAYER_CHANGE", start, 1)
        )
    };
    let true_total = BOX_MM + PURGE_MM;
    assert_passes(&tiny(true_total), "the slicer's own total for a tiny part");
    // The margin stays 3% either way.
    only(&tiny(true_total * 1.04), "FILAMENT_AMOUNT_MISMATCH");
    only(&tiny(true_total * 0.96), "FILAMENT_AMOUNT_MISMATCH");
}

#[test]
fn printing_with_the_nozzle_on_the_plate_fails() {
    let code = "NOZZLE_ON_BED";
    let first_layer_at = |offset: &str| {
        box_with("").replacen(
            ";LAYER_CHANGE",
            &format!("SET_GCODE_OFFSET Z={offset} MOVE=0\n;LAYER_CHANGE"),
            1,
        )
    };
    // Lowered by a whole first layer: the nozzle prints at Z 0.
    let (_, said) = only(&first_layer_at("-0.2"), code);
    assert!(
        said.contains("at Z 0.00 mm") && said.contains("0.20 mm high"),
        "{said}"
    );
    assert_eq!(
        only(&first_layer_at("-0.16"), code).1,
        said.replace("Z 0.00", "Z 0.04")
    );
    // An ordinary squish still passes.
    assert_passes(&first_layer_at("-0.05"), "a first layer 0.05 mm lower");
    // The offset command can print too.
    let pushed = box_with("").replacen(";LAYER_CHANGE", "G1 X50 Y50 Z0 F9000\nSET_GCODE_OFFSET X=5 E=0.1 MOVE=1 MOVE_SPEED=20\nSET_GCODE_OFFSET X=0\n;LAYER_CHANGE", 1);
    assert_eq!(check(&pushed).violation_counts_by_code.get(code), Some(&1));
}

#[test]
fn printing_in_the_air_fails() {
    let code = "PRINTS_IN_AIR";
    let start =
        |line: &str| box_with("").replacen(";LAYER_CHANGE", &format!("{line}\n;LAYER_CHANGE"), 1);
    for (gcode, z, gap) in [
        // The whole box starts 5 mm above the bed.
        (box_from(5.0, |_| ""), "5.20", "5.20"),
        (start("SET_GCODE_OFFSET Z=1 MOVE=0"), "1.20", "1.20"),
        // Layer 6 starts too high above layer 5.
        (box_with("SET_GCODE_OFFSET Z=3 MOVE=1\n"), "4.20", "3.20"),
        (
            box_with("SET_GCODE_OFFSET Z_ADJUST=0.6 MOVE=1\n"),
            "1.80",
            "0.80",
        ),
        (box_with("G92 Z0\n"), "2.20", "1.20"),
        // Layer 6 is printed beside the box.
        (
            box_with("SET_GCODE_OFFSET X_ADJUST=40 MOVE=0\n"),
            "1.20",
            "1.20",
        ),
    ] {
        let (_, said) = only(&gcode, code);
        assert!(
            said.contains(&format!(
                "at Z {z} mm with nothing under it for {gap} mm. 100% of this layer"
            )),
            "{said}"
        );
        // The layers above rest on the misplaced one, so this is one finding, with one place on the map.
        assert_eq!(check(&gcode).total_violation_count, 1);
        let marks = verify_and_extract_toolpath(&gcode, &auto_policy_from_gcode(&gcode))
            .meta
            .markers;
        assert_eq!(
            marks.iter().map(|m| m.code.as_str()).collect::<Vec<_>>(),
            [code]
        );
    }
}

/// A part that slips sideways keeps most of each layer over the old one, because infill runs across.
#[test]
fn a_filled_part_that_shifts_sideways_fails() {
    // A 30 mm square filled with lines 1 mm apart, five layers, shifted by `mm` before layer 4.
    let sliced = |mm: &str, detect: u8| {
        let mut g = format!(
            "; detect_overhang_wall = {detect}\n; nozzle_diameter = 0.4\n; filament_type = PLA\nG90\nM83\nG28\nM190 S60\nT0\nM109 S215\n"
        );
        for i in 1..=5 {
            if i == 4 {
                g += &format!("SET_GCODE_OFFSET X_ADJUST={mm} MOVE=0\n");
            }
            g += &format!(
                ";LAYER_CHANGE\nG1 X100 Y100 Z{:.1} F9000\n;TYPE:Internal solid infill\n",
                0.2 * f64::from(i)
            );
            for row in 0..=30 {
                g += &format!(
                    "G1 X{} E1 F1800\nG1 Y{} E0.03\n",
                    if row % 2 == 0 { 130 } else { 100 },
                    101 + row
                );
            }
        }
        g
    };
    let shifted = |mm: &str| sliced(mm, 1);
    assert_passes(&shifted("0"), "no shift");
    assert_passes(&shifted("5"), "a lean of 5 mm, 10% of the layer");
    for mm in ["10", "-10", "16"] {
        only(&shifted(mm), "PRINTS_IN_AIR");
    }
    // With the setting off, the walls of a good bridge look just like this, so it takes half a layer.
    assert_passes(
        &sliced("10", 0),
        "walls over air are not labelled in this file",
    );
    only(&sliced("20", 0), "PRINTS_IN_AIR");
}

#[test]
fn bridges_supports_and_small_overhangs_are_not_printing_in_the_air() {
    // Layer 6 crosses 60 mm of open air beside the box, then prints its own walls.
    let span = |label: &str| {
        box_with("").replacen(
            ";Z:1.200\n;HEIGHT:0.2\n",
            &format!(";Z:1.200\n;HEIGHT:0.2\nG1 X120 Y110 F18000\nG1 Z1.2 F9000\n;TYPE:{label}\nG1 X180 E2 F3000\nG1 Y111 E0.03\nG1 X120 E2\n"),
            1,
        )
    };
    for label in ["Bridge", "Internal Bridge", "Bridge infill"] {
        assert_passes(&span(label), label);
    }
    // An overhang wall without supports has its own rule.
    only(&span("Overhang wall"), "UNSUPPORTED_OVERHANG_NO_SUPPORT");
    // The same lines called a wall have nothing to hold them.
    only(&span("Inner wall"), "PRINTS_IN_AIR");
    // Without any labels nobody can tell a bridge from a wall, so a partly held layer passes.
    let unlabelled = |g: String| {
        g.lines()
            .filter(|l| !l.starts_with(";TYPE:"))
            .map(|l| format!("{l}\n"))
            .collect::<String>()
    };
    assert_passes(&unlabelled(span("Bridge")), "no labels");
    only(&unlabelled(box_from(5.0, |_| "")), "PRINTS_IN_AIR");
    // Supports leave a gap under the part, here 0.25 mm. Without the support the box floats.
    let floating = box_from(0.45, |_| "");
    only(&floating, "PRINTS_IN_AIR");
    let support = "G1 Z0.2 F9000\n;TYPE:Support\nG1 X120 Y100 E0.67 F3000\nG1 X120 Y120 E0.67\nG1 X100 Y120 E0.67\nG1 X100 Y100 E0.67\nG1 Z0.650 F9000\n";
    let held = floating.replacen("G1 Z0.650 F9000\n", support, 1);
    assert_ne!(held, floating);
    assert_passes(&held, "a part on supports");
}

/// The gap over a raft is a setting. In a stock 0.2 mm slice with `raft_contact_distance = 0.4` the
/// first part layer is 0.6 mm above the top of the raft.
#[test]
fn a_part_may_float_over_its_raft_by_the_gap_the_file_asks_for() {
    let code = "PRINTS_IN_AIR";
    // One raft layer at Z 0.25, and the box from `bottom` up.
    let on_raft = |bottom: f64, settings: &str, at: fn(usize) -> &'static str| {
        let raft = "G1 X100 Y100 Z0.25 F9000\n;TYPE:Support\nG1 X120 E0.67 F3000\nG1 Y120 E0.67\nG1 X100 E0.67\nG1 Y100 E0.67\n;LAYER_CHANGE";
        format!(
            "{}{settings}",
            box_from(bottom, at).replacen(";LAYER_CHANGE", raft, 1)
        )
    };
    const GAP: &str = "; raft_layers = 1\n; raft_contact_distance = 0.4\n";
    assert_passes(&on_raft(0.65, GAP, |_| ""), "the gap the file asks for");
    assert_passes(
        &on_raft(0.65, "; support_top_z_distance = 0.4\n", |_| ""),
        "the same over a support",
    );
    only(&on_raft(0.65, "", |_| ""), code);
    only(
        &on_raft(0.65, "; raft_contact_distance = 0.1\n", |_| ""),
        code,
    );
    // The setting alone holds nothing up.
    only(&format!("{}{GAP}", box_from(0.45, |_| "")), code);
    // Nor does support printed beside the part in the same layer, when both hang in the air.
    let beside = "G1 X125 Y100 F18000\n;TYPE:Support\nG1 Y120 E0.67 F3000\nG1 X97 F18000\nG1 Y100 E0.67 F3000\nG1 X100 F18000\n;TYPE:Inner wall";
    only(
        &format!(
            "{}{GAP}",
            box_from(5.0, |_| "").replace(";TYPE:Inner wall", beside)
        ),
        code,
    );
    // Lifted off the raft, or higher than any gap can hold.
    only(&on_raft(3.65, GAP, |_| ""), code);
    only(
        &on_raft(2.25, "; raft_contact_distance = 2\n", |_| ""),
        code,
    );
    // The gap is for the raft. Higher up the part still has to touch itself.
    only(
        &on_raft(0.65, GAP, |i| {
            if i == 4 {
                "SET_GCODE_OFFSET Z_ADJUST=0.4 MOVE=1\n"
            } else {
                ""
            }
        }),
        code,
    );
}

#[test]
fn a_blob_pushed_out_on_the_part_fails() {
    let code = "BLOB_ON_PART";
    for blob in [
        "G1 E150 F100\n",
        "G1 E3.1 F100\n",
        // Small pushes on one spot add up, with or without a retraction between them.
        "G1 E2 F100\nG1 E2 F100\n",
        "G1 E2 F100\nG1 E-1 F1800\nG1 E3 F100\n",
        "SET_GCODE_OFFSET E=4 MOVE=1 MOVE_SPEED=1\n",
        "SAVE_GCODE_STATE NAME=here\nRESTORE_GCODE_STATE NAME=here MOVE=1 MOVE_SPEED=1 EXTRUDE=4\n",
    ] {
        let gcode = box_with(blob);
        // The finding points at the push that went over the limit, which is the last line of each.
        let last = gcode[..gcode.find(blob).unwrap() + blob.len()]
            .lines()
            .count();
        assert_eq!(only(&gcode, code).0, last, "{blob}");
    }
    assert!(
        only(&box_with("G1 E150 F100\n"), code)
            .1
            .contains("150.0 mm")
    );
    // One long blob is one finding, and a new spot starts again.
    assert_eq!(
        check(&box_with("G1 E190 F100\nG1 E190 F100\n")).total_violation_count,
        1
    );
    for (fine, why) in [
        (
            "G1 E-8 F1800\nG1 E8 F1800\n",
            "a retraction and its repayment",
        ),
        ("G1 E2 F100\n", "a small extra prime"),
        ("G1 E2 F100\nG1 X110 F9000\nG1 E2 F100\n", "two spots"),
        (
            "G1 Z3 F9000\nG1 X40 Y40\nG1 E20 F100\n",
            "a purge beside the part",
        ),
        (
            "G1 Z3 F9000\n;TYPE:Prime tower\n; WIPE_TOWER_START\nG1 E20 F100\n; WIPE_TOWER_END\n",
            "a purge on the tower",
        ),
    ] {
        assert_passes(&box_with(fine), why);
    }
}

#[test]
fn printing_on_after_the_job_ended_fails() {
    let code = "PRINTS_AFTER_JOB_END";
    let hit = |line: &'static str| {
        let r = check(&box_with(line));
        assert_eq!(r.verdict, "FAIL", "{line}");
        // Hundreds of lines follow. One finding says it.
        assert_eq!(r.violation_counts_by_code.get(code), Some(&1), "{line}");
        r
    };
    for command in [
        "CANCEL_PRINT",
        "PRINT_END",
        "END_PRINT",
        "INNER_PRINT_END",
        "SDCARD_RESET_FILE",
    ] {
        let line: &'static str = format!("{command}\n").leak();
        let r = hit(line);
        assert_eq!(r.total_violation_count, 1, "{:?}", r.violations);
        let said = &r.violations[0].detail;
        assert!(
            said.starts_with(&format!("{command} on line")) && said.contains("ends the print"),
            "{said}"
        );
    }
    for line in [
        "M84\n",
        "M18\n",
        "SET_STEPPER_ENABLE STEPPER=stepper_x ENABLE=0\n",
        "SET_STEPPER_ENABLE STEPPER=stepper_z ENABLE=0\n",
    ] {
        assert!(
            hit(line)
                .violations
                .iter()
                .any(|v| v.detail.contains("turns the motors off")),
            "{line}"
        );
    }
    // After M84 the nozzle may be anywhere, so moving across the part is a finding of its own.
    let lost = check(&box_with("M84\nG1 X110 Y110 F9000\n"));
    assert!(
        lost.violation_counts_by_code
            .contains_key("TRAVEL_THROUGH_DEPOSITED_PART"),
        "{:?}",
        lost.violations
    );

    for (fine, why) in [
        (
            "SET_STEPPER_ENABLE STEPPER=stepper_x ENABLE=1\n",
            "motor on",
        ),
        (
            "SET_STEPPER_ENABLE STEPPER=extruder1 ENABLE=0\n",
            "a parked head's filament motor",
        ),
        ("PAUSE\nRESUME\n", "a pause"),
    ] {
        assert_passes(&box_with(fine), why);
    }
    // The normal place for these is the end, after the last printed line.
    let ended = box_from(0.0, |i| {
        if i == LAYERS - 1 {
            "PRINT_END\nTIMELAPSE_STOP\nM84\n"
        } else {
            ""
        }
    });
    assert_passes(&ended, "a normal end");
    assert_passes(
        &box_with("").replacen("G28\n", "M84\nG28\n", 1),
        "motors off before homing",
    );
}

#[test]
fn a_file_that_never_heats_the_bed_gets_a_note() {
    let note = |gcode: &str| {
        let r = check(gcode);
        assert_eq!(
            r.verdict, "PASS",
            "a cold bed is a note, not a failure: {:?}",
            r.violations
        );
        r.advisories
            .iter()
            .find(|a| a.code == "NO_BED_HEAT")
            .map(|a| a.detail.clone())
    };
    let without = |g: String| {
        g.lines()
            .filter(|l| !l.starts_with("M140") && !l.starts_with("M190"))
            .map(|l| format!("{l}\n"))
            .collect::<String>()
    };
    let said = note(&without(box_with(""))).expect("no note");
    assert!(
        said.contains("never sets a bed temperature. PLA needs at least"),
        "{said}"
    );
    assert_eq!(note(&box_with("")), None);
    // The start macro may heat the bed itself when it is given a temperature.
    assert_eq!(
        note(&without(box_with("")).replacen("G28\n", "PRINT_START BED_TEMP=60\nG28\n", 1)),
        None
    );
}

/// `finish-part` writes the rest of a print whose lower layers already stand on the bed.
#[test]
fn a_file_that_finishes_a_part_may_start_above_the_bed() {
    let marked = |g: String| {
        g.replacen(
            "G90\n",
            &format!(
                "{}\nG90\n",
                drawplate_u1_core::finish_the_part::FINISH_MARKER
            ),
            1,
        )
    };
    let rest = |at: fn(usize) -> &'static str| marked(box_from(5.0, at)).replacen("G28\n", "", 1);
    assert_passes(&rest(|_| ""), "layers on top of the part");
    // It still has to stay on the part.
    only(
        &rest(|i| {
            if i == 4 {
                "SET_GCODE_OFFSET Z=3 MOVE=1\n"
            } else {
                ""
            }
        }),
        "PRINTS_IN_AIR",
    );
    // An ordinary print homes first, so the bed is empty whatever a comment says.
    only(
        &marked(box_from(5.0, |_| "")).replacen("; Drawplate", "G28\n; Drawplate", 1),
        "PRINTS_IN_AIR",
    );
    // Nor can the comment come first: homing after it means this is not the rest of a print.
    for home in ["G28\n", "SENSORLESS_HOME_Z\n"] {
        only(
            &marked(box_from(5.0, |_| "")).replacen("G28\n", home, 1),
            "PRINTS_IN_AIR",
        );
    }
}

fn counted(gcode: &str, code: &str) -> usize {
    let r = check(gcode);
    r.violation_counts_by_code.get(code).copied().unwrap_or(0)
}

/// `gcode` with `change` made to the text of one layer.
fn on_layer(gcode: &str, layer: usize, change: impl Fn(&str) -> String) -> String {
    gcode
        .split_inclusive(";LAYER_CHANGE\n")
        .enumerate()
        .map(|(i, text)| {
            if i == layer {
                change(text)
            } else {
                text.to_owned()
            }
        })
        .collect()
}

/// E01: `nil` for one filament made the whole total unreadable, and one filament's `M221` excused
/// the same command on every other.
#[test]
fn a_total_with_a_gap_and_a_multiplier_of_another_filament_are_read_right() {
    let code = "FILAMENT_AMOUNT_MISMATCH";
    let with = |line, mm: &str| format!("{}; filament used [mm] = {mm}\n", box_with(line));
    let gap = format!("{BOX_MM:.2}, nil, , nil");
    assert_passes(&with("", &gap), "the slicer's own total");
    only(&with("M221 S140\n", &gap), code);
    // No number for the head that prints: nothing to compare with.
    assert_passes(&with("M221 S95\n", "nil, 0.00, 0.00, 0.00"), "no number");

    let tuned = |setting: &str| {
        let g = box_with("").replacen(";LAYER_CHANGE", "M221 S95\n;LAYER_CHANGE", 1);
        format!("{g}; filament used [mm] = {BOX_MM:.2}\n; filament_start_gcode = {setting}\n")
    };
    assert_passes(&tuned(r#""M221 S95";"G4 P0""#), "its own filament");
    let (_, said) = only(&tuned(r#""G4 P0";"M221 S95""#), code);
    assert!(said.contains("to 95% with M221"), "{said}");
}

/// The box from T0 and a second one from T1, 50 mm to the right. `at(i, tool)` follows each one.
fn two_boxes(at: impl Fn(usize, usize) -> String) -> String {
    let second = |i: usize| {
        let z = 0.2 * (i + 1) as f64;
        format!(
            "{}G1 Z{:.1} F9000\nT1\nG1 X150 Y100 F18000\nG1 Z{z:.1} F9000\n;TYPE:Inner wall\n\
             G1 X170 Y100 E0.67 F3000\nG1 X170 Y120 E0.67\nG1 X150 Y120 E0.67\nG1 X150 Y100 E0.67\n{}G1 Z{:.1} F9000\nT0\n",
            at(i, 0),
            z + 0.6,
            at(i, 1),
            z + 0.6
        )
    };
    let mut layer = 0;
    let mut out = String::new();
    for part in box_from(0.0, |_| "@").split_inclusive('@') {
        match part.strip_suffix('@') {
            Some(text) => {
                out += text;
                out += &second(layer);
                layer += 1;
            }
            None => out += part,
        }
    }
    assert_eq!(layer, LAYERS);
    out.replacen("M109 T0 S215\n", "M109 T0 S215\nM109 T1 S215\n", 1)
}

/// E01: the plate total hid one head with too much filament behind another with too little.
#[test]
fn each_head_is_held_to_its_own_filament_total() {
    let code = "FILAMENT_AMOUNT_MISMATCH";
    let with = |text: &str, used: &str| format!("{text}; filament used [mm] = {used}\n");
    let plain = two_boxes(|_, _| String::new());
    let half = format!("{BOX_MM:.2}");
    assert_passes(&with(&plain, &format!("{half}, {half}")), "both right");
    assert_passes(&with(&plain, &format!("{:.2}", 2.0 * BOX_MM)), "one number for the plate");
    // Head 1 pushes 1.3 mm more than the slicer says and Head 2 as much less. The sum is right.
    let swapped = format!("{:.2}, {:.2}", BOX_MM - 1.3, BOX_MM + 1.3);
    let r = check(&with(&plain, &swapped));
    assert_eq!(r.violation_counts_by_code[code], 2, "{:?}", r.violations);
    assert!(r.violations.iter().any(|v| v.detail.contains("T1 uses 28.1 mm")
        && v.detail.contains("push out 26.8 mm, 1.3 mm less")));
    // Under half a millimetre is rounding, even where it is more than 3% of a tiny part.
    let near = format!("{:.2}, {:.2}", BOX_MM - 0.4, BOX_MM + 0.4);
    assert_passes(&with(&plain, &near), "rounding");

    // An extra on restart that breaks the margin of the one head that has it, but not of the plate.
    let extra = two_boxes(|i, tool| {
        if tool == 0 && i < 9 {
            "G1 E-0.8 F1800\nG1 E0.95 F1800\n".into()
        } else {
            String::new()
        }
    });
    let extra = with(&extra, &format!("{half}, {half}"));
    let extra = format!("{extra}; retract_restart_extra = 0.15,0.15,0.15,0.15\n");
    let (_, said) = only(&extra, code);
    assert!(said.contains("Extra length on restart") && said.contains("T0 uses"), "{said}");
}

/// E03: only the higher end of a move was looked at, so a line that dives into the plate passed.
#[test]
fn a_line_that_dives_into_the_plate_fails() {
    let code = "NOZZLE_ON_BED";
    let first = |lines: &str| {
        let walls = "G1 X120 Y100 E0.67 F3000\nG1 X120 Y120 E0.67\n";
        let g = box_with("").replacen(walls, lines, 1);
        assert_ne!(g, box_with(""));
        g
    };
    let dive = first("G1 X120 Y100 Z0 E0.67 F3000\nG1 X120 Y120 Z0.2 E0.67\n");
    assert_eq!(counted(&dive, code), 1);
    // Straight down while it pushes filament out.
    let stab =
        first("G1 X120 Y100 E0.67 F3000\nG1 Z0.01 E0.2 F300\nG1 Z0.2 F300\nG1 X120 Y120 E0.67\n");
    assert_eq!(counted(&stab, code), 1);
    // Up from the plate is how a ramp starts.
    let ramp = first("G1 Z0 F300\nG1 X120 Y100 Z0.2 E0.67 F3000\nG1 X120 Y120 E0.67\n");
    assert_eq!(counted(&ramp, code), 0);
}

/// E03: without `;HEIGHT:` every layer was taken to be 0.2 mm high.
#[test]
fn the_layer_height_in_the_settings_is_used_when_the_moves_have_none() {
    let bare = box_with("")
        .replace(";HEIGHT:0.2\n", "")
        .replacen(
            ";LAYER_CHANGE",
            "SET_GCODE_OFFSET Z=-0.13 MOVE=0\n;LAYER_CHANGE",
            1,
        );
    assert_passes(&bare, "Z 0.07 is enough for a 0.2 mm layer");
    let thick = format!("{bare}; layer_height = 0.32\n; initial_layer_print_height = 0.32\n");
    let (_, said) = only(&thick, "NOZZLE_ON_BED");
    assert!(
        said.contains("at Z 0.07 mm") && said.contains("0.32 mm high"),
        "{said}"
    );
}

/// E04: a push with a move of 20 nm counted as a printed line, and before the first line there was
/// nothing yet to leave a blob on.
#[test]
fn a_blob_with_a_tiny_move_or_before_the_first_line_fails() {
    let code = "BLOB_ON_PART";
    assert_eq!(
        counted(&box_with("G1 X100.00002 E4 F100\n"), code),
        1,
        "one push"
    );
    let first = |push: &str| {
        let label = ";TYPE:Inner wall\n";
        box_with("").replacen(label, &format!("{label}{push}"), 1)
    };
    only(&first("G1 E4 F100\n"), code);
    assert_passes(&first("G1 E-1 F1800\nG1 E1 F1800\n"), "a retraction");

    // Before the first label nothing says the nozzle stands where the part will be. Its first line does.
    let unnamed = |push: &str| {
        let label = ";TYPE:Inner wall\n";
        box_with("").replacen(label, &format!("{push}{label}"), 1)
    };
    let blob = unnamed("G1 E2 F100\nG1 E2 F100\n");
    let (line, said) = only(&blob, code);
    assert_eq!(blob.lines().nth(line - 1), Some("G1 E2 F100"));
    assert!(said.contains("4.0 mm"), "{said}");
    let aside = "G1 X95 Y95 F9000\nG1 E4 F100\nG1 X100 Y100 F9000\n";
    assert_passes(&unnamed(aside), "a purge the part never touches");
}

/// A full circle ends where it starts, but the nozzle travels all the way round. Walls made of one
/// such arc per layer once counted as filament pushed out on one spot.
#[test]
fn stacked_full_circles_are_walls_and_not_a_blob() {
    let code = "BLOB_ON_PART";
    // A 20 mm round wall, one arc per layer, with or without its end point written out.
    let e = 0.0335 * 2.0 * std::f64::consts::PI * 10.0;
    let round = |arc: &str, after: &'static str| {
        let walls = "G1 X120 Y100 E0.67 F3000\nG1 X120 Y120 E0.67\nG1 X100 Y120 E0.67\nG1 X100 Y100 E0.67\n";
        let g = box_with(after).replace(walls, &format!("{arc} I10 J0 E{e:.5} F3000\n"));
        assert_eq!(g.matches(" I10 J0 ").count(), LAYERS);
        g
    };
    for arc in ["G2", "G3", "G2 X100 Y100", "G3 X100 Y100"] {
        assert_passes(&round(arc, ""), arc);
        // A real push where the circle closes is still a blob.
        only(&round(arc, "G1 E4 F100\n"), code);
    }
}

/// E05: a bridge label held until the next label, so an unlabelled layer after it could hang in the
/// air. A layer under 5 mm was never judged.
#[test]
fn a_bridge_label_ends_with_its_layer_and_small_layers_count() {
    let code = "PRINTS_IN_AIR";
    let unlabelled = |line| {
        on_layer(&box_with(line), 6, |text| {
            text.replace(";TYPE:Inner wall\n", "")
        })
    };
    let shifted = unlabelled(";TYPE:Bridge\nSET_GCODE_OFFSET X_ADJUST=40 MOVE=0\n");
    assert_eq!(counted(&shifted, code), 1);
    assert_eq!(counted(&unlabelled(";TYPE:Bridge\n"), code), 0);

    // A last layer of 4 mm, 30 mm beside the box and 2.2 mm up.
    let small = |label: &str| {
        box_from(0.0, |i| if i == LAYERS - 1 { "@" } else { "" }).replace(
            '@',
            &format!(
                ";LAYER_CHANGE\n;Z:2.200\n;HEIGHT:0.2\nG1 Z2.4 F9000\nG1 X150 Y150 F18000\nG1 Z2.2 F9000\n;TYPE:{label}\nG1 X154 E0.13 F3000\n"
            ),
        )
    };
    assert_eq!(counted(&small("Inner wall"), code), 1);
    assert_eq!(counted(&small("Bridge"), code), 0);
}

/// E05: lines after a head change had no label, so nobody looked at what is under them.
#[test]
fn a_new_head_without_a_label_may_not_print_in_the_air() {
    let code = "PRINTS_IN_AIR";
    // After layer 5, T1 draws a 60 mm square beside the box at the same height.
    let swap = |label: &str| {
        let lines = "G1 X210 Y100 E2 F3000\nG1 X210 Y160 E2\nG1 X150 Y160 E2\nG1 X150 Y100 E2\n";
        let text = format!(
            "G1 Z1.6 F9000\nT1\nG1 X150 Y100 F18000\nG1 Z1 F9000\n{lines}{label}G1 Z1.6 F9000\nT0\n"
        );
        box_from(0.0, |i| if i == 4 { "@" } else { "" })
            .replace('@', &text)
            .replacen("M109 T0 S215\n", "M109 T0 S215\nM109 T1 S215\n", 1)
    };
    assert_eq!(counted(&swap(""), code), 1);
    // A label that follows says what the lines were. The tower's own purge comes before its label.
    let tower = ";TYPE:Prime tower\nG1 X151 Y100 E0.03 F3000\n";
    assert_eq!(counted(&swap(tower), code), 0);
}

/// E05: walls that step 2 to 3 mm sideways on every layer rest on nothing, but one cell of the
/// height map still reached the layer below.
#[test]
fn walls_that_walk_away_from_the_layer_below_fail() {
    let code = "PRINTS_IN_AIR";
    let walk = |mm: &'static str, from: usize, until: usize| {
        let line: &'static str = format!("SET_GCODE_OFFSET X_ADJUST={mm} MOVE=0\n").leak();
        box_from(0.0, move |i| if (from..until).contains(&i) { line } else { "" })
    };
    for mm in ["2", "-2.3", "2.9"] {
        let (_, said) = only(&walk(mm, 1, LAYERS), code);
        assert!(said.contains("at Z 0.60 mm"), "{said}");
    }
    // A steep but ordinary overhang, and two wide steps with solid layers after them.
    assert_passes(&walk("0.4", 1, LAYERS), "0.4 mm a layer");
    assert_passes(&walk("2.3", 1, 3), "two steps");
}

/// E06: a support, a brim, the tower or a standing nozzle could go on after the end of the job.
#[test]
fn nothing_may_be_printed_after_the_job_ended() {
    let code = "PRINTS_AFTER_JOB_END";
    let ended = |rest: &str| {
        box_from(0.0, |i| if i == LAYERS - 1 { "@" } else { "" })
            .replace('@', &format!("PRINT_END\n{rest}"))
    };
    for rest in [
        ";TYPE:Support\nG1 X120 E0.67 F3000\n",
        ";TYPE:Brim\nG1 X120 E0.67 F3000\n",
        "; WIPE_TOWER_START\n;TYPE:Prime tower\nG1 X120 E0.67 F3000\n; WIPE_TOWER_END\n",
        "G1 E5 F100\n",
        // Small pushes add up.
        "G1 E0.04 F100\nG1 E0.04 F100\n",
    ] {
        assert_eq!(counted(&ended(rest), code), 1, "{rest}");
    }
    for rest in ["", "G1 E-1 F1800\nG1 E1 F1800\n", "G1 X120 F9000\n"] {
        assert_eq!(counted(&ended(rest), code), 0, "{rest}");
    }
}

/// E07: a space or another case in `;WIDTH:` hid the line width, and so did a layer after a brim
/// without a label of its own.
#[test]
fn too_much_plastic_is_found_however_the_width_is_written() {
    let code = "LAYER_FLOW_EXCESS";
    for width in ["; WIDTH: 0.45 ", ";width:0.45", ";WIDTH : 0.45"] {
        let gcode = labelled(&[5], fed("3.35")).replace(";WIDTH:0.45", width);
        only(&gcode, code);
    }
    let after_brim = |e: &str| {
        let g = labelled(&[2], |text| {
            fed(e)(text).replace(";TYPE:Inner wall\n", "")
        });
        on_layer(&g, 1, |text| text.replace("Inner wall", "Brim"))
    };
    assert_eq!(counted(&after_brim("3.35"), code), 1);
    assert_eq!(counted(&after_brim("0.67"), code), 0);
}

/// The box with its line width written once, as Orca does, and `change` made to the named layers.
fn labelled(layers: &[usize], change: impl Fn(&str) -> String) -> String {
    let plain = box_with("").replacen(";LAYER_CHANGE", ";WIDTH:0.45\n;LAYER_CHANGE", 1);
    plain
        .split_inclusive(";LAYER_CHANGE\n")
        .enumerate()
        .map(|(i, text)| {
            if layers.contains(&i) {
                change(text)
            } else {
                text.to_owned()
            }
        })
        .collect()
}

/// Every line of a layer with `e` mm of filament in place of 0.67, slow enough for any flow limit.
fn fed(e: &str) -> impl Fn(&str) -> String + '_ {
    move |layer| {
        layer
            .replace("E0.67", &format!("E{e}"))
            .replace("F3000", "F600")
    }
}

/// Two real slices with one layer at five times its filament passed: the layer was small and slow,
/// so neither the flow limit nor the filament total caught it.
#[test]
fn a_layer_with_far_too_much_plastic_fails() {
    let code = "LAYER_FLOW_EXCESS";
    assert_passes(&labelled(&[], fed("0.67")), "labelled box");
    let gcode = labelled(&[5], fed("3.35"));
    let (line, detail) = only(&gcode, code);
    let first = gcode.lines().position(|l| l.contains("E3.35")).unwrap() + 1;
    assert_eq!(line, first);
    for words in ["layer 5 (Z 1.00 mm)", "4.9 times", "flow ratio"] {
        assert!(detail.contains(words), "{detail}");
    }
    // The page puts it on that layer.
    let policy = auto_policy_from_gcode(&gcode);
    let markers = verify_and_extract_toolpath(&gcode, &policy).meta.markers;
    assert_eq!((markers[0].layer, markers[0].line), (5, first));
    // The last layer has no marker after it. Several bad layers are one finding with their number.
    only(&labelled(&[10], fed("3.35")), code);
    let r = check(&labelled(&[3, 4, 7], fed("3.35")));
    assert_eq!(r.violation_counts_by_code[code], 3);
    assert_eq!(r.violations.len(), 1);
    assert!(r.violations[0].detail.contains("2 more layers"));
}

#[test]
fn thick_lines_the_file_asks_for_still_pass() {
    // Twice the plastic is a flow ratio a person can set in Orca.
    assert_passes(&labelled(&[5], fed("1.34")), "twice");
    // One thick line of 15 mm in an ordinary layer.
    let short = |layer: &str| {
        layer.replace(
            "G1 X100 Y100 E0.67\n",
            "G1 X100 Y115 E0.17\nG1 X100 Y100 E2.5 F600\n",
        )
    };
    assert_passes(&labelled(&[5], short), "one short line");
    // A bridge is a round line as thick as the nozzle, far more than its layer is high.
    let bridge = |layer: &str| {
        fed("2.35")(layer).replace(
            ";TYPE:Inner wall\n",
            ";TYPE:Bridge\n;WIDTH:0.6\n;HEIGHT:0.6\n",
        ) + ";WIDTH:0.45\n"
    };
    assert_passes(&labelled(&[5], bridge), "bridge");
    // A purge says nothing about the part.
    let purge = |layer: &str| {
        layer.replace(
            "G1 X100 Y100 E0.67\n",
            "G1 X100 Y100 E0.67\n;TYPE:Custom\nG1 X100 Y60 F9000\nG1 X140 Y60 E6 F600\n",
        )
    };
    assert_passes(&labelled(&[5], purge), "purge");
    // Without the width there is nothing to compare with.
    let gcode = labelled(&[5], fed("3.35")).replace(";WIDTH:0.45\n", "");
    assert_passes(&gcode, "no width label");
}

/// Spiral vase mode rises by ~0.001..0.005 mm on every perimeter chord without repeating `;TYPE:`.
/// Adjacent chords on the same spiral turn must never count as a supporting layer underneath when
/// the print jumps up into open air (`E_bad_038_inair`), while continuous tapered frustums and
/// narrow cylinders must still pass.
#[test]
fn spiral_vase_printing_in_the_air_fails_while_healthy_spirals_pass() {
    let spiral_frustum = |layer_h: f64, d_bottom: f64, d_top: f64, turns: usize, jump_turn: Option<(usize, f64)>| {
        let mut g = format!(
            "; spiral_mode = 1\n; detect_overhang_wall = 1\n; layer_height = {layer_h}\n; nozzle_diameter = 0.6\n; filament_type = TPU\nG90\nM83\nG28\nM190 S50\nT0\nM109 S220\n"
        );
        let segs = 96_usize;
        let e_for = |r: f64| {
            let chord = std::f64::consts::TAU * r / segs as f64;
            (chord * 0.6 * layer_h) / 2.40528
        };
        // Layer 1 sits flat on the bed, then spiral turns climb continuously from turn 2 onward.
        g += &format!(";LAYER_CHANGE\n;Z:{layer_h:.3}\n;HEIGHT:{layer_h:.3}\n;TYPE:Outer wall\n");
        let r0 = 0.5 * d_bottom;
        let e0 = e_for(r0);
        for s in 0..=segs {
            let th = std::f64::consts::TAU * (s as f64 / segs as f64);
            let (x, y) = (135.0 + r0 * th.cos(), 135.0 + r0 * th.sin());
            if s == 0 {
                g += &format!("G1 X{x:.3} Y{y:.3} Z{layer_h:.3} F6000\nG1 F600\n");
            } else {
                g += &format!("G1 X{x:.3} Y{y:.3} E{e0:.5}\n");
            }
        }
        for turn in 2..=turns {
            let extra_z = jump_turn
                .filter(|&(jt, _)| turn >= jt)
                .map_or(0.0, |(_, dz)| dz);
            let decl_z = layer_h * turn as f64;
            g += &format!(";LAYER_CHANGE\n;Z:{decl_z:.3}\n;HEIGHT:{layer_h:.3}\n");
            if jump_turn.is_some_and(|(jt, _)| turn == jt) {
                let z_jump = layer_h * (turn - 1) as f64 + extra_z;
                g += &format!("G1 Z{z_jump:.3} F9000\nG1 F600\n");
            }
            for s in 1..=segs {
                let frac = (turn - 2) as f64 + (s as f64 / segs as f64);
                let total_turns = (turns - 1) as f64;
                let r = 0.5 * (d_bottom + (d_top - d_bottom) * (frac / total_turns));
                let e = e_for(r);
                let z = layer_h * (1.0 + frac) + extra_z;
                let th = std::f64::consts::TAU * (s as f64 / segs as f64);
                let (x, y) = (135.0 + r * th.cos(), 135.0 + r * th.sin());
                g += &format!("G1 Z{z:.3} X{x:.3} Y{y:.3} E{e:.5}\n");
            }
        }
        g
    };

    // Healthy tapered frustum (matching E_feature_vase_01) and narrow 13 mm 0.30 mm-layer cylinder (E_feature_vase_03).
    assert_passes(
        &spiral_frustum(0.18, 55.7, 37.3, 45, None),
        "healthy spiral vase frustum",
    );
    assert_passes(
        &spiral_frustum(0.30, 13.0, 13.0, 30, None),
        "healthy narrow 13 mm spiral vase cylinder",
    );

    // Mid-print Z jumps of 3.0 mm and 1.0 mm in spiral vase mode must fail with PRINTS_IN_AIR.
    for dz in [3.0, 1.0] {
        let bad = spiral_frustum(0.18, 55.7, 37.3, 45, Some((25, dz)));
        let (_, detail) = only(&bad, "PRINTS_IN_AIR");
        assert!(detail.contains("hangs in the air"), "{detail}");
    }
}
