#![forbid(unsafe_code)]

//! Deterministic offline mathematical oracle, mutation traps, DoS guards,
//! `.3mf` transpiler/geometry checks, and original 4-head reference `.3mf` generator.
//! Runnable identically from CLI (`drawplate prove --offline`) and inside the browser
//! via WebAssembly (`run_offline_proofs_json`).

use crate::gcode_verify::{verify_and_extract_toolpath, verify_u1_gcode, verify_u1_gcode_bytes};
use crate::geometry::count_colliding_pairs;
use crate::mesh3mf::{MeshPart3mf, load_3mf_parts_from_bytes};
use crate::profiles::{U1ProfilePreset, build_custom_policy, preset_policy};
use crate::visual_sheet::preview_sheet_from_bytes;
use drawplate_3mf::{
    BambuTranspileOptions, ams_pause::AmsZoneAssignment, bambu_xml::sanitize_layer_gcode_xml,
    inspect_3mf_zip, transpile_bambu_3mf_to_u1, u1_assembly::compute_u1_survival_laws,
    write_pkzip_stored_bytes,
};
use drawplate_contracts::{DesignDoc, FilamentKind, PrinterProfile, TranspiledSlotMapping};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofCaseResult {
    pub id: String,
    pub category: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    pub passed: bool,
    pub expected: String,
    pub observed: String,
}

