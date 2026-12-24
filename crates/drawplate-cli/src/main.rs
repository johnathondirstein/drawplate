#![forbid(unsafe_code)]

//! Cross-platform CLI for Drawplate for Snapmaker U1 (`drawplate`).
//! Exit codes:
//!   0 = verification passed with complete modeled coverage
//!   1 = verification detected one or more physics/safety violations
//!   2 = invalid CLI arguments, malformed/binary input, or incomplete macro coverage
//!   3 = I/O or runtime failure

mod file_tools;
mod pair_orca;

use drawplate_3mf::{
    BambuConvertOptions, build_peel_test_pair, build_peel_test_stl, convert_bambu_3mf_to_u1,
    sliced::PlateInfo, split_3mf_by_bed_temp,
};
use drawplate_u1_core::gcode_file::GcodeFile;
use drawplate_u1_core::{
    FlightCheckReceipt, U1GcodeVerifyPolicy, U1GcodeVerifyReport, audit_covered_run,
    build_reference_four_head_3mf, compute_flight_check_receipt, compute_scar_map,
    decode_gcode_bytes,
    mesh3mf::load_3mf_scene_from_bytes,
    preview_sheet_from_bytes,
    profiles::{build_u1_printer_profile, resolve_policy_for_gcode, resolve_policy_for_plate},
    receipt::{append_drawplate_stamp, stamped_receipt_id, supersede_drawplate_stamp},
    run_offline_proof_suite, verify_u1_gcode,
};
use std::borrow::Cow;
use std::fs;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::ExitCode;

type ParsedFlags<'a> = (
    Vec<&'a str>,
    std::collections::HashMap<&'a str, &'a str>,
    std::collections::HashSet<&'a str>,
);

fn parse_flags<'a>(
    args: &'a [String],
    value_flags: &[&str],
    bool_flags: &[&str],
) -> Result<ParsedFlags<'a>, String> {
    let mut positional = Vec::new();
    let mut values = std::collections::HashMap::new();
    let mut bools = std::collections::HashSet::new();
    let mut i = 0;
    while i < args.len() {
        let cur = args[i].as_str();
        if value_flags.contains(&cur) {
            let Some(val) = args.get(i + 1) else {
                return Err(format!("Flag {cur} requires a value."));
            };
            values.insert(cur, val.as_str());
            i += 2;
        } else if bool_flags.contains(&cur) {
            bools.insert(cur);
            i += 1;
        } else if cur.starts_with('-') {
            return Err(format!("Unknown flag: {cur}"));
        } else {
            positional.push(cur);
            i += 1;
        }
    }
    Ok((positional, values, bools))
}

const CORE_USAGE: &str = "\
drawplate verify <file.gcode|file.gcode.3mf> [--profile auto|u1-0.4-stock|u1-0.6-hardened|u1-0.4-mixed|u1-0.6-mixed]
[--nozzle 0.4|0.6 --polymers PLA,PETG,PLA,TPU] [--plate 1] [--allow-full-bed] [--allow-high-swaps] [--receipt out.json] [--stamp] [--orca] [--json]
drawplate receipt verify <file.gcode|file.gcode.3mf> <receipt.json> [--plate 1] [--profile ...]
[--nozzle 0.4|0.6 --polymers PLA,PETG,PLA,TPU [--inferred-materials live|archive]]
[--allow-full-bed] [--allow-high-swaps] [--json]
drawplate convert <input.3mf> --out <output.3mf> [--nozzle 0.4|0.6]
[--polymers PLA,PETG,PLA,TPU] [--preserve-source] [--enable-supports] [--promote-support] [--json]
drawplate split <input.3mf> --out-dir <dir> [--nozzle 0.4|0.6]
[--polymers PETG-CF,PETG,PLA,TPU] [--json]
drawplate audit-run <file.gcode|file.gcode.3mf> --telemetry <log.jsonl> [--peel-receipt <peel.json>]
[--nozzle 0.4|0.6 --polymers PETG-CF,PETG,PLA,TPU] [--out <audit.json>] [--json]
drawplate pair-orca [--status | --unpair] [--profile-dir <dir>] [--hook <path>] [--json]
drawplate peel-test --out-dir <dir> [--nozzle 0.4|0.6] [--polymers PLA,PETG,PLA,TPU]
drawplate preview <input.3mf> --out <sheet.png> [--buddy auto|mug|iphone|cat|hand|none] [--json]
drawplate ripcord-test-plate --out <plate.3mf>
drawplate reference-3mf --out <reference.3mf>
drawplate prove --offline [--json]
";

fn usage() {
    eprintln!(
        "Drawplate for Snapmaker U1 (v{})\n\
         Every strand, gauged before Layer 1.\n\
         \n\
         Usage:\n\
         {CORE_USAGE}{}\n\
         Exit codes:\n\
           0 = pass | 1 = violation found | 2 = invalid input / incomplete coverage | 3 = runtime error\n\
           --stamp writes only on PASS, and removes an old stamp on any other result. --orca allows INCOMPLETE with an unstamped export warning.",
        env!("CARGO_PKG_VERSION"),
        file_tools::USAGE
    );
}

/// The usage lines that belong to one command, or nothing for a word that is not a command.
fn usage_for(cmd: &str) -> Option<String> {
    let mut keep = false;
    let lines: Vec<&str> = CORE_USAGE
        .lines()
        .chain(file_tools::USAGE.lines())
        .filter(|line| {
            if let Some(rest) = line.strip_prefix("drawplate ") {
                keep = rest.split(' ').next() == Some(cmd);
            }
            keep
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        usage();
        return ExitCode::from(2);
    };
    let rest = &args[1..];

    // Asked before the command reads anything, so help never checks, writes or fails.
    if rest.iter().any(|a| a == "-h" || a == "--help")
        && let Some(help) = usage_for(cmd)
    {
        println!("Usage:\n{help}");
        return ExitCode::SUCCESS;
    }

    match cmd {
        "-h" | "--help" | "help" => {
            usage();
            ExitCode::SUCCESS
        }
        "--version" | "-V" => {
            println!("drawplate {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "verify" => {
            let result = cmd_verify(rest);
            // Argument, input and I/O errors can prevent a safe rewrite of the selected plate.
            if result != ExitCode::SUCCESS
                && result != ExitCode::from(1)
                && rest.iter().any(|arg| arg == "--stamp")
            {
                eprintln!("Drawplate could not finish this check. Ignore any earlier stamp.");
            }
            result
        }
        "receipt" => cmd_receipt(rest),
        "convert" => cmd_convert(rest),
        "split" => cmd_split(rest),
        "audit-run" => cmd_audit_run(rest),
        "pair-orca" => pair_orca::cmd_pair_orca(rest),
        "preview" => cmd_preview(rest),
        "peel-test" => cmd_peel_test(rest),
        "reference-3mf" => cmd_generate(rest, build_reference_four_head_3mf),
        "ripcord-test-plate" => cmd_generate(rest, drawplate_3mf::ripcord::test_plate_abcd_d12),
        "prove" => cmd_prove(rest),
        other => file_tools::run(other, rest).unwrap_or_else(|| {
            eprintln!("Unknown command: {other}");
            usage();
            ExitCode::from(2)
        }),
    }
}

fn parse_four_polymers(raw: &str) -> Result<[&str; 4], String> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 4 || parts.iter().any(|p| p.is_empty()) {
        return Err(
            "--polymers requires 4 comma-separated names (e.g. PLA,PETG,PLA,TPU).".to_owned(),
        );
    }
    Ok([parts[0], parts[1], parts[2], parts[3]])
}

/// Reads `--plate`, which counts from 1.
fn parse_plate(raw: Option<&&str>) -> Result<Option<u32>, String> {
    match raw.map(|raw| (raw, raw.parse::<u32>())) {
        None => Ok(None),
        Some((_, Ok(plate))) if plate >= 1 => Ok(Some(plate)),
        Some((raw, _)) => Err(format!(
            "Invalid --plate value: {raw} (expected positive integer like 1)."
        )),
    }
}

/// G-code to check, plus its plate when it came out of a sliced `.gcode.3mf`.
type PlateGcode<'a> = (Cow<'a, [u8]>, Option<PlateInfo>);

