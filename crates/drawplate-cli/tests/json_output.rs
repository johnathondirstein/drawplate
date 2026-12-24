//! Runs the real `drawplate` program and checks the JSON that scripts and the cockpit read.
use drawplate_3mf::write_pkzip_stored_bytes;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const GCODE: &str = "G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n";

/// A private folder that is removed when the test ends, pass or fail.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("drawplate-json-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        fs::write(self.0.join(name), bytes).unwrap();
        self.path(name)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn drawplate(args: &[&str]) -> (Option<i32>, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_drawplate"))
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let json = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}\n{}", String::from_utf8_lossy(&out.stderr)));
    (out.status.code(), json)
}

/// P0-07: a receipt can belong to a file that did not pass, and the JSON must say so.
#[test]
fn receipt_verify_reports_the_verdict_next_to_the_identity() {
    let dir = TempDir::new("receipt");
    let receipt = dir.path("receipt.json");
    // No nozzle or material is stated, so this check cannot be complete.
    let file = dir.file("part.gcode", GCODE.as_bytes());
    let (exit, checked) = drawplate(&["verify", &file, "--receipt", &receipt]);
    assert_eq!(
        (exit, checked["report"]["verdict"].as_str()),
        (Some(2), Some("INCOMPLETE"))
    );

    let (exit, same) = drawplate(&["receipt", "verify", &file, &receipt]);
    assert_eq!(exit, Some(0));
    assert_eq!(
        (&same["identityMatch"], &same["matched"]),
        (&Value::Bool(true), &Value::Bool(true))
    );
    assert_eq!(same["verdict"], "INCOMPLETE");

    let other = dir.file("other.gcode", format!("{GCODE}G1 X50 E2\n").as_bytes());
    let (exit, changed) = drawplate(&["receipt", "verify", &other, &receipt]);
    assert_eq!(exit, Some(1));
    assert_eq!(
        (&changed["identityMatch"], &changed["matched"]),
        (&Value::Bool(false), &Value::Bool(false))
    );

    // A malformed request must never silently endorse an old stamp or write to an unselected plate.
    let (exit, _) = drawplate(&["verify", &file, "--profile", "u1-0.6-hardened", "--stamp"]);
    assert_eq!(exit, Some(0));
    let stamped = fs::read(&file).unwrap();
    for flags in [
        ["--profile", "invalid"],
        ["--plate", "0"],
        ["--receipt", file.as_str()],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_drawplate"))
            .args(["verify", &file, "--stamp", "--orca"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("Ignore any earlier stamp"));
        assert_eq!(fs::read(&file).unwrap(), stamped);
    }
}

/// P0-07: one plate is not a solution when no bed temperature suits it.
#[test]
fn split_says_when_a_plate_has_no_shared_bed_temperature() {
    let dir = TempDir::new("split");
    let project = write_pkzip_stored_bytes(&[
        ("3D/3dmodel.model", br#"<model><resources><object id="1"/></resources><build><item objectid="1"/></build></model>"#),
        ("Metadata/project_settings.config", br#"{"enable_support":"1","support_interface_filament":"2"}"#),
    ]);
    let input = dir.file("part.3mf", &project);
    for (polymers, unresolved) in [("PLA,PLA,PLA,TPU", false), ("PETG,PLA,PLA,TPU", true)] {
        let (exit, out) = drawplate(&[
            "split",
            &input,
            "--out-dir",
            &dir.path("out"),
            "--nozzle",
            "0.4",
            "--polymers",
            polymers,
        ]);
        assert_eq!(exit, Some(i32::from(unresolved)), "{polymers}");
        assert_eq!(out["files"].as_array().map(Vec::len), Some(1), "{polymers}");
        assert_eq!(out["unresolved"], unresolved, "{polymers}");
        let name = out["files"][0].as_str().unwrap();
        assert_eq!(
            name.ends_with("_no-shared-bed-temperature.3mf"),
            unresolved,
            "{name}"
        );
        assert_eq!(name.ends_with("C.3mf"), !unresolved, "{name}");
    }
}

/// P0-05: the CLI reads a sliced archive's own settings, and says which plate it checked.
#[test]
fn verify_uses_archive_settings_only_for_what_the_gcode_omits() {
    let dir = TempDir::new("archive");
    let settings = br#"{"printer_model":"Snapmaker U1","nozzle_diameter":["0.6","0.6","0.6","0.6"],"filament_type":["PLA","PETG","PLA","TPU"]}"#;
    let declared = format!("; nozzle_diameter = 0.4,0.4,0.4,0.4\n{GCODE}");
    let input = dir.file(
        "part.gcode.3mf",
        &write_pkzip_stored_bytes(&[
            ("Metadata/plate_1.gcode", GCODE.as_bytes()),
            ("Metadata/plate_2.gcode", declared.as_bytes()),
            ("Metadata/project_settings.config", settings),
        ]),
    );

    for (plate, source, nozzle_mm) in [("1", "archive", 0.6), ("2", "headers", 0.4)] {
        let (exit, out) = drawplate(&["verify", &input, "--plate", plate]);
        let report = &out["report"];
        assert_eq!(exit, Some(0), "plate {plate}: {}", report["violations"]);
        assert_eq!(report["nozzleSource"], source);
        assert_eq!(report["appliedNozzleMm"][0], nozzle_mm);
        assert_eq!(report["appliedPolymers"][1], "PETG");
        assert_eq!(report["plateIndex"].to_string(), plate);
        assert_eq!(report["plateCount"], 2);
        assert_eq!(report["checkedScope"], "single_plate");
    }

    // The same G-code without its archive states no nozzle, so nothing is assumed.
    let loose = dir.file("plate_1.gcode", GCODE.as_bytes());
    let (exit, out) = drawplate(&["verify", &loose]);
    assert_eq!(
        (exit, out["report"]["verdict"].as_str()),
        (Some(2), Some("INCOMPLETE"))
    );
}

/// The folder a file sits in on this computer says nothing about its folder on the printer.
#[test]
fn audit_run_treats_a_relative_path_like_an_absolute_one() {
    const GCODE: &str = "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\nG28\nM190 S60\nM83\nT0\n\
        M109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
    let dir = TempDir::new("audit-path");
    fs::create_dir(dir.0.join("sub")).unwrap();
    let absolute = dir.file("sub/job.gcode", GCODE.as_bytes());
    dir.file("sub/other.gcode", GCODE.as_bytes());
    let row = |state: &str, seconds: u32| {
        serde_json::json!({
            "state": state, "filename": "queue/job.gcode", "layer": 1, "total_layer": 1, "print_duration": seconds,
            "filament_used": 3.2, "bedC": 60, "corexyDriftMm": 0, "fileSize": GCODE.len(),
            "e0": {"error_count": 0, "retry_count": 0}
        })
    };
    let telemetry = dir.file(
        "job.jsonl",
        format!("{}\n{}", row("printing", 5), row("complete", 10)).as_bytes(),
    );
    let audit = |path: &str, flags: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_drawplate"))
            .current_dir(&dir.0)
            .args(["audit-run", path, "--telemetry", &telemetry])
            .args(flags)
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let json = |path: &str| -> Value { serde_json::from_str(&audit(path, &["--json"]).1).unwrap() };

    let expected = json(&absolute);
    assert_eq!(expected["verdict"], "VERIFIED", "{}", expected["findings"]);
    for path in ["sub/job.gcode", "./sub/job.gcode", "sub/../sub/job.gcode"] {
        assert_eq!(json(path), expected, "{path}");
    }
    // Another file name is still another job.
    assert_eq!(json("sub/other.gcode")["verdict"], "FAILED");

    // A print without head swaps has no swap time to show.
    let (exit, text) = audit("sub/job.gcode", &[]);
    assert_eq!(exit, Some(0));
    assert!(text.contains("| swaps=0\n"), "{text}");
}

/// Two PLA heads take turns for four layers, with a prime tower.
fn two_heads() -> String {
    let mut g = String::from(
        "; HEADER_BLOCK_START\n; total layer number: 4\n; HEADER_BLOCK_END\n; EXECUTABLE_BLOCK_START\nPRINT_START\nM140 S60\nM190 S60\nG28\nG90\nG21\nM83\nT0\nM109 S220 T0\n",
    );
    for layer in 1..=4 {
        let z = f64::from(layer) * 0.2;
        g += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\nG1 Z{z:.1} F600\n");
        for (head, x) in if layer % 2 == 1 {
            [(0, 60), (1, 160)]
        } else {
            [(1, 160), (0, 60)]
        } {
            if (layer, head) != (1, 0) && (layer % 2 == 1) == (head == 1) {
                g += &format!(
                    "G1 Z{:.1} F600\nT{head}\nM109 S220 T{head}\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX={head}\n\
                     ; WIPE_TOWER_START\n;TYPE:Prime tower\nG1 X200 Y200 F9000\nG1 Z{z:.1} F600\nG1 X220 E0.7 F1800\n; WIPE_TOWER_END\n",
                    z + 1.0
                );
            }
            let far = x + 30;
            g += &format!(
                ";TYPE:Outer wall\nG1 Z{:.1} F600\nG1 X{x} Y60 F9000\nG1 Z{z:.1} F600\nG1 X{far} E1 F1800\nG1 Y90 E1\nG1 X{x} E1\nG1 Y60 E1\n",
                z + 1.0
            );
        }
    }
    g + "G1 Z20 F600\nPRINT_END\n; EXECUTABLE_BLOCK_END\n; filament used [mm] = 17.40, 17.40\n; filament used [cm3] = 0.04, 0.04\n; filament used [g] = 0.05, 0.05\n\
         ; total filament used [g] = 0.10\n; total filament change = 4\n; total layers count = 4\n; CONFIG_BLOCK_START\n; enable_prime_tower = 1\n; timelapse_type = 0\n\
         ; filament_type = PLA;PLA\n; nozzle_diameter = 0.4,0.4,0.4,0.4\n; printer_model = Snapmaker U1\n; CONFIG_BLOCK_END\n"
}

fn spool(head: u8, material: &str) -> Value {
    serde_json::json!({"head": head, "material": material, "color": "red", "nozzleMm": 0.4,
        "tempC": [190, 240], "printTempC": 220, "bedC": [35, 65]})
}

/// The path checker and the normal check are separate, and a plan has to satisfy both. The plan's
/// own summary matters: U1 firmware reads the heads a job needs from it.
#[test]
fn finish_part_writes_only_a_plan_that_also_passes_the_normal_check() {
    let dir = TempDir::new("finish");
    let file = dir.file("part.gcode", two_heads().as_bytes());
    assert_eq!(drawplate(&["verify", &file]).1["report"]["verdict"], "PASS");
    let spools = dir.file(
        "spools.json",
        Value::from(vec![spool(1, "PLA"), spool(2, "PLA")])
            .to_string()
            .as_bytes(),
    );
    let out = dir.path("finish.gcode");
    let ask = |failed: &str, spools: &str, out: &str| {
        drawplate(&[
            "finish-part",
            &file,
            "--failed-head",
            failed,
            "--stop-layer",
            "2",
            "--spools",
            spools,
            "--out",
            out,
        ])
    };

    let (exit, plan) = ask("2", &spools, &out);
    assert_eq!(
        (exit, plan["verdict"].as_str()),
        (Some(0), Some("PROVEN")),
        "{plan}"
    );
    assert_eq!(
        (&plan["printTested"], &plan["checkVerdict"]),
        (&Value::Bool(false), &Value::from("PASS"))
    );
    assert!(
        plan["warning"]
            .as_str()
            .unwrap()
            .contains("ever been printed")
    );
    assert!(plan["certificate"]["pathsOnAnotherHead"].as_u64().unwrap() > 0);
    assert!(
        !plan["ownerChecklist"].as_array().unwrap().is_empty()
            && !plan["notices"].as_array().unwrap().is_empty()
    );
    let written = fs::read_to_string(&out).unwrap();
    assert!(
        !written.lines().any(|l| l == "T1" || l.contains("INDEX=1")),
        "the dead head is never picked"
    );
    let used = written
        .lines()
        .find_map(|l| l.strip_prefix("; filament used [g] = "))
        .unwrap();
    assert!(
        used.ends_with(", 0.00") && !used.starts_with("0.00"),
        "{used}"
    );
    assert_eq!(
        drawplate(&["verify", &out]).1["report"]["verdict"],
        "PASS",
        "the owner can check the file again"
    );

    // The spools may differ from the file, and the file may name only the heads it uses.
    let swapped = dir.file(
        "swapped.json",
        Value::from(vec![spool(1, "PLA"), spool(2, "PETG")])
            .to_string()
            .as_bytes(),
    );
    let (exit, plan) = drawplate(&[
        "finish-part",
        &file,
        "--failed-head",
        "1",
        "--stop-layer",
        "2",
        "--spools",
        &swapped,
        "--take-over-head",
        "2",
        "--allow-material-change",
        "--out",
        &dir.path("petg.gcode"),
    ]);
    assert_eq!(
        (exit, plan["verdict"].as_str()),
        (Some(0), Some("PROVEN")),
        "{plan}"
    );
    assert!(
        plan["checkNotes"]
            .to_string()
            .contains("your choice of PETG"),
        "{plan}"
    );

    // Another material, a spool nobody described, and a path that would destroy an input.
    let petg = dir.file(
        "petg.json",
        Value::from(vec![spool(1, "PETG"), spool(2, "PLA")])
            .to_string()
            .as_bytes(),
    );
    let refused = dir.path("refused.gcode");
    let (exit, plan) = ask("2", &petg, &refused);
    assert_eq!((exit, plan["verdict"].as_str()), (Some(1), Some("REFUSED")));
    let mut vague = spool(1, "PLA");
    vague["printTempC"].take();
    let vague = dir.file(
        "vague.json",
        Value::from(vec![vague, spool(2, "PLA")])
            .to_string()
            .as_bytes(),
    );
    for (spools, out) in [(&vague, &refused), (&spools, &spools), (&spools, &file)] {
        let run = Command::new(env!("CARGO_BIN_EXE_drawplate"))
            .args([
                "finish-part",
                &file,
                "--failed-head",
                "2",
                "--stop-layer",
                "2",
                "--spools",
                spools,
                "--out",
                out,
            ])
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(2));
    }
    assert!(!PathBuf::from(&refused).exists());
    assert_eq!(fs::read_to_string(&file).unwrap(), two_heads());
}

#[test]
fn file_commands_answer_in_json_with_honest_exit_codes() {
    let dir = TempDir::new("tools");
    let file = dir.file("part.gcode", two_heads().as_bytes());

    let (exit, bill) = drawplate(&["swap-bill", &file]);
    assert_eq!(
        (exit, &bill["swapsTotal"], &bill["durationSource"]),
        (Some(0), &Value::from(4), &Value::from("estimate"))
    );

    let (exit, promise) = drawplate(&["surface-promise", &file, "--support-heads", "2"]);
    assert_eq!(
        (exit, promise["overall"].as_str()),
        (Some(1), Some("BROKEN")),
        "Head 2 prints part of the model"
    );
    let bare = dir.file("bare.gcode", GCODE.as_bytes());
    let (exit, promise) = drawplate(&["surface-promise", &bare, "--interface", "PETG"]);
    assert_eq!(
        (exit, promise["overall"].as_str()),
        (Some(2), Some("UNKNOWN")),
        "unlabelled files never pass"
    );

    let (exit, drift) = drawplate(&["asked-vs-got", &file]);
    assert_eq!(
        (exit, &drift[0]["headsExtruding"]),
        (Some(0), &serde_json::json!([0, 1]))
    );

    let machine = dir.file("u1.json", br#"{"result": {"status": {}}}"#);
    let (exit, fit) = drawplate(&["my-u1-fit", &file, "--machine", &machine]);
    assert_eq!(
        (exit, fit["verdict"].as_str()),
        (Some(2), Some("UNKNOWN_MACHINE_PROFILE"))
    );

    // The small file has to show the same problem to the normal check.
    let hot = dir.file(
        "hot.gcode",
        two_heads()
            .replace("G1 X90 E1 F1800", "G1 X90 E1 F18000")
            .as_bytes(),
    );
    let small = dir.path("small.gcode");
    let (exit, cut) = drawplate(&[
        "shrink",
        &hot,
        "--code",
        "VOLUMETRIC_OVERFLOW",
        "--out",
        &small,
    ]);
    assert_eq!((exit, &cut["shrunkFails"]), (Some(0), &Value::Bool(true)));
    assert!(cut["shrunkLines"].as_u64() < cut["originalLines"].as_u64());
    let again = drawplate(&["verify", &small]).1;
    assert!(
        again["report"]["violationCountsByCode"]["VOLUMETRIC_OVERFLOW"].is_u64(),
        "{again}"
    );
}

/// Exit 2 is "could not check", the same as any INCOMPLETE. A fault on a nozzle it knows is still 1.
#[test]
fn a_nozzle_drawplate_has_no_limits_for_exits_two() {
    let dir = TempDir::new("nozzle");
    let run = |nozzle: &str| {
        let too_fast = two_heads()
            .replace("G1 X90 E1 F1800", "G1 X90 E1 F18000")
            .replace(
                "nozzle_diameter = 0.4,0.4,0.4,0.4",
                &format!("nozzle_diameter = {nozzle}"),
            );
        let file = dir.file(&format!("{nozzle}.gcode"), too_fast.as_bytes());
        drawplate(&["verify", &file])
    };
    let (exit, out) = run("0.8");
    assert_eq!(
        (exit, &out["report"]["verdict"]),
        (Some(2), &Value::from("INCOMPLETE")),
        "{out}"
    );
    assert_eq!(out["report"]["violations"], serde_json::json!([]));
    assert_eq!(
        out["report"]["advisories"][0]["code"],
        "UNSUPPORTED_NOZZLE_DIAMETER"
    );
    let (exit, out) = run("0.4");
    assert_eq!(
        (exit, &out["report"]["verdict"]),
        (Some(1), &Value::from("FAIL"))
    );
}

/// Matching on the code alone let the small file show another bug. On public slices it dropped the
/// file's own flow limit, so a move over 14 mm3/s turned into one over the usual 15.
#[test]
fn shrinking_keeps_the_same_finding_not_just_the_same_code() {
    let dir = TempDir::new("shrink");
    let moves = GCODE.replace(
        "G1 X100 E2\n",
        "G1 X100 E2 F12000\nG1 X50 Y52 F1200\nG1 X100 E2 F1200\n",
    );
    let file = dir.file("one.gcode", format!("; filament_type = PLA\n; nozzle_diameter = 0.4\n{moves}; filament_max_volumetric_speed = 5\n").as_bytes());
    let details = |file: &str| -> Vec<String> {
        let found = drawplate(&["verify", file]).1["report"]["violations"]
            .as_array()
            .unwrap()
            .clone();
        found
            .iter()
            .filter(|v| v["code"] == "VOLUMETRIC_OVERFLOW")
            .map(|v| v["detail"].as_str().unwrap().to_owned())
            .collect()
    };
    let asked = details(&file);
    assert!(
        asked.len() == 1 && asked[0].contains("cap 5.00"),
        "{asked:?}"
    );
    let small = dir.path("small.gcode");
    let (exit, cut) = drawplate(&[
        "shrink",
        &file,
        "--code",
        "VOLUMETRIC_OVERFLOW",
        "--out",
        &small,
    ]);
    assert_eq!((exit, &cut["shrunkFails"]), (Some(0), &Value::Bool(true)));
    assert_eq!(details(&small), asked);

    let none = dir.path("none.gcode");
    let run = Command::new(env!("CARGO_BIN_EXE_drawplate"))
        .args(["shrink", &file, "--code", "OUT_OF_ENVELOPE", "--out", &none])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert!(!PathBuf::from(&none).exists());
}

/// `verify` reads a head's flow limit from the archive when the G-code leaves it out. The small file
/// has no archive around it, so the limit has to come along.
#[test]
fn shrinking_an_archive_keeps_the_limits_only_the_archive_holds() {
    let dir = TempDir::new("shrink-archive");
    let gcode = two_heads() + "; filament_max_volumetric_speed = 15\n";
    let gcode = gcode.replace("G1 X190 E1 F1800", "G1 X190 E1 F9000");
    let zip = write_pkzip_stored_bytes(&[
        ("Metadata/plate_1.gcode", gcode.as_bytes()),
        (
            "Metadata/project_settings.config",
            br#"{"printer_model":"Snapmaker U1","filament_max_volumetric_speed":["15","8"]}"#,
        ),
    ]);
    let file = dir.file("two.gcode.3mf", &zip);
    let caps = |file: &str| {
        let report = drawplate(&["verify", file]).1["report"].clone();
        (
            report["violationCountsByCode"]["VOLUMETRIC_OVERFLOW"].is_u64(),
            report["violations"].to_string().contains("cap 8.00"),
        )
    };
    assert_eq!(caps(&file), (true, true));
    let small = dir.path("small.gcode");
    let (exit, cut) = drawplate(&[
        "shrink",
        &file,
        "--code",
        "VOLUMETRIC_OVERFLOW",
        "--out",
        &small,
    ]);
    assert_eq!((exit, &cut["shrunkFails"]), (Some(0), &Value::Bool(true)));
    assert_eq!(caps(&small), (true, true));
}

/// A stamp used to leave a missing checksum missing, and to sign over a wrong one.
#[test]
fn stamping_an_archive_adds_a_missing_checksum_and_refuses_a_wrong_one() {
    let dir = TempDir::new("checksum");
    let gcode = two_heads();
    let plate = ("Metadata/plate_1.gcode", gcode.as_bytes());
    let bare = dir.file("bare.gcode.3mf", &write_pkzip_stored_bytes(&[plate]));
    assert_eq!(drawplate(&["passport", &bare]).0, Some(1));
    let rule = |file: &str, id: &str| {
        let passport = drawplate(&["passport", file]).1;
        let rules = passport["rules"].as_array().unwrap().clone();
        rules.into_iter().find(|r| r["id"] == id).unwrap()["status"].clone()
    };
    assert_eq!(rule(&bare, "P09"), "FAIL");
    let fixed = dir.path("fixed.gcode.3mf");
    drawplate(&["passport", &bare, "--fix", &fixed]);
    assert_eq!(
        (rule(&fixed, "P09"), rule(&fixed, "P11")),
        ("PASS".into(), "PASS".into())
    );

    assert_eq!(drawplate(&["verify", &bare, "--stamp"]).0, Some(0));
    assert_eq!(
        (rule(&bare, "P09"), rule(&bare, "P11")),
        ("PASS".into(), "PASS".into())
    );

    let wrong = write_pkzip_stored_bytes(&[plate, ("Metadata/plate_1.gcode.md5", &[b'0'; 32])]);
    let file = dir.file("wrong.gcode.3mf", &wrong);
    let run = Command::new(env!("CARGO_BIN_EXE_drawplate"))
        .args(["verify", &file, "--stamp"])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&run.stderr).contains("does not match"));
    assert_eq!(
        fs::read(&file).unwrap(),
        wrong,
        "a refused file is left alone"
    );
}

/// Carbon H1: finish-part must reject a plan when spools.json holds a lower-cap filament in the
/// same coarse polymer family (TPU 90A vs TPU 95A HF headers) and refuse mixed nozzle sizes.
#[test]
fn finish_part_respects_same_family_spool_limits_and_rejects_mixed_nozzles() {
    let dir = TempDir::new("finish_h1");
    let e = 10.0 * 100.0 / 40.0 / (std::f64::consts::PI * 0.875 * 0.875);
    let gcode = format!(
        "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = TPU 95A HF\n; filament_settings_id = \"Snapmaker TPU 95A HF @U1\"\nG28\nG90\nM83\nM190 S50\nT0\nM109 S230\n;LAYER_CHANGE\n;Z:0.3\n;HEIGHT:0.3\nG1 X60 Y60 Z0.3 F9000\nG1 X160 Y60 E{e:.5} F2400\n;LAYER_CHANGE\n;Z:0.6\n;HEIGHT:0.3\nG1 X60 Y60 Z0.6 F9000\nG1 X160 Y60 E{e:.5} F2400\n"
    );
    let file = dir.file("tpu_hf.gcode", gcode.as_bytes());
    let spools_90a = dir.file(
        "spools_90a.json",
        br#"[{"head":1,"material":"TPU 90A","color":"black","nozzleMm":0.6,"tempC":[200,240],"printTempC":225,"bedC":[40,60]},{"head":2,"material":"TPU 90A","color":"black","nozzleMm":0.6,"tempC":[200,240],"printTempC":225,"bedC":[40,60]}]"#,
    );
    let out_dir = dir.path("out");
    let (exit, body) = drawplate(&[
        "finish-part",
        &file,
        "--stop-z",
        "0.3",
        "--failed-head",
        "1",
        "--spools",
        &spools_90a,
        "--out",
        &out_dir,
    ]);
    assert_eq!(exit, Some(1), "TPU 90A at 10 mm3/s must be REFUSED: {body}");
    assert_eq!(body["verdict"], "REFUSED", "{body}");
    assert!(
        body["check"]["violationCountsByCode"]["VOLUMETRIC_OVERFLOW"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "expected verify_plan to reject TPU 90A flow limit: {body}"
    );

    // E09: a spool named plainly "TPU" matches what the file is read as, so nothing seemed to differ
    // and the check put the file's own 12 mm3/s back over the spool's 4.2.
    let spools_plain = dir.file(
        "spools_plain.json",
        br#"[{"head":1,"material":"TPU","color":"black","nozzleMm":0.6,"tempC":[200,240],"printTempC":225,"bedC":[40,60]},{"head":2,"material":"TPU","color":"black","nozzleMm":0.6,"tempC":[200,240],"printTempC":225,"bedC":[40,60]}]"#,
    );
    let (exit, body) = drawplate(&[
        "finish-part",
        &file,
        "--stop-z",
        "0.3",
        "--failed-head",
        "1",
        "--spools",
        &spools_plain,
        "--out",
        &out_dir,
    ]);
    assert_eq!(exit, Some(1), "plain TPU at 10 mm3/s: {body}");
    assert!(
        body["check"]["violationCountsByCode"]["VOLUMETRIC_OVERFLOW"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "{body}"
    );

    let spools_mixed = dir.file(
        "spools_mixed.json",
        br#"[{"head":1,"material":"PLA","color":"black","nozzleMm":0.4,"tempC":[190,230],"printTempC":220,"bedC":[35,65]},{"head":2,"material":"PLA","color":"white","nozzleMm":0.6,"tempC":[190,230],"printTempC":220,"bedC":[35,65]}]"#,
    );
    let run = Command::new(env!("CARGO_BIN_EXE_drawplate"))
        .args([
            "finish-part",
            &file,
            "--stop-z",
            "0.3",
            "--failed-head",
            "1",
            "--spools",
            &spools_mixed,
            "--out",
            &out_dir,
        ])
        .output()
        .unwrap();
    assert_ne!(run.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&run.stderr).contains("mixes nozzle sizes"));
}
