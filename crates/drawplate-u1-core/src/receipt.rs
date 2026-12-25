#![forbid(unsafe_code)]

//! Deterministic Flight-Check Receipt (`drawplate.receipt/v1`).
//!
//! Produces a reproducible `sha256:` receipt ID from the canonical integer/string
//! verification claim (zero floats, zero timestamps, zero unordered maps) so
//! Browser WASM, Rust CLI, local HTTP API, and MCP tools always compute the exact
//! same receipt ID for identical input bytes and policy.

use crate::file_settings::FileSettings;
use crate::gcode_verify::{U1GcodeVerifyPolicy, U1GcodeVerifyReport};
use crate::sha256::sha256_hex;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const RECEIPT_SCHEMA: &str = "drawplate.receipt/v1";
/// Goes up whenever the same file can get a different answer, so an old receipt is not read as a
/// claim about the new rules. 3: flow, bed, pressure advance and five-filament rules of Dec 2026.
/// 4: flow limits from the archive, 0.5 mm arcs, 0.4 and 0.6 mm nozzles only, declared restart
/// extra and `M221`, sideways shifts and unlabelled prime towers. 5: prime towers past the bed edge
/// or outside the probed area, 119% first-layer lines, many small parts without a brim, blobs and
/// moves into the plate, printing after the job's end, and the reworked filament total.
pub const RECEIPT_RULESET: u32 = 5;
pub const RECEIPT_STAMP_PREFIX: &str = "; drawplate-receipt: ";
pub const SUPERSEDED_STAMP_PREFIX: &str = "; drawplate-unstamped: ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptInputDigest {
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptFinding {
    pub line: usize,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptCounts {
    pub layers: usize,
    pub toolchanges: usize,
    pub extruding_moves: usize,
    pub total_violations: usize,
}

/// Canonical claim hashed into `receiptId`. Strictly integer, boolean, and string fields only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlightCheckClaim {
    pub engine: String,
    pub ruleset: u32,
    pub printer: String,
    pub input: ReceiptInputDigest,
    pub policy_sha256: String,
    pub verdict: String,
    pub incomplete_coverage: bool,
    pub findings: Vec<ReceiptFinding>,
    pub counts: ReceiptCounts,
}

/// Unhashed continuous telemetry attached alongside the canonical claim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlightCheckTelemetry {
    pub peak_flows_mm3_s: [f64; 4],
    pub caps_mm3_s: [f64; 4],
    pub estimated_grams: f64,
    pub max_z_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlightCheckReceipt {
    pub schema: String,
    pub receipt_id: String,
    pub claim: FlightCheckClaim,
    pub telemetry: FlightCheckTelemetry,
    pub attestation: Option<String>,
}

fn lines(bytes: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    bytes.split_inclusive(|&b| b == b'\n')
}

pub(crate) fn is_receipt_line(line: &[u8]) -> bool {
    line.starts_with(RECEIPT_STAMP_PREFIX.as_bytes())
        || line.starts_with(SUPERSEDED_STAMP_PREFIX.as_bytes())
}

/// The byte order marks that start the file, and the text behind them. An editor may add a mark in
/// front of a receipt on the first line.
fn split_marks(bytes: &[u8]) -> (&[u8], &[u8]) {
    let mut text = bytes;
    while let Some(rest) = text.strip_prefix(b"\xEF\xBB\xBF") {
        text = rest;
    }
    bytes.split_at(bytes.len() - text.len())
}