fn plain_proof_copy(id: &str) -> (&'static str, &'static str) {
    match id {
        "oracle_flow_nominal" => (
            "Melt flow matches analytical math",
            "Feeding 6.5 mm of filament over 100 mm at 3600 mm/min gives 9.38 mm³/s.",
        ),
        "oracle_flow_m220_200pct_reject" => (
            "200% speed override triggers melt-cap rejection",
            "M220 S200 doubles PETG flow to 18.76 mm³/s and fails cleanly above the 14.0 mm³/s cap.",
        ),
        "mutation_tpu_prime_tower_spike" => (
            "Head 4 exceeds its TPU flow limit",
            "Reducing the tower feedrate from 5400 to 1680 mm/min brings flow below the 4.2 mm³/s limit.",
        ),
        "mutation_m104_unconfirmed_heat" => (
            "Extrusion requires confirmed nozzle heat",
            "The nozzle starts heating, but extrusion begins before a temperature wait.",
        ),
        "mutation_zero_deposition_reject" => (
            "Travel alone cannot produce a part",
            "The verifier rejects a file with no moving deposition.",
        ),
        "thermal_active_head_bed_tg_and_drop" => (
            "Bed ceiling follows active heads and catches drops",
            "Blocks 70 °C on active PLA, allows 80 °C for PETG-only prints, and flags mid-print 20 °C drops.",
        ),
        "mutation_nozzle_04_vs_06_mismatch" => (
            "0.4 mm vs 0.6 mm nozzle mismatch caught",
            "Catches a 0.6 mm sliced file loaded against a stock 0.4 mm U1 profile before firmware halts.",
        ),
        "parser_compact_retract_conservation_timeline" => (
            "Compact G-code, retraction debt, and mass conservation",
            "Parses spacer-free G1 lines, zeroes out retract repayment, and conserves per-head filament mass.",
        ),
        "mutation_unknown_macro_flagged" => (
            "Unknown commands leave verification incomplete",
            "The report identifies both the unknown macro and the custom M-code.",
        ),
        "invariance_001mm_occupancy_shift" => (
            "Collision detected on both sides of a grid boundary",
            "At X99.99 and X100.01, low travel hits the wall and raised travel clears it.",
        ),
        "dos_guard_extreme_dda_x1e9" => (
            "Extreme coordinate guard blocks runaway loops",
            "The verifier rejects an X coordinate of one billion millimetres.",
        ),
        "dos_guard_arc_chord_limit" => (
            "Arc segmentation respects the chord limit",
            "A 9,000 mm radius full circle exceeds the 16,384 chord limit.",
        ),
        "binary_zip_as_gcode_rejected" => (
            "ZIP and .3mf archives rejected in G-code mode",
            "The verifier rejects a ZIP-based 3MF file supplied as G-code.",
        ),
        "orca_pa_conflict_scinotation_comma_decimal" => (
            "Pressure advance and number parsing",
            "Checks the override line, measures deposited volume including E1e-5, and rejects comma decimals.",
        ),
        "transpiler_m620_head4_prod3mf_and_geometry" => (
            "Multi-head 3MF safety, collision, and bed bounds",
            "Preserves M620 S255, applies Head 4 bed limits, resolves p:path sub-models, and flags off-bed parts.",
        ),
        "reference_3mf_convert_roundtrip_and_xray" => (
            "4-head .3mf conversion, round-trip, and X-ray PNG",
            "Converts all 4 heads cleanly, reopens the archive to verify fidelity, and renders the 6-panel X-ray.",
        ),
        "thermodynamic_bed_window_and_plate_split" => (
            "Layer-1 bed-window impossibility and 1-click plate split",
            "Blocks mixed PETG-CF + TPU on one Textured PEI bed and splits a 4-head .3mf into thermally valid plates.",
        ),
        "closed_loop_proof_of_print_and_swap_calibrator" => (
            "Closed-loop Proof-of-Print chain and swap-time calibrator",
            "Binds G-code, live Moonraker telemetry, and Peel Lab evidence into one SHA-256 chain and extracts median swap time.",
        ),
        _ => (
            "Engine verification check",
            "Deterministic verification oracle check.",
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofSuiteReport {
    pub passed: bool,
    pub total_cases: usize,
    pub passed_cases: usize,
    pub failed_cases: usize,
    pub cases: Vec<ProofCaseResult>,
}

/// Generates a clean, original 4-head multi-material `.3mf` test fixture (zero third-party models).
/// Four distinct non-overlapping cubes assigned to Heads 1..4 inside the 270x270 U1 build plate.
pub fn build_reference_four_head_3mf() -> Vec<u8> {
    fn cube_xml(id: usize, name: &str, x0: f64, y0: f64, size: f64) -> String {
        let x1 = x0 + size;
        let y1 = y0 + size;
        let z1 = size;
        format!(
            r#"    <object id="{id}" type="model" name="{name}">
      <mesh>
        <vertices>
          <vertex x="{x0:.2}" y="{y0:.2}" z="0.00"/><vertex x="{x1:.2}" y="{y0:.2}" z="0.00"/>
          <vertex x="{x1:.2}" y="{y1:.2}" z="0.00"/><vertex x="{x0:.2}" y="{y1:.2}" z="0.00"/>
          <vertex x="{x0:.2}" y="{y0:.2}" z="{z1:.2}"/><vertex x="{x1:.2}" y="{y0:.2}" z="{z1:.2}"/>
          <vertex x="{x1:.2}" y="{y1:.2}" z="{z1:.2}"/><vertex x="{x0:.2}" y="{y1:.2}" z="{z1:.2}"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/>
          <triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
          <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/>
          <triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
          <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/>
          <triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
        </triangles>
      </mesh>
    </object>"#
        )
    }

    let model_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <metadata name="Title">Drawplate Reference 4-Head Test Assembly</metadata>
  <resources>
{o1}
{o2}
{o3}
{o4}
  </resources>
  <build>
    <item objectid="2"/>
    <item objectid="3"/>
    <item objectid="4"/>
    <item objectid="5"/>
  </build>
</model>"#,
        o1 = cube_xml(2, "H1_Structural_PLA", 80.0, 110.0, 22.0),
        o2 = cube_xml(3, "H2_Support_PETG", 112.0, 110.0, 22.0),
        o3 = cube_xml(4, "H3_Accent_PLA", 144.0, 110.0, 22.0),
        o4 = cube_xml(5, "H4_Grip_TPU95A", 176.0, 110.0, 22.0),
    );

    let model_settings = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <object id="2"><metadata key="name" value="H1_Structural_PLA"/><metadata key="extruder" value="1"/></object>
  <object id="3"><metadata key="name" value="H2_Support_PETG"/><metadata key="extruder" value="2"/></object>
  <object id="4"><metadata key="name" value="H3_Accent_PLA"/><metadata key="extruder" value="3"/></object>
  <object id="5"><metadata key="name" value="H4_Grip_TPU95A"/><metadata key="extruder" value="4"/></object>
</config>"#;

    let project_settings = r##"{
  "printer_model": "Bambu Lab X1 Carbon",
  "filament_type": ["PLA", "PETG", "PLA", "TPU"],
  "filament_colour": ["#ECEAE4", "#FB7E1B", "#1E1F22", "#2C2E33"],
  "nozzle_diameter": ["0.4"]
}"##;

    let content_types = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;

    write_pkzip_stored_bytes(&[
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("3D/3dmodel.model", model_xml.as_bytes()),
        ("Metadata/model_settings.config", model_settings.as_bytes()),
        (
            "Metadata/project_settings.config",
            project_settings.as_bytes(),
        ),
    ])
}

#[allow(clippy::too_many_arguments)]
fn make_box_part(
    name: &str,
    ext: u8,
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    z0: f64,
    z1: f64,
) -> MeshPart3mf {
    let verts = vec![
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y1, z0],
        [x0, y1, z0],
        [x0, y0, z1],
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
    ];
    let tris = vec![
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ];
    let (sx, sy, sz) = (x1 - x0, y1 - y0, z1 - z0);
    MeshPart3mf {
        id: 2,
        name: name.to_owned(),
        extruder: ext,
        verts,
        tris,
        aabb_min: [x0, y0, z0],
        aabb_max: [x1, y1, z1],
        volume_cm3: (sx * sy * sz) / 1000.0,
        surface_area_mm2: 2.0 * (sx * sy + sy * sz + sz * sx),
    }
}

pub fn run_offline_proof_suite() -> ProofSuiteReport {
    let mut cases = Vec::new();
    let area_175 = PI * 0.875 * 0.875;

    // 1. Exact analytical volumetric flow oracle (nominal)
    {
        let expected_q = area_175 * 6.5 * 60.0 / 100.0; // 9.380599314 mm^3/s
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S65
M109 S253 T1
T1
G90
M83
G1 X50 Y50 Z0.24 F6000
;TYPE:Outer wall
G1 X150 Y50 E6.5 F3600
";
        let pol = preset_policy(U1ProfilePreset::U1Hardened06);
        let rep = verify_u1_gcode(gcode, &pol);
        let q = rep.heads[1].peak_moving_flow_mm3_s;
        let ok = rep.passed && (q - expected_q).abs() < 1e-4;
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "oracle_flow_nominal".into(),
            category: "math-oracle".into(),
            passed: ok,
            expected: format!("passed=true, Q={expected_q:.6} mm^3/s"),
            observed: format!("passed={}, Q={q:.6} mm^3/s", rep.passed),
        });

        // 2. Exact analytical volumetric flow oracle (M220 S200 speed override -> overflow)
        let gcode_200 = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S65
