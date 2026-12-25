//! Behavior found by checking 38 public Snapmaker U1 slices, rebuilt here as small made-up
//! programs. No line comes from Snapmaker's templates or from an owner's file.

use drawplate_u1_core::{
    U1GcodeVerifyReport, auto_policy_from_gcode, build_custom_policy, suggest_safe_gcode_patch,
    verify_u1_gcode,
};

fn check(gcode: &str) -> U1GcodeVerifyReport {
    verify_u1_gcode(gcode, &auto_policy_from_gcode(gcode))
}

fn count(r: &U1GcodeVerifyReport, code: &str) -> usize {
    r.violation_counts_by_code.get(code).copied().unwrap_or(0)
}

fn advises(r: &U1GcodeVerifyReport, code: &str) -> usize {
    r.advisories.iter().filter(|a| a.code == code).count()
}

const COLD: &str = "COLD_EXTRUSION";
const FLOW: &str = "VOLUMETRIC_OVERFLOW";
const MISSING: &str = "MISSING_HEAD_DEPOSITION";
const UNLIFTED: &str = "SWAP_TRAVEL_NOT_LIFTED";

/// A square of `mm` sides, printed at 50 mm/s.
fn square(x: f64, mm: f64) -> String {
    format!(
        "G1 X{x} Y60 F9000\nG1 X{} Y60 E1 F3000\nG1 X{} Y{} E1\nG1 X{x} Y{} E1\nG1 X{x} Y60 E1\n",
        x + mm,
        x + mm,
        60.0 + mm,
        60.0 + mm
    )
}

/// Seconds of printing on the active head, in 80 mm lines at 40 mm/s.
fn print_for(seconds: usize) -> String {
    "G1 X140 Y120 E2 F2400\nG1 X60 Y120 E2\n".repeat(seconds.div_ceil(4))
}

/// Head 1 prints, Head 2 is primed and prints, then rests at 70 C. `lead` seconds after its
/// heater is asked for 220 C again, it prints with no wait.
fn swaps(used: &str, prime_heat: &str, again: &str) -> String {
    format!(
        "; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\nG28\nG90\nM83\nT0\nM109 S220\n\
         ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\n{}G1 Z3 F600\n\
         {prime_heat}M400\nT1\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n;TYPE:Outer wall\nG1 X160 Y60 Z3 F9000\nG1 Z0.2\n{}\
         G1 Z3 F600\nM104 S70 T1\nT0\n;TYPE:Outer wall\nG1 X60 Y120 F9000\nG1 Z0.4\n{again}{used}",
        square(60.0, 40.0),
        square(160.0, 40.0),
    )
}

fn again(lead_s: usize, heat: &str) -> String {
    format!(
        "{heat}{}G1 Z3 F600\nT1\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n;TYPE:Outer wall\nG1 X160 Y60 F9000\nG1 Z0.4\n{}",
        print_for(lead_s),
        square(160.0, 40.0)
    )
}

const BOTH_USED: &str = "; filament used [g] = 1.20, 0.80\n";
const PREHEAT: &str = "M104 S220 T1\n";

#[test]
fn a_first_prime_waits_for_heat_and_an_early_reheat_is_long_enough() {
    let r = check(&swaps(BOTH_USED, PREHEAT, &again(32, PREHEAT)));
    assert_eq!(count(&r, COLD), 0, "{:?}", r.violations);
    assert!(r.passed, "{:?}", r.violations);
    // The missing wait is still reported, once, and only for the head that skips it.
    assert_eq!(advises(&r, "HEAT_TIMED_NOT_WAITED"), 1);
    assert!(r.advisories.iter().any(|a| a.detail.starts_with("Head 2 ")));
    let waits = check(&swaps(BOTH_USED, PREHEAT, &again(4, "M109 S220 T1\n")));
    assert!(
        waits.passed && advises(&waits, "HEAT_TIMED_NOT_WAITED") == 0,
        "{:?}",
        waits.violations
    );
}

