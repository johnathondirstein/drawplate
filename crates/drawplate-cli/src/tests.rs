use super::*;
use drawplate_3mf::write_pkzip_stored_bytes;
use drawplate_u1_core::strip_drawplate_stamp;
use std::path::PathBuf;

const PLATE_1: &str = "G28\nG90\nM83\nG1 X10 Y10 Z0.2 F6000\nG1 X20 Y10 E0.5 F1200\n";
const PLATE_2: &str = "G28\nG90\nM83\nG1 X30 Y30 Z0.2 F6000\nG1 X50 Y30 E1.0 F1200\n";

/// A private folder that is removed when the test ends, pass or fail.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("drawplate-cli-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.path(name);
        fs::write(&path, bytes).unwrap();
        path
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

fn run(command: fn(&[String]) -> ExitCode, args: &[&str]) -> String {
    let args: Vec<String> = args.iter().map(|&a| a.to_owned()).collect();
    format!("{:?}", command(&args))
}

fn code(n: u8) -> String {
    format!("{:?}", ExitCode::from(n))
}

fn sliced_archive() -> Vec<u8> {
    write_pkzip_stored_bytes(&[
        ("Metadata/plate_1.gcode", PLATE_1.as_bytes()),
        ("Metadata/plate_2.gcode", PLATE_2.as_bytes()),
    ])
}

#[test]
fn w09_receipt_from_a_sliced_archive_verifies_against_that_archive() {
    let dir = TempDir::new("w09");
    let archive = dir.file("part.gcode.3mf", &sliced_archive());
    let receipt = dir.path("receipt.json");
    let ok = code(0);
    let mismatch = code(1);

    run(cmd_verify, &[&archive, "--receipt", &receipt]);
    assert_eq!(run(cmd_receipt, &["verify", &archive, &receipt]), ok);
    // The receipt names the G-code, so the extracted plate matches and another plate does not.
    let plate = dir.file("plate_1.gcode", PLATE_1.as_bytes());
    assert_eq!(run(cmd_receipt, &["verify", &plate, &receipt]), ok);
    assert_eq!(
        run(cmd_receipt, &["verify", &archive, &receipt, "--plate", "2"]),
        mismatch
    );

    // Plate 2, checked with options that change the policy.
    let options = ["--plate", "2", "--allow-full-bed", "--allow-high-swaps"];
    let mut verify = vec![archive.as_str(), "--receipt", &receipt];
    verify.extend(options);
    run(cmd_verify, &verify);
    let mut check = vec!["verify", archive.as_str(), &receipt];
    check.extend(options);
    assert_eq!(run(cmd_receipt, &check), ok);
    assert_eq!(run(cmd_receipt, &["verify", &archive, &receipt]), mismatch);

    for plate in ["0", "x", "9"] {
        let result = run(
            cmd_receipt,
            &["verify", &archive, &receipt, "--plate", plate],
        );
        assert_eq!(result, code(2), "--plate {plate}");
    }
}