/// Unpacks one plate of a sliced `.gcode.3mf` (the first by default). Every other input is
/// returned as it is, so an unsliced `.3mf` or an arbitrary ZIP is still rejected as G-code.
fn plate_gcode<'a>(
    raw: &'a [u8],
    plate: Option<u32>,
    path: &str,
) -> Result<PlateGcode<'a>, String> {
    if !raw.starts_with(b"PK\x03\x04") {
        return Ok((raw.into(), None));
    }
    let (bytes, info) = drawplate_3mf::sliced::selected_gcode(raw, plate)
        .map_err(|e| format!("Cannot read {path}: {e}"))?;
    Ok((bytes.into(), Some(info)))
}

/// Every plate number of a sliced archive, and nothing for any other input.
fn plate_numbers(raw: &[u8]) -> Vec<u32> {
    if !raw.starts_with(b"PK\x03\x04") {
        return Vec::new();
    }
    drawplate_3mf::sliced::inspect(raw)
        .map(|i| i.plates.iter().map(|p| p.index).collect())
        .unwrap_or_default()
}

fn plate_list(plates: &[u32]) -> String {
    plates
        .iter()
        .map(|n| format!("Plate {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Says what was left out when `--plate` picked one plate of several.
fn scope_note(raw: &[u8], plate: Option<u32>) -> Option<(String, Vec<u32>)> {
    let plate = plate?;
    let others: Vec<u32> = plate_numbers(raw)
        .into_iter()
        .filter(|&n| n != plate)
        .collect();
    (!others.is_empty()).then(|| {
        (
            format!(
                "Checked Plate {plate} only. Not checked: {}.",
                plate_list(&others)
            ),
            others,
        )
    })
}

/// For a command whose answer covers one plate. With several plates it needs `--plate`, so that a
/// quiet default can never pass for the whole file.
fn one_plate_gcode<'a>(
    raw: &'a [u8],
    plate: Option<u32>,
    path: &str,
) -> Result<PlateGcode<'a>, String> {
    let selected = plate_gcode(raw, plate, path)?;
    if plate.is_none() && selected.1.as_ref().is_some_and(|p| p.count > 1) {
        let plates = plate_numbers(raw);
        return Err(format!(
            "{path} holds {} plates ({}) and this command answers about one. Nothing was checked. Add --plate N.",
            plates.len(),
            plate_list(&plates)
        ));
    }
    if let Some((note, _)) = scope_note(raw, plate) {
        eprintln!("{note}");
    }
    Ok(selected)
}

/// What the caller asked of a check, apart from the file.
#[derive(Default)]
struct CheckOptions<'a> {
    preset: Option<&'a str>,
    nozzle_mm: Option<f64>,
    polymers: Option<[&'a str; 4]>,
    allow_full_bed: bool,
    allow_high_swaps: bool,
    /// How the browser came by the materials, which its receipt covers.
    policy_source: Option<&'a str>,
}

impl CheckOptions<'_> {
    fn apply(&self, policy: &mut U1GcodeVerifyPolicy) {
        if let Some(source) = self.policy_source {
            policy.policy_source = source.into();
        }
        policy.allow_full_bed = self.allow_full_bed;
        policy.allow_high_swaps = self.allow_high_swaps;
    }
}

/// One checked plate, or one checked loose file. Its G-code is not kept: a file can hold many
/// plates, and all of them at once may not fit in memory.
struct Checked {
    /// The receipt its stamp names, if it has one.
    stamped_id: Option<String>,
    plate: Option<PlateInfo>,
    report: U1GcodeVerifyReport,
    receipt: FlightCheckReceipt,
}

/// Checks loose G-code straight from the disk, with only a small part of it in memory at a time.
/// `None` for anything that has to be read whole: an archive, a file with a receipt in it, a pipe,
/// and what is not plain G-code text.
fn check_on_disk(path: &str, ask: &CheckOptions) -> std::io::Result<Option<Checked>> {
    let source = fs::File::open(path)?;
    if !source.metadata()?.is_file() {
        return Ok(None);
    }
    check_in_pieces(source, None, ask)
}

/// `None` when the G-code has to be in memory as a whole, to check it or to say what is wrong.
fn check_in_pieces(
    source: impl Read + Seek + Send,
    plate: Option<PlateInfo>,
    ask: &CheckOptions,
) -> std::io::Result<Option<Checked>> {
    let Some(mut file) = GcodeFile::open(source)? else {
        return Ok(None);
    };
    let policy = file.resolve_policy(ask.preset, ask.nozzle_mm, ask.polymers, plate.as_ref());
    let Ok(mut policy) = policy else {
        return Ok(None);
    };
    ask.apply(&mut policy);
    let (mut report, receipt) = file.verify(&policy)?;
    report.note_plate(plate.as_ref());
    Ok(Some(Checked {
        stamped_id: None,
        plate,
        report,
        receipt,
    }))
}

fn check_plate(
    raw: &[u8],
    number: Option<u32>,
    path: &str,
    ask: &CheckOptions,
) -> Result<Checked, String> {
    // Whatever is wrong with an archive shows again below, where it is reported.
    if raw.starts_with(b"PK\x03\x04")
        && let Ok((source, plate)) = drawplate_3mf::sliced::selected_reader(raw, number)
        && let Ok(Some(checked)) = check_in_pieces(source, Some(plate), ask)
    {
        return Ok(checked);
    }
    let (gcode, plate) = plate_gcode(raw, number, path)?;
    let default_policy = U1GcodeVerifyPolicy::default();
    let (policy, mut report) = match decode_gcode_bytes(&gcode, &default_policy) {
        Ok(text) => {
            let mut policy = resolve_policy_for_plate(
                text,
                ask.preset,
                ask.nozzle_mm,
                ask.polymers,
                plate.as_ref(),
            )?;
            ask.apply(&mut policy);
            let report = verify_u1_gcode(text, &policy);
            (policy, report)
        }
        Err(invalid_report) => (default_policy, *invalid_report),
    };
    report.note_plate(plate.as_ref());
    let receipt = compute_flight_check_receipt(&gcode, &policy, &report);
    Ok(Checked {
        stamped_id: stamped_receipt_id(&gcode).map(|id| id.to_string()),
        plate,
        report,
        receipt,
    })
}

