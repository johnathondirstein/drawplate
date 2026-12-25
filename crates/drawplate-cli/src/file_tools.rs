//! Commands that answer one question about a file: what is under the roofs, what the head changes
//! cost, whether the package is sound, whether the slice matches the request, whether it fits this
//! U1, which few lines show a bug, and how to finish a print after a head dies.
//!
//! Exit codes follow `verify`: 0 = good, 1 = problem found, 2 = bad input or not enough
//! information, 3 = a file could not be read or written.

use crate::{ParsedFlags, heads_from_one, is_same_file, one_plate_gcode, parse_flags, parse_plate};
use drawplate_3mf::asked_vs_got::{Asked, compare_project_to_gcode, compare_sliced_archive};
use drawplate_3mf::bug_shrinker::{same_finding, shrink};
use drawplate_3mf::fit_check::{FitOptions, FitReport, check_fit};
use drawplate_3mf::my_u1_fit::{FitVerdict, MachineProfile, check_gcode_on_my_u1};
use drawplate_3mf::passport::{PassportVerdict, check_passport, ensure_plate_md5};
use drawplate_u1_core::finish_the_part::path_matcher::{
    Agreement, PreparedOriginal, ProofCertificate,
};
use drawplate_u1_core::finish_the_part::replanner::{
    FinishPlan, Policy, ReplanError, ReplanRequest, replan_prepared,
};
use drawplate_u1_core::finish_the_part::{
    BedLimits, HeadSpec, HeadSubstitution, MaterialRules, StopPoint,
};
use drawplate_u1_core::profiles::{
    all_fields, gcode_with_archive_limits, parse_polymer_kind, resolve_policy_for_gcode,
    typed_flow_limit,
};
use drawplate_u1_core::surface_promise::{
    PromiseStatus, PromiseTarget, SurfaceOptions, SurfacePromise, evaluate_surface_promises,
};
use drawplate_u1_core::swap_bill::{SwapBillOptions, build_swap_bill};
use drawplate_u1_core::{
    GcodeViolation, U1GcodeVerifyPolicy, U1GcodeVerifyReport, decode_gcode_bytes, verify_u1_gcode,
};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

/// Why a command could not answer: the exit code and one plain sentence.
struct Stop(u8, String);
type Answer = Result<ExitCode, Stop>;

fn bad(message: impl Into<String>) -> Stop {
    Stop(2, message.into())
}

pub(crate) const USAGE: &str = "\
drawplate surface-promise <file.gcode|file.gcode.3mf> [--interface PETG [--forbid PLA] [--min-coverage 0.9] [--layer N]]
[--support-heads 2] [--min-dot 5] [--max-gap 0.05 [--min-fill 0.85]] [--materials PLA,PETG,-,-] [--plate 1] [--json]
drawplate swap-bill <file.gcode|file.gcode.3mf> [--materials PLA,PETG,-,-] [--swap-seconds <measured>] [--plate 1] [--json]
drawplate passport <file.gcode.3mf> [--fix <output.gcode.3mf>] [--json]
drawplate asked-vs-got <file.gcode|file.gcode.3mf> [--project <asked.3mf>] [--json]
drawplate fit-check <file.gcode|file.gcode.3mf> [--project <model.3mf>] [--plate 1] [--json]
drawplate my-u1-fit <file.gcode|file.gcode.3mf> --machine <moonraker-status.json> [--head-map 1,2,3,4] [--plate 1] [--json]
drawplate shrink <file.gcode|file.gcode.3mf> --code <FINDING_CODE> --out <small.gcode> [--plate 1] [--json]
drawplate finish-part <file.gcode|file.gcode.3mf> --failed-head 1..4 --stop-layer N|--stop-line N|--stop-z MM
--spools <spools.json> --out <finish.gcode> [--policy same-material|drop|abort|--take-over-head 1..4 --allow-material-change]
[--allow-interface-change] [--plate 1] [--json]   (checked by software, never test-printed)
";

pub(crate) fn run(cmd: &str, args: &[String]) -> Option<ExitCode> {
    let command = match cmd {
        "surface-promise" => surface_promise,
        "swap-bill" => swap_bill,
        "passport" => passport,
        "asked-vs-got" => asked_vs_got,
        "fit-check" => fit_check,
        "my-u1-fit" => my_u1_fit,
        "shrink" => shrink_file,
        "finish-part" => finish_part,
        _ => return None,
    };
    Some(command(args).unwrap_or_else(|Stop(code, message)| {
        eprintln!("{message}");
        ExitCode::from(code)
    }))
}

fn one_file<'a>(
    args: &'a [String],
    values: &[&str],
    bools: &[&str],
) -> Result<(&'a str, ParsedFlags<'a>), Stop> {
    let flags = parse_flags(args, values, bools).map_err(bad)?;
    match flags.0.as_slice() {
        [path] => Ok((*path, flags)),
        _ => Err(bad("Expected exactly one file path.")),
    }
}

fn read(path: &str) -> Result<Vec<u8>, Stop> {
    fs::read(path).map_err(|e| Stop(3, format!("Failed to read {path}: {e}")))
}

