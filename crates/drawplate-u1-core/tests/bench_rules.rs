//! Rules settled by the Rust audit and by checking 51 public U1 slices. Each test failed before
//! its fix. The programs are made up. No line comes from an owner's file.

use drawplate_u1_core::profiles::{resolve_policy_for_gcode, resolve_policy_for_plate};
use drawplate_u1_core::{
    U1GcodeVerifyReport, auto_policy_from_gcode, compute_flight_check_receipt,
    verify_and_extract_toolpath, verify_u1_gcode,
};

fn check(gcode: &str) -> U1GcodeVerifyReport {
    verify_u1_gcode(gcode, &auto_policy_from_gcode(gcode))
}

fn count(r: &U1GcodeVerifyReport, code: &str) -> usize {
    r.violation_counts_by_code.get(code).copied().unwrap_or(0)
}

fn advised(r: &U1GcodeVerifyReport, code: &str) -> usize {
    r.advisory_counts_by_code.get(code).copied().unwrap_or(0)
}

const FLOW: &str = "VOLUMETRIC_OVERFLOW";
const HOT: &str = "EXCESSIVE_TEMPERATURE";
const COLD: &str = "COLD_EXTRUSION";

/// One 100 mm line at `flow` mm3/s, laid 40 mm/s fast.
fn line_at(y: f64, flow: f64) -> String {
    let e = flow * 100.0 / 40.0 / (std::f64::consts::PI * 0.875 * 0.875);
    format!("G1 X60 Y{y} F9000\nG1 X160 Y{y} E{e:.5} F2400\n")
}

fn head(settings: &str) -> String {
    format!(
        "; nozzle_diameter = 0.4,0.4,0.4,0.4\n{settings}G28\nG90\nM83\nT0\nM109 S220\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\n"
    )
}

fn next_layer(n: usize) -> String {
    let z = 0.2 * n as f64;
    format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\n;TYPE:Outer wall\nG1 Z{z:.1} F600\n")
}

// ---------------------------------------------------------------------------------------------
// Pressure advance
// ---------------------------------------------------------------------------------------------

#[test]
fn a_loaded_calibration_is_not_restored_by_just_any_value() {
    let run = |after: &str| {
        check(&format!(
            "{}FLOW_APPLY_CALIBRATE_K EXTRUDER=0\n; WIPE_TOWER_START\nSET_PRESSURE_ADVANCE ADVANCE=0\n; WIPE_TOWER_END\n{after};TYPE:Outer wall\n{}",
            head("; filament_type = PLA\n"),
            line_at(70.0, 5.0)
        ))
    };
    for value in ["0.9", "0.02"] {
        let r = run(&format!("SET_PRESSURE_ADVANCE ADVANCE={value}\n"));
        assert_eq!(
            (count(&r, "PA_AUTHORITY_CONFLICT"), r.verdict.as_str()),
            (1, "FAIL"),
            "{value}"
        );
    }
    let r = run("FLOW_APPLY_CALIBRATE_K EXTRUDER=0\n");
    assert!(r.passed, "{:?}", r.violations);
}

#[test]
fn a_smooth_time_alone_does_not_override_a_calibration() {
    let run = |args: &str| {
        check(&format!(
            "{}FLOW_APPLY_CALIBRATE_K EXTRUDER=0\nSET_PRESSURE_ADVANCE {args}\n{}",
            head("; filament_type = PLA\n"),
            line_at(70.0, 5.0)
        ))
    };
    assert!(run("SMOOTH_TIME=0.04").passed);
    for args in ["ADVANCE=0.02 SMOOTH_TIME=0.04", "ADVANCE=oops", "ADVANCE="] {
        assert_eq!(count(&run(args), "PA_AUTHORITY_CONFLICT"), 1, "{args}");
    }
}

/// Snapmaker/OrcaSlicer#714. Whether it matters depends on a switch on the printer.
#[test]
fn pressure_advance_sent_against_the_preset_is_noted_and_counted() {
    const NOTE: &str = "PA_SENT_WHILE_OFF";
    let run = |setting: &str| {
        let sets = "SET_PRESSURE_ADVANCE ADVANCE=0.02\n".repeat(11);
        check(&format!(
            "{}{sets}{}{setting}",
            head("; filament_type = PLA;PLA\n"),
            line_at(70.0, 5.0)
        ))
    };
    let r = run("; enable_pressure_advance = 0,0\n");
    assert_eq!((r.verdict.as_str(), advised(&r, NOTE)), ("PASS", 11));
    let notes: Vec<_> = r.advisories.iter().filter(|a| a.code == NOTE).collect();
    assert_eq!(notes.len(), 1, "one clear note, not eleven");
    assert!(
        notes[0].line > 0 && notes[0].detail.contains("Flow Calibration"),
        "{}",
        notes[0].detail
    );
    for quiet in [
        "; enable_pressure_advance = 1,1\n",
        "; enable_pressure_advance = 1,0\n",
        "",
    ] {
        assert_eq!(advised(&run(quiet), NOTE), 0, "{quiet}");
    }
    // One value for two filaments only speaks for the first.
    let second = |setting: &str| {
        check(&format!(
            "{}G1 Z5 F600\nT1\nM109 S220 T1\nSET_PRESSURE_ADVANCE ADVANCE=0.02\n{setting}",
            head("; filament_type = PLA;PLA\n")
        ))
    };
    assert_eq!(advised(&second("; enable_pressure_advance = 0\n"), NOTE), 0);
    assert_eq!(
        advised(&second("; enable_pressure_advance = 0,0\n"), NOTE),
        1
    );
}

