#![forbid(unsafe_code)]

//! End-to-end cryptographic Closed-Loop "Proof-of-Print" Auditor + Empirical Swap-Time Calibrator.
//!
//! Binds three real artifacts from a Snapmaker U1 print into one tamper-evident SHA-256 chain:
//!
//! 1. The sliced G-code (or `.gcode.3mf` plate) verified by Drawplate's physics engine
//! 2. The raw Moonraker JSONL telemetry log recorded during the live print
//! 3. Optional Peel Lab underside roughness / speck receipt JSON
//!
//! Also extracts actual pause-to-resume tool-swap intervals directly from live `active_extruder`
//! and `live_e_vel` transitions so users get calibrated U1 multi-head print time estimates
//! (empirical 11.3 s median on 0.6 mm hardened-steel U1 vs 5.0 s nominal slicer estimate).

use crate::gcode_verify::{RunFacts, U1GcodeVerifyPolicy, U1GcodeVerifyReport};
use crate::sha256::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const NOMINAL_SLICER_SWAP_S: f64 = 5.0;
pub const EMPIRICAL_U1_06MM_SWAP_S: f64 = 11.3;

/// A head counts as extruding above this speed, or when filament use rises while it stays active.
/// Same rule as `EXTRUDING_MM_S` and `rose` in cockpit/u1-telemetry.mjs, so a live swap time
/// and its replay start and stop on the same rows.
const EXTRUDING_MM_S: f64 = 0.05;
/// Longest gap between rows that still times a swap. The live stopwatch polls every second and
/// calls a gap over 2.5 s unclean. Saved logs can be sparser, so a replay accepts more.
const MAX_SWAP_ROW_GAP_S: f64 = 15.0;

/// Longest stretch of printing a finished log may skip. Recorders read every second or two.
const MAX_UNSEEN_PRINT_S: f64 = 120.0;
/// A finished job may log this much less filament than the file pushes out before it counts
/// as short: a tenth, and 100 mm on top so that priming on tiny jobs does not matter.
const FILAMENT_FLOOR: (f64, f64) = (0.9, 100.0);
/// The 100 mm above would accept no filament at all for a file under 111 mm. However small the
/// job, the log has to show this share of it.
const LEAST_FILAMENT: f64 = 0.5;
/// The most it may log above the file: a tenth, and 150 mm for each head the file prints with, for
/// priming and loading, which the printer counts and the file may not. One allowance for every job
/// let a small one-head print log three times its filament. No printer log has measured this yet.
const FILAMENT_CEILING: (f64, f64) = (1.1, 150.0);
/// Time is checked (printing time, a late start, holes) only for jobs the slicer expects to take at
/// least this long. A file with no slicer time gives nothing to measure them against.
const MIN_TIMED_JOB_S: f64 = 600.0;
/// How far a logged temperature setting may sit from the file's before it needs a second look.
/// People do tune these on the printer's screen.
const BED_TUNE_C: f64 = 10.0;
const NOZZLE_TUNE_C: f64 = 15.0;

/// What the telemetry recorder kept and dropped. `JSONL` alone cannot show a missing stretch.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "RawTelemetryCoverage", rename_all = "camelCase")]
pub struct TelemetryCoverage {
    pub captured_rows: Option<u64>,
    pub omitted_rows: Option<u64>,
    pub first_ts: Option<Value>,
    pub last_ts: Option<Value>,
    pub first_omitted_ts: Option<Value>,
    pub critical_alerts: Option<Vec<Value>>,
}

/// The form callers send. A recorder may write `firstOmittedTs`, `firstOmittedAt` or both, and
/// serde rejects two keys that share one field, so each spelling has its own.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawTelemetryCoverage {
    captured_rows: Option<u64>,
    omitted_rows: Option<u64>,
    first_ts: Option<Value>,
    last_ts: Option<Value>,
    #[serde(rename = "firstOmittedTs")]
    first_omitted_ts: Option<Value>,
    #[serde(rename = "firstOmittedAt")]
    first_omitted_at: Option<Value>,
    critical_alerts: Option<Vec<Value>>,
}

impl From<RawTelemetryCoverage> for TelemetryCoverage {
    fn from(raw: RawTelemetryCoverage) -> Self {
        Self {
            captured_rows: raw.captured_rows,
            omitted_rows: raw.omitted_rows,
            first_ts: raw.first_ts,
            last_ts: raw.last_ts,
            first_omitted_ts: raw.first_omitted_ts.or(raw.first_omitted_at),
            critical_alerts: raw.critical_alerts,
        }
    }
}

