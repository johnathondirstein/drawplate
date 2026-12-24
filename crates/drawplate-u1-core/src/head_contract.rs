#![forbid(unsafe_code)]

//! Compare sliced tools with the physical U1 heads. T0 maps to H1 by default.
use crate::profiles::parse_polymer_kind;
use drawplate_contracts::FilamentKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How far below the tag's first-layer temperature a file may go without a note.
pub const FIRST_LAYER_SLACK_C: f64 = 5.0;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHeadState {
    pub head: u8,
    pub material: Option<String>,
    #[serde(alias = "sub_type")]
    pub sub_type: Option<String>,
    #[serde(alias = "nozzle_mm")]
    pub nozzle_mm: Option<f64>,
    #[serde(alias = "feed_state")]
    pub feed_state: String,
    #[serde(alias = "filament_detected")]
    pub filament_detected: Option<bool>,
    #[serde(default, alias = "disable_auto")]
    pub disable_auto: bool,
    #[serde(default, alias = "rfid_present")]
    pub rfid_present: bool,
    #[serde(alias = "rfid_hotend_min_c")]
    pub rfid_hotend_min_c: Option<f64>,
    #[serde(alias = "rfid_hotend_max_c")]
    pub rfid_hotend_max_c: Option<f64>,
    /// First-layer nozzle temperature the spool tag recommends.
    #[serde(default, alias = "rfid_first_layer_c")]
    pub rfid_first_layer_c: Option<f64>,
    #[serde(alias = "rfid_bed_temp_c")]
    pub rfid_bed_temp_c: Option<f64>,
    #[serde(alias = "rfid_drying_temp_c")]
    pub rfid_drying_temp_c: Option<f64>,
    #[serde(alias = "rfid_drying_hours")]
    pub rfid_drying_hours: Option<f64>,
    #[serde(alias = "rfid_sku")]
    pub rfid_sku: Option<u64>,
    #[serde(alias = "rfid_manufacturer")]
    pub rfid_manufacturer: Option<String>,
    #[serde(alias = "pressure_advance")]
    pub pressure_advance: Option<f64>,
    #[serde(alias = "dock_state")]
    pub dock_state: Option<String>,
    #[serde(alias = "park_pin")]
    pub park_pin: Option<bool>,
    #[serde(alias = "active_pin")]
    pub active_pin: Option<bool>,
    #[serde(alias = "grab_valid_pin")]
    pub grab_valid_pin: Option<bool>,
    #[serde(alias = "extruder_offset")]
    pub extruder_offset: Option<[f64; 3]>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlicedHeadRequirement {
    #[serde(alias = "tool_index")]
    pub tool_index: u8,
    pub used: bool,
    pub material: String,
    #[serde(alias = "nozzle_mm")]
    pub nozzle_mm: Option<f64>,
    #[serde(alias = "first_layer_temp_c")]
    pub first_layer_temp_c: Option<f64>,
    #[serde(alias = "max_temp_c")]
    pub max_temp_c: Option<f64>,
    #[serde(alias = "min_temp_c")]
    pub min_temp_c: Option<f64>,
    #[serde(alias = "min_deposition_temp_c")]
    pub min_deposition_temp_c: Option<f64>,
    #[serde(alias = "max_deposition_temp_c")]
    pub max_deposition_temp_c: Option<f64>,
    #[serde(default, alias = "has_explicit_pa")]
    pub has_explicit_pa: bool,
    #[serde(alias = "layer_height_mm")]
    pub layer_height_mm: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractFinding {
    pub severity: String,
    pub code: String,
    pub head: u8,
    pub title: String,
    pub detail: String,
    pub delta_v_pa_mm_s: Option<f64>,
    pub delta_q_pa_mm3_s: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentSolver {
    pub total_permutations: usize,
    pub feasible_count: usize,
    pub current_identity_valid: bool,
    pub best_mapping: Option<[u8; 4]>,
    pub feasible_mappings: Vec<[u8; 4]>,
    pub missing_materials: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadContractReport {
    pub findings: Vec<ContractFinding>,
    pub assignment_solver: AssignmentSolver,
}

impl SlicedHeadRequirement {
    fn temperatures(&self) -> impl Iterator<Item = f64> {
        [
            self.first_layer_temp_c,
            self.min_temp_c,
            self.max_temp_c,
            self.min_deposition_temp_c,
            self.max_deposition_temp_c,
        ]
        .into_iter()
        .flatten()
    }
}

impl LiveHeadState {
    fn loaded(&self) -> bool {
        self.filament_detected == Some(true) && self.feed_ready()
    }

    /// `disable_auto` means the spool bypasses the feeder, whatever its material. The feeder then
    /// cannot say that the head is loaded, but a fault or a feed in progress still counts.
    fn feed_ready(&self) -> bool {
        self.feed_state == "loaded"
            || (self.disable_auto
                && !matches!(self.feed_state.as_str(), "preloaded" | "error" | "moving"))
    }

    /// A direct-fed head whose toolhead sensor did not report. Nothing says that it is empty.
    /// A head in `error` or `moving` is never silent, because `feed_ready` is false for both.
    fn sensor_silent(&self) -> bool {
        self.disable_auto && self.filament_detected.is_none() && self.feed_ready()
    }

    fn family(&self) -> Option<FilamentKind> {
        let name = self.material.as_deref()?;
        parse_polymer_kind(&format!(
            "{name} {}",
            self.sub_type.as_deref().unwrap_or_default()
        ))
    }

    fn violations(&self, req: &SlicedHeadRequirement) -> (Option<f64>, Option<f64>) {
        if !self.rfid_present {
            return (None, None);
        }
        let cold = req
            .temperatures()
            .filter(|&t| self.rfid_hotend_min_c.is_some_and(|min| t < min))
            .reduce(f64::min);
        let hot = req
            .temperatures()
            .filter(|&t| self.rfid_hotend_max_c.is_some_and(|max| t > max))
            .reduce(f64::max);
        (cold, hot)
    }

    fn compatible(&self, req: &SlicedHeadRequirement) -> bool {
        self.loaded()
            && self
                .family()
                .zip(parse_polymer_kind(&req.material))
                .is_some_and(|(a, b)| a == b)
            && self.fits_nozzle(req) == Some(true)
            && self.violations(req) == (None, None)
    }

    /// `None` when the printer does not report which nozzle is fitted.
    fn fits_nozzle(&self, req: &SlicedHeadRequirement) -> Option<bool> {
        let live = self.nozzle_mm.filter(|&d| d > 0.0)?;
        Some(
            req.nozzle_mm
                .is_none_or(|needed| (live - needed).abs() < 1e-6),
        )
    }

    fn finding(&self, severity: &str, code: &str, title: &str, detail: String) -> ContractFinding {
        ContractFinding {
            head: self.head,
            severity: severity.into(),
            code: code.into(),
            title: title.into(),
            detail,
            delta_v_pa_mm_s: None,
            delta_q_pa_mm3_s: None,
        }
    }

    fn active(&self) -> bool {
        self.dock_state.as_deref() == Some("ACTIVATE") || self.active_pin == Some(true)
    }

    fn hardware_findings(&self, multiple_active: bool, findings: &mut Vec<ContractFinding>) {
        if self.rfid_present && self.feed_state == "empty" && self.filament_detected != Some(true) {
            findings.push(self.finding(
                if self.sensor_silent() { "warning" } else { "error" },
                "UNLOADED_GHOST_RFID",
                "Spool tag without filament",
                "The feeder reads a tag but reports an empty path. Check the filament before printing.".into(),
            ));
        }
        let pins = (self.park_pin, self.active_pin, self.grab_valid_pin);
        let valid = match self.dock_state.as_deref() {
            Some("PARKED") => pins == (Some(true), Some(false), Some(false)),
            Some("ACTIVATE") => pins == (Some(false), Some(true), Some(true)),
            None => pins == (None, None, None),
            _ => false,
        };
        if !valid || (multiple_active && self.active()) {
            findings.push(
                self.finding(
                    "error",
                    "HALL_DOCK_PIN_ANOMALY",
                    "Check the head latch",
                    if multiple_active && self.active() {
                        "More than one head appears active. Check the carriage and docks."
                    } else {
                        "The dock state and latch sensors do not confirm a secure position."
                    }
                    .into(),
                ),
            );
        }
        if self.head > 1 && self.extruder_offset == Some([0.0; 3]) {
            findings.push(self.finding(
                "warning",
                "EXTRUDER_OFFSET_SPREAD_HIGH",
                "Check head calibration",
                "All three offsets are zero. Check the head alignment before printing.".into(),
            ));
        }
        if self.rfid_present
            && matches!(
                self.family(),
                Some(
                    FilamentKind::PETGCF | FilamentKind::TPU | FilamentKind::PA | FilamentKind::ABS
                )
            )
            && let (Some(temp), Some(hours)) = (self.rfid_drying_temp_c, self.rfid_drying_hours)
        {
            findings.push(self.finding(
                "info",
                "HYGROSCOPIC_DRYING_REMINDER",
                "Spool drying guide",
                format!("The spool tag recommends {temp} C for {hours} hours."),
            ));
        }
    }

    fn sliced_findings(&self, req: &SlicedHeadRequirement, findings: &mut Vec<ContractFinding>) {
        // Missing evidence is a warning. Only a reading that contradicts the file is an error.
        if self.sensor_silent() {
            findings.push(self.finding("warning", "FILAMENT_NOT_LOADED", "Filament not confirmed",
                format!("Head {} is fed directly and its filament sensor did not report. Check the filament before printing.", self.head)));
        } else if !self.loaded() {
            findings.push(self.finding(
                "error",
                "FILAMENT_NOT_LOADED",
                "Load filament",
                "Confirm filament at the required head before printing.".into(),
            ));
        }
        // The wrong polymer is an error of its own. Missing evidence on this or another head must
        // not turn it into an incomplete check.
        if (self.loaded() || self.sensor_silent())
            && let (Some(live), Some(needed)) = (self.family(), parse_polymer_kind(&req.material))
            && live != needed
        {
            findings.push(self.finding(
                "error",
                "MATERIAL_MISMATCH",
                "Wrong filament",
                format!(
                    "Head {} has {}. The file needs {}.",
                    self.head,
                    live.slicer_label(),
                    needed.slicer_label()
                ),
            ));
        }
        let needed = req
            .nozzle_mm
            .map_or("a nozzle of unstated size".to_owned(), |d| {
                format!("a {d} mm nozzle")
            });
        match (self.fits_nozzle(req), self.nozzle_mm) {
            (Some(true), _) => {}
            (Some(false), Some(live)) => findings.push(self.finding(
                "error",
                "NOZZLE_DIAMETER_MISMATCH",
                "Wrong nozzle size",
                format!(
                    "Head {} has a {live} mm nozzle. The file needs {needed}.",
                    self.head
                ),
            )),
            _ => findings.push(self.finding(
                "warning",
                "MISSING_LIVE_NOZZLE",
                "Nozzle size unknown",
                format!(
                    "The printer does not report a nozzle for head {}. The file needs {needed}.",
                    self.head
                ),
            )),
        }
        let (cold, hot) = self.violations(req);
        if let (Some(t), Some(limit)) = (cold, self.rfid_hotend_min_c) {
            findings.push(self.finding(
                "error",
                "RFID_TEMP_BELOW_SPOOL_TAG",
                "Print temperature too low",
                format!("The file calls for {t} C. The spool tag minimum is {limit} C."),
            ));
        }
        if let (Some(t), Some(limit)) = (hot, self.rfid_hotend_max_c) {
            findings.push(self.finding(
                "error",
                "RFID_TEMP_EXCEEDS_SPOOL_TAG",
                "Print temperature too high",
                format!("The file calls for {t} C. The spool tag maximum is {limit} C."),
            ));
        }
        // Without a first-layer temperature, the hottest printing temperature is the most it can be.
        if self.rfid_present
            && cold.is_none()
            && let (Some(first), Some(tag)) = (
                req.first_layer_temp_c.or(req.max_deposition_temp_c),
                self.rfid_first_layer_c,
            )
            && first + FIRST_LAYER_SLACK_C < tag
        {
            findings.push(self.finding(
                "warning",
                "RFID_FIRST_LAYER_TEMP_UNDERSHOOT",
                "First layer cooler than the spool tag",
                format!("The file prints the first layer at {first} C at most. The spool tag recommends {tag} C, and a cooler first layer can fail to stick. Raise the first-layer nozzle temperature in Orca, then slice and export again."),
            ));
        }
        if let Some(k) = self.pressure_advance.filter(|&k| k >= 0.08)
            && !req.has_explicit_pa
            && matches!(
                parse_polymer_kind(&req.material),
                Some(
                    FilamentKind::PLA
                        | FilamentKind::PETG
                        | FilamentKind::PETGCF
                        | FilamentKind::ABS
                        | FilamentKind::ASA
                )
            )
        {
            let mut risk = self.finding(
                "error",
                "STALE_TPU_PA_CLOG_RISK",
                "Check pressure advance",
                format!("The file leaves pressure advance at {k} s. Check the rigid filament setting to avoid a clog."),
            );
            if let (Some(nozzle), Some(layer)) =
                (req.nozzle_mm.or(self.nozzle_mm), req.layer_height_mm)
            {
                let area = std::f64::consts::PI * (1.75_f64 / 2.0).powi(2);
                let ratio = nozzle * layer / area;
                let dv = k * 5000.0 * ratio;
                let dq = dv * area;
                risk.delta_v_pa_mm_s = Some(dv);
                risk.delta_q_pa_mm3_s = Some(dq);
                risk.detail.push_str(&format!(
                    " At 5000 mm/s² the estimated extra feed is {dv:.2} mm/s ({dq:.2} mm³/s)."
                ));
            }
            findings.push(risk);
        }
    }
}

const IDENTITY: [u8; 4] = [1, 2, 3, 4];

fn permutations(mapping: &mut [u8; 4], index: usize, visit: &mut impl FnMut([u8; 4])) {
    if index == mapping.len() {
        visit(*mapping);
        return;
    }
    for i in index..mapping.len() {
        mapping.swap(i, index);
        permutations(mapping, index + 1, visit);
        mapping.swap(i, index);
    }
}

fn solve(tools: &[&SlicedHeadRequirement], heads: [&LiveHeadState; 4]) -> AssignmentSolver {
    let mut matches = [[true; 4]; 4];
    let mut demand = BTreeMap::new();
    for req in tools {
        matches[req.tool_index as usize] = heads.map(|h| h.compatible(req));
        let label = parse_polymer_kind(&req.material).map_or("Unknown", |k| k.slicer_label());
        *demand.entry(label).or_insert(0usize) += 1;
    }
    let mut missing_materials = Vec::new();
    let mut shortages = Vec::new();
    for (label, required) in demand {
        let loaded = heads
            .iter()
            .filter(|h| h.loaded() && h.family().is_some_and(|k| k.slicer_label() == label))
            .count();
        if loaded < required {
            missing_materials.extend(std::iter::repeat_n(label.to_string(), required - loaded));
            shortages.push(format!("{label} ({required} needed, {loaded} loaded)"));
        }
    }
    let mut total_permutations = 0;
    let mut feasible_mappings = Vec::new();
    let mut initial = IDENTITY;
    permutations(&mut initial, 0, &mut |m| {
        total_permutations += 1;
        if m.iter()
            .enumerate()
            .all(|(t, &h)| matches[t][usize::from(h - 1)])
        {
            feasible_mappings.push(m);
        }
    });
    feasible_mappings.sort_by_key(|m| {
        (
            m.iter().zip(IDENTITY).filter(|(h, i)| **h != *i).count(),
            *m,
        )
    });
    let best_mapping = feasible_mappings.first().copied();
    let summary = match best_mapping {
        Some(IDENTITY) => "The current spool arrangement matches the file.".into(),
        Some(m) => {
            let changed: Vec<_> = (0..4).filter(|&t| m[t] != IDENTITY[t]).collect();
            if let [a, b] = changed.as_slice() {
                format!("Swap T{a} and T{b} in Snapmaker Orca to use the loaded spools.")
            } else {
                format!(
                    "In Snapmaker Orca, map T0 to H{}, T1 to H{}, T2 to H{} and T3 to H{}.",
                    m[0], m[1], m[2], m[3]
                )
            }
        }
        None if shortages.is_empty() => {
            "None of the 24 arrangements works. Check nozzle sizes and spool temperature limits."
                .into()
        }
        None => format!(
            "None of the 24 arrangements works. Check the loaded spools for {}.",
            shortages.join(", ")
        ),
    };
    AssignmentSolver {
        total_permutations,
        feasible_count: feasible_mappings.len(),
        current_identity_valid: best_mapping == Some(IDENTITY),
        best_mapping,
        feasible_mappings,
        missing_materials,
        summary,
    }
}

/// Findings describe the current physical arrangement. The solver evaluates
/// spool, nozzle and temperature compatibility for each possible reassignment.
pub fn evaluate_head_contract(
    requirements: &[SlicedHeadRequirement],
    live: &[LiveHeadState],
) -> Result<HeadContractReport, String> {
    let live: &[LiveHeadState; 4] = live.try_into().map_err(|_| "Provide all four U1 heads.")?;
    let mut heads = live.each_ref();
    heads.sort_by_key(|h| h.head);
    if heads.map(|h| h.head) != IDENTITY {
        return Err("Provide each of the four U1 heads exactly once.".into());
    }
    let mut seen = [false; 4];
    for req in requirements {
        if req.tool_index > 3 || std::mem::replace(&mut seen[req.tool_index as usize], true) {
            return Err("Use each tool number from T0 to T3 at most once.".into());
        }
        if !req.used {
            continue;
        }
        if req.layer_height_mm.is_some_and(|h| h <= 0.0)
            || req.nozzle_mm.is_some_and(|n| n <= 0.0)
            || req.temperatures().any(|t| !t.is_finite())
            || req
                .min_deposition_temp_c
                .zip(req.max_deposition_temp_c)
                .is_some_and(|(lo, hi)| lo > hi)
            || req
                .min_temp_c
                .zip(req.max_temp_c)
                .is_some_and(|(lo, hi)| lo > hi)
        {
            return Err("Check the sliced nozzle, layer height and temperature range.".into());
        }
    }
    let tools: Vec<_> = requirements.iter().filter(|r| r.used).collect();
    let mut findings = Vec::new();
    let multiple_active = heads.iter().filter(|h| h.active()).count() > 1;
    for h in heads {
        h.hardware_findings(multiple_active, &mut findings);
    }
    let mut offsets: Vec<_> = heads
        .iter()
        .filter_map(|h| h.extruder_offset.map(|v| (*h, v[2])))
        .collect();
    offsets.sort_by(|a, b| a.1.total_cmp(&b.1));
    if let (Some((low, z0)), Some((high, z1))) = (offsets.first(), offsets.last())
        && z1 - z0 > 0.25
    {
        findings.push(high.finding(
            "warning",
            "EXTRUDER_OFFSET_SPREAD_HIGH",
            "Check Z alignment",
            format!(
                "Heads {} and {} differ by {:.3} mm in Z. Check the calibration.",
                low.head,
                high.head,
                z1 - z0
            ),
        ));
    }
    for req in &tools {
        heads[req.tool_index as usize].sliced_findings(req, &mut findings);
    }
    Ok(HeadContractReport {
        findings,
        assignment_solver: solve(&tools, heads),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    fn snapshot() -> [LiveHeadState; 4] {
        let s = crate::tests::u1_status();
        std::array::from_fn(|i| {
            let e = &s[["extruder", "extruder1", "extruder2", "extruder3"][i]];
            let feed = &s[if i < 2 {
                "filament_feed left"
            } else {
                "filament_feed right"
            }][format!("extruder{i}")];
            let tag = &s["filament_detect"]["info"][i];
            let state = match feed["channel_state"].as_str().unwrap() {
                "load_finish" => "loaded",
                "preload_finish" => "preloaded",
                "wait_insert" => "empty",
                _ => "unknown",
            };
            from_value(json!({
                "head":i+1, "material":tag["MAIN_TYPE"], "subType":tag["SUB_TYPE"],
                "nozzleMm":e["nozzle_diameter"], "feedState": state,
                "filamentDetected":feed["filament_detected"], "disableAuto":feed["disable_auto"],
                "rfidPresent":tag["CARD_TYPE"]=="M1", "rfidHotendMinC":tag["HOTEND_MIN_TEMP"],
                "rfidHotendMaxC":tag["HOTEND_MAX_TEMP"], "rfidBedTempC":tag["BED_TEMP"],
                "rfidDryingTempC":tag["DRYING_TEMP"], "rfidDryingHours":tag["DRYING_TIME"],
                "rfidSku":tag["SKU"], "rfidManufacturer":tag["MANUFACTURER"],
                "pressureAdvance":e["pressure_advance"], "dockState":e["state"],
                "parkPin":e["park_pin"], "activePin":e["active_pin"],
                "grabValidPin":e["grab_valid_pin"], "extruderOffset":e["extruder_offset"]
            }))
            .unwrap()
        })
    }

    fn tool(tool_index: u8, material: &str) -> SlicedHeadRequirement {
        SlicedHeadRequirement {
            tool_index,
            material: material.into(),
            used: true,
            layer_height_mm: Some(0.24),
            nozzle_mm: Some(0.6),
            ..Default::default()
        }
    }

    #[test]
    fn fourth_bay_ghost_tag_and_rigid_plunger_spike() {
        let heads = snapshot();
        let mut req = tool(3, "PLA");
        let r = evaluate_head_contract(&[req.clone()], &heads).unwrap();
        assert!(
            r.findings
                .iter()
                .any(|f| f.head == 4 && f.code == "UNLOADED_GHOST_RFID")
        );
        let pa = r
            .findings
            .iter()
            .find(|f| f.head == 4 && f.code == "STALE_TPU_PA_CLOG_RISK")
            .unwrap();
        assert!((pa.delta_q_pa_mm3_s.unwrap() - 100.8).abs() < 1e-9);
        assert!(
            (pa.delta_v_pa_mm_s.unwrap() - 100.8 / (std::f64::consts::PI * 0.875_f64.powi(2)))
                .abs()
                < 1e-9
        );
        assert!(r.findings.iter().any(|f| f.head == 1
            && f.code == "HYGROSCOPIC_DRYING_REMINDER"
            && f.detail.contains("65 C for 8 hours")));
        req.has_explicit_pa = true;
        assert!(
            !evaluate_head_contract(&[req], &heads)
                .unwrap()
                .findings
                .iter()
                .any(|f| f.code == "STALE_TPU_PA_CLOG_RISK")
        );
    }

    #[test]
    fn matte_tag_checks_first_layer_and_both_print_limits() {
        let heads = snapshot();
        let mut pla = tool(2, "PLA");
        pla.first_layer_temp_c = Some(238.0);
        pla.min_temp_c = Some(189.0);
        let r = evaluate_head_contract(&[pla.clone()], &heads).unwrap();
        for code in ["RFID_TEMP_EXCEEDS_SPOOL_TAG", "RFID_TEMP_BELOW_SPOOL_TAG"] {
            assert!(r.findings.iter().any(|f| f.head == 3 && f.code == code));
        }
        assert_eq!(r.assignment_solver.feasible_count, 0);
        pla.first_layer_temp_c = Some(230.0);
        pla.min_temp_c = Some(190.0);
        assert!(
            evaluate_head_contract(&[pla.clone()], &heads)
                .unwrap()
                .assignment_solver
                .current_identity_valid
        );
        pla.max_temp_c = Some(238.0);
        assert_eq!(
            evaluate_head_contract(&[pla], &heads)
                .unwrap()
                .assignment_solver
                .feasible_count,
            0
        );
    }

    #[test]
    fn second_pla_and_unloaded_tpu_cannot_be_permuted_into_existence() {
        let req = [
            tool(0, "PLA"),
            tool(1, "PETG"),
            tool(2, "PLA"),
            tool(3, "TPU"),
        ];
        let r = evaluate_head_contract(&req, &snapshot())
            .unwrap()
            .assignment_solver;
        assert_eq!((r.total_permutations, r.feasible_count), (24, 0));
        assert_eq!(r.missing_materials, ["PLA", "TPU"]);
        assert!(r.summary.contains("PLA (2 needed, 1 loaded)"));
        assert!(r.best_mapping.is_none());
    }

    #[test]
    fn minimum_changes_respect_feed_nozzle_and_fiber_grade() {
        let mut heads = snapshot();
        let mut req = [
            tool(0, "PLA"),
            tool(1, "PETG"),
            tool(2, "PETG-CF"),
            tool(3, "TPU"),
        ];
        heads[3].filament_detected = Some(true);
        heads[1].feed_state = "loaded".into();
        heads.reverse();
        let solve = |req: &[_]| {
            evaluate_head_contract(req, &heads)
                .unwrap()
                .assignment_solver
        };
        let r = solve(&req);
        assert!(!r.current_identity_valid);
        assert_eq!(r.feasible_mappings, [[3, 2, 1, 4]]);
        assert_eq!(r.best_mapping, Some([3, 2, 1, 4]));
        assert_eq!(solve(&req[..1]).feasible_count, 6);
        assert_eq!(solve(&req[..1]).best_mapping, Some([3, 2, 1, 4]));
        req[2].material = "PETG".into();
        assert_eq!(solve(&req).feasible_count, 0);
        req[0].nozzle_mm = Some(0.4);
        assert_eq!(solve(&req[..1]).feasible_count, 0);
        assert!(evaluate_head_contract(&req, &heads[..3]).is_err());
        heads[0].head = 1;
        assert!(evaluate_head_contract(&req, &heads).is_err());
    }

    #[test]
    fn deposited_targets_drive_spool_limits_and_required_feed() {
        let mut heads = snapshot();
        let policy = crate::build_custom_policy(0.6, ["PLA"; 4], true).unwrap();
        for (temp, expected) in [
            (235, Some("RFID_TEMP_EXCEEDS_SPOOL_TAG")),
            (187, Some("RFID_TEMP_BELOW_SPOOL_TAG")),
            (215, None),
        ] {
            let code = format!(
                "G28\nM83\nT2\nM109 S215 T2\nM104 S{temp} T2\nG1 X40 Y40 Z0.24 F1200\nG1 X100 E2\nM104 S150 T2\nM104 S240 T2"
            );
            let r = crate::verify_u1_gcode(&code, &policy);
            let h = &r.heads[2];
            assert_eq!(h.max_temp_target_c, 240.0);
            assert_eq!(h.min_deposition_temp_c, Some(temp as f64));
            assert_eq!(h.max_deposition_temp_c, Some(temp as f64));
            let mut requirement = json!(h);
            requirement["toolIndex"] = 2.into();
            requirement["material"] = "PLA".into();
            let req = from_value(requirement).unwrap();
            let mut unused = tool(0, "PLA");
            unused.used = false;
            unused.max_deposition_temp_c = Some(300.0);
            let report = evaluate_head_contract(&[req, unused], &heads).unwrap();
            assert_eq!(
                report.assignment_solver.current_identity_valid,
                expected.is_none()
            );
            if let Some(code) = expected {
                assert!(report.findings.iter().any(|f| f.code == code));
            }
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|f| f.head == 1 && f.code == "RFID_TEMP_EXCEEDS_SPOOL_TAG")
            );
        }
        heads[2].feed_state = "preloaded".into();
        heads[2].filament_detected = Some(false);
        let report = evaluate_head_contract(&[tool(2, "PLA")], &heads).unwrap();
        assert_eq!(report.assignment_solver.feasible_count, 0);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == "FILAMENT_NOT_LOADED")
        );
    }

    /// P0-06: every required head needs a known, matching nozzle. Other bays do not matter.
    #[test]
    fn required_heads_need_a_known_matching_nozzle_in_every_bay() {
        for bay in 0..4u8 {
            let i = usize::from(bay);
            // The other three bays are empty and report nothing.
            let mut heads: [LiveHeadState; 4] = std::array::from_fn(|i| LiveHeadState {
                head: i as u8 + 1,
                feed_state: "empty".into(),
                ..Default::default()
            });
            heads[i] = LiveHeadState {
                material: Some("PLA".into()),
                nozzle_mm: Some(0.6),
                feed_state: "loaded".into(),
                filament_detected: Some(true),
                ..heads[i].clone()
            };
            let check = |heads: &[LiveHeadState; 4]| {
                let mut unused = tool((bay + 1) % 4, "TPU");
                unused.used = false;
                let report = evaluate_head_contract(&[tool(bay, "PLA"), unused], heads).unwrap();
                let nozzle: Vec<_> = report
                    .findings
                    .into_iter()
                    .filter(|f| f.code.contains("NOZZLE"))
                    .collect();
                (report.assignment_solver.current_identity_valid, nozzle)
            };
            let (valid, findings) = check(&heads);
            assert!(valid && findings.is_empty(), "bay {bay}: {findings:?}");

            for unknown in [None, Some(0.0)] {
                heads[i].nozzle_mm = unknown;
                let (valid, findings) = check(&heads);
                assert!(!valid);
                assert_eq!(findings.len(), 1);
                assert_eq!(
                    (findings[0].code.as_str(), findings[0].severity.as_str()),
                    ("MISSING_LIVE_NOZZLE", "warning")
                );
                assert!(!heads[i].compatible(&tool(bay, "PLA")));
                assert_eq!(findings[0].head, bay + 1);
                assert!(
                    findings[0].detail.contains("0.6 mm"),
                    "{}",
                    findings[0].detail
                );
            }
            heads[i].nozzle_mm = Some(0.4);
            let (valid, findings) = check(&heads);
            assert!(!valid);
            assert_eq!(findings.len(), 1);
            assert_eq!(
                (findings[0].code.as_str(), findings[0].head),
                ("NOZZLE_DIAMETER_MISMATCH", bay + 1)
            );
            assert_eq!(findings[0].severity, "error");
            assert!(!heads[i].compatible(&tool(bay, "PLA")));
            assert!(findings[0].detail.contains("0.4 mm") && findings[0].detail.contains("0.6 mm"));
        }
    }

    /// P0-06: with the feeder bypassed, only the sensor at the toolhead can confirm filament.
    #[test]
    fn direct_feed_needs_its_toolhead_sensor() {
        let mut head = LiveHeadState {
            head: 4,
            material: Some("TPU".into()),
            nozzle_mm: Some(0.6),
            disable_auto: true,
            ..Default::default()
        };
        for feed_state in ["loaded", "empty", "unknown"] {
            head.feed_state = feed_state.into();
            for sensor in [None, Some(false)] {
                head.filament_detected = sensor;
                assert!(
                    !head.loaded() && !head.compatible(&tool(3, "TPU")),
                    "{feed_state} {sensor:?}"
                );
            }
            head.filament_detected = Some(true);
            assert!(
                head.loaded() && head.compatible(&tool(3, "TPU")),
                "{feed_state}"
            );
        }

        // CG-05: a silent sensor is missing evidence. A sensor that reads empty is a stop.
        head.rfid_present = true;
        let severities = |head: &LiveHeadState| {
            let mut heads: [LiveHeadState; 4] = std::array::from_fn(|i| LiveHeadState {
                head: i as u8 + 1,
                feed_state: "empty".into(),
                ..Default::default()
            });
            heads[3] = head.clone();
            let report = evaluate_head_contract(&[tool(3, "TPU")], &heads).unwrap();
            assert!(!report.assignment_solver.current_identity_valid);
            report
                .findings
                .into_iter()
                .map(|f| (f.code, f.severity))
                .collect::<Vec<_>>()
        };
        for (direct, sensor, severity) in [
            (true, None, "warning"),
            (true, Some(false), "error"),
            (false, None, "error"),
        ] {
            head.feed_state = "empty".into();
            head.disable_auto = direct;
            head.filament_detected = sensor;
            let expected = ["UNLOADED_GHOST_RFID", "FILAMENT_NOT_LOADED"]
                .map(|code| (code.to_owned(), severity.to_owned()));
            assert_eq!(severities(&head), expected, "{direct} {sensor:?}");
        }
    }

    /// Four clean heads with nothing loaded. Tests fill in the ones they need.
    fn empty_heads() -> [LiveHeadState; 4] {
        std::array::from_fn(|i| LiveHeadState {
            head: i as u8 + 1,
            feed_state: "empty".into(),
            ..Default::default()
        })
    }

    fn codes(report: &HeadContractReport) -> Vec<(u8, &str, &str)> {
        report
            .findings
            .iter()
            .map(|f| (f.head, f.code.as_str(), f.severity.as_str()))
            .collect()
    }

    /// B-04: a feeder fault or a feed in progress is a stop, even with the feeder bypassed.
    #[test]
    fn a_direct_fed_head_with_a_feeder_fault_is_never_loaded() {
        for material in ["TPU", "PLA"] {
            for feed_state in ["error", "moving", "preloaded"] {
                for sensor in [None, Some(false), Some(true)] {
                    let mut heads = empty_heads();
                    heads[3] = LiveHeadState {
                        material: Some(material.into()),
                        nozzle_mm: Some(0.6),
                        feed_state: feed_state.into(),
                        filament_detected: sensor,
                        disable_auto: true,
                        ..heads[3].clone()
                    };
                    let at = format!("{material} {feed_state} {sensor:?}");
                    assert!(!heads[3].loaded() && !heads[3].sensor_silent(), "{at}");
                    let report = evaluate_head_contract(&[tool(3, material)], &heads).unwrap();
                    assert_eq!(report.assignment_solver.feasible_count, 0, "{at}");
                    assert_eq!(
                        codes(&report),
                        [(4, "FILAMENT_NOT_LOADED", "error")],
                        "{at}"
                    );
                }
            }
        }
    }

    /// B-04: any material can be fed directly. A silent sensor is missing evidence for all of them.
    #[test]
    fn a_silent_sensor_on_any_direct_fed_material_is_a_warning() {
        for (live, needed) in [
            (Some("PLA-CF"), "PLA-CF"),
            (Some("PETG-CF"), "PETG-CF"),
            (Some("PA"), "PA"),
            (Some("PETG"), "PETG"),
            (Some("TPU"), "TPU"),
            (None, "PLA"),
        ] {
            let mut heads = empty_heads();
            heads[1] = LiveHeadState {
                material: live.map(str::to_owned),
                nozzle_mm: Some(0.6),
                feed_state: "unknown".into(),
                disable_auto: true,
                ..heads[1].clone()
            };
            let check = |heads: &[LiveHeadState; 4]| {
                evaluate_head_contract(&[tool(1, needed)], heads).unwrap()
            };
            let report = check(&heads);
            assert_eq!(
                codes(&report),
                [(2, "FILAMENT_NOT_LOADED", "warning")],
                "{live:?}"
            );
            assert!(!report.assignment_solver.current_identity_valid);

            heads[1].filament_detected = Some(false);
            assert_eq!(
                codes(&check(&heads)),
                [(2, "FILAMENT_NOT_LOADED", "error")],
                "{live:?}"
            );
            heads[1].filament_detected = Some(true);
            let report = check(&heads);
            assert!(
                report.findings.is_empty(),
                "{live:?}: {:?}",
                report.findings
            );
            assert_eq!(
                report.assignment_solver.current_identity_valid,
                live.is_some(),
                "{live:?}"
            );
        }
    }

    /// B-04: swapped spools stay an error when another head only lacks evidence.
    #[test]
    fn a_wrong_polymer_is_an_error_even_beside_missing_evidence() {
        let mut heads = empty_heads();
        for (i, material) in [(0, "PETG"), (1, "PLA")] {
            heads[i] = LiveHeadState {
                material: Some(material.into()),
                nozzle_mm: (i == 0).then_some(0.6),
                feed_state: "loaded".into(),
                filament_detected: Some(true),
                ..heads[i].clone()
            };
        }
        let swapped = [tool(0, "PLA"), tool(1, "PETG")];
        let report = evaluate_head_contract(&swapped, &heads).unwrap();
        assert_eq!(
            codes(&report),
            [
                (1, "MATERIAL_MISMATCH", "error"),
                (2, "MATERIAL_MISMATCH", "error"),
                (2, "MISSING_LIVE_NOZZLE", "warning"),
            ]
        );
        assert!(
            report.findings[0].detail.contains("has PETG")
                && report.findings[0].detail.contains("needs PLA")
        );

        // The right spools leave only the missing nozzle size.
        let right = evaluate_head_contract(&[tool(0, "PETG"), tool(1, "PLA")], &heads).unwrap();
        assert_eq!(codes(&right), [(2, "MISSING_LIVE_NOZZLE", "warning")]);

        // A silent sensor does not hide what the head says it holds.
        heads[0].disable_auto = true;
        heads[0].filament_detected = None;
        let silent = evaluate_head_contract(&swapped[..1], &heads).unwrap();
        assert_eq!(
            codes(&silent),
            [
                (1, "FILAMENT_NOT_LOADED", "warning"),
                (1, "MATERIAL_MISMATCH", "error")
            ]
        );

        // An empty head has no polymer to compare.
        heads[0].disable_auto = false;
        heads[0].filament_detected = Some(false);
        let empty = evaluate_head_contract(&swapped[..1], &heads).unwrap();
        assert_eq!(codes(&empty), [(1, "FILAMENT_NOT_LOADED", "error")]);
    }

    #[test]
    fn a_first_layer_cooler_than_the_tag_recommends_is_a_warning() {
        const CODE: &str = "RFID_FIRST_LAYER_TEMP_UNDERSHOOT";
        // Both spellings of the field reach the same place.
        for key in ["rfidFirstLayerC", "rfid_first_layer_c"] {
            let head: LiveHeadState =
                from_value(json!({"head": 1, "feedState": "loaded", key: 230.0})).unwrap();
            assert_eq!(head.rfid_first_layer_c, Some(230.0), "{key}");
        }
        let old: LiveHeadState = from_value(json!({"head": 1, "feedState": "loaded"})).unwrap();
        assert_eq!(old.rfid_first_layer_c, None);

        let mut heads = empty_heads();
        heads[0] = LiveHeadState {
            material: Some("PLA".into()),
            nozzle_mm: Some(0.6),
            feed_state: "loaded".into(),
            filament_detected: Some(true),
            rfid_present: true,
            rfid_hotend_min_c: Some(190.0),
            rfid_hotend_max_c: Some(230.0),
            rfid_first_layer_c: Some(230.0),
            ..heads[0].clone()
        };
        let check = |heads: &[LiveHeadState; 4], first: Option<f64>, hottest: Option<f64>| {
            let mut req = tool(0, "PLA");
            req.first_layer_temp_c = first;
            req.max_deposition_temp_c = hottest;
            evaluate_head_contract(&[req], heads).unwrap()
        };
        let cool = check(&heads, Some(215.0), None);
        assert_eq!(codes(&cool), [(1, CODE, "warning")]);
        assert!(
            cool.findings[0].detail.contains("215 C")
                && cool.findings[0].detail.contains("230 C")
        );
        // It is advice. The arrangement still fits.
        assert!(cool.assignment_solver.current_identity_valid);
        // Exactly 5 C below is still fine, and so is a file that only says how hot it gets.
        assert!(check(&heads, Some(225.0), None).findings.is_empty());
        assert!(check(&heads, None, Some(230.0)).findings.is_empty());
        assert!(check(&heads, None, None).findings.is_empty());
        assert_eq!(
            codes(&check(&heads, None, Some(215.0))),
            [(1, CODE, "warning")]
        );
        // Below the tag's minimum the error says it already.
        assert_eq!(
            codes(&check(&heads, Some(185.0), None)),
            [(1, "RFID_TEMP_BELOW_SPOOL_TAG", "error")]
        );
        heads[0].rfid_present = false;
        assert!(check(&heads, Some(215.0), None).findings.is_empty());
    }

    #[test]
    fn hall_pins_and_offset_spread() {
        let mut heads = snapshot();
        let check = |heads: &[_], code: &str| {
            evaluate_head_contract(&[tool(2, "PLA")], heads)
                .unwrap()
                .findings
                .iter()
                .any(|f| f.code == code)
        };
        let hall = "HALL_DOCK_PIN_ANOMALY";
        let offset = "EXTRUDER_OFFSET_SPREAD_HIGH";
        assert!(!check(&heads, hall) && !check(&heads, offset));
        heads[2].grab_valid_pin = Some(false);
        assert!(check(&heads, hall));
        heads[2].grab_valid_pin = Some(true);
        heads[1].dock_state = Some("ACTIVATE".into());
        heads[1].park_pin = Some(false);
        heads[1].active_pin = Some(true);
        heads[1].grab_valid_pin = Some(true);
        assert!(check(&heads, hall));
        heads[1].extruder_offset = Some([0.0; 3]);
        assert!(check(&heads, offset));
        heads[1].extruder_offset = Some([0.1, 0.1, 0.2]);
        assert!(check(&heads, offset));
    }
}