#[test]
fn a_reheat_that_starts_too_late_still_fails() {
    // From 70 C the nozzle needs about 23 s. Real U1 logs show 20 s from 82 C.
    for lead in [0, 4, 12] {
        let r = check(&swaps(BOTH_USED, PREHEAT, &again(lead, PREHEAT)));
        assert!(count(&r, COLD) > 0 && !r.passed, "{lead} s");
    }
}

#[test]
fn a_head_that_never_gets_heat_still_fails() {
    // Never asked to heat, turned off, or left at standby.
    for heat in ["", "M104 S0 T1\n", "M104 S70 T1\n"] {
        let r = check(&swaps(BOTH_USED, PREHEAT, &again(60, heat)));
        assert!(count(&r, COLD) > 0, "reheat {heat:?}");
        let r = check(&swaps(BOTH_USED, heat, &again(60, PREHEAT)));
        assert!(count(&r, COLD) > 0, "prime {heat:?}");
    }
    let off = check(&swaps(
        BOTH_USED,
        PREHEAT,
        &again(60, &format!("{PREHEAT}TURN_OFF_HEATERS\nM109 S220 T0\n")),
    ));
    assert!(count(&off, COLD) > 0);
}

#[test]
fn time_alone_never_proves_a_heater_that_no_wait_has_tested() {
    let gcode = format!(
        "; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\nG28\nG90\nM83\nT0\nM109 S220\n{PREHEAT}\
         ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y120 Z0.2 F9000\n{}G1 Z3 F600\nT1\n;TYPE:Outer wall\n\
         G1 X160 Y60 F9000\nG1 Z0.2\n{}{BOTH_USED}",
        print_for(120),
        square(160.0, 40.0)
    );
    assert_eq!(count(&check(&gcode), COLD), 4);
}

#[test]
fn the_firmware_skips_the_prime_of_a_head_the_file_calls_unused() {
    for used in ["", "; filament used [g] = 1.20, 0.00\n"] {
        let r = check(&swaps(used, PREHEAT, &again(32, PREHEAT)));
        assert!(count(&r, COLD) > 0, "{used:?}");
    }
}

#[test]
fn a_prime_never_vouches_for_another_head() {
    // Tool 1 is loaded on Head 3, so priming tool 1 says nothing about Head 2.
    let gcode = swaps(BOTH_USED, PREHEAT, &again(32, PREHEAT));
    let mut policy = auto_policy_from_gcode(&gcode);
    policy.head_polymers = ["PLA"; 4].map(str::to_owned);
    policy.logical_to_physical_map = [0, 2, 1, 3];
    assert!(count(&verify_u1_gcode(&gcode, &policy), COLD) > 0);
}

/// One straight 100 mm line at `q` mm3/s.
fn line_at(q: f64, headers: &str) -> String {
    let e = 4.0;
    let feed = q / (e * std::f64::consts::PI * 0.875 * 0.875 / 100.0) * 60.0;
    format!(
        "{headers}G28\nG90\nM83\nT0\nM109 S{{T}}\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\nG1 X160 Y60 E{e} F{feed:.3}\n"
    )
}

fn flow_flags(q: f64, kind: &str, temp: u32, declared: &str, preset: &str) -> (usize, f64) {
    let headers = format!(
        "; filament_type = {kind};{kind}\n; nozzle_diameter = 0.4,0.4\n; filament_settings_id = {preset};{preset}\n; filament_max_volumetric_speed = {declared}\n"
    );
    let r = check(&line_at(q, &headers).replace("{T}", &temp.to_string()));
    (count(&r, FLOW), r.head_flow_caps_mm3_s[0])
}

#[test]
fn a_believable_declared_limit_is_used_for_hard_filament() {
    for (kind, temp, declared, base) in [
        ("PLA", 220, 21.0, 15.0),
        ("PETG", 250, 16.0, 12.0),
        ("ABS", 260, 15.0, 13.0),
        ("PC", 280, 16.0, 11.0),
    ] {
        let list = format!("{declared},{declared}");
        assert_eq!(
            flow_flags(declared - 0.1, kind, temp, &list, "Workshop spool"),
            (0, declared),
            "{kind}"
        );
        // Past its own limit and the 3% that rounding can add, the file still fails.
        assert_eq!(
            flow_flags(declared * 1.035, kind, temp, &list, "Workshop spool"),
            (1, declared),
            "{kind}"
        );
        // A value no U1 profile reaches is not evidence, and a lower one still tightens.
        assert_eq!(
            flow_flags(declared, kind, temp, "60,60", "Workshop spool"),
            (1, base),
            "{kind}"
        );
        assert_eq!(
            flow_flags(declared, kind, temp, "6,6", "Workshop spool"),
            (1, 6.0),
            "{kind}"
        );
    }
}