/// Removes every Drawplate receipt line, wherever it sits, so a stamped G-code
/// file computes the exact same input digest as the unstamped file.
pub fn strip_drawplate_stamp(bytes: &[u8]) -> Cow<'_, [u8]> {
    let (marks, text) = split_marks(bytes);
    if !lines(text).any(is_receipt_line) {
        return Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(marks);
    // Where the last receipt line stood, and whether its writer added the newline before it.
    let mut last = (0, false);
    for line in lines(text) {
        if is_receipt_line(line) {
            let same_block = last.1 && last.0 == out.len();
            last = (
                out.len(),
                same_block || line.trim_ascii_end().ends_with(b" nl=0"),
            );
        } else {
            out.extend_from_slice(line);
        }
    }
    // Only a receipt that ends the file gives its newline back. Anywhere else,
    // removing it would join two lines of G-code.
    if out[last.0..].iter().all(|b| matches!(b, b'\n' | b'\r')) {
        out.truncate(last.0);
        if last.1 && out.ends_with(b"\n") {
            out.pop();
            // The writer only adds LF, so a CR here came from an editor that converted the file.
            // The receipt line itself may have lost its own ending since then.
            if out.ends_with(b"\r") {
                out.pop();
            }
        }
    }
    Cow::Owned(out)
}

/// The ID on the last receipt stamp in the file, empty when the stamp carries none.
pub fn stamped_receipt_id(bytes: &[u8]) -> Option<&str> {
    let line = lines(split_marks(bytes).1)
        .rev()
        .find_map(|line| line.strip_prefix(RECEIPT_STAMP_PREFIX.as_bytes()))?;
    Some(
        std::str::from_utf8(line)
            .unwrap_or("")
            .split_whitespace()
            .next()
            .unwrap_or(""),
    )
}

fn append_receipt_line(input: &[u8], line: &str) -> Vec<u8> {
    let mut out = strip_drawplate_stamp(input).into_owned();
    let needs_separator = !out.is_empty() && !out.ends_with(b"\n");
    if needs_separator {
        out.push(b'\n');
    }
    out.extend_from_slice(line.as_bytes());
    if needs_separator {
        out.extend_from_slice(b" nl=0");
    }
    out.push(b'\n');
    out
}

/// Replaces an old receipt with a note that it no longer applies. `None` when
/// the file carries no receipt, so an unstamped file is never touched.
pub fn supersede_drawplate_stamp(input: &[u8], verdict: &str) -> Option<Vec<u8>> {
    stamped_receipt_id(input)?;
    Some(append_receipt_line(
        input,
        &format!(
            "{SUPERSEDED_STAMP_PREFIX}earlier receipt removed, the latest check was {verdict}"
        ),
    ))
}

/// Formats the single-line G-code footer stamp carrying the receipt ID.
pub fn format_receipt_stamp_line(receipt_id: &str) -> String {
    format!("{RECEIPT_STAMP_PREFIX}{receipt_id}")
}

/// Replace every existing receipt with one stamp, and record whether we had to
/// supply its separator.
pub fn append_drawplate_stamp(input: &[u8], receipt_id: &str) -> Vec<u8> {
    append_receipt_line(input, &format_receipt_stamp_line(receipt_id))
}

/// Hash the complete ordered policy, including header provenance, expected heads
/// and full-precision bounds. Include derived limits that are absent from its wire format.
pub fn canonical_policy_sha256(policy: &U1GcodeVerifyPolicy) -> String {
    #[derive(Serialize)]
    struct HeadLimits {
        raw_diameter_um: Option<i64>,
        density_mg_cm3: i64,
        nozzle_min_c: f64,
        nozzle_max_c: f64,
        flow_cap_mm3_s: f64,
    }
    let milli = |v: f64| (v * 1000.0).round() as i64;
    let limits: [HeadLimits; 4] = std::array::from_fn(|i| {
        let h = &policy.heads[i];
        let (nozzle_min_c, nozzle_max_c) = policy.nozzle_range(i);
        HeadLimits {
            raw_diameter_um: h.raw_diameter_mm.map(milli),
            density_mg_cm3: milli(h.density_g_cm3),
            nozzle_min_c,
            nozzle_max_c,
            flow_cap_mm3_s: h.qualified_flow_mm3_s,
        }
    });
    // Struct field order is fixed. Keeping the original values alongside the
    // scaled units distinguishes thresholds that differ by less than one unit.
    let bytes = serde_json::to_vec(&("snapmaker-u1", policy, limits))
        .expect("serializable verification policy");
    sha256_hex(&[&bytes])
}

