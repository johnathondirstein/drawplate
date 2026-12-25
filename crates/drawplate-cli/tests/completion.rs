//! Runs the real `drawplate` program and checks what a person or a script reads from it: the verdict
//! line, the exit code and the files it writes. Each test is one audit finding.
use drawplate_3mf::{inspect_3mf_zip_binary, write_pkzip_stored_bytes};
use drawplate_u1_core::receipt::{FlightCheckReceipt, RECEIPT_RULESET};
use drawplate_u1_core::sha256::sha256_hex;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// A private folder that is removed when the test ends, pass or fail.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "drawplate-completion-{}-{name}",
            std::process::id()
        ));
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

/// Exit code, what was printed, and what was said on the error stream.
fn drawplate(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_drawplate"))
        .args(args)
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (
        out.status.code().unwrap(),
        text(out.stdout),
        text(out.stderr),
    )
}

fn drawplate_json(args: &[&str]) -> (i32, Value) {
    let (exit, out, err) = drawplate(&[args, &["--json"]].concat());
    (
        exit,
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{args:?}: {e}\n{err}")),
    )
}

/// Two PLA heads take turns for four layers, with a prime tower. The normal check passes it.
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

/// The same print with one wall move on the second head far too fast.
fn too_fast() -> String {
    two_heads().replace("G1 X90 E1 F1800", "G1 X90 E1 F18000")
}

/// A sliced archive with these plates, numbered from 1.
fn archive(dir: &TempDir, name: &str, plates: &[&str]) -> String {
    let names: Vec<String> = (1..=plates.len())
        .map(|n| format!("Metadata/plate_{n}.gcode"))
        .collect();
    let entries: Vec<(&str, &[u8])> = names
        .iter()
        .map(String::as_str)
        .zip(plates.iter().map(|g| g.as_bytes()))
        .collect();
    dir.file(name, &write_pkzip_stored_bytes(&entries))
}

fn plate_of(path: &str, number: u32) -> String {
    let entries = inspect_3mf_zip_binary(&fs::read(path).unwrap()).unwrap();
    String::from_utf8(entries[&format!("Metadata/plate_{number}.gcode")].clone()).unwrap()
}

/// COCK1: a failing Plate 2 hid behind a passing Plate 1.
#[test]
fn verify_checks_every_plate_and_the_worst_one_decides() {
    let dir = TempDir::new("plates");
    let (good, bad) = (two_heads(), too_fast());
    let cold = "G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n";

    let both = archive(&dir, "both.gcode.3mf", &[&good, &good]);
    let (exit, out, _) = drawplate(&["verify", &both]);
    assert_eq!(exit, 0, "{out}");
    assert!(
        out.starts_with("[PASS]")
            && out
                .lines()
                .next()
                .unwrap()
                .contains("Plate 1 PASS, Plate 2 PASS"),
        "{out}"
    );

    let mixed = archive(&dir, "mixed.gcode.3mf", &[&good, &bad]);
    let (exit, out, _) = drawplate(&["verify", &mixed]);
    assert_eq!(exit, 1, "{out}");
    assert!(
        out.starts_with("[FAIL]")
            && out
                .lines()
                .next()
                .unwrap()
                .contains("Plate 1 PASS, Plate 2 FAIL"),
        "{out}"
    );
    let (exit, checked) = drawplate_json(&["verify", &mixed]);
    assert_eq!(
        (exit, &checked["verdict"], &checked["report"]["verdict"]),
        (1, &json!("FAIL"), &json!("FAIL"))
    );
    assert_eq!(checked["report"]["checkedScope"], "all_plates");
    assert_eq!(checked["plates"].as_array().unwrap().len(), 2);

    let unsure = archive(&dir, "unsure.gcode.3mf", &[&good, cold]);
    let (exit, out, _) = drawplate(&["verify", &unsure]);
    assert!(exit == 2 && out.starts_with("[INCOMPLETE]"), "{exit} {out}");

    // One plate by name is allowed, and says what it left out.
    let (exit, out, _) = drawplate(&["verify", &mixed, "--plate", "1"]);
    assert_eq!(exit, 0, "{out}");
    assert!(
        out.contains("Checked Plate 1 only. Not checked: Plate 2."),
        "{out}"
    );
    assert_eq!(
        drawplate_json(&["verify", &mixed, "--plate", "1"]).1["notChecked"],
        json!([2])
    );
}

