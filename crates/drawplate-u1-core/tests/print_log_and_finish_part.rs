//! A print log that does not match its file is never VERIFIED, a finish-part file is judged for what
//! it really touches, and head changes are counted one way.

use drawplate_u1_core::swap_bill::{SwapBillOptions, build_swap_bill};
use drawplate_u1_core::{
    ClosedLoopRunAudit, U1GcodeVerifyReport, audit_named_run, auto_policy_from_gcode,
    verify_u1_gcode,
};
use serde_json::{Value, json};

const LAYERS: usize = 20;
/// Heads used on layer `i`: they alternate, so the file has 19 head changes.
const fn head_of(layer: usize) -> usize {
    layer % 2
}

fn report(gcode: &str) -> U1GcodeVerifyReport {
    verify_u1_gcode(gcode, &auto_policy_from_gcode(gcode))
}

/// Twenty layers of ten nested squares, one head per layer. About 540 mm of filament.
fn job() -> String {
    let mut g = String::from(
        "; HEADER_BLOCK_START\n; total layer number: 20\n; HEADER_BLOCK_END\n; EXECUTABLE_BLOCK_START\n\
         G90\nM83\nG28\nM140 S60\nM190 S60\nT0\nM109 T0 S215\nM109 T1 S215\n",
    );
    for layer in 0..LAYERS {
        let z = 0.2 * (layer + 1) as f64;
        g += &format!(
            ";LAYER_CHANGE\n;Z:{z:.3}\n;HEIGHT:0.2\nG1 Z{:.3} F9000\nT{}\n",
            z + 0.6,
            head_of(layer)
        );
        g += &format!(
            "SET_PRINT_STATS_INFO TOTAL_LAYER={LAYERS} CURRENT_LAYER={}\n",
            layer + 1
        );
        for ring in 0..10 {
            let (a, b) = (100.0 + 0.45 * ring as f64, 120.0 - 0.45 * ring as f64);
            let e = (b - a) * 0.0335;
            g += &format!(
                "G1 X{a:.2} Y{a:.2} F18000\nG1 Z{z:.3} F9000\n;TYPE:Inner wall\nG1 X{b:.2} Y{a:.2} E{e:.5} F3000\n\
                 G1 X{b:.2} Y{b:.2} E{e:.5}\nG1 X{a:.2} Y{b:.2} E{e:.5}\nG1 X{a:.2} Y{a:.2} E{e:.5}\n"
            );
        }
    }
    g + "G1 Z20 F900\nM104 S0\nM140 S0\nM84\n; EXECUTABLE_BLOCK_END\n\
         ; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\n; printer_model = Snapmaker U1\n\
         ; estimated printing time (normal mode) = 1h 0m 0s\n"
}

/// An honest log of `job()`: a row every 30 s, three minutes a layer, one hour in all.
fn log(filament_mm: f64) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut switches = [0u64; 4];
    let per_row = filament_mm / (LAYERS * 6) as f64;
    for i in 0..LAYERS * 6 {
        let layer = i / 6;
        let head = head_of(layer);
        if i % 6 == 0 && layer > 0 {
            switches[head] += 1;
        }
        let name = ["extruder", "extruder1"][head];
        let mut row = json!({
            "ts": 30 * (i + 1), "state": "printing", "filename": "job.gcode", "layer": layer + 1,
            "total_layer": LAYERS, "print_duration": 30 * (i + 1), "filament_used": per_row * (i + 1) as f64,
            "bed": {"temperature": 60, "target": 60}, "active_extruder": name, "corexyOrigin": {"x": 1, "y": 1},
        });
        for (h, count) in switches.iter().enumerate() {
            row[format!("e{h}")] =
                json!({"error_count": 0, "retry_count": 0, "switch_count": count, "target": 215});
        }
        rows.push(row);
    }
    let mut done = rows[rows.len() - 1].clone();
    done["ts"] = (30 * (LAYERS * 6 + 1)).into();
    done["state"] = "complete".into();
    rows.push(done);
    rows
}

fn file_mm() -> f64 {
    report(&job())
        .heads
        .iter()
        .map(|h| h.deposited_mm3)
        .sum::<f64>()
        / (std::f64::consts::PI * 0.875 * 0.875)
}

fn audit_of(gcode: &str, rows: &[Value]) -> ClosedLoopRunAudit {
    let text = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    audit_named_run(
        gcode.as_bytes(),
        &auto_policy_from_gcode(gcode),
        text.as_bytes(),
        None,
        Some("job.gcode"),
    )
    .unwrap()
}

fn audit(change: impl FnOnce(&mut Vec<Value>)) -> ClosedLoopRunAudit {
    let mut rows = log(file_mm());
    change(&mut rows);
    audit_of(&job(), &rows)
}

