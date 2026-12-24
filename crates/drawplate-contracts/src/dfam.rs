use crate::{FilamentKind, Microns, Millidegrees, SemanticTopoId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfamSeverity {
    Critical,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SuggestedFix {
    #[serde(rename_all = "camelCase")]
    ReplaceWithChamfer {
        fillet_feature_id: String,
        edge_id: SemanticTopoId,
        dist_um: Microns,
        angle_mdeg: Millidegrees,
    },
    #[serde(rename_all = "camelCase")]
    TeardropCrown {
        feature_id: String,
        angle_mdeg: Millidegrees,
    },
    #[serde(rename_all = "camelCase")]
    ExpandBossOuterDia {
        feature_id: String,
        recommended_outer_dia_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    AddCollarFlange {
        target_face: SemanticTopoId,
        lip_width_um: Microns,
        thickness_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    AutoOrient {
        #[serde(rename = "quatXYZW")]
        quat_xyzw: [f64; 4],
    },
    #[serde(rename_all = "camelCase")]
    LayFlat {
        #[serde(rename = "quatXYZW")]
        quat_xyzw: [f64; 4],
    },
    #[serde(rename_all = "camelCase")]
    SplitWithDovetails {
        axis: String,
        key_count: u8,
        clearance_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    SplitWithSteelCore {
        feature_id: String,
        bolt_standard: String,
        bore_dia_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    AddRootFillet {
        edge_id: SemanticTopoId,
        radius_um: Microns,
        wall_loops: u8,
    },
    #[serde(rename_all = "camelCase")]
    SnapWallThickness {
        recommended_wall_um: Microns,
        recommended_wall_loops: u8,
    },
    #[serde(rename_all = "camelCase")]
    ExportTestFit { mating_id: String },
    #[serde(rename_all = "camelCase")]
    UpgradeHardenedNozzle { slot_index: u8 },
    #[serde(rename_all = "camelCase")]
    InstallTopCover,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DfamIssue {
    #[serde(rename_all = "camelCase")]
    BottomFilletTrap {
        edge_id: SemanticTopoId,
        feature_id: String,
        radius_um: Microns,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    HorizontalHoleSag {
        feature_id: String,
        face_id: SemanticTopoId,
        dia_um: Microns,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    ThinHardwareBoss {
        feature_id: String,
        bore_um: Microns,
        outer_dia_um: Microns,
        radial_wall_um: Microns,
        required_radial_wall_um: Microns,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    MissingRetentionFlange {
        feature_id: String,
        target_face: SemanticTopoId,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    UnsupportedOverhang {
        unsupported_area_mm2: f64,
        max_overhang_deg: f32,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    SubNozzleWall {
        feature_id: Option<String>,
        min_wall_um: Microns,
        required_wall_um: Microns,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    ZShearCritical {
        feature_id: String,
        lambda_z: f64,
        eq_dia_mm: f64,
        lever_mm: f64,
        slice_z_mm: f64,
        kt: f64,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    ZShearAdvisory {
        feature_id: String,
        lambda_z: f64,
        slice_z_mm: f64,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    UnverifiedPhotoMating {
        param_id: String,
        mating_id: String,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    BedBoundsExceeded {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        suggested_fixes: Vec<SuggestedFix>,
        part_size_um: [Microns; 3],
        bed_um: [Microns; 3],
        severity: DfamSeverity,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    FloatingIsland {
        floating_components_count: u32,
        min_z_um: Microns,
        severity: DfamSeverity,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    AbrasiveNozzleMismatch {
        slot_index: u8,
        filament: FilamentKind,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    EnclosureRequired {
        slot_index: u8,
        filament: FilamentKind,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
    #[serde(rename_all = "camelCase")]
    ImmisciblePeelBoundary {
        slot_a: u8,
        slot_b: u8,
        min_wall_um: Microns,
        required_interlock_um: Microns,
        severity: DfamSeverity,
        message: String,
        suggested_fixes: Vec<SuggestedFix>,
    },
}

impl DfamIssue {
    pub fn severity(&self) -> DfamSeverity {
        match self {
            Self::BottomFilletTrap { severity, .. }
            | Self::HorizontalHoleSag { severity, .. }
            | Self::ThinHardwareBoss { severity, .. }
            | Self::MissingRetentionFlange { severity, .. }
            | Self::UnsupportedOverhang { severity, .. }
            | Self::SubNozzleWall { severity, .. }
            | Self::ZShearCritical { severity, .. }
            | Self::ZShearAdvisory { severity, .. }
            | Self::UnverifiedPhotoMating { severity, .. }
            | Self::BedBoundsExceeded { severity, .. }
            | Self::FloatingIsland { severity, .. }
            | Self::AbrasiveNozzleMismatch { severity, .. }
            | Self::EnclosureRequired { severity, .. }
            | Self::ImmisciblePeelBoundary { severity, .. } => *severity,
        }
    }

    pub fn blocks_print_ready(&self) -> bool {
        self.severity() == DfamSeverity::Critical
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoOrientResult {
    #[serde(rename = "quatXYZW")]
    pub quat_xyzw: [f64; 4],
    pub score_before: f64,
    pub score_after: f64,
    pub overhang_area_before_mm2: f64,
    pub overhang_area_after_mm2: f64,
    pub max_lambda_z_before: f64,
    pub max_lambda_z_after: f64,
    pub summary: String,
}

fn unavailable_rating(rating: &f64) -> bool {
    *rating <= 0. || !rating.is_finite()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeaStatus {
    NoLoad,
    MissingBoundary,
    Disconnected,
    NotConverged,
    VoxelEstimate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuralFeaReport {
    pub status: FeaStatus,
    pub load_case_id: Option<String>,
    pub pinned_voxels: usize,
    pub loaded_voxels: usize,
    pub relative_residual: Option<f64>,
    pub grid_dims: [usize; 3],
    pub voxel_size_mm: [f64; 3],
    pub sampled_volume_mm3: f64,
    pub resolution_limited: bool,
    pub active_voxels: usize,
    pub shell_voxels: usize,
    pub core_voxels: usize,
    pub pcg_iterations: usize,
    pub applied_force_n: f64,
    pub peak_failure_index: f64,
    pub safety_factor: f64,
    pub peak_stress_mpa: f64,
    pub peak_stress_pos_mm: [f64; 3],
    pub max_displacement_mm: f64,
    pub recommended_gusset_mm: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "unavailable_rating")]
    pub load_rating_kg: f64,
    pub solve_time_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DfamReport {
    pub print_ready: bool,
    pub issues: Vec<DfamIssue>,
    pub unsupported_overhang_area_mm2: f64,
    pub max_lambda_z: f64,
    pub min_wall_thickness_um: Microns,
    pub bed_bounds_exceeded: bool,
    pub floating_components_count: u32,
    pub non_manifold_edges: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_orient: Option<AutoOrientResult>,
    #[serde(default)]
    pub cleavage_planes_z_mm: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_fea: Option<StructuralFeaReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshBuffers {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub indices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triangle_tools: Vec<u8>,
    pub overhang_class: Vec<u8>,
    pub z_shear_risk: Vec<f32>,
    pub wall_thickness_um: Vec<u32>,
    pub face_ids: Vec<String>,
    pub bounds_min_mm: [f32; 3],
    pub bounds_max_mm: [f32; 3],
    pub volume_mm3: f64,
    pub estimated_grams: f64,
    pub estimated_minutes: u32,
    pub watertight: bool,
}