/// The browser marks spools it read from the printer or the archive, and its receipt covers that mark.
#[test]
fn browser_receipts_with_inferred_materials_verify_with_the_matching_source() {
    // The two material lines disagree, so only an owner's own choice can complete this check.
    const GCODE: &str = "; nozzle_diameter = 0.6\n; filament_type = PLA\n; filament_settings_id = Generic TPU\n\
        G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n";
    let dir = TempDir::new("inferred");
    let file = dir.file("part.gcode", GCODE.as_bytes());
    let spools = ["--nozzle", "0.6", "--polymers", "PLA,PLA,PLA,PLA"];
    for source in ["live", "archive"] {
        // The same steps as `verify_gcode_receipt_json`, whose test pins it to this policy.
        let mut policy =
            resolve_policy_for_plate(GCODE, None, Some(0.6), Some(["PLA"; 4]), None).unwrap();
        policy.policy_source = source.into();
        let report = verify_u1_gcode(GCODE, &policy);
        assert_eq!(report.verdict, "INCOMPLETE");
        let receipt = compute_flight_check_receipt(GCODE.as_bytes(), &policy, &report);
        let receipt = dir.file("receipt.json", &serde_json::to_vec(&receipt).unwrap());
        let check =
            |flags: &[&str]| run(cmd_receipt, &[&["verify", &file, &receipt], flags].concat());

        let other = if source == "live" { "archive" } else { "live" };
        assert_eq!(
            check(&[&spools[..], &["--inferred-materials", source]].concat()),
            code(0),
            "{source}"
        );
        assert_eq!(
            check(&[&spools[..], &["--inferred-materials", other]].concat()),
            code(1),
            "{source}"
        );
        assert_eq!(check(&spools), code(1), "{source}");
        // A source that names nothing is refused instead of being ignored.
        assert_eq!(check(&["--inferred-materials", source]), code(2));
        assert_eq!(
            check(&["--inferred-materials", source, "--nozzle", "0.6"]),
            code(2)
        );
        assert_eq!(
            check(&[
                "--inferred-materials",
                source,
                "--profile",
                "u1-0.6-hardened"
            ]),
            code(2)
        );
        assert_eq!(
            check(&[&spools[..], &["--inferred-materials", "custom"]].concat()),
            code(2)
        );
    }
}

#[test]
fn w10_receipt_never_overwrites_the_file_it_describes() {
    let dir = TempDir::new("w10");
    fs::create_dir_all(dir.0.join("sub")).unwrap();
    let inputs = [
        ("part.gcode", PLATE_1.as_bytes().to_vec()),
        ("part.gcode.3mf", sliced_archive()),
    ];
    for (name, bytes) in inputs {
        let input = dir.file(name, &bytes);
        let mut spellings = vec![
            input.clone(),
            dir.path(&format!("./{name}")),
            dir.path(&format!("sub/../{name}")),
        ];
        #[cfg(unix)]
        {
            let (soft, hard) = (
                dir.path(&format!("soft-{name}")),
                dir.path(&format!("hard-{name}")),
            );
            std::os::unix::fs::symlink(&input, &soft).unwrap();
            fs::hard_link(&input, &hard).unwrap();
            spellings.extend([soft, hard]);
        }
        for receipt in &spellings {
            assert_eq!(
                run(cmd_verify, &[&input, "--receipt", receipt]),
                code(2),
                "{receipt}"
            );
            assert_eq!(fs::read(&input).unwrap(), bytes, "{receipt}");
        }
        // A new file next to the input is still fine.
        let receipt = dir.path(&format!("{name}.json"));
        run(cmd_verify, &[&input, "--receipt", &receipt]);
        assert!(fs::read_to_string(&receipt).unwrap().contains("receiptId"));
        assert_eq!(fs::read(&input).unwrap(), bytes);
    }
}

#[test]
fn w10_paths_that_do_not_exist_yet_are_compared_by_folder_and_name() {
    let dir = TempDir::new("w10-missing");
    let path = |name: &str| dir.0.join(name);
    assert!(is_same_file(&path("new.json"), &path("./new.json")));
    assert!(!is_same_file(&path("new.json"), &path("other.json")));
}

#[test]
fn project_and_audit_outputs_refuse_hard_linked_inputs() {
    let dir = TempDir::new("aliases");
    let bytes = include_bytes!("../../../fixtures/peel_test/peel_test_B_petg_release.3mf");
    let input = dir.file("part.3mf", bytes);
    let alias = dir.path("alias.3mf");
    fs::hard_link(&input, &alias).unwrap();
    for command in [cmd_convert, cmd_preview] {
        assert_eq!(run(command, &[&input, "--out", &alias]), code(2));
    }
    let telemetry = dir.file("job.jsonl", b"{}");
    let peel = dir.file("peel.json", b"{}");
    for output in [&alias, &telemetry, &peel] {
        assert_eq!(
            run(
                cmd_audit_run,
                &[
                    &input,
                    "--telemetry",
                    &telemetry,
                    "--peel-receipt",
                    &peel,
                    "--out",
                    output
                ]
            ),
            code(2)
        );
    }
    let out = dir.path("out");
    assert_eq!(run(cmd_split, &[&input, "--out-dir", &out]), code(0));
    let plate = fs::read_dir(&out).unwrap().next().unwrap().unwrap().path();
    fs::remove_file(&plate).unwrap();
    fs::hard_link(&input, &plate).unwrap();
    assert_eq!(run(cmd_split, &[&input, "--out-dir", &out]), code(2));
    assert_eq!(fs::read(input).unwrap(), bytes);
}

