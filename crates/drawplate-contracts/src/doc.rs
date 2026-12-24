use crate::{
    AmsColorZone, BoreDepth, DimRef, ExtrudeBoolean, HardwareInsertPause, HardwareStandard,
    LoadRole, LoftSection, LoftSectionShape, MatingSpec, Microns, Millidegrees, ParamDef,
    PolarItemShape, PrinterProfile, SemanticTopoId, SketchPlane, ThreadStandard,
    advanced_ops::{
        default_loft_segments, default_revolve_segments, default_span_angle_mdeg,
        default_sweep_segments, default_sweep_subdivisions,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod methods;
pub use methods::KernelWarning;

pub type FeatureRole = LoadRole;
pub type BooleanOp = ExtrudeBoolean;

fn default_thread_clearance_um() -> Microns {
    200
}

fn default_true() -> bool {
    true
}

fn default_target_sf() -> f64 {
    2.0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GussetProfile {
    #[default]
    Triangular,
    Parabolic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadCaseSpec {
    pub id: String,
    #[serde(default)]
    pub pinned_roles: Vec<LoadRole>,
    #[serde(default)]
    pub loaded_roles: Vec<LoadRole>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_faces: Vec<SemanticTopoId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loaded_faces: Vec<SemanticTopoId>,
    pub force_vector_n: [f64; 3],
    #[serde(default = "default_target_sf")]
    pub target_safety_factor: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FeatureOp {
    FirstTry {
        id: String,
        spec: crate::FirstTrySpec,
    },
    #[serde(rename_all = "camelCase")]
    PrimitiveBox {
        id: String,
        w_um: DimRef,
        d_um: DimRef,
        h_um: DimRef,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default)]
        boolean: ExtrudeBoolean,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_radius_um: Option<DimRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_plane_tilt_mdeg: Option<[Millidegrees; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dome_chamfer_levels: Option<u8>,
    },
    #[serde(rename_all = "camelCase")]
    PrimitiveCyl {
        id: String,
        dia_um: DimRef,
        h_um: DimRef,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inner_dia_um: Option<DimRef>,
        #[serde(default)]
        boolean: ExtrudeBoolean,
        #[serde(default)]
        steel_bolt_core: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_dia_um: Option<DimRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        knurl_flutes: Option<u8>,
    },
    #[serde(rename_all = "camelCase")]
    SketchExtrude {
        id: String,
        sketch_id: String,
        depth_um: DimRef,
        boolean: ExtrudeBoolean,
        role: LoadRole,
        #[serde(default)]
        plane: SketchPlane,
        #[serde(default)]
        points_um: Vec<[Microns; 2]>,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_plane_tilt_mdeg: Option<[Millidegrees; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dome_chamfer_levels: Option<u8>,
    },
    #[serde(rename_all = "camelCase")]
    HoleBore {
        id: String,
        parent_face: SemanticTopoId,
        dia_um: DimRef,
        depth_um: BoreDepth,
        teardrop45: bool,
        #[serde(default)]
        center_offset_um: [Microns; 2],
    },
    #[serde(rename_all = "camelCase")]
    HardwareBoss {
        id: String,
        standard: HardwareStandard,
        bore_um: DimRef,
        outer_dia_um: DimRef,
        depth_um: DimRef,
        #[serde(default)]
        offset_um: [Microns; 3],
    },
    #[serde(rename_all = "camelCase")]
    EdgeChamfer {
        id: String,
        target_edges: Vec<SemanticTopoId>,
        dist_um: DimRef,
        angle_mdeg: Millidegrees,
    },
    #[serde(rename_all = "camelCase")]
    EdgeFillet {
        id: String,
        target_edges: Vec<SemanticTopoId>,
        radius_um: DimRef,
    },
    #[serde(rename_all = "camelCase")]
    RetainingFlange {
        id: String,
        target_face: SemanticTopoId,
        lip_width_um: DimRef,
        thickness_um: DimRef,
    },
    #[serde(rename_all = "camelCase")]
    OrientOnPlate {
        id: String,
        #[serde(rename = "quatXYZW")]
        quat_xyzw: [f64; 4],
    },
    #[serde(rename_all = "camelCase")]
    HelicalThread {
        id: String,
        standard: ThreadStandard,
        is_internal: bool,
        major_dia_um: DimRef,
        pitch_um: Microns,
        length_um: DimRef,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default = "default_thread_clearance_um")]
        clearance_um: Microns,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wall_thickness_um: Option<Microns>,
        #[serde(default = "default_true")]
        chamfer_lead: bool,
    },
    #[serde(rename_all = "camelCase")]
    PrintInPlaceHinge {
        id: String,
        length_um: DimRef,
        outer_dia_um: DimRef,
        leaf_width_um: DimRef,
        leaf_thickness_um: DimRef,
        #[serde(default = "default_hinge_clearance_um")]
        clearance_um: Microns,
        #[serde(default = "default_hinge_knuckles")]
        knuckles: u8,
        #[serde(default)]
        offset_um: [Microns; 3],
    },
    #[serde(rename_all = "camelCase")]
    RevolveProfile {
        id: String,
        profile_um: Vec<[Microns; 2]>,
        #[serde(default = "default_revolve_segments")]
        segments: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wall_thickness_um: Option<Microns>,
        #[serde(default)]
        closed: bool,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default)]
        boolean: ExtrudeBoolean,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_angle_mdeg: Option<Millidegrees>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span_angle_mdeg: Option<Millidegrees>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flute_count: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flute_amp_um: Option<Microns>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        portal_cut: Option<crate::RevolvePortalCut>,
    },
    #[serde(rename_all = "camelCase")]
    LoftSections {
        id: String,
        sections: Vec<LoftSection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wall_thickness_um: Option<Microns>,
        #[serde(default = "default_loft_segments")]
        segments: u16,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default)]
        boolean: ExtrudeBoolean,
    },
    #[serde(rename_all = "camelCase")]
    SweepPath {
        id: String,
        path_um: Vec<[Microns; 3]>,
        #[serde(default)]
        profile_kind: LoftSectionShape,
        width_um: DimRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inner_width_um: Option<DimRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_um: Option<DimRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_radius_um: Option<DimRef>,
        #[serde(default = "default_sweep_subdivisions")]
        smooth_subdivisions: u8,
        #[serde(default = "default_sweep_segments")]
        segments: u16,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default)]
        boolean: ExtrudeBoolean,
    },
    /// Terminal operation used by the document splitter for arbitrary geometry.
    #[serde(rename_all = "camelCase")]
    DovetailHalf {
        id: String,
        positive_side: bool,
        max_bed_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    HexLattice {
        id: String,
        w_um: DimRef,
        d_um: DimRef,
        h_um: DimRef,
        cell_radius_um: DimRef,
        strut_width_um: DimRef,
        border_width_um: DimRef,
        #[serde(default)]
        corner_radius_um: Option<DimRef>,
        role: FeatureRole,
        offset_um: [DimRef; 3],
        boolean: BooleanOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_plane_tilt_mdeg: Option<[Millidegrees; 2]>,
    },
    #[serde(rename_all = "camelCase")]
    LinearPattern {
        id: String,
        count_x: u16,
        count_y: u16,
        pitch_x_um: DimRef,
        pitch_y_um: DimRef,
        item_shape: PolarItemShape,
        item_width_um: DimRef,
        item_depth_um: DimRef,
        item_height_um: DimRef,
        #[serde(default)]
        corner_radius_um: Option<DimRef>,
        role: FeatureRole,
        offset_um: [DimRef; 3],
        boolean: BooleanOp,
    },
    #[serde(rename_all = "camelCase")]
    PolarPattern {
        id: String,
        count: u16,
        radius_um: DimRef,
        #[serde(default)]
        start_angle_mdeg: Millidegrees,
        #[serde(default = "default_span_angle_mdeg")]
        span_angle_mdeg: Millidegrees,
        #[serde(default)]
        item_shape: PolarItemShape,
        item_width_um: DimRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_depth_um: Option<DimRef>,
        item_height_um: DimRef,
        #[serde(default = "default_true")]
        rotate_items: bool,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default)]
        boolean: ExtrudeBoolean,
    },
    #[serde(rename_all = "camelCase")]
    GussetRib {
        id: String,
        face_a: SemanticTopoId,
        face_b: SemanticTopoId,
        thickness_um: DimRef,
        span_um: DimRef,
        height_um: DimRef,
        #[serde(default)]
        setback_um: Microns,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root_fillet_um: Option<DimRef>,
        #[serde(default)]
        profile: GussetProfile,
        role: LoadRole,
        #[serde(default)]
        offset_um: [Microns; 3],
        #[serde(default)]
        yaw_mdeg: Millidegrees,
    },
}

fn default_hinge_clearance_um() -> Microns {
    350
}

fn default_hinge_knuckles() -> u8 {
    3
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssemblyBody {
    pub id: String,
    pub name: String,
    pub features: Vec<FeatureOp>,
    #[serde(default)]
    pub orient_top_down: bool,
    #[serde(default)]
    pub offset_xy_um: [Microns; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ams_zones: Vec<AmsColorZone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignDoc {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<AssemblyBody>,
    #[serde(default)]
    pub zero_prime_tower: bool,
    pub schema_version: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub printer_profile: PrinterProfile,
    pub params: BTreeMap<String, ParamDef>,
    pub matings: BTreeMap<String, MatingSpec>,
    pub features: Vec<FeatureOp>,
    pub wall_loops: u8,
    pub infill_pct: u8,
    #[serde(default)]
    pub test_fit_exported: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ams_zones: Vec<AmsColorZone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub insert_pauses: Vec<HardwareInsertPause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_scar_support: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub load_cases: Vec<LoadCaseSpec>,
}