/// Checks the plate asked for, or every plate of a sliced archive when none is named: a PASS on
/// one plate says nothing about the others.
fn check_plates(
    raw: &[u8],
    number: Option<u32>,
    path: &str,
    ask: &CheckOptions,
) -> Result<Vec<Checked>, String> {
    let all = plate_numbers(raw);
    if number.is_some() || all.len() < 2 {
        return Ok(vec![check_plate(raw, number, path, ask)?]);
    }
    drawplate_3mf::fits_in_one_check(raw, " To check one plate at a time, add --plate N.")
        .map_err(|e| format!("Cannot read {path}: {e}"))?;
    let mut checked = Vec::new();
    for n in all {
        let mut one =
            check_plate(raw, Some(n), path, ask).map_err(|e| format!("Plate {n}: {e}"))?;
        one.report.checked_scope = Some("all_plates".into());
        checked.push(one);
    }
    Ok(checked)
}

/// The result that decides for the whole file: the first plate with the worst verdict.
fn worst(checked: &[Checked]) -> &Checked {
    let rank = |c: &&Checked| match c.report.verdict.as_str() {
        "PASS" => 0,
        "INCOMPLETE" => 1,
        "FAIL" => 3,
        _ => 2,
    };
    // `max_by_key` keeps the last of equals, so look from the back.
    checked
        .iter()
        .rev()
        .max_by_key(rank)
        .expect("at least one plate is checked")
}

/// A G-code word such as `M104` or `S220`, after which a T-number is part of a quoted line.
fn is_gcode_word(word: &str) -> bool {
    let mut chars = word.chars();
    matches!(
        chars.next(),
        Some('G' | 'M' | 'S' | 'X' | 'Y' | 'Z' | 'E' | 'F' | 'P')
    ) && chars
        .next()
        .is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '.')
}