/// Writes a new file. Nothing this module makes may replace a file it was made from.
fn write_new(out: &str, inputs: &[&str], bytes: &[u8]) -> Result<(), Stop> {
    keep_inputs(out, inputs)?;
    fs::write(out, bytes).map_err(|e| Stop(3, format!("Failed to write {out}: {e}")))
}

fn keep_inputs(out: &str, inputs: &[&str]) -> Result<(), Stop> {
    match inputs
        .iter()
        .find(|input| is_same_file(Path::new(out), Path::new(input)))
    {
        Some(input) => Err(bad(format!(
            "Refusing to write over the input {input}. Choose another output path."
        ))),
        None => Ok(()),
    }
}

/// True when some line is a G, M or T command, which every printable file has. Prose, an empty file
/// and a file of comments have none.
fn holds_commands(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').lines().any(|line| {
        let mut words = line.split(';').next().unwrap_or("").split_whitespace();
        let mut word = words.next().unwrap_or("");
        if word.starts_with(['N', 'n']) && word[1..].parse::<u64>().is_ok() {
            word = words.next().unwrap_or("");
        }
        let mut letters = word.chars();
        matches!(letters.next(), Some('G' | 'g' | 'M' | 'm' | 'T' | 't'))
            && letters.next().is_some_and(|c| c.is_ascii_digit())
    })
}

/// The G-code text of a loose file or of one plate in a sliced archive.
fn gcode_text(path: &str, plate: Option<&&str>) -> Result<String, Stop> {
    let plate = parse_plate(plate).map_err(bad)?;
    let raw = read(path)?;
    let (bytes, _) = one_plate_gcode(&raw, plate, path).map_err(bad)?;
    commands_in(&bytes, path)
}

/// The same for a command that checks the text and writes it out as a loose file. The archive stays
/// behind, so the flow limits only it holds go along in the text.
fn gcode_text_with_limits(path: &str, plate: Option<&&str>) -> Result<String, Stop> {
    let plate = parse_plate(plate).map_err(bad)?;
    let raw = read(path)?;
    let (bytes, info) = one_plate_gcode(&raw, plate, path).map_err(bad)?;
    let text = commands_in(&bytes, path)?;
    Ok(match info {
        Some(info) => gcode_with_archive_limits(&text, &info),
        None => text,
    })
}

fn commands_in(bytes: &[u8], path: &str) -> Result<String, Stop> {
    match decode_gcode_bytes(bytes, &U1GcodeVerifyPolicy::default()) {
        Ok(text) if holds_commands(text) => Ok(text.to_owned()),
        Ok(_) => Err(bad(format!(
            "{path} holds no G-code commands, so there is nothing to check."
        ))),
        Err(report) => Err(bad(report
            .violations
            .first()
            .map_or_else(|| "Not G-code.".into(), |v| v.detail.clone()))),
    }
}

fn number(
    name: &str,
    raw: Option<&&str>,
    range: std::ops::RangeInclusive<f64>,
) -> Result<Option<f64>, Stop> {
    let Some(raw) = raw else { return Ok(None) };
    match raw.parse::<f64>() {
        Ok(v) if range.contains(&v) => Ok(Some(v)),
        _ => Err(bad(format!("Invalid {name} value: {raw}"))),
    }
}

/// A head as people count it, 1 to 4, returned as the zero-based number the engine uses.
fn head(name: &str, raw: &str) -> Result<u8, Stop> {
    match raw.trim().parse::<u8>() {
        Ok(h @ 1..=4) => Ok(h - 1),
        _ => Err(bad(format!(
            "Invalid {name} value: {raw} (heads are 1 to 4)."
        ))),
    }
}

/// Loaded materials, Head 1 first. `-` leaves a head to the slicer's own list.
fn materials(raw: Option<&&str>) -> Result<Vec<Option<String>>, Stop> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let list: Vec<&str> = raw.split(',').map(str::trim).collect();
    if list.len() > 4 || list.iter().any(|m| m.is_empty()) {
        return Err(bad(
            "--materials needs up to four comma-separated names. Use - for a head you want read from the file.",
        ));
    }
    Ok(list
        .into_iter()
        .map(|m| (m != "-").then(|| m.to_owned()))
        .collect())
}

fn pretty(json: &str) -> String {
    serde_json::from_str::<Value>(json)
        .and_then(|v| serde_json::to_string_pretty(&v))
        .unwrap_or_else(|_| json.to_owned())
}

