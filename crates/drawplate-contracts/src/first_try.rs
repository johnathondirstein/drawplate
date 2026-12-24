#![forbid(unsafe_code)]
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum FirstTryStyle {
    DeskDock,
    WallMount,
    DrawerTray,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum GripFit {
    EasySlide,
    Snug,
    Firm,
}
impl GripFit {
    pub fn rib_mm(self) -> f64 {
        match self {
            Self::EasySlide => 0.8,
            Self::Snug => 1.,
            Self::Firm => 1.2,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum FitEvidence {
    TestRing,
    Calipers,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstTrySpec {
    pub size_um: [i64; 3],
    pub corner_um: [i64; 4],
    pub style: FirstTryStyle,
    pub grip: GripFit,
    pub include_peel_test_tab: bool,
    pub test_ring: bool,
    #[serde(default)]
    pub inserts_only: bool,
    pub evidence: Option<FitEvidence>,
    pub rigid_head: u8,
    pub flex_head: u8,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraViewProjection {
    pub width_px: usize,
    pub height_px: usize,
    pub projection_3x4: [[f64; 4]; 3],
    pub silhouette_mask: Vec<u8>,
}