/// The log is not VERIFIED, `verdict` says how badly, and a finding gives the reason in words.
fn refused(run: &ClosedLoopRunAudit, verdict: &str, words: &str) {
    assert_eq!(run.verdict, verdict, "{:?}", run.findings);
    assert!(!run.passed);
    assert!(
        run.findings.iter().any(|f| f.contains(words)),
        "{words}: {:?}",
        run.findings
    );
}

#[test]
fn an_honest_log_of_the_file_is_verified() {
    let run = audit(|_| {});
    assert_eq!(run.gcode.toolchange_count, 19);
    assert_eq!(run.verdict, "VERIFIED", "{:?}", run.findings);
    // Small drifts that real prints have are fine: a little less filament, a slower hour,
    // a bed or nozzle nudged on the screen, and a row dropped here and there.
    let drift = audit(|rows| {
        for row in rows.iter_mut() {
            row["filament_used"] = (row["filament_used"].as_f64().unwrap() * 0.97).into();
            row["print_duration"] = (row["print_duration"].as_f64().unwrap() * 1.3).into();
            row["bed"]["target"] = 65.into();
            row["e0"]["target"] = 225.into();
        }
        rows.remove(10);
    });
    assert_eq!(drift.verdict, "VERIFIED", "{:?}", drift.findings);
    // The printer's end steps run while it still says "printing". They can pick up, heat and feed
    // heads in an order the file never does.
    let unloaded = audit(|rows| {
        let done = rows.pop().unwrap();
        for (i, name) in ["extruder3", "extruder3", "extruder", "extruder"]
            .into_iter()
            .enumerate()
        {
            let mut row = rows[rows.len() - 1].clone();
            row["active_extruder"] = name.into();
            row["live_e_vel"] = 3.0.into();
            row["filament_used"] = (row["filament_used"].as_f64().unwrap() + 1.0 + i as f64).into();
            for key in ["e0", "e3"] {
                row[key]["target"] = 250.into();
            }
            rows.push(row);
        }
        rows.push(done);
    });
    assert_eq!(unloaded.verdict, "VERIFIED", "{:?}", unloaded.findings);
}

/// Ten nested squares on one layer: Head 1 prints the outer five, Head 2 the rest. About 21 mm of
/// filament.
fn one_layer_job() -> String {
    let mut g = String::from(
        "; HEADER_BLOCK_START\n; total layer number: 1\n; HEADER_BLOCK_END\n; EXECUTABLE_BLOCK_START\n\
         G90\nM83\nG28\nM140 S60\nM190 S60\nT0\nM109 T0 S215\nM109 T1 S215\n\
         ;LAYER_CHANGE\n;Z:0.200\n;HEIGHT:0.2\nSET_PRINT_STATS_INFO TOTAL_LAYER=1 CURRENT_LAYER=1\n",
    );
    for ring in 0..10 {
        if ring == 5 {
            g += "G1 Z0.8 F9000\nT1\n";
        }
        let (a, b) = (100.0 + 0.45 * ring as f64, 120.0 - 0.45 * ring as f64);
        let e = (b - a) * 0.0335;
        g += &format!(
            "G1 X{a:.2} Y{a:.2} F18000\nG1 Z0.200 F9000\n;TYPE:Inner wall\nG1 X{b:.2} Y{a:.2} E{e:.5} F3000\n\
             G1 X{b:.2} Y{b:.2} E{e:.5}\nG1 X{a:.2} Y{b:.2} E{e:.5}\nG1 X{a:.2} Y{a:.2} E{e:.5}\n"
        );
    }
    g + "G1 Z20 F900\nM104 S0\nM140 S0\nM84\n; EXECUTABLE_BLOCK_END\n\
         ; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PLA;PLA;PLA;PLA\n; printer_model = Snapmaker U1\n"
}