/// Heads as people count them, 1 to 4, for text people read. The engine writes T0 to T3, which
/// stays only where G-code is quoted. `bare` is what a T-number on its own stands for: "Head", or
/// "filament" where a message means the slicer's filament numbers.
pub(crate) fn heads_from_one(text: &str, bare: &str) -> String {
    let in_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '=';
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices('T') {
        let Some(digit @ b'0'..=b'3') = text.as_bytes().get(at + 1).copied() else {
            continue;
        };
        let (before, after) = (&text[..at], &text[at + 2..]);
        if at < copied
            || before.ends_with(in_word)
            || after.starts_with(in_word)
            || before.matches('`').count() % 2 == 1
            || before.matches('"').count() % 2 == 1
            || before
                .split_whitespace()
                .next_back()
                .is_some_and(is_gcode_word)
        {
            continue;
        }
        let number = digit - b'0' + 1;
        out.push_str(&text[copied..at]);
        copied = at + 2;
        // "T1 (Head 2)" and "logical T0 (physical Head 2)" already name the head.
        let named = after
            .strip_prefix(" (physical Head ")
            .or_else(|| after.strip_prefix(" (Head "))
            .and_then(|rest| rest.split_once(')'))
            .filter(|(head, _)| head.parse::<u8>().is_ok());
        if let Some((head, rest)) = named {
            if out.ends_with("logical ") {
                out.truncate(out.len() - "logical ".len());
            }
            out.push_str(&format!("Head {head}"));
            copied = text.len() - rest.len();
        } else if out.ends_with(&format!("Head {number} (")) && after.starts_with(')') {
            // "Head 4 (T3)" says the same head twice.
            out.truncate(out.len() - " (".len());
            copied += 1;
        } else if out.ends_with("head ") || out.ends_with("Head ") {
            out.push_str(&number.to_string());
        } else if out.ends_with("tool ") || out.ends_with("Tool ") {
            let capital = out.ends_with("Tool ");
            out.truncate(out.len() - "tool ".len());
            out.push_str(&format!(
                "{} {number}",
                if capital { "Head" } else { "head" }
            ));
        } else if bare == "filament" && (out.is_empty() || out.ends_with(". ")) {
            out.push_str(&format!("Filament {number}"));
        } else {
            out.push_str(&format!("{bare} {number}"));
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn print_report(name: &str, report: &U1GcodeVerifyReport, receipt: &FlightCheckReceipt) {
    println!(
        "[{}] {name} | receipt={} lines={} layers={} moves={} swaps={} est_grams={:.2}g violations={}",
        report.verdict,
        receipt.receipt_id,
        report.total_lines,
        report.layer_count,
        report.total_extruding_moves,
        report.toolchange_count,
        report.total_estimated_grams,
        report.total_violation_count,
    );
    for (i, h) in report.heads.iter().enumerate() {
        if h.used {
            println!(
                "  Head {} ({}, {}): {:.2} g | moving_peak={:.2} mm^3/s | max_temp={:.0} C | {}",
                i + 1,
                report.head_polymers[i],
                if report.head_flow_caps_mm3_s[i] > 0.0 {
                    format!("cap {} mm^3/s", report.head_flow_caps_mm3_s[i])
                } else {
                    "flow cap unverified".to_owned()
                },
                h.estimated_grams,
                h.peak_moving_flow_mm3_s,
                h.max_temp_target_c,
                h.first_model_deposition_layer.map_or_else(
                    || "no model lines found".to_owned(),
                    |layer| format!("first_layer={layer}")
                )
            );
        }
    }
    if let Some(proof) = report
        .feature_extrusion
        .as_ref()
        .and_then(|f| f.support_interface_proof.as_ref())
    {
        if !proof.isolated_release_heads.is_empty() {
            println!(
                "  Support interface proof: Head(s) {:?} printed {:.1} mm^3 of support interface and 0.0 mm^3 of model (prime tower: {:.1} mm^3).",
                proof.isolated_release_heads,
                proof.total_support_interface_mm3,
                proof.prime_tower_mm3,
            );
        } else if !proof.contaminated_release_heads.is_empty() {
            println!(
                "  Support interface warning: Head(s) {:?} printed both support interface ({:.1} mm^3 total) and model features.",
                proof.contaminated_release_heads, proof.total_support_interface_mm3,
            );
        } else {
            println!(
                "  Support interface: Head(s) {:?} printed {:.1} mm^3 (same-material single-head supports).",
                proof.interface_heads, proof.total_support_interface_mm3,
            );
        }
    }
    if !report.violation_counts_by_code.is_empty() {
        println!("  Violation totals: {:?}", report.violation_counts_by_code);
        for v in report.violations.iter().take(10) {
            println!(
                "    L{} [{}]: {}",
                v.line,
                v.code,
                heads_from_one(&v.detail, "Head")
            );
        }
    }
    if !report.advisories.is_empty() {
        for a in &report.advisories {
            println!(
                "    Advisory L{} [{}]: {}",
                a.line,
                a.code,
                heads_from_one(&a.detail, "Head")
            );
        }
    }
    if !report.unknown_macros_seen.is_empty() {
        println!("  Unknown macros seen: {:?}", report.unknown_macros_seen);
    }
}

/// True when both paths name one file, through symlinks, `./` spellings, and hard links.
/// The output may not exist yet, in which case its parent directory is resolved instead.
fn is_same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (fs::metadata(a), fs::metadata(b))
            && (a.dev(), a.ino()) == (b.dev(), b.ino())
        {
            return true;
        }
    }
    let resolve = |path: &Path| {
        fs::canonicalize(path).unwrap_or_else(|_| {
            let parent = match path.parent() {
                Some(dir) if !dir.as_os_str().is_empty() => dir,
                _ => Path::new("."),
            };
            match (fs::canonicalize(parent), path.file_name()) {
                (Ok(dir), Some(name)) => dir.join(name),
                _ => path.to_path_buf(),
            }
        })
    };
    resolve(a) == resolve(b)
}

fn write_stamp(input: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = format!("{input}.drawplate-{}-{nonce}.tmp", std::process::id());
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(bytes).and_then(|_| fs::rename(&tmp, input));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn cmd_verify(args: &[String]) -> ExitCode {
    let (pos, vals, bools) = match parse_flags(
        args,
        &[
            "--profile",
            "--nozzle",
            "--polymers",
            "--plate",
            "--receipt",
        ],
        &[
            "--json",
            "--stamp",
            "--orca",
            "--allow-full-bed",
            "--allow-high-swaps",
        ],
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if pos.len() != 1 {
        eprintln!("Expected exactly one <file.gcode|file.gcode.3mf> path.");
        return ExitCode::from(2);
    }
    let input_path = pos[0];
    let json = bools.contains("--json");

    // A receipt must never replace the file it describes.
    if let Some(out) = vals.get("--receipt")
        && is_same_file(Path::new(out), Path::new(input_path))
    {
        eprintln!(
            "Refusing to write the receipt over its own input: {input_path}. Choose another --receipt path."
        );
        return ExitCode::from(2);
    }

    let plate_index = match parse_plate(vals.get("--plate")) {
        Ok(plate) => plate,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    let nozzle_mm = if let Some(raw) = vals.get("--nozzle") {
        match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                eprintln!("Invalid --nozzle value: {raw}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let polymers = if let Some(raw) = vals.get("--polymers") {
        match parse_four_polymers(raw) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let preset = vals.get("--profile").copied();
    if preset.is_some() && (nozzle_mm.is_some() || polymers.is_some()) {
        eprintln!("Use either --profile or --nozzle/--polymers, not both.");
        return ExitCode::from(2);
    }

    // Validate explicit options before reading file so bad CLI flags always exit 2 cleanly.
    if let Err(e) = resolve_policy_for_gcode("", preset, nozzle_mm, polymers) {
        eprintln!("{e}");
        return ExitCode::from(2);
    }

    let ask = CheckOptions {
        preset,
        nozzle_mm,
        polymers,
        allow_full_bed: bools.contains("--allow-full-bed"),
        allow_high_swaps: bools.contains("--allow-high-swaps"),
        policy_source: None,
    };
    // A stamp has to go on the very bytes that were checked, so those are kept.
    let on_disk = if bools.contains("--stamp") {
        Ok(None)
    } else {
        check_on_disk(input_path, &ask)
    };
    let read = on_disk.and_then(|checked| match checked {
        // Only an archive or a stamp needs the bytes below.
        Some(checked) => Ok((Vec::new(), Some(checked))),
        None => Ok((fs::read(input_path)?, None)),
    });
    let (raw_bytes, checked) = match read {
        Ok(read) => read,
        Err(e) => {
            eprintln!("Failed to read {input_path}: {e}");
            return ExitCode::from(3);
        }
    };
    let checked = match checked {
        Some(checked) => vec![checked],
        None => match check_plates(&raw_bytes, plate_index, input_path, &ask) {
            Ok(checked) => checked,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        },
    };
    // The verdict, the exit code and the receipt all come from the worst plate.
    let decides = worst(&checked);
    let (report, receipt) = (&decides.report, &decides.receipt);
    let verdict = report.verdict.as_str();

    // A failed sidecar write must not leave a previous PASS on a rechecked file.
    let receipt_error = vals.get("--receipt").and_then(|out| {
        serde_json::to_string_pretty(receipt)
            .map_err(|e| format!("Receipt JSON error: {e}"))
            .and_then(|json| {
                fs::write(out, json).map_err(|e| format!("Failed to write receipt to {out}: {e}"))
            })
            .err()
    });
    if let Some(error) = &receipt_error {
        eprintln!("{error}");
    }

    // A PASS writes the one current stamp on each plate. Any other verdict takes old stamps away.
    if bools.contains("--stamp") {
        let mut stamped_file = None;
        for one in &checked {
            let number = one.plate.as_ref().map(|p| p.index);
            let gcode = match plate_gcode(&raw_bytes, number, input_path) {
                Ok((gcode, _)) => gcode,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(2);
                }
            };
            let stamped_gcode = match verdict {
                "PASS" if receipt_error.is_some() => stamped_receipt_id(&gcode)
                    .map(|_| drawplate_u1_core::strip_drawplate_stamp(&gcode).into_owned()),
                "PASS" => Some(append_drawplate_stamp(&gcode, &one.receipt.receipt_id)),
                verdict => supersede_drawplate_stamp(&gcode, verdict),
            };
            let Some(stamped_gcode) = stamped_gcode else {
                continue;
            };
            stamped_file = Some(if let Some(plate) = &one.plate {
                // Adds a missing checksum and refuses a wrong one, so a stamp never re-signs a damaged file.
                let so_far = stamped_file.as_ref().unwrap_or(&raw_bytes);
                match drawplate_3mf::passport::repack_plate_checked(
                    so_far,
                    &plate.entry_name,
                    &stamped_gcode,
                ) {
                    Ok(repacked) => repacked.bytes,
                    Err(e) => {
                        eprintln!("Failed to repack stamped {input_path}: {e}");
                        return ExitCode::from(3);
                    }
                }
            } else {
                stamped_gcode
            });
        }
        if let Some(out_bytes) = stamped_file
            && let Err(e) = write_stamp(input_path, &out_bytes)
        {
            eprintln!("Failed to stamp {input_path}: {e}");
            return ExitCode::from(3);
        }
    }
    if receipt_error.is_some() {
        return ExitCode::from(3);
    }

    let scope = scope_note(&raw_bytes, plate_index);
    let number = |one: &Checked| one.plate.as_ref().map_or(1, |p| p.index);
    if json {
        let mut envelope = serde_json::json!({
            "receipt": receipt,
            "report": report,
        });
        if checked.len() > 1 {
            envelope["verdict"] = verdict.into();
            envelope["plates"] = checked
                .iter()
                .map(|one| serde_json::json!({ "plate": number(one), "receipt": one.receipt, "report": one.report }))
                .collect();
        }
        if let Some((_, others)) = &scope {
            envelope["notChecked"] = serde_json::json!(others);
        }
        match serde_json::to_string_pretty(&envelope) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("JSON error: {e}");
                return ExitCode::from(3);
            }
        }
    } else {
        let name = Path::new(input_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(input_path);
        if checked.len() > 1 {
            let each: Vec<String> = checked
                .iter()
                .map(|one| format!("Plate {} {}", number(one), one.report.verdict))
                .collect();
            println!(
                "[{verdict}] {name} | all {} plates checked: {}",
                checked.len(),
                each.join(", ")
            );
            for one in &checked {
                println!();
                print_report(
                    &format!("{name} Plate {}", number(one)),
                    &one.report,
                    &one.receipt,
                );
            }
            if vals.contains_key("--receipt") {
                println!(
                    "\nThe receipt covers Plate {}, which decided the verdict.",
                    number(decides)
                );
            }
        } else {
            print_report(name, report, receipt);
        }
        if let Some((note, _)) = &scope {
            println!("{note}");
        }
    }

    match verdict {
        "PASS" => ExitCode::SUCCESS,
        "FAIL" => ExitCode::from(1),
        "INCOMPLETE" if bools.contains("--orca") => {
            eprintln!(
                "Warning: Drawplate checks are INCOMPLETE. Export allowed without a stamp. Review the unverified settings before printing."
            );
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2), // INVALID or INCOMPLETE
    }
}

/// The nozzle to convert for. Line widths in millimetres are right only for the nozzle they were
/// chosen for, and `convert` does not rescale them, so without `--nozzle` the project keeps its own
/// size, and another size is refused.
fn convert_nozzle_mm(project: &[u8], requested: Option<f64>) -> Result<f64, String> {
    let settings: serde_json::Value = drawplate_3mf::inspect_3mf_zip_binary(project)
        .ok()
        .and_then(|entries| {
            let (_, raw) = entries
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("Metadata/project_settings.config"))?;
            serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw)).ok()
        })
        .unwrap_or_default();
    let number = |v: &serde_json::Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
    let mut sizes: Vec<f64> = match &settings["nozzle_diameter"] {
        serde_json::Value::Array(list) => list.iter().filter_map(number).collect(),
        one => number(one).into_iter().collect(),
    };
    sizes.retain(|mm| *mm > 0.0);
    sizes.sort_by(f64::total_cmp);
    sizes.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    let named = sizes
        .iter()
        .map(|mm| format!("{mm} mm"))
        .collect::<Vec<_>>()
        .join(" and ");
    // A width in percent, or 0 for automatic, follows whatever nozzle is chosen.
    let fixed_widths = settings.as_object().is_some_and(|all| {
        all.iter().any(|(key, value)| {
            key.ends_with("line_width") && number(value).is_some_and(|mm| mm > 0.0)
        })
    });
    match (requested, sizes.as_slice()) {
        (Some(want), [_, ..]) if fixed_widths && !sizes.iter().any(|mm| (mm - want).abs() < 0.01) => Err(format!(
            "This project is set up for a {named} nozzle, with line widths in millimetres that only suit it. Drawplate does not rescale line widths, so it will not make a {want} mm project from it. Nothing was written. Change the nozzle in your slicer first, or run convert without --nozzle."
        )),
        (Some(want), _) => Ok(want),
        (None, []) => Ok(0.4),
        (None, &[own]) => [0.4, 0.6].into_iter().find(|mm| (own - mm).abs() < 0.01).ok_or_else(|| {
            format!("This project is set up for a {named} nozzle, and Drawplate converts for 0.4 or 0.6 mm only. Nothing was written. Change the nozzle in your slicer first.")
        }),
        (None, _) => Err(format!(
            "This project uses {named} nozzles, and convert writes one size. Nothing was written. Say which with --nozzle 0.4 or --nozzle 0.6."
        )),
    }
}

fn cmd_convert(args: &[String]) -> ExitCode {
    let (pos, vals, bools) = match parse_flags(
        args,
        &["--out", "--nozzle", "--polymers"],
        &[
            "--preserve-source",
            "--promote-support",
            "--enable-supports",
            "--json",
        ],
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if pos.len() != 1 {
        eprintln!("Expected exactly one <input.3mf> path.");
        return ExitCode::from(2);
    }
    let input = pos[0];
    let Some(out_path) = vals.get("--out").copied() else {
        eprintln!("Missing --out <output.3mf>.");
        return ExitCode::from(2);
    };
    if is_same_file(Path::new(input), Path::new(out_path)) {
        eprintln!("Choose an output file different from the input project.");
        return ExitCode::from(2);
    }

    let requested = if let Some(raw) = vals.get("--nozzle") {
        match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                eprintln!("Invalid --nozzle value: {raw}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let polymers = if let Some(raw) = vals.get("--polymers") {
        match parse_four_polymers(raw) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    // Bad options exit before the file is read.
    if let Err(e) = build_u1_printer_profile(requested.unwrap_or(0.4), polymers) {
        eprintln!("{e}");
        return ExitCode::from(2);
    }

    let json = bools.contains("--json");
    let opts = BambuConvertOptions {
        enable_supports: bools.contains("--enable-supports"),
        zero_scar_supports: bools.contains("--promote-support"),
        preserve_source_loadout: bools.contains("--preserve-source"),
    };

    let bytes = match fs::read(input) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read {input}: {e}");
            return ExitCode::from(3);
        }
    };

    let profile = match convert_nozzle_mm(&bytes, requested)
        .and_then(|mm| build_u1_printer_profile(mm, polymers))
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    match convert_bambu_3mf_to_u1(&bytes, &profile, &opts) {
        Ok(receipt) => {
            if let Err(e) = fs::write(out_path, &receipt.output_bytes) {
                eprintln!("Failed to write {out_path}: {e}");
                return ExitCode::from(3);
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&receipt).unwrap_or_default()
                );
            } else {
                println!(
                    "[OK] Converted {} -> {} ({} bytes, {} slots mapped for {:.1} mm U1, bed {} C)",
                    input,
                    out_path,
                    receipt.output_bytes.len(),
                    receipt.mapped_slots.len(),
                    profile.nozzle_um as f64 / 1000.0,
                    receipt.reconciled_bed_temp_c
                );
                println!("  {}", receipt.summary);
                for warning in &receipt.polymer_warnings {
                    println!("  Warning: {warning}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Conversion failed: {e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_split(args: &[String]) -> ExitCode {
    let (pos, vals, bools) =
        match parse_flags(args, &["--out-dir", "--nozzle", "--polymers"], &["--json"]) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        };
    if pos.len() != 1 {
        eprintln!("Expected exactly one <input.3mf> path.");
        return ExitCode::from(2);
    }
    let input = pos[0];
    let Some(out_dir) = vals.get("--out-dir").copied() else {
        eprintln!("Missing --out-dir <dir>.");
        return ExitCode::from(2);
    };
    let json = bools.contains("--json");
    let bytes = match fs::read(input) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read {input}: {e}");
            return ExitCode::from(3);
        }
    };
    let requested = vals
        .get("--nozzle")
        .map(|raw| raw.parse().unwrap_or(f64::NAN));
    let nozzle_mm = match drawplate_3mf::plate_split::split_nozzle_mm(&bytes, requested) {
        Ok(mm) => mm,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let polymers = if let Some(raw_polymers) = vals.get("--polymers").copied() {
        let poly_strs = match parse_four_polymers(raw_polymers) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        };
        let mut parsed = [drawplate_contracts::FilamentKind::PLA; 4];
        for (idx, name) in poly_strs.iter().enumerate() {
            match drawplate_u1_core::profiles::parse_polymer_kind(name) {
                Some(kind) => parsed[idx] = kind,
                None => {
                    eprintln!("Unknown polymer for Head {}: {name}", idx + 1);
                    return ExitCode::from(2);
                }
            }
        }
        parsed
    } else {
        drawplate_3mf::detect_polymers_from_3mf(&bytes)
    };
    let result = match split_3mf_by_bed_temp(&bytes, polymers, nozzle_mm) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Split failed: {e}");
            return ExitCode::from(2);
        }
    };
    let dir = Path::new(out_dir);
    if let Err(e) = fs::create_dir_all(dir) {
        eprintln!("Failed to create {out_dir}: {e}");
        return ExitCode::from(3);
    }
    let stem = Path::new(input)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("plate");
    let mut written = Vec::new();
    for arch in &result.archives {
        let slug: String = arch
            .summary
            .polymers_used
            .join("_")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        // A plate with no shared bed temperature must not be named as if it had one.
        let bed = if arch.summary.unresolved {
            "no-shared-bed-temperature".to_owned()
        } else {
            format!("{}C", arch.summary.recommended_bed_temp_c)
        };
        let filename = format!(
            "{stem}_Plate{}_{}_{bed}.3mf",
            arch.summary.plate_index,
            if slug.is_empty() { "mixed" } else { &slug },
        );
        let out_path = dir.join(&filename);
        if is_same_file(Path::new(input), &out_path) {
            eprintln!("A split plate would overwrite the input project.");
            return ExitCode::from(2);
        }
        if let Err(e) = fs::write(&out_path, &arch.output_bytes) {
            eprintln!("Failed to write {}: {e}", out_path.display());
            return ExitCode::from(3);
        }
        written.push(out_path.display().to_string());
    }
    let unresolved = result
        .archives
        .iter()
        .filter(|a| a.summary.unresolved)
        .count();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&split_payload(&result.report, &written, unresolved))
                .unwrap_or_default()
        );
    } else {
        println!(
            "[{}] Analyzed {} ({} objects, source_feasible={}, split={}) -> {} plate(s), {unresolved} unresolved:",
            if unresolved == 0 { "OK" } else { "UNRESOLVED" },
            input,
            result.report.total_objects,
            result.report.source_window_feasible,
            result.report.needs_split,
            result.archives.len()
        );
        for warning in &result.report.warnings {
            eprintln!("Warning: {warning}");
        }
        for (arch, path) in result.archives.iter().zip(&written) {
            println!(
                "  {}Plate {}: {} objects, {}, heads {:?}, prime_tower={} -> {}",
                if arch.summary.unresolved {
                    "NO SHARED BED TEMPERATURE: "
                } else {
                    ""
                },
                arch.summary.plate_index,
                arch.summary.object_count,
                bed_text(
                    arch.summary.recommended_bed_temp_c,
                    arch.summary.bed_window_c
                ),
                arch.summary.heads_used,
                arch.summary.enable_prime_tower,
                path
            );
        }
    }
    // A plate no bed temperature suits is a problem found, not a finished split.
    ExitCode::from(u8::from(unresolved > 0))
}

