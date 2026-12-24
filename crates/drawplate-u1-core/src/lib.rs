#![forbid(unsafe_code)]

//! Authoritative Snapmaker U1 four-head G-code verifier, `.3mf` diagnostics,
//! 6-panel pure-Rust X-ray renderer, and deterministic offline proof suite.
//!
//! Compiles identically to native targets (Windows, macOS, Linux) and
//! WebAssembly (`wasm32-unknown-unknown`) with zero `unsafe` code.

pub mod bed_topography;
pub use bed_topography::{
    AdaptiveFeasibility, BedMeshInput, BedTopographyReport, FootprintInput, HeatmapGrid,
    OptimalPlacement, analyze_bed_topography,
};
mod broadphase;
pub mod bvh;
pub mod clearance;
mod extra_tools;
mod file_settings;
pub mod finish_the_part;
pub mod gcode_file;
pub mod gcode_verify;
pub mod geometry;
pub mod head_contract;
pub use drawplate_3mf::{mesh3mf, mesh3mf_xform};
pub use head_contract::{
    AssignmentSolver, ContractFinding, HeadContractReport, LiveHeadState, SlicedHeadRequirement,
    evaluate_head_contract,
};
pub mod profiles;
pub mod proofs;
pub mod receipt;
pub mod run_audit;
pub mod sha256;
pub mod showcase;
pub mod surface_promise;
pub mod swap_bill;
pub mod tri_dist;
pub mod tri_predicates;
pub mod visual_sheet;

pub use gcode_verify::{
    FirstDepositionEvent, GcodeViolation, HeadVerifySummary, ToolpathPreviewData,
    ToolpathPreviewMeta, U1GcodeVerifyPolicy, U1GcodeVerifyReport, U1HeadVerifySpec,
    ViolationMarker, decode_gcode_bytes, verify_and_extract_toolpath,
    verify_and_extract_toolpath_bytes, verify_u1_gcode, verify_u1_gcode_bytes,
};
pub use profiles::{
    MaterialLimit, U1ProfilePreset, auto_policy_from_gcode, build_custom_policy, preset_policy,
    resolve_material_limit,
};
pub use proofs::{
    ProofCaseResult, ProofSuiteReport, build_reference_four_head_3mf, run_offline_proof_suite,
};
pub use receipt::{
    FlightCheckClaim, FlightCheckReceipt, FlightCheckTelemetry, RECEIPT_RULESET, RECEIPT_SCHEMA,
    ReceiptCounts, ReceiptFinding, ReceiptInputDigest, canonical_policy_sha256,
    compute_flight_check_receipt, format_receipt_stamp_line, strip_drawplate_stamp,
};
pub use run_audit::{
    ClosedLoopRunAudit, EMPIRICAL_U1_06MM_SWAP_S, GcodeRunSummary, MeasuredToolSwap,
    NOMINAL_SLICER_SWAP_S, PeelEvidenceSummary, RunAuditCheck, SwapCalibrationSummary,
    TelemetryCoverage, TelemetryRunSummary, audit_closed_loop_run, audit_covered_run,
    audit_named_run,
};
pub use showcase::{
    SafeGcodePatchResult, SafePatchLineDiff, ShowcaseGcodeVariant, build_showcase_nozzle_caddy_3mf,
    build_showcase_nozzle_caddy_gcode, suggest_safe_gcode_patch,
};
/// The Swap Bill's planning number is the median from our own U1 receipt. Change them together.
const _: () = assert!(swap_bill::DEFAULT_SWAP_SECONDS_ESTIMATE == EMPIRICAL_U1_06MM_SWAP_S);

pub use visual_sheet::{
    ScarMapResult, ScarMapSummary, VisualCompilerReport, compute_scar_map, preview_sheet_from_bytes,
};

#[cfg(test)]
pub(crate) mod tests {
    use crate::mesh3mf::MeshPart3mf;
    use drawplate_3mf::write_pkzip_stored_bytes;

    pub(crate) fn u1_status() -> serde_json::Value {
        let mut snapshot: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/u1/u1_hardware_snapshot_real.json"
        ))
        .unwrap();
        snapshot["status"].take()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn make_box_mesh(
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
        let sx = x1 - x0;
        let sy = y1 - y0;
        let sz = z1 - z0;
        MeshPart3mf {
            id: 2,
            name: name.to_string(),
            extruder: ext,
            verts,
            tris,
            aabb_min: [x0, y0, z0],
            aabb_max: [x1, y1, z1],
            volume_cm3: (sx * sy * sz) / 1000.0,
            surface_area_mm2: 2.0 * (sx * sy + sy * sz + sz * sx),
        }
    }

    pub(crate) fn cube_3mf() -> Vec<u8> {
        let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="2" type="model" name="UnitCube">
      <mesh>
        <vertices>
          <vertex x="10" y="10" z="0"/><vertex x="20" y="10" z="0"/>
          <vertex x="20" y="20" z="0"/><vertex x="10" y="20" z="0"/>
          <vertex x="10" y="10" z="10"/><vertex x="20" y="10" z="10"/>
          <vertex x="20" y="20" z="10"/><vertex x="10" y="20" z="10"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="2" v3="1" pid="1" p1="1"/><triangle v1="0" v2="3" v3="2" pid="1" p1="1"/>
          <triangle v1="4" v2="5" v3="6" pid="1" p1="1"/><triangle v1="4" v2="6" v3="7" pid="1" p1="1"/>
          <triangle v1="0" v2="1" v3="5" pid="1" p1="1"/><triangle v1="0" v2="5" v3="4" pid="1" p1="1"/>
          <triangle v1="1" v2="2" v3="6" pid="1" p1="1"/><triangle v1="1" v2="6" v3="5" pid="1" p1="1"/>
          <triangle v1="2" v2="3" v3="7" pid="1" p1="1"/><triangle v1="2" v2="7" v3="6" pid="1" p1="1"/>
          <triangle v1="3" v2="0" v3="4" pid="1" p1="1"/><triangle v1="3" v2="4" v3="7" pid="1" p1="1"/>
        </triangles>
      </mesh>
    </object>
  </resources>
  <build><item objectid="2"/></build>
</model>"#;
        write_pkzip_stored_bytes(&[("3D/3dmodel.model", model.as_bytes())])
    }

    pub(crate) fn inch_model() -> &'static str {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="inch" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources><object id="2" name="InchCube"><mesh><vertices>
    <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="1" y="1" z="0"/><vertex x="0" y="1" z="0"/>
    <vertex x="0" y="0" z="1"/><vertex x="1" y="0" z="1"/><vertex x="1" y="1" z="1"/><vertex x="0" y="1" z="1"/>
  </vertices><triangles>
    <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
    <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
    <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
  </triangles></mesh></object></resources>
  <build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 1 0 0"/></build>
</model>"#
    }
}
