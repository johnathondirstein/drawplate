#![forbid(unsafe_code)]

//! Canonical integer-micron contracts, topological IDs, DFAM reports, and daemon protocol.
//! 1 mm = 1_000 Microns (`i64`); 1 deg = 1_000 Millidegrees (`i32`).

pub mod first_try;
pub use first_try::*;
pub mod advanced_ops;
pub mod dfam;
pub mod doc;
pub mod protocol;
pub mod u1_hardware;

pub use advanced_ops::*;
pub use dfam::*;
pub use doc::*;
pub use protocol::*;
pub use u1_hardware::*;

use serde::{Deserialize, Serialize};

/// Canonical integer length unit: 1 mm = 1_000 µm.
pub type Microns = i64;

/// Canonical integer angle unit: 1.000° = 1_000 mdeg.
pub type Millidegrees = i32;

/// Constructive topological provenance identifier (`face:<op>:<slot>` or `edge:<op>:<slot>`).
pub type SemanticTopoId = String;

pub fn face_topo_id(feature_id: &str, slot: &str) -> SemanticTopoId {
    format!("face:{feature_id}:{slot}")
}

pub fn edge_topo_id(feature_id: &str, slot: &str) -> SemanticTopoId {
    format!("edge:{feature_id}:{slot}")
}