fn alert_text(alert: &Value) -> String {
    if let Some(text) = alert.as_str() {
        return text.trim().to_owned();
    }
    let parts: Vec<&str> = ["code", "action", "detail"]
        .iter()
        .filter_map(|k| alert[*k].as_str())
        .collect();
    if parts.is_empty() {
        alert.to_string()
    } else {
        parts.join(" ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredToolSwap {
    pub layer: u32,
    pub from_head: String,
    pub to_head: String,
    pub pause_to_resume_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapCalibrationSummary {
    pub measured_swaps: usize,
    pub min_swap_s: Option<f64>,
    pub median_swap_s: Option<f64>,
    pub max_swap_s: Option<f64>,
    pub nominal_slicer_swap_s: f64,
    pub calibrated_u1_swap_s: f64,
    pub predicted_slicer_swap_overhead_s: f64,
    pub calibrated_swap_overhead_s: f64,
    pub delta_seconds_per_100_swaps: f64,
    pub events: Vec<MeasuredToolSwap>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryRunSummary {
    pub row_count: usize,
    #[serde(default)]
    pub printing_rows: usize,
    pub filename: Option<String>,
    pub final_state: String,
    pub max_layer_reached: u32,
    pub total_layers_reported: u32,
    pub completion_pct: f64,
    pub print_duration_s: f64,
    pub total_duration_s: f64,
    pub filament_used_mm: f64,
    pub max_bed_temp_c: f64,
    pub min_bed_temp_printing_c: Option<f64>,
    pub error_count: u64,
    pub retry_count: u64,
    pub exception_rows: usize,
    #[serde(default)]
    pub hardware_counters_observed: bool,
    #[serde(default)]
    pub hardware_counter_heads: [bool; 4],
    #[serde(default)]
    pub head_error_deltas: [i64; 4],
    #[serde(default)]
    pub head_retry_deltas: [i64; 4],
    #[serde(default)]
    pub head_switch_deltas: [i64; 4],
    #[serde(default)]
    pub historical_error_baseline: u64,
    #[serde(default)]
    pub registration_drift_mm: Option<f64>,
    #[serde(default)]
    pub latched_critical_alerts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcodeRunSummary {
    pub verdict: String,
    pub passed: bool,
    pub layer_count: usize,
    pub toolchange_count: usize,
    pub total_estimated_grams: f64,
    pub effective_max_bed_temp_c: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeelEvidenceSummary {
    pub verdict: Option<String>,
    pub roughness_ratio: Option<f64>,
    pub orange_specks: Option<u64>,
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The print the receipt says it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunAuditCheck {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedLoopRunAudit {
    pub schema: String,
    pub verdict: String,
    pub passed: bool,
    pub gcode_sha256: String,
    pub telemetry_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peel_receipt_sha256: Option<String>,
    pub chain_sha256: String,
    pub gcode: GcodeRunSummary,
    pub telemetry: TelemetryRunSummary,
    pub swap_calibration: SwapCalibrationSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peel_evidence: Option<PeelEvidenceSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<TelemetryCoverage>,
    pub checks: Vec<RunAuditCheck>,
    pub findings: Vec<String>,
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn parse_peel_receipt(raw: &str) -> Result<PeelEvidenceSummary, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid Peel Lab receipt JSON: {e}"))?;
    let verdict = val
        .get("verdict")
        .or_else(|| val.get("label"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let derived_ratio = match (
        val.pointer("/peel/a/relief").and_then(Value::as_f64),
        val.pointer("/peel/b/relief").and_then(Value::as_f64),
    ) {
        (Some(a), Some(b)) if a >= 0.0 && b > 1e-6 => Some(r2(a / b)),
        _ => None,
    };
    let roughness_ratio = val
        .get("roughnessRatio")
        .or_else(|| val.get("roughness_ratio"))
        .or_else(|| val.get("ratio"))
        .or_else(|| val.pointer("/metrics/roughnessRatio"))
        .and_then(Value::as_f64)
        .filter(|r| *r >= 0.0)
        .or(derived_ratio)
        .filter(|r| r.is_finite());
    if roughness_ratio.is_none()
        && !verdict
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("PASS") || v.eq_ignore_ascii_case("FAIL"))
    {
        return Err("Peel Lab receipt lacks a measured roughness ratio or a valid verdict.".into());
    }
    let orange_specks = val
        .get("orangeSpecks")
        .or_else(|| val.get("specks"))
        .or_else(|| val.pointer("/metrics/orangeSpecks"))
        .or_else(|| val.pointer("/peel/residue/specks"))
        .and_then(Value::as_u64);
    let summary = val
        .get("summary")
        .or_else(|| val.get("headline"))
        .or_else(|| val.pointer("/peel/summary"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let origin = val
        .pointer("/peel/origin")
        .or_else(|| val.get("origin"))
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_owned);
    let photo_digest = [
        "/photoSha256",
        "/peel/photoSha256",
        "/photo/sha256",
        "/peel/photo/sha256",
    ]
    .iter()
    .filter_map(|path| val.pointer(path)?.as_str())
    .any(|digest| {
        let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
        hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit())
    });
    let lab = val["schema"] == "drawplate.print-receipt/v1"
        && origin.as_deref() == Some("photo")
        && derived_ratio.is_some()
        && derived_ratio == roughness_ratio;
    if origin.as_deref() != Some("simulated")
        && (!photo_digest && !lab || origin.as_deref().is_some_and(|source| source != "photo"))
    {
        return Err("Peel Lab needs a physical photo digest or a photo receipt with both relief measurements.".into());
    }
    let file_name = [
        "/binding/fileName",
        "/fileName",
        "/filename",
        "/peel/fileName",
    ]
    .iter()
    .find_map(|path| val.pointer(path)?.as_str())
    .map(str::trim)
    .filter(|name| !name.is_empty())
    .map(str::to_owned);
    Ok(PeelEvidenceSummary {
        verdict,
        roughness_ratio,
        orange_specks,
        summary,
        origin,
        file_name,
    })
}

// Keep printer uptime and wall time separate. Both aliases of each clock must advance.
fn clock_value(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|t| t.is_finite())
}

fn normalize_row(mut row: Value) -> Result<Value, String> {
    if !row.is_object() {
        return Err("Expected a telemetry object.".into());
    }
    if !row["status"].is_object() {
        return Ok(row);
    }
    let status = row["status"].take();
    let stats = &status["print_stats"];
    for key in [
        "state",
        "filename",
        "print_duration",
        "total_duration",
        "filament_used",
    ] {
        row[key] = stats[key].clone();
    }
    row["layer"] = stats["info"]["current_layer"].clone();
    row["total_layer"] = stats["info"]["total_layer"].clone();
    row["active_extruder"] = status["toolhead"]["extruder"].clone();
    row["live_e_vel"] = status["motion_report"]["live_extruder_velocity"].clone();
    row["bed"] = status["heater_bed"].clone();
    for (i, key) in ["extruder", "extruder1", "extruder2", "extruder3"]
        .iter()
        .enumerate()
    {
        row[format!("e{i}")] = status[*key].clone();
    }
    if let Some(progress) = status["virtual_sdcard"]["progress"]
        .as_f64()
        .or_else(|| status["display_status"]["progress"].as_f64())
    {
        row["progressPct"] = (progress * 100.0).into();
    }
    row["file_size"] = status["virtual_sdcard"]["file_size"].clone();
    // A detach can appear in print_stats even when the manager queue is empty.
    let mut exceptions = Vec::new();
    for source in [
        &stats["exception"],
        &status["exception_manager"]["exceptions"],
        &row["exception"],
    ] {
        match source {
            Value::Array(entries) => exceptions.extend_from_slice(entries),
            entry if has_exception(entry) => exceptions.push(entry.clone()),
            _ => {}
        }
    }
    row["exception"] = Value::Array(exceptions);
    let offset = |key: &str| -> Option<f64> {
        let driver = &status[key];
        Some(
            driver["phase_offset_position"].as_f64()?
                - driver["mcu_phase_offset"].as_f64()? / 320.0,
        )
    };
    if let (Some(a), Some(b)) = (offset("tmc2240 stepper_x"), offset("tmc2240 stepper_y")) {
        row["corexyOrigin"] = serde_json::json!({"x": (a+b)/2.0, "y": (a-b)/2.0});
    }
    Ok(row)
}

fn has_exception(value: &Value) -> bool {
    match value {
        Value::Array(entries) => !entries.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        Value::String(s) => !s.is_empty(),
        Value::Null | Value::Bool(false) => false,
        _ => true,
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default().trim()
}

fn is_printer_relative_path(path: &str) -> bool {
    // The caller's filesystem may differ from the one hosting this audit (including WASM).
    let drive_root =
        matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
    path.contains(['/', '\\']) && !path.starts_with('/') && !path.starts_with(r"\\") && !drive_root
}

fn relative_job_path(path: &str) -> String {
    path.trim()
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn extract_ts(v: &Value) -> Option<f64> {
    ["eventTime", "eventtime", "wallTs", "ts"]
        .iter()
        .find_map(|k| clock_value(&v[*k]))
}

#[derive(Default, Clone, Copy)]
struct Counter {
    first: Option<u64>,
    last: Option<u64>,
    reset: bool,
}

impl Counter {
    fn observe(&mut self, value: Option<u64>) {
        if let Some(n) = value {
            self.first.get_or_insert(n);
            self.reset |= self.last.is_some_and(|previous| n < previous);
            self.last = Some(n);
        }
    }

    fn delta(self) -> i64 {
        let diff = i128::from(self.last.unwrap_or(0)) - i128::from(self.first.unwrap_or(0));
        diff.clamp(i64::MIN.into(), i64::MAX.into()) as i64
    }
}

#[derive(Default, Clone, Copy)]
struct HeadCounters {
    errors: Counter,
    retries: Counter,
    switches: Counter,
    baseline_row: Option<usize>,
    end_row: Option<usize>,
}

impl HeadCounters {
    fn observe(&mut self, head: &Value, row: usize, baseline: bool) {
        let errors = head["error_count"].as_u64();
        let retries = head["retry_count"].as_u64();
        self.errors.observe(errors);
        self.retries.observe(retries);
        self.switches.observe(head["switch_count"].as_u64());
        if errors.is_some() && retries.is_some() {
            if baseline {
                self.baseline_row.get_or_insert(row);
            }
            self.end_row = Some(row);
        }
    }

    fn covered(self, last_row: usize) -> bool {
        self.baseline_row.is_some_and(|start| start < last_row) && self.end_row == Some(last_row)
    }
}

#[derive(Default)]
struct Registration {
    origin: Option<(f64, f64)>,
    peak: Option<f64>,
    alerts: Vec<String>,
}

impl Registration {
    fn observe(&mut self, row: &Value) {
        let alert = &row["registrationAlert"];
        let code = alert["code"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let action = alert["action"].as_str().unwrap_or_default();
        if action == "CANCEL_DO_NOT_RESUME" || code.contains("DRIFT") || code.contains("DETACH") {
            let detail = alert["detail"].as_str().unwrap_or_default();
            let message = format!("{code} {action} {detail}").trim().to_owned();
            if !self.alerts.contains(&message) {
                self.alerts.push(message);
            }
        }
        let xy = &row["corexyOrigin"];
        // Homing moves the origin before the print starts, so the baseline is the first printing
        // row on layer 1 or later. Files without layer info use the first extrusion instead.
        // cockpit/sentinel.mjs follows the same rule.
        let layers = row["totalLayers"]
            .as_f64()
            .or_else(|| row["total_layer"].as_f64());
        let filament = row["filamentUsed"]
            .as_f64()
            .or_else(|| row["filament_used"].as_f64());
        let on_part = row["layer"].as_f64().is_some_and(|layer| layer >= 1.0)
            || (layers.unwrap_or(0.0) <= 0.0 && filament.unwrap_or(0.0) > 0.0);
        let radial = xy["x"].as_f64().zip(xy["y"].as_f64()).and_then(|(x, y)| {
            if let Some((x0, y0)) = self.origin {
                return Some((x - x0).hypot(y - y0));
            }
            if row["state"] == "printing" && on_part {
                self.origin = Some((x, y));
            }
            None
        });
        for drift in [
            radial,
            row["corexyDriftMm"].as_f64(),
            alert["driftMm"].as_f64(),
        ]
        .into_iter()
        .flatten()
        {
            self.peak = Some(self.peak.unwrap_or_default().max(drift.abs()));
        }
    }
}

fn active_head(row: &Value) -> Option<String> {
    row["active_extruder"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            row["head"]
                .as_u64()
                .filter(|h| (1..=4).contains(h))
                .map(|h| format!("extruder{}", h - 1))
        })
}

/// Shows that every row belongs to one print, in the order it happened.
#[derive(Default)]
struct Continuity {
    files: Vec<String>,
    /// Sizes the printer reported for the job file.
    sizes: Vec<u64>,
    clocks: [Option<f64>; 2],
    rewind: Option<(usize, f64)>,
    /// The first sign that a second print starts in the middle of the record.
    restart: Option<String>,
    ended: Option<String>,
    duration: Option<f64>,
    progress: Option<f64>,
    layer: Option<f64>,
    head: Option<String>,
    head_changes: usize,
}

impl Continuity {
    fn observe(&mut self, row: &Value, number: usize) {
        let name = relative_job_path(row["filename"].as_str().unwrap_or_default());
        if !name.is_empty() && !self.files.contains(&name) {
            self.files.push(name);
        }
        for (last, keys) in self
            .clocks
            .iter_mut()
            .zip([["eventTime", "eventtime"], ["wallTs", "ts"]])
        {
            let mut next = *last;
            for time in keys.iter().filter_map(|k| clock_value(&row[*k])) {
                if let Some(prev) = *last
                    && time < prev
                {
                    self.rewind.get_or_insert((number, prev - time));
                }
                next = Some(next.unwrap_or(time).max(time));
            }
            *last = next;
        }
        if let Some(size) = ["file_size", "fileSize"]
            .iter()
            .find_map(|k| row[*k].as_u64())
            && size > 0
            && !self.sizes.contains(&size)
        {
            self.sizes.push(size);
        }
        self.observe_attempt(row, number);
        if row["state"] == "printing"
            && row["layer"].as_u64() != Some(0)
            && let Some(head) = active_head(row)
        {
            self.head_changes += usize::from(self.head.as_ref().is_some_and(|last| *last != head));
            self.head = Some(head);
        }
    }

    /// Nothing that counts up during one print may go back down.
    fn observe_attempt(&mut self, row: &Value, number: usize) {
        let state = row["state"].as_str().unwrap_or_default();
        if matches!(state, "complete" | "cancelled" | "error") {
            self.ended = Some(state.to_owned());
        } else if matches!(state, "printing" | "paused")
            && let Some(end) = self.ended.take()
        {
            self.restart.get_or_insert(format!(
                "The print was '{end}' and is '{state}' again at telemetry row {number}"
            ));
        }
        let duration = row["print_duration"]
            .as_f64()
            .or_else(|| row["printS"].as_f64());
        for (last, value, slack, what) in [
            (&mut self.duration, duration, 0.01, "Print time"),
            (
                &mut self.progress,
                row["progressPct"].as_f64(),
                1.0,
                "Progress",
            ),
            (
                &mut self.layer,
                row["layer"].as_f64(),
                0.0,
                "The layer number",
            ),
        ] {
            let Some(value) = value else { continue };
            if let Some(prev) = *last
                && value < prev - slack
            {
                self.restart.get_or_insert(format!(
                    "{what} drops from {} to {} at telemetry row {number}",
                    r2(prev),
                    r2(value)
                ));
            }
            *last = Some(value);
        }
    }

    /// What breaks continuity, or `None` for one uninterrupted record.
    fn problem(&self) -> Option<String> {
        let mut problems = Vec::new();
        if self.files.len() > 1 {
            problems.push(format!(
                "Telemetry mixes {} different files ({}). Audit one print at a time.",
                self.files.len(),
                self.files.join(", ")
            ));
        }
        if let Some((number, seconds)) = self.rewind {
            problems.push(format!(
                "Printer time jumps back {seconds:.1} s at telemetry row {number}, so the rows are not one continuous print."
            ));
        }
        if let Some(sign) = &self.restart {
            problems.push(format!(
                "{sign}, so the record holds more than one print attempt."
            ));
        }
        (!problems.is_empty()).then(|| problems.join(" "))
    }
}

const SIMULATED_PEEL: &str = "Peel Lab receipt is simulated. A physical print photo is required.";

/// What a print log shows about the job itself, to hold against the file.
#[derive(Default)]
struct JobEvidence {
    /// Heads seen putting plastic down while the part was printing, repeats folded. A head that is
    /// only picked up does not count: the printer's own end steps can do that.
    heads: Vec<u8>,
    /// Head and filament total on the row before.
    last: Option<(u8, f64)>,
    print_s: Option<f64>,
    /// Print time already gone on the first printing row.
    started_at_s: f64,
    /// The longest stretch of print time with no row.
    longest_gap_s: f64,
    bed_target_c: f64,
    nozzle_target_c: [f64; 4],
    /// The job has one layer, so its rows cannot be told from the printer's end steps.
    one_layer: bool,
}

impl JobEvidence {
    fn observe(&mut self, row: &Value) {
        let printing = row["state"] == "printing";
        if let Some(now) = row["print_duration"]
            .as_f64()
            .or_else(|| row["printS"].as_f64())
        {
            match self.print_s {
                Some(before) => {
                    self.longest_gap_s = self.longest_gap_s.max(now - before);
                    self.print_s = Some(now);
                }
                None if printing => {
                    self.started_at_s = now;
                    self.print_s = Some(now);
                }
                None => {}
            }
        }
        if !printing || !row["layer"].as_u64().is_some_and(|layer| layer >= 1) {
            return;
        }
        self.bed_target_c = self
            .bed_target_c
            .max(row["bed"]["target"].as_f64().unwrap_or(0.0));
        // The printer's end steps run on the last layer while it still says "printing". They can
        // pick up, heat and feed any head, so head order and nozzle settings stop before it. A job
        // with one layer has nothing before it, so there the last layer is read as well.
        let total = row["total_layer"]
            .as_u64()
            .or_else(|| row["totalLayers"].as_u64())
            .unwrap_or(0);
        let layer = row["layer"].as_u64().unwrap_or(0);
        if total > 0 && (layer > total || (layer == total && total > 1)) {
            return;
        }
        self.one_layer |= total == 1;
        let Some(head) = active_head(row).as_deref().and_then(head_index) else {
            return;
        };
        let filament = row["filament_used"]
            .as_f64()
            .or_else(|| row["filamentUsed"].as_f64())
            .unwrap_or(0.0);
        let speed = row["live_e_vel"]
            .as_f64()
            .or_else(|| row["extruderVelocity"].as_f64())
            .unwrap_or(0.0);
        let rose = self
            .last
            .is_some_and(|(before, used)| before == head && filament > used);
        self.last = Some((head, filament));
        let pushes = speed > EXTRUDING_MM_S || rose;
        if pushes && self.heads.last() != Some(&head) {
            self.heads.push(head);
        }
        let target = row[format!("e{head}")]["target"].as_f64().unwrap_or(0.0);
        let seen = &mut self.nozzle_target_c[usize::from(head)];
        // On a one-layer job the first setting it printed with counts, not what came at the end.
        if !self.one_layer {
            *seen = seen.max(target);
        } else if pushes && *seen <= 0.0 {
            *seen = target;
        }
    }

    /// The heads as the file should have them. End steps come after everything the file prints, so
    /// on a one-layer job what follows the whole plan is theirs.
    fn printed_heads(&self, plan: &[u8]) -> &[u8] {
        if self.one_layer && !plan.is_empty() && self.heads.starts_with(plan) {
            &self.heads[..plan.len()]
        } else {
            &self.heads
        }
    }
}

fn head_index(name: &str) -> Option<u8> {
    match name {
        "extruder" => Some(0),
        "extruder1" => Some(1),
        "extruder2" => Some(2),
        "extruder3" => Some(3),
        _ => None,
    }
}

/// True when `seen` appears in `plan` in the same order. A log may miss heads, never add them.
fn follows(seen: &[u8], plan: &[u8]) -> bool {
    let mut plan = plan.iter();
    seen.iter().all(|head| plan.any(|step| step == head))
}

/// Head numbers under which the log would follow the file, as (file, printer) pairs that differ.
/// The printer's screen can send a file's head to another physical head. A map that lines the two
/// up from their first head is the likeliest one, so it wins.
fn renumbering(seen: &[u8], plan: &[u8]) -> Option<Vec<(u8, u8)>> {
    let renamed = |map: [u8; 4]| {
        seen.iter()
            .map(|&head| map[usize::from(head)])
            .collect::<Vec<u8>>()
    };
    let map = (0..256u32)
        .map(|code| -> [u8; 4] { std::array::from_fn(|i| (code >> (2 * i) & 3) as u8) })
        .filter(|map| {
            map.iter().fold(0u8, |bits, &head| bits | 1 << head) == 0b1111
                && follows(&renamed(*map), plan)
        })
        .min_by_key(|map| renamed(*map).first() != plan.first())?;
    let mut pairs: Vec<(u8, u8)> = seen
        .iter()
        .zip(renamed(map))
        .filter(|&(&a, b)| a != b)
        .map(|(&a, b)| (b, a))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    Some(pairs)
}

/// The slicer's own time for the whole job, from a line such as
/// `; estimated printing time (normal mode) = 1h 27m 23s`.
fn slicer_time_s(gcode: &str) -> Option<f64> {
    gcode.lines().find_map(|line| {
        let line = line.trim_start().strip_prefix(';')?.trim_start();
        let time = line
            .strip_prefix("estimated printing time (normal mode) =")
            .or_else(|| {
                line.split_once("total estimated time:")
                    .map(|(_, rest)| rest)
            })?;
        time.split_whitespace().try_fold(0.0, |total, part| {
            let (number, unit) = part.split_at_checked(part.len().checked_sub(1)?)?;
            let scale = match unit {
                "d" => 86_400.0,
                "h" => 3_600.0,
                "m" => 60.0,
                "s" => 1.0,
                _ => return None,
            };
            Some(total + number.parse::<f64>().ok()? * scale)
        })
    })
}

fn least_filament_mm(file_mm: f64) -> f64 {
    (file_mm * FILAMENT_FLOOR.0 - FILAMENT_FLOOR.1).max(file_mm * LEAST_FILAMENT)
}

fn most_filament_mm(file_mm: f64, heads: usize) -> f64 {
    file_mm * FILAMENT_CEILING.0 + FILAMENT_CEILING.1 * heads as f64
}

fn clock_text(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else if minutes > 0 {
        format!("{minutes} min")
    } else {
        format!("{} s", seconds.round())
    }
}

/// Where the log does not match the file. `wrong` is a different print. `unproven` is a record
/// that does not show enough of this one.
#[derive(Default)]
struct Mismatches {
    wrong: Vec<String>,
    unproven: Vec<String>,
}

fn compare_job(
    gcode: &str,
    report: &U1GcodeVerifyReport,
    facts: &RunFacts,
    telemetry: &TelemetryRunSummary,
    job: &JobEvidence,
    head_changes: usize,
) -> Mismatches {
    let mut out = Mismatches::default();
    let heads = job.printed_heads(&facts.head_order);
    if !follows(heads, &facts.head_order) {
        match renumbering(heads, &facts.head_order) {
            Some(pairs) => {
                let pairs: Vec<String> = pairs
                    .iter()
                    .map(|(file, printer)| {
                        format!(
                            "the file's Head {} on the printer's Head {}",
                            file + 1,
                            printer + 1
                        )
                    })
                    .collect();
                out.unproven.push(format!(
                    "The log's head order fits the file only with the heads renumbered ({}). Check the head mapping used for this print.",
                    pairs.join(", ")
                ));
            }
            // With one layer the printer's own steps may be mixed in, so this proves nothing.
            None if job.one_layer => out.unproven.push(
                "The log picks up heads in an order the file never does, on a job with one layer."
                    .into(),
            ),
            None => out
                .wrong
                .push("The log picks up heads in an order the file never does.".into()),
        }
    } else {
        for (head, &logged) in job.nozzle_target_c.iter().enumerate() {
            let planned = report.heads[head].max_temp_target_c;
            if report.heads[head].used
                && logged > 0.0
                && planned > 0.0
                && (logged - planned).abs() > NOZZLE_TUNE_C
            {
                out.unproven.push(format!(
                    "Head {} was set to {logged:.0} C in the log, but the file sets {planned:.0} C.",
                    head + 1
                ));
            }
        }
    }
    let planned_bed = facts.peak_bed_target_c;
    if job.bed_target_c > 0.0
        && planned_bed > 0.0
        && (job.bed_target_c - planned_bed).abs() > BED_TUNE_C
    {
        out.unproven.push(format!(
            "The bed was set to {:.0} C in the log, but the file sets {planned_bed:.0} C.",
            job.bed_target_c
        ));
    }
    // A print that is still running is allowed to be short of the file.
    if telemetry.final_state != "complete" {
        return out;
    }

    let planned = report.toolchange_count;
    let counted: i64 = telemetry.head_switch_deltas.iter().map(|&d| d.max(0)).sum();
    let seen = head_changes.max(usize::try_from(counted).unwrap_or(0));
    if planned > 0 && seen == 0 {
        out.unproven.push(format!(
            "The file plans {planned} tool changes, but the telemetry shows none."
        ));
    } else if seen < planned {
        out.unproven.push(format!(
            "The file plans {planned} head changes, but the log shows only {seen}."
        ));
    }

    let file_mm = report.heads.iter().map(|h| h.deposited_mm3).sum::<f64>()
        / (std::f64::consts::PI * 0.875 * 0.875);
    let logged_mm = telemetry.filament_used_mm;
    let used = report.heads.iter().filter(|h| h.used).count();
    if logged_mm < least_filament_mm(file_mm) || logged_mm > most_filament_mm(file_mm, used) {
        out.unproven.push(format!(
            "The log shows {logged_mm:.0} mm of filament, but the file uses {file_mm:.0} mm."
        ));
    }

    if let Some(slicer) = slicer_time_s(gcode).filter(|&s| s >= MIN_TIMED_JOB_S) {
        if telemetry.print_duration_s < slicer * 0.5 {
            out.unproven.push(format!(
                "The log shows {} of printing, but the slicer expected {}.",
                clock_text(telemetry.print_duration_s),
                clock_text(slicer)
            ));
        }
        if job.started_at_s > MAX_UNSEEN_PRINT_S {
            out.unproven.push(format!(
                "The log starts {} into the print.",
                clock_text(job.started_at_s)
            ));
        }
        if job.longest_gap_s > MAX_UNSEEN_PRINT_S {
            out.unproven.push(format!(
                "The log skips {} of printing in one place.",
                clock_text(job.longest_gap_s)
            ));
        }
    }
    out
}

/// Check that peel evidence is a real measurement, not a bare verdict or an unnamed source.
fn peel_measurement_problem(peel: &PeelEvidenceSummary) -> Option<&'static str> {
    let origin = peel.origin.as_deref();
    if origin.is_some_and(|o| o.eq_ignore_ascii_case("simulated")) {
        return Some(SIMULATED_PEEL);
    }
    if origin.is_some_and(|o| o.is_empty() || o.eq_ignore_ascii_case("unknown")) {
        return Some(
            "Peel Lab receipt does not say where its photo came from. A physical print photo is required.",
        );
    }
    (peel.roughness_ratio.is_none() && peel.orange_specks.is_none()).then_some(
        "Peel Lab receipt has a verdict but no measurement. It needs a roughness ratio or a speck count.",
    )
}

fn parse_telemetry_jsonl(
    telemetry_text: &str,
    measure_swaps: bool,
) -> Result<
    (
        TelemetryRunSummary,
        Vec<MeasuredToolSwap>,
        bool,
        Continuity,
        JobEvidence,
    ),
    String,
> {
    let mut row_count = 0usize;
    let mut printing_rows = 0usize;
    let mut filename: Option<String> = None;
    let mut final_state = "unknown".to_owned();
    let mut max_layer_reached = 0u32;
    let mut total_layers_reported = 0u32;
    let mut print_duration_s = 0.0f64;
    let mut total_duration_s = 0.0f64;
    let mut filament_used_mm = 0.0f64;
    let mut max_bed_temp_c = 0.0f64;
    let mut min_bed_temp_printing_c: Option<f64> = None;
    let mut counters = [HeadCounters::default(); 4];
    let mut last_sample = 0;
    let mut registration = Registration::default();
    let mut continuity = Continuity::default();
    let mut job = JobEvidence::default();
    let mut exception_rows = 0usize;
    let mut progress = None;

    let mut prev_ts = None;
    let mut prev_extruder: Option<String> = None;
    let mut prev_filament = None;
    let mut last_moving_ts: Option<f64> = None;
    let mut pending_swap: Option<(u32, String, String, f64)> = None;
    let mut swaps: Vec<MeasuredToolSwap> = Vec::new();

    for line in telemetry_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("Malformed JSONL telemetry row {}: {e}", row_count + 1))?;
        row_count += 1;

        let v = normalize_row(v)?;
        continuity.observe(&v, row_count);
        job.observe(&v);
        if has_exception(&v["exception_manager"]["exceptions"]) || has_exception(&v["exception"]) {
            exception_rows += 1;
        }
        registration.observe(&v);
        // Skip Flight Recorder event-only sidecar rows (e.g. still-skipped / still-failed).
        if v.get("state").is_none() && v.get("event").is_some() {
            continue;
        }

        last_sample = row_count;
        if let Some(pct) = v["progressPct"].as_f64() {
            progress = Some(pct);
        }
        for (idx, key) in ["e0", "e1", "e2", "e3"].into_iter().enumerate() {
            counters[idx].observe(&v[key], row_count, printing_rows == 0);
        }
        if let Some(f) = v.get("filename").and_then(Value::as_str)
            && !f.is_empty()
        {
            filename = Some(f.to_owned());
        }
        let state = v.get("state").and_then(Value::as_str).unwrap_or("unknown");
        let prev_printing = final_state == "printing";
        final_state = state.to_owned();
        if state == "printing" {
            printing_rows += 1;
        }

        let layer = v.get("layer").and_then(Value::as_u64).unwrap_or(0) as u32;
        let tot_layer = v
            .get("total_layer")
            .or_else(|| v.get("totalLayers"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        if layer > max_layer_reached {
            max_layer_reached = layer;
        }
        if tot_layer > total_layers_reported {
            total_layers_reported = tot_layer;
        }
        if let Some(d) = v
            .get("print_duration")
            .or_else(|| v.get("printS"))
            .and_then(Value::as_f64)
        {
            print_duration_s = print_duration_s.max(d);
        }
        if let Some(d) = v
            .get("total_duration")
            .or_else(|| v.get("printS"))
            .and_then(Value::as_f64)
        {
            total_duration_s = total_duration_s.max(d);
        }
        if let Some(f) = v
            .get("filament_used")
            .or_else(|| v.get("filamentUsed"))
            .and_then(Value::as_f64)
        {
            filament_used_mm = filament_used_mm.max(f);
        }
        if let Some(bt) = v
            .pointer("/bed/temperature")
            .or_else(|| v.get("bedC"))
            .and_then(Value::as_f64)
        {
            if bt > max_bed_temp_c {
                max_bed_temp_c = bt;
            }
            if state == "printing" && layer >= 1 && bt > 10.0 {
                min_bed_temp_printing_c = Some(match min_bed_temp_printing_c {
                    Some(prev) => prev.min(bt),
                    None => bt,
                });
            }
        }

        if !measure_swaps {
            continue;
        }
        // Only time uninterrupted printing. Discard the motion baseline too, so a
        // head change on the first sample after a pause cannot start a stale swap.
        let ts = extract_ts(&v);
        let continuous = prev_printing
            && state == "printing"
            && ts
                .zip(prev_ts)
                .is_some_and(|(cur, prev)| (0.0..=MAX_SWAP_ROW_GAP_S).contains(&(cur - prev)));
        prev_ts = ts;
        if !continuous {
            pending_swap = None;
            last_moving_ts = None;
            prev_extruder = None;
        }
        let active_ext = active_head(&v);
        let filament = v["filament_used"]
            .as_f64()
            .or_else(|| v["filamentUsed"].as_f64());
        // A rise across a head change may still belong to the old head.
        let rose = active_ext.is_some()
            && active_ext == prev_extruder
            && filament
                .zip(prev_filament)
                .is_some_and(|(now, before)| now > before);
        prev_filament = filament;
        let live_e_vel = v
            .get("live_e_vel")
            .or_else(|| v.get("extruderVelocity"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let moving = state == "printing" && layer >= 1 && (live_e_vel > EXTRUDING_MM_S || rose);

        if let (Some(cur_ext), Some(cur_ts)) = (active_ext, ts) {
            if let Some(ref prev) = prev_extruder
                && prev != &cur_ext
                && state == "printing"
                && layer >= 1
                && let Some(start_ts) = last_moving_ts
            {
                pending_swap = Some((layer, prev.clone(), cur_ext.clone(), start_ts));
            }
            if let Some((sw_layer, ref from_h, ref to_h, start_ts)) = pending_swap
                && &cur_ext == to_h
                && moving
            {
                let dt = cur_ts - start_ts;
                if (1.0..=180.0).contains(&dt) {
                    swaps.push(MeasuredToolSwap {
                        layer: sw_layer,
                        from_head: from_h.clone(),
                        to_head: to_h.clone(),
                        pause_to_resume_s: r1(dt),
                    });
                }
                pending_swap = None;
            }
            if moving {
                last_moving_ts = Some(cur_ts);
            }
            prev_extruder = Some(cur_ext);
        }
    }

    if row_count == 0 {
        return Err("Telemetry JSONL contains zero rows.".to_owned());
    }

    let completion_pct = if let Some(pct) = progress {
        r1(pct.clamp(0.0, 100.0))
    } else if total_layers_reported > 0 {
        r1((f64::from(max_layer_reached) / f64::from(total_layers_reported) * 100.0).min(100.0))
    } else if final_state == "complete" {
        100.0
    } else {
        0.0
    };

    let hardware_counter_heads = counters.map(|h| h.covered(last_sample));
    let head_error_deltas = counters.map(|h| h.errors.delta());
    let head_retry_deltas = counters.map(|h| h.retries.delta());
    let positive_total = |deltas: [i64; 4]| {
        deltas
            .into_iter()
            .map(|d| d.max(0) as u64)
            .fold(0, u64::saturating_add)
    };
    let reset = counters.iter().any(|h| h.errors.reset || h.retries.reset);
    Ok((
        TelemetryRunSummary {
            row_count,
            printing_rows,
            filename,
            final_state,
            max_layer_reached,
            total_layers_reported,
            completion_pct,
            print_duration_s: r1(print_duration_s),
            total_duration_s: r1(total_duration_s),
            filament_used_mm: r1(filament_used_mm),
            max_bed_temp_c: r1(max_bed_temp_c),
            min_bed_temp_printing_c: min_bed_temp_printing_c.map(r1),
            error_count: positive_total(head_error_deltas),
            retry_count: positive_total(head_retry_deltas),
            head_error_deltas,
            head_retry_deltas,
            head_switch_deltas: counters.map(|h| h.switches.delta()),
            historical_error_baseline: counters
                .iter()
                .filter_map(|h| h.errors.first)
                .fold(0, u64::saturating_add),
            registration_drift_mm: registration.peak,
            latched_critical_alerts: registration.alerts,
            exception_rows,
            hardware_counters_observed: hardware_counter_heads.contains(&true),
            hardware_counter_heads,
        },
        swaps,
        reset,
        continuity,
        job,
    ))
}

/// Audit a completed (or in-progress) Snapmaker U1 print by binding sliced G-code,
/// live Moonraker JSONL telemetry, and optional Peel Lab receipt into a single
/// tamper-evident SHA-256 chain.
pub fn audit_closed_loop_run(
    gcode_bytes: &[u8],
    policy: &U1GcodeVerifyPolicy,
    telemetry_bytes: &[u8],
    peel_receipt_bytes: Option<&[u8]>,
) -> Result<ClosedLoopRunAudit, String> {
    let expected = std::str::from_utf8(gcode_bytes).ok().and_then(|code| {
        code.lines()
            .filter_map(|line| line.trim_start().strip_prefix(';')?.split_once('='))
            .find_map(|(key, value)| {
                key.trim()
                    .eq_ignore_ascii_case("filename")
                    .then_some(value.trim())
            })
    });
    audit_named_run(
        gcode_bytes,
        policy,
        telemetry_bytes,
        peel_receipt_bytes,
        expected,
    )
}

/// A filename match checks job consistency. It cannot establish byte identity on the printer.
pub fn audit_named_run(
    gcode_bytes: &[u8],
    policy: &U1GcodeVerifyPolicy,
    telemetry_bytes: &[u8],
    peel_receipt_bytes: Option<&[u8]>,
    expected_filename: Option<&str>,
) -> Result<ClosedLoopRunAudit, String> {
    audit_covered_run(
        gcode_bytes,
        policy,
        telemetry_bytes,
        peel_receipt_bytes,
        expected_filename,
        None,
        None,
    )
}

/// [`audit_named_run`] for telemetry whose recorder also reports what it left out.
/// `container_bytes` is the size of the `.gcode.3mf` the G-code came from, because the printer
/// reports the size of the file it was sent and not of the plate inside it.
pub fn audit_covered_run(
    gcode_bytes: &[u8],
    policy: &U1GcodeVerifyPolicy,
    telemetry_bytes: &[u8],
    peel_receipt_bytes: Option<&[u8]>,
    expected_filename: Option<&str>,
    coverage: Option<&TelemetryCoverage>,
    container_bytes: Option<u64>,
) -> Result<ClosedLoopRunAudit, String> {
    let gcode_text = std::str::from_utf8(gcode_bytes)
        .map_err(|_| "G-code payload must be valid UTF-8 text.".to_owned())?;
    let telemetry_text = std::str::from_utf8(telemetry_bytes)
        .map_err(|_| "Telemetry payload must be valid UTF-8 JSONL.".to_owned())?;

    let (gcode_report, facts) = U1GcodeVerifyReport::verify_for_run_audit(gcode_text, policy);
    let (mut telemetry, swaps, reset, continuity, job) =
        parse_telemetry_jsonl(telemetry_text, gcode_report.toolchange_count > 0)?;
    // An alert the recorder kept still counts when the row that raised it was dropped.
    for alert in coverage
        .iter()
        .flat_map(|c| c.critical_alerts.iter().flatten())
        .filter(|a| has_exception(a))
    {
        let text = alert_text(alert);
        if !telemetry.latched_critical_alerts.contains(&text) {
            telemetry.latched_critical_alerts.push(text);
        }
    }
    // Without a count nobody can say the record is whole.
    let rows_omitted = coverage.is_some_and(|c| c.omitted_rows != Some(0));
    let unconfirmed = |yes: bool| yes.then(|| "UNCONFIRMED".to_owned());

    let gcode_sha256 = format!("sha256:{}", sha256_hex(&[gcode_bytes]));
    let telemetry_sha256 = format!("sha256:{}", sha256_hex(&[telemetry_bytes]));
    let peel_receipt_sha256 = peel_receipt_bytes.map(|b| format!("sha256:{}", sha256_hex(&[b])));

    let mut durs: Vec<f64> = swaps.iter().map(|s| s.pause_to_resume_s).collect();
    durs.sort_by(|a, b| a.total_cmp(b));
    let min_swap_s = durs.first().copied();
    let max_swap_s = durs.last().copied();
    let median_swap_s = if durs.is_empty() {
        None
    } else if durs.len() % 2 == 1 {
        Some(durs[durs.len() / 2])
    } else {
        Some(r1((durs[durs.len() / 2 - 1] + durs[durs.len() / 2]) * 0.5))
    };
    let calibrated_u1_swap_s = median_swap_s.unwrap_or(EMPIRICAL_U1_06MM_SWAP_S);
    let swaps_f = gcode_report.toolchange_count as f64;
    let predicted_slicer_swap_overhead_s = r1(swaps_f * NOMINAL_SLICER_SWAP_S);
    let calibrated_swap_overhead_s = r1(swaps_f * calibrated_u1_swap_s);
    let delta_seconds_per_100_swaps = r1(100.0 * (calibrated_u1_swap_s - NOMINAL_SLICER_SWAP_S));

    let swap_calibration = SwapCalibrationSummary {
        measured_swaps: swaps.len(),
        min_swap_s,
        median_swap_s,
        max_swap_s,
        nominal_slicer_swap_s: NOMINAL_SLICER_SWAP_S,
        calibrated_u1_swap_s,
        predicted_slicer_swap_overhead_s,
        calibrated_swap_overhead_s,
        delta_seconds_per_100_swaps,
        events: swaps,
    };

    let gcode_summary = GcodeRunSummary {
        verdict: gcode_report.verdict.clone(),
        passed: gcode_report.passed,
        layer_count: gcode_report.layer_count,
        toolchange_count: gcode_report.toolchange_count,
        total_estimated_grams: r2(gcode_report.total_estimated_grams),
        effective_max_bed_temp_c: r1(gcode_report.effective_max_bed_temp_c),
    };

    let mut checks = Vec::new();
    let mut findings = Vec::new();

    let c_gcode = gcode_summary.passed;
    checks.push(RunAuditCheck {
        status: None,
        id: "gcode_verified".into(),
        passed: c_gcode,
        detail: format!(
            "Drawplate physics verdict {} ({} layers, {} toolchanges, {:.2} g).",
            gcode_summary.verdict,
            gcode_summary.layer_count,
            gcode_summary.toolchange_count,
            gcode_summary.total_estimated_grams
        ),
    });
    if !c_gcode {
        let codes: Vec<&str> = gcode_report
            .violations
            .iter()
            .map(|v| v.code.as_str())
            .collect();
        findings.push(format!(
            "Sliced G-code did not pass Drawplate verification ({}, violations={:?}).",
            gcode_summary.verdict, codes
        ));
    }

    let c_state = telemetry.final_state == "complete"
        && telemetry.row_count >= 2
        && telemetry.printing_rows > 0
        && telemetry.print_duration_s > 0.0
        && (gcode_report.total_estimated_grams <= 0.0 || telemetry.filament_used_mm > 0.0);
    checks.push(RunAuditCheck {
        status: unconfirmed(rows_omitted && !c_state && telemetry.final_state == "complete"),
        id: "telemetry_complete".into(),
        passed: c_state,
        detail: format!(
            "Final state '{}' across {} rows ({} printing, {:.1} s print / {:.1} s total, {:.1} mm filament).",
            telemetry.final_state,
            telemetry.row_count,
            telemetry.printing_rows,
            telemetry.print_duration_s,
            telemetry.total_duration_s,
            telemetry.filament_used_mm
        ),
    });
    if telemetry.final_state != "complete" {
        findings.push(format!(
            "Run ended in state '{}', not 'complete'.",
            telemetry.final_state
        ));
    } else if !c_state {
        findings.push("Missing print execution evidence. Check the printing samples, print duration and filament use.".into());
    }

    if let Some(coverage) = coverage {
        let count = |n: Option<u64>| n.map_or("an unknown number of".to_owned(), |n| n.to_string());
        let detail = format!(
            "The recorder captured {} rows and omitted {} rows{}.",
            count(coverage.captured_rows),
            count(coverage.omitted_rows),
            coverage
                .first_omitted_ts
                .as_ref()
                .filter(|_| rows_omitted)
                .map(|ts| format!(
                    " from {}",
                    ts.as_str().map_or_else(|| ts.to_string(), str::to_owned)
                ))
                .unwrap_or_default(),
        );
        if rows_omitted {
            findings.push(format!(
                "TELEMETRY_COVERAGE_TRUNCATED: {detail} Part of the print was not observed."
            ));
        }
        checks.push(RunAuditCheck {
            status: unconfirmed(rows_omitted),
            id: "telemetry_coverage".into(),
            passed: !rows_omitted,
            detail,
        });
    }

    // The outcome must agree with what the printer reported on the way there.
    let cut_short = telemetry.final_state == "complete" && telemetry.completion_pct < 95.0;
    let mut mismatches = compare_job(
        gcode_text,
        &gcode_report,
        &facts,
        &telemetry,
        &job,
        continuity.head_changes,
    );
    if cut_short {
        mismatches.wrong.insert(
            0,
            format!(
                "The printer says 'complete' but reported only {:.1}% progress.",
                telemetry.completion_pct
            ),
        );
    }
    // On a one-layer job the printer's own end steps may be mixed in, so the order proves nothing.
    let wrong_heads = !job.one_layer
        && !follows(&job.heads, &facts.head_order)
        && renumbering(&job.heads, &facts.head_order).is_none();
    let unproven_only = mismatches.wrong.is_empty() && !mismatches.unproven.is_empty();
    let problems: Vec<String> = mismatches
        .wrong
        .into_iter()
        .chain(mismatches.unproven)
        .collect();
    let matches_file = problems.is_empty();
    let detail = if matches_file {
        "The log's progress and head changes agree with the file.".into()
    } else {
        problems.join(" ")
    };
    if !matches_file {
        findings.push(detail.clone());
    }
    checks.push(RunAuditCheck {
        status: unconfirmed(unproven_only),
        id: "execution_evidence_consistent".into(),
        passed: matches_file,
        detail,
    });

    let file_bytes = container_bytes.unwrap_or(gcode_bytes.len() as u64);
    let file_kind = if container_bytes.is_some() {
        "archive"
    } else {
        "G-code"
    };
    let wrong_size = continuity.sizes.iter().find(|&&size| size != file_bytes);
    if !continuity.sizes.is_empty() {
        let detail = match wrong_size {
            Some(size) => {
                format!(
                    "The printer ran a file of {size} bytes, but the audited {file_kind} has {file_bytes} bytes."
                )
            }
            None => format!(
                "The printer's file and the audited {file_kind} both have {file_bytes} bytes."
            ),
        };
        if wrong_size.is_some() {
            findings.push(detail.clone());
        }
        checks.push(RunAuditCheck {
            status: None,
            id: "job_file_identity".into(),
            passed: wrong_size.is_none(),
            detail,
        });
    }

    let expected = expected_filename
        .map(str::trim)
        .filter(|name| !basename(name).is_empty());
    let relative = expected.is_some_and(is_printer_relative_path);
    let expected = expected.map(|name| {
        if relative {
            relative_job_path(name)
        } else {
            basename(name).to_owned()
        }
    });
    let identity = expected
        .as_deref()
        .zip(continuity.files.first())
        .map(|(name, file)| {
            if relative {
                name == file
            } else {
                name == basename(file)
            }
        });
    let mut discontinuity = continuity.problem();
    if discontinuity.is_none()
        && let (Some(name), Some(false)) = (&expected, identity)
    {
        discontinuity = Some(format!(
            "Telemetry names {} but the audited file is {name}.",
            continuity.files[0]
        ));
    }
    let continuous = discontinuity.is_none();
    findings.extend(discontinuity.clone());
    checks.push(RunAuditCheck {
        status: None,
        id: "telemetry_job_continuity".into(),
        passed: continuous,
        detail: discontinuity
            .unwrap_or_else(|| "No change of filename or clock rewind detected.".into()),
    });

    checks.push(RunAuditCheck {
        status: (continuous && identity.is_none()).then(|| "UNCONFIRMED".into()),
        id: "job_identity".into(),
        passed: continuous && identity == Some(true),
        detail: match identity {
            None => "UNCONFIRMED. A filename is missing from the audit input or telemetry.".into(),
            Some(true) if continuous => "The recorded job filename matches the audit input.".into(),
            _ => "Cannot match the telemetry to one job.".into(),
        },
    });

    let c_layers = telemetry.total_layers_reported > 0
        && telemetry.max_layer_reached >= telemetry.total_layers_reported;
    checks.push(RunAuditCheck {
        status: None,
        id: "layer_completion_100pct".into(),
        passed: c_layers,
        detail: format!(
            "Reached layer {}/{} ({:.1}%).",
            telemetry.max_layer_reached, telemetry.total_layers_reported, telemetry.completion_pct
        ),
    });
    if !c_layers {
        findings.push(format!(
            "Layer completion incomplete: {}/{}.",
            telemetry.max_layer_reached, telemetry.total_layers_reported
        ));
    }

    let reported = telemetry.total_layers_reported as usize;
    if reported > 0 {
        // The printer repeats the total the file tells it, so that one has to match exactly.
        let (c_match, detail) = match facts.declared_layers {
            Some(declared) => (
                declared == reported,
                format!(
                    "The file tells the printer {declared} layers and the log reports {reported}."
                ),
            ),
            None => {
                let diff = gcode_summary.layer_count.abs_diff(reported);
                (
                    diff <= 2,
                    format!(
                        "G-code layers ({}) vs telemetry total_layer ({reported}) delta={diff} (tolerance <= 2).",
                        gcode_summary.layer_count
                    ),
                )
            }
        };
        checks.push(RunAuditCheck {
            status: None,
            id: "gcode_telemetry_layer_match".into(),
            passed: c_match,
            detail,
        });
        if !c_match {
            findings.push(format!(
                "G-code/telemetry layer mismatch: G-code has {} layers vs telemetry {reported}.",
                facts.declared_layers.unwrap_or(gcode_summary.layer_count)
            ));
        }
    }

    const RESET: &str = "Hardware counter reset mid-run; incomplete fault evidence.";
    let covered = gcode_report
        .heads
        .iter()
        .zip(telemetry.hardware_counter_heads)
        .all(|(head, observed)| !head.used || observed);
    let clean =
        telemetry.error_count == 0 && telemetry.retry_count == 0 && telemetry.exception_rows == 0;
    let detail = format!(
        "Hardware faults during this run (errors={}, retries={}, exceptions={}).",
        telemetry.error_count, telemetry.retry_count, telemetry.exception_rows
    );
    if !covered {
        findings.push(
            "Missing hardware counters at the start or end. Hardware faults cannot be ruled out."
                .into(),
        );
    }
    if reset {
        findings.push(RESET.into());
    }
    if !clean {
        findings.push(detail.clone());
    }
    checks.push(RunAuditCheck {
        status: unconfirmed(rows_omitted && !covered && clean && !reset),
        id: "zero_hardware_errors".into(),
        passed: covered && clean && !reset,
        detail: if !covered {
            "Hardware faults cannot be ruled out without start and end counters for each used head."
                .into()
        } else if reset {
            RESET.into()
        } else {
            detail
        },
    });

    let registered = telemetry.latched_critical_alerts.is_empty()
        && telemetry.registration_drift_mm.is_some_and(|d| d <= 0.50);
    let detail = match telemetry.registration_drift_mm {
        Some(d) => format!("Peak XY drift {d:.3} mm (limit 0.50 mm)."),
        None => "UNCONFIRMED. No XY drift measurement recorded.".into(),
    };
    let detail = format!(
        "{detail} Critical registration alerts: {}.",
        telemetry.latched_critical_alerts.len()
    );
    if !registered {
        findings.push(detail.clone());
    }
    checks.push(RunAuditCheck {
        status: (telemetry.registration_drift_mm.is_none()
            && telemetry.latched_critical_alerts.is_empty())
        .then(|| "UNCONFIRMED".into()),
        id: "registration_integrity".into(),
        passed: registered,
        detail,
    });

    let missing_heat = gcode_summary.effective_max_bed_temp_c > 0.0
        && facts.peak_bed_target_c > 30.0
        && telemetry.max_bed_temp_c < 25.0;
    let c_bed =
        !missing_heat && telemetry.max_bed_temp_c <= gcode_summary.effective_max_bed_temp_c + 2.5;
    checks.push(RunAuditCheck {
        status: None,
        id: "bed_temp_within_bounds".into(),
        passed: c_bed,
        detail: if missing_heat {
            format!(
                "The file heats the bed to {:.0} C, but the log never read above {:.1} C.",
                facts.peak_bed_target_c, telemetry.max_bed_temp_c
            )
        } else {
            format!(
                "Peak measured bed {:.1} C vs active polymer ceiling {:.1} C (+2.5 C PID margin).",
                telemetry.max_bed_temp_c, gcode_summary.effective_max_bed_temp_c
            )
        },
    });
    if missing_heat {
        findings.push("G-code requests a heated bed, but no bed reading reached 25 C.".into());
    } else if !c_bed {
        findings.push(format!(
            "Measured bed temperature {:.1} C exceeded polymer ceiling {:.1} C.",
            telemetry.max_bed_temp_c, gcode_summary.effective_max_bed_temp_c
        ));
    }

    let mut peel_evidence = None;
    let mut peel_valid = true;
    if let Some(raw) = peel_receipt_bytes {
        let text = std::str::from_utf8(raw)
            .map_err(|_| "Peel Lab receipt must be valid UTF-8 JSON.".to_owned())?;
        let parsed = parse_peel_receipt(text);
        let (passed, detail) = match &parsed {
            Err(reason) => (false, reason.clone()),
            Ok(peel)
                if peel
                    .origin
                    .as_deref()
                    .is_some_and(|o| o.eq_ignore_ascii_case("simulated")) =>
            {
                (false, SIMULATED_PEEL.into())
            }
            Ok(peel)
                if peel.verdict.as_deref().is_some_and(|v| {
                    v.eq_ignore_ascii_case("FAIL") || v.eq_ignore_ascii_case("FAILED")
                }) =>
            {
                (false, "Peel Lab receipt verdict is FAIL.".into())
            }
            Ok(peel) => (
                true,
                peel.roughness_ratio
                    .map(|r| {
                        format!("Peel Lab underside evidence bound ({r:.2}x roughness ratio).")
                    })
                    .unwrap_or_else(|| "Peel Lab verdict bound.".to_owned()),
            ),
        };
        // Binding a receipt is not enough: it must also hold a measurement from a real photo.
        let problem = match &parsed {
            Err(reason) => Some(reason.as_str()),
            Ok(peel) => peel_measurement_problem(peel),
        };
        peel_valid = passed && problem.is_none();
        if !passed {
            findings.push(detail.clone());
        }
        if let Some(reason) = problem.filter(|reason| *reason != detail) {
            findings.push(reason.to_owned());
        }
        let measured = RunAuditCheck {
            status: None,
            id: "peel_evidence_valid".into(),
            passed: problem.is_none(),
            detail: problem
                .unwrap_or("Peel Lab receipt holds a physical measurement.")
                .to_owned(),
        };
        checks.push(RunAuditCheck {
            status: None,
            id: "peel_evidence_bound".into(),
            passed,
            detail,
        });
        checks.push(measured);
        peel_evidence = parsed.ok();
        // A photo of another print says nothing about this one.
        let job = expected.as_ref().or(continuity.files.first());
        if let (Some(job), Some(bound)) = (
            job,
            peel_evidence.as_ref().and_then(|p| p.file_name.as_deref()),
        ) {
            let same = if is_printer_relative_path(bound) && is_printer_relative_path(job) {
                relative_job_path(bound) == *job
            } else {
                basename(bound) == basename(job)
            };
            let detail = if same {
                "The Peel Lab receipt names the audited file.".to_owned()
            } else {
                format!("The Peel Lab receipt belongs to {bound}, but the audited file is {job}.")
            };
            if !same {
                peel_valid = false;
                findings.push(detail.clone());
            }
            checks.push(RunAuditCheck {
                status: None,
                id: "peel_job_identity".into(),
                passed: same,
                detail,
            });
        }
    }

    let all_passed = checks.iter().all(|c| c.passed);
    let verdict = if all_passed {
        "VERIFIED".to_owned()
    } else if continuous
        && !wrong_heads
        && wrong_size.is_none()
        && peel_valid
        && clean
        && !reset
        && telemetry.latched_critical_alerts.is_empty()
        && telemetry.registration_drift_mm.is_none_or(|d| d <= 0.50)
        && (telemetry.final_state == "printing"
            || checks
                .iter()
                .all(|c| c.passed || c.status.as_deref() == Some("UNCONFIRMED")))
    {
        "INCOMPLETE".to_owned()
    } else {
        "FAILED".to_owned()
    };

    let mut chain_payload = serde_json::json!({
        "schema": "drawplate.run-audit/v1",
        "gcodeSha256": gcode_sha256,
        "expectedFilename": expected,
        "telemetrySha256": telemetry_sha256,
        "peelReceiptSha256": peel_receipt_sha256,
        "verdict": verdict,
        "layers": [telemetry.max_layer_reached, telemetry.total_layers_reported],
        "errors": telemetry.error_count,
        "retries": telemetry.retry_count,
        "medianSwapS": swap_calibration.median_swap_s,
    });
    // Added only when supplied, so a chain without them keeps its hash.
    if let Some(coverage) = coverage {
        chain_payload["coverage"] = serde_json::json!(coverage);
    }
    if let Some(bytes) = container_bytes {
        chain_payload["containerBytes"] = bytes.into();
    }
    let chain_bytes = serde_json::to_vec(&chain_payload).unwrap_or_default();
    let chain_sha256 = format!("sha256:{}", sha256_hex(&[&chain_bytes]));

    Ok(ClosedLoopRunAudit {
        schema: "drawplate.run-audit/v1".into(),
        verdict,
        passed: all_passed,
        gcode_sha256,
        telemetry_sha256,
        peel_receipt_sha256,
        chain_sha256,
        gcode: gcode_summary,
        telemetry,
        swap_calibration,
        peel_evidence,
        coverage: coverage.cloned(),
        checks,
        findings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::build_custom_policy;

    fn audit_test_run(
        code: &[u8],
        policy: &U1GcodeVerifyPolicy,
        trace: &[u8],
        peel: Option<&[u8]>,
    ) -> Result<ClosedLoopRunAudit, String> {
        audit_named_run(code, policy, trace, peel, Some("ab.gcode"))
    }

    const SINGLE_HEAD: &str = "; nozzle_diameter = 0.6,0.6,0.6,0.6\n\
        G28\nM190 S60\nM83\nT2\nM109 S215 T2\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
        G1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";

    #[test]
    fn rejects_single_row_zero_duration_and_empty_peel_receipt() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let audit = |trace: &str, peel: &str| {
            audit_test_run(
                SINGLE_HEAD.as_bytes(),
                &policy,
                trace.as_bytes(),
                Some(peel.as_bytes()),
            )
            .unwrap()
        };
        let failed = |run: &ClosedLoopRunAudit, id: &str| {
            assert_eq!(run.verdict, "FAILED");
            assert!(
                run.checks.iter().any(|c| c.id == id && !c.passed),
                "{:?}",
                run.checks
            );
        };
        let empty = r#"{"state":"complete","layer":1,"total_layer":1,"print_duration":0,"filament_used":0,"bedC":60,"e2":{"error_count":0}}"#;
        let run = audit(empty, "{}");
        failed(&run, "telemetry_complete");
        failed(&run, "peel_evidence_bound");

        let valid = r#"{"state":"printing","filename":"ab.gcode","corexyDriftMm":0,"layer":1,"bedC":60,"e2":{"error_count":0,"retry_count":0}}
{"state":"complete","layer":1,"total_layer":1,"print_duration":10,"filament_used":3.2,"e2":{"error_count":0,"retry_count":0}}"#;
        let peel = r#"{"photoSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","verdict":"PASS","roughnessRatio":1.8}"#;
        let run = audit(valid, peel);
        assert!(run.passed, "{:?}", run.findings);
        assert_eq!(run.telemetry.printing_rows, 1);
        assert_eq!(
            run.telemetry.hardware_counter_heads,
            [false, false, true, false]
        );
        for invalid in [
            "{}",
            r#"{"verdict":" "}"#,
            r#"{"peel":{"a":{"relief":1},"b":{"relief":0}}}"#,
        ] {
            failed(&audit(valid, invalid), "peel_evidence_bound");
            failed(&audit(valid, invalid), "peel_evidence_valid");
        }
        // E04: a verdict without a measurement, or without a known photo, proves nothing.
        for unproven in [
            r#"{"ratio":1.8}"#,
            r#"{"origin":"photo","roughnessRatio":1.8}"#,
            r#"{"verdict":"PASS"}"#,
            r#"{"verdict":"PASS","summary":"Looks great"}"#,
            r#"{"verdict":"PASS","origin":"unknown","roughnessRatio":1.8}"#,
            r#"{"peel":{"origin":"Unknown","a":{"relief":6.0},"b":{"relief":3.0}}}"#,
            r#"{"verdict":"PASS","origin":" ","roughnessRatio":1.8,"orangeSpecks":0}"#,
        ] {
            let run = audit(valid, unproven);
            failed(&run, "peel_evidence_valid");
            assert_eq!(run.findings.len(), 1, "{:?}", run.findings);
            // An unfinished print with bad evidence is a failure, not work in progress.
            failed(
                &audit(&valid.replace("complete", "printing"), unproven),
                "peel_evidence_valid",
            );
        }
        for measured in [
            r#"{"photoSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","verdict":"PASS","orangeSpecks":0}"#,
            r#"{"photoSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","origin":"photo","roughnessRatio":1.8}"#,
        ] {
            assert!(audit(valid, measured).passed, "{measured}");
        }
        for trace in [
            valid.replace("printing", "complete"),
            valid.replace("duration\":10", "duration\":0"),
            valid.replace("used\":3.2", "used\":0"),
        ] {
            failed(&audit(&trace, peel), "telemetry_complete");
        }
        failed(
            &audit(&valid.replace("e2", "e0"), peel),
            "zero_hardware_errors",
        );
        let no_heat = valid.replace("60", "0");
        failed(&audit(&no_heat, peel), "bed_temp_within_bounds");
        assert!(audit(&valid.replace("60", "25"), peel).passed);
        let unheated = SINGLE_HEAD.replace("M190 S60", "M140 S0");
        let check_bed = |code: &str| {
            audit_test_run(code.as_bytes(), &policy, no_heat.as_bytes(), None).unwrap()
        };
        assert!(check_bed(&unheated).passed);
        failed(
            &check_bed(&format!("{unheated}M140 S60\n")),
            "bed_temp_within_bounds",
        );
    }

    #[test]
    fn ignores_pause_and_polling_gap_phantom_swaps() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let two_heads = format!("{SINGLE_HEAD}T1\nM109 S215 T1\nG1 Y80 E1.4 F1200\n");
        let measure = |gcode: &str, trace: &str| {
            audit_test_run(gcode.as_bytes(), &policy, trace.as_bytes(), None)
                .unwrap()
                .swap_calibration
                .measured_swaps
        };
        let trace = |change, resume, interruption| {
            format!(
                r#"{{"ts":1,"state":"printing","layer":1,"head":3,"live_e_vel":1}}
{{"ts":{change},"state":"printing","layer":1,"head":2,"live_e_vel":0}}
{interruption}
{{"ts":{resume},"state":"printing","layer":1,"head":2,"live_e_vel":1}}"#
            )
        };
        let valid = trace(5, 12, "");
        assert_eq!(measure(&two_heads, &valid), 1);
        assert_eq!(measure(SINGLE_HEAD, &valid), 0);
        let pause = r#"{"ts":7,"state":"paused","layer":1,"head":2}"#;
        assert_eq!(measure(&two_heads, &trace(5, 12, pause)), 0);
        assert_eq!(measure(&two_heads, &trace(5, 21, "")), 0);
        assert_eq!(measure(&two_heads, &trace(5, 20, "")), 1);
        // The first sample after the gap may itself be a head change.
        assert_eq!(measure(&two_heads, &trace(18, 21, "")), 0);
    }

    #[test]
    fn closed_loop_audit_verifies_complete_run_and_measures_swap_median() {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S60
M109 S215 T2
T2
G90
M83
;LAYER_CHANGE
;Z:0.24
G1 X50 Y50 Z0.24 F6000
;TYPE:Outer wall
G1 X120 Y50 E3.2 F2400
;LAYER_CHANGE
;Z:2.40
G1 Z2.40 F6000
T1
M109 S245 T1
;TYPE:Support interface
G1 X120 Y80 E1.4 F1800
";
        let telemetry = r#"{"wallTs":1000.0,"corexyDriftMm":0,"state":"printing","filename":"ab.gcode","print_duration":10.0,"total_duration":20.0,"filament_used":100.0,"layer":1,"total_layer":2,"active_extruder":"extruder2","live_e_vel":0.5,"bed":{"temperature":60.0},"e1":{"error_count":0,"retry_count":0},"e2":{"error_count":0,"retry_count":0},"exception":{}}
{"wallTs":1004.0,"state":"printing","filename":"ab.gcode","print_duration":14.0,"total_duration":24.0,"filament_used":120.0,"layer":1,"total_layer":2,"active_extruder":"extruder1","live_e_vel":0.0,"bed":{"temperature":60.1},"e1":{"error_count":0,"retry_count":0},"e2":{"error_count":0,"retry_count":0},"exception":{}}
{"wallTs":1011.3,"state":"printing","filename":"ab.gcode","print_duration":21.3,"total_duration":31.3,"filament_used":140.0,"layer":1,"total_layer":2,"active_extruder":"extruder1","live_e_vel":0.4,"bed":{"temperature":60.0},"e1":{"error_count":0,"retry_count":0},"e2":{"error_count":0,"retry_count":0},"exception":{}}
{"wallTs":1050.0,"state":"complete","filename":"ab.gcode","print_duration":60.0,"total_duration":70.0,"filament_used":250.0,"layer":2,"total_layer":2,"active_extruder":"extruder1","live_e_vel":0.0,"bed":{"temperature":59.8},"e1":{"error_count":0,"retry_count":0},"e2":{"error_count":0,"retry_count":0},"exception":{}}"#;
        let peel = r#"{"photoSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","verdict":"PASS","roughnessRatio":1.80,"orangeSpecks":0,"summary":"A looks 1.8 times rougher than B"}"#;
        let policy = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let audit = audit_test_run(
            gcode.as_bytes(),
            &policy,
            telemetry.as_bytes(),
            Some(peel.as_bytes()),
        )
        .expect("audit");
        assert!(audit.passed, "findings: {:?}", audit.findings);
        assert_eq!(audit.verdict, "VERIFIED");
        assert_eq!(audit.swap_calibration.measured_swaps, 1);
        assert_eq!(audit.swap_calibration.median_swap_s, Some(11.3));
        assert!(audit.chain_sha256.starts_with("sha256:"));
        assert!(audit.peel_receipt_sha256.is_some());
        assert_eq!(
            audit.peel_evidence.as_ref().unwrap().roughness_ratio,
            Some(1.8)
        );
    }

    #[test]
    fn closed_loop_audit_rejects_cancelled_or_faulted_run() {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S60
M109 S215 T2
T2
G90
M83
G1 X50 Y50 Z0.24 F6000
G1 X120 Y50 E3.2 F2400
";
        let telemetry = r#"{"wallTs":1000.0,"state":"cancelled","filename":"ab.gcode","print_duration":10.0,"total_duration":20.0,"filament_used":20.0,"layer":1,"total_layer":10,"active_extruder":"extruder2","live_e_vel":0.0,"bed":{"temperature":60.0},"e2":{"error_count":1,"retry_count":0},"exception":{}}"#;
        let policy = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let audit =
            audit_test_run(gcode.as_bytes(), &policy, telemetry.as_bytes(), None).expect("audit");
        assert!(!audit.passed);
        assert_eq!(audit.verdict, "FAILED");
        assert!(audit.findings.iter().any(|f| f.contains("cancelled")));
        assert!(audit.findings.iter().any(|f| f.contains("Hardware faults")));
        assert!(!audit.telemetry.hardware_counter_heads[2]);
    }

    #[test]
    fn closed_loop_audit_accepts_flight_recorder_and_peel_lab_receipt_schemas() {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S60
M109 S215 T2
T2
G90
M83
;LAYER_CHANGE
;Z:0.24
G1 X50 Y50 Z0.24 F6000
;TYPE:Outer wall
G1 X120 Y50 E3.2 F2400
;LAYER_CHANGE
;Z:2.40
G1 Z2.40 F6000
T1
M109 S245 T1
;TYPE:Support interface
G1 X120 Y80 E1.4 F1800
";
        let telemetry = r#"{"at":"2026-12-22T20:00:00Z","eventTime":1000.0,"corexyDriftMm":0,"filename":"ab.gcode","state":"printing","layer":1,"totalLayers":2,"head":3,"progressPct":25,"printS":10.0,"filamentUsed":50.0,"extruderVelocity":0.6,"bedC":60.0,"nozzleC":215.0,"e1":{"error_count":0,"retry_count":0},"e2":{"error_count":0,"retry_count":0}}
{"at":"2026-12-22T20:00:02Z","event":"still-skipped","reason":"slow-camera"}
{"at":"2026-12-22T20:00:04Z","eventTime":1004.0,"state":"printing","layer":1,"totalLayers":2,"head":2,"progressPct":30,"printS":14.0,"filamentUsed":50.0,"extruderVelocity":0.0,"bedC":60.0,"nozzleC":245.0,"e1":{"error_count":0,"retry_count":0}}
{"at":"2026-12-22T20:00:11Z","eventTime":1011.5,"state":"printing","layer":1,"totalLayers":2,"head":2,"progressPct":50,"printS":21.5,"filamentUsed":54.0,"extruderVelocity":0.5,"bedC":60.0,"nozzleC":245.0,"e1":{"error_count":0,"retry_count":0}}
{"at":"2026-12-22T20:00:30Z","eventTime":1030.0,"state":"complete","layer":2,"totalLayers":2,"head":2,"progressPct":100,"printS":40.0,"filamentUsed":120.0,"extruderVelocity":0.0,"bedC":60.0,"nozzleC":245.0,"e1":{"error_count":0,"retry_count":0},"e2":{"error_count":0,"retry_count":0}}"#;
        let peel = r#"{"schema":"drawplate.print-receipt/v1","peel":{"origin":"photo","a":{"relief":5.79},"b":{"relief":3.22},"residue":{"specks":0}}}"#;
        let policy = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let audit = audit_test_run(
            gcode.as_bytes(),
            &policy,
            telemetry.as_bytes(),
            Some(peel.as_bytes()),
        )
        .expect("audit");
        assert!(audit.passed, "findings: {:?}", audit.findings);
        assert_eq!(audit.verdict, "VERIFIED");
        assert_eq!(audit.swap_calibration.measured_swaps, 1);
        assert_eq!(audit.swap_calibration.median_swap_s, Some(11.5));
        assert_eq!(
            audit.peel_evidence.as_ref().unwrap().roughness_ratio,
            Some(1.8)
        );
        assert_eq!(audit.peel_evidence.as_ref().unwrap().orange_specks, Some(0));
    }

    #[test]
    fn closed_loop_audit_rejects_simulated_peel_and_layer_mismatch() {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S60
M109 S215 T2
T2
G90
M83
;LAYER_CHANGE
;Z:0.24
G1 X50 Y50 Z0.24 F6000
G1 X120 Y50 E3.2 F2400
";
        let telemetry = r#"{"wallTs":1000.0,"state":"complete","layer":100,"total_layer":100,"bed":{"temperature":60.0},"exception":{}}"#;
        let sim_peel = r#"{"schema":"drawplate.print-receipt/v1","peel":{"origin":"simulated","a":{"relief":6.0},"b":{"relief":3.0},"residue":{"specks":0}}}"#;
        let policy = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let audit = audit_test_run(
            gcode.as_bytes(),
            &policy,
            telemetry.as_bytes(),
            Some(sim_peel.as_bytes()),
        )
        .expect("audit");
        assert!(!audit.passed);
        assert_eq!(audit.verdict, "FAILED");
        assert!(audit.findings.iter().any(|f| f.contains("layer mismatch")));
        assert!(audit.findings.iter().any(|f| f.contains("simulated")));
    }

    #[test]
    fn closed_loop_audit_rejects_missing_hardware_counters() {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S60
M109 S215 T2
T2
G90
M83
;LAYER_CHANGE
;Z:0.24
G1 X50 Y50 Z0.24 F6000
G1 X120 Y50 E3.2 F2400
";
        let telemetry = r#"{"wallTs":1000.0,"state":"complete","layer":1,"total_layer":1,"bed":{"temperature":60.0}}"#;
        let policy = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let audit =
            audit_test_run(gcode.as_bytes(), &policy, telemetry.as_bytes(), None).expect("audit");
        assert!(!audit.passed);
        assert_eq!(audit.verdict, "FAILED");
        assert!(
            audit
                .findings
                .iter()
                .any(|f| f.contains("Missing hardware counters"))
        );
    }
    fn two_head_run(change: impl FnOnce(&mut [Value; 3])) -> ClosedLoopRunAudit {
        let status = crate::tests::u1_status();
        let mut rows = ["printing", "printing", "complete"].map(|state| {
            serde_json::json!({
                "state": state, "filename":"ab.gcode", "layer": 1, "totalLayers": 2, "printS": 30, "filamentUsed": 4.6,
                "bedC": 60, "e1": status["extruder1"], "e2": status["extruder2"],
                "corexyOrigin": {"x": 13.0, "y": 0.5}
            })
        });
        rows[2]["layer"] = 2.into();
        // The one planned tool change. Head 2 starts at 291 in the recorded status.
        rows[2]["e1"]["switch_count"] = 292.into();
        change(&mut rows);
        let trace = rows.map(|v| v.to_string()).join("\n");
        let code = format!(
            "{SINGLE_HEAD};LAYER_CHANGE\n;Z:2.40\nG1 Z2.40 F6000\nT1\nM109 S245 T1\n;TYPE:Support interface\nG1 X120 Y80 E1.4 F1800\n"
        );
        let policy = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        audit_test_run(code.as_bytes(), &policy, trace.as_bytes(), None).unwrap()
    }

    #[test]
    fn named_run_preserves_printer_directories_but_accepts_local_paths() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let audit = |expected: &str, recorded: &str| {
            let trace = include_str!("run_audit_moonraker.jsonl").replace("ab.gcode", recorded);
            audit_named_run(
                SINGLE_HEAD.as_bytes(),
                &policy,
                trace.as_bytes(),
                None,
                Some(expected),
            )
            .unwrap()
        };
        for expected in ["jobs/ab.gcode", r"jobs\ab.gcode", "./jobs//ab.gcode"] {
            let mismatch = audit(expected, "other/ab.gcode");
            assert_eq!(mismatch.verdict, "FAILED");
            assert!(
                mismatch
                    .checks
                    .iter()
                    .any(|c| c.id == "job_identity" && !c.passed)
            );
            assert_eq!(audit(expected, "jobs/ab.gcode").verdict, "VERIFIED");
        }
        for expected in [
            "ab.gcode",
            "/Users/me/ab.gcode",
            r"C:\prints\ab.gcode",
            r"\\server\prints\ab.gcode",
        ] {
            assert_eq!(audit(expected, "jobs/ab.gcode").verdict, "VERIFIED");
        }
        assert_eq!(audit("./ab.gcode", "jobs/ab.gcode").verdict, "FAILED");
    }

    #[test]
    fn raw_moonraker_and_recorder_rows_require_matching_jobs_and_registration() {
        let trace = include_str!("run_audit_moonraker.jsonl");
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let audit = |data: &str| {
            audit_test_run(SINGLE_HEAD.as_bytes(), &policy, data.as_bytes(), None).unwrap()
        };
        let ok = audit(trace);
        assert!(ok.passed, "{:?}", ok.findings);
        assert_eq!(ok.telemetry.completion_pct, 100.0);
        assert_eq!(ok.telemetry.registration_drift_mm, Some(0.0));
        assert_eq!(
            audit(&trace.replace("ab.gcode", "other.gcode")).verdict,
            "FAILED"
        );
        for key in ["filename", "tmc2240"] {
            let run = audit(&trace.replace(key, "missing"));
            assert_eq!(run.verdict, "INCOMPLETE");
            assert!(
                run.checks
                    .iter()
                    .any(|c| !c.passed && c.status.as_deref() == Some("UNCONFIRMED"))
            );
        }
        assert_eq!(
            audit_closed_loop_run(SINGLE_HEAD.as_bytes(), &policy, trace.as_bytes(), None)
                .unwrap()
                .verdict,
            "INCOMPLETE"
        );
        let named = format!("; filename = other.gcode\n{SINGLE_HEAD}");
        assert_eq!(
            audit_closed_loop_run(named.as_bytes(), &policy, trace.as_bytes(), None)
                .unwrap()
                .verdict,
            "FAILED"
        );
        for code in [523, 46] {
            let fault = trace.replacen("[]", &format!(r#"[{{"code":{code}}}]"#), 1);
            for state in ["complete", "printing"] {
                let run = audit(&fault.replace("complete", state));
                assert_eq!(run.verdict, "FAILED");
                assert_eq!(run.telemetry.exception_rows, 1);
            }
        }
    }

    #[test]
    fn raw_print_stats_detach_fails_even_with_an_empty_manager_queue() {
        let trace = include_str!("run_audit_moonraker.jsonl");
        let (first, rest) = trace.split_once('\n').unwrap();
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let detach = serde_json::json!({"id": 523, "code": 46});
        for exception in [
            detach.clone(),
            serde_json::json!([detach]),
            serde_json::json!({"active": detach}),
        ] {
            let mut row: Value = serde_json::from_str(first).unwrap();
            row["status"]["print_stats"]["exception"] = exception;
            let data = format!("{row}\n{rest}");
            let run =
                audit_test_run(SINGLE_HEAD.as_bytes(), &policy, data.as_bytes(), None).unwrap();
            assert_eq!(run.verdict, "FAILED");
            assert_eq!(run.telemetry.exception_rows, 1);
        }
        let mut row: Value = serde_json::from_str(first).unwrap();
        row["status"]["print_stats"]["exception"] = detach.clone();
        row["status"]["exception_manager"]["exceptions"] = serde_json::json!([{"code": 27}]);
        assert_eq!(
            normalize_row(row).unwrap()["exception"],
            serde_json::json!([detach, {"code": 27}])
        );
    }

    #[test]
    fn registration_needs_a_second_origin_or_a_numeric_measurement() {
        let run = |drift: Value| {
            two_head_run(|rows| {
                rows[0]["corexyDriftMm"] = drift;
                rows[1]["corexyOrigin"] = Value::Null;
                rows[2]["corexyOrigin"] = Value::Null;
            })
        };
        for missing in [Value::Null, "0".into()] {
            let audit = run(missing);
            assert_eq!(audit.verdict, "INCOMPLETE");
            assert_eq!(audit.telemetry.registration_drift_mm, None);
            let check = audit
                .checks
                .iter()
                .find(|c| c.id == "registration_integrity")
                .unwrap();
            assert!(!check.passed);
            assert_eq!(check.status.as_deref(), Some("UNCONFIRMED"));
        }
        assert_eq!(run(0.0.into()).verdict, "VERIFIED");
        assert_eq!(run(0.6.into()).verdict, "FAILED");
    }

    #[test]
    fn every_clock_rejects_rewinds_even_with_another_clock_present() {
        for key in ["ts", "wallTs", "eventTime", "eventtime"] {
            let run = two_head_run(|rows| {
                rows[0]["ts"] = 1000.into();
                rows[1]["ts"] = 1100.into();
                rows[0][key] = 1000.into();
                rows[1][key] = 900.into();
            });
            assert_eq!(run.verdict, "FAILED", "{key}");
        }
    }

    #[test]
    fn archived_receipt_defaults_missing_hardware_evidence() {
        let receipt: ClosedLoopRunAudit = serde_json::from_str(include_str!(
            "../../../fixtures/hardware_proof/print1_closed_loop_receipt.json"
        ))
        .unwrap();
        let t = receipt.telemetry;
        assert_eq!(t.hardware_counter_heads, [false; 4]);
        assert_eq!(t.head_error_deltas, [0; 4]);
        assert_eq!(t.head_retry_deltas, [0; 4]);
        assert_eq!(t.head_switch_deltas, [0; 4]);
        assert_eq!(t.historical_error_baseline, 0);
        assert_eq!(t.registration_drift_mm, None);
        assert!(t.latched_critical_alerts.is_empty());
    }

    #[test]
    fn historical_detach_does_not_count_again() {
        let run = two_head_run(|rows| {
            assert_eq!(rows[0]["e1"]["switch_count"], 291);
        });
        assert_eq!(run.verdict, "VERIFIED", "{:?}", run.findings);
        assert_eq!(run.telemetry.historical_error_baseline, 1);
        assert_eq!(run.telemetry.head_error_deltas, [0; 4]);
        assert_eq!(run.telemetry.head_switch_deltas, [0, 1, 0, 0]);
        assert_eq!(
            run.telemetry.hardware_counter_heads,
            [false, true, true, false]
        );
    }

    #[test]
    fn new_faults_and_counter_resets_lock_receipt() {
        for (key, count) in [("error_count", 2), ("error_count", 0), ("retry_count", 1)] {
            let run = two_head_run(|rows| rows[2]["e1"][key] = count.into());
            assert_eq!(run.verdict, "FAILED");
            if key == "error_count" {
                assert_eq!(run.telemetry.head_error_deltas[1], count - 1);
            } else {
                assert_eq!(run.telemetry.head_retry_deltas[1], 1);
            }
            if count == 0 {
                assert!(run.findings.iter().any(|f| f.contains("reset mid-run")));
            }
        }
        let retry_reset = two_head_run(|rows| {
            rows[0]["e1"]["retry_count"] = 1.into();
        });
        assert_eq!(retry_reset.verdict, "FAILED");
        assert_eq!(retry_reset.telemetry.head_retry_deltas[1], -1);
        let recovered = two_head_run(|rows| rows[1]["e1"]["error_count"] = 0.into());
        assert_eq!(recovered.verdict, "FAILED");
    }

    #[test]
    fn every_used_head_needs_both_counters_at_both_ends() {
        for row in [0, 2] {
            for key in ["error_count", "retry_count"] {
                let run = two_head_run(|rows| {
                    rows[row]["e2"].as_object_mut().unwrap().remove(key);
                });
                assert_eq!(run.verdict, "FAILED");
                assert_eq!(
                    run.telemetry.hardware_counter_heads,
                    [false, true, false, false]
                );
            }
        }
    }

    /// E04: homing before layer 1 moves the CoreXY origin and must not become the baseline.
    #[test]
    fn e04_registration_baseline_starts_at_layer_one() {
        let homed = two_head_run(|rows| {
            rows[0]["layer"] = 0.into();
            rows[0]["corexyOrigin"] = serde_json::json!({"x": 0.0, "y": 0.0});
        });
        assert_eq!(homed.verdict, "VERIFIED", "{:?}", homed.findings);
        assert_eq!(homed.telemetry.registration_drift_mm, Some(0.0));

        // A real shift after layer 1 is still measured from the layer 1 origin.
        let shifted = two_head_run(|rows| {
            rows[0]["layer"] = 0.into();
            rows[0]["corexyOrigin"] = serde_json::json!({"x": 21.0, "y": 0.5});
            rows[2]["corexyOrigin"] = serde_json::json!({"x": 21.0, "y": 0.5});
        });
        assert_eq!(shifted.verdict, "FAILED");
        assert_eq!(shifted.telemetry.registration_drift_mm, Some(8.0));

        // Without layer info the first extrusion locks the baseline.
        let mut plain = Registration::default();
        let row = |filament: f64, x: f64| serde_json::json!({"state": "printing", "filamentUsed": filament, "corexyOrigin": {"x": x, "y": 0.0}});
        plain.observe(&row(0.0, 50.0));
        assert_eq!(plain.origin, None);
        plain.observe(&row(1.0, 13.0));
        plain.observe(&row(2.0, 14.0));
        assert_eq!((plain.origin, plain.peak), (Some((13.0, 0.0)), Some(1.0)));
    }

    /// E04: rows from two prints, or rows out of order, can never earn a receipt.
    #[test]
    fn e04_telemetry_must_come_from_one_continuous_print() {
        let continuity = |run: &ClosedLoopRunAudit| {
            run.checks
                .iter()
                .find(|c| c.id == "telemetry_job_continuity")
                .map(|c| c.passed)
                .unwrap()
        };
        let named = |names: [&str; 3]| {
            two_head_run(|rows| {
                for (row, name) in rows.iter_mut().zip(names) {
                    row["filename"] = name.into();
                }
            })
        };
        // The CLI may supply just the basename. Telemetry must keep the same relative path.
        for names in [["ab.gcode"; 3], ["", "./jobs/ab.gcode", r"jobs\ab.gcode"]] {
            let run = named(names);
            assert!(run.passed && continuity(&run), "{:?}", run.findings);
        }
        for names in [
            ["ab.gcode", "other/ab.gcode", "ab.gcode"],
            ["", "jobs/ab.gcode", "ab.gcode"],
            ["jobs/ab.gcode", "other/ab.gcode", "other/ab.gcode"],
        ] {
            let run = named(names);
            assert_eq!(run.verdict, "FAILED");
            assert!(!continuity(&run));
        }
        let mixed = named(["first.gcode", "second.gcode", "second.gcode"]);
        assert_eq!(mixed.verdict, "FAILED");
        assert!(!continuity(&mixed));
        assert!(
            mixed
                .findings
                .iter()
                .any(|f| f.contains("first.gcode, second.gcode"))
        );

        let timed = |times: [f64; 3]| {
            two_head_run(|rows| {
                for (row, time) in rows.iter_mut().zip(times) {
                    row["eventTime"] = time.into();
                }
            })
        };
        for times in [[100.0, 200.0, 300.0], [100.0, 100.0, 300.0]] {
            let run = timed(times);
            assert!(run.passed && continuity(&run), "{:?}", run.findings);
        }
        for times in [
            [100.0, 99.0, 300.0],
            [100.0, 98.9, 300.0],
            [500.0, 600.0, 20.0],
            [100.0, 99.2, 98.4],
        ] {
            let run = timed(times);
            assert_eq!(run.verdict, "FAILED");
            assert!(!continuity(&run));
            assert!(run.findings.iter().any(|f| f.contains("jumps back")));
        }
        // Still printing does not soften it to INCOMPLETE.
        let live = two_head_run(|rows| {
            rows[1]["filename"] = "first.gcode".into();
            rows[2]["filename"] = "second.gcode".into();
            rows[2]["state"] = "printing".into();
        });
        assert_eq!(live.verdict, "FAILED");
    }

    fn check<'a>(run: &'a ClosedLoopRunAudit, id: &str) -> &'a RunAuditCheck {
        run.checks.iter().find(|c| c.id == id).unwrap()
    }

    const TRACE: &str = include_str!("run_audit_moonraker.jsonl");

    /// P0-02 (W3): a 'complete' state cannot outvote the progress and swaps that were recorded.
    #[test]
    fn contradictory_execution_evidence_is_never_verified() {
        for pct in [1.0, 45.0, 94.9] {
            let run = two_head_run(|rows| rows[2]["progressPct"] = pct.into());
            assert_eq!(run.verdict, "FAILED", "{pct}");
            assert!(!check(&run, "execution_evidence_consistent").passed);
        }
        let whole = two_head_run(|rows| rows[2]["progressPct"] = 100.into());
        assert_eq!(whole.verdict, "VERIFIED", "{:?}", whole.findings);

        let unseen = two_head_run(|rows| rows[2]["e1"]["switch_count"] = 291.into());
        assert_eq!(unseen.verdict, "INCOMPLETE", "{:?}", unseen.findings);
        assert!(!check(&unseen, "execution_evidence_consistent").passed);
        // A recorded change of the active head explains the plan even without a counter.
        let seen = two_head_run(|rows| {
            rows[2]["e1"]["switch_count"] = 291.into();
            rows[0]["head"] = 3.into();
            rows[1]["head"] = 2.into();
        });
        assert_eq!(seen.verdict, "VERIFIED", "{:?}", seen.findings);
    }

    /// P0-02: any counter that runs backwards means a second attempt.
    #[test]
    fn small_rewinds_and_repeated_jobs_break_continuity() {
        let with = |key: &str, values: [f64; 3]| {
            two_head_run(|rows| {
                for (row, value) in rows.iter_mut().zip(values) {
                    row[key] = value.into();
                }
            })
        };
        for (key, values) in [
            ("printS", [9.0, 8.0, 30.0]),
            ("printS", [9.0, 8.98, 30.0]),
            ("progressPct", [50.0, 48.0, 100.0]),
            ("layer", [1.0, 0.0, 2.0]),
        ] {
            // Whole layers, because the parser reads them as integers.
            let run = if key == "layer" {
                two_head_run(|rows| rows[1]["layer"] = 0.into())
            } else {
                with(key, values)
            };
            assert_eq!(run.verdict, "FAILED", "{key} {values:?}");
            assert!(!check(&run, "telemetry_job_continuity").passed);
        }
        for (key, values) in [
            ("printS", [9.0, 8.995, 30.0]),
            ("progressPct", [50.0, 49.5, 100.0]),
        ] {
            let run = with(key, values);
            assert_eq!(run.verdict, "VERIFIED", "{key}: {:?}", run.findings);
        }

        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let repeated = format!("{TRACE}\n{}", TRACE.replace("\"ts\":1", "\"ts\":2"));
        let run =
            audit_test_run(SINGLE_HEAD.as_bytes(), &policy, repeated.as_bytes(), None).unwrap();
        assert_eq!(run.verdict, "FAILED");
        assert!(
            run.findings
                .iter()
                .any(|f| f.contains("more than one print attempt")),
            "{:?}",
            run.findings
        );
        // Every way a job can end counts, even when its counters do not move.
        for end in ["complete", "cancelled", "error"] {
            let run = two_head_run(|rows| rows[0]["state"] = end.into());
            assert_eq!(run.verdict, "FAILED", "{end}");
            assert!(!check(&run, "telemetry_job_continuity").passed);
        }
    }

    /// P1-10: a record with a hole in it is INCOMPLETE, and a kept alert is still a failure.
    #[test]
    fn omitted_rows_and_critical_alerts_limit_the_verdict() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let audit = |trace: &str, coverage: Option<Value>| {
            let coverage: Option<TelemetryCoverage> =
                coverage.map(|c| serde_json::from_value(c).unwrap());
            audit_covered_run(
                SINGLE_HEAD.as_bytes(),
                &policy,
                trace.as_bytes(),
                None,
                Some("ab.gcode"),
                coverage.as_ref(),
                None,
            )
            .unwrap()
        };
        let plain = audit(TRACE, None);
        assert_eq!(plain.verdict, "VERIFIED", "{:?}", plain.findings);
        assert!(
            plain.coverage.is_none() && !plain.checks.iter().any(|c| c.id == "telemetry_coverage")
        );

        let whole = serde_json::json!({"capturedRows": 2, "omittedRows": 0, "firstTs": 1000, "lastTs": "1001"});
        assert_eq!(audit(TRACE, Some(whole)).verdict, "VERIFIED");

        let cut = serde_json::json!({"capturedRows": 2, "omittedRows": 7, "firstOmittedTs": 1000.5, "criticalAlerts": []});
        let run = audit(TRACE, Some(cut.clone()));
        assert_eq!(run.verdict, "INCOMPLETE", "{:?}", run.findings);
        assert_ne!(run.chain_sha256, plain.chain_sha256);
        let detail = &check(&run, "telemetry_coverage").detail;
        assert!(
            detail.contains("2 rows") && detail.contains("7 rows"),
            "{detail}"
        );
        assert_eq!(
            audit(TRACE, Some(serde_json::json!({}))).verdict,
            "INCOMPLETE"
        );

        // The dropped rows may have held the starting counters. That is a gap, not a fault.
        let no_start = TRACE.replacen("\"error_count\":0,", "", 1);
        assert_eq!(audit(&no_start, Some(cut)).verdict, "INCOMPLETE");
        assert_eq!(audit(&no_start, None).verdict, "FAILED");

        for alert in [
            serde_json::json!("HEAD_DETACH"),
            serde_json::json!({"code": "XY_DRIFT", "detail": "0.8 mm"}),
        ] {
            let run = audit(
                TRACE,
                Some(serde_json::json!({"omittedRows": 7, "criticalAlerts": [alert]})),
            );
            assert_eq!(run.verdict, "FAILED");
            assert_eq!(run.telemetry.latched_critical_alerts.len(), 1);
        }
    }

    /// CG-01: an overnight recorder keeps the first 64 rows, the transitions and the last 4,096.
    #[test]
    fn overnight_reservoir_is_incomplete_and_never_a_false_failure() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let rows: Vec<Value> = TRACE
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let (first, last) = (&rows[0], &rows[rows.len() - 1]);
        const TOTAL: usize = 30_000;
        let kept: Vec<usize> = (0..64)
            .chain([9_000, 9_001, 20_000])
            .chain(TOTAL - 4_096..TOTAL)
            .collect();
        let trace = kept
            .iter()
            .map(|&i| {
                let mut row = if i + 1 == TOTAL {
                    last.clone()
                } else {
                    first.clone()
                };
                row["ts"] = (1_000 + i).into();
                row.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let audit_keys = |omitted: usize, times: &[(&str, &Value)]| {
            let mut json = serde_json::json!({"capturedRows": kept.len(), "omittedRows": omitted});
            for &(key, at) in times {
                json[key] = at.clone();
            }
            // Callers send text, and only a text parse can meet a repeated field.
            let coverage: TelemetryCoverage = serde_json::from_str(&json.to_string()).unwrap();
            let out = serde_json::to_value(&coverage).unwrap();
            assert_eq!(out["firstOmittedTs"], *times[0].1);
            assert!(out.get("firstOmittedAt").is_none());
            audit_covered_run(
                SINGLE_HEAD.as_bytes(),
                &policy,
                trace.as_bytes(),
                None,
                Some("ab.gcode"),
                Some(&coverage),
                None,
            )
            .unwrap()
        };
        let audit = |omitted: usize, key: &str, at: Value| audit_keys(omitted, &[(key, &at)]);
        let omitted = TOTAL - kept.len();
        let iso = Value::from("2026-12-23T01:02:03Z");
        let run = audit(omitted, "firstOmittedAt", iso.clone());
        assert_eq!(run.verdict, "INCOMPLETE", "{:?}", run.findings);
        assert!(run.telemetry.hardware_counter_heads[2]);
        assert!(
            check(&run, "zero_hardware_errors").passed
                && check(&run, "telemetry_job_continuity").passed
        );
        assert!(
            run.findings
                .iter()
                .any(|f| f.starts_with("TELEMETRY_COVERAGE_TRUNCATED") && f.contains("2026-12-23"))
        );

        // Both spellings mean the same thing. The hash commits to the time and to the row count.
        assert_eq!(
            run.chain_sha256,
            audit(omitted, "firstOmittedTs", iso.clone()).chain_sha256
        );
        // B-06: a recorder may send both, and `firstOmittedTs` wins unless it is null.
        let both = audit_keys(
            omitted,
            &[("firstOmittedTs", &iso), ("firstOmittedAt", &iso)],
        );
        assert_eq!(run.chain_sha256, both.chain_sha256);
        let differ = audit_keys(
            omitted,
            &[
                ("firstOmittedTs", &iso),
                ("firstOmittedAt", &1_064.5.into()),
            ],
        );
        assert_eq!(run.chain_sha256, differ.chain_sha256);
        let null = audit_keys(
            omitted,
            &[("firstOmittedAt", &iso), ("firstOmittedTs", &Value::Null)],
        );
        assert_eq!(run.chain_sha256, null.chain_sha256);
        assert_ne!(
            run.chain_sha256,
            audit(omitted, "firstOmittedAt", 1_064.5.into()).chain_sha256
        );
        assert_ne!(
            run.chain_sha256,
            audit(omitted + 1, "firstOmittedAt", iso).chain_sha256
        );
    }

    /// CG-02: the printer reports the size of the `.gcode.3mf`, not of the plate inside it.
    #[test]
    fn archive_jobs_compare_the_container_size() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        const ZIP_BYTES: u64 = 987_654;
        let nested = TRACE.replace(
            "\"progress\":1.0",
            &format!("\"progress\":1.0,\"file_size\":{ZIP_BYTES}"),
        );
        assert_ne!(nested, TRACE);
        let flat = |key: &str| {
            let mut rows: Vec<Value> = TRACE
                .lines()
                .map(|l| normalize_row(serde_json::from_str(l).unwrap()).unwrap())
                .collect();
            for row in &mut rows {
                row.as_object_mut().unwrap().remove("file_size");
                row[key] = ZIP_BYTES.into();
            }
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        for trace in [nested, flat("fileSize"), flat("file_size")] {
            let audit = |container: Option<u64>| {
                audit_covered_run(
                    SINGLE_HEAD.as_bytes(),
                    &policy,
                    trace.as_bytes(),
                    None,
                    Some("ab.gcode"),
                    None,
                    container,
                )
                .unwrap()
            };
            let run = audit(Some(ZIP_BYTES));
            assert_eq!(run.verdict, "VERIFIED", "{:?}", run.findings);
            assert!(check(&run, "job_file_identity").passed);
            for wrong in [None, Some(ZIP_BYTES + 1)] {
                let run = audit(wrong);
                assert_eq!(run.verdict, "FAILED");
                assert!(!check(&run, "job_file_identity").passed);
            }
        }
    }

    /// P0-02 (W4): the printer's file must have the audited size.
    #[test]
    fn printer_file_size_must_match_the_audited_gcode() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let audit = |size: usize, state: &str| {
            let trace = TRACE
                .replace(
                    "\"progress\":1.0",
                    &format!("\"progress\":1.0,\"file_size\":{size}"),
                )
                .replace("complete", state);
            audit_test_run(SINGLE_HEAD.as_bytes(), &policy, trace.as_bytes(), None).unwrap()
        };
        let same = audit(SINGLE_HEAD.len(), "complete");
        assert_eq!(same.verdict, "VERIFIED", "{:?}", same.findings);
        assert!(check(&same, "job_file_identity").passed);
        for state in ["complete", "printing"] {
            let other = audit(SINGLE_HEAD.len() + 1, state);
            assert_eq!(other.verdict, "FAILED");
            assert!(!check(&other, "job_file_identity").passed);
        }
    }

    /// P0-02 (W5): a photo of another print, or no photo at all, proves nothing here.
    #[test]
    fn peel_receipt_must_belong_to_the_audited_print() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let audit = |name: &str, origin: &str| {
            let peel = serde_json::json!({
                "schema": "drawplate.print-receipt/v1", "binding": {"fileName": name},
                "peel": {"origin": origin, "a": {"relief": 6.0}, "b": {"relief": 3.0}}
            });
            audit_test_run(
                SINGLE_HEAD.as_bytes(),
                &policy,
                TRACE.as_bytes(),
                Some(peel.to_string().as_bytes()),
            )
            .unwrap()
        };
        for name in ["ab.gcode", "jobs/ab.gcode"] {
            let run = audit(name, "photo");
            assert_eq!(run.verdict, "VERIFIED", "{:?}", run.findings);
            assert!(check(&run, "peel_job_identity").passed);
        }
        let other = audit("other.gcode", "photo");
        assert_eq!(other.verdict, "FAILED");
        assert!(!check(&other, "peel_job_identity").passed);
        for origin in ["simulated", "u1-camera", "u1-bed"] {
            assert_eq!(audit("ab.gcode", origin).verdict, "FAILED", "{origin}");
        }
    }

    /// S-21: the replay starts and stops the swap clock on the same rows as the live tracker.
    #[test]
    fn swap_clock_uses_the_live_extrusion_rule() {
        let policy = build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        let code = format!("{SINGLE_HEAD}T1\nM109 S215 T1\nG1 Y80 E1.4 F1200\n");
        let swaps = |speed: f64, filament: u32| {
            let trace = format!(
                r#"{{"ts":1,"state":"printing","layer":1,"head":3,"live_e_vel":1,"filament_used":5}}
{{"ts":5,"state":"printing","layer":1,"head":2,"live_e_vel":0,"filament_used":9}}
{{"ts":12,"state":"printing","layer":1,"head":2,"live_e_vel":{speed},"filament_used":{filament}}}"#
            );
            let run = audit_test_run(code.as_bytes(), &policy, trace.as_bytes(), None).unwrap();
            run.swap_calibration.measured_swaps
        };
        assert_eq!(swaps(0.05, 9), 0);
        assert_eq!(swaps(0.051, 9), 1);
        assert_eq!(swaps(0.0, 10), 1);
    }

    #[test]
    fn completion_cannot_clear_registration_faults() {
        for alert in [
            serde_json::json!({"action":"CANCEL_DO_NOT_RESUME", "detail":"Check the dock"}),
            serde_json::json!({"code":"HEAD_DETACH"}),
            serde_json::json!({"code":"XY_DRIFT", "driftMm":0.1}),
        ] {
            let run = two_head_run(|rows| {
                rows[1] = serde_json::json!({
                    "event":"alert", "registrationAlert": alert
                })
            });
            assert_eq!(run.verdict, "FAILED");
            assert_eq!(run.telemetry.latched_critical_alerts.len(), 1);
        }
        let run = two_head_run(|rows| rows[1]["corexyOrigin"]["x"] = 21.41.into());
        assert_eq!(run.verdict, "FAILED");
        assert!((run.telemetry.registration_drift_mm.unwrap() - 8.41).abs() < 1e-9);
        assert!(
            run.checks
                .iter()
                .any(|c| c.id == "registration_integrity" && !c.passed)
        );
        assert!(two_head_run(|rows| rows[1]["corexyDriftMm"] = 0.5.into()).passed);
        assert!(!two_head_run(|rows| rows[1]["corexyDriftMm"] = 0.51.into()).passed);
        assert!(
            !two_head_run(|rows| rows[1]["corexyOrigin"] = serde_json::json!({"x":13.4,"y":0.9}))
                .passed
        );
    }
}