/// CG-02: the printer reports the size of the uploaded archive, not of the G-code inside it.
#[test]
fn audit_run_compares_the_archive_size_for_archive_jobs() {
    const GCODE: &str = "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\nG28\nM190 S60\nM83\nT0\n\
        M109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
    let dir = TempDir::new("audit-size");
    let zip = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", GCODE.as_bytes())]);
    let archive = dir.file("job.gcode.3mf", &zip);
    let audit = |size: usize| {
        let row = |state: &str, seconds: u32| {
            format!(
                r#"{{"state":"{state}","filename":"job.gcode.3mf","layer":1,"total_layer":1,"print_duration":{seconds},"filament_used":3.2,"bedC":60,"corexyDriftMm":0,"fileSize":{size},"e0":{{"error_count":0,"retry_count":0}}}}"#
            )
        };
        let trace = format!("{}\n{}", row("printing", 5), row("complete", 10));
        run(
            cmd_audit_run,
            &[
                &archive,
                "--telemetry",
                &dir.file("job.jsonl", trace.as_bytes()),
            ],
        )
    };
    assert_eq!(audit(zip.len()), code(0));
    assert_eq!(audit(GCODE.len()), code(1));
}

#[test]
fn stamp_uses_a_private_file_and_cleans_up_after_failed_rename() {
    let dir = TempDir::new("stamp");
    let file = dir.file(
        "part.gcode",
        b"G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n",
    );
    let old = dir.file("part.gcode.drawplate-tmp", b"untouched");
    assert_eq!(
        run(
            cmd_verify,
            &[&file, "--profile", "u1-0.6-hardened", "--stamp"]
        ),
        code(0)
    );
    let stamped = fs::read(&file).unwrap();
    assert!(strip_drawplate_stamp(&stamped).len() < stamped.len());
    assert_eq!(fs::read(old).unwrap(), b"untouched");
    let folder = dir.path("folder");
    fs::create_dir(&folder).unwrap();
    assert!(write_stamp(&folder, b"test").is_err());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
}

/// P0-07: a recheck that does not pass takes the old receipt away.
#[test]
fn receipt_write_errors_cannot_leave_or_issue_a_stamp_on_recheck() {
    let dir = TempDir::new("receipt-write-error");
    let missing = dir.path("missing-folder/receipt.json");
    let clean = "G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n";
    let options = [
        "--profile",
        "u1-0.6-hardened",
        "--orca",
        "--stamp",
        "--receipt",
        &missing,
    ];
    for extra in ["", "MY_END_PRINT\n", "G1 X50 E2 F60000\n"] {
        let body = format!("{clean}{extra}");
        let prior = append_drawplate_stamp(body.as_bytes(), "sha256:old");
        for raw in [
            prior.clone(),
            write_pkzip_stored_bytes(&[
                ("Metadata/plate_1.gcode", &prior),
                ("Metadata/plate_2.gcode", PLATE_2.as_bytes()),
            ]),
        ] {
            let archive = raw.starts_with(b"PK");
            let file = dir.file(
                if archive {
                    "part.gcode.3mf"
                } else {
                    "part.gcode"
                },
                &raw,
            );
            assert_eq!(
                run(cmd_verify, &[&[file.as_str()][..], &options].concat()),
                code(3)
            );
            let updated = fs::read(&file).unwrap();
            let (gcode, _) = plate_gcode(&updated, None, &file).unwrap();
            assert_eq!(stamped_receipt_id(&gcode), None);
            assert_eq!(strip_drawplate_stamp(&gcode).as_ref(), body.as_bytes());
            if archive {
                assert_eq!(
                    &*plate_gcode(&updated, Some(2), &file).unwrap().0,
                    PLATE_2.as_bytes()
                );
            }
        }
    }
    let invalid = append_drawplate_stamp(b"\xff\n", "sha256:old");
    let file = dir.file("invalid.gcode", &invalid);
    assert_eq!(
        run(cmd_verify, &[&file, "--stamp", "--receipt", &missing]),
        code(3)
    );
    assert_eq!(stamped_receipt_id(&fs::read(&file).unwrap()), None);
    let file = dir.file("read-only.gcode", &invalid);
    assert_eq!(run(cmd_verify, &[&file, "--receipt", &missing]), code(3));
    assert_eq!(fs::read(&file).unwrap(), invalid);
}

