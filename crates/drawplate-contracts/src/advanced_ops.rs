#![forbid(unsafe_code)]

//! Core document dimension/parameter types and advanced parametric CAD op definitions
//! (`RevolveProfile`, `LoftSections`, `SweepPath`, `PolarPattern`).

use crate::{DimensionSource, FitPresetKind, Microns, Millidegrees};
use serde::{Deserialize, Serialize};

/// Dimension value: either an integer `Microns` literal or a parameter ID string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DimRef {
    Um(Microns),
    Param(String),
}

impl From<Microns> for DimRef {
    fn from(v: Microns) -> Self {
        Self::Um(v)
    }
}

impl From<&str> for DimRef {
    fn from(s: &str) -> Self {
        Self::Param(s.to_owned())
    }
}

/// Bore depth: `'through'`, integer `Microns`, or a parameter ID string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoreDepth {
    Through,
    Um(Microns),
    Param(String),
}

impl Serialize for BoreDepth {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Through => serializer.serialize_str("through"),
            Self::Um(v) => serializer.serialize_i64(*v),
            Self::Param(id) => serializer.serialize_str(id),
        }
    }
}

impl<'de> Deserialize<'de> for BoreDepth {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Num(i64),
            Str(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Num(v) => Ok(Self::Um(v)),
            Raw::Str(s) if s == "through" => Ok(Self::Through),
            Raw::Str(s) => Ok(Self::Param(s)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExtrudeBoolean {
    New,
    #[default]
    Union,
    Cut,
    Intersect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SketchPlane {
    #[default]
    Xy,
    Xz,
    Yz,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamDef {
    pub id: String,
    pub label: String,
    pub value_um: Microns,
    pub min_um: Microns,
    pub max_um: Microns,
    pub source: DimensionSource,
    pub locked_by_user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatingSpec {
    pub kind: FitPresetKind,
    pub nominal_clearance_um: Microns,
    pub target_feature_id: String,
    pub requires_retention_stop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_fit_slice_plane_z_um: Option<[Microns; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LoftSectionShape {
    #[default]
    Circle,
    Rect,
    RoundedRect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoftSection {
    pub z_um: Microns,
    #[serde(default)]
    pub shape: LoftSectionShape,
    pub w_um: DimRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d_um: Option<DimRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius_um: Option<DimRef>,
    #[serde(default)]
    pub offset_xy_um: [Microns; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PolarItemShape {
    #[default]
    Cyl,
    Box,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevolvePortalCut {
    pub center_angle_mdeg: Millidegrees,
    pub width_um: Microns,
    pub z_min_um: Microns,
    pub z_max_um: Microns,
    #[serde(default = "default_portal_arch")]
    pub arch_top: bool,
}

fn default_portal_arch() -> bool {
    true
}

pub(crate) fn default_revolve_segments() -> u16 {
    48
}

pub(crate) fn default_loft_segments() -> u16 {
    64
}

pub(crate) fn default_sweep_segments() -> u16 {
    24
}

pub(crate) fn default_sweep_subdivisions() -> u8 {
    4
}

pub(crate) fn default_span_angle_mdeg() -> Millidegrees {
    360_000
}
