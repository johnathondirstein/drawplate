use crate::{FilamentKind, Microns};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NozzleMaterial {
    #[default]
    StainlessSteel,
    HardenedSteel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EnclosureState {
    #[default]
    OpenTop,
    TopCoverInstalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationMethod {
    #[default]
    Uncalibrated,
    CaliperRing,
    FitComb,
    QuadHeadVernier,
    /// Hole offset nudged by post-print "How did it fit?" votes (not a measurement).
    PrintFeedback,
}

fn default_slot_loaded() -> bool {
    true
}

fn default_nozzle_um() -> Microns {
    400
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolheadSlot {
    pub index: u8,
    #[serde(default = "default_slot_loaded")]
    pub loaded: bool,
    pub filament: FilamentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filament_settings_id: Option<String>,
    #[serde(default)]
    pub color_hex: String,
    #[serde(default = "default_nozzle_um")]
    pub nozzle_diameter_um: Microns,
    #[serde(default)]
    pub nozzle_material: NozzleMaterial,
    #[serde(default)]
    pub max_volumetric_flow_mm3_s: f64,
    #[serde(default)]
    pub xy_shrinkage_ppm: i64,
    #[serde(default)]
    pub hole_offset_um: Microns,
    #[serde(default)]
    pub inter_tool_offset_um: [Microns; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_grams: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterProfile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub bed_um: [Microns; 3],
    pub nozzle_um: Microns,
    pub layer_height_um: Microns,
    pub clearance_offset_um: Microns,
    pub filament: FilamentKind,
    #[serde(default)]
    pub xy_shrinkage_ppm: i64,
    #[serde(default)]
    pub hole_offset_um: Microns,
    #[serde(default)]
    pub calibration_method: CalibrationMethod,
    #[serde(default)]
    pub calibration_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolheads: Option<[ToolheadSlot; 4]>,
    #[serde(default)]
    pub enclosure: EnclosureState,
    #[serde(default)]
    pub active_filtration: bool,
}

impl ToolheadSlot {
    pub fn with_inter_tool_offset_um(mut self, offset_um: [Microns; 3]) -> Self {
        self.inter_tool_offset_um = offset_um;
        self
    }
}

impl PrinterProfile {
    pub fn default_u1_toolheads(
        primary: FilamentKind,
        nozzle_um: Microns,
        xy_shrinkage_ppm: i64,
        hole_offset_um: Microns,
    ) -> [ToolheadSlot; 4] {
        let support_mat = if primary == FilamentKind::PETG || primary == FilamentKind::PETGCF {
            FilamentKind::PLA
        } else if primary.requires_enclosure() {
            FilamentKind::PVA
        } else {
            FilamentKind::PETG
        };
        let t0_nozzle = if primary.is_abrasive() {
            NozzleMaterial::HardenedSteel
        } else {
            NozzleMaterial::StainlessSteel
        };
        let slot =
            |idx: u8, mat: FilamentKind, hex: &str, nm: NozzleMaterial, sh: i64, ho: Microns| {
                ToolheadSlot {
                    index: idx,
                    loaded: true,
                    filament: mat,
                    filament_settings_id: None,
                    color_hex: hex.to_owned(),
                    nozzle_diameter_um: nozzle_um.max(200),
                    nozzle_material: nm,
                    max_volumetric_flow_mm3_s: mat.max_safe_flow_mm3_s(nozzle_um),
                    xy_shrinkage_ppm: sh,
                    hole_offset_um: ho,
                    inter_tool_offset_um: [0, 0, 0],
                    remaining_grams: Some(750),
                }
            };
        [
            slot(
                0,
                primary,
                "#181A1F",
                t0_nozzle,
                xy_shrinkage_ppm,
                hole_offset_um,
            ),
            slot(
                1,
                primary,
                "#E5E2DC",
                t0_nozzle,
                xy_shrinkage_ppm,
                hole_offset_um,
            ),
            slot(
                2,
                FilamentKind::TPU,
                "#1F2328",
                NozzleMaterial::StainlessSteel,
                0,
                0,
            ),
            slot(
                3,
                support_mat,
                "#5F7D6E",
                NozzleMaterial::StainlessSteel,
                0,
                0,
            ),
        ]
    }

    pub fn effective_toolheads(&self) -> [ToolheadSlot; 4] {
        if let Some(ref th) = self.toolheads {
            let mut copy = th.clone();
            for (idx, s) in copy.iter_mut().enumerate() {
                s.index = idx as u8;
                if s.nozzle_diameter_um <= 0 {
                    s.nozzle_diameter_um = self.nozzle_um.max(200);
                }
                if s.max_volumetric_flow_mm3_s <= 0.0 || !s.max_volumetric_flow_mm3_s.is_finite() {
                    s.max_volumetric_flow_mm3_s =
                        s.filament.max_safe_flow_mm3_s(s.nozzle_diameter_um);
                }
            }
            copy
        } else {
            Self::default_u1_toolheads(
                self.filament,
                self.nozzle_um,
                self.xy_shrinkage_ppm,
                self.hole_offset_um,
            )
        }
    }

    pub fn has_top_cover(&self) -> bool {
        self.enclosure == EnclosureState::TopCoverInstalled
    }

    pub fn apply_inter_tool_offsets_um(&mut self, offsets_um: [[Microns; 3]; 4]) {
        let mut heads = self.effective_toolheads();
        for (idx, slot) in heads.iter_mut().enumerate() {
            slot.inter_tool_offset_um = offsets_um[idx];
        }
        self.toolheads = Some(heads);
    }

    pub fn snapmaker_u1() -> Self {
        Self {
            id: "snapmaker_u1".to_owned(),
            name: "Snapmaker U1".to_owned(),
            bed_um: [270_000, 270_000, 270_000],
            nozzle_um: 400,
            layer_height_um: 200,
            clearance_offset_um: 0,
            filament: FilamentKind::PLA,
            xy_shrinkage_ppm: 0,
            hole_offset_um: 0,
            calibration_method: CalibrationMethod::Uncalibrated,
            calibration_count: 0,
            toolheads: None,
            enclosure: EnclosureState::OpenTop,
            active_filtration: false,
        }
    }
}