fn surface_promise(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) = one_file(
        args,
        &[
            "--interface",
            "--forbid",
            "--min-coverage",
            "--layer",
            "--support-heads",
            "--min-dot",
            "--max-gap",
            "--min-fill",
            "--materials",
            "--plate",
        ],
        &["--json"],
    )?;
    let mut promises = Vec::new();
    let target = match vals.get("--layer") {
        None => PromiseTarget::Everywhere,
        Some(raw) => match raw.parse::<u32>() {
            Ok(layer) if layer > 0 => PromiseTarget::Layer(layer),
            _ => {
                return Err(bad(format!(
                    "Invalid --layer value: {raw} (layers count from 1)."
                )));
            }
        },
    };
    let coverage = number("--min-coverage", vals.get("--min-coverage"), 0.01..=1.0)?;
    match vals.get("--interface") {
        Some(material) => promises.push(SurfacePromise::DissimilarInterfaceBeneath {
            target,
            expected_material: (*material).to_owned(),
            forbidden_material: vals.get("--forbid").map(|m| (*m).to_owned()),
            min_coverage_fraction: coverage.unwrap_or(0.9),
        }),
        None if ["--forbid", "--min-coverage", "--layer"]
            .iter()
            .any(|f| vals.contains_key(f)) =>
        {
            return Err(bad(
                "--forbid, --min-coverage and --layer describe an --interface promise. Add --interface <material>.",
            ));
        }
        None => {}
    }
    if let Some(raw) = vals.get("--support-heads") {
        let exclude_support_heads = raw
            .split(',')
            .map(|h| head("--support-heads", h))
            .collect::<Result<_, _>>()?;
        promises.push(SurfacePromise::SingleMaterialCleanBody {
            exclude_support_heads,
        });
    }
    if let Some(min_contiguous_mm) = number("--min-dot", vals.get("--min-dot"), 0.01..=1000.0)? {
        promises.push(SurfacePromise::NoUselessInterfaceDot { min_contiguous_mm });
    }
    let fill = number("--min-fill", vals.get("--min-fill"), 0.01..=1.0)?;
    match number("--max-gap", vals.get("--max-gap"), 0.0..=5.0)? {
        Some(max_z_gap_mm) => promises.push(SurfacePromise::BottomAndTopInterfaceSpacing {
            max_z_gap_mm,
            min_fill_fraction: fill.unwrap_or(0.85),
        }),
        None if fill.is_some() => return Err(bad("--min-fill needs --max-gap.")),
        None => {}
    }
    if promises.is_empty() {
        return Err(bad(
            "Name at least one promise: --interface, --support-heads, --min-dot or --max-gap.",
        ));
    }
    let options = SurfaceOptions {
        materials: materials(vals.get("--materials"))?,
        ..Default::default()
    };
    let report =
        evaluate_surface_promises(&gcode_text(path, vals.get("--plate"))?, &promises, &options);
    if bools.contains("--json") {
        println!("{}", pretty(&report.to_json()));
    } else {
        println!(
            "[{}] Roofs found: {}. Layers: {}.",
            report.overall.as_str(),
            report.roofs_found,
            report.layers
        );
        for v in &report.verdicts {
            println!(
                "  [{}] {}: {}",
                v.status.as_str(),
                v.promise,
                heads_from_one(&v.diagnosis, "Head")
            );
            if let Some(fix) = &v.fix {
                println!("    Try: {}", heads_from_one(&fix.instruction, "Head"));
            }
            for gap in &v.evidence_gaps {
                println!("    Not certain: {}", heads_from_one(gap, "Head"));
            }
        }
    }
    Ok(ExitCode::from(match report.overall {
        PromiseStatus::Kept => 0,
        PromiseStatus::Broken => 1,
        PromiseStatus::Unknown => 2,
    }))
}