/// A receipt from before a rule change says why it no longer matches, and only that receipt does.
#[test]
fn an_older_receipt_says_which_rules_it_was_written_under() {
    let dir = TempDir::new("older-rules");
    let file = dir.file("two.gcode", two_heads().as_bytes());
    let receipt = dir.path("receipt.json");
    assert_eq!(drawplate(&["verify", &file, "--receipt", &receipt]).0, 0);
    let now: FlightCheckReceipt = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    let mut old = now.clone();
    old.claim.ruleset = RECEIPT_RULESET - 1;
    let reseal = |receipt: &mut FlightCheckReceipt| {
        let claim = serde_json::to_vec(&receipt.claim).unwrap();
        receipt.receipt_id = format!("sha256:{}", sha256_hex(&[&claim]));
    };
    reseal(&mut old);
    let save = |name: &str, receipt: &FlightCheckReceipt| {
        dir.file(name, &serde_json::to_vec(receipt).unwrap())
    };
    let sentence = format!(
        "This receipt was written under ruleset {}. Drawplate now checks with ruleset {RECEIPT_RULESET}, so check the file again.",
        RECEIPT_RULESET - 1
    );

    let saved = save("old.json", &old);
    let (exit, _, err) = drawplate(&["receipt", "verify", &file, &saved]);
    assert!(
        exit == 1 && err.contains("[MISMATCH]") && err.contains(&sentence),
        "{exit} {err}"
    );
    let (exit, said) = drawplate_json(&["receipt", "verify", &file, &saved]);
    assert_eq!((exit, &said["matched"]), (1, &json!(false)));
    assert_eq!(said["olderRules"], json!(sentence));

    // New rules can also change the limits read from the same file, as for a stock multi-head archive.
    let mut other_limits = old.clone();
    other_limits.claim.policy_sha256 = "0".repeat(64);
    reseal(&mut other_limits);
    let (exit, _, err) = drawplate(&[
        "receipt",
        "verify",
        &file,
        &save("limits.json", &other_limits),
    ]);
    assert!(
        exit == 1 && err.contains(&sentence) && err.contains("The limits differ too."),
        "{exit} {err}"
    );

    // Another file, a receipt somebody edited, and today's rules with another result: no excuse.
    let other = dir.file("other.gcode", (two_heads() + "; changed\n").as_bytes());
    let mut edited = old.clone();
    edited.claim.verdict = "FAIL".into();
    let mut same_rules = now.clone();
    same_rules.claim.verdict = "FAIL".into();
    reseal(&mut same_rules);
    for (gcode, saved) in [
        (&other, saved.clone()),
        (&file, save("edited.json", &edited)),
        (&file, save("same-rules.json", &same_rules)),
    ] {
        let (exit, _, err) = drawplate(&["receipt", "verify", gcode, &saved]);
        assert!(
            exit == 1 && err.contains("[MISMATCH]") && !err.contains("written under ruleset"),
            "{saved}: {exit} {err}"
        );
    }
}

/// The first lines a new user reads hold no Rust notation and no "1 head changes".
#[test]
fn head_lines_and_the_swap_bill_read_as_plain_english() {
    let dir = TempDir::new("plain-lines");
    let file = dir.file("two.gcode", two_heads().as_bytes());
    let (_, out, _) = drawplate(&["verify", &file]);
    assert!(
        out.contains("| first_layer=1\n") && !out.contains("Some("),
        "{out}"
    );
    let tower_only = two_heads().replace(";TYPE:Outer wall", ";TYPE:Prime tower");
    let (_, out, _) = drawplate(&["verify", &dir.file("tower.gcode", tower_only.as_bytes())]);
    assert!(
        out.contains("| no model lines found\n") && !out.contains("None"),
        "{out}"
    );
    let bundled =
        |name: &str| format!("{}/../../fixtures/gcode/{name}", env!("CARGO_MANIFEST_DIR"));
    let (_, one, _) = drawplate(&["swap-bill", &bundled("mixed-06.gcode")]);
    assert!(one.starts_with("1 head change, about"), "{one}");
}