/// Computes the deterministic `drawplate.receipt/v1` for raw G-code bytes, policy, and report.
pub fn compute_flight_check_receipt(
    input_bytes: &[u8],
    policy: &U1GcodeVerifyPolicy,
    report: &U1GcodeVerifyReport,
) -> FlightCheckReceipt {
    let digest = |bytes: &[u8]| ReceiptInputDigest {
        sha256: sha256_hex(&[bytes]),
        bytes: bytes.len(),
    };
    let file = std::str::from_utf8(input_bytes)
        .ok()
        .map(FileSettings::read);
    if let Some(file) = file.filter(|file| !file.stamped) {
        return receipt_for(digest(input_bytes), &policy.with_settings(&file).0, report);
    }
    let stripped = strip_drawplate_stamp(input_bytes);
    let raw_unmodified = stripped.as_ref();
    let effective = std::str::from_utf8(raw_unmodified)
        .ok()
        .map(|text| policy.with_settings(&FileSettings::read(text)).0);
    let mut receipt = receipt_for(
        digest(raw_unmodified),
        effective.as_ref().unwrap_or(policy),
        report,
    );

    // Older stamp writers add an unmarked LF. Only remove it if the full
    // recomputed claim for those exact bytes matches the embedded ID.
    if let Some(id) = stamped_receipt_id(input_bytes)
        && let Some(shorter) = raw_unmodified.strip_suffix(b"\n")
        && id != receipt.receipt_id
    {
        let mut alternate = receipt.claim.clone();
        alternate.input = digest(shorter);
        let candidate = claim_id(&alternate);
        if candidate == id {
            receipt.claim = alternate;
            receipt.receipt_id = candidate;
        }
    }
    receipt
}

fn claim_id(claim: &FlightCheckClaim) -> String {
    let json = serde_json::to_vec(claim).expect("serializable receipt claim");
    format!("sha256:{}", sha256_hex(&[&json]))
}

