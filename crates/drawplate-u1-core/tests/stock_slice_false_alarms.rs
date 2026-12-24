//! Stock Snapmaker slices that Drawplate used to fail, reduced to the lines that did it.
//! Each rule is paired with the nearest file that must still fail.

use drawplate_u1_core::profiles::resolve_policy_for_gcode;
use drawplate_u1_core::{U1GcodeVerifyReport, auto_policy_from_gcode, verify_u1_gcode};

const FLOW: &str = "VOLUMETRIC_OVERFLOW";
const COLD: &str = "COLD_EXTRUSION";

fn check(gcode: &str) -> U1GcodeVerifyReport {
    verify_u1_gcode(gcode, &auto_policy_from_gcode(gcode))
}

fn count(r: &U1GcodeVerifyReport, code: &str) -> usize {
    r.violation_counts_by_code.get(code).copied().unwrap_or(0)
}

/// One printed line at a safe flow, then `rest`.
fn part(rest: &str) -> String {
    format!(
        "; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\nG28\nG90\nM83\nT0\nM109 S220\n\
         ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\nG1 X160 Y60 E3 F1800\n{rest}"
    )
}

/// The wipe from a stock Snapmaker Orca 2.4.3 PLA Silk slice. Its pieces add up to 0.19999 mm.
const SHORT_WIPE: &str = "G1 X159.985 E-.00746 F1800\nG1 X159.85 E-.01346\nG1 X158.06 E-.17907\n";

#[test]
fn a_last_digit_left_over_from_a_short_retraction_is_not_flow() {
    let r = check(&part(&format!("{SHORT_WIPE}G1 E.2 F1800\n")));
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    // A real extra push at the same speed is still flow.
    for push in [".2001", ".3"] {
        assert_eq!(
            count(
                &check(&part(&format!("{SHORT_WIPE}G1 E{push} F1800\n"))),
                FLOW
            ),
            1,
            "{push}"
        );
    }
}

/// Orca's "Extra length on restart". The lines are from a stock 0.6 mm PLA slice with it set to 0.02:
/// 1.4 mm back in two pieces, 1.42 mm forward.
#[test]
fn a_restart_extra_the_file_declares_is_not_flow() {
    let run = |push: &str, settings: &str| {
        check(&part(&format!(
            "G1 X150 E-.85714 F1800\nG1 E-.54286\nG1 E{push} F1800\nG1 X100 E1.5 F1800\n{settings}"
        )))
    };
    const DECLARED: &str = "; retract_restart_extra = 0.02,0.02,0.02,0.02\n";
    let r = run("1.42", DECLARED);
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    // A filament can set its own value. Orca then lists both, and `nil` leaves the printer's alone.
    for settings in [
        "; filament_retract_restart_extra = 0.02,0.02,0.02,0.02\n; retract_restart_extra = 0,0,0,0\n",
        "; filament_retract_restart_extra = nil,nil,nil,nil\n; retract_restart_extra = 0.02,0.02,0.02,0.02\n",
    ] {
        let r = run("1.42", settings);
        assert_eq!(r.verdict, "PASS", "{settings}: {:?}", r.violations);
    }
    // More than declared, not declared, declared for another head, or for tool changes only: flow.
    for (push, settings) in [
        (
            "1.42",
            "; filament_retract_restart_extra = 0,0,0,0\n; retract_restart_extra = 0.02,0.02,0.02,0.02\n",
        ),
        (
            "1.42",
            "; filament_retract_restart_extra = nil,nil,nil,nil\n; retract_restart_extra = 0,0,0,0\n",
        ),
        ("1.43", DECLARED),
        ("1.42", ""),
        ("1.42", "; retract_restart_extra = 0,0,0,0\n"),
        ("1.42", "; retract_restart_extra = 0,0.02,0.02,0.02\n"),
        (
            "1.42",
            "; retract_restart_extra_toolchange = 0.02,0.02,0.02,0.02\n",
        ),
    ] {
        assert_eq!(count(&run(push, settings), FLOW), 1, "{push} {settings}");
    }
    // A setting is no way to hide a push behind a pull-back that hardly happened.
    let hidden = check(&(part(&"G1 E-.001 F1800\nG1 E.021 F1800\n".repeat(20)) + DECLARED));
    assert_eq!(count(&hidden, FLOW), 20);
    // The nozzle still has to be hot.
    let cold = check(&(part("G1 E-1 F1800\nM104 S0\nM109 S100\nG1 E1.02 F1800\n") + DECLARED));
    assert!(count(&cold, COLD) > 0, "{:?}", cold.violations);
    // Orca's filament total leaves the extra out. Here it is 2 mm on 203, which is not a changed file.
    let r = check(&restarts("0.02", 1.0, "; filament used [mm] = 203.0\n"));
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
}