/// E10: "the last layer is the printer's end steps" left a one-layer job with no evidence at all.
#[test]
fn a_one_layer_job_is_held_to_its_heads_and_nozzle_settings() {
    let run = |heads: &[usize], target: u32| {
        let mut switches = [0u64; 4];
        let mut rows: Vec<Value> = heads
            .iter()
            .enumerate()
            .map(|(i, &head)| {
                if i > 0 {
                    switches[head] += 1;
                }
                let name = ["extruder", "extruder1", "extruder2", "extruder3"][head];
                let mut row = json!({
                    "ts": 10 * (i + 1), "state": "printing", "filename": "job.gcode", "layer": 1,
                    "total_layer": 1, "print_duration": 10 * (i + 1), "filament_used": 7.2 * (i + 1) as f64,
                    "live_e_vel": 3.0, "bed": {"temperature": 60, "target": 60},
                    "active_extruder": name, "corexyOrigin": {"x": 1, "y": 1},
                });
                for (h, count) in switches.iter().enumerate() {
                    row[format!("e{h}")] = json!({
                        "error_count": 0, "retry_count": 0, "switch_count": count, "target": target
                    });
                }
                row
            })
            .collect();
        let mut done = rows[rows.len() - 1].clone();
        done["ts"] = 1000.into();
        done["state"] = "complete".into();
        rows.push(done);
        audit_of(&one_layer_job(), &rows)
    };
    let honest = run(&[0, 1], 215);
    assert_eq!(honest.verdict, "VERIFIED", "{:?}", honest.findings);
    // What comes after the whole file is the printer's own.
    let unloaded = run(&[0, 1, 3], 215);
    assert_eq!(unloaded.verdict, "VERIFIED", "{:?}", unloaded.findings);

    // Its own steps may be mixed in, so a mismatch leaves the job unproven and does not fail it.
    refused(&run(&[1, 0, 1], 215), "INCOMPLETE", "with one layer");
    refused(&run(&[0, 1], 260), "INCOMPLETE", "was set to 260 C");
}

/// E10: a tenth less 100 mm is under zero for a small file, so any log had enough filament. No log
/// had too much.
#[test]
fn filament_use_has_a_floor_on_small_files_and_a_ceiling_on_all() {
    let with = |gcode: &str, filament: f64| {
        let mut row = json!({
            "ts": 10, "state": "printing", "filename": "job.gcode", "layer": 1, "total_layer": 1,
            "print_duration": 10, "filament_used": filament, "bed": {"temperature": 60, "target": 60},
            "corexyOrigin": {"x": 1, "y": 1},
        });
        for h in 0..4 {
            row[format!("e{h}")] =
                json!({"error_count": 0, "retry_count": 0, "switch_count": 0, "target": 215});
        }
        let mut done = row.clone();
        done["ts"] = 20.into();
        done["state"] = "complete".into();
        done["e1"]["switch_count"] = 1.into();
        audit_of(gcode, &[row, done])
    };
    let small = one_layer_job();
    // Two heads may prime 150 mm each on top of the file.
    for honest in [12.0, 21.0, 300.0] {
        let run = with(&small, honest);
        assert_eq!(run.verdict, "VERIFIED", "{honest}: {:?}", run.findings);
    }
    refused(&with(&small, 5.0), "INCOMPLETE", "shows 5 mm of filament");
    refused(&with(&small, 400.0), "INCOMPLETE", "shows 400 mm");
    let large = audit(|rows| {
        for row in rows.iter_mut() {
            row["filament_used"] = (row["filament_used"].as_f64().unwrap() * 4.0).into();
        }
    });
    assert_eq!(large.verdict, "INCOMPLETE", "{:?}", large.findings);
}

#[test]
fn a_log_that_shows_too_little_of_the_file_is_not_verified() {
    let filament = audit(|rows| {
        for row in rows.iter_mut() {
            row["filament_used"] = 5.0.into();
        }
    });
    refused(&filament, "INCOMPLETE", "shows 5 mm of filament");

    // One head change where the file has nineteen.
    let one_change = audit(|rows| {
        for (i, row) in rows.iter_mut().enumerate() {
            let head = usize::from(i >= 60);
            row["active_extruder"] = ["extruder", "extruder1"][head].into();
            for h in 0..4 {
                row[format!("e{h}")]["switch_count"] = u64::from(h == 1 && head == 1).into();
            }
        }
    });
    refused(
        &one_change,
        "INCOMPLETE",
        "plans 19 head changes, but the log shows only 1",
    );

    let gap = audit(|rows| {
        rows.drain(20..80);
    });
    refused(&gap, "INCOMPLETE", "skips 31 min of printing");

    let late = audit(|rows| {
        rows.drain(..30);
    });
    refused(&late, "INCOMPLETE", "starts 16 min into the print");

    let quick = audit(|rows| {
        for row in rows.iter_mut() {
            row["print_duration"] = (row["print_duration"].as_f64().unwrap() / 20.0).into();
        }
    });
    refused(&quick, "INCOMPLETE", "but the slicer expected 1 h 0 min");
}