/// The bed of one split plate. When the lowest temperature one plastic needs is above the highest
/// another takes, there is no window to show and no bed temperature to recommend.
fn bed_text<T: std::fmt::Display + PartialOrd>(bed: T, [floor, ceiling]: [T; 2]) -> String {
    if floor > ceiling {
        format!(
            "no bed temperature suits all of it (needs at least {floor} C but no more than {ceiling} C)"
        )
    } else {
        format!("{bed} C bed (window [{floor}..{ceiling} C])")
    }
}

/// `unresolved` sits at the top so a caller cannot miss a plate with no safe bed temperature.
fn split_payload(
    report: &drawplate_3mf::PlateSplitReport,
    files: &[String],
    unresolved: usize,
) -> serde_json::Value {
    serde_json::json!({ "report": report, "files": files, "unresolved": unresolved > 0 })
}

fn cmd_audit_run(args: &[String]) -> ExitCode {
    let (pos, vals, bools) = match parse_flags(
        args,
        &[
            "--telemetry",
            "--peel-receipt",
            "--out",
            "--profile",
            "--nozzle",
            "--polymers",
            "--plate",
        ],
        &["--json"],
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if pos.len() != 1 {
        eprintln!("Expected exactly one <file.gcode|file.gcode.3mf> path.");
        return ExitCode::from(2);
    }
    let gcode_path = pos[0];
    let Some(telemetry_path) = vals.get("--telemetry").copied() else {
        eprintln!("Missing --telemetry <telemetry.jsonl>.");
        return ExitCode::from(2);
    };
    if let Some(out_path) = vals.get("--out").copied() {
        let mut inputs = vec![gcode_path, telemetry_path];
        if let Some(peel_path) = vals.get("--peel-receipt").copied() {
            inputs.push(peel_path);
        }
        for input in inputs {
            if is_same_file(Path::new(out_path), Path::new(input)) {
                eprintln!(
                    "Refusing to write --out over its own input: {input}. Choose another --out path."
                );
                return ExitCode::from(2);
            }
        }
    }
    let json = bools.contains("--json");
    let nozzle_mm = match vals.get("--nozzle") {
        Some(raw) => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                eprintln!("Invalid --nozzle value: {raw}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let polymers = match vals.get("--polymers") {
        Some(raw) => match parse_four_polymers(raw) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let preset = vals.get("--profile").copied();
    let plate_index = match parse_plate(vals.get("--plate")) {
        Ok(plate) => plate,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    let raw_bytes = match fs::read(gcode_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read {gcode_path}: {e}");
            return ExitCode::from(3);
        }
    };
    let (gcode_bytes, plate) = match one_plate_gcode(&raw_bytes, plate_index, gcode_path) {
        Ok(selected) => selected,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    let telemetry_bytes = match fs::read(telemetry_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read {telemetry_path}: {e}");
            return ExitCode::from(3);
        }
    };
    let peel_bytes = match vals.get("--peel-receipt").copied() {
        Some(p) => match fs::read(p) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("Failed to read {p}: {e}");
                return ExitCode::from(3);
            }
        },
        None => None,
    };

    let default_policy = U1GcodeVerifyPolicy::default();
    let gcode_text = match decode_gcode_bytes(&gcode_bytes, &default_policy) {
        Ok(t) => t,
        Err(_) => {
            eprintln!("Input {gcode_path} is not valid UTF-8 G-code.");
            return ExitCode::from(2);
        }
    };
    let policy =
        match resolve_policy_for_plate(gcode_text, preset, nozzle_mm, polymers, plate.as_ref()) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        };

    // The core reads a relative path as a folder on the printer. This one is on this computer.
    let file_name = Path::new(gcode_path)
        .file_name()
        .and_then(|name| name.to_str());
    let audit = match audit_covered_run(
        &gcode_bytes,
        &policy,
        &telemetry_bytes,
        peel_bytes.as_deref(),
        file_name,
        None,
        plate.is_some().then_some(raw_bytes.len() as u64),
    ) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Audit failed: {e}");
            return ExitCode::from(2);
        }
    };

    let pretty = serde_json::to_string_pretty(&audit).unwrap_or_default();
    if let Some(out_path) = vals.get("--out").copied()
        && let Err(e) = fs::write(out_path, &pretty)
    {
        eprintln!("Failed to write {out_path}: {e}");
        return ExitCode::from(3);
    }
    if json {
        println!("{pretty}");
    } else {
        let median = audit
            .swap_calibration
            .median_swap_s
            .map(|s| format!(" (median {s:?}s)"))
            .unwrap_or_default();
        println!(
            "[{}] Closed-Loop Proof-of-Print | chain={} | layers={}/{} | rows={} | errors={} | swaps={}{median}",
            audit.verdict,
            audit.chain_sha256,
            audit.telemetry.max_layer_reached,
            audit.telemetry.total_layers_reported,
            audit.telemetry.row_count,
            audit.telemetry.error_count,
            audit.swap_calibration.measured_swaps
        );
        for c in &audit.checks {
            let status = c
                .status
                .as_deref()
                .unwrap_or(if c.passed { "PASS" } else { "FAIL" });
            println!(
                "  [{status}] {}: {}",
                c.id,
                heads_from_one(&c.detail, "Head")
            );
        }
    }
    match audit.verdict.as_str() {
        "VERIFIED" => ExitCode::SUCCESS,
        "INCOMPLETE" => ExitCode::from(2),
        _ => ExitCode::from(1),
    }
}