/// 100 lines of `line_mm` of filament there and back, on 10 different heights and places, each pair
/// after a 1 mm retraction that is undone with `extra` on top, as `retract_restart_extra` asks for.
fn restarts(extra: &str, line_mm: f64, footer: &str) -> String {
    let push = 1.0 + extra.parse::<f64>().unwrap();
    let moves: String = (0..100)
        .map(|i| {
            let (y, z) = (
                60.0 + 0.4 * f64::from(i % 10),
                0.2 + 0.2 * f64::from(i / 10),
            );
            format!(
                "G1 E-1 F1800\nG1 X160 Y{y:.1} Z{z:.1} F9000\nG1 E{push:.5} F1800\n\
                 G1 X100 E{line_mm} F1800\nG1 X160 E{line_mm}\n"
            )
        })
        .collect();
    part(&moves) + &format!("; retract_restart_extra = {extra},{extra},{extra},{extra}\n{footer}")
}

/// A setting typed as 0.8 instead of 0.02 is declared too, but it pushes out 80 mm nobody asked for.
#[test]
fn a_declared_restart_extra_may_not_add_up_to_a_changed_print() {
    let code = "FILAMENT_AMOUNT_MISMATCH";
    for (extra, line_mm, footer) in [
        ("0.8", 1.0, "; filament used [mm] = 203.0\n"),
        // The same with no total to compare with, and with two that disagree.
        ("0.8", 1.0, ""),
        (
            "0.8",
            1.0,
            "; filament used [mm] = 203.0\n; filament used [mm] = 300.0\n",
        ),
        // 2 mm on 43 mm is 4.7%.
        ("0.02", 0.2, "; filament used [mm] = 43.0\n"),
        // The extra does not make up for lines that are missing: 203 mm of 230, and 20 mm extra.
        ("0.2", 1.0, "; filament used [mm] = 230.0\n"),
        // E01: nor does a small shortfall make up for the extra. 7 mm on 208 is 3.4%.
        ("0.07", 1.0, "; filament used [mm] = 208.0\n"),
    ] {
        let r = check(&restarts(extra, line_mm, footer));
        assert_eq!(r.verdict, "FAIL", "{extra} {footer}");
        assert_eq!(
            r.violation_counts_by_code.iter().collect::<Vec<_>>(),
            [(&code.to_string(), &1)],
            "{extra} {footer}: {:?}",
            r.violations
        );
    }
    // The message names the setting, so the person knows what to change.
    let r = check(&restarts("0.8", 1.0, "; filament used [mm] = 203.0\n"));
    let message = &r.violations[0].detail;
    assert!(message.contains("Extra length on restart"), "{message}");
    assert!(message.contains("80.0 mm"), "{message}");
    // Nothing is said about a small one, with or without a total.
    for footer in ["; filament used [mm] = 203.0\n", ""] {
        let r = check(&restarts("0.02", 1.0, footer));
        assert_eq!(r.verdict, "PASS", "{footer}: {:?}", r.violations);
    }
}

#[test]
fn rounding_leftovers_do_not_add_up_over_a_long_file() {
    let one_digit = "G1 E-.79999 F1800\nG1 E.8 F1800\n";
    // Five last digits, as a wipe in many pieces leaves. Printing goes on between the retractions.
    let print = |i: usize| {
        format!(
            "G1 X{} E.02 F1800\n",
            if i.is_multiple_of(2) { 159 } else { 160 }
        )
    };
    let five_digits: String = (0..1200)
        .map(|i| format!("G1 E-1.49995 F1800\nG1 E1.5 F1800\n{}", print(i)))
        .collect();
    for rest in [one_digit.repeat(5200), five_digits] {
        let r = check(&part(&rest));
        assert_eq!(count(&r, FLOW), 0, "{:?}", r.violations);
    }
}