#[test]
fn a_declared_limit_never_raises_soft_filled_named_or_unlisted_filament() {
    assert_eq!(
        flow_flags(4.0, "TPU", 230, "12,12", "Workshop spool"),
        (1, 3.5)
    );
    assert_eq!(
        flow_flags(3.24, "TPU", 230, "3.2,3.2", "Workshop spool"),
        (1, 3.2)
    );
    assert_eq!(
        flow_flags(18.0, "PLA", 220, "21,21", "Workshop PLA-CF"),
        (1, 15.0)
    );
    assert_eq!(
        flow_flags(14.0, "PLA", 220, "21,21", "Snapmaker PLA Silk"),
        (1, 10.0)
    );

    // Command-line Orca writes one value for all heads. It only describes the first.
    let one = "; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\n; filament_max_volumetric_speed = 21\n";
    assert_eq!(check(one).head_flow_caps_mm3_s[..2], [21.0, 15.0]);
    // A faster move on another head is never a clean pass. Past anything published it fails.
    let on_second = |q: f64| {
        check(
            &line_at(q, one)
                .replace("T0\n", "T1\n")
                .replace("{T}", "220"),
        )
    };
    assert_eq!(on_second(14.0).verdict, "PASS");
    assert_eq!(
        (
            on_second(18.0).verdict.as_str(),
            on_second(18.0).head_flow_caps_mm3_s[1]
        ),
        ("INCOMPLETE", 22.0)
    );
    assert_eq!(
        (
            on_second(23.0).verdict.as_str(),
            count(&on_second(23.0), FLOW)
        ),
        ("FAIL", 1)
    );

    // Materials the user picked are ceilings, whatever the file says.
    let gcode =
        line_at(18.0, "; filament_max_volumetric_speed = 21,21,21,21\n").replace("{T}", "220");
    let r = verify_u1_gcode(&gcode, &build_custom_policy(0.4, ["PLA"; 4], true).unwrap());
    assert_eq!((count(&r, FLOW), r.head_flow_caps_mm3_s[0]), (1, 15.0));
}

/// `selects` picks heads on layer 2. The tower is printed on both layers.
fn tower_print(settings: &str, selects: &str, used: &str) -> String {
    let tower = "; WIPE_TOWER_START\n;TYPE:Prime tower\nG1 X200 Y200 F9000\nG1 X215 Y200 E0.5 F3000\n; WIPE_TOWER_END\n";
    format!(
        "; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4\n; total layer number: 2\nG28\nG90\nM83\nT0\nM109 S220\n\
         ;LAYER_CHANGE\nG1 Z0.2 F600\n{tower};TYPE:Outer wall\n{}G1 Z3 F600\n{selects};LAYER_CHANGE\nG1 Z0.4 F600\n{tower}\
         G1 Z0.8 F600\n;TYPE:Outer wall\nG1 X60 Y60 F9000\nG1 Z0.4\n{}{used}{settings}",
        square(60.0, 40.0),
        square(60.0, 40.0)
    )
}

#[test]
fn a_prime_tower_with_only_one_head_means_a_color_went_missing() {
    let on = "; enable_prime_tower = 1\n; timelapse_type = 0\n";
    let one = "; filament used [g] = 6.88, 0.00\n";
    let r = check(&tower_print(on, "", one));
    assert_eq!(
        (count(&r, MISSING), r.verdict.as_str()),
        (1, "FAIL"),
        "{:?}",
        r.violations
    );

    // Smooth timelapse builds a tower for one color. Without the settings nothing is known.
    for settings in [
        "; enable_prime_tower = 1\n; timelapse_type = 1\n",
        "; enable_prime_tower = 0\n; timelapse_type = 0\n",
        "",
    ] {
        assert_eq!(
            count(&check(&tower_print(settings, "", one)), MISSING),
            0,
            "{settings}"
        );
    }
    let two = check(&tower_print(
        on,
        "T1\nM109 S220 T1\n",
        "; filament used [g] = 3.40, 3.40\n",
    ));
    assert_eq!(count(&two, MISSING), 0, "{:?}", two.violations);
}