// ---------------------------------------------------------------------------------------------
// Flow
// ---------------------------------------------------------------------------------------------

#[test]
fn a_preset_never_hides_a_softer_material_in_the_file() {
    let run = |material: &str, flow: f64| {
        let g = format!(
            "; nozzle_diameter = 0.4\n; filament_type = {material}\nG28\nG90\nM83\nT0\nM109 S220\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\n{}",
            line_at(70.0, flow)
        );
        verify_u1_gcode(
            &g,
            &resolve_policy_for_gcode(&g, Some("u1-0.4-stock"), None, None).unwrap(),
        )
    };
    let r = run("TPU", 9.2);
    assert_eq!((r.verdict.as_str(), count(&r, FLOW)), ("FAIL", 1));
    assert_eq!(r.head_flow_caps_mm3_s[0], 3.5);
    assert_eq!(advised(&r, "MATERIAL_OVERRIDE"), 1);
    // Slow enough for TPU: the warning alone.
    let r = run("TPU", 3.0);
    assert_eq!(
        (r.verdict.as_str(), advised(&r, "MATERIAL_OVERRIDE")),
        ("PASS", 1)
    );
    let r = run("PLA", 9.2);
    assert_eq!(
        (r.verdict.as_str(), advised(&r, "MATERIAL_OVERRIDE")),
        ("PASS", 0)
    );
    // The file can only tighten a preset, never loosen it.
    assert!(run("ABS", 5.0).head_flow_caps_mm3_s[0] <= 15.0);
}

#[test]
fn hard_filament_gets_three_percent_and_soft_filament_gets_none() {
    let run = |material: &str, cap: f64, share: f64| {
        check(&format!(
            "{}{}; filament_max_volumetric_speed = {cap}\n",
            head(&format!("; filament_type = {material}\n")),
            line_at(70.0, cap * share)
        ))
    };
    for share in [1.015, 1.029] {
        let r = run("PLA", 10.0, share);
        assert_eq!(
            (
                r.verdict.as_str(),
                count(&r, FLOW),
                advised(&r, "FLOW_AT_LIMIT")
            ),
            ("PASS", 0, 1),
            "{share}"
        );
        let note = r
            .advisories
            .iter()
            .find(|a| a.code == "FLOW_AT_LIMIT")
            .unwrap();
        assert!(
            note.detail.contains(&format!("{:.2}", 10.0 * share)),
            "the real peak is shown: {}",
            note.detail
        );
        assert_eq!(count(&run("TPU", 3.2, share), FLOW), 1, "{share}");
    }
    assert_eq!(count(&run("PLA", 10.0, 1.035), FLOW), 1);
    assert_eq!(advised(&run("PLA", 10.0, 0.99), "FLOW_AT_LIMIT"), 0);
}

/// Snapmaker/OrcaSlicer#1068: command-line slices write one limit for every filament.
#[test]
fn one_limit_for_two_filaments_leaves_the_second_unknown() {
    const NOTE: &str = "FLOW_LIMIT_NOT_IN_FILE";
    let run = |materials: &str, limits: &str, flow: f64| {
        check(&format!(
            "{}G1 Z5 F600\nT1\nM109 S220 T1\n;TYPE:Outer wall\nG1 X60 Y80 Z0.2 F9000\n{}; filament_max_volumetric_speed = {limits}\n",
            head(&format!("; filament_type = {materials}\n")),
            line_at(80.0, flow)
        ))
    };
    let r = run("PLA;PLA", "12", 20.0);
    assert_eq!(
        (r.verdict.as_str(), count(&r, FLOW), advised(&r, NOTE)),
        ("INCOMPLETE", 0, 1),
        "{:?}",
        r.violations
    );
    assert!(
        r.advisories
            .iter()
            .any(|a| a.code == NOTE && a.detail.contains("Head 2") && a.detail.contains("20.0"))
    );
    // Nothing Snapmaker publishes for PLA goes this fast.
    assert_eq!(count(&run("PLA;PLA", "12", 24.0), FLOW), 1);
    // Ordinary speed needs no note. A list with both limits, soft and filled filament stay strict.
    let r = run("PLA;PLA", "12", 14.0);
    assert!(r.passed && advised(&r, NOTE) == 0);
    assert_eq!(count(&run("PLA;PLA", "12,12", 20.0), FLOW), 1);
    assert_eq!(count(&run("PLA;TPU", "12", 9.0), FLOW), 1);
    assert_eq!(count(&run("PLA;PLA-CF", "12", 20.0), FLOW), 1);
}