/// The wipe of an untouched stock three-head slice, on the curve that ends the prime tower: 21 words
/// pull back 1.49994 mm, one gives back 1.5. It used to read as 72 mm3/s.
#[test]
fn a_wipe_written_in_many_pieces_is_paid_back_without_flow() {
    let wipe = |push: &str| {
        let pieces: String = (0..18)
            .map(|i| format!("G1 X{:.3} E-.00391 F1800\n", 159.98 - 0.02 * f64::from(i)))
            .collect();
        check(&part(&format!(
            "{pieces}G1 X159.6 E-.00392\nG1 X158 E-.31237\nG1 E-1.11327 F1800\nG1 {push} F1800\n"
        )))
    };
    let r = wipe("E1.5");
    assert_eq!(count(&r, FLOW), 0, "{:?}", r.violations);
    // Pushing out more than was pulled back is still a blob in one place.
    for push in ["E1.50008", "E1.6", "E3"] {
        assert_eq!(count(&wipe(push), FLOW), 1, "{push}");
    }
    // One word cannot be off by six last digits.
    let r = check(&part("G1 E-1.49994 F1800\nG1 E1.5 F1800\n"));
    assert_eq!(count(&r, FLOW), 1);
}

#[test]
fn a_push_hidden_behind_tiny_retractions_is_still_flow() {
    let r = check(&part(&"G1 E-.00001 F1800\nG1 E.00002 F1800\n".repeat(200)));
    assert!(count(&r, FLOW) > 0);
}

/// Lines from a public Snapmaker Orca 2.4.2 TPU slice. The tower prints E with 4 decimals.
#[test]
fn four_printed_decimals_do_not_fail_soft_filament_on_the_tower() {
    let tower = |moves: &str| {
        check(&format!(
            "; nozzle_diameter = 0.4\n; filament_type = TPU\n; filament_max_volumetric_speed = 3.2\nG28\nG90\nM83\nT0\nM109 S230\n\
             ;LAYER_CHANGE\nG1 X19.755 Y247.538 Z0.2 F7200\n; WIPE_TOWER_START\n;TYPE:Prime tower\n{moves}; WIPE_TOWER_END\n"
        ))
    };
    let r = tower("G1  X19.602 Y247.507   E0.0060 F2100\nG1  X19.451 Y247.463   E0.0060\n");
    assert_eq!(count(&r, FLOW), 0, "{:?}", r.violations);
    // Soft filament still gets no 3% margin: 3.25 mm3/s on a line too long for rounding to matter.
    assert_eq!(count(&tower("G1 X35.358 E0.6020 F2100\n"), FLOW), 1);
}

/// Tower lines of a stock three-head TPU slice, whole-number F as the slicer prints it. F730 can stand
/// for 729.5, and the line is over 3.2 only by that digit.
#[test]
fn a_whole_number_feed_does_not_put_soft_filament_over_its_own_limit() {
    let tower = |e: &str, feed: &str| {
        check(&format!(
            "; nozzle_diameter = 0.4\n; filament_type = TPU\n; filament_max_volumetric_speed = 3.2\nG28\nG90\nM83\nT0\nM109 S230\n\
             ;LAYER_CHANGE\nG1 X20.506 Y247.5 Z0.2 F7200\n; WIPE_TOWER_START\n;TYPE:Prime tower\nG1  X50.506  E{e} F{feed}\n; WIPE_TOWER_END\n"
        ))
    };
    for (e, feed) in [("3.2825", "730"), ("1.5362", "1559")] {
        let r = tower(e, feed);
        assert_eq!(count(&r, FLOW), 0, "{:?}", r.violations);
        assert!(
            r.heads[0].peak_flow_mm3_s <= 3.2,
            "{}",
            r.heads[0].peak_flow_mm3_s
        );
    }
    // A feed with its decimals written out has no digit to spare, and half a percent is not a digit.
    assert_eq!(count(&tower("3.2825", "730.0"), FLOW), 1);
    assert_eq!(count(&tower("3.2990", "730"), FLOW), 1);
    // In the part Orca prints the decimals, so a whole number there is exact.
    let wall = part("G1 X50.506 Y247.5 F7200\n;TYPE:Outer wall\nG1 X80.506 E3.2825 F730\n")
        .replace("PLA;PLA;PLA;PLA", "TPU;TPU;TPU;TPU")
        .replace("E3 F1800", "E3 F600")
        + "; filament_max_volumetric_speed = 3.2,3.2,3.2,3.2\n";
    let r = check(&wall);
    assert_eq!(count(&r, FLOW), 1, "{:?}", r.violations);
}