fn swap_bill(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) = one_file(
        args,
        &["--materials", "--swap-seconds", "--plate"],
        &["--json"],
    )?;
    let options = SwapBillOptions {
        materials: materials(vals.get("--materials"))?,
        swap_seconds: number("--swap-seconds", vals.get("--swap-seconds"), 0.0..=3600.0)?,
        ..Default::default()
    };
    let bill = build_swap_bill(&gcode_text(path, vals.get("--plate"))?, &options);
    if bools.contains("--json") {
        println!("{}", pretty(&bill.to_json()));
    } else {
        println!("{}", bill.summary);
        for line in &bill.heads {
            println!(
                "  {}: head changes {}, share of plastic {:.1}%",
                line.name, line.swaps, line.share_pct
            );
        }
        println!("  Prime tower: {:.0} mm^3", bill.tower_mm3);
        for k in &bill.tiny_share_swap_killers {
            println!("  {}", k.advice);
        }
        for note in &bill.notes {
            println!("  Note: {note}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn passport(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) = one_file(args, &["--fix"], &["--json"])?;
    let mut bytes = read(path)?;
    // Every ZIP starts with "PK". Anything else is not a damaged package, it is another kind of file.
    if !bytes.starts_with(b"PK") {
        return Err(bad(format!(
            "{path} is not a .gcode.3mf package, so passport has nothing to check. For plain G-code, run: drawplate verify {path}"
        )));
    }
    if let Some(out) = vals.get("--fix") {
        keep_inputs(out, &[path])?;
        let fixed =
            ensure_plate_md5(&bytes).map_err(|e| bad(format!("Nothing was written. {e}")))?;
        write_new(out, &[path], &fixed.bytes)?;
        eprintln!(
            "Added {} missing checksums and tidied {} in {out}.",
            fixed.added.len(),
            fixed.reformatted.len()
        );
        bytes = fixed.bytes;
    }
    let passport = check_passport(&bytes);
    if bools.contains("--json") {
        println!("{}", passport.to_json());
    } else {
        let tags: Vec<String> = passport
            .rules
            .iter()
            .map(|r| format!("{:?}", r.status).to_uppercase())
            .collect();
        let count = |tag: &str| tags.iter().filter(|t| *t == tag).count();
        let verdict = match passport.verdict {
            PassportVerdict::Conforms => "PASS",
            PassportVerdict::ConformsWithWarnings => "PASS WITH WARNINGS",
            PassportVerdict::Refuse => "REFUSE",
            PassportVerdict::NotChecked => "NOT FULLY CHECKED",
        };
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path);
        println!(
            "[{verdict}] {name} | rules={} passed={} failed={} warnings={} skipped={}",
            tags.len(),
            count("PASS"),
            count("FAIL"),
            count("WARN"),
            count("SKIP"),
        );
        for (r, tag) in passport.rules.iter().zip(&tags) {
            println!("  [{tag}] {} {}: {}", r.id, r.title, r.detail);
        }
    }
    Ok(ExitCode::from(match passport.verdict {
        PassportVerdict::Conforms | PassportVerdict::ConformsWithWarnings => 0,
        PassportVerdict::Refuse => 1,
        PassportVerdict::NotChecked => 2,
    }))
}

fn asked_vs_got(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) = one_file(args, &["--project"], &["--json"])?;
    let file = read(path)?;
    let project = vals.get("--project").map(|p| read(p)).transpose()?;
    let reports = if file.starts_with(b"PK\x03\x04") {
        drawplate_3mf::fits_in_one_check(&file, "").map_err(bad)?;
        for plate in drawplate_3mf::sliced::inspect(&file).map_err(bad)?.plates {
            commands_in(
                &crate::plate_gcode(&file, Some(plate.index), path)
                    .map_err(bad)?
                    .0,
                path,
            )?;
        }
        compare_sliced_archive(&file, project.as_deref()).map_err(bad)?
    } else {
        let asked = project
            .as_deref()
            .map_or(Ok(Asked::default()), |p| Asked::from_archive(p, None))
            .map_err(bad)?;
        vec![compare_project_to_gcode(&asked, &gcode_text(path, None)?)]
    };
    if bools.contains("--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&reports).unwrap_or_default()
        );
    } else {
        for r in &reports {
            let plate = r.plate.map(|p| format!("Plate {p}: ")).unwrap_or_default();
            println!(
                "{plate}Different: {}. Same: {}. Not checked: {}.",
                r.items.len(),
                r.matched.len(),
                r.not_checked.len()
            );
            for i in &r.items {
                let line = format!(
                    "{}: asked {}, got {}. {}",
                    i.field, i.asked, i.got, i.explanation
                );
                println!(
                    "  [{}] {}",
                    format!("{:?}", i.severity).to_uppercase(),
                    heads_from_one(&line, "Head")
                );
            }
        }
    }
    if reports.iter().any(|r| r.has_errors()) {
        return Ok(ExitCode::from(1));
    }
    // A plate where nothing was compared has not been shown to match anything.
    let empty: Vec<_> = reports
        .iter()
        .filter(|r| r.items.is_empty() && r.matched.is_empty())
        .collect();
    for r in &empty {
        let plate = r.plate.map(|p| format!("Plate {p}: ")).unwrap_or_default();
        let add = if project.is_some() {
            ""
        } else {
            " Add --project with the .3mf you sliced."
        };
        let line = format!(
            "{plate}Nothing could be compared, so this does not show that the file is what you asked for.{add}"
        );
        // Standard output stays pure JSON for a caller that asked for it.
        if bools.contains("--json") {
            eprintln!("{line}")
        } else {
            println!("{line}")
        }
    }
    Ok(ExitCode::from(if empty.is_empty() { 0 } else { 2 }))
}

/// Compares the sliced paths with the model: openings, thin walls, lost details and brim.
fn fit_check(args: &[String]) -> Answer {
    #[derive(serde::Serialize)]
    struct Timed<'a> {
        #[serde(flatten)]
        report: &'a FitReport,
        seconds: f64,
    }
    let start = std::time::Instant::now();
    let (path, (_, vals, bools)) = one_file(args, &["--project", "--plate"], &["--json"])?;
    let plate = parse_plate(vals.get("--plate")).map_err(bad)?;
    let file = read(path)?;
    let project = vals.get("--project").map(|p| read(p)).transpose()?;
    {
        // Says which plates there are, and that this holds commands. Dropped before the check,
        // which reads the file piece by piece.
        let (gcode, _) = one_plate_gcode(&file, plate, path).map_err(bad)?;
        commands_in(&gcode, path)?;
    }
    let options = FitOptions {
        plate,
        project: project.as_deref(),
    };
    let report = check_fit(&file, &options)
        .map_err(|e| bad(e.replace("Name the plate.", "Add --plate N.")))?;
    if bools.contains("--json") {
        let seconds = (start.elapsed().as_secs_f64() * 100.0).round() / 100.0;
        let timed = Timed {
            report: &report,
            seconds,
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&timed).map_err(|e| bad(e.to_string()))?
        );
    } else {
        print!("{}", report.text());
    }
    Ok(ExitCode::from(report.exit_code()))
}