#[test]
fn idle_loaded_spools_are_not_missing_heads() {
    let on = "; enable_prime_tower = 1\n; timelapse_type = 0\n; filament used [g] = 6.88, 0.00, 0.00, 0.00\n";
    let gcode = tower_print(on, "", "")
        .replace("; WIPE_TOWER_START\n", "")
        .replace("; WIPE_TOWER_END\n", "");
    let r = check(&gcode);
    assert_eq!(count(&r, MISSING), 0, "{:?}", r.violations);
    // A head the file charges for, but never prints with, is missing.
    let r = check(&gcode.replace("6.88, 0.00, 0.00", "6.88, 0.00, 1.50"));
    assert_eq!(count(&r, MISSING), 1);
    assert!(
        r.violations
            .iter()
            .any(|v| v.code == MISSING && v.detail.contains("T2"))
    );
}

#[test]
fn a_swap_below_the_part_is_caught_at_the_swap() {
    let part: String = (1..=40)
        .map(|i| {
            format!(
                ";LAYER_CHANGE\nG1 Z{:.1} F600\n;TYPE:Outer wall\n{}",
                f64::from(i) * 0.2,
                square(60.0, 40.0)
            )
        })
        .collect();
    let run = |z: f64| {
        let gcode = format!(
            "G28\nG90\nM83\nT0\nM109 S220\nM109 S220 T1\n{part}G1 Z{z} F600\nT1\nG1 Z10 F600\n"
        );
        (
            gcode.lines().position(|l| l == "T1").unwrap() + 1,
            check(&gcode),
        )
    };
    let (line, low) = run(1.5);
    assert!(
        low.violations
            .iter()
            .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART" && v.line == line),
        "{:?}",
        low.violations
    );
    let (_, high) = run(9.5);
    assert_eq!(
        count(&high, "TRAVEL_THROUGH_DEPOSITED_PART"),
        0,
        "{:?}",
        high.violations
    );
}

#[test]
fn travel_without_a_lift_is_noted_at_swaps_only() {
    let head = "G28\nG90\nM83\nT0\nM109 S220\nM109 S220 T1\n;LAYER_CHANGE\nG1 Z0.2 F600\n;TYPE:Outer wall\n";
    let part = square(60.0, 40.0);
    // The last purge crosses the finished top. A lift, or an ordinary travel, is fine.
    let purge = |lift: &str| {
        check(&format!(
            "{head}{part};TYPE:Prime tower\n; CP TOOLCHANGE START\n{lift}G1 X200 Y200 F9000\n; CP TOOLCHANGE END\n"
        ))
    };
    assert_eq!(advises(&purge(""), UNLIFTED), 1);
    assert_eq!(advises(&purge("G1 Z0.6 F600\n"), UNLIFTED), 0);
    assert_eq!(
        advises(
            &check(&format!("{head}{part}G1 X200 Y200 F9000\n")),
            UNLIFTED
        ),
        0
    );

    // A new head must cross the plate before it comes down, not after.
    let swap = |moves: &str| check(&format!("{head}{part}G1 Z3 F600\nT1\n{moves}"));
    let low = swap("G1 Z0.2 F600\nG1 X200 Y200 F9000\n");
    assert_eq!(advises(&low, UNLIFTED), 1);
    assert_eq!(count(&low, "TRAVEL_THROUGH_DEPOSITED_PART"), 0);
    assert_eq!(
        advises(&swap("G1 X200 Y200 F9000\nG1 Z0.2 F600\n"), UNLIFTED),
        0
    );
    // Printing by object: a first prime, a lifted trip to the next object, then down beside it.
    let prime = "SM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n";
    let next = swap(&format!(
        "{prime}G1 X200 Y200 F9000\nG1 Z0.2 F600\nG1 X210 Y200 F9000\n"
    ));
    assert_eq!(advises(&next, UNLIFTED), 0);
    let low = swap(&format!("{prime}G1 Z0.2 F600\nG1 X200 Y200 F9000\n"));
    assert_eq!(advises(&low, UNLIFTED), 1);

    // Klipper's own commands change the head just as `T1` does.
    for pick in [
        "T1",
        "ACTIVATE_EXTRUDER EXTRUDER=extruder1",
        "PICK_EXTRUDER1",
    ] {
        for (moves, notes) in [
            ("G1 Z0.2 F600\nG1 X200 Y200 F9000\n", 1),
            ("G1 X200 Y200 F9000\nG1 Z0.2 F600\n", 0),
        ] {
            let report = check(&format!("{head}{part}G1 Z3 F600\n{pick}\n{moves}"));
            assert_eq!(advises(&report, UNLIFTED), notes, "{pick} {moves}");
        }
    }
    // Without a name the command picks nothing, and the printer stops on it.
    let bare = check(&format!("{head}{part}G1 Z3 F600\nACTIVATE_EXTRUDER\n"));
    assert_eq!(count(&bare, "INVALID_TOOL_INDEX"), 1);
}