/// Lines 2182 and 2183 of a stock four-head TPU slice whose tower runs exactly at the limit of 10.5. The
/// step is printed 0.187 mm long, its filament is for 0.189. Tower coordinates are rounded twice, so
/// half of the last digit of each word still leaves 10.502.
#[test]
fn a_short_corner_step_does_not_put_soft_filament_over_its_own_limit() {
    let print = |kind: &str, step: &str| {
        check(&format!(
            "; nozzle_diameter = 0.6\n; filament_type = TPU\n; filament_max_volumetric_speed = 10.5\n\
             ; filament_settings_id = \"Generic TPU 95A HF @U1 0.6 nozzle\"\nG28\nG90\nM83\nT0\nM109 S220\n\
             ;LAYER_CHANGE\nG1 X52.693 Y264.749 Z0.3 F7200\n{}G1  X50.116 Y262.070   E0.3178 F3063\n{step}\n{}",
            if kind == "tower" {
                "; WIPE_TOWER_START\n;TYPE:Prime tower\n"
            } else {
                ";TYPE:Outer wall\n"
            },
            if kind == "tower" {
                "; WIPE_TOWER_END\n"
            } else {
                ""
            },
        ))
    };
    let step = "G1  X49.983 Y261.938   E0.0162";
    let r = print("tower", step);
    assert_eq!(count(&r, FLOW), 0, "{:?}", r.violations);
    let peak = r.heads[0].peak_flow_mm3_s;
    assert!(peak <= 10.5, "{peak}");
    // The part's own coordinates are rounded once, so the same step there is over.
    assert_eq!(count(&print("part", step), FLOW), 1);
    // 3% too much filament is more than the digits can hide, on this step and on a long line.
    for over in ["G1  X49.983 Y261.938   E0.0167", "G1  X20.116  E2.6424"] {
        let r = print("tower", over);
        assert_eq!(count(&r, FLOW), 1, "{over}: {:?}", r.violations);
    }
}

/// The second rounding of a tower coordinate counts once per step, so a line cut into tiny pieces must
/// not collect it: 0.02 mm pieces hid 14% too much filament for 20 s.
#[test]
fn a_tower_line_cut_into_tiny_pieces_cannot_hide_too_much_filament() {
    // Filament for one millimetre at exactly 10.5 mm3/s and F3063.
    let at_limit = 10.5 / (3063.0 / 60.0) / (std::f64::consts::PI * 0.875 * 0.875);
    let overflows = |piece_mm: f64, over: f64, decimals: usize| {
        let pieces = 40;
        let line: String = (1..=pieces)
            .map(|i| {
                let x = 100.0 + piece_mm * f64::from(i);
                let e = at_limit * piece_mm * over;
                format!("G1 X{x:.3} E{e:.decimals$}\n")
            })
            .collect();
        let r = check(&format!(
            "; nozzle_diameter = 0.6\n; filament_type = TPU\n; filament_max_volumetric_speed = 10.5\n\
             ; filament_settings_id = \"Generic TPU 95A HF @U1 0.6 nozzle\"\nG28\nG90\nM83\nT0\nM109 S220\n\
             ;LAYER_CHANGE\nG1 X100 Y200 Z0.3 F7200\n; WIPE_TOWER_START\n;TYPE:Prime tower\nG1 F3063\n\
             {line}; WIPE_TOWER_END\n"
        ));
        (count(&r, FLOW), pieces as usize)
    };
    for (piece_mm, over, decimals) in [
        (0.01, 1.20, 5),
        (0.02, 1.12, 5),
        (0.05, 1.08, 5),
        (0.09, 1.05, 5),
        (0.1, 1.06, 4),
        (0.12, 1.06, 4),
        (0.2, 1.04, 4),
    ] {
        let (found, pieces) = overflows(piece_mm, over, decimals);
        assert_eq!(
            found, pieces,
            "{piece_mm} mm pieces, {over} times the limit"
        );
        let (found, _) = overflows(piece_mm, 1.0, decimals);
        assert_eq!(found, 0, "{piece_mm} mm pieces at the limit");
    }
}

