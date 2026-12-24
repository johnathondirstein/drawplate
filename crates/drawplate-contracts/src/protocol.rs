#![forbid(unsafe_code)]

use crate::{
    AutoOrientResult, DesignDoc, DfamReport, KernelWarning, MeshBuffers, Microns, PrinterProfile,
    SemanticTopoId,
};
use serde::{Deserialize, Serialize};

/// Compact closed bodies for the material cutaway. Coordinates and index
/// order come directly from the meshes sent to the 3MF writer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialVolume {
    pub extruder: u8,
    pub positions: Vec<f32>,
    pub indices: Vec<u32>,
    pub interlock_engaged: bool,
    pub estimated_grams: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlateExportItem {
    pub doc: DesignDoc,
    pub part_name: String,
    pub offset_mm: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranspiledSlotMapping {
    pub source_slot: u8,
    pub source_material: String,
    pub source_hex: String,
    pub assigned_toolhead: u8,
    pub u1_material: String,
    pub u1_hex: String,
    pub delta_e00: f64,
    pub z_range_mm: [f64; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docked_reload_at_z_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum EngineRequest {
    #[serde(rename_all = "camelCase")]
    FirstTryHull {
        request_id: Option<String>,
        views: Vec<crate::CameraViewProjection>,
    },
    #[serde(rename_all = "camelCase")]
    Ping {
        #[serde(default)]
        request_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    EvaluateFlexProbe {
        request_id: String,
        doc: DesignDoc,
        load_kg: f64,
    },
    #[serde(rename_all = "camelCase")]
    Evaluate {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
    },
    #[serde(rename_all = "camelCase")]
    AutoOrient {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
    },
    #[serde(rename = "export_3mf", rename_all = "camelCase")]
    Export3mf {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        output_path: String,
        #[serde(default)]
        part_name: Option<String>,
    },
    #[serde(rename = "export_test_fit_3mf", rename_all = "camelCase")]
    ExportTestFit3mf {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        output_path: String,
        #[serde(default)]
        slice_z_um: Option<[Microns; 2]>,
    },
    #[serde(rename = "export_fit_matrix_3mf", rename_all = "camelCase")]
    ExportFitMatrix3mf {
        #[serde(default)]
        request_id: Option<String>,
        output_path: String,
        nominal_diameter_mm: f64,
        #[serde(default, alias = "holeOffsetMm")]
        hole_bias_mm: f64,
        #[serde(default, alias = "xyContourCompensationMm")]
        contour_bias_mm: f64,
    },
    #[serde(rename = "export_plate_3mf", rename_all = "camelCase")]
    ExportPlate3mf {
        #[serde(default)]
        request_id: Option<String>,
        items: Vec<PlateExportItem>,
        output_path: String,
    },
    #[serde(rename_all = "camelCase")]
    ExportStep {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        output_path: String,
    },
    #[serde(rename_all = "camelCase")]
    ExportStl {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        output_path: String,
    },
    #[serde(rename_all = "camelCase")]
    StepFitSandbox {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        pull_mm: [f32; 3],
        #[serde(default)]
        steps: u32,
    },
    #[serde(rename = "export_raw_mesh_3mf", rename_all = "camelCase")]
    ExportRawMesh3mf {
        #[serde(default)]
        request_id: Option<String>,
        part_name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        positions: Vec<f32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        indices: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        positions_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        indices_b64: Option<String>,
        printer_profile: PrinterProfile,
        wall_loops: u8,
        infill_pct: u8,
        #[serde(default)]
        enable_support: bool,
        output_path: String,
    },
    #[serde(rename = "export_assembly_3mf", rename_all = "camelCase")]
    ExportAssembly3mf {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        plates: Vec<DesignDoc>,
        max_bed_mm: f64,
        output_path: String,
    },
    #[serde(rename = "export_split_plate_3mf", rename_all = "camelCase")]
    ExportSplitPlate3mf {
        #[serde(default)]
        request_id: Option<String>,
        doc: DesignDoc,
        #[serde(default)]
        max_bed_mm: Option<f64>,
        #[serde(default)]
        axis: Option<String>,
        #[serde(default)]
        key_count: Option<u8>,
        #[serde(default)]
        clearance_um: Option<Microns>,
        output_path: String,
    },
    #[serde(rename = "transpile_bambu_3mf", rename_all = "camelCase")]
    TranspileBambu3mf {
        #[serde(default)]
        request_id: Option<String>,
        input_base64: String,
        output_path: String,
        printer_profile: PrinterProfile,
        #[serde(default)]
        promote_zero_scar_support: bool,
        #[serde(default)]
        heal_calibrated_bores: bool,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineResponse {
    #[serde(rename_all = "camelCase")]
    FirstTryHull {
        request_id: Option<String>,
        ok: bool,
        size_mm: [f64; 3],
        corner_mm: [f64; 4],
        confidence: f64,
    },
    #[serde(rename_all = "camelCase")]
    Pong {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        version: String,
    },
    #[serde(rename_all = "camelCase")]
    FlexProbeEvaluated {
        ok: bool,
        request_id: String,
        max_deflection_mm: f64,
        safety_factor: f64,
        critical_zone: String,
        summary: String,
    },
    #[serde(rename_all = "camelCase")]
    Evaluated {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        mesh: MeshBuffers,
        dfam: DfamReport,
        warnings: Vec<KernelWarning>,
        semantic_faces: Vec<SemanticTopoId>,
        semantic_edges: Vec<SemanticTopoId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        material_volumes: Vec<MaterialVolume>,
        rebuild_ms: f64,
    },
    #[serde(rename_all = "camelCase")]
    AutoOriented {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        orient: AutoOrientResult,
        doc: DesignDoc,
        mesh: MeshBuffers,
        dfam: DfamReport,
        rebuild_ms: f64,
    },
    #[serde(rename = "exported_3mf", rename_all = "camelCase")]
    Exported3mf {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
        dfam: DfamReport,
        volume_mm3: f64,
        estimated_grams: f64,
        estimated_minutes: u32,
    },
    #[serde(rename = "exported_test_fit_3mf", rename_all = "camelCase")]
    ExportedTestFit3mf {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
        mesh: MeshBuffers,
        volume_mm3: f64,
        estimated_grams: f64,
        estimated_minutes: u32,
        watertight: bool,
    },
    #[serde(rename = "exported_fit_matrix_3mf", rename_all = "camelCase")]
    ExportedFitMatrix3mf {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
        bores_mm: [f64; 5],
        estimated_grams: f64,
        watertight: bool,
        label: String,
    },
    #[serde(rename = "exported_plate_3mf", rename_all = "camelCase")]
    ExportedPlate3mf {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
        part_count: usize,
        plate_count: usize,
        volume_mm3: f64,
        total_grams: f64,
        total_minutes: u32,
    },
    #[serde(rename_all = "camelCase")]
    ExportedStep {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
    },
    #[serde(rename_all = "camelCase")]
    ExportedStl {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
        triangle_count: u32,
        watertight: bool,
    },
    #[serde(rename_all = "camelCase")]
    FitSandboxStepped {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        mate_pos_mm: [f32; 3],
        deflection_mm: f32,
        penetration_um: i64,
        spring_force_n: f32,
        stress_ratio: f32,
        contact_count: u32,
        snapped_in: bool,
        status_label: String,
    },
    #[serde(rename = "transpiled_bambu_3mf", rename_all = "camelCase")]
    TranspiledBambu3mf {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        output_path: String,
        bytes_written: usize,
        source_slicer: String,
        plate_count: usize,
        object_count: usize,
        triangle_count: usize,
        preserved_paint_triangles: usize,
        preserved_modifiers: usize,
        stripped_gcode_tokens: Vec<String>,
        mapped_slots: Vec<TranspiledSlotMapping>,
        reconciled_bed_temp_c: u16,
        saved_purge_grams: f64,
        saved_minutes: u32,
        healed_bores: usize,
        summary: String,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        message: String,
    },
}
