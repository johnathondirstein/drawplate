#![forbid(unsafe_code)]

//! Independent Final-Byte Snapmaker U1 G-Code Physics & Safety Verifier
//! (`crates/drawplate-u1-core/src/gcode_verify.rs`).
//!
//! Runs AFTER every slicer and post-processor transform on the exact executable G-code bytes.
//! Independently simulates Snapmaker U1 Klipper modal semantics (`gcode_move.py`, `gcode_arcs.py`,
//! `extruder.py`):
//! 1. Compact & spaced word tokenization (`M104S220`, `G01X10Y20E1`, `T0`, `A0/A1`, omitted `S -> 0`).
//! 2. Exact `gcode_move.py` physical vs. coordinate offsets (`G92` shifts `base_pos` without teleporting
//!    physical coordinates; `G91` forces relative extrusion even under `M82`; `M220/M221` scaling).
//! 3. Per-head retraction debt tracking so moving unretractions do not inflate deposition AND
//!    stationary positive extrusion beyond retract debt is still verified for heating, flow, and head auth.
//! 4. Exact `gcode_arcs.py` `G2/G3` semantics (`G17/G18/G19`, rejects relative arcs, `R` arcs, and
//!    missing `IJ/IK/JK`; computes true helical arc length including full `2*PI*r` circles and swept XY extrema).
//! 5. Confirmed thermal verification (`M109` or a head's first prime confirms heat; after that, an
//!    `M104` counts once enough printing time has passed, see `replay/heat.rs`; absent heating fails
//!    closed when `require_heat_before_extrude = true`).
//! 6. Qualified U1 printable bed bounds (`[0.5..270.5] x [1.0..271.0] x [0.0..270.05]`) and strict
//!    `400 / 600 um` physical nozzle whitelist + mixed-diameter firmware gate (`print_task_config.py`).
//! 7. Spatial deposited-material occupancy grid detecting low travel moves directly through previously
//!    deposited parts (`TRAVEL_THROUGH_DEPOSITED_PART`, fixing Astra Monograph Pillar 2.5!).
//!    Filaments above T3 are replayed on a free head (`extra_tools.rs`) and never end in a PASS.
//! 8. Pressure Advance single-authority check (`SET_PRESSURE_ADVANCE` after `FLOW_APPLY_CALIBRATE_K`).
//!    `SM_PRINT_FLOW_CALIBRATE` is no conflict: the firmware obeys only one of the two.
//! 9. Labelled prime-tower paths printed through part or support paths (`PRIME_TOWER_CROSSES_PART`).

use crate::file_settings::FileSettings;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::{PI, TAU};

const FILAMENT_175_AREA_MM2: f64 = PI * 0.875 * 0.875;
const GRID_CELL_MM: f64 = 0.25;
const GRID_DIM: usize = 1120; // covers [0..280 mm] in X and Y at 0.25 mm resolution (5.0 MB f32)
const BEAD_HALF_WIDTH_MM: f64 = 0.40; // covers 0.4 mm nozzle beads (up to 0.80 mm Arachne width)
const BEAD_HALF_WIDTH_06_MM: f64 = 0.55; // covers 0.6 mm nozzle Arachne beads (up to 1.10 mm width)
const MIN_OCCUPIED_Z_MM: f64 = 0.05;
const TRAVEL_CLEARANCE_TOLERANCE_MM: f64 = 0.16;
const TILE_CELLS: usize = 16;
const TILE_DIM: usize = GRID_DIM / TILE_CELLS;
const FLOAT_BOUNDARY_EPS_MM: f64 = 3e-5; // absorbs f32 occupancy ULP up to Z=270 mm (0.03 um)
const MICRO_BEAD_MAX_E_MM: f64 = 0.00005; // 1-ULP 0.001 mm XY rounding on 0.4 mm nozzle (0.42x0.20/2.405 = 0.000035 mm)
const MICRO_BEAD_MAX_E_06_MM: f64 = 0.00010; // 1-ULP 0.001 mm XY rounding on 0.6 mm nozzle (0.78x0.28/2.405 = 0.000091 mm)
const FLOW_EPSILON_MM3_S: f64 = 1e-4;

fn bead_half_width_for_nozzle(diameter_um: Option<u32>) -> f64 {
    if diameter_um.unwrap_or(400) >= 600 {
        BEAD_HALF_WIDTH_06_MM
    } else {
        BEAD_HALF_WIDTH_MM
    }
}

fn micro_bead_max_e_for_nozzle(diameter_um: Option<u32>) -> f64 {
    if diameter_um.unwrap_or(400) >= 600 {
        MICRO_BEAD_MAX_E_06_MM
    } else {
        MICRO_BEAD_MAX_E_MM
    }
}