M109 S253 T1
T1
G90
M83
M220 S200
G1 X50 Y50 Z0.24 F6000
;TYPE:Outer wall
G1 X150 Y50 E6.5 F3600
";
        let rep2 = verify_u1_gcode(gcode_200, &pol);
        let expected_q2 = expected_q * 2.0; // 18.7611986 mm^3/s > 14.0 PETG cap
        let q2 = rep2.heads[1].peak_moving_flow_mm3_s;
        let ok2 = !rep2.passed
            && (q2 - expected_q2).abs() < 1e-4
            && rep2
                .violation_counts_by_code
                .contains_key("VOLUMETRIC_OVERFLOW");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "oracle_flow_m220_200pct_reject".into(),
            category: "math-oracle".into(),
            passed: ok2,
            expected: format!("passed=false (VOLUMETRIC_OVERFLOW), Q={expected_q2:.6} mm^3/s"),
            observed: format!(
                "passed={}, Q={q2:.6} mm^3/s, codes={:?}",
                rep2.passed, rep2.violation_counts_by_code
            ),
        });
    }

    // 3. Mutation Trap: TPU 12.82 mm^3/s prime-tower wall overrun caught on Head 4 (4.2 cap) + candidate feedrate
    {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S65
M109 S233 T3
T3
G90
M83
G1 X160 Y180 Z0.24 F6000
;TYPE:Outer wall
G1 X180 Y180 E1 F1200
;TYPE:Prime tower
G1 X200 Y180 E1.1846 F5400
";
        let pol = preset_policy(U1ProfilePreset::U1Hardened06);
        let preview = verify_and_extract_toolpath(gcode, &pol);
        let rep = &preview.meta.report;
        let q = rep.heads[3].peak_moving_flow_mm3_s;
        let cand_f = preview
            .meta
            .markers
            .iter()
            .find(|m| m.code == "VOLUMETRIC_OVERFLOW")
            .and_then(|m| m.candidate_safe_feedrate_mm_min);
        let ok = !rep.passed
            && (q - area_175 * 1.1846 * 90.0 / 20.0).abs() < 1e-9
            && rep.total_violation_count == 1
            && (rep.head_flow_caps_mm3_s[3] - 4.2).abs() < 1e-9
            && preview
                .meta
                .markers
                .iter()
                .any(|m| m.head == 4 && m.line == 12)
            && rep
                .violation_counts_by_code
                .contains_key("VOLUMETRIC_OVERFLOW")
            && cand_f == Some(1680);
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "mutation_tpu_prime_tower_spike".into(),
            category: "mutation-trap".into(),
            passed: ok,
            expected: "Reject TPU prime-tower flow > 4.2 mm^3/s + read-only safe F suggestion (1680 mm/min)".into(),
            observed: format!("passed={}, H4 peak={q:.2} mm^3/s, candidate_F={cand_f:?}, findings={:?}", rep.passed, rep.violations),
        });
    }

    // 4. Mutation Trap: Missing M109 confirmed heat wait (M104 alone must fail)
    {
        let gcode = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M104 S220 T0
T0
G90
M83
G1 X60 Y60 Z0.20 F3000
G1 X100 Y60 E2.0 F1800
";
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode(gcode, &pol);
        let ok = !rep.passed && rep.violation_counts_by_code.contains_key("COLD_EXTRUSION");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "mutation_m104_unconfirmed_heat".into(),
            category: "mutation-trap".into(),
            passed: ok,
            expected: "Reject extrusion after M104 without M109".into(),
            observed: format!(
                "passed={}, codes={:?}",
                rep.passed, rep.violation_counts_by_code
            ),
        });
    }

    // 5. Mutation Trap: Zero-deposition job must fail cleanly
    {
        let gcode = "; nozzle_diameter = 0.4,0.4,0.4,0.4\nG28\nM190 S60\nG1 X50 Y50 Z5.0 F3000\n";
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode(gcode, &pol);
        let ok = !rep.passed && rep.violation_counts_by_code.contains_key("ZERO_DEPOSITION");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "mutation_zero_deposition_reject".into(),
            category: "mutation-trap".into(),
            passed: ok,
            expected: "Reject job with 0 extruding moves (ZERO_DEPOSITION)".into(),
            observed: format!(
                "passed={}, moves={}, codes={:?}",
                rep.passed, rep.total_extruding_moves, rep.violation_counts_by_code
            ),
        });
    }

    // 6. Thermal Law: PLA 70 C rejected, active-head PETG 80 C passes even with idle PLA bay, mid-print bed drop caught
    {
        let pol = preset_policy(U1ProfilePreset::U1Hardened06); // [PLA, PETG, PLA, TPU]
        let pla_70 = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S70
M109 S220 T0
T0
G90
M83
G1 X50 Y50 Z0.24 F3000
G1 X100 Y50 E2.0 F1800
";
        let rep_pla = verify_u1_gcode(pla_70, &pol);

        let petg_only_80 = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S80
M109 S250 T1
T1
G90
M83
G1 X50 Y50 Z0.24 F3000
G1 X100 Y50 E2.0 F1800
";
        let rep_petg = verify_u1_gcode(petg_only_80, &pol);

        let bed_drop = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S65
M109 S220 T0
T0
G90
M83
;LAYER_CHANGE
G1 X50 Y50 Z0.24 F3000
;TYPE:Outer wall
G1 X100 Y50 E2.0 F1800
M140 S45
;LAYER_CHANGE
G1 X100 Y55 Z0.48 F3000
G1 X50 Y55 E2.0 F1800
";
        let rep_drop = verify_u1_gcode(bed_drop, &pol);

        let ok = !rep_pla.passed
            && rep_pla
                .violation_counts_by_code
                .contains_key("EXCESSIVE_TEMPERATURE")
            && rep_petg.passed
            && (rep_petg.effective_max_bed_temp_c - 85.0).abs() < 0.1
            && !rep_drop.passed
            && rep_drop
                .violation_counts_by_code
                .contains_key("BED_TEMP_DROP");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "thermal_active_head_bed_tg_and_drop".into(),
            category: "thermal-law".into(),
            passed: ok,
            expected: "Reject PLA@70C, pass PETG-only@80C (85C cap), catch mid-print 65->45C BED_TEMP_DROP".into(),
            observed: format!(
                "pla70_pass={}, petg80_pass={} (cap={:.0}C), drop_codes={:?}",
                rep_pla.passed, rep_petg.passed, rep_petg.effective_max_bed_temp_c, rep_drop.violation_counts_by_code
            ),
        });
    }

    // 7. Mutation Trap: Stock 0.4 mm nozzle vs 0.6 mm file mismatch
    {
        let gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S60
M109 S220 T0
T0
G90
M83
G1 X50 Y50 Z0.20 F3000
G1 X90 Y50 E1.5 F1800
";
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode(gcode, &pol);
        let ok = !rep.passed
            && rep
                .violation_counts_by_code
                .contains_key("DECLARED_NOZZLE_MISMATCH");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "mutation_nozzle_04_vs_06_mismatch".into(),
            category: "mutation-trap".into(),
            passed: ok,
            expected: "Reject 0.6 mm file against stock 0.4 mm U1 profile".into(),
            observed: format!(
                "passed={}, codes={:?}",
                rep.passed, rep.violation_counts_by_code
            ),
        });
    }

    // 8. Authoritative Parser Consistency: compact words + retract repayment + mass conservation + timeline
    {
        let gcode = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
M109 S233 T3
T0
G90
M83
;LAYER_CHANGE
;Z:0.20
G1 X50 Y50 Z0.20 F6000
;TYPE:Outer wall
G1X150Y50E4.0F2400
G1 E-2.0 F1800
G1 X150 Y60 E2.0 F2400
G1 Z1.20 F3000
;LAYER_CHANGE
;Z:0.40
T3
G1 X60 Y60 Z0.40 F6000
;TYPE:Outer wall
G1 X100 Y60 E0.8 F900
";
        let pol = build_custom_policy(0.4, ["PLA", "PETG", "PLA", "TPU"], true).expect("policy");
        let rep = verify_u1_gcode(gcode, &pol);
        let sum_g: f64 = rep.heads.iter().map(|h| h.estimated_grams).sum();
        let cons_ok = (sum_g - rep.total_estimated_grams).abs() < 1e-6;
        let h0_vol_ok = (rep.heads[0].deposited_mm3 - 4.0 * area_175).abs() < 1e-4;
        let h3_layer_ok = rep.heads[3].first_model_deposition_layer == Some(2);
        let ok = rep.passed && cons_ok && h0_vol_ok && h3_layer_ok;
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "parser_compact_retract_conservation_timeline".into(),
            category: "parser-authority".into(),
            passed: ok,
            expected: "Compact G1 parsed, 2mm retract repayment=0 net E, sum(m_i)==total, H4 first layer=2".into(),
            observed: format!(
                "passed={}, cons_diff={:.2e}, H1_mm3={:.3}, H4_first_layer={:?}",
                rep.passed,
                (sum_g - rep.total_estimated_grams).abs(),
                rep.heads[0].deposited_mm3,
                rep.heads[3].first_model_deposition_layer
            ),
        });
    }

    // 9. Unknown macro (including unknown numbered M-code) sets verdict="INCOMPLETE" & incomplete_coverage=true
    {
        let gcode = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
T0
G90
M83
MYSTERY_MOTION_MACRO X=10
M9999 S1
G1 X50 Y50 Z0.20 F3000
G1 X80 Y50 E1.0 F1800
";
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode(gcode, &pol);
        let ok = rep.verdict == "INCOMPLETE"
            && !rep.passed
            && rep.incomplete_coverage
            && rep
                .unknown_macros_seen
                .iter()
                .any(|m| m == "MYSTERY_MOTION_MACRO")
            && rep.unknown_macros_seen.iter().any(|m| m == "M9999");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "mutation_unknown_macro_flagged".into(),
            category: "coverage-honesty".into(),
            passed: ok,
            expected: "Flag MYSTERY_MOTION_MACRO & M9999 with verdict=INCOMPLETE".into(),
            observed: format!(
                "verdict={}, incomplete={}, macros={:?}",
                rep.verdict, rep.incomplete_coverage, rep.unknown_macros_seen
            ),
        });
    }

    // 10. Translation invariance: 0.02 mm XY shift across occupancy cell boundary still catches collision
    {
        let make_collision = |dx: f64, z: f64| {
            format!(
                "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
T0
G90
M83
G1 X{:.2} Y100.00 Z0.20 F6000
G1 X{:.2} Y100.00 E1.2 F1800
G1 X{:.2} Y100.00 Z1.00 F6000
G1 X{:.2} Y100.00 E1.2 F1800
G1 X{:.2} Y90.00 Z{z:.2} F6000
G1 X{:.2} Y110.00 Z{z:.2} F6000
",
                80.0 + dx,
                120.0 + dx,
                80.0 + dx,
                120.0 + dx,
                100.0 + dx,
                100.0 + dx
            )
        };
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let crossing = |dx| {
            let low = verify_u1_gcode(&make_collision(dx, 0.2), &pol);
            let high = verify_u1_gcode(&make_collision(dx, 1.2), &pol);
            low.violations
                .iter()
                .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART" && v.line == 13)
                && high.passed
        };
        let hit0 = crossing(-0.01);
        let hit1 = crossing(0.01);
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "invariance_001mm_occupancy_shift".into(),
            category: "spatial-collision".into(),
            passed: hit0 && hit1,
            expected: "Low crossings at X99.99 and X100.01 fail, high crossings pass".into(),
            observed: format!("X99.99 controls={hit0}, X100.01 controls={hit1}"),
        });
    }

    // 11. DoS Guard: Extreme DDA travel coordinate `G1 X1e9` terminates immediately and flags OUT_OF_ENVELOPE
    {
        let gcode = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
T0
G90
M83
G1 X50 Y50 Z0.20 F6000
G1 X100 Y50 E1.5 F1800
G1 X1000000000 Y50 Z0.20 F6000
";
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode(gcode, &pol);
        let ok = !rep.passed && rep.violation_counts_by_code.contains_key("OUT_OF_ENVELOPE");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "dos_guard_extreme_dda_x1e9".into(),
            category: "dos-safety".into(),
            passed: ok,
            expected: "Reject the travel with OUT_OF_ENVELOPE".into(),
            observed: format!(
                "passed={}, codes={:?}",
                rep.passed, rep.violation_counts_by_code
            ),
        });
    }

    // 12. DoS Guard: Reject excessive chord counts below the radius ceiling
    {
        let gcode = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
T0
G90
M83
G1 X50 Y50 Z0.20 F6000
G1 X80 Y50 E1.0 F1800
G3 X80 Y50 I9000 J0 F3000
";
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode(gcode, &pol);
        let ok = rep
            .violations
            .iter()
            .any(|v| v.code == "INVALID_ARC" && v.detail.contains("chord"));
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "dos_guard_arc_chord_limit".into(),
            category: "dos-safety".into(),
            passed: ok,
            expected: "Reject the full circle at the chord limit with INVALID_ARC".into(),
            observed: format!(
                "passed={}, codes={:?}",
                rep.passed, rep.violation_counts_by_code
            ),
        });
    }

    // 13. Binary/Archive Rejection: ZIP/.3mf bytes passed as G-code return verdict=INVALID (Orca #16954)
    {
        let ref_3mf = build_reference_four_head_3mf();
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let rep = verify_u1_gcode_bytes(&ref_3mf, &pol);
        let ok = rep.verdict == "INVALID"
            && !rep.passed
            && rep
                .violation_counts_by_code
                .contains_key("BINARY_OR_ARCHIVE_INPUT");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "binary_zip_as_gcode_rejected".into(),
            category: "input-safety".into(),
            passed: ok,
            expected:
                "Reject .3mf/ZIP bytes as G-code with verdict=INVALID (BINARY_OR_ARCHIVE_INPUT)"
                    .into(),
            observed: format!(
                "verdict={}, codes={:?}",
                rep.verdict, rep.violation_counts_by_code
            ),
        });
    }

    // 14. Real-World Orca/Klipper Traps: a file that loads the saved calibration with
    //     FLOW_APPLY_CALIBRATE_K and then overrides it with SET_PRESSURE_ADVANCE. The stock
    //     SM_PRINT_FLOW_CALIBRATE line is no conflict, because U1 firmware obeys only one of the two.
    //     E1e-5 scientific notation accepted, and European locale X10,5 comma decimal rejected.
    {
        let pol = preset_policy(U1ProfilePreset::U1Stock04);
        let pa_and_sci = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
T0
FLOW_APPLY_CALIBRATE_K EXTRUDER=0
SET_PRESSURE_ADVANCE ADVANCE=0.04
G90
M83
G1 X50 Y50 Z0.20 F6000
G1 X90 Y50 E1.2 F1800
G1 X90.5 Y50 E1e-5 F1800
";
        let rep_pa = verify_u1_gcode(pa_and_sci, &pol);
        let stock = pa_and_sci.replace("FLOW_APPLY_CALIBRATE_K", "SM_PRINT_FLOW_CALIBRATE");
        let rep_stock = verify_u1_gcode(&stock, &pol);

        let comma_dec = "\
; nozzle_diameter = 0.4,0.4,0.4,0.4
G28
M190 S60
M109 S220 T0
T0
G90
M83
G1 X50,5 Y50 Z0.20 F6000
G1 X90 Y50 E1.2 F1800
";
        let rep_comma = verify_u1_gcode(comma_dec, &pol);

        let ok = rep_pa.pa_authority_conflict
            && rep_pa
                .violations
                .iter()
                .any(|v| v.code == "PA_AUTHORITY_CONFLICT" && v.line == 7)
            && rep_stock.passed
            && !rep_stock.pa_authority_conflict
            && (rep_pa.heads[0].deposited_mm3 - 1.20001 * area_175).abs() < 1e-10
            && rep_comma
                .violation_counts_by_code
                .contains_key("LOCALE_COMMA_DECIMAL");
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "orca_pa_conflict_scinotation_comma_decimal".into(),
            category: "u1-firmware".into(),
            passed: ok,
            expected: "Catch PA_AUTHORITY_CONFLICT after FLOW_APPLY_CALIBRATE_K, pass the stock calibrate line, accept E1e-5, catch LOCALE_COMMA_DECIMAL".into(),
            observed: format!(
                "pa_conflict={}, stock_pa_conflict={}, deposited={:.8} mm³, comma_caught={}",
                rep_pa.pa_authority_conflict,
                rep_stock.pa_authority_conflict,
                rep_pa.heads[0].deposited_mm3,
                rep_comma.violation_counts_by_code.contains_key("LOCALE_COMMA_DECIMAL")
            ),
        });
    }

    // 15. 3MF & Geometry Fixes: M620 S255 non-corruption, Head-4 bed ceiling, Production-3MF p:path,
    //     coincident solid containment collision, and off-bed rejection in visual_sheet.
    {
        let test_mappings = vec![TranspiledSlotMapping {
            source_slot: 3,
            source_material: "PLA".into(),
            source_hex: "#1C1C1A".into(),
            assigned_toolhead: 2,
            u1_material: "PLA".into(),
            u1_hex: "#1C1C1A".into(),
            delta_e00: 0.0,
            z_range_mm: [0.0, 20.0],
            docked_reload_at_z_mm: None,
        }];
        let sanitized =
            sanitize_layer_gcode_xml("M620 S255\nM620 S10\nM620 S2\nM400 U1", &test_mappings);
        let m620_ok = !sanitized.contains("T155")
            && !sanitized.contains("T00")
            && sanitized.contains("T2")
            && sanitized.contains("PAUSE");

        let mut u1 = PrinterProfile::snapmaker_u1();
        let mut heads = u1.effective_toolheads();
        heads[0].filament = FilamentKind::PETG;
        heads[1].filament = FilamentKind::PETG;
        heads[2].filament = FilamentKind::PETG;
        heads[3].filament = FilamentKind::PLA; // Head 4 PLA must pull bed ceiling down to 65 C!
        u1.toolheads = Some(heads);
        let mut doc = DesignDoc::empty();
        doc.printer_profile = u1;
        // Both polymers form the model at the bed, including the PLA on Head 4.
        let zones = vec![
            AmsZoneAssignment {
                extruder: 1,
                label: "H1".into(),
                color_hex: "#1C1C1A".into(),
                feature_ids: vec![],
                z_range_um: Some([0, 1000]),
            },
            AmsZoneAssignment {
                extruder: 4,
                label: "H4".into(),
                color_hex: "#BA3A14".into(),
                feature_ids: vec![],
                z_range_um: Some([0, 1000]),
            },
        ];
        let laws = compute_u1_survival_laws(&doc, &zones, false);
        let head4_bed_ok = laws.reconciled_bed_temp_c <= 65;

        // Production-3MF external p:path resolution
        let sub_model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources><object id="9" type="model" name="SubPart"><mesh><vertices>
    <vertex x="10" y="10" z="0"/><vertex x="20" y="10" z="0"/><vertex x="20" y="20" z="0"/><vertex x="10" y="20" z="0"/>
    <vertex x="10" y="10" z="10"/><vertex x="20" y="10" z="10"/><vertex x="20" y="20" z="10"/><vertex x="10" y="20" z="10"/>
  </vertices><triangles>
    <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
    <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
    <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
  </triangles></mesh></object></resources>
</model>"#;
        let root_model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
  <resources><object id="1" type="model"><components><component p:path="/3D/Objects/sub.model" objectid="9"/></components></object></resources>
  <build><item objectid="1"/></build>
</model>"#;
        let prod_3mf = write_pkzip_stored_bytes(&[
            ("3D/3dmodel.model", root_model.as_bytes()),
            ("3D/Objects/sub.model", sub_model.as_bytes()),
        ]);
        let prod_parts = load_3mf_parts_from_bytes(&prod_3mf).unwrap_or_default();
        let prod_ok = prod_parts.len() == 1 && prod_parts[0].tris.len() == 12;

        // Nested/coincident solid collision detection
        let outer = make_box_part("Outer", 1, 0.0, 20.0, 0.0, 20.0, 0.0, 20.0);
        let inner = make_box_part("Inner", 2, 5.0, 15.0, 5.0, 15.0, 5.0, 15.0);
        let nested_ok = count_colliding_pairs(&[outer, inner]) > 0;

        // Off-bed object check in visual_sheet (X=290 > 270 mm U1 bed)
        let off_bed_model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources><object id="2" type="model" name="TooWide"><mesh><vertices>
    <vertex x="260" y="10" z="0"/><vertex x="290" y="10" z="0"/><vertex x="290" y="30" z="0"/><vertex x="260" y="30" z="0"/>
    <vertex x="260" y="10" z="10"/><vertex x="290" y="10" z="10"/><vertex x="290" y="30" z="10"/><vertex x="260" y="30" z="10"/>
  </vertices><triangles>
    <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
    <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
    <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
  </triangles></mesh></object></resources>
  <build><item objectid="2"/></build>
</model>"#;
        let off_bed_3mf =
            write_pkzip_stored_bytes(&[("3D/3dmodel.model", off_bed_model.as_bytes())]);
        let off_bed_ok = preview_sheet_from_bytes(&off_bed_3mf, "none", false)
            .is_ok_and(|(r, _)| r.out_of_bounds_parts > 0 && !r.ok);

        let ok = m620_ok && head4_bed_ok && prod_ok && nested_ok && off_bed_ok;
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "transpiler_m620_head4_prod3mf_and_geometry".into(),
            category: "3mf-and-geometry".into(),
            passed: ok,
            expected: "M620 S255 safe, Head-4 PLA caps bed<=65C, p:path resolved, nested solid collides, off-bed rejected".into(),
            observed: format!(
                "m620={m620_ok}, head4_bed={}C, prod3mf={prod_ok}, nested_coll={nested_ok}, off_bed_flag={off_bed_ok}",
                laws.reconciled_bed_temp_c
            ),
        });
    }

    // 16. Reference 4-head .3mf conversion + round-trip 1..4 extruders + 6-panel pure-Rust PNG X-ray
    {
        let ref_3mf = build_reference_four_head_3mf();
        let u1 = PrinterProfile::snapmaker_u1();
        let conv = transpile_bambu_3mf_to_u1(
            &ref_3mf,
            &u1,
            &BambuTranspileOptions {
                promote_zero_scar_support: false,
                preserve_source_loadout: true,
            },
        );
        let (conv_ok, conv_obs) = match conv {
            Ok(receipt) => {
                let entries = inspect_3mf_zip(&receipt.output_bytes).ok();
                let has_ps = entries
                    .as_ref()
                    .is_some_and(|e| e.contains_key("Metadata/project_settings.config"));
                let roundtrip_exts: Vec<u8> = load_3mf_parts_from_bytes(&receipt.output_bytes)
                    .map(|parts| {
                        let mut exts: Vec<u8> = parts.into_iter().map(|p| p.extruder).collect();
                        exts.sort_unstable();
                        exts.dedup();
                        exts
                    })
                    .unwrap_or_default();
                let png_res = preview_sheet_from_bytes(&receipt.output_bytes, "auto", false);
                let png_ok = png_res.as_ref().is_ok_and(|(r, png)| {
                    r.bodies.len() == 4
                        && r.out_of_bounds_parts == 0
                        && r.ok
                        && png.starts_with(b"\x89PNG\r\n\x1a\n")
                });
                let png_len = png_res.map(|(_, p)| p.len()).unwrap_or(0);
                (
                    has_ps
                        && png_ok
                        && receipt.mapped_slots.len() == 4
                        && roundtrip_exts == vec![1, 2, 3, 4],
                    format!(
                        "mapped_slots={}, exts={roundtrip_exts:?}, has_settings={has_ps}, xray_png_bytes={png_len}",
                        receipt.mapped_slots.len()
                    ),
                )
            }
            Err(e) => (false, format!("err: {e}")),
        };
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "reference_3mf_convert_roundtrip_and_xray".into(),
            category: "3mf-and-xray".into(),
            passed: conv_ok,
            expected: "4 heads [1,2,3,4] round-tripped, U1 project_settings written, fits bed, valid PNG X-ray".into(),
            observed: conv_obs,
        });
    }

    // 17. Layer-1 Textured PEI bed-temperature feasibility + 1-click .3mf thermodynamic plate splitter
    {
        let impossible_gcode = "\
; nozzle_diameter = 0.6,0.6,0.6,0.6
G28
M190 S50
M109 S250 T0
T0
G90
M83
;LAYER_CHANGE
;Z:0.24
G1 X60 Y60 Z0.24 F6000
;TYPE:Outer wall
G1 X100 Y60 E2.0 F1200
T3
M109 S230 T3
G1 X140 Y60 Z0.24 F6000
;TYPE:Outer wall
G1 X180 Y60 E2.0 F900
";
        let pol = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let rep = verify_u1_gcode(impossible_gcode, &pol);
        let gcode_caught = !rep.passed
            && rep
                .violation_counts_by_code
                .contains_key("IMPOSSIBLE_BED_WINDOW")
            && rep
                .bed_thermal_window
                .as_ref()
                .is_some_and(|w| !w.feasible && w.required_min_c == 70 && w.allowed_max_c == 65);

        let ref_3mf = build_reference_four_head_3mf();
        let split_res = drawplate_3mf::split_3mf_by_bed_temp(
            &ref_3mf,
            [
                FilamentKind::PETGCF,
                FilamentKind::PETG,
                FilamentKind::PLA,
                FilamentKind::TPU,
            ],
            0.6,
        );
        let (split_ok, split_obs) = match split_res {
            Ok(sr) => {
                let p0_ok = sr.archives.first().is_some_and(|a| {
                    a.summary.recommended_bed_temp_c >= 70
                        && a.summary.recommended_bed_temp_c <= 85
                        && load_3mf_parts_from_bytes(&a.output_bytes).is_ok_and(|p| p.len() == 2)
                });
                let p1_ok = sr.archives.get(1).is_some_and(|a| {
                    a.summary.recommended_bed_temp_c >= 45
                        && a.summary.recommended_bed_temp_c <= 65
                        && load_3mf_parts_from_bytes(&a.output_bytes).is_ok_and(|p| p.len() == 2)
                });
                (
                    sr.report.needs_split
                        && !sr.report.source_window_feasible
                        && sr.archives.len() == 2
                        && p0_ok
                        && p1_ok,
                    format!(
                        "gcode_caught={gcode_caught}, plates={}, beds={:?}",
                        sr.archives.len(),
                        sr.archives
                            .iter()
                            .map(|a| a.summary.recommended_bed_temp_c)
                            .collect::<Vec<_>>()
                    ),
                )
            }
            Err(e) => (false, format!("gcode_caught={gcode_caught}, split_err={e}")),
        };
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "thermodynamic_bed_window_and_plate_split".into(),
            category: "thermal-split".into(),
            passed: gcode_caught && split_ok,
            expected: "IMPOSSIBLE_BED_WINDOW caught (70>65 C) + 4-head .3mf split into 2 valid plates (75 C + 55-60 C)".into(),
            observed: split_obs,
        });
    }

    // 18. Closed-loop cryptographic Proof-of-Print auditor + empirical U1 swap-time calibrator
    {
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
        let telemetry = "\
{\"wallTs\":1000.0,\"corexyDriftMm\":0,\"state\":\"printing\",\"filename\":\"ab.gcode\",\"print_duration\":10.0,\"total_duration\":20.0,\"filament_used\":100.0,\"layer\":1,\"total_layer\":2,\"active_extruder\":\"extruder2\",\"live_e_vel\":0.5,\"bed\":{\"temperature\":60.0},\"e1\":{\"error_count\":0,\"retry_count\":0},\"e2\":{\"error_count\":0,\"retry_count\":0},\"exception\":{}}\n\
{\"wallTs\":1004.0,\"state\":\"printing\",\"filename\":\"ab.gcode\",\"print_duration\":14.0,\"total_duration\":24.0,\"filament_used\":120.0,\"layer\":1,\"total_layer\":2,\"active_extruder\":\"extruder1\",\"live_e_vel\":0.0,\"bed\":{\"temperature\":60.0},\"e1\":{\"error_count\":0,\"retry_count\":0},\"e2\":{\"error_count\":0,\"retry_count\":0},\"exception\":{}}\n\
{\"wallTs\":1011.3,\"state\":\"printing\",\"filename\":\"ab.gcode\",\"print_duration\":21.3,\"total_duration\":31.3,\"filament_used\":140.0,\"layer\":1,\"total_layer\":2,\"active_extruder\":\"extruder1\",\"live_e_vel\":0.4,\"bed\":{\"temperature\":60.0},\"e1\":{\"error_count\":0,\"retry_count\":0},\"e2\":{\"error_count\":0,\"retry_count\":0},\"exception\":{}}\n\
{\"wallTs\":1050.0,\"state\":\"complete\",\"filename\":\"ab.gcode\",\"print_duration\":60.0,\"total_duration\":70.0,\"filament_used\":250.0,\"layer\":2,\"total_layer\":2,\"active_extruder\":\"extruder1\",\"live_e_vel\":0.0,\"bed\":{\"temperature\":59.9},\"e1\":{\"error_count\":0,\"retry_count\":0},\"e2\":{\"error_count\":0,\"retry_count\":0},\"exception\":{}}\n";
        let peel = r#"{"photoSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","verdict":"PASS","roughnessRatio":1.80,"orangeSpecks":0}"#;
        let pol = build_custom_policy(0.6, ["PETG-CF", "PETG", "PLA", "TPU"], true).unwrap();
        let res = crate::run_audit::audit_named_run(
            gcode.as_bytes(),
            &pol,
            telemetry.as_bytes(),
            Some(peel.as_bytes()),
            Some("ab.gcode"),
        );
        let (ok, obs) = match res {
            Ok(a) => (
                a.passed
                    && a.verdict == "VERIFIED"
                    && a.swap_calibration.median_swap_s == Some(11.3)
                    && a.chain_sha256.starts_with("sha256:")
                    && a.peel_receipt_sha256.is_some(),
                format!(
                    "verdict={}, median_swap={:?}s, chain={}...",
                    a.verdict,
                    a.swap_calibration.median_swap_s,
                    &a.chain_sha256[..20.min(a.chain_sha256.len())]
                ),
            ),
            Err(e) => (false, format!("err: {e}")),
        };
        cases.push(ProofCaseResult {
            title: String::new(),
            summary: String::new(),
            id: "closed_loop_proof_of_print_and_swap_calibrator".into(),
            category: "closed-loop-audit".into(),
            passed: ok,
            expected: "VERIFIED closed-loop SHA-256 chain (slice + telemetry + peel) with 11.3 s measured swap".into(),
            observed: obs,
        });
    }

    for c in &mut cases {
        let (title, summary) = plain_proof_copy(&c.id);
        c.title = title.into();
        c.summary = summary.into();
    }

    let total_cases = cases.len();
    let passed_cases = cases.iter().filter(|c| c.passed).count();
    let failed_cases = total_cases - passed_cases;
    ProofSuiteReport {
        passed: failed_cases == 0,
        total_cases,
        passed_cases,
        failed_cases,
        cases,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_proof_suite_passes_100_percent() {
        let report = run_offline_proof_suite();
        assert_eq!(
            report.total_cases, 18,
            "Expected 18 deterministic proof cases"
        );
        for c in &report.cases {
            assert!(
                !c.title.is_empty()
                    && !c.summary.is_empty()
                    && c.title != "Engine verification check"
            );
            assert!(
                c.passed,
                "Proof case {} failed: expected={}, observed={}",
                c.id, c.expected, c.observed
            );
        }
        assert!(report.passed);
    }
}