fn cmd_peel_test(args: &[String]) -> ExitCode {
    let (pos, vals, _) = match parse_flags(args, &["--out-dir", "--nozzle", "--polymers"], &[]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if !pos.is_empty() {
        eprintln!("Unexpected positional argument: {}", pos[0]);
        return ExitCode::from(2);
    }
    let Some(out_dir) = vals.get("--out-dir").copied() else {
        eprintln!("Missing --out-dir <dir>.");
        return ExitCode::from(2);
    };
    let raw_nozzle = vals.get("--nozzle").copied().unwrap_or("0.6");
    let Ok(nozzle) = raw_nozzle.parse::<f64>() else {
        eprintln!("Invalid --nozzle value: {raw_nozzle}");
        return ExitCode::from(2);
    };
    let raw_polymers = vals
        .get("--polymers")
        .copied()
        .unwrap_or("PLA,PETG,PLA,TPU");
    let polymers = match parse_four_polymers(raw_polymers) {
        Ok(p) => p.map(str::to_owned),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let model_material = polymers[0].clone();
    let (a, b, _, b_report) = match build_peel_test_pair(nozzle, polymers) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("Peel test failed: {e}");
            return ExitCode::from(2);
        }
    };
    // Each file is named for what it holds, and Part B means nothing without its release layer.
    let release = b_report.release_support.as_ref();
    let Some(release_material) = release
        .filter(|r| r.applied)
        .and_then(|r| r.material.as_deref())
    else {
        let why = release.map_or("", |r| r.reason.as_str());
        eprintln!(
            "Part B got no release layer, so there is nothing to compare. {why}\nNothing was written. Spools that work: --polymers PLA,PETG,PLA,TPU."
        );
        return ExitCode::from(2);
    };
    let in_name = |material: &str| {
        material
            .to_ascii_lowercase()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-")
    };
    let scars = match load_3mf_scene_from_bytes(&b) {
        Ok(scene) => compute_scar_map(&scene.parts, 45.0).summary,
        Err(e) => {
            eprintln!("Could not reopen Part B: {e}");
            return ExitCode::from(3);
        }
    };

    let dir = Path::new(out_dir);
    if let Err(e) = fs::create_dir_all(dir) {
        eprintln!("Failed to create {out_dir}: {e}");
        return ExitCode::from(3);
    }
    let model = dir.join("peel_test_model.stl");
    let part_a = dir.join(format!(
        "peel_test_A_{}_supports.3mf",
        in_name(&model_material)
    ));
    let part_b = dir.join(format!(
        "peel_test_B_{}_release.3mf",
        in_name(release_material)
    ));
    for (path, bytes) in [
        (&model, &build_peel_test_stl()),
        (&part_a, &a),
        (&part_b, &b),
    ] {
        if let Err(e) = fs::write(path, bytes) {
            eprintln!("Failed to write {}: {e}", path.display());
            return ExitCode::from(3);
        }
    }

    let out = serde_json::json!({
        "model": model.display().to_string(),
        "partA": part_a.display().to_string(),
        "partB": part_b.display().to_string(),
        "releaseSupport": b_report.release_support,
        "scarMap": {
            "bedAreaCm2": scars.bed_area_cm2,
            "modelAreaCm2": scars.model_area_cm2,
            "totalAreaCm2": scars.total_area_cm2,
        },
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    ExitCode::SUCCESS
}

fn cmd_preview(args: &[String]) -> ExitCode {
    let (pos, vals, bools) = match parse_flags(args, &["--out", "--buddy"], &["--json"]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if pos.len() != 1 {
        eprintln!("Expected exactly one <input.3mf> path.");
        return ExitCode::from(2);
    }
    let input = pos[0];
    let Some(out_path) = vals.get("--out").copied() else {
        eprintln!("Missing --out <sheet.png>.");
        return ExitCode::from(2);
    };
    if is_same_file(Path::new(input), Path::new(out_path)) {
        eprintln!("Choose an output file different from the input project.");
        return ExitCode::from(2);
    }
    let buddy = vals.get("--buddy").copied().unwrap_or("auto");
    let json = bools.contains("--json");

    let bytes = match fs::read(input) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read {input}: {e}");
            return ExitCode::from(3);
        }
    };
    match preview_sheet_from_bytes(&bytes, buddy, false) {
        Ok((report, png)) => {
            if let Err(e) = fs::write(out_path, &png) {
                eprintln!("Failed to write {out_path}: {e}");
                return ExitCode::from(3);
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            } else {
                println!(
                    "[OK] Rendered 6-panel X-ray PNG -> {} ({} bytes, {:.1} ms, {} bodies, colliding_pairs={}, out_of_bounds_parts={})",
                    out_path,
                    png.len(),
                    report.elapsed_ms,
                    report.bodies.len(),
                    report.colliding_part_pairs,
                    report.out_of_bounds_parts
                );
            }
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            eprintln!("Preview failed: {e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_generate(args: &[String], generate: fn() -> Vec<u8>) -> ExitCode {
    let (pos, vals, _) = match parse_flags(args, &["--out"], &[]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if !pos.is_empty() {
        eprintln!("Unexpected positional argument: {}", pos[0]);
        return ExitCode::from(2);
    }
    let Some(out_path) = vals.get("--out").copied() else {
        eprintln!("Missing --out <plate.3mf>.");
        return ExitCode::from(2);
    };
    let bytes = generate();
    if let Err(e) = fs::write(out_path, &bytes) {
        eprintln!("Failed to write {out_path}: {e}");
        return ExitCode::from(3);
    }
    println!("[OK] Wrote 3MF -> {out_path} ({} bytes)", bytes.len());
    ExitCode::SUCCESS
}

fn cmd_prove(args: &[String]) -> ExitCode {
    let (pos, _, bools) = match parse_flags(args, &[], &["--offline", "--json"]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if !pos.is_empty() {
        eprintln!("Unexpected positional argument: {}", pos[0]);
        return ExitCode::from(2);
    }
    let json = bools.contains("--json");
    let report = run_offline_proof_suite();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        let status = if report.passed { "PASS" } else { "FAIL" };
        println!(
            "[{status}] Drawplate Offline Proof Suite: {}/{} passed",
            report.passed_cases, report.total_cases
        );
        for c in &report.cases {
            let tag = if c.passed { "PASS" } else { "FAIL" };
            println!("  [{tag}] {} ({}): {}", c.id, c.category, c.observed);
        }
    }
    if report.passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Says so when a sound receipt for this same file was written under older rules. A changed file or
/// an edited receipt gets no such excuse. New rules can read other limits from the same file, so a
/// different policy hash does not tell a new rule from another setting, and the note says so.
fn older_rules_note(
    expected: &FlightCheckReceipt,
    self_consistent: bool,
    actual: &FlightCheckReceipt,
    stamped_id: Option<&str>,
) -> Option<String> {
    let (then, now) = (&expected.claim, &actual.claim);
    let same_job = then.input == now.input && then.printer == now.printer;
    let stamp_fits =
        stamped_id.is_none_or(|id| id == expected.receipt_id || id == actual.receipt_id);
    (self_consistent && same_job && stamp_fits && then.ruleset < now.ruleset).then(|| {
        let limits = if then.policy_sha256 == now.policy_sha256 {
            ""
        } else {
            " The limits differ too. If you named materials or a nozzle for the receipt, name them again."
        };
        format!(
            "This receipt was written under ruleset {}. Drawplate now checks with ruleset {}, so check the file again.{limits}",
            then.ruleset, now.ruleset
        )
    })
}

fn cmd_receipt(args: &[String]) -> ExitCode {
    let Some(sub) = args.first().map(String::as_str) else {
        eprintln!(
            "Usage: drawplate receipt verify <file.gcode|file.gcode.3mf> <receipt.json> [--plate 1] [--profile ...] [--nozzle 0.4|0.6 --polymers A,B,C,D [--inferred-materials live|archive]] [--json]"
        );
        return ExitCode::from(2);
    };
    if sub != "verify" {
        eprintln!("Unknown receipt subcommand: {sub}");
        return ExitCode::from(2);
    }
    let (pos, vals, bools) = match parse_flags(
        &args[1..],
        &[
            "--profile",
            "--nozzle",
            "--polymers",
            "--plate",
            "--inferred-materials",
        ],
        &["--json", "--allow-full-bed", "--allow-high-swaps"],
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if pos.len() != 2 {
        eprintln!("Expected <file.gcode|file.gcode.3mf> and <receipt.json>.");
        return ExitCode::from(2);
    }
    let gcode_path = pos[0];
    let receipt_path = pos[1];
    let json = bools.contains("--json");
    let plate_index = match parse_plate(vals.get("--plate")) {
        Ok(plate) => plate,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    let nozzle_mm = if let Some(raw) = vals.get("--nozzle") {
        match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                eprintln!("Invalid --nozzle value: {raw}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };
    let polymers = if let Some(raw) = vals.get("--polymers") {
        match parse_four_polymers(raw) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };
    let preset = vals.get("--profile").copied();
    if preset.is_some() && (nozzle_mm.is_some() || polymers.is_some()) {
        eprintln!("Use either --profile or --nozzle/--polymers, not both.");
        return ExitCode::from(2);
    }

    // The browser records when it filled the spools in by itself, and the receipt covers that.
    let inferred = vals.get("--inferred-materials").copied();
    if inferred.is_some_and(|source| !matches!(source, "live" | "archive")) {
        eprintln!("--inferred-materials must be live or archive.");
        return ExitCode::from(2);
    }
    if inferred.is_some() && (nozzle_mm.is_none() || polymers.is_none()) {
        eprintln!("--inferred-materials needs the --nozzle and --polymers the browser used.");
        return ExitCode::from(2);
    }

    let raw_bytes = match fs::read(gcode_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read {gcode_path}: {e}");
            return ExitCode::from(3);
        }
    };
    let expected_raw = match fs::read_to_string(receipt_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Failed to read {receipt_path}: {e}");
            return ExitCode::from(3);
        }
    };
    let expected: FlightCheckReceipt =
        match serde_json::from_str::<FlightCheckReceipt>(&expected_raw) {
            Ok(r) => r,
            Err(_) => {
                #[derive(serde::Deserialize)]
                struct Envelope {
                    receipt: FlightCheckReceipt,
                }
                match serde_json::from_str::<Envelope>(&expected_raw) {
                    Ok(env) => env.receipt,
                    Err(e) => {
                        eprintln!("Invalid receipt JSON in {receipt_path}: {e}");
                        return ExitCode::from(2);
                    }
                }
            }
        };

    let expected_claim_json = match serde_json::to_vec(&expected.claim) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("Invalid receipt claim in {receipt_path}: {e}");
            return ExitCode::from(2);
        }
    };
    let expected_claim_digest = format!(
        "sha256:{}",
        drawplate_u1_core::sha256::sha256_hex(&[&expected_claim_json])
    );
    let expected_self_consistent = expected.receipt_id == expected_claim_digest;

    // A receipt covers the G-code of one plate, never the archive around it. With no --plate, the
    // plate is picked the way `verify` picks the one its receipt covers.
    let ask = CheckOptions {
        preset,
        nozzle_mm,
        polymers,
        allow_full_bed: bools.contains("--allow-full-bed"),
        allow_high_swaps: bools.contains("--allow-high-swaps"),
        policy_source: inferred,
    };
    let checked = match check_plates(&raw_bytes, plate_index, gcode_path, &ask) {
        Ok(checked) => checked,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let decides = worst(&checked);
    let actual = &decides.receipt;
    let scope = scope_note(&raw_bytes, plate_index);
    let note = scope.as_ref().map(|(note, _)| note.clone()).or_else(|| {
        let plate = decides.plate.as_ref().filter(|_| checked.len() > 1)?;
        Some(format!(
            "Checked all {} plates. The receipt was compared with Plate {}, which decides the verdict. For a receipt made for one plate, add --plate N.",
            checked.len(),
            plate.index
        ))
    });
    let stamp_matches = decides
        .stamped_id
        .as_ref()
        .is_none_or(|id| *id == actual.receipt_id);
    let matched = expected_self_consistent
        && stamp_matches
        && actual.receipt_id == expected.receipt_id
        && actual.claim == expected.claim;
    let older_rules = older_rules_note(
        &expected,
        expected_self_consistent,
        actual,
        decides.stamped_id.as_deref(),
    );

    if json {
        let out = serde_json::json!({
            "matched": matched,
            // The same answer under a name that cannot be read as "safe to print".
            "identityMatch": matched,
            "expectedReceiptId": expected.receipt_id,
            "actualReceiptId": actual.receipt_id,
            "verdict": actual.claim.verdict,
        });
        let mut out = out;
        if let Some(why) = &older_rules {
            out["olderRules"] = serde_json::json!(why);
        }
        if let Some((_, others)) = &scope {
            out["notChecked"] = serde_json::json!(others);
        }
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    } else if matched {
        println!(
            "[MATCH] {} matches receipt {} (verdict={})",
            gcode_path, actual.receipt_id, actual.claim.verdict
        );
        if actual.claim.verdict != "PASS" {
            println!(
                "The receipt belongs to this file, but the file did not pass. Do not print it as is."
            );
        }
        if let Some(note) = &note {
            println!("{note}");
        }
    } else {
        eprintln!(
            "[MISMATCH] expected={} actual={} (verdict={})",
            expected.receipt_id, actual.receipt_id, actual.claim.verdict
        );
        if let Some(why) = &older_rules {
            eprintln!("{why}");
        }
        if let Some(note) = &note {
            eprintln!("{note}");
        }
    }
    if matched {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests;