fn my_u1_fit(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) =
        one_file(args, &["--machine", "--head-map", "--plate"], &["--json"])?;
    let machine = *vals
        .get("--machine")
        .ok_or_else(|| bad("Missing --machine <moonraker-status.json>."))?;
    let status: Value = serde_json::from_slice(&read(machine)?)
        .map_err(|e| bad(format!("{machine} is not JSON: {e}")))?;
    let mut profile = MachineProfile::from_moonraker_status(&status);
    if let Some(raw) = vals.get("--head-map") {
        profile.tool_to_head = raw
            .split(',')
            .map(|h| head("--head-map", h).map(u32::from))
            .collect::<Result<_, _>>()?;
    }
    let report = check_gcode_on_my_u1(&gcode_text(path, vals.get("--plate"))?, &profile);
    if bools.contains("--json") {
        println!("{}", report.to_json());
    } else {
        println!(
            "[{}]",
            match report.verdict {
                FitVerdict::Pass => "PASS",
                FitVerdict::Fail => "FAIL",
                FitVerdict::UnknownMachineProfile =>
                    "UNKNOWN: the printer did not report everything this check needs",
                FitVerdict::UnknownFileMotion => "UNKNOWN: the file leaves a head or position open",
            }
        );
        for f in &report.findings {
            // Elsewhere a bare T-number here is a filament of the file. This finding lists heads.
            let bare = if f.code == "FIRMWARE_MAY_REFUSE_MIXED_NOZZLES" {
                "Head"
            } else {
                "filament"
            };
            println!("  {}: {}", f.code, heads_from_one(&f.message, bare));
        }
    }
    Ok(ExitCode::from(match report.verdict {
        FitVerdict::Pass => 0,
        FitVerdict::Fail => 1,
        FitVerdict::UnknownMachineProfile | FitVerdict::UnknownFileMotion => 2,
    }))
}

/// Checks text the way `drawplate verify` checks a loose file.
fn verify_text(gcode: &str) -> Result<U1GcodeVerifyReport, String> {
    Ok(verify_u1_gcode(
        gcode,
        &resolve_policy_for_gcode(gcode, None, None, None)?,
    ))
}

fn shrink_file(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) = one_file(args, &["--code", "--out", "--plate"], &["--json"])?;
    let code = *vals.get("--code").ok_or_else(|| {
        bad("Missing --code <FINDING_CODE>. Run drawplate verify to see the codes in this file.")
    })?;
    let out = *vals
        .get("--out")
        .ok_or_else(|| bad("Missing --out <small.gcode>."))?;
    keep_inputs(out, &[path])?;
    let gcode = gcode_text_with_limits(path, vals.get("--plate"))?;
    let messages = |g: &str| -> Vec<String> {
        let report = verify_text(g).ok();
        let found = report
            .into_iter()
            .flat_map(|r| r.violations.into_iter().chain(r.advisories));
        found.filter(|v| v.code == code).map(|v| v.detail).collect()
    };
    // The first finding with this code is the one to keep. Another with the same code is another bug.
    let first = messages(&gcode).into_iter().next();
    let shows = |g: &str| {
        first
            .as_ref()
            .is_some_and(|first| messages(g).iter().any(|m| same_finding(m, first)))
    };
    let report = shrink(&gcode, shows).map_err(|e| bad(format!("{code}: {e}")))?;
    write_new(out, &[path], report.gcode.as_bytes())?;
    if bools.contains("--json") {
        println!("{}", report.to_json());
    } else {
        println!("{}", heads_from_one(&report.to_string(), "Head"));
        println!("Read {out} before you share it. It is a software test case, so never print it.");
    }
    Ok(ExitCode::SUCCESS)
}

