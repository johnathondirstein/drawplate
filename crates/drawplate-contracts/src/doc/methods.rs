//! Lookups on the design document and its features, and the kernel's warnings (split from `doc.rs`).

use super::{DesignDoc, FeatureOp};
use crate::{DimRef, DimensionSource, Microns, PrinterProfile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

impl FeatureOp {
    pub fn id(&self) -> &str {
        match self {
            Self::FirstTry { id, .. }
            | Self::PrimitiveBox { id, .. }
            | Self::PrimitiveCyl { id, .. }
            | Self::SketchExtrude { id, .. }
            | Self::HoleBore { id, .. }
            | Self::HardwareBoss { id, .. }
            | Self::EdgeChamfer { id, .. }
            | Self::EdgeFillet { id, .. }
            | Self::RetainingFlange { id, .. }
            | Self::OrientOnPlate { id, .. }
            | Self::HelicalThread { id, .. }
            | Self::PrintInPlaceHinge { id, .. }
            | Self::RevolveProfile { id, .. }
            | Self::LoftSections { id, .. }
            | Self::SweepPath { id, .. }
            | Self::DovetailHalf { id, .. }
            | Self::HexLattice { id, .. }
            | Self::LinearPattern { id, .. }
            | Self::PolarPattern { id, .. }
            | Self::GussetRib { id, .. } => id,
        }
    }
}

impl DesignDoc {
    pub fn empty() -> Self {
        Self {
            schema_version: 1,
            id: "untitled".to_owned(),
            title: "Untitled Functional Part".to_owned(),
            printer_profile: PrinterProfile::snapmaker_u1(),
            params: BTreeMap::new(),
            matings: BTreeMap::new(),
            features: Vec::new(),
            wall_loops: 3,
            infill_pct: 20,
            bodies: Vec::new(),
            zero_prime_tower: false,
            test_fit_exported: false,
            ams_zones: Vec::new(),
            insert_pauses: Vec::new(),
            zero_scar_support: None,
            load_cases: Vec::new(),
        }
    }

    pub fn resolve_dim(&self, dim: &DimRef) -> Microns {
        match dim {
            DimRef::Um(v) => *v,
            DimRef::Param(id) => self.params.get(id).map_or(1_000, |p| p.value_um),
        }
    }

    pub fn dim_source(&self, dim: &DimRef) -> DimensionSource {
        match dim {
            DimRef::Um(_) => DimensionSource::ExplicitInput,
            DimRef::Param(id) => self
                .params
                .get(id)
                .map_or(DimensionSource::ExplicitInput, |p| p.source),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KernelWarning {
    #[serde(rename_all = "camelCase")]
    ClampedRadius {
        feature_id: String,
        requested_um: Microns,
        actual_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    SubstitutedBottomChamfer {
        feature_id: String,
        dist_um: Microns,
    },
    #[serde(rename_all = "camelCase")]
    BypassedRefusal { feature_id: String, reason: String },
}