/// A 0.27 mm infill arc from a public Orca slice. The U1 drives it as one 0.09 mm chord.
#[test]
fn a_tiny_arc_is_judged_by_its_curve() {
    let arc = |e: &str| {
        check(&part(&format!(
            "G1 X144.074 Y156.487 F30000\nG2 X144.086 Y156.577 I-.031 J.05 E{e} F8446.189\n"
        )))
    };
    let r = arc(".0056");
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    assert!(
        (7.0..7.3).contains(&r.heads[0].peak_flow_mm3_s),
        "{}",
        r.heads[0].peak_flow_mm3_s
    );
    assert_eq!(
        count(&arc(".014"), FLOW),
        1,
        "two and a half times the plastic is over the limit on the curve too"
    );
}

/// The corner arc of a public Orca 2.4.2 slice, printed at its limit of 14. The U1 cuts it into three
/// 0.5 mm steps, not one straight line, so the limit holds.
#[test]
fn an_arc_is_cut_into_the_steps_the_u1_takes() {
    let live: serde_json::Value =
        serde_json::from_str(include_str!("../../../fixtures/u1/u1_gcode_arcs_live.json")).unwrap();
    assert_eq!(live["gcode_arcs"]["resolution"], 0.5);
    let arc = |e: &str| {
        check(&format!(
            "; nozzle_diameter = 0.4\n; filament_type = PLA\n; filament_max_volumetric_speed = 14\nG28\nG90\nM83\nT0\nM109 S220\n\
             ;LAYER_CHANGE\n;TYPE:Inner wall\nG1 X94.545 Y96.073 Z0.2 F7200\nG3 X95.573 Y95.045 I.934 J-.093 E{e} F11365.56\n"
        ))
    };
    let r = arc(".05103");
    assert_eq!(
        (r.verdict.as_str(), count(&r, FLOW)),
        ("PASS", 0),
        "{:?}",
        r.violations
    );
    assert!(
        (13.9..14.5).contains(&r.heads[0].peak_flow_mm3_s),
        "{}",
        r.heads[0].peak_flow_mm3_s
    );
    assert_eq!(count(&arc(".0540"), FLOW), 1, "6% more plastic is over");
}

/// An arc that nearly closes has 0.98 mm of curve but ends 0.01 mm from its start. The U1 drives
/// only that 0.01 mm, so the curve must not spread the plastic.
#[test]
fn a_nearly_closed_tiny_arc_is_judged_by_what_the_printer_drives() {
    let r = check(&part(
        "G1 X144 Y156 F30000\nG2 X144 Y155.99 I.157 J0 E.05 F6000\n",
    ));
    assert_eq!(count(&r, FLOW), 1, "{:?}", r.violations);
}

fn detail(r: &U1GcodeVerifyReport, code: &str) -> String {
    r.violations
        .iter()
        .find(|v| v.code == code)
        .map(|v| v.detail.clone())
        .unwrap_or_default()
}