#[test]
fn a_failed_or_incomplete_recheck_removes_the_old_stamp() {
    const GCODE: &str = "G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n";
    const TOO_FAST: &str = "G1 X50 E2 F60000\n";
    let dir = TempDir::new("stale-stamp");
    let file = dir.file("part.gcode", GCODE.as_bytes());
    let profile = ["--profile", "u1-0.6-hardened", "--stamp"];
    let verify = |extra: &[&str]| run(cmd_verify, &[&[file.as_str()][..], extra].concat());
    assert_eq!(verify(&profile), code(0));
    let stamped = fs::read(&file).unwrap();
    assert!(stamped_receipt_id(&stamped).is_some());

    // No profile means no nozzle or material, so the check is INCOMPLETE. The Orca hook still exports.
    for (extra, exit) in [(vec!["--stamp"], 2), (vec!["--stamp", "--orca"], 0)] {
        fs::write(&file, &stamped).unwrap();
        assert_eq!(verify(&extra), code(exit));
        let now = fs::read(&file).unwrap();
        assert_eq!(stamped_receipt_id(&now), None);
        assert!(String::from_utf8_lossy(&now).contains("the latest check was INCOMPLETE"));
        assert_eq!(&*strip_drawplate_stamp(&now), GCODE.as_bytes());
    }

    // The receipt is found even with G-code added below it.
    fs::write(&file, [&stamped[..], TOO_FAST.as_bytes()].concat()).unwrap();
    assert_eq!(verify(&profile), code(1));
    let now = fs::read(&file).unwrap();
    assert_eq!(stamped_receipt_id(&now), None);
    assert_eq!(
        &*strip_drawplate_stamp(&now),
        format!("{GCODE}{TOO_FAST}").as_bytes()
    );

    // A file that never had a receipt is left exactly as it was.
    fs::write(&file, GCODE).unwrap();
    assert_eq!(verify(&["--stamp"]), code(2));
    assert_eq!(fs::read(&file).unwrap(), GCODE.as_bytes());

    // The same holds inside a sliced archive.
    let old = append_drawplate_stamp(PLATE_1.as_bytes(), "sha256:old");
    let archive = dir.file(
        "part.gcode.3mf",
        &write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", &old)]),
    );
    assert_ne!(run(cmd_verify, &[&archive, "--stamp"]), code(0));
    let repacked = fs::read(&archive).unwrap();
    let (plate, _) = plate_gcode(&repacked, None, "part").unwrap();
    assert_eq!(stamped_receipt_id(&plate), None);
    assert_eq!(&*strip_drawplate_stamp(&plate), PLATE_1.as_bytes());
}