/// The archive around such a slice keeps the whole list. A filament neither of them names stays unknown.
#[test]
fn the_archive_gives_the_flow_limits_the_gcode_leaves_out() {
    const NOTE: &str = "FLOW_LIMIT_NOT_IN_FILE";
    let two_heads = |in_gcode: &str, flow: f64| {
        format!(
            "{}G1 Z5 F600\nT1\nM109 S220 T1\n;TYPE:Outer wall\nG1 X60 Y80 Z0.2 F9000\n{}; filament_max_volumetric_speed = {in_gcode}\n",
            head("; filament_type = PLA;PLA\n"),
            line_at(80.0, flow)
        )
    };
    let run = |gcode: &str, in_archive: &str| {
        let project = format!(
            r#"{{"printer_model":"Snapmaker U1","filament_max_volumetric_speed":[{in_archive}]}}"#
        );
        let zip = drawplate_3mf::write_pkzip_stored_bytes(&[
            ("Metadata/plate_1.gcode", gcode.as_bytes()),
            ("Metadata/project_settings.config", project.as_bytes()),
        ]);
        let (plate_gcode, plate) = drawplate_3mf::sliced::selected_gcode(&zip, None).unwrap();
        let text = std::str::from_utf8(&plate_gcode).unwrap();
        let policy = resolve_policy_for_plate(text, None, None, None, Some(&plate)).unwrap();
        let report = verify_u1_gcode(text, &policy);
        let receipt = compute_flight_check_receipt(text.as_bytes(), &policy, &report).receipt_id;
        (report, receipt)
    };
    let slice = two_heads("12", 20.0);
    let (r, _) = run(&slice, r#""12","20""#);
    assert_eq!(
        (r.verdict.as_str(), advised(&r, NOTE)),
        ("PASS", 0),
        "{:?} {:?}",
        r.violations,
        r.advisories
    );
    assert_eq!(r.head_flow_caps_mm3_s[..2], [12.0, 20.0]);
    // The archive's limit is a limit: faster than it fails, also below Drawplate's usual 15.
    assert_eq!(count(&run(&slice, r#""12","18""#).0, FLOW), 1);
    assert_eq!(
        count(&run(&two_heads("12", 14.0), r#""12","10""#).0, FLOW),
        1
    );
    // No number for Head 2, or an archive that contradicts the G-code: still unknown, never guessed.
    for no_help in [r#""12""#, r#""12","nil""#, r#""12","0""#, r#""15","20""#] {
        let (r, _) = run(&slice, no_help);
        assert_eq!(
            (r.verdict.as_str(), advised(&r, NOTE)),
            ("INCOMPLETE", 1),
            "{no_help}"
        );
    }
    // G-code that lists every limit is the authority, and its receipt is that of the loose file.
    let full = two_heads("12,12", 20.0);
    let (r, receipt) = run(&full, r#""12","20""#);
    assert_eq!(count(&r, FLOW), 1);
    let policy = auto_policy_from_gcode(&full);
    assert_eq!(
        receipt,
        compute_flight_check_receipt(full.as_bytes(), &policy, &verify_u1_gcode(&full, &policy))
            .receipt_id
    );
}

// ---------------------------------------------------------------------------------------------
// Bed heat
// ---------------------------------------------------------------------------------------------

#[test]
fn pla_may_have_a_70_c_bed_on_the_first_layer_only() {
    let run = |material: &str, first: u32, later: &str| {
        check(&format!(
            "M190 S{first}\n{}{}{later}{}{}",
            head(&format!("; filament_type = {material}\n")),
            line_at(70.0, 5.0),
            next_layer(2),
            line_at(70.0, 5.0)
        ))
    };
    let r = run("PLA", 70, "M140 S65\n");
    assert!(r.passed, "{:?}", r.violations);
    for (material, first, later) in [
        ("PLA", 70, ""),
        ("PLA", 70, "M140 S66\n"),
        ("PLA", 71, "M140 S65\n"),
        ("TPU", 70, "M140 S65\n"),
        ("PVA", 71, "M140 S65\n"),
    ] {
        assert!(
            count(&run(material, first, later), HOT) > 0,
            "{material} {first} {later}"
        );
    }
    // Without layer markers nothing shows where the first layer ends.
    let plain = format!(
        "; filament_type = PLA\n; nozzle_diameter = 0.4\nG28\nG90\nM83\nT0\nM190 S70\nM109 S220\nG1 X60 Y60 Z0.2 F9000\n{}M140 S65\n",
        line_at(70.0, 5.0)
    );
    assert!(count(&check(&plain), HOT) > 0);
}

#[test]
fn pctg_may_have_a_100_c_bed_and_petg_may_not() {
    let run = |material: &str, bed: u32| {
        check(&format!(
            "M190 S{bed}\n{}{}",
            head(&format!("; filament_type = {material}\n")).replace("S220", "S250"),
            line_at(70.0, 5.0)
        ))
    };
    assert!(run("PCTG", 100).passed, "{:?}", run("PCTG", 100).violations);
    for (material, bed) in [("PCTG", 101), ("PETG", 86), ("PETG", 100), ("PETG-CF", 100)] {
        assert!(count(&run(material, bed), HOT) > 0, "{material} {bed}");
    }
    // A PETG head on the same bed still sets the limit.
    let both = format!(
        "M190 S100\n{}{}G1 Z5 F600\nT1\nM109 S250 T1\n;TYPE:Outer wall\nG1 X60 Y80 Z0.2 F9000\n{}",
        head("; filament_type = PCTG;PETG\n").replace("S220", "S250"),
        line_at(70.0, 5.0),
        line_at(80.0, 5.0)
    );
    assert!(count(&check(&both), HOT) > 0);
}

#[test]
fn a_material_that_never_comes_near_the_bed_only_gets_a_note() {
    const NOTE: &str = "BED_HOT_FOR_LATER_MATERIAL";
    let run = |z: f64, first_layer: &str| {
        let mut g = format!(
            "M190 S80\n{}{}{first_layer}",
            head("; filament_type = PETG;PLA\n").replace("S220", "S250"),
            line_at(70.0, 5.0)
        );
        let layers = (z / 0.2).round() as usize;
        for n in 2..=layers {
            g += &next_layer(n);
            g += &line_at(70.0, 5.0);
        }
        check(
            &(g + &format!(
                "G1 Z{} F600\nT1\nM109 S220 T1\n;TYPE:Support interface\nG1 X60 Y70 F9000\nG1 Z{z:.1} F600\n{}",
                z + 3.0,
                line_at(70.0, 5.0)
            )),
        )
    };
    let r = run(2.2, "");
    assert_eq!(
        (r.verdict.as_str(), count(&r, HOT), advised(&r, NOTE)),
        ("PASS", 0, 1),
        "{:?}",
        r.violations
    );
    // Low down, or even one purge line on the bed, and it counts in full.
    assert!(count(&run(0.8, ""), HOT) > 0);
    let purge = "G1 Z5 F600\nT1\nM109 S220 T1\n;TYPE:Prime tower\nG1 X60 Y90 Z0.2 F9000\nG1 X90 E1 F1200\nG1 Z5 F600\nT0\n;TYPE:Outer wall\nG1 X60 Y75 Z0.2 F9000\n";
    assert!(count(&run(2.2, purge), HOT) > 0);
}

// ---------------------------------------------------------------------------------------------
// Tools above T3
// ---------------------------------------------------------------------------------------------

/// `first` prints two layers, then T4 takes over with its own heat.
fn five_filaments(
    first: usize,
    extra_tools: &str,
    heat: &str,
    flow: f64,
    settings: &str,
) -> String {
    let start = head("; filament_type = PETG;PETG;TPU;PETG;PLA\n; filament_max_volumetric_speed = 7.5,7.5,3,7.5,12\n")
        .replace("T0\nM109 S220", &format!("T{first}\nM109 S245 T{first}"));
    format!(
        "{start}{}{extra_tools}{}{}G1 E-1 F1800\nG1 Z5 F600\n{heat}T4\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=4\n;TYPE:Outer wall\nG1 X60 Y80 F9000\nG1 Z0.4 F600\n{}\
        G1 Z5 F600\nM104 S70 T4\nT{first}\nM109 S245 T{first}\n;TYPE:Outer wall\nG1 X60 Y90 F9000\nG1 Z0.4 F600\nG1 E1 F1800\n{}{settings}",
        line_at(70.0, 5.0),
        next_layer(2),
        line_at(70.0, 5.0),
        line_at(80.0, flow),
        line_at(90.0, 5.0)
    )
}

const UNMAPPED: &str = "TOOL_HEAD_NOT_KNOWN";
const FIVE_USED: &str = "; filament used [g] = 0.00, 9.00, 0.00, 0.00, 2.00\n";

#[test]
fn a_fifth_filament_gets_one_note_instead_of_a_flood_of_alarms() {
    let g = five_filaments(1, "", "M109 S220 T4\n", 11.0, FIVE_USED);
    let r = check(&g);
    // T4 prints PLA at 11 mm3/s, over the 7.5 of T1's PETG but under its own 12.
    assert_eq!(
        (r.verdict.as_str(), r.total_violation_count),
        ("INCOMPLETE", 0),
        "{:?}",
        r.violations
    );
    assert_eq!(advised(&r, UNMAPPED), 1);
    assert_eq!(
        (
            r.toolchange_count,
            r.head_polymers[0].as_str(),
            r.head_flow_caps_mm3_s[0]
        ),
        (2, "PLA", 12.0)
    );
    assert!(r.heads[0].used && r.heads[1].used && !r.heads[2].used);

    // Its own heat and flow are still checked.
    assert!(
        count(
            &check(&five_filaments(1, "", "M109 S150 T4\n", 11.0, FIVE_USED)),
            COLD
        ) > 0
    );
    assert!(
        count(
            &check(&five_filaments(
                1,
                "",
                "",
                11.0,
                &FIVE_USED.replace("2.00", "0.00")
            )),
            COLD
        ) > 0
    );
    assert_eq!(
        count(
            &check(&five_filaments(1, "", "M109 S220 T4\n", 14.0, FIVE_USED)),
            FLOW
        ),
        1
    );
    // So is where it goes.
    let low = g.replace(
        "G1 X60 Y80 F9000\nG1 Z0.4",
        "G1 Z0.1 F600\nG1 X60 Y80 F9000\nG1 X60 Y60\nG1 Z0.4",
    );
    assert!(count(&check(&low), "TRAVEL_THROUGH_DEPOSITED_PART") > 0);
}

/// Some editors start a file with a byte order mark. The list right behind it still counts.
#[test]
fn a_byte_order_mark_does_not_hide_the_fifth_filament() {
    let list = "; filament_type = PETG;PETG;TPU;PETG;PLA\n";
    let g = five_filaments(1, "", "M109 S220 T4\n", 11.0, FIVE_USED);
    let rest = g.replacen(list, "", 1);
    for mark in ["", "\u{feff}"] {
        let r = check(&format!("{mark}{list}{rest}"));
        assert_eq!(
            (
                r.verdict.as_str(),
                r.total_violation_count,
                advised(&r, UNMAPPED)
            ),
            ("INCOMPLETE", 0, 1),
            "{mark:?} {:?}",
            r.violations
        );
        assert_eq!(r.head_polymers[0], "PLA", "{mark:?}");
    }
}

#[test]
fn a_fifth_filament_with_no_free_head_is_not_guessed_at() {
    // T0 to T3 all print, so T4 has to share a head and nobody knows which one.
    let mut others = String::new();
    for (tool, heat) in [(1, 245), (2, 225), (3, 245)] {
        others += &format!(
            "G1 Z5 F600\nT{tool}\nM109 S{heat} T{tool}\n;TYPE:Outer wall\nG1 X60 Y{0} F9000\nG1 Z0.2 F600\n{1}",
            100 + 10 * tool,
            line_at((100 + 10 * tool) as f64, 2.0)
        );
    }
    others += "G1 Z5 F600\nT0\nM109 S245 T0\n;TYPE:Outer wall\nG1 X60 Y75 F9000\nG1 Z0.2 F600\n";
    let g = five_filaments(
        0,
        &others,
        "M109 S220 T4\n",
        11.0,
        "; filament used [g] = 1.00, 1.00, 1.00, 1.00, 2.00\n",
    );
    // TPU and PETG on one first layer is a fault of its own, with or without a fifth filament.
    assert_eq!(count(&check(&g), "IMPOSSIBLE_BED_WINDOW"), 1);
    let r = check(&g.replace("PETG;TPU;PETG", "PETG;PETG;PETG"));
    assert_eq!(
        (
            r.verdict.as_str(),
            r.total_violation_count,
            advised(&r, UNMAPPED)
        ),
        ("INCOMPLETE", 0, 1),
        "{:?}",
        r.violations
    );
    assert_eq!(r.toolchange_count, 6);
}

#[test]
fn a_mapping_in_the_file_is_followed_but_never_a_clean_pass() {
    let map = "SET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=4 MAP_EXTRUDER=3\n";
    let r = check(&format!(
        "{map}{}",
        five_filaments(1, "", "M109 S220 T4\n", 11.0, FIVE_USED)
    ));
    assert!(r.heads[3].used && !r.heads[0].used && r.head_polymers[3] == "PLA");
    // The firmware refuses this command while a file prints.
    assert_eq!(
        (r.verdict.as_str(), advised(&r, UNMAPPED)),
        ("INCOMPLETE", 0)
    );
}

#[test]
fn a_tool_the_file_does_not_list_is_still_an_error() {
    for bad in [
        "T4",
        "T5",
        "M104 S200 T4",
        "SM_PRINT_PREEXTRUDE_FILAMENT INDEX=4",
        "T-1",
        "T4 A0",
    ] {
        let r = check(&format!(
            "{}{bad}\n{}",
            head("; filament_type = PLA;PLA;PLA;PLA\n"),
            line_at(70.0, 5.0)
        ));
        assert!(count(&r, "INVALID_TOOL_INDEX") > 0, "{bad}");
    }
    let r = check(&five_filaments(
        1,
        "T5\n",
        "M109 S220 T4\n",
        11.0,
        FIVE_USED,
    ));
    assert_eq!(count(&r, "INVALID_TOOL_INDEX"), 1);
}

// ---------------------------------------------------------------------------------------------
// Printer commands
// ---------------------------------------------------------------------------------------------

#[test]
fn the_two_print_options_are_known_and_nothing_near_them_is() {
    let run = |before: &str, after: &str| {
        check(&format!(
            "{before}{}{}{after}",
            head("; filament_type = PLA\n"),
            line_at(70.0, 5.0)
        ))
    };
    for name in ["SET_PRINT_AUTO_BED_LEVELING", "SET_TIME_LAPSE_CAMERA"] {
        for on in ["0", "1"] {
            assert!(run(&format!("{name} ENABLE={on}\n"), "").passed, "{name}");
        }
        for odd in [
            format!("{name}\n"),
            format!("{name} ENABLE=2\n"),
            format!("{name} ENABLE=1 Z=5\n"),
            format!("{name}_NOW ENABLE=1\n"),
            format!("{name} DISABLE=1\n"),
        ] {
            assert_eq!(run(&odd, "").verdict, "INCOMPLETE", "{odd}");
        }
        assert_eq!(
            run("", &format!("{name} ENABLE=1\n")).verdict,
            "INCOMPLETE",
            "after printing has begun"
        );
    }
}

#[test]
fn a_heater_command_nobody_documents_is_never_waved_through() {
    for name in ["INNER_SET_EXTRUDER_TEMP", "INNER_EXTRUDER_PREHEAT"] {
        let run = |args: &str| {
            check(&format!(
                "{}{name} {args}\n{}",
                head("; filament_type = PLA\n"),
                line_at(70.0, 5.0)
            ))
        };
        for args in ["", "T=0 S=220", "EXTRUDER=0 TEMP=220", "FOO=1"] {
            let r = run(args);
            assert_eq!(
                (r.verdict.as_str(), r.unknown_macros_seen),
                ("INCOMPLETE", vec![name.to_owned()]),
                "{args}"
            );
        }
        assert!(count(&run("T=0 S=500"), HOT) > 0);
        assert!(count(&run("S=60"), COLD) > 0, "the active head was cooled");
    }
}

// ---------------------------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------------------------

#[test]
fn every_note_is_counted_even_when_only_a_sample_is_listed() {
    let waits = "M109 S220\n".repeat(31);
    let r = check(&format!(
        "{}{waits}{}",
        head("; filament_type = PLA\n").replace(
            "G1 X60 Y60 Z0.2 F9000\n",
            "G1 X60 Y60 Z0.2 F9000\nM109 S220\n"
        ),
        line_at(70.0, 5.0)
    ));
    let listed = r
        .advisories
        .iter()
        .filter(|a| a.code == "REDUNDANT_M109_WAIT")
        .count();
    assert_eq!((listed, advised(&r, "REDUNDANT_M109_WAIT")), (8, 31));
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["advisoryCountsByCode"]["REDUNDANT_M109_WAIT"], 31);
}

/// The start-up purge and a prime tower that lags one layer behind both print lower than the part.
#[test]
fn a_purge_line_or_a_low_tower_does_not_set_a_layers_height() {
    let purge = "M109 S220\nG1 X20 Y10 Z0.15 F9000\nG1 X60 Y10 E3 F1200\n;LAYER_CHANGE\n";
    let mut g = head("; filament_type = PLA\n").replacen("M109 S220\n;LAYER_CHANGE\n", purge, 1)
        + &line_at(70.0, 5.0);
    for n in 2..=4 {
        let tower = format!(
            "; WIPE_TOWER_START\n;TYPE:Prime tower\nG1 X200 Y200 F9000\nG1 Z{:.1} F600\nG1 X215 Y200 E0.5 F3000\n; WIPE_TOWER_END\n",
            0.2 * (n - 1) as f64
        );
        g += &format!(
            "{0}{tower}G1 Z{1:.1} F600\n;TYPE:Outer wall\n{2}",
            next_layer(n),
            0.2 * n as f64,
            line_at(70.0, 5.0)
        );
    }
    let heights = verify_and_extract_toolpath(&g, &auto_policy_from_gcode(&g))
        .meta
        .layer_z_mm;
    assert_eq!(heights, [0.2, 0.4, 0.6, 0.8]);
}

/// Orca also turns pressure advance to zero for the purge on the prime tower. That is not #714.
#[test]
fn a_tower_reset_is_not_called_the_pressure_advance_bug() {
    let run = |value: &str| {
        let tower = format!(
            "; WIPE_TOWER_START\n;TYPE:Prime tower\nSET_PRESSURE_ADVANCE ADVANCE={value}\n; WIPE_TOWER_END\n;TYPE:Outer wall\n"
        );
        let g = format!(
            "{}{tower}{}; enable_pressure_advance = 0,0\n",
            head("; filament_type = PLA;PLA\n"),
            line_at(70.0, 5.0)
        );
        advised(&check(&g), "PA_SENT_WHILE_OFF")
    };
    assert_eq!((run("0"), run("0.0200")), (0, 1));
}

#[test]
fn each_preview_layer_shows_its_own_height() {
    let mut g = head("; filament_type = PLA\n") + &line_at(70.0, 5.0);
    for n in 2..=6 {
        // Orca travels at the old height before it steps up.
        g += &format!(
            ";LAYER_CHANGE\n;Z:{0:.1}\n;HEIGHT:0.2\nG1 X60 Y65 F9000\nG1 Z{0:.1} F600\n;TYPE:Outer wall\n{1}",
            0.2 * n as f64,
            line_at(70.0, 5.0)
        );
    }
    let heights = verify_and_extract_toolpath(&g, &auto_policy_from_gcode(&g))
        .meta
        .layer_z_mm;
    assert_eq!(heights, [0.2, 0.4, 0.6, 0.8, 1.0, 1.2]);
}

// ---------------------------------------------------------------------------------------------
// First layer and prime tower (ruleset 5)
// ---------------------------------------------------------------------------------------------

/// Two parts from X 60 to 160 and Y 60 to 70, and a tower line at Y 65 on layer 1.
fn two_parts_and_tower(mesh: &str, from: f64, to: f64) -> U1GcodeVerifyReport {
    check(&format!(
        "; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA\n\
         EXCLUDE_OBJECT_DEFINE NAME=a CENTER=75,65 POLYGON=[[60,60],[90,60],[90,70],[60,70],[60,60]]\n\
         EXCLUDE_OBJECT_DEFINE NAME=b CENTER=150,65 POLYGON=[[140,60],[160,60],[160,70],[140,70]]\n\
         G28\n{mesh}G90\nM83\nT0\nM109 S220\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\nG1 X160 Y60 E3 F1800\n\
         ; WIPE_TOWER_START\n;TYPE:Prime tower\nG1 X{from} Y65 F9000\nG1 X{to} E0.5 F1800\n; WIPE_TOWER_END\n"
    ))
}

#[test]
fn a_tower_outside_the_probed_area_is_noted_with_its_overhang() {
    const NOTE: &str = "PRIME_TOWER_OUTSIDE_MESH";
    const ADAPTIVE: &str = "BED_MESH_CALIBRATE PROBE_COUNT=11,11\n";
    let r = two_parts_and_tower(ADAPTIVE, 165.0, 175.0);
    assert!(r.passed, "{:?}", r.violations);
    assert_eq!(advised(&r, NOTE), 1);
    let tower = r.layer1_tower_bounds_mm.unwrap();
    let over = tower[2] - 160.0;
    assert!((15.0..16.0).contains(&over), "{over}");
    let said = &r.advisories.iter().find(|a| a.code == NOTE).unwrap().detail;
    for part in [
        format!("{over:.1} mm past the right side"),
        format!("lower wipe_tower_x by at least {over:.1} mm"),
        "X=[60.0..160.0] Y=[60.0..70.0]".into(),
    ] {
        assert!(said.contains(&part), "{part}: {said}");
    }
    assert!(!said.contains("wipe_tower_y"), "{said}");
    // The parts' own box, which the bed mesh rule reads, does not grow by the tower.
    assert!(r.layer1_bounds_mm.unwrap()[2] < 161.0);
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["layer1TowerBoundsMm"][2], tower[2]);

    let left = two_parts_and_tower(ADAPTIVE, 40.0, 50.0);
    let said = &left.advisories.iter().find(|a| a.code == NOTE).unwrap().detail;
    assert!(said.contains("raise wipe_tower_x"), "{said}");

    for (mesh, from, to, why) in [
        (ADAPTIVE, 100.0, 110.0, "between the parts"),
        (ADAPTIVE, 150.0, 160.5, "less than a millimetre past"),
        (
            "BED_MESH_CALIBRATE MESH_MIN=5,5 MESH_MAX=260,260\n",
            165.0,
            175.0,
            "the file sets the area",
        ),
        ("", 165.0, 175.0, "no mesh"),
    ] {
        let r = two_parts_and_tower(mesh, from, to);
        assert_eq!(advised(&r, NOTE), 0, "{why}");
    }
}

#[test]
fn a_first_layer_line_under_119_percent_is_noted() {
    for (nozzle, width, notes) in [
        ("0.4", "0.45", 1),
        ("0.4", "0.47", 1),
        ("0.4", "0.476", 0),
        ("0.4", "0.5", 0),
        // 113% of 0.6 mm was enough before: 0.68.
        ("0.6", "0.68", 1),
        ("0.6", "0.72", 0),
    ] {
        let settings =
            format!("; filament_type = PLA\n; initial_layer_line_width = {width}\n");
        let g = head(&settings).replace("0.4,0.4,0.4,0.4", nozzle) + &line_at(70.0, 5.0);
        let r = check(&g);
        assert_eq!(advised(&r, "WEAK_PEI_SQUISH"), notes, "{nozzle} {width}");
        assert!(r.passed, "{:?}", r.violations);
    }
}

#[test]
fn twenty_small_parts_without_a_brim_are_noted() {
    const NOTE: &str = "MANY_SMALL_PARTS_NO_BRIM";
    // `head` names the first outer wall.
    let run = |walls: usize, brim: &str| {
        let mut g = head("; filament_type = PLA\n") + "G1 X64 E0.13 F1800\n";
        for i in 1..walls {
            let (x, y) = (60 + 10 * (i % 5), 60 + 10 * (i / 5));
            g += &format!(
                "G1 X{x} Y{y} F9000\n;TYPE:Outer wall\nG1 X{} E0.13 F1800\n",
                x + 4
            );
        }
        // Outer walls higher up are not more parts.
        g += &(next_layer(2) + "G1 X60 Y60 F9000\nG1 X64 E0.13 F1800\n");
        check(&(g + brim))
    };
    let r = run(20, "; brim_type = no_brim\n");
    assert_eq!(advised(&r, NOTE), 1);
    assert!(r.passed, "{:?}", r.violations);
    let said = &r.advisories.iter().find(|a| a.code == NOTE).unwrap().detail;
    assert!(said.contains("20 separate outer walls"), "{said}");
    for (walls, brim) in [
        (19, "; brim_type = no_brim\n"),
        (20, "; brim_type = outer_only\n"),
        (20, "; brim_type = auto_brim\n"),
        (20, ""),
    ] {
        assert_eq!(advised(&run(walls, brim), NOTE), 0, "{walls} {brim}");
    }
}

/// Stock four-head slices put the tower up to 1.93 mm past Y 271, and they print.
#[test]
fn only_the_tower_may_reach_a_little_past_the_back_edge() {
    const NOTE: &str = "PRIME_TOWER_PAST_EDGE";
    const OUT: &str = "OUT_OF_ENVELOPE";
    let run = |moves: &str| {
        let r = check(&format!(
            "{}{}{moves}",
            head("; filament_type = PLA\n"),
            line_at(70.0, 5.0)
        ));
        (advised(&r, NOTE), count(&r, OUT), r)
    };
    let tower = |moves: &str| {
        format!(
            "G1 X100 Y260 F9000\n; WIPE_TOWER_START\n;TYPE:Prime tower\n{moves}; WIPE_TOWER_END\n"
        )
    };
    let edge = tower("G1 Y272.9 E0.5 F1800\nG1 X110 E0.4\nG1 Y265 E0.3\n");
    let (notes, out, r) = run(&edge);
    assert_eq!((notes, out), (1, 0), "{:?}", r.violations);
    assert!(r.passed);
    let said = &r.advisories.iter().find(|a| a.code == NOTE).unwrap().detail;
    assert!(
        said.contains("1.90 mm past Y 271") && said.contains("wipe_tower_y"),
        "{said}"
    );
    // The head may come back from there, but not go further out or print on the way.
    let ends_out = tower("G1 Y272.9 E0.5 F1800\n");
    for (after, out) in [
        ("G1 X100 Y200 F9000\n", 0),
        ("G1 X100 Y273.2 F9000\n", 1),
        ("G1 X110 Y272 E0.4 F1800\n", 1),
    ] {
        let (notes, got, _) = run(&format!("{ends_out}{after}"));
        assert_eq!((notes, got), (1, out), "{after}");
    }
    for (moves, why) in [
        (tower("G1 Y273.6 E0.5 F1800\nG1 Y265 F9000\n"), "past the slack"),
        (tower("G1 X273 E0.5 F1800\nG1 X200 F9000\n"), "X"),
        (tower("G1 Y-1 F9000\nG1 Y10 F9000\n"), "the front edge"),
        (
            "G1 X100 Y265 F9000\n;TYPE:Outer wall\nG1 Y272 E0.3 F1800\n".to_owned(),
            "the part",
        ),
        ("G1 X100 Y272 F9000\n".to_owned(), "a travel"),
    ] {
        let (notes, out, _) = run(&moves);
        assert!(notes == 0 && out > 0, "{why}: {notes} {out}");
    }
}

/// Carbon B2: an undeclared secondary head extruding strictly inside the rounding margin above
/// Snapmaker's published ceiling must still emit FLOW_LIMIT_NOT_IN_FILE and never return PASS.
#[test]
fn undeclared_secondary_head_inside_rounding_margin_is_still_incomplete() {
    let g = format!(
        "{}T1\nM109 S220\n{}",
        head("; filament_type = TPU;PLA\n; filament_max_volumetric_speed = 3.5\n"),
        line_at(70.0, 22.3)
    );
    let r = check(&g);
    assert_eq!(r.verdict, "INCOMPLETE", "{:?}", r.violations);
    assert!(!r.passed);
    assert!(
        advised(&r, "FLOW_LIMIT_NOT_IN_FILE") > 0,
        "{:?}",
        r.advisories
    );
}

/// Carbon M1: a mid-print 70 C PLA bed command with no following extrusion must NOT inherit the
/// Layer-1 exemption.
#[test]
fn mid_print_pla_bed_command_without_extrusion_fails() {
    let mut g = head("; filament_type = PLA\n") + "M190 S65\n" + &line_at(70.0, 5.0);
    g += &next_layer(2);
    g += "M190 S70\nG4 P1000\nM140 S60\n";
    let r = check(&g);
    assert_eq!(r.verdict, "FAIL", "{:?}", r.violations);
    assert!(
        count(&r, "EXCESSIVE_TEMPERATURE") >= 1,
        "{:?}",
        r.violations
    );
}