#[test]
fn a_chosen_material_says_why_the_files_own_limit_does_not_count() {
    let gcode = part("G1 X60 Y60 E20 F2400\n") + "; filament_max_volumetric_speed = 21,21,21,21\n";
    assert_eq!(check(&gcode).verdict, "PASS");
    for (chosen, word) in [
        (
            resolve_policy_for_gcode(&gcode, None, Some(0.4), Some(["PLA"; 4])),
            "material",
        ),
        (
            resolve_policy_for_gcode(&gcode, Some("u1-0.4-stock"), None, None),
            "profile",
        ),
    ] {
        let said = detail(&verify_u1_gcode(&gcode, &chosen.unwrap()), FLOW);
        for part in [
            "19.24",
            "15.00",
            "This file allows 21.00",
            &format!("the {word} you chose"),
            "cannot raise",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }
    // Nothing to explain when the file gives no higher limit.
    let plain = part("G1 X60 Y60 E20 F2400\n");
    let policy = resolve_policy_for_gcode(&plain, None, Some(0.4), Some(["PLA"; 4])).unwrap();
    assert!(!detail(&verify_u1_gcode(&plain, &policy), FLOW).contains("This file"));
}

#[test]
fn a_too_cool_nozzle_is_not_called_a_missing_wait() {
    let petg = |heat: &str| check(&part("").replace("PLA", "PETG").replace("M109 S220", heat));
    let cool = petg("M109 S215");
    assert_eq!(cool.verdict, "FAIL");
    let said = detail(&cool, COLD);
    assert!(
        said.contains("set to 215.0 C, too cool for PETG, which needs at least 220.0 C"),
        "{said}"
    );
    assert!(!said.contains("M109"), "{said}");
    // The wait really is missing here.
    assert!(detail(&petg("M104 S240"), COLD).contains("without confirmed M109 heating"));
}

/// Orca's spiral vase (spiral_mode = 1) ends with one more turn at the top height. The header counts
/// that turn as a layer, the footer counts heights.
#[test]
fn a_spiral_vase_may_state_both_of_its_layer_totals() {
    const COUNT: &str = "LAYER_COUNT_MISMATCH";
    // Layers at `heights`, each one rising turn, between the two totals Orca writes.
    let vase = |header: usize, footer: usize, heights: &[f64]| {
        let mut g = format!(
            "; total layer number: {header}\n; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\n\
             G28\nG90\nM83\nM190 S60\nT0\nM109 S220\nG1 X60 Y60 Z0.2 F9000\n"
        );
        for z in heights {
            g += &format!(
                ";LAYER_CHANGE\n;Z:{z}\n;HEIGHT:0.2\n;TYPE:Outer wall\nG1 X90 Y60 Z{z} E1 F1800\nG1 X90 Y90 E1\nG1 X60 Y90 E1\nG1 X60 Y60 E1\n"
            );
        }
        check(&(g + &format!("; total layers count = {footer}\n")))
    };
    let r = vase(5, 4, &[0.2, 0.4, 0.6, 0.8, 0.8]);
    assert_eq!(r.verdict, "PASS", "{:?}", r.violations);
    assert_eq!((r.layer_count, r.declared_layer_count), (5, Some(5)));
    for (header, footer, heights, why) in [
        (
            4,
            4,
            &[0.2, 0.4, 0.6, 0.8, 0.8][..],
            "one layer is in the file twice",
        ),
        (5, 4, &[0.2, 0.4, 0.6, 0.8, 1.0][..], "no height repeats"),
        (
            5,
            3,
            &[0.2, 0.4, 0.6, 0.8, 0.8][..],
            "the footer is off by two",
        ),
        (5, 4, &[0.2, 0.4, 0.6, 0.6][..], "the last turn is missing"),
    ] {
        assert_eq!(count(&vase(header, footer, heights), COUNT), 1, "{why}");
    }
}

/// A scarf seam starts one layer low and ramps up. The step down beside the inner wall is from a
/// stock 0.4 mm slice with `seam_slope_type = external`.
#[test]
fn the_step_down_to_a_scarf_seam_is_not_a_travel_through_the_part() {
    // An inner wall at X60, three layers high, then `step` from its end at Y80.
    let scarf = |step: &str| {
        let mut g = String::from(
            "; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\nG28\nG90\nM83\nM190 S60\nT0\nM109 S220\n",
        );
        for z in ["0.2", "0.4", "0.6"] {
            g += &format!(
                ";LAYER_CHANGE\n;Z:{z}\n;HEIGHT:0.2\n;TYPE:Inner wall\nG1 Z1 F9000\nG1 X60 Y60\nG1 Z{z}\nG1 X60 Y80 E.67 F1800\n"
            );
        }
        count(&check(&(g + step)), "TRAVEL_THROUGH_DEPOSITED_PART")
    };
    const RAMP: &str = "G1 X60.42 Y79 Z.41 E.001 F1800\nG1 X60.42 Y70 Z.6 E.2\n";
    assert_eq!(
        scarf(&format!("G1 X60.42 Y79.94 Z.4 F30000\n{RAMP}")),
        0,
        "one layer down, 0.42 mm along"
    );
    // Lines 19500 and 29311 of two stock slices: the ramp's first piece rounds to no filament.
    for first in ["G1 X60.42 Y79.89 Z.401 E0\n", "G1 X60.42 Y79.89 Z.4 E0\n"] {
        assert_eq!(
            scarf(&format!("G1 X60.42 Y79.94 Z.4 F30000\n{first}{RAMP}")),
            0,
            "{first}"
        );
    }
    for (step, why) in [
        ("G1 X60.42 Y79.94 Z.2 F30000\n", "two layers down"),
        ("G1 X60 Y75 Z.4 F30000\n", "5 mm along the wall"),
        ("G1 Z.4 F9000\n", "straight down into the wall"),
        (
            "G1 X60.42 Y79.94 Z.4 F30000\nG1 X59.6 F30000\n",
            "back across the wall at the low height",
        ),
        (
            "G1 X60.42 Y79.94 Z.4 F30000\nG1 X60.1 Y75 E0\n",
            "5 mm of line without filament",
        ),
    ] {
        assert_eq!(scarf(step), 1, "{why}");
    }
}