/// COCK1: neither a receipt nor a stamp may say PASS for a file with a failing plate.
#[test]
fn receipts_and_stamps_follow_the_whole_archive() {
    let dir = TempDir::new("plate-proofs");
    let (good, bad) = (two_heads(), too_fast());
    let mixed = archive(&dir, "mixed.gcode.3mf", &[&good, &bad]);
    let receipt = dir.path("receipt.json");
    assert_eq!(drawplate(&["verify", &mixed, "--receipt", &receipt]).0, 1);
    let saved: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    assert_eq!(saved["claim"]["verdict"], "FAIL", "{saved}");
    let (exit, out, _) = drawplate(&["receipt", "verify", &mixed, &receipt]);
    assert!(
        exit == 0 && out.contains("verdict=FAIL") && out.contains("Plate 2"),
        "{exit} {out}"
    );

    let both = archive(&dir, "both.gcode.3mf", &[&good, &good]);
    assert_eq!(drawplate(&["verify", &both, "--stamp"]).0, 0);
    for plate in [1, 2] {
        assert!(
            plate_of(&both, plate).contains("sha256:"),
            "Plate {plate} is stamped"
        );
    }
    // Plate 2 changes and fails, so no plate keeps a PASS stamp.
    let stale = plate_of(&both, 2).replace("G1 X90 E1 F1800", "G1 X90 E1 F18000");
    let changed = archive(&dir, "changed.gcode.3mf", &[&plate_of(&both, 1), &stale]);
    assert_eq!(drawplate(&["verify", &changed, "--stamp"]).0, 1);
    for plate in [1, 2] {
        let text = plate_of(&changed, plate);
        assert!(
            !text.contains("sha256:") && text.contains("the latest check was FAIL"),
            "Plate {plate}: {text}"
        );
    }
}