/// Orca's stock start code asks the U1 to calibrate, and a filament preset can also set pressure
/// advance. The firmware obeys only one of them, so 15 of the 38 public slices failed for nothing.
#[test]
fn stock_calibration_and_a_filament_pressure_advance_do_not_conflict() {
    let print = |start: &str, end: &str| {
        check(&format!(
            "; filament_type = PLA\n; nozzle_diameter = 0.4\nG28\nG90\nM83\nT0\nM109 S220\n{start}\
             SET_PRESSURE_ADVANCE ADVANCE=0.02; Override pressure advance value\n\
             ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\n{}{end}",
            square(60.0, 40.0)
        ))
    };
    let stock = "SM_PRINT_FLOW_CALIBRATE EXTRUDER=0\n";
    assert_eq!(print(stock, "").total_violation_count, 0);

    // Orca's last tower visit zeroes the head after everything is printed.
    let last_reset = ";TYPE:Prime tower\n; CP TOOLCHANGE START\nSET_PRESSURE_ADVANCE ADVANCE=0\n; CP TOOLCHANGE END\nG1 E-1.5 F1800\n";
    assert_eq!(print(stock, last_reset).total_violation_count, 0);
    // The same reset before more printing still fails.
    let more = format!("{last_reset};TYPE:Outer wall\n{}", square(160.0, 40.0));
    assert_eq!(count(&print(stock, &more), "PA_TOWER_RESET"), 1);
    // So does a file that loads the saved calibration itself and then overrides it.
    assert_eq!(
        count(
            &print("FLOW_APPLY_CALIBRATE_K EXTRUDER=0\n", ""),
            "PA_AUTHORITY_CONFLICT"
        ),
        1
    );
}

/// A file that passes has nothing to fix, whether its own limit or rounding made it pass.
#[test]
fn a_passing_file_is_never_offered_an_edit() {
    let line = |limit: &str, e: &str| {
        format!(
            "; filament_type = PLA\n; nozzle_diameter = 0.4\n{limit}G28\nG90\nM83\nT0\nM109 S220\n\
             ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X60 Y60 Z0.2 F9000\nG1 X70 E{e} F3600\n"
        )
    };
    // 60 mm/s over 10 mm. 15 mm3/s is E1.03938, and the last digit of X and E can hide the rest.
    for (limit, e, passes) in [
        ("; filament_max_volumetric_speed = 21\n", "1.24", true),
        ("", "1.03941", true),
        ("", "1.24", false),
    ] {
        let gcode = line(limit, e);
        let policy = auto_policy_from_gcode(&gcode);
        assert_eq!(
            count(&verify_u1_gcode(&gcode, &policy), FLOW) == 0,
            passes,
            "{limit}{e}"
        );
        assert_eq!(
            suggest_safe_gcode_patch(&gcode, &policy).changed,
            !passes,
            "{limit}{e}"
        );
    }
}