/// `[{"head": 1, "material": "PLA", "color": "black", "nozzleMm": 0.4, "tempC": [190, 230],
/// "printTempC": 220, "bedC": [35, 65]}]`. Every value comes from the owner, and none is filled in.
fn spools(path: &str) -> Result<Vec<HeadSpec>, Stop> {
    let json: Value = serde_json::from_slice(&read(path)?)
        .map_err(|e| bad(format!("{path} is not JSON: {e}")))?;
    let list = json.as_array().filter(|l| !l.is_empty()).ok_or_else(|| {
        bad(format!(
            "{path} must be a list with one entry per loaded head."
        ))
    })?;
    let mut out: Vec<HeadSpec> = Vec::new();
    for (i, spool) in list.iter().enumerate() {
        let missing = |key: &str| bad(format!("{path}: entry {} needs a valid \"{key}\".", i + 1));
        let text = |key: &str| {
            spool[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| missing(key))
        };
        let value = |v: &Value, key: &str| {
            v.as_f64()
                .filter(|n| (0.0..=400.0).contains(n))
                .ok_or_else(|| missing(key))
        };
        let range = |key: &str| -> Result<(f64, f64), Stop> {
            let (lo, hi) = (value(&spool[key][0], key)?, value(&spool[key][1], key)?);
            if lo <= hi {
                Ok((lo, hi))
            } else {
                Err(missing(key))
            }
        };
        let head = spool["head"]
            .as_u64()
            .filter(|h| (1..=4).contains(h))
            .ok_or_else(|| missing("head"))? as u8
            - 1;
        if out.iter().any(|s| s.head == head) {
            return Err(bad(format!("{path} lists Head {} twice.", head + 1)));
        }
        let (temp_min_c, temp_max_c) = range("tempC")?;
        let (bed_min_c, bed_max_c) = range("bedC")?;
        let nozzle_mm = value(&spool["nozzleMm"], "nozzleMm")?;
        if let Some(first) = out.first()
            && (first.nozzle_mm - nozzle_mm).abs() > 0.01
        {
            return Err(bad(format!(
                "{path} mixes nozzle sizes ({:.2} mm on Head {}, {:.2} mm on Head {}).",
                first.nozzle_mm,
                first.head + 1,
                nozzle_mm,
                head + 1
            )));
        }
        out.push(HeadSpec {
            head,
            // The name goes into the new file's settings, so it must not break out of its list.
            material: text("material").and_then(|name| {
                let plain = !name.chars().any(|c| c.is_control() || matches!(c, '"' | ';' | ',' | '\\'));
                if plain && parse_polymer_kind(&name).is_some() {
                    return Ok(name);
                }
                Err(bad(format!(
                    "{path}: entry {}: Drawplate does not know the material \"{}\". Use PLA, PETG, PETG-CF, TPU, PEBA, ABS, ASA, PA, PC or PVA, or the name of a filament preset.",
                    i + 1,
                    name.escape_default()
                )))
            })?,
            color: text("color")?,
            nozzle_mm,
            temp_min_c,
            temp_max_c,
            print_temp_c: value(&spool["printTempC"], "printTempC")?,
            bed_min_c,
            bed_max_c,
        });
    }
    Ok(out)
}

/// A `; key = value` line of G-code settings.
fn setting(line: &str) -> Option<(String, &str)> {
    let (key, value) = line
        .trim_start()
        .strip_prefix(';')?
        .split_once(['=', ':'])?;
    Some((key.trim().to_ascii_lowercase(), value.trim()))
}

/// The path checker knows nothing about flow limits or bed temperatures, so the normal check runs
/// on the plan too. The plan's settings already name the loaded spool wherever the source file
/// (`original`) named another material, and the G-code can never raise a head's flow or bed limit
/// above the loaded spool. The second answer says which heads were held to their spool.
fn verify_plan(
    original: &str,
    plan: &str,
    spools: &[HeadSpec],
) -> Result<(U1GcodeVerifyReport, Vec<String>), String> {
    let from_file = resolve_policy_for_gcode(plan, None, None, None)?;
    let differs = |s: &HeadSpec| {
        let h = usize::from(s.head);
        let file_name = &from_file.head_polymers[h];
        parse_polymer_kind(&s.material) != parse_polymer_kind(file_name)
            || !s.material.trim().eq_ignore_ascii_case(file_name.trim())
            || from_file.heads[h]
                .raw_diameter_mm
                .is_some_and(|d| (d - s.nozzle_mm).abs() > 0.01)
    };
    let in_plan = from_file.head_polymers.clone();
    let mut policy = if !spools.iter().any(differs) {
        from_file
    } else {
        let mut names = from_file.head_polymers.clone();
        for s in spools {
            names[usize::from(s.head)].clone_from(&s.material);
        }
        // The proof refuses a plan that uses an unlisted head, so any name will do for one the file
        // leaves out too.
        let names = names.each_ref().map(|name| {
            if parse_polymer_kind(name).is_some() {
                name.as_str()
            } else {
                spools[0].material.as_str()
            }
        });
        resolve_policy_for_gcode(plan, None, Some(spools[0].nozzle_mm), Some(names))?
    };
    // Clamp every listed head to the loaded spool's own flow and bed limits so a preset header
    // (such as TPU 95A HF or PCTG) can never raise the ceiling past the spool actually loaded.
    let named = resolve_policy_for_gcode(original, None, None, None)?.head_polymers;
    let mut renamed = Vec::new();
    for s in spools {
        let h = usize::from(s.head);
        let nozzle_um = (s.nozzle_mm * 1000.0).round() as u32;
        let spool_lim = drawplate_u1_core::profiles::resolve_material_limit(&s.material);
        let preset = preset_of(plan, h);
        let spool_flow = typed_flow_limit(&s.material, nozzle_um, preset.as_deref())
            .unwrap_or(policy.heads[h].qualified_flow_mm3_s);
        let loaded = parse_polymer_kind(&s.material);
        if parse_polymer_kind(&named[h])
            .zip(loaded)
            .is_some_and(|(file, spool)| file != spool)
            && parse_polymer_kind(&in_plan[h]) == loaded
        {
            renamed.push((h, s.material.clone(), spool_flow));
        }
        policy.heads[h].qualified_flow_mm3_s = policy.heads[h].qualified_flow_mm3_s.min(spool_flow);
        policy.heads[h].max_bed_temp_c = policy.heads[h]
            .max_bed_temp_c
            .min(spool_lim.max_bed_temp_c)
            .min(s.bed_max_c);
    }
    // The check raises limits it read from the headers back to what the headers say. These come from
    // the spools, so they are ceilings, also when the spool and the file name the same material.
    if !spools.is_empty() {
        policy.policy_source = "custom".into();
    }
    let mut report = verify_u1_gcode(plan, &policy);
    let mut notes = Vec::new();
    for (h, material, flow) in renamed {
        let (head, was) = (h + 1, &named[h]);
        if report.heads[h].deposited_mm3 <= 0.0 {
            notes.push(format!(
                "Head {head} holds {material}, not {was}. Nothing in the new file prints with it, and its settings name {material} for Head {head}."
            ));
            continue;
        }
        notes.push(format!(
            "Head {head} holds {material}, so it was checked against that spool's limit of {flow} mm^3/s, not the file's number for {was}. The new file's settings name {material} for Head {head}."
        ));
        // The plan now names the spool, so the check itself no longer sees that the source file did not.
        let detail = format!(
            "Head {head} was checked using your choice of {material}. The file lists a different material or preset."
        );
        report.advisories.push(GcodeViolation {
            line: 0,
            toolhead: None,
            code: "MATERIAL_OVERRIDE".into(),
            heater: None,
            limit_c: None,
            detail,
        });
        *report
            .advisory_counts_by_code
            .entry("MATERIAL_OVERRIDE".into())
            .or_default() += 1;
    }
    Ok((report, notes))
}