/// COCK1: a command that answers about one plate may not pick one quietly.
#[test]
fn one_plate_commands_ask_which_plate() {
    let dir = TempDir::new("which-plate");
    let good = two_heads();
    let both = archive(&dir, "both.gcode.3mf", &[&good, &good]);
    let status = dir.file("u1.json", br#"{"result": {"status": {}}}"#);
    let telemetry = dir.file("job.jsonl", b"{}");
    let spools = dir.file(
        "spools.json",
        Value::from(vec![spool(1, "PLA"), spool(2, "PLA")])
            .to_string()
            .as_bytes(),
    );
    let out = dir.path("out.gcode");
    let commands: [&[&str]; 6] = [
        &["surface-promise", &both, "--support-heads", "2"],
        &["swap-bill", &both],
        &["my-u1-fit", &both, "--machine", &status],
        &[
            "shrink",
            &both,
            "--code",
            "VOLUMETRIC_OVERFLOW",
            "--out",
            &out,
        ],
        &[
            "finish-part",
            &both,
            "--failed-head",
            "2",
            "--stop-layer",
            "2",
            "--spools",
            &spools,
            "--out",
            &out,
        ],
        &["audit-run", &both, "--telemetry", &telemetry],
    ];
    for command in commands {
        let (exit, stdout, stderr) = drawplate(command);
        assert_eq!(exit, 2, "{command:?}: {stdout}{stderr}");
        assert!(
            stderr.contains("2 plates (Plate 1, Plate 2)") && stderr.contains("--plate"),
            "{command:?}: {stderr}"
        );
        assert!(stdout.is_empty(), "{command:?}: {stdout}");
    }
    let (exit, _, stderr) = drawplate(&["swap-bill", &both, "--plate", "1"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(stderr.contains("Not checked: Plate 2."), "{stderr}");
}

/// TOOL-7: INCOMPLETE is exit 2, as every document says. A found problem stays 1.
#[test]
fn audit_run_exits_2_when_it_is_incomplete() {
    const GCODE: &str = "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\nG28\nM190 S60\nM83\nT0\n\
        M109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
    let dir = TempDir::new("audit-exit");
    let job = dir.file("job.gcode", GCODE.as_bytes());
    let audit = |name: &str, last: &str| {
        // No XY drift reading, so one check stays unconfirmed.
        let row = |state: &str, seconds: u32| {
            json!({
                "state": state, "filename": "job.gcode", "layer": 1, "total_layer": 1, "print_duration": seconds,
                "filament_used": 3.2, "bedC": 60, "fileSize": GCODE.len(), "e0": {"error_count": 0, "retry_count": 0}
            })
        };
        let telemetry = dir.file(
            name,
            format!("{}\n{}", row("printing", 5), row(last, 10)).as_bytes(),
        );
        let (exit, out, _) = drawplate(&["audit-run", &job, "--telemetry", &telemetry]);
        (exit, out)
    };
    let (exit, out) = audit("open.jsonl", "complete");
    assert!(out.starts_with("[INCOMPLETE]"), "{out}");
    assert_eq!(exit, 2, "{out}");
    let (exit, out) = audit("cancelled.jsonl", "cancelled");
    assert!(exit == 1 && out.starts_with("[FAILED]"), "{exit} {out}");

    // A finish plan whose own check could not finish is incomplete too. This file names no nozzle.
    let unsized_file = two_heads().replace("; nozzle_diameter = 0.4,0.4,0.4,0.4\n", "");
    let file = dir.file("unsized.gcode", unsized_file.as_bytes());
    let spools = dir.file(
        "spools.json",
        Value::from(vec![spool(1, "PLA"), spool(2, "PLA")])
            .to_string()
            .as_bytes(),
    );
    let (exit, plan) = drawplate_json(&[
        "finish-part",
        &file,
        "--failed-head",
        "2",
        "--stop-layer",
        "2",
        "--spools",
        &spools,
        "--out",
        &dir.path("f.gcode"),
    ]);
    assert_eq!(
        (
            exit,
            plan["verdict"].as_str(),
            plan["check"]["verdict"].as_str()
        ),
        (2, Some("REFUSED"), Some("INCOMPLETE")),
        "{plan}"
    );
}

/// TOOL-8: text that is not G-code used to get a clean answer and exit 0.
#[test]
fn a_file_without_gcode_is_bad_input() {
    let dir = TempDir::new("not-gcode");
    let words = dir.file("words.gcode", b"hello this is not gcode\n");
    let empty = dir.file("empty.gcode", b"");
    let comments = dir.file("comments.gcode", b"; G1 X5\n; only comments\n");
    let packed = archive(&dir, "words.gcode.3mf", &["Monday: M for more words\n"]);
    for file in [&words, &empty, &comments, &packed] {
        for command in ["asked-vs-got", "swap-bill"] {
            let (exit, out, err) = drawplate(&[command, file]);
            assert_eq!(exit, 2, "{command} {file}: {out}{err}");
            assert!(
                err.contains("no G-code commands"),
                "{command} {file}: {err}"
            );
            assert!(out.is_empty(), "{out}");
        }
    }
    // Line numbers and lower case are still G-code.
    let numbered = dir.file("numbered.gcode", b"N1 g28\nN2 M84\n");
    assert_eq!(drawplate(&["swap-bill", &numbered]).0, 0);
}

/// TOOL-9: every command prints its own usage and exits 0.
#[test]
fn every_command_answers_help() {
    let commands = [
        "verify",
        "receipt",
        "convert",
        "split",
        "audit-run",
        "pair-orca",
        "preview",
        "peel-test",
        "prove",
        "reference-3mf",
        "ripcord-test-plate",
        "surface-promise",
        "swap-bill",
        "passport",
        "asked-vs-got",
        "fit-check",
        "my-u1-fit",
        "shrink",
        "finish-part",
    ];
    for command in commands {
        for flag in ["--help", "-h"] {
            let (exit, out, err) = drawplate(&[command, flag]);
            assert_eq!(exit, 0, "{command} {flag}: {err}");
            assert!(
                out.contains(&format!("drawplate {command}")),
                "{command} {flag}: {out}"
            );
            assert_eq!(
                out.matches("drawplate ").count(),
                1,
                "only its own usage: {out}"
            );
        }
    }
    assert_eq!(drawplate(&["receipt", "verify", "--help"]).0, 0);
    // The full list still names them all.
    let all = drawplate(&["--help"]).2;
    for command in commands {
        assert!(
            all.contains(&format!("drawplate {command}")),
            "{command}: {all}"
        );
    }
}

/// TOOL-13: passport says its verdict, and does not call a plain file a damaged ZIP.
#[test]
fn passport_states_its_verdict_and_names_a_plain_file() {
    let dir = TempDir::new("passport");
    let plain = dir.file("part.gcode", two_heads().as_bytes());
    let fixed = dir.path("fixed.gcode.3mf");
    for args in [
        vec!["passport", &plain],
        vec!["passport", &plain, "--json"],
        vec!["passport", &plain, "--fix", &fixed],
    ] {
        let (exit, out, err) = drawplate(&args);
        assert_eq!(exit, 2, "{args:?}: {out}{err}");
        assert!(
            err.contains("not a .gcode.3mf package") && err.contains("drawplate verify"),
            "{err}"
        );
        assert!(out.is_empty(), "{out}");
    }
    let bare = archive(&dir, "bare.gcode.3mf", &[&two_heads()]);
    let (exit, out, _) = drawplate(&["passport", &bare]);
    assert!(
        exit == 1 && out.starts_with("[REFUSE] bare.gcode.3mf"),
        "{exit} {out}"
    );
    assert_eq!(
        drawplate(&["passport", &bare, "--fix", &fixed]).0,
        drawplate(&["passport", &fixed]).0
    );
    let (exit, out, _) = drawplate(&["passport", &fixed]);
    let first = out.lines().next().unwrap();
    assert!(
        first.starts_with("[PASS")
            || first.starts_with("[REFUSE]")
            || first.starts_with("[NOT FULLY CHECKED]"),
        "{exit} {out}"
    );
}

/// TOOL-10: a bed window with its ends the wrong way round is not a window.
#[test]
fn split_does_not_print_a_backwards_bed_window() {
    let dir = TempDir::new("window");
    let project = write_pkzip_stored_bytes(&[
        ("3D/3dmodel.model", br#"<model><resources><object id="1"/></resources><build><item objectid="1"/></build></model>"#),
        ("Metadata/project_settings.config", br#"{"enable_support":"1","support_interface_filament":"2"}"#),
    ]);
    let input = dir.file("part.3mf", &project);
    let (_, out, _) = drawplate(&[
        "split",
        &input,
        "--out-dir",
        &dir.path("out"),
        "--nozzle",
        "0.4",
        "--polymers",
        "PETG,PLA,PLA,TPU",
    ]);
    let plate = out.lines().find(|l| l.contains("Plate 1:")).unwrap();
    assert!(
        plate.contains("needs at least 70 C but no more than 65 C"),
        "{plate}"
    );
    assert!(!plate.contains("window ["), "{plate}");
}

/// A project set up for these nozzles, with line widths in millimetres.
fn project(dir: &TempDir, name: &str, nozzles: &[&str], extra: Value) -> String {
    let mut settings = json!({"printer_model": "Snapmaker U1", "nozzle_diameter": nozzles, "filament_type": ["PLA", "PLA", "PLA", "PLA"]});
    for (key, value) in extra.as_object().unwrap() {
        settings[key] = value.clone();
    }
    let model = br#"<?xml version="1.0"?><model unit="millimeter"><resources><object id="1" type="model"><mesh><vertices><vertex x="100" y="100" z="0"/><vertex x="120" y="100" z="0"/><vertex x="100" y="120" z="0"/><vertex x="100" y="100" z="20"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="1" v2="2" v3="3"/><triangle v1="2" v2="0" v3="3"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;
    dir.file(
        name,
        &write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", model),
            (
                "Metadata/project_settings.config",
                settings.to_string().as_bytes(),
            ),
        ]),
    )
}

fn settings_of(path: &str) -> Value {
    let entries = inspect_3mf_zip_binary(&fs::read(path).unwrap()).unwrap();
    serde_json::from_slice(&entries["Metadata/project_settings.config"]).unwrap()
}

/// TOOL-2: a 0.6 mm project must not turn into a 0.4 mm one that keeps 0.62 mm lines.
#[test]
fn convert_keeps_the_project_nozzle_and_never_keeps_wrong_line_widths() {
    let dir = TempDir::new("nozzle");
    let wide = json!({"line_width": "0.62", "initial_layer_line_width": "0.68"});
    let six = project(&dir, "six.3mf", &["0.6"; 4], wide.clone());
    let out = dir.path("kept.3mf");
    let (exit, text, err) = drawplate(&["convert", &six, "--out", &out]);
    assert_eq!(exit, 0, "{err}");
    assert!(text.contains("0.6 mm U1"), "{text}");
    let kept = settings_of(&out);
    assert_eq!(
        (
            kept["nozzle_diameter"][0].as_str().unwrap().parse(),
            kept["line_width"].as_str()
        ),
        (Ok(0.6), Some("0.62"))
    );

    let refused = dir.path("refused.3mf");
    let (exit, text, err) = drawplate(&["convert", &six, "--out", &refused, "--nozzle", "0.4"]);
    assert_eq!(exit, 2, "{text}{err}");
    assert!(
        err.contains("0.6 mm nozzle")
            && err.contains("line widths")
            && err.contains("Nothing was written"),
        "{err}"
    );
    assert!(!PathBuf::from(&refused).exists());

    // A 0.8 mm project has no U1 profile here, and two sizes need a choice.
    let eight = project(&dir, "eight.3mf", &["0.8"; 4], wide.clone());
    let two = project(&dir, "two.3mf", &["0.4", "0.4", "0.6", "0.6"], wide.clone());
    for input in [&eight, &two] {
        assert_eq!(
            drawplate(&["convert", input, "--out", &refused]).0,
            2,
            "{input}"
        );
    }
    assert_eq!(
        drawplate(&["convert", &eight, "--out", &refused, "--nozzle", "0.6"]).0,
        2
    );
    assert!(!PathBuf::from(&refused).exists());
    assert_eq!(
        drawplate(&[
            "convert",
            &two,
            "--out",
            &dir.path("two-06.3mf"),
            "--nozzle",
            "0.6"
        ])
        .0,
        0
    );

    // Widths given as a share of the nozzle follow whatever nozzle is chosen.
    let relative = project(
        &dir,
        "relative.3mf",
        &["0.6"; 4],
        json!({"line_width": "105%", "outer_wall_line_width": "0"}),
    );
    assert_eq!(
        drawplate(&[
            "convert",
            &relative,
            "--out",
            &dir.path("relative-04.3mf"),
            "--nozzle",
            "0.4"
        ])
        .0,
        0
    );
}

#[test]
fn convert_names_the_gcode_it_removed() {
    let dir = TempDir::new("removed-gcode");
    let input = project(
        &dir,
        "other.3mf",
        &["0.4"; 4],
        json!({"printer_model": "Bambu Lab P1S", "machine_start_gcode": "M1002 gcode_claim_action : 2"}),
    );
    let out = dir.path("u1.3mf");
    let (exit, text, err) = drawplate(&["convert", &input, "--out", &out]);
    assert_eq!(exit, 0, "{err}");
    assert!(
        text.contains("removed 1 G-code setting (machine_start_gcode)"),
        "{text}"
    );
}

fn spool(head: u8, material: &str) -> Value {
    json!({"head": head, "material": material, "color": "red", "nozzleMm": 0.4,
        "tempC": [190, 240], "printTempC": 220, "bedC": [35, 65]})
}

/// TOOL-5: the loaded spool limits a head, not the material the file happens to name.
#[test]
fn finish_part_limits_a_head_by_its_loaded_spool() {
    let dir = TempDir::new("spool-limit");
    // The file says PETG-CF up to 8 mm^3/s on Head 1, and prints it at about 9.6.
    let file_text = two_heads()
        .replace("F1800\nG1 Y90", "F7200\nG1 Y90")
        .replace(
            "; filament_type = PLA;PLA\n",
            "; filament_type = PETG-CF;PLA\n; filament_max_volumetric_speed = 8,18\n",
        );
    let file = dir.file("part.gcode", file_text.as_bytes());
    let ask = |first: &str, out: &str| {
        let loaded = [spool(1, first), spool(2, "PLA"), spool(3, "PLA")];
        let spools = dir.file(
            "spools.json",
            Value::from(loaded.to_vec()).to_string().as_bytes(),
        );
        drawplate_json(&[
            "finish-part",
            &file,
            "--failed-head",
            "3",
            "--stop-layer",
            "2",
            "--spools",
            &spools,
            "--out",
            &dir.path(out),
        ])
    };
    let (exit, plan) = ask("PLA", "pla.gcode");
    assert_eq!(
        (exit, plan["verdict"].as_str()),
        (0, Some("PROVEN")),
        "{plan}"
    );
    assert!(
        plan["notices"]
            .to_string()
            .contains("Head 1 holds PLA, so it was checked against that spool's limit"),
        "{plan}"
    );
    // The same spool as the file names keeps the file's own lower limit.
    let (exit, plan) = ask("PETG-CF", "petg.gcode");
    assert_eq!(
        (exit, plan["verdict"].as_str()),
        (1, Some("REFUSED")),
        "{plan}"
    );
    assert!(
        plan["check"]["violationCountsByCode"]["VOLUMETRIC_OVERFLOW"].is_u64(),
        "{plan}"
    );
    // A slower spool still refuses the plan.
    let (exit, plan) = ask("TPU", "tpu.gcode");
    assert_eq!(
        (exit, plan["verdict"].as_str()),
        (1, Some("REFUSED")),
        "{plan}"
    );
}

/// TOOL-12: a file named for a PETG release layer must hold one.
#[test]
fn peel_test_names_say_what_the_files_hold() {
    let dir = TempDir::new("peel");
    let none = dir.path("none");
    let (exit, out, err) = drawplate(&[
        "peel-test",
        "--out-dir",
        &none,
        "--polymers",
        "PLA,PLA,PLA,PLA",
    ]);
    assert_eq!(exit, 2, "{out}{err}");
    assert!(
        err.contains("release layer") && err.contains("Nothing was written"),
        "{err}"
    );
    assert!(!PathBuf::from(&none).exists());

    for (polymers, part_a, part_b) in [
        (
            "PLA,PETG,PLA,TPU",
            "peel_test_A_pla_supports.3mf",
            "peel_test_B_petg_release.3mf",
        ),
        (
            "PETG,PLA,PLA,TPU",
            "peel_test_A_petg_supports.3mf",
            "peel_test_B_pla_release.3mf",
        ),
    ] {
        let out_dir = dir.path(polymers);
        let (exit, out, err) =
            drawplate(&["peel-test", "--out-dir", &out_dir, "--polymers", polymers]);
        assert_eq!(exit, 0, "{polymers}: {err}");
        let made: Value = serde_json::from_str(&out).unwrap();
        assert!(made["partA"].as_str().unwrap().ends_with(part_a), "{out}");
        assert!(made["partB"].as_str().unwrap().ends_with(part_b), "{out}");
        assert_eq!(made["releaseSupport"]["applied"], true, "{out}");
    }
}

/// JUDGE9: people read heads as 1 to 4. A T-number belongs to a quoted G-code line.
#[test]
fn reports_count_heads_from_1() {
    let dir = TempDir::new("heads");
    // The second head's wall, so that T1 has to be read as Head 2.
    let file = dir.file(
        "part.gcode",
        two_heads()
            .replace("G1 X190 E1 F1800", "G1 X190 E1 F18000")
            .as_bytes(),
    );
    let (exit, out, _) = drawplate(&["verify", &file]);
    assert_eq!(exit, 1, "{out}");
    assert!(
        out.lines()
            .any(|l| l.contains("[VOLUMETRIC_OVERFLOW]: Head 2 ")),
        "{out}"
    );
    assert!(!out.contains("T0") && !out.contains("T1"), "{out}");
}

/// TOOL-5: the new file names the loaded spools, so a plain `verify` judges what finish-part judged.
#[test]
fn the_finish_file_names_the_loaded_spools() {
    let dir = TempDir::new("spool-header");
    let settings = "; filament_type = PETG-CF;PLA\n; filament_settings_id = \"Snapmaker PETG-CF @U1\";\"Snapmaker PLA Matte @U1\"\n; filament_max_volumetric_speed = 8,18\n";
    let file_text = two_heads()
        .replace("F1800\nG1 Y90", "F7200\nG1 Y90")
        .replace("; filament_type = PLA;PLA\n", settings);
    let file = dir.file("part.gcode", file_text.as_bytes());
    let ask = |first: &str, out: &str| {
        let loaded = [spool(1, first), spool(2, "PLA"), spool(3, "PLA")];
        let spools = dir.file(
            "spools.json",
            Value::from(loaded.to_vec()).to_string().as_bytes(),
        );
        drawplate(&[
            "finish-part",
            &file,
            "--failed-head",
            "3",
            "--stop-layer",
            "2",
            "--spools",
            &spools,
            "--out",
            &dir.path(out),
        ])
    };
    let (exit, out, err) = ask("PLA", "pla.gcode");
    assert_eq!(exit, 0, "{out}{err}");
    assert!(
        out.contains("The new file's settings name PLA for Head 1."),
        "{out}"
    );
    let written = fs::read_to_string(dir.path("pla.gcode")).unwrap();
    assert!(written.contains("; filament_type = PLA;PLA\n"), "{written}");
    assert!(
        written.contains("; filament_settings_id = \"PLA\";\"Snapmaker PLA Matte @U1\"\n"),
        "{written}"
    );
    // Head 2 holds plain PLA, which allows less than the file's 18.
    assert!(
        written.contains("; filament_max_volumetric_speed = 15,15\n"),
        "{written}"
    );
    let (exit, report) = drawplate_json(&["verify", &dir.path("pla.gcode")]);
    assert_eq!(
        (exit, report["report"]["verdict"].as_str()),
        (0, Some("PASS")),
        "{report}"
    );
    let notes = report["report"]["advisories"].to_string();
    assert!(!notes.contains("MATERIAL_"), "{notes}");

    // A head that prints nothing is still named, and so is another grade of the same material.
    let listed = file_text
        .replace(
            "; filament_type = PETG-CF;PLA\n",
            "; filament_type = PETG-CF;PLA;TPU\n",
        )
        .replace(
            "\"Snapmaker PLA Matte @U1\"\n",
            "\"Snapmaker PLA Matte @U1\";\"Snapmaker TPU 95A HF @U1\"\n",
        )
        .replace(
            "filament_max_volumetric_speed = 8,18\n",
            "filament_max_volumetric_speed = 8,18,9\n",
        );
    let listed = dir.file("three.gcode", listed.as_bytes());
    for (third, names, limit) in [
        (
            "PLA",
            "; filament_settings_id = \"PLA\";\"Snapmaker PLA Matte @U1\";\"PLA\"\n",
            "15,15,15",
        ),
        (
            "TPU 90A",
            "; filament_settings_id = \"PLA\";\"Snapmaker PLA Matte @U1\";\"TPU 90A\"\n",
            "15,15,3.2",
        ),
    ] {
        let loaded = [spool(1, "PLA"), spool(2, "PLA"), spool(3, third)];
        let spools = dir.file(
            "three.json",
            Value::from(loaded.to_vec()).to_string().as_bytes(),
        );
        let slow = fs::read_to_string(&listed)
            .unwrap()
            .replace("F7200\nG1 Y90", "F1800\nG1 Y90");
        let slow = dir.file("slow.gcode", slow.as_bytes());
        let out_path = dir.path(&format!("{limit}.gcode"));
        let (exit, out, err) = drawplate(&[
            "finish-part",
            &slow,
            "--failed-head",
            "3",
            "--stop-layer",
            "2",
            "--spools",
            &spools,
            "--out",
            &out_path,
        ]);
        assert_eq!(exit, 0, "{third}: {out}{err}");
        let written = fs::read_to_string(&out_path).unwrap();
        assert!(written.contains(names), "{third}: {written}");
        assert!(
            written.contains(&format!("; filament_max_volumetric_speed = {limit}\n")),
            "{third}: {written}"
        );
    }

    // A material name that could add lines or shift the list is refused.
    for name in ["PLA\nG28", "PLA;PETG", "Mystery"] {
        let (exit, out, err) = ask(name, "bad.gcode");
        assert_eq!(exit, 2, "{name:?}: {out}{err}");
        assert!(err.contains("does not know the material"), "{err}");
    }
    assert!(!PathBuf::from(dir.path("bad.gcode")).exists());
}

/// TOOL-8: "0 different" means nothing when nothing was compared.
#[test]
fn asked_vs_got_exits_2_when_nothing_could_be_compared() {
    let file =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gcode/mixed-06.gcode");
    let file = file.to_str().unwrap();
    let (exit, out, err) = drawplate(&["asked-vs-got", file]);
    assert!(out.contains("Different: 0. Same: 0."), "{out}{err}");
    assert_eq!(exit, 2, "{out}{err}");
    assert!(out.contains("Nothing could be compared"), "{out}");
    let (exit, out, err) = drawplate(&["asked-vs-got", file, "--json"]);
    assert_eq!(exit, 2, "{out}{err}");
    assert!(serde_json::from_str::<Value>(&out).is_ok(), "{out}");
    assert!(err.contains("Nothing could be compared"), "{err}");
}