pub fn is_valid_topo_id(id: &str) -> bool {
    let mut parts = id.split(':');
    let (Some(prefix), Some(feat), Some(slot)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if parts.next().is_some() || feat.is_empty() || slot.is_empty() {
        return false;
    }
    match prefix {
        "face" => {
            matches!(slot, "top" | "bottom" | "inner_cyl" | "outer_cyl")
                || slot.starts_with("side_")
                || slot.starts_with("blend_")
        }
        "edge" => matches!(slot, "top_loop" | "bottom_loop") || slot.starts_with("side_"),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimensionSource {
    ExplicitInput,
    CaliperVerified,
    FitPreset,
    PhotoEstimate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitPresetKind {
    PressFit,
    SnugSlide,
    LooseHinge,
    CustomUm,
}

impl FitPresetKind {
    pub const fn nominal_clearance_um(self) -> Microns {
        match self {
            Self::PressFit => 80,
            Self::SnugSlide => 180,
            Self::LooseHinge => 350,
            Self::CustomUm => 180,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadRole {
    Cosmetic,
    EnclosureWall,
    DropInPlug,
    ShaftPin,
    SnapHook,
    CantileverClip,
    HardwareBoss,
    FastenerBore,
    CantileverArm,
    Shelf,
    Hook,
}

impl LoadRole {
    pub const fn is_active_mechanical_load(self) -> bool {
        matches!(
            self,
            Self::ShaftPin
                | Self::SnapHook
                | Self::CantileverClip
                | Self::HardwareBoss
                | Self::FastenerBore
                | Self::CantileverArm
                | Self::Shelf
                | Self::Hook
        )
    }

    pub const fn is_mating_role(self) -> bool {
        matches!(
            self,
            Self::DropInPlug
                | Self::ShaftPin
                | Self::SnapHook
                | Self::HardwareBoss
                | Self::FastenerBore
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FilamentKind {
    PLA,
    PETG,
    TPU,
    ABS,
    ASA,
    PVA,
    PA,
    PC,
    PEBA,
    #[serde(rename = "PETG_CF", alias = "PETG-CF", alias = "PETGCF")]
    PETGCF,
}

impl FilamentKind {
    /// Canonical slicer/UI label (`PETG-CF` rather than Rust debug `PETGCF`).
    pub const fn slicer_label(self) -> &'static str {
        match self {
            Self::PLA => "PLA",
            Self::PETG => "PETG",
            Self::TPU => "TPU",
            Self::ABS => "ABS",
            Self::ASA => "ASA",
            Self::PVA => "PVA",
            Self::PA => "PA",
            Self::PC => "PC",
            Self::PEBA => "PEBA",
            Self::PETGCF => "PETG-CF",
        }
    }

    pub const fn density_g_cm3(self) -> f64 {
        match self {
            Self::PLA => 1.24,
            Self::PETG => 1.27,
            Self::TPU => 1.21,
            Self::ABS => 1.04,
            Self::ASA => 1.07,
            Self::PVA => 1.23,
            Self::PA => 1.14,
            Self::PC => 1.20,
            Self::PEBA => 1.01,
            Self::PETGCF => 1.29,
        }
    }

    pub const fn is_abrasive(self) -> bool {
        matches!(self, Self::PETGCF)
    }

    pub const fn requires_enclosure(self) -> bool {
        matches!(self, Self::ABS | Self::ASA | Self::PA | Self::PC)
    }

    pub const fn is_elastomer(self) -> bool {
        matches!(self, Self::TPU | Self::PEBA)
    }

    pub const fn is_soluble(self) -> bool {
        matches!(self, Self::PVA)
    }

    pub const fn bed_adhesion_floor_c(self) -> u16 {
        match self {
            Self::TPU | Self::PEBA => 40,
            Self::PLA | Self::PVA => 50,
            Self::PETG | Self::PETGCF => 70,
            Self::PA => 80,
            Self::ABS | Self::ASA => 90,
            Self::PC => 95,
        }
    }

    pub const fn bed_target_c(self) -> u16 {
        match self {
            Self::PLA | Self::PVA => 60,
            Self::TPU | Self::PEBA => 50,
            Self::PETG | Self::PETGCF => 75,
            Self::ABS | Self::ASA | Self::PA => 95,
            Self::PC => 100,
        }
    }

    pub const fn bed_softening_ceiling_c(self) -> u16 {
        match self {
            Self::PLA => 65,
            // Snapmaker's U1 PVA preset heats the plate to 70 C, its PEBA 90A preset to 100 C.
            Self::PVA => 70,
            Self::TPU => 65,
            Self::PEBA => 100,
            Self::PETG => 85,
            Self::PETGCF => 85,
            Self::ABS | Self::ASA | Self::PA => 105,
            Self::PC => 110,
        }
    }

    /// Textured PEI Layer-1 bed-temperature window `[min_adhesion_c, max_softening_c]`.
    pub const fn bed_window_c(self) -> (u16, u16) {
        (self.bed_adhesion_floor_c(), self.bed_softening_ceiling_c())
    }

    /// Qualified extrusion range. Standby targets may be below the lower bound.
    pub const fn nozzle_range_c(self) -> (u16, u16) {
        match self {
            Self::PLA => (185, 245),
            Self::PETG => (220, 270),
            Self::PETGCF | Self::ABS => (230, 280),
            Self::TPU => (200, 255),
            Self::PEBA => (210, 265),
            Self::ASA => (235, 285),
            Self::PA => (240, 300),
            Self::PC => (255, 300),
            // Snapmaker's U1 PVA preset prints at 240 C on the 0.4 nozzle.
            Self::PVA => (180, 240),
        }
    }

    pub const fn nozzle_nominal_c(self) -> u16 {
        match self {
            Self::PVA => 205,
            Self::PLA => 215,
            Self::TPU => 228,
            Self::PEBA => 235,
            Self::PETG => 245,
            Self::PETGCF => 255,
            Self::ABS | Self::ASA => 260,
            Self::PA => 275,
            Self::PC => 285,
        }
    }

    pub const fn standby_drop_delta_c(self) -> i16 {
        match self {
            Self::PVA => -65,
            Self::TPU | Self::PEBA | Self::PA => -55,
            Self::PLA | Self::PETG | Self::PETGCF => -45,
            Self::ABS | Self::ASA | Self::PC => -40,
        }
    }

    /// Single authoritative Snapmaker U1 volumetric flow ceiling (`mm³/s`) shared
    /// identically by the `.3mf` converter and the G-code preflight verifier.
    pub fn max_safe_flow_mm3_s(self, nozzle_um: Microns) -> f64 {
        let is_06 = nozzle_um >= 550;
        let base_04 = match self {
            Self::PLA => 15.0,
            Self::ABS | Self::ASA => 13.0,
            Self::PETG | Self::PETGCF => 12.0,
            Self::PA | Self::PC => 11.0,
            Self::PVA => 7.0,
            Self::PEBA => 4.5,
            Self::TPU => 3.5,
        };
        let base_06 = match self {
            Self::PLA => 18.0,
            Self::ABS | Self::ASA => 15.0,
            Self::PETG | Self::PETGCF => 14.0,
            Self::PA | Self::PC => 13.0,
            Self::PVA => 8.0,
            Self::PEBA => 5.5,
            Self::TPU => 4.2,
        };
        if is_06 { base_06 } else { base_04 }
    }

    /// Returns `true` when `name` explicitly identifies a high-flow TPU preset
    /// (such as Snapmaker's stock `Snapmaker TPU 95A HF @Snapmaker U1` profile,
    /// which specifies 9 mm³/s on 0.4 mm nozzles and 12 mm³/s on 0.6 mm nozzles).
    ///
    /// The whole name must match. `my TPU HF tune` is not a published preset and gets no higher cap.
    pub fn is_high_flow_tpu_preset(name: &str) -> bool {
        let id = name.to_ascii_uppercase().replace([' ', '-', '_'], "");
        let base = id.split('@').next().unwrap_or(&id);
        let bare = base
            .strip_prefix("SNAPMAKER")
            .or_else(|| base.strip_prefix("GENERIC"))
            .unwrap_or(base);
        matches!(bare, "TPU95AHF" | "TPUHF" | "HIGHFLOWTPU")
    }

    /// Official Snapmaker Orca 2.4.3 `@U1` (and explicit Generic TPU) flow ceiling (`mm³/s`)
    /// when a slicer header names a verified preset, or `None` for generic/unlisted profiles.
    pub fn named_preset_flow_limit(self, name: &str, nozzle_um: Microns) -> Option<f64> {
        let is_06 = nozzle_um >= 550;
        let id = name.to_ascii_uppercase().replace([' ', '-', '_'], "");
        let base = id.split('@').next().unwrap_or(&id);
        match self {
            Self::TPU => {
                if base == "GENERICTPU95AHF" {
                    Some(10.5)
                } else if base.starts_with("GENERICTPU")
                    || ["TPU90A", "TPU85A", "TPU80A"]
                        .iter()
                        .any(|soft| base.contains(soft))
                {
                    // Loose matches are safe here because this is the lowest published TPU cap.
                    // Grades softer than 95A buckle sooner, whoever makes them.
                    Some(3.2)
                } else if Self::is_high_flow_tpu_preset(name) {
                    Some(if is_06 { 12.0 } else { 9.0 })
                } else if base == "SNAPMAKERTPU" {
                    Some(10.5)
                } else {
                    None
                }
            }
            Self::PLA => match base {
                "SNAPMAKERPLAMATTE" => Some(if is_06 { 20.0 } else { 22.0 }),
                "SNAPMAKERPLASNAPSPEED" | "SNAPMAKERPLAMARBLE" => Some(20.0),
                "SNAPMAKERPLAGRADIENT" => Some(if is_06 { 20.0 } else { 18.0 }),
                "SNAPMAKERPLARAINBOW" => Some(if is_06 { 22.0 } else { 16.0 }),
                "SNAPMAKERPLASTARLIGHT" => Some(if is_06 { 22.0 } else { 18.0 }),
                "PLASTARLIGHT" | "GENERICPLASTARLIGHT" => Some(18.0),
                "SNAPMAKERPLAAERO" | "PLAAERO" | "GENERICPLAAERO" => Some(6.0),
                "SNAPMAKERPLAGLOW" => Some(if is_06 { 18.0 } else { 16.0 }),
                "SNAPMAKERPLAWOOD" => Some(18.0),
                "SNAPMAKERPLACF" => Some(if is_06 { 18.0 } else { 15.0 }),
                "SNAPMAKERPLASILK" => Some(10.0),
                "SNAPMAKERPLATRANSLUCENT" | "SNAPMAKERSUPPORTFORPLA" => Some(12.0),
                "SNAPMAKERPLABASIC" | "SNAPMAKERPLAFULLSPECTRUM" => Some(15.0),
                _ => None,
            },
            Self::PETG => match base {
                "SNAPMAKERPETGHF" => Some(20.0),
                "SNAPMAKERPETGTRANSLUCENT" => Some(if is_06 { 16.0 } else { 10.0 }),
                "SNAPMAKERPETG" => Some(12.0),
                _ => None,
            },
            Self::PETGCF => match base {
                "SNAPMAKERPETGCF" => Some(if is_06 { 14.0 } else { 12.0 }),
                _ => None,
            },
            Self::ABS => (base == "SNAPMAKERABS").then_some(if is_06 { 18.0 } else { 15.0 }),
            Self::ASA => (base == "SNAPMAKERASA").then_some(if is_06 { 18.0 } else { 15.0 }),
            Self::PA => match base
                .strip_prefix("SNAPMAKER")
                .or_else(|| base.strip_prefix("GENERIC"))
                .unwrap_or(base)
            {
                "PACF" | "PA6CF" | "PAGF" => Some(8.0),
                "NYLON" if base == "SNAPMAKERNYLON" => Some(12.0),
                _ => None,
            },
            Self::PVA => (base == "SNAPMAKERPVA").then_some(if is_06 { 6.0 } else { 5.0 }),
            Self::PEBA => (base == "SNAPMAKERPEBA90A").then_some(if is_06 { 15.0 } else { 5.0 }),
            Self::PC => None,
        }
    }

    /// True when `name` is the only U1 filament preset Snapmaker publishes under its own name for
    /// this material (checked against the profiles of Snapmaker Orca, where "Generic" presets also
    /// exist). PLA, PETG and TPU have several grades.
    pub fn is_sole_stock_preset(self, name: &str) -> bool {
        let id = name.to_ascii_uppercase().replace([' ', '-', '_'], "");
        let base = id.split('@').next().unwrap_or(&id);
        match self {
            Self::PEBA => base == "SNAPMAKERPEBA90A",
            Self::PETGCF => base == "SNAPMAKERPETGCF",
            Self::ABS => base == "SNAPMAKERABS",
            Self::ASA => base == "SNAPMAKERASA",
            Self::PVA => base == "SNAPMAKERPVA",
            _ => false,
        }
    }

    /// Preset-specific flow ceiling (`mm³/s`) for named slicer filament profiles.
    pub fn preset_flow_limit(self, name: &str, nozzle_um: Microns) -> f64 {
        self.named_preset_flow_limit(name, nozzle_um)
            .unwrap_or_else(|| self.max_safe_flow_mm3_s(nozzle_um))
    }

    /// Published Snapmaker Orca `; CP TOOLCHANGE UNLOAD` tip-shaping ramming ceiling (`mm³/s`).
    /// Applies ONLY inside brief prime-tower unload blocks (`<= 25 mm³`); normal printing and
    /// prime-tower priming moves still obey `qualified_flow_mm3_s`.
    pub fn max_ramming_flow_mm3_s(self, qualified_flow_mm3_s: f64) -> f64 {
        if self.is_elastomer() {
            if qualified_flow_mm3_s >= 8.0 {
                qualified_flow_mm3_s.max(15.0)
            } else {
                qualified_flow_mm3_s.max(5.0)
            }
        } else {
            qualified_flow_mm3_s.max(45.0)
        }
    }

    pub const fn chemical_bond_mpa(self, other: Self) -> f64 {
        use FilamentKind::*;
        match (self, other) {
            (a, b) if a as u8 == b as u8 => 32.0,
            (PETG, PETGCF) | (PETGCF, PETG) => 26.0,
            (ABS, ASA) | (ASA, ABS) => 24.0,
            (TPU, PEBA) | (PEBA, TPU) => 18.0,
            (ASA, PC) | (PC, ASA) | (ABS, PC) | (PC, ABS) => 19.0,
            (TPU, PLA) | (PLA, TPU) => 1.4,
            (TPU, PETG) | (PETG, TPU) | (TPU, PETGCF) | (PETGCF, TPU) => 2.1,
            (PLA, PETG) | (PETG, PLA) | (PLA, PETGCF) | (PETGCF, PLA) => 0.6,
            (PVA, _) | (_, PVA) => 1.1,
            _ => 1.5,
        }
    }

    pub fn requires_mechanical_interlock(self, other: Self) -> bool {
        self.chemical_bond_mpa(other) < 6.0
    }

    pub const fn is_zero_scar_support_for(self, structural: Self) -> bool {
        use FilamentKind::*;
        matches!(
            (self, structural),
            (PVA, PLA | PETG | PETGCF | PA | TPU | PEBA) | (PETG, PLA) | (PLA, PETG | PETGCF)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwareStandard {
    #[serde(rename = "M2.5")]
    M2_5,
    M3,
    M4,
}

impl HardwareStandard {
    pub const fn min_radial_wall_um(self) -> Microns {
        match self {
            Self::M2_5 => 1_400,
            Self::M3 => 1_650,
            Self::M4 => 2_000,
        }
    }

    pub const fn nominal_insert_bore_um(self) -> Microns {
        match self {
            Self::M2_5 => 3_400,
            Self::M3 => 4_100,
            Self::M4 => 5_600,
        }
    }

    pub const fn nominal_boss_od_um(self) -> Microns {
        match self {
            Self::M2_5 => 6_400,
            Self::M3 => 7_600,
            Self::M4 => 9_800,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStandard {
    IsoMetric,
    #[serde(rename = "tripod_1_4_20")]
    Tripod1420,
    ContainerCap,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmsColorZone {
    pub extruder: u8,
    pub label: String,
    #[serde(default)]
    pub color_hex: String,
    #[serde(default)]
    pub feature_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_range_um: Option<[Microns; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareSource {
    Nominal,
    CaliperVerified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDimensions {
    pub source: HardwareSource,
    pub outer_diameter_um: Microns,
    pub inner_diameter_um: Microns,
    pub thickness_um: Microns,
    pub radial_clearance_um: Microns,
    pub floor_z_um: Microns,
    pub roof_z_um: Microns,
    pub layer_height_um: Microns,
}

fn default_pause_gcode() -> String {
    "PAUSE".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareInsertPause {
    pub id: String,
    pub insert_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<HardwareDimensions>,
    pub pause_z_um: Microns,
    #[serde(default = "default_pause_gcode")]
    pub gcode: String,
    #[serde(default)]
    pub note: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topo_ids_and_polymer_adhesion_matrix_validate_cleanly() {
        assert!(is_valid_topo_id(&face_topo_id("plug", "top")));
        assert!(is_valid_topo_id(&face_topo_id("bore1", "inner_cyl")));
        assert!(is_valid_topo_id(&face_topo_id("fillet1", "blend_0")));
        assert!(is_valid_topo_id(&edge_topo_id("box1", "bottom_loop")));
        assert!(!is_valid_topo_id("vertex:box1:0"));
        assert!(!is_valid_topo_id("face::top"));
        assert!(FilamentKind::PLA.requires_mechanical_interlock(FilamentKind::TPU));
        assert!(!FilamentKind::PETG.requires_mechanical_interlock(FilamentKind::PETGCF));
        assert!(FilamentKind::PETG.is_zero_scar_support_for(FilamentKind::PLA));
        assert!(FilamentKind::PETGCF.is_abrasive());
    }

    // ACC2, ACC3, ACC4: a filament Snapmaker ships a U1 preset for is judged by limits at least
    // as open as that stock preset (Snapmaker Orca U1 filament presets).

    #[test]
    fn stock_peba_90a_values_are_within_the_limits() {
        // "Snapmaker PEBA 90A @U1 0.4/0.6 nozzle": bed 100, nozzle 235/240, flow 5/15.
        let peba = FilamentKind::PEBA;
        assert!(peba.bed_softening_ceiling_c() >= 100);
        assert!(
            peba.bed_softening_ceiling_c() < 110,
            "a bed above the U1's 100 C stays a failure"
        );
        for (name, nozzle_um, cap) in [
            ("Snapmaker PEBA 90A @U1 0.4 nozzle", 400, 5.0),
            ("Snapmaker PEBA 90A @U1 0.6 nozzle", 600, 15.0),
        ] {
            assert_eq!(peba.preset_flow_limit(name, nozzle_um), cap, "{name}");
        }
        // A PEBA that is not Snapmaker's preset keeps the old caps.
        for (nozzle_um, cap) in [(400, 4.5), (600, 5.5)] {
            assert_eq!(peba.preset_flow_limit("PEBA", nozzle_um), cap);
            assert_eq!(peba.preset_flow_limit("Other PEBA 90A", nozzle_um), cap);
        }
        // The soft TPU bed limit does not move with PEBA.
        assert_eq!(FilamentKind::TPU.bed_softening_ceiling_c(), 65);
    }

    #[test]
    fn stock_pva_values_are_within_the_limits() {
        // "Snapmaker PVA @U1 0.4/0.6 nozzle": nozzle 240/230, bed 70, flow 5/6.
        let pva = FilamentKind::PVA;
        let (low, high) = pva.nozzle_range_c();
        assert!(low <= 230 && high >= 240);
        assert!(high < 260, "260 C is still too hot for PVA");
        assert!(pva.bed_softening_ceiling_c() >= 70);
        assert!(
            pva.bed_softening_ceiling_c() < 90,
            "a 90 C bed is still too hot for PVA"
        );
        for (name, nozzle_um, cap) in [
            ("Snapmaker PVA @U1 0.4 nozzle", 400, 5.0),
            ("Snapmaker PVA @U1 0.6 nozzle", 600, 6.0),
        ] {
            assert_eq!(pva.preset_flow_limit(name, nozzle_um), cap, "{name}");
        }
    }

    #[test]
    fn stock_pla_starlight_flow_matches_each_nozzle_preset() {
        // "Snapmaker PLA Starlight @U1 0.4/0.6 nozzle": flow 18/22.
        let pla = FilamentKind::PLA;
        assert_eq!(
            pla.preset_flow_limit("Snapmaker PLA Starlight @U1 0.4 nozzle", 400),
            18.0
        );
        assert_eq!(
            pla.preset_flow_limit("Snapmaker PLA Starlight @U1 0.6 nozzle", 600),
            22.0
        );
        assert_eq!(pla.preset_flow_limit("Generic PLA Starlight", 600), 18.0);
    }

    /// Carbon #9: soft TPU must not fall back to the 95A cap (3.5 and 4.2 mm³/s).
    #[test]
    fn soft_tpu_grades_get_the_lowest_flow_cap() {
        for name in [
            "TPU 90A",
            "TPU 85A",
            "TPU 80A",
            "tpu-85a",
            "TPU85A",
            "Snapmaker TPU 90A @Snapmaker U1",
            "eSUN TPU 85A",
        ] {
            for nozzle_um in [400, 600] {
                assert_eq!(
                    FilamentKind::TPU.preset_flow_limit(name, nozzle_um),
                    3.2,
                    "{name}"
                );
            }
        }
        for (name, cap) in [
            ("TPU 95A", 4.2),
            ("TPU", 4.2),
            ("TPU 95A HF", 12.0),
            ("Generic TPU 95A HF", 10.5),
        ] {
            assert_eq!(
                FilamentKind::TPU.preset_flow_limit(name, 600),
                cap,
                "{name}"
            );
        }
    }
}

/// Deposited volume per `;TYPE:` feature for one physical head (1-based).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HeadFeatureExtrusion {
    pub head: u8,
    pub model_mm3: f64,
    pub support_body_mm3: f64,
    pub support_interface_mm3: f64,
    pub prime_tower_mm3: f64,
    pub other_mm3: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SupportInterfaceProof {
    pub interface_heads: Vec<u8>,
    pub isolated_release_heads: Vec<u8>,
    pub contaminated_release_heads: Vec<u8>,
    pub total_support_interface_mm3: f64,
    pub prime_tower_mm3: f64,
}

/// One projected crossing of two labelled extrusion centre lines. It locates
/// a place to inspect in Preview and says nothing about full surface coverage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SupportCrossing {
    pub support_head: u8,
    pub support_layer: usize,
    pub support_line: usize,
    pub support_z_mm: f64,
    pub model_head: u8,
    pub model_layer: usize,
    pub model_line: usize,
    pub model_z_mm: f64,
    /// Original XY endpoints. These witnesses are independent of preview sampling.
    pub support_path_mm: [[f64; 2]; 2],
    pub model_path_mm: [[f64; 2]; 2],
    pub xy_mm: [f64; 2],
}

/// Global slicer settings and observed moves are deliberately separate. Ranges
/// are inclusive and grouped by physical head. Examples are strictly optional.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SupportLayerEvidence {
    pub top_layers: Option<u32>,
    pub bottom_layers: Option<i32>,
    pub top_spacing_mm: Option<f64>,
    pub bottom_spacing_mm: Option<f64>,
    pub settings_conflict: bool,
    pub interface_by_head: [Vec<[usize; 2]>; 4],
    pub ranges_incomplete: bool,
    pub under_bridge: Option<SupportCrossing>,
    pub above_surface: Option<SupportCrossing>,
    /// Ordinary support body, separate from a dedicated interface layer.
    pub body_under_bridge: Option<SupportCrossing>,
    pub body_above_surface: Option<SupportCrossing>,
    pub search_limited: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FeatureExtrusionSummary {
    pub heads: [HeadFeatureExtrusion; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_interface_proof: Option<SupportInterfaceProof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_layers: Option<SupportLayerEvidence>,
}

/// Layer-1 Textured PEI bed-temperature feasibility across model heads touching the bed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BedThermalWindowSummary {
    /// 1-based physical heads depositing model geometry on Layer 1.
    pub layer1_model_heads: Vec<u8>,
    pub layer1_polymers: Vec<String>,
    pub required_min_c: u16,
    pub allowed_max_c: u16,
    pub feasible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commanded_layer1_bed_c: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcodeViolation {
    pub line: usize,
    pub code: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heater: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_c: Option<f64>,
    /// One-based physical nozzle head. Bed findings have no head.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toolhead: Option<usize>,
}