/// The filament preset the file names for a head.
fn preset_of(gcode: &str, head: usize) -> Option<String> {
    let list = gcode
        .lines()
        .filter_map(setting)
        .find(|(key, _)| key == "filament_settings_id")?
        .1;
    let names: Vec<&str> = all_fields(list).collect();
    names
        .get(if names.len() == 1 { 0 } else { head })
        .map(|name| (*name).to_owned())
}

const NOT_PRINT_TESTED: &str = "Checked by software only. No plan from this command has ever been printed, so watch the first layers.";

fn certificate(c: &ProofCertificate) -> Value {
    json!({
        "verdict": format!("{:?}", c.verdict).to_uppercase(),
        "requiredPaths": c.required_segments,
        "matchedPaths": c.matched_segments,
        "droppedPaths": c.dropped_segments,
        "pathsOnAnotherHead": c.substituted_segments,
        "reasons": c.counterexamples.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "planDigest": c.sha256_plan_digest,
    })
}

fn finish_part(args: &[String]) -> Answer {
    let (path, (_, vals, bools)) = one_file(
        args,
        &[
            "--failed-head",
            "--stop-layer",
            "--stop-line",
            "--stop-z",
            "--spools",
            "--policy",
            "--take-over-head",
            "--out",
            "--plate",
        ],
        &[
            "--allow-material-change",
            "--allow-interface-change",
            "--json",
        ],
    )?;
    let need = |flag: &str| {
        vals.get(flag)
            .copied()
            .ok_or_else(|| bad(format!("Missing {flag}.")))
    };
    let failed_head = head("--failed-head", need("--failed-head")?)?;
    let count = |flag: &str, raw: &str| {
        raw.parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| bad(format!("Invalid {flag} value: {raw}")))
    };
    let stop = match (
        vals.get("--stop-layer"),
        vals.get("--stop-line"),
        vals.get("--stop-z"),
    ) {
        (Some(raw), None, None) => StopPoint::Layer(count("--stop-layer", raw)?),
        (None, Some(raw), None) => StopPoint::Line(count("--stop-line", raw)? as usize),
        (None, None, raw @ Some(_)) => {
            StopPoint::ZHeight(number("--stop-z", raw, 0.01..=270.05)?.unwrap_or_default())
        }
        _ => {
            return Err(bad(
                "Say where printing stopped with one of --stop-layer, --stop-line or --stop-z.",
            ));
        }
    };
    let (out, spool_file) = (need("--out")?, need("--spools")?);
    keep_inputs(out, &[path, spool_file])?;
    let heads = spools(spool_file)?;
    let material = |h: u8| {
        heads
            .iter()
            .find(|s| s.head == h)
            .map(|s| s.material.clone())
            .ok_or_else(|| bad(format!("{spool_file} does not list Head {}.", h + 1)))
    };
    let mut rules = MaterialRules::default();
    let policy = match (vals.get("--policy").copied(), vals.get("--take-over-head")) {
        (Some(_), Some(_)) => {
            return Err(bad("Use either --policy or --take-over-head, not both."));
        }
        (None, Some(raw)) => {
            let to = head("--take-over-head", raw)?;
            let (from_material, to_material) = (material(failed_head)?, material(to)?);
            if bools.contains("--allow-material-change") {
                rules
                    .cross_material_pairs
                    .push((from_material.clone(), to_material.clone()));
                rules.allow_cross_material_support_interface =
                    bools.contains("--allow-interface-change");
            }
            Policy::ReassignExplicitMap(HeadSubstitution {
                from: failed_head,
                to,
                from_material,
                to_material,
            })
        }
        (None | Some("same-material"), None) => Policy::ReassignSameMaterial,
        (Some("drop"), None) => Policy::DropOptionalColor,
        (Some("abort"), None) => Policy::AbortIfCritical,
        (Some(other), None) => {
            return Err(bad(format!(
                "Unknown --policy: {other} (same-material, drop or abort)."
            )));
        }
    };
    let gcode = gcode_text_with_limits(path, vals.get("--plate"))?;
    let json = bools.contains("--json");
    let limits = BedLimits::U1;
    let request = ReplanRequest {
        full_gcode: &gcode,
        stop,
        failed_head,
        policy: &policy,
        heads: &heads,
        rules: &rules,
        limits: &limits,
    };
    let refuse = |why: String,
                  proof: Option<&ProofCertificate>,
                  check: Option<&U1GcodeVerifyReport>| {
        if json {
            let answer = json!({
                "schema": "drawplate.finish-part/v1", "verdict": "REFUSED", "reason": why, "printTested": false,
                "certificate": proof.map(certificate), "check": check,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&answer).unwrap_or_default()
            );
        } else {
            println!("[REFUSED] {why}");
            for reason in proof.iter().flat_map(|c| &c.counterexamples).take(5) {
                println!("    {}", heads_from_one(&reason.to_string(), "Head"));
            }
            for v in check.iter().flat_map(|r| &r.violations).take(10) {
                println!(
                    "    L{} [{}]: {}",
                    v.line,
                    v.code,
                    heads_from_one(&v.detail, "Head")
                );
            }
        }
        // A check that could not finish is not a found violation.
        let incomplete = check.is_some_and(|r| r.verdict != "FAIL");
        Ok(ExitCode::from(if incomplete { 2 } else { 1 }))
    };

    let plan: FinishPlan = match replan_prepared(&request, &PreparedOriginal::new(&gcode)) {
        Ok(plan) => plan,
        Err(
            e @ (ReplanError::BadStop(_) | ReplanError::NothingLeft | ReplanError::Unsupported(_)),
        ) => return Err(bad(e.to_string())),
        Err(ReplanError::ProofRefused(proof)) => {
            return refuse("The checker refused the plan.".into(), Some(&proof), None);
        }
        Err(e) => return refuse(e.to_string(), None, None),
    };
    // Prove it again from the two texts alone, so the certificate does not rest on the planner's run.
    let agreement = Agreement {
        heads: &heads,
        map: &plan.agreed,
        rules: &rules,
        limits: &limits,
    };
    let proof = PreparedOriginal::new(&gcode).prove(stop, &plan.gcode, &agreement);
    if !proof.is_proven() || proof != plan.certificate {
        return refuse(
            "The second proof did not agree with the first.".into(),
            Some(&proof),
            None,
        );
    }
    let (check, spool_notes) = verify_plan(&gcode, &plan.gcode, &heads).map_err(bad)?;
    let notices: Vec<String> = plan.notices.iter().cloned().chain(spool_notes).collect();
    if check.verdict != "PASS" {
        let why = format!(
            "The paths match, but the normal check says {}. Nothing was written.",
            check.verdict
        );
        return refuse(why, Some(&proof), Some(&check));
    }
    write_new(out, &[path, spool_file], plan.gcode.as_bytes())?;

    if json {
        let answer = json!({
            "schema": "drawplate.finish-part/v1",
            "verdict": "PROVEN",
            "printTested": false,
            "warning": NOT_PRINT_TESTED,
            "certificate": certificate(&proof),
            "checkVerdict": check.verdict,
            "checkNotes": check.advisories,
            "failedHeadHadNoWork": plan.dead_head_had_no_work,
            "seamZMm": plan.seam_z_mm,
            "notices": notices,
            "ownerChecklist": plan.owner_checklist,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&answer).unwrap_or_default()
        );
    } else {
        println!(
            "[PROVEN] {} of {} remaining paths match, {} on another head, {} left out. Seam at {:.2} mm.",
            proof.matched_segments,
            proof.required_segments,
            proof.substituted_segments,
            proof.dropped_segments,
            plan.seam_z_mm
        );
        println!("  {NOT_PRINT_TESTED}");
        for notice in notices
            .iter()
            .chain(check.advisories.iter().map(|a| &a.detail))
        {
            println!("  Note: {}", heads_from_one(notice, "Head"));
        }
        println!("  Before you print, confirm at the printer:");
        for item in &plan.owner_checklist {
            println!("    - {item}");
        }
    }
    Ok(ExitCode::SUCCESS)
}