#[test]
fn a_log_of_another_job_is_not_verified() {
    let layers = audit(|rows| {
        for row in rows.iter_mut() {
            row["layer"] = row["layer"].as_u64().unwrap().min(18).into();
            row["total_layer"] = 18.into();
        }
    });
    refused(&layers, "FAILED", "layer mismatch");

    let name = audit(|rows| {
        for row in rows.iter_mut() {
            row["filename"] = "other.gcode".into();
        }
    });
    refused(&name, "FAILED", "other.gcode");

    // Three heads where the file has two: no renumbering explains that.
    let order = audit(|rows| {
        for (i, row) in rows.iter_mut().enumerate() {
            row["active_extruder"] = ["extruder", "extruder1", "extruder2"][i / 6 % 3].into();
        }
    });
    refused(&order, "FAILED", "in an order the file never does");

    // The same order on other heads may be a mapping chosen on the printer. It is not proven.
    let renumbered = audit(|rows| {
        for row in rows.iter_mut() {
            let other = if row["active_extruder"] == "extruder" {
                "extruder2"
            } else {
                "extruder3"
            };
            row["active_extruder"] = other.into();
        }
    });
    refused(
        &renumbered,
        "INCOMPLETE",
        "the file's Head 1 on the printer's Head 3",
    );

    for (key, value, words) in [
        ("bed", 90, "The bed was set to 90 C"),
        ("e1", 260, "Head 2 was set to 260 C"),
    ] {
        let hot = audit(|rows| {
            for row in rows.iter_mut() {
                row[key]["target"] = value.into();
            }
        });
        refused(&hot, "INCOMPLETE", words);
    }

    let cold = audit(|rows| {
        for row in rows.iter_mut() {
            row["bed"] = json!({"temperature": 22});
        }
    });
    refused(&cold, "FAILED", "no bed reading reached 25 C");
    let bed = cold
        .checks
        .iter()
        .find(|c| c.id == "bed_temp_within_bounds")
        .unwrap();
    assert!(
        bed.detail.contains("never read above 22.0 C"),
        "{}",
        bed.detail
    );
}

#[test]
fn a_print_still_running_is_not_called_short() {
    let run = audit(|rows| rows.truncate(30));
    assert_eq!(run.verdict, "INCOMPLETE", "{:?}", run.findings);
    assert!(
        !run.findings
            .iter()
            .any(|f| f.contains("mm of filament") || f.contains("head changes")),
        "{:?}",
        run.findings
    );
}

/// Two heads warm up and are picked before the first layer, and one is parked after the last.
/// Only the changes of the print itself count, the same way in both tools.
#[test]
fn verify_and_the_swap_bill_count_the_same_head_changes() {
    let warm_up = job()
        .replace("M109 T1 S215\n", "M109 T1 S215\nT1\nT0\nT1\n")
        .replace("G1 Z20 F900\n", "G1 Z20 F900\nT0\n");
    for (gcode, label) in [(job(), "plain"), (warm_up, "warm-up and parking")] {
        let bill = build_swap_bill(&gcode, &SwapBillOptions::default());
        assert_eq!(report(&gcode).toolchange_count, 19, "{label}");
        assert_eq!(bill.swaps_total, 19, "{label}");
    }
}

/// Two walls in two materials whose bed windows never meet, at height `z`.
fn two_materials(head: &str, z: f64, materials: &str) -> String {
    format!(
        "{head}G90\nM83\nM140 S65\nM190 S65\nM109 T1 S250\nT0\nM109 T0 S220\n;LAYER_CHANGE\nG1 Z{z} F600\n\
         G1 X100 Y100 F9000\n;TYPE:Inner wall\nG1 X140 E1.34 F1200\nG1 Z{:.2} F600\nT1\nG1 X100 Y100 F9000\nG1 Z{z} F600\n\
         ;TYPE:Inner wall\nG1 X100 Y140 E1.34 F1200\n; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = {materials}\n",
        z + 0.8
    )
}

#[test]
fn the_first_layer_bed_rule_is_only_for_plastic_on_the_bed() {
    const FINISH: &str = "; Drawplate: finish the part\n";
    let mixed = "PLA;PETG;PLA;PLA";
    let has = |gcode: &str| {
        report(gcode)
            .violation_counts_by_code
            .contains_key("IMPOSSIBLE_BED_WINDOW")
    };

    let resume = report(&two_materials(FINISH, 5.0, mixed));
    assert_eq!(resume.verdict, "PASS", "{:?}", resume.violations);
    // The same walls on the bed still cannot share one bed temperature.
    assert!(
        has(&two_materials("G28\n", 0.2, mixed)),
        "ordinary first layer"
    );
    assert!(
        has(&two_materials(FINISH, 0.2, mixed)),
        "a finish file that starts something on the bed"
    );
    // A bed far too hot for the part already printed is still refused.
    let hot = two_materials(FINISH, 5.0, "PLA;PLA;PLA;PLA").replace("S65", "S100");
    assert_ne!(report(&hot).verdict, "PASS");
}