fn default_density_g_cm3() -> f64 {
    1.24
}

fn default_head_max_bed_c() -> f64 {
    100.0
}

fn default_head_polymers() -> [String; 4] {
    ["PLA".into(), "PLA".into(), "PLA".into(), "PLA".into()]
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct U1HeadVerifySpec {
    pub diameter_um: Option<u32>,
    #[serde(default)]
    pub raw_diameter_mm: Option<f64>,
    #[serde(default)]
    pub raw_diameter_min_mm: Option<f64>,
    #[serde(default)]
    pub raw_diameter_max_mm: Option<f64>,
    pub qualified_flow_mm3_s: f64,
    #[serde(default = "default_density_g_cm3")]
    pub density_g_cm3: f64,
    #[serde(default = "default_head_max_bed_c")]
    pub max_bed_temp_c: f64,
}

impl U1HeadVerifySpec {
    pub const fn default_04() -> Self {
        Self {
            diameter_um: Some(400),
            raw_diameter_mm: None,
            raw_diameter_min_mm: None,
            raw_diameter_max_mm: None,
            qualified_flow_mm3_s: 15.0,
            density_g_cm3: 1.24,
            max_bed_temp_c: 100.0,
        }
    }
}

fn default_max_nozzle_temp_c() -> f64 {
    300.0
}

fn default_max_bed_temp_c() -> f64 {
    100.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct U1GcodeVerifyPolicy {
    pub heads: [U1HeadVerifySpec; 4],
    #[serde(default = "default_head_polymers")]
    pub head_polymers: [String; 4],
    /// Heads the caller named by material alone ("PEBA", not a preset or a grade).
    #[serde(skip)]
    pub family_only: [bool; 4],
    #[serde(default = "default_identity_map")]
    pub logical_to_physical_map: [usize; 4],
    #[serde(default)]
    pub expected_heads: Option<Vec<usize>>,
    pub firmware_supports_mapped_mixed_nozzles: bool,
    pub bed_min_x: f64,
    pub bed_max_x: f64,
    pub bed_min_y: f64,
    pub bed_max_y: f64,
    #[serde(default)]
    pub bed_min_z: f64,
    pub bed_max_z: f64,
    pub require_heat_before_extrude: bool,
    pub min_extrude_temp_c: f64,
    #[serde(default = "default_max_nozzle_temp_c")]
    pub max_nozzle_temp_c: f64,
    #[serde(default = "default_max_bed_temp_c")]
    pub max_bed_temp_c: f64,
    #[serde(default)]
    pub require_declared_nozzle: bool,
    #[serde(default)]
    pub require_non_empty_deposition: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_full_bed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_high_swaps: bool,
    #[serde(default)]
    pub detected_from_headers: bool,
    #[serde(default)]
    pub policy_source: String,
    /// Flow limits the G-code leaves out and the archive around it gives, per logical tool. Empty
    /// for a loose file and for G-code that lists every limit, so their receipts stay the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archive_flow_limits_mm3_s: Vec<Option<f64>>,
    /// Where the nozzle sizes came from: `default`, `override`, `headers`, `archive` or `missing`.
    /// Left out of the serialized policy so that existing receipt hashes stay valid.
    #[serde(skip)]
    pub nozzle_source: &'static str,
}

impl U1GcodeVerifyPolicy {
    fn material_sources(&self) -> [String; 4] {
        self.head_polymers.each_ref().map(|name| {
            if name == "Missing" {
                "missing"
            } else if crate::profiles::parse_polymer_kind(name).is_none() {
                "unknown"
            } else if self.policy_source == "headers" {
                "detected"
            } else if self.policy_source == "archive" {
                "archive"
            } else if self.policy_source == "live" {
                "live"
            } else if self.policy_source == "default" {
                "default"
            } else {
                "user-confirmed"
            }
            .to_owned()
        })
    }

    /// True when the caller chose the nozzle or materials instead of the file.
    pub(crate) fn override_active(&self) -> bool {
        self.nozzle_source == "override"
            || matches!(self.policy_source.as_str(), "custom" | "preset")
    }

    pub(crate) fn with_settings(
        &self,
        file: &FileSettings,
    ) -> (Self, crate::profiles::SupportSetting) {
        let mut effective = if self.policy_source == "auto-default" {
            let detected = crate::profiles::detect(file, None, None);
            Self {
                heads: detected.heads,
                head_polymers: detected.head_polymers,
                policy_source: detected.policy_source,
                detected_from_headers: detected.detected_from_headers,
                nozzle_source: detected.nozzle_source,
                ..self.clone()
            }
        } else {
            self.clone()
        };
        let support = crate::profiles::apply_flow_headers(file, &mut effective);
        (effective, support)
    }

    pub(crate) fn nozzle_range(&self, head: usize) -> (f64, f64) {
        let (lo, hi) = crate::profiles::parse_polymer_kind(&self.head_polymers[head])
            .map(|kind| kind.nozzle_range_c())
            .unwrap_or((170, 300));
        (
            self.min_extrude_temp_c.max(lo.into()),
            self.max_nozzle_temp_c.min(hi.into()),
        )
    }
}

fn default_identity_map() -> [usize; 4] {
    [0, 1, 2, 3]
}

impl Default for U1GcodeVerifyPolicy {
    fn default() -> Self {
        Self {
            heads: [U1HeadVerifySpec::default_04(); 4],
            head_polymers: default_head_polymers(),
            family_only: [false; 4],
            logical_to_physical_map: [0, 1, 2, 3],
            expected_heads: None,
            firmware_supports_mapped_mixed_nozzles: false,
            bed_min_x: 0.5,
            bed_max_x: 270.5,
            bed_min_y: 1.0,
            bed_max_y: 271.0,
            bed_min_z: 0.0,
            bed_max_z: 270.05,
            require_heat_before_extrude: true,
            min_extrude_temp_c: 170.0,
            max_nozzle_temp_c: 300.0,
            max_bed_temp_c: 100.0,
            require_declared_nozzle: false,
            require_non_empty_deposition: false,
            allow_full_bed: false,
            allow_high_swaps: false,
            detected_from_headers: false,
            policy_source: "default".into(),
            archive_flow_limits_mm3_s: Vec::new(),
            nozzle_source: "default",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadVerifySummary {
    pub extruding_moves: usize,
    pub deposited_mm3: f64,
    pub moving_deposited_mm3: f64,
    pub peak_flow_mm3_s: f64,
    pub peak_moving_flow_mm3_s: f64,
    pub peak_stationary_flow_mm3_s: f64,
    pub max_temp_target_c: f64,
    pub min_deposition_temp_c: Option<f64>,
    pub max_deposition_temp_c: Option<f64>,
    pub estimated_grams: f64,
    pub first_model_deposition_line: Option<usize>,
    pub first_model_deposition_layer: Option<usize>,
    pub first_model_deposition_z_mm: Option<f64>,
    pub used: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstDepositionEvent {
    pub head: usize,
    pub line: usize,
    pub layer: usize,
    pub z_mm: f64,
}

pub use drawplate_contracts::{BedThermalWindowSummary, FeatureExtrusionSummary, GcodeViolation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct U1GcodeVerifyReport {
    /// Unified status: `"PASS" | "FAIL" | "INCOMPLETE" | "INVALID"`.
    pub verdict: String,
    pub passed: bool,
    pub incomplete_coverage: bool,
    pub total_lines: usize,
    pub layer_count: usize,
    pub total_extruding_moves: usize,
    pub toolchange_count: usize,
    pub max_z_mm: f64,
    pub total_estimated_grams: f64,
    pub effective_max_bed_temp_c: f64,
    pub detected_from_headers: bool,
    pub head_polymers: [String; 4],
    #[serde(default)]
    pub material_sources: [String; 4],
    pub head_flow_caps_mm3_s: [f64; 4],
    pub head_nozzle_mm: [Option<f64>; 4],
    pub heads: [HeadVerifySummary; 4],
    pub first_deposition_events: Vec<FirstDepositionEvent>,
    pub pa_authority_conflict: bool,
    pub total_violation_count: usize,
    pub violation_counts_by_code: BTreeMap<String, usize>,
    pub unknown_macros_seen: Vec<String>,
    pub violations: Vec<GcodeViolation>,
    /// The first few of each kind. `advisory_counts_by_code` has the true totals.
    pub advisories: Vec<GcodeViolation>,
    #[serde(default)]
    pub advisory_counts_by_code: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_extrusion: Option<FeatureExtrusionSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed_thermal_window: Option<BedThermalWindowSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer1_bounds_mm: Option<[f64; 4]>,
    /// The same for the prime tower, which `layer1_bounds_mm` leaves out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer1_tower_bounds_mm: Option<[f64; 4]>,
    /// Total layers the file declares. `layer_count` is what it really contains.
    #[serde(default)]
    pub declared_layer_count: Option<usize>,
    /// The caller chose the nozzle or materials, so the applied values may differ from the file's.
    #[serde(default)]
    pub override_active: bool,
    #[serde(default)]
    pub file_declared_polymers: Vec<String>,
    #[serde(default)]
    pub applied_polymers: [String; 4],
    #[serde(default)]
    pub file_declared_nozzle_mm: Vec<f64>,
    #[serde(default)]
    pub applied_nozzle_mm: [Option<f64>; 4],
    #[serde(default)]
    pub nozzle_source: String,
    /// Named preset whose published flow limit was recognized, per physical head.
    #[serde(default)]
    pub recognized_presets: [Option<String>; 4],
    /// `violations` holds `details_shown` of `details_total` findings.
    #[serde(default)]
    pub details_truncated: bool,
    #[serde(default)]
    pub details_shown: usize,
    #[serde(default)]
    pub details_total: usize,
    /// Set for a sliced archive. `checked_scope` is `all_plates` only when the archive has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_scope: Option<String>,
}

impl U1GcodeVerifyReport {
    /// Say which plate of the archive this report covers.
    pub fn note_plate(&mut self, plate: Option<&drawplate_3mf::sliced::PlateInfo>) {
        if let Some(plate) = plate {
            self.plate_index = Some(plate.index);
            self.plate_count = Some(plate.count);
            self.checked_scope = Some(
                if plate.count > 1 {
                    "single_plate"
                } else {
                    "all_plates"
                }
                .into(),
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArcPlane {
    Xy,
    Xz,
    Yz,
}

pub(crate) mod words;
use words::*;
#[allow(clippy::too_many_arguments)]
mod occupancy;
use occupancy::*;
#[allow(clippy::too_many_arguments)]
mod contact;
use contact::*;
mod metadata;
use metadata::*;
#[derive(Debug, Clone)]
struct SavedGcodeState {
    abs_xyz: bool,
    abs_e: bool,
    speed_factor: f64,
    extrude_factor: f64,
    feed_mm_min: f64,
    base_x: f64,
    base_y: f64,
    base_z: f64,
    last_x: f64,
    last_y: f64,
    last_z: f64,
    pos_z_hi_delta: f64,
    base_z_hi_delta: f64,
    saved_active_e: f64,
    pos_x_known: bool,
    pos_y_known: bool,
    pos_z_known: bool,
}

/// Unified physical filament retract-debt accounting shared across G0/G1/G2/G3,
/// SET_GCODE_OFFSET MOVE=1, and RESTORE_GCODE_STATE MOVE=1 EXTRUDE=.
/// Retractions add to `retract_debt_mm[phys]`; advances consume debt exactly once.
fn account_retract_debt(
    retract_debt_mm: &mut [f64; 4],
    phys: usize,
    raw_delta_e: f64,
) -> (f64, f64) {
    if raw_delta_e < -1e-9 {
        retract_debt_mm[phys] += -raw_delta_e;
        (0.0, 0.0)
    } else if raw_delta_e > 1e-9 {
        let debt = retract_debt_mm[phys];
        if raw_delta_e <= debt {
            retract_debt_mm[phys] = debt - raw_delta_e;
            (0.0, raw_delta_e)
        } else {
            retract_debt_mm[phys] = 0.0;
            (raw_delta_e - debt, debt)
        }
    } else {
        (0.0, 0.0)
    }
}

fn parse_filament_used_header(
    raw: &str,
    extra: &crate::extra_tools::ExtraTools,
) -> Option<[bool; 4]> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix(';')?.trim();
    let after_key = ["filament used [mm]", "filament used [g]", "filament used [cm3]"]
        .iter()
        .find_map(|key| strip_prefix_any_case(rest, key))?;
    let val = after_key.trim().strip_prefix('=')?.trim();
    let mut used = [false; 4];
    for (idx, part) in extra.list(val).into_iter().enumerate() {
        let p = part.trim().trim_matches('"').trim_matches('\'');
        if let Ok(v) = p.parse::<f64>() {
            // Match Snapmaker `print_task_config.py:1263-1274` strictly greater-than-0.0001 usage threshold
            if v.is_finite() && v > 0.0001 {
                used[idx] = true;
            }
        }
    }
    Some(used)
}

fn is_exact_idle_or_discard_macro(upper_first: &str) -> bool {
    matches!(
        upper_first,
        "MOVE_TO_XY_IDLE_POSITION"
            | "MOVE_TO_XY_IDLE_POSITION_EXTRUDER"
            | "MOVE_TO_XY_IDLE_POSITION_EXTRUDER0"
            | "MOVE_TO_XY_IDLE_POSITION_EXTRUDER1"
            | "MOVE_TO_XY_IDLE_POSITION_EXTRUDER2"
            | "MOVE_TO_XY_IDLE_POSITION_EXTRUDER3"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION_EXTRUDER"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION_EXTRUDER0"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION_EXTRUDER1"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION_EXTRUDER2"
            | "MOVE_TO_DISCARD_FILAMENT_POSITION_EXTRUDER3"
    )
}

fn is_unsupported_motion_or_extrusion_cmd(upper_first: &str) -> bool {
    upper_first == "SET_EXTRUDER_ROTATION_DISTANCE"
        || upper_first == "SET_EXTRUDER_STEP_DISTANCE"
        || upper_first == "SYNC_EXTRUDER_MOTION"
        || upper_first == "FORCE_MOVE"
        || upper_first == "SET_KINEMATIC_POSITION"
        || upper_first == "MANUAL_STEPPER"
        || upper_first == "STEPPER_BUZZ"
        || upper_first == "VERIFY_PARK_POSITION"
        || upper_first == "CALIBER_CINEMA_PARK_FRAME"
        || (upper_first.starts_with("MOVE_TO_") && !is_exact_idle_or_discard_macro(upper_first))
}

fn is_calibration_probing_cmd(upper_first: &str) -> bool {
    matches!(
        upper_first,
        "BED_MESH_CALIBRATE"
            | "G29"
            | "QUAD_GANTRY_LEVEL"
            | "Z_TILT_ADJUST"
            | "SCREWS_TILT_CALCULATE"
            | "PROBE"
            | "PROBE_ACCURACY"
            | "PROBE_CALIBRATE"
            | "DELTA_CALIBRATE"
            | "SHAPER_CALIBRATE"
            | "INPUT_SHAPER_CALIBRATE"
            | "NOZZLE_CALIBRATE"
    )
}

#[derive(Debug, Default)]
pub(super) struct ViolationTracker {
    pub(super) items: Vec<GcodeViolation>,
    pub(super) total: usize,
    pub(super) counts: BTreeMap<String, usize>,
}

impl ViolationTracker {
    fn keep_only(&mut self, codes: &[&str]) {
        self.items.retain(|v| codes.contains(&v.code.as_str()));
        self.counts.retain(|code, _| codes.contains(&code.as_str()));
        self.total = self.counts.values().sum();
    }
}

fn push_violation(log: &mut ViolationTracker, line: usize, code: &str, detail: String) {
    record_violation(
        log,
        GcodeViolation {
            line,
            code: code.into(),
            detail,
            ..Default::default()
        },
    );
}

/// One listed finding that stands for `times` equal ones. The count stays exact.
fn push_repeated(
    log: &mut ViolationTracker,
    line: usize,
    code: &str,
    detail: String,
    times: usize,
) {
    push_violation(log, line, code, detail);
    let more = times.saturating_sub(1);
    log.total += more;
    *log.counts.entry(code.into()).or_default() += more;
}

fn temperature_violation(
    log: &mut ViolationTracker,
    line: usize,
    head: Option<usize>,
    limit: f64,
    detail: String,
) {
    record_violation(
        log,
        GcodeViolation {
            line,
            code: "EXCESSIVE_TEMPERATURE".into(),
            detail,
            toolhead: head.map(|h| h + 1),
            heater: Some(if head.is_some() { "nozzle" } else { "bed" }.into()),
            limit_c: Some(limit),
        },
    );
}

fn record_violation(log: &mut ViolationTracker, finding: GcodeViolation) {
    let code = finding.code.as_str();
    log.total += 1;
    *log.counts.entry(code.to_string()).or_insert(0) += 1;
    let violations = &mut log.items;
    let same_code_count = violations.iter().filter(|v| v.code == code).count();
    if same_code_count == 0 {
        if violations.len() >= 48
            && let Some(evict_idx) = violations
                .iter()
                .rposition(|cand| violations.iter().filter(|v| v.code == cand.code).count() > 1)
        {
            violations.remove(evict_idx);
        }
        if violations.len() < 48 {
            violations.push(finding);
        }
    } else if violations.len() < 48 && same_code_count < 8 {
        violations.push(finding);
    }
}

/// Exact names only. A macro missing from this list makes the check INCOMPLETE until it is reviewed.
fn is_known_benign_klipper_macro(upper_first: &str) -> bool {
    upper_first == "SM_PRINT_CHECK_SWITCH_EXTRUDER"
        || matches!(
            upper_first,
            "EXCLUDE_OBJECT"
                | "EXCLUDE_OBJECT_DEFINE"
                | "EXCLUDE_OBJECT_START"
                | "EXCLUDE_OBJECT_END"
                | "EXCLUDE_OBJECT_RESET"
                | "TIMELAPSE_START"
                | "TIMELAPSE_STOP"
                | "TIMELAPSE_TAKE_FRAME"
                | "TIMELAPSE_RENDER"
                | "SET_PURIFIER_MODE"
                | "SET_FAN_SPEED"
                | "SET_LED"
                | "SET_LED_TEMPLATE"
                | "SET_GCODE_VARIABLE"
                | "BED_MESH_PROFILE"
                | "BED_MESH_CLEAR"
                | "BED_MESH_MAP"
                | "BED_MESH_OUTPUT"
                | "BED_MESH_OFFSET"
                | "DEFECT_DETECTION_START"
                | "DEFECT_DETECTION_STOP"
                | "DEFECT_DETECTION_END"
                // Stock Orca 2.4.3 emits this one before every layer change.
                | "DEFECT_DETECTION_DETECT"
                | "DEFECT_DETECTION_DETECT_BED"
                | "DEFECT_DETECT_NOODLE_FIRST"
                | "PRINT_START"
                | "START_PRINT"
                | "PRINT_END"
                | "END_PRINT"
                | "CLEAR_PAUSE"
                | "PAUSE"
                | "RESUME"
                | "CANCEL_PRINT"
                | "SDCARD_RESET_FILE"
                | "ROUGHLY_CLEAN_NOZZLE"
                | "ROUGHLY_CLEAN_NOZZLE_WITH_DISCARD"
                | "CLEAN_NOZZLE"
                | "RESPOND"
                | "SET_DISPLAY_TEXT"
                | "STATUS"
                | "G4"
                | "G10"
                | "G11"
                | "G20"
                | "G21"
                | "M0"
                | "M1"
                | "M73"
                | "M84"
                | "M106"
                | "M107"
                | "M117"
                | "M118"
                | "M141"
                | "M191"
                | "M201"
                | "M203"
                | "M204"
                | "M205"
                | "M206"
                | "M400"
                | "M486"
                | "M600"
                | "M900"
                | "SET_STEPPER_ENABLE"
                | "TEMPERATURE_WAIT"
                | "UPDATE_DELAYED_GCODE"
                | "SET_INPUT_SHAPER"
                | "INNER_WAIT_NOZZLE_TEMP"
                | "INNER_CLEAN_NOZZLE"
                | "INNER_PREPARE_PRINT"
                | "INNER_PRINT_START"
                | "INNER_PRINT_END"
                | "FILAMENT_DETECT_ENABLE"
                | "FILAMENT_DETECT_DISABLE"
        )
}

/// Heater commands without a public definition. What they say about heat is taken at its worst.
fn is_undocumented_heater_cmd(upper_first: &str) -> bool {
    matches!(
        upper_first,
        "INNER_SET_EXTRUDER_TEMP" | "INNER_EXTRUDER_PREHEAT"
    )
}

/// Two switches Snapmaker's upstream OrcaSlicer profile sets before `PRINT_START`. They move and
/// heat nothing, but only in exactly this form.
fn is_print_option(upper_first: &str, args: &str) -> bool {
    matches!(
        upper_first,
        "SET_PRINT_AUTO_BED_LEVELING" | "SET_TIME_LAPSE_CAMERA"
    ) && matches!(args.to_ascii_uppercase().as_str(), "ENABLE=0" | "ENABLE=1")
}

fn map_tool(policy: &U1GcodeVerifyPolicy, logical_tool: usize, apply_map: bool) -> Option<usize> {
    if logical_tool >= 4 {
        return None;
    }
    let phys = if apply_map {
        policy.logical_to_physical_map[logical_tool]
    } else {
        logical_tool
    };
    if phys < 4 { Some(phys) } else { None }
}

mod features;
mod replay;
use motion::{Move, Path};
use replay::{Replay, Spatial};
mod arc;
mod bead;
mod classic;
mod deposition;
mod dispatch;
pub(crate) use dispatch::safe_feed;
mod finish;
pub(crate) use finish::RunFacts;
mod flow;
mod footing;
mod lane;
mod motion;
mod offset;
mod pickup;
mod restore;
mod support_layers;
mod toolpath;
mod tower_crossing;
pub use toolpath::{
    MAX_TOOLPATH_SEGMENTS, ToolpathPreviewData, ToolpathPreviewMeta, ViolationMarker,
};

#[derive(Default)]
pub(crate) struct PatchPlan {
    pub clamps: BTreeMap<usize, (u32, f64)>,
    pub waits: BTreeMap<usize, (usize, f64)>,
}

pub(crate) fn collect_patches(gcode: &str, policy: &U1GcodeVerifyPolicy) -> PatchPlan {
    let file = FileSettings::read(gcode);
    let (effective, support) = policy.with_settings(&file);
    let policy = &effective;
    let mut state = Replay::new(policy, support, false);
    state.read_declarations(file.text(), policy);
    state.patches = Some(PatchPlan::default());
    for (idx, raw) in gcode.lines().enumerate() {
        state.process(raw, idx + 1, policy);
    }
    // A slower feed for a nozzle Drawplate has no limits for would be a guess.
    if state.unsupported_nozzle_um(policy).is_some() {
        return PatchPlan::default();
    }
    state.patches.unwrap()
}

pub fn verify_u1_gcode(gcode: &str, policy: &U1GcodeVerifyPolicy) -> U1GcodeVerifyReport {
    let file = FileSettings::read(gcode);
    let (effective, support) = policy.with_settings(&file);
    let policy = &effective;
    Replay::checked(gcode, &file, policy, support, false).finish(policy)
}

/// A finished replay of a file that is not in memory.
pub(crate) struct Replayed(Replay);

impl Replayed {
    /// `effective` and `support` come from [`U1GcodeVerifyPolicy::with_settings`]. `each_pass` hands
    /// the whole file to the closure, piece by piece and each piece ending where a line ends, until
    /// that returns `false`. It can be called twice.
    pub(crate) fn run<E>(
        file: &FileSettings,
        effective: &U1GcodeVerifyPolicy,
        support: crate::profiles::SupportSetting,
        preview: bool,
        mut each_pass: impl FnMut(&mut dyn FnMut(&str) -> bool) -> Result<(), E>,
    ) -> Result<Self, E> {
        Replay::checked_with(file, effective, support, preview, |state| {
            each_pass(&mut |piece| state.feed(piece, effective))
        })
        .map(Self)
    }

    pub(crate) fn report(self, effective: &U1GcodeVerifyPolicy) -> U1GcodeVerifyReport {
        self.0.finish(effective)
    }

    pub(crate) fn preview(self, effective: &U1GcodeVerifyPolicy) -> ToolpathPreviewData {
        self.0.finish_with_preview(effective)
    }
}

/// Everything the replay takes from the settings, to compare two ways of reading them.
#[cfg(test)]
pub(crate) fn declared_debug(gcode: &str, policy: &U1GcodeVerifyPolicy) -> String {
    format!("{:?}", replay::declared::Declared::read(gcode, policy))
}

/// Verify G-code and extract packed Canvas2D toolpath segments + clickable violation markers
/// in one pass, replaying with the full grid if a height bound is inconclusive.
pub fn verify_and_extract_toolpath(
    gcode: &str,
    policy: &U1GcodeVerifyPolicy,
) -> ToolpathPreviewData {
    let file = FileSettings::read(gcode);
    let (effective, support) = policy.with_settings(&file);
    let policy = &effective;
    Replay::checked(gcode, &file, policy, support, true).finish_with_preview(policy)
}

/// Byte-level entrypoint that rejects `.3mf` ZIP archives, gzip/PNG binaries, NUL bytes,
/// and non-UTF-8 payloads immediately (`BINARY_OR_ARCHIVE_INPUT`, preventing OrcaSlicer #16954).
pub fn verify_u1_gcode_bytes(bytes: &[u8], policy: &U1GcodeVerifyPolicy) -> U1GcodeVerifyReport {
    match decode_gcode_bytes(bytes, policy) {
        Ok(text) => verify_u1_gcode(text, policy),
        Err(report) => *report,
    }
}

/// Byte-level entrypoint for verification + interactive Canvas2D toolpath extraction.
pub fn verify_and_extract_toolpath_bytes(
    bytes: &[u8],
    policy: &U1GcodeVerifyPolicy,
) -> ToolpathPreviewData {
    match decode_gcode_bytes(bytes, policy) {
        Ok(text) => verify_and_extract_toolpath(text, policy),
        Err(report) => toolpath::empty_preview_for_report(*report),
    }
}

/// A CR on its own does not end a line here, so a comment before it would hide the command after it.
fn has_bare_cr(bytes: &[u8]) -> bool {
    let next = bytes.get(1..).unwrap_or_default();
    // Without an early exit, the compiler compares many bytes at once.
    let inside = bytes
        .iter()
        .zip(next)
        .fold(false, |any, (&b, &after)| any | ((b == b'\r') & (after != b'\n')));
    inside || bytes.last() == Some(&b'\r')
}

/// The start of a file that is an archive, an image or UTF-16, whatever follows.
fn has_binary_signature(bytes: &[u8]) -> bool {
    [
        &b"\xff\xfe"[..],
        b"\xfe\xff",
        b"PK\x03\x04",
        b"PK\x05\x06",
        b"\x1f\x8b",
        b"\x89PNG\r\n\x1a\n",
    ]
    .iter()
    .any(|signature| bytes.starts_with(signature))
}

/// The text of one piece of a file, or `None` for anything [`decode_gcode_bytes`] refuses.
pub(crate) fn plain_piece(piece: &[u8], starts_file: bool) -> Option<&str> {
    if (starts_file && has_binary_signature(piece)) || piece.contains(&0) || has_bare_cr(piece) {
        return None;
    }
    std::str::from_utf8(piece).ok()
}

/// Validates raw G-code bytes against binary/archive signatures and UTF-8 encoding.
pub fn decode_gcode_bytes<'a>(
    bytes: &'a [u8],
    policy: &U1GcodeVerifyPolicy,
) -> Result<&'a str, Box<U1GcodeVerifyReport>> {
    // UTF-16 text is full of NUL bytes, so its byte order mark must be checked first.
    let invalid_reason = if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        Some("This file is UTF-16 text. Save it as UTF-8 and check it again.")
    } else if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        Some(
            "This file is a ZIP / .3mf project archive, not plain-text G-code. Slice it first or inspect it in .3mf mode.",
        )
    } else if bytes.starts_with(b"\x1f\x8b") {
        Some(
            "This file is gzip-compressed binary data, not plain-text G-code. Decompress it before checking.",
        )
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("This file is a PNG image, not plain-text G-code.")
    } else if bytes.contains(&0) {
        Some(
            "This file contains NUL bytes and appears to be binary data rather than plain-text G-code.",
        )
    } else {
        None
    };

    if let Some(reason) = invalid_reason {
        return Err(Box::new(invalid_input_report(
            policy,
            "BINARY_OR_ARCHIVE_INPUT",
            reason.to_owned(),
        )));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| {
        Box::new(invalid_input_report(
            policy,
            "BINARY_OR_ARCHIVE_INPUT",
            "This file is not valid UTF-8 text and cannot be parsed as Snapmaker U1 G-code."
                .to_owned(),
        ))
    })?;
    if has_bare_cr(bytes) {
        return Err(Box::new(invalid_input_report(
            policy,
            "UNSUPPORTED_LINE_ENDINGS",
            "This file has a CR that is not followed by LF. Save it with LF or CRLF line endings and check it again.".to_owned(),
        )));
    }
    Ok(text)
}

fn invalid_input_report(
    policy: &U1GcodeVerifyPolicy,
    code: &str,
    detail: String,
) -> U1GcodeVerifyReport {
    let mut counts = BTreeMap::new();
    counts.insert(code.to_owned(), 1);
    U1GcodeVerifyReport {
        verdict: "INVALID".to_owned(),
        passed: false,
        incomplete_coverage: false,
        total_lines: 0,
        layer_count: 0,
        total_extruding_moves: 0,
        toolchange_count: 0,
        max_z_mm: 0.0,
        total_estimated_grams: 0.0,
        effective_max_bed_temp_c: policy.max_bed_temp_c,
        detected_from_headers: policy.detected_from_headers,
        head_polymers: policy.head_polymers.clone(),
        material_sources: policy.material_sources(),
        head_flow_caps_mm3_s: std::array::from_fn(|i| policy.heads[i].qualified_flow_mm3_s),
        head_nozzle_mm: std::array::from_fn(|i| {
            policy.heads[i].diameter_um.map(|u| u as f64 / 1000.0)
        }),
        heads: Default::default(),
        first_deposition_events: Vec::new(),
        pa_authority_conflict: false,
        total_violation_count: 1,
        violation_counts_by_code: counts,
        unknown_macros_seen: Vec::new(),
        violations: vec![GcodeViolation {
            line: 0,
            code: code.to_owned(),
            detail,
            ..Default::default()
        }],
        advisories: Vec::new(),
        advisory_counts_by_code: BTreeMap::new(),
        feature_extrusion: None,
        bed_thermal_window: None,
        layer1_bounds_mm: None,
        layer1_tower_bounds_mm: None,
        declared_layer_count: None,
        override_active: policy.override_active(),
        file_declared_polymers: Vec::new(),
        applied_polymers: policy.head_polymers.clone(),
        file_declared_nozzle_mm: Vec::new(),
        applied_nozzle_mm: std::array::from_fn(|i| {
            policy.heads[i].diameter_um.map(|u| f64::from(u) / 1000.0)
        }),
        nozzle_source: policy.nozzle_source.to_owned(),
        recognized_presets: Default::default(),
        details_truncated: false,
        details_shown: 1,
        details_total: 1,
        plate_index: None,
        plate_count: None,
        checked_scope: None,
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests;

#[cfg(test)]
mod regressions;