/// P1-09: Orca starts the hook with a short PATH, from whatever folder the user chose.
#[cfg(unix)]
#[test]
fn hook_finds_the_verifier_with_a_short_path_and_awkward_folder_names() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("hook Ünï $HOME");
    for folder in ["scripts", "target/release", "target/debug", "drawplate"] {
        fs::create_dir_all(dir.0.join(folder)).unwrap();
    }
    let hook = dir.path("scripts/orca-postprocess.sh");
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/orca-postprocess.sh"
        ),
        &hook,
    )
    .unwrap();
    let gcode = dir.file("my plate ü.gcode", b"G28\n");
    let run_hook = |bin: Option<&str>| {
        let mut command = std::process::Command::new("bash");
        command
            .args([hook.as_str(), gcode.as_str(), "--allow-full-bed"])
            .env("PATH", "/usr/bin:/bin")
            .env_remove("DRAWPLATE_BIN");
        if let Some(bin) = bin {
            command.env("DRAWPLATE_BIN", bin);
        }
        let out = command.output().unwrap();
        (out.status.code(), String::from_utf8(out.stderr).unwrap())
    };
    let fake = |name: &str| {
        let path = dir.file(
            name,
            format!("#!/bin/sh\nprintf '%s|' '{name}' \"$@\"\nexit 1\n").as_bytes(),
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let ran = |name: &str| {
        (
            Some(1),
            format!("{name}|verify|{gcode}|--stamp|--orca|--allow-full-bed|"),
        )
    };

    // `../drawplate` is a folder for now, which is not a verifier.
    let (exit, message) = run_hook(None);
    assert_eq!(exit, Some(3), "{message}");
    // Lowest priority first, so each new one must win over all the earlier ones.
    for name in [
        "target/debug/drawplate",
        "target/release/drawplate",
        "scripts/drawplate",
    ] {
        fake(name);
        assert_eq!(run_hook(None), ran(name));
    }
    fs::remove_dir(dir.0.join("drawplate")).unwrap();
    fake("drawplate");
    assert_eq!(run_hook(None), ran("drawplate"));
    let chosen = fake("my verifier");
    assert_eq!(run_hook(Some(&chosen)), ran("my verifier"));
}

#[test]
fn cli_checks_plate_numbers_and_printer_before_verification() {
    let archive = write_pkzip_stored_bytes(&[
        ("Metadata/plate_2.gcode", PLATE_2.as_bytes()),
        ("Metadata/plate_9.gcode", PLATE_1.as_bytes()),
    ]);
    assert_eq!(
        plate_gcode(&archive, Some(2), "part").unwrap().0,
        PLATE_2.as_bytes()
    );
    for extra in [
        "Metadata/plate_02.gcode",
        "Metadata/project_settings.config",
    ] {
        let archive = write_pkzip_stored_bytes(&[
            ("Metadata/plate_2.gcode", PLATE_2.as_bytes()),
            (extra, br#"{"printer_model":"Prusa MK4"}"#),
        ]);
        assert!(plate_gcode(&archive, Some(2), "part").is_err());
    }
}

/// JUDGE9: the shapes the engine's messages give a head, and the G-code that must stay as it is.
#[test]
fn heads_are_named_from_1_outside_quoted_gcode() {
    for (engine, people) in [
        (
            "T3 volumetric flow 12.82 mm^3/s.",
            "Head 4 volumetric flow 12.82 mm^3/s.",
        ),
        (
            "Required Head 2 (T1) deposits no model geometry.",
            "Required Head 2 deposits no model geometry.",
        ),
        (
            "Tool switch/pickup to T1 (Head 2) while Z is low.",
            "Tool switch/pickup to Head 2 while Z is low.",
        ),
        (
            "G-code extrudes on logical T0 (physical Head 3).",
            "G-code extrudes on Head 3.",
        ),
        (
            "Head T0: line 4; head T1 has a 0.4 mm nozzle.",
            "Head 1: line 4; head 2 has a 0.4 mm nozzle.",
        ),
        ("Stuck on tool T2.", "Stuck on head 3."),
        (
            "Line 9 is `M104 S220 T1`, then M109 S215 T0.",
            "Line 9 is `M104 S220 T1`, then M109 S215 T0.",
        ),
        (
            "filament 5 (T4), INDEX=1, PETG-T1X.",
            "filament 5 (T4), INDEX=1, PETG-T1X.",
        ),
    ] {
        assert_eq!(heads_from_one(engine, "Head"), people);
    }
    assert_eq!(
        heads_from_one("T1 was sliced, not T2.", "filament"),
        "Filament 2 was sliced, not filament 3."
    );
}

/// Plates are unpacked one at a time, so the limit has to look at all of them before the first one.
#[test]
fn plates_that_are_too_large_together_are_refused_before_any_is_unpacked() {
    const MB: u32 = 1024 * 1024;
    let junk = vec![0; 25 * MB as usize];
    let declaring = |plates: u32, each: u32, junk: &[u8]| {
        let names: Vec<_> = (1..=plates)
            .map(|n| format!("Metadata/plate_{n}.gcode"))
            .collect();
        let mut files: Vec<_> = names.iter().map(|n| (n.as_str(), &b"G28\n"[..])).collect();
        files.push(("junk.bin", junk));
        let mut zip = write_pkzip_stored_bytes(&files);
        // The file list is the last thing in the archive, and gives the size of each plate.
        for name in &names {
            let listed = |w: &[u8]| w == name.as_bytes();
            let at = zip.windows(name.len()).rposition(listed).unwrap() - 46;
            zip[at + 24..at + 28].copy_from_slice(&each.to_le_bytes());
        }
        zip
    };
    let ask = CheckOptions::default();
    let refusal = |zip: &[u8], number| check_plates(zip, number, "part", &ask).err().unwrap();

    // A real print could be this large, so one plate of it can still be asked for.
    let large = declaring(3, 800 * MB, &junk);
    let all = refusal(&large, None);
    assert!(
        all.contains("it holds 2425 MB and the limit is 2048 MB"),
        "{all}"
    );
    assert!(all.ends_with("add --plate N."), "{all}");
    let one = refusal(&large, Some(2));
    assert!(
        one.contains("gives the wrong size for a file inside it, so nothing was checked"),
        "{one}"
    );

    // Nothing this small holds 11 GB, so asking for one plate does not open it either.
    let bomb = declaring(11, 1_000 * MB, b"");
    for number in [None, Some(1)] {
        let text = refusal(&bomb, number);
        assert!(text.ends_with("so it was not opened."), "{text}");
    }
}

/// The stamp goes on each plate of its own, with the receipt of that plate.
#[test]
fn every_plate_of_an_archive_gets_its_own_stamp() {
    let dir = TempDir::new("stamp-plates");
    let plate = |x| format!("G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X{x} E2\n");
    let plates = [plate(100), plate(110)];
    let zip = write_pkzip_stored_bytes(&[
        ("Metadata/plate_1.gcode", plates[0].as_bytes()),
        ("Metadata/plate_2.gcode", plates[1].as_bytes()),
    ]);
    let file = dir.file("part.gcode.3mf", &zip);
    let raw = fs::read(&file).unwrap();
    let profile = ["--profile", "u1-0.6-hardened", "--stamp"];
    let ask = CheckOptions {
        preset: Some(profile[1]),
        ..Default::default()
    };
    let ids: Vec<_> = check_plates(&raw, None, &file, &ask)
        .unwrap()
        .into_iter()
        .map(|one| one.receipt.receipt_id)
        .collect();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(
        run(cmd_verify, &[&[file.as_str()][..], &profile].concat()),
        code(0)
    );
    let stamped = fs::read(&file).unwrap();
    for (number, (plain, id)) in (1..).zip(plates.iter().zip(&ids)) {
        let (gcode, _) = plate_gcode(&stamped, Some(number), &file).unwrap();
        assert_eq!(&*strip_drawplate_stamp(&gcode), plain.as_bytes());
        assert_eq!(stamped_receipt_id(&gcode), Some(id.as_str()));
    }
}