/// The receipt for an input that carries none itself. `effective` is the policy with the file's own
/// settings applied.
pub(crate) fn receipt_for(
    input: ReceiptInputDigest,
    effective: &U1GcodeVerifyPolicy,
    report: &U1GcodeVerifyReport,
) -> FlightCheckReceipt {
    let policy_sha256 = canonical_policy_sha256(effective);
    let mut findings: Vec<ReceiptFinding> = report
        .violations
        .iter()
        .map(|v| ReceiptFinding {
            line: v.line,
            code: v.code.clone(),
        })
        .collect();
    findings.sort();

    let claim = FlightCheckClaim {
        engine: format!("drawplate-u1-core/{}", env!("CARGO_PKG_VERSION")),
        ruleset: RECEIPT_RULESET,
        printer: "snapmaker-u1".to_owned(),
        input,
        policy_sha256,
        verdict: report.verdict.clone(),
        incomplete_coverage: report.incomplete_coverage,
        findings,
        counts: ReceiptCounts {
            layers: report.layer_count,
            toolchanges: report.toolchange_count,
            extruding_moves: report.total_extruding_moves,
            total_violations: report.total_violation_count,
        },
    };

    let mut peak_flows_mm3_s = [0.0; 4];
    for (i, h) in report.heads.iter().take(4).enumerate() {
        peak_flows_mm3_s[i] = (h.peak_flow_mm3_s * 100.0).round() / 100.0;
    }

    FlightCheckReceipt {
        schema: RECEIPT_SCHEMA.to_owned(),
        receipt_id: claim_id(&claim),
        claim,
        telemetry: FlightCheckTelemetry {
            peak_flows_mm3_s,
            caps_mm3_s: report.head_flow_caps_mm3_s,
            estimated_grams: (report.total_estimated_grams * 100.0).round() / 100.0,
            max_z_mm: (report.max_z_mm * 100.0).round() / 100.0,
        },
        attestation: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode_verify::verify_u1_gcode;
    use crate::profiles::{U1ProfilePreset, preset_policy};
    use crate::showcase::{ShowcaseGcodeVariant, build_showcase_nozzle_caddy_gcode};

    #[test]
    fn sha256_matches_nist_fips_180_4_test_vectors() {
        assert_eq!(
            sha256_hex(&[b""]),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(&[b"abc"]),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(&[b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"]),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn direct_receipt_hashes_the_same_flow_limits_as_resolved_input() {
        let text = "; filament_max_volumetric_speed = 3.25,4,5,6\nG28\n";
        let preset = preset_policy(U1ProfilePreset::U1Stock04);
        let resolved =
            crate::profiles::resolve_policy_for_gcode(text, Some("0.4"), None, None).unwrap();
        let report = verify_u1_gcode(text, &preset);
        assert_eq!(report.head_flow_caps_mm3_s[0], 3.25);
        let direct = compute_flight_check_receipt(text.as_bytes(), &preset, &report);
        assert_ne!(direct.claim.policy_sha256, canonical_policy_sha256(&preset));
        assert_eq!(
            direct.claim.policy_sha256,
            canonical_policy_sha256(&resolved)
        );
        let invalid = compute_flight_check_receipt(b"\xff", &preset, &report);
        assert_eq!(
            invalid.claim.policy_sha256,
            canonical_policy_sha256(&preset)
        );
    }

    #[test]
    fn receipt_is_deterministic_across_runs_and_stamp_roundtrips() {
        let pol06 = preset_policy(U1ProfilePreset::U1Hardened06);
        let spike = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyTpuSpike);
        let clean = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyClean);
        let pol04 = preset_policy(U1ProfilePreset::U1Stock04);
        let cold = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyColdStart);

        let r_spike_1 = compute_flight_check_receipt(
            spike.as_bytes(),
            &pol06,
            &verify_u1_gcode(&spike, &pol06),
        );
        let r_spike_2 = compute_flight_check_receipt(
            spike.as_bytes(),
            &pol06,
            &verify_u1_gcode(&spike, &pol06),
        );
        assert_eq!(r_spike_1.receipt_id, r_spike_2.receipt_id);
        assert!(r_spike_1.receipt_id.starts_with("sha256:"));
        assert_eq!(r_spike_1.receipt_id.len(), 7 + 64);
        assert_eq!(r_spike_1.claim.verdict, "FAIL");

        // Appending the receipt stamp line preserves the exact same receipt ID.
        let stamped = format!(
            "{spike}{}\n",
            format_receipt_stamp_line(&r_spike_1.receipt_id)
        );
        let r_stamped = compute_flight_check_receipt(
            stamped.as_bytes(),
            &pol06,
            &verify_u1_gcode(&stamped, &pol06),
        );
        assert_eq!(r_stamped.receipt_id, r_spike_1.receipt_id);
        assert_eq!(r_stamped.claim.input.sha256, r_spike_1.claim.input.sha256);

        let r_clean = compute_flight_check_receipt(
            clean.as_bytes(),
            &pol06,
            &verify_u1_gcode(&clean, &pol06),
        );
        let r_cold =
            compute_flight_check_receipt(cold.as_bytes(), &pol04, &verify_u1_gcode(&cold, &pol04));
        assert_eq!(r_clean.claim.verdict, "PASS");
        assert_eq!(r_cold.claim.verdict, "FAIL");
        assert_ne!(r_spike_1.receipt_id, r_clean.receipt_id);
        assert_ne!(r_spike_1.receipt_id, r_cold.receipt_id);
        assert_ne!(r_clean.receipt_id, r_cold.receipt_id);
    }

    #[test]
    fn stamp_without_final_newline_keeps_three_bytes() {
        let p = U1GcodeVerifyPolicy::default();
        let original = compute_flight_check_receipt(b"G28", &p, &verify_u1_gcode("G28", &p));
        let stamped = format!(
            "G28\n{} nl=0\n",
            format_receipt_stamp_line(&original.receipt_id)
        );
        assert_eq!(strip_drawplate_stamp(stamped.as_bytes()).as_ref(), b"G28");
        let next =
            compute_flight_check_receipt(stamped.as_bytes(), &p, &verify_u1_gcode(&stamped, &p));
        assert_eq!(next.claim.input.bytes, 3);
        assert_eq!(original.receipt_id, next.receipt_id);
        assert_eq!(
            append_drawplate_stamp(b"G28", &original.receipt_id),
            stamped.as_bytes()
        );
        let legacy = stamped.replace(" nl=0", "");
        assert_eq!(
            compute_flight_check_receipt(legacy.as_bytes(), &p, &verify_u1_gcode(&legacy, &p))
                .receipt_id,
            original.receipt_id
        );
        for input in ["", "G28\n", "G28\r\n", "G28\n\n"] {
            assert_eq!(
                strip_drawplate_stamp(&append_drawplate_stamp(
                    input.as_bytes(),
                    &original.receipt_id
                ))
                .as_ref(),
                input.as_bytes()
            );
        }
    }

    /// Carbon #11: CRLF and mixed files give back exactly the bytes that were stamped.
    #[test]
    fn crlf_and_mixed_files_strip_without_a_stray_carriage_return() {
        for input in [
            "G28\r\nG1 X1",
            "G28\r\nG1 X1\r\n",
            "G28\nG1 X1\r\n",
            "G28\r\nG1 X1\n",
            "G28\r\nG1 X1\r\n\r\n",
        ] {
            let stamped = append_drawplate_stamp(input.as_bytes(), "sha256:a");
            assert_eq!(
                strip_drawplate_stamp(&stamped).as_ref(),
                input.as_bytes(),
                "{input:?}"
            );
        }
        // An editor that rewrites every line ending also rewrites the ones the stamp added.
        for input in ["G28\r\nG1 X1", "G28\r\nG1 X1\r\n"] {
            let stamped =
                String::from_utf8(append_drawplate_stamp(input.as_bytes(), "sha256:a")).unwrap();
            let saved = stamped.replace("\r\n", "\n").replace('\n', "\r\n");
            assert_eq!(
                strip_drawplate_stamp(saved.as_bytes()).as_ref(),
                input.as_bytes(),
                "{input:?}"
            );
        }
        // A-02: the same holds when only the receipt line lost its CR, or its whole ending.
        for ending in ["\r\n", "\n", ""] {
            let saved = format!("G28\r\nG1 X1\r\n; drawplate-receipt: sha256:a nl=0{ending}");
            assert_eq!(
                strip_drawplate_stamp(saved.as_bytes()).as_ref(),
                b"G28\r\nG1 X1",
                "{ending:?}"
            );
        }
    }

    /// P0-07: text after a footer must not hide it, and one stamp replaces them all.
    #[test]
    fn buried_and_repeated_receipts_collapse_to_one_footer() {
        let stamps = |bytes: &[u8]| {
            String::from_utf8_lossy(bytes)
                .lines()
                .filter(|l| l.starts_with(RECEIPT_STAMP_PREFIX))
                .count()
        };
        let buried =
            b"; drawplate-receipt: sha256:a\nG28\n; drawplate-receipt: sha256:b nl=0\n; note\n";
        assert_eq!(stamped_receipt_id(buried), Some("sha256:b"));
        assert_eq!(strip_drawplate_stamp(buried).as_ref(), b"G28\n; note\n");
        let restamped = append_drawplate_stamp(buried, "sha256:c");
        assert_eq!(restamped, b"G28\n; note\n; drawplate-receipt: sha256:c\n");
        assert_eq!(append_drawplate_stamp(&restamped, "sha256:c"), restamped);

        // The receipt still names the same G-code when a comment follows the stamp.
        let p = U1GcodeVerifyPolicy::default();
        let receipt = |b: &[u8]| {
            compute_flight_check_receipt(
                b,
                &p,
                &verify_u1_gcode(std::str::from_utf8(b).unwrap(), &p),
            )
            .receipt_id
        };
        assert_eq!(receipt(&restamped), receipt(b"G28\n; note\n"));

        let old = supersede_drawplate_stamp(buried, "FAIL").unwrap();
        assert_eq!(stamps(&old), 0);
        assert!(String::from_utf8_lossy(&old).contains("; drawplate-unstamped: "));
        assert!(String::from_utf8_lossy(&old).contains("FAIL"));
        assert_eq!(strip_drawplate_stamp(&old).as_ref(), b"G28\n; note\n");
        assert_eq!(supersede_drawplate_stamp(&old, "FAIL"), None);
        assert_eq!(supersede_drawplate_stamp(b"G28\n", "FAIL"), None);
        assert_eq!(stamps(&append_drawplate_stamp(&old, "sha256:d")), 1);
        // A comment that only mentions a receipt is the owner's text.
        assert_eq!(
            strip_drawplate_stamp(b"G28 ; drawplate-receipt: x\n").as_ref(),
            b"G28 ; drawplate-receipt: x\n"
        );
    }

    /// A mark in front of a first-line receipt neither hides the receipt nor gets lost with it.
    #[test]
    fn a_byte_order_mark_does_not_hide_a_receipt() {
        let saved = "\u{feff}; drawplate-receipt: sha256:a\nG28\n".as_bytes();
        let plain = "\u{feff}G28\n".as_bytes();
        assert_eq!(stamped_receipt_id(saved), Some("sha256:a"));
        assert_eq!(strip_drawplate_stamp(saved).as_ref(), plain);
        assert!(supersede_drawplate_stamp(saved, "FAIL").is_some());
        assert_eq!(
            append_drawplate_stamp(saved, "sha256:b"),
            "\u{feff}G28\n; drawplate-receipt: sha256:b\n".as_bytes()
        );
        for input in [
            "\u{feff}",
            "\u{feff}G28",
            "\u{feff}G28\r\n",
            "\u{feff}\u{feff}\n",
        ] {
            let stamped = append_drawplate_stamp(input.as_bytes(), "sha256:a");
            assert_eq!(
                strip_drawplate_stamp(&stamped).as_ref(),
                input.as_bytes(),
                "{input:?}"
            );
        }
        // The claim is about the same bytes whether or not the receipt is there.
        let p = U1GcodeVerifyPolicy::default();
        let id = |bytes: &[u8]| {
            let report = verify_u1_gcode(std::str::from_utf8(bytes).unwrap(), &p);
            compute_flight_check_receipt(bytes, &p, &report).receipt_id
        };
        assert_eq!(id(saved), id(plain));
        // Further down, a mark is part of the owner's text.
        let inside = "G28\n\u{feff}; drawplate-receipt: x\n".as_bytes();
        assert_eq!(strip_drawplate_stamp(inside).as_ref(), inside);
    }

    #[test]
    fn policy_covers_mass_source_and_nozzle_bounds() {
        let p = preset_policy(U1ProfilePreset::U1Stock04);
        let base = canonical_policy_sha256(&p);
        let edits: [fn(&mut U1GcodeVerifyPolicy); 11] = [
            |p| p.heads[0].density_g_cm3 = 1.1,
            |p| p.heads[0].raw_diameter_mm = Some(0.405),
            |p| p.heads[0].raw_diameter_min_mm = Some(0.399),
            |p| p.heads[0].raw_diameter_max_mm = Some(0.401),
            |p| p.expected_heads = Some(vec![1]),
            |p| p.detected_from_headers = true,
            |p| p.policy_source = "headers".into(),
            |p| p.heads[3].qualified_flow_mm3_s -= 0.0001,
            |p| p.head_polymers[2] = "PVA".into(),
            |p| p.min_extrude_temp_c = 195.0,
            |p| p.max_nozzle_temp_c = 230.0,
        ];
        for edit in edits {
            let mut other = p.clone();
            edit(&mut other);
            assert_ne!(base, canonical_policy_sha256(&other));
        }
    }
}
