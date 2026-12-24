#![forbid(unsafe_code)]

//! Attributes deposited filament volume to the slicer's `;TYPE:` feature, per physical head.

use drawplate_contracts::{FeatureExtrusionSummary, HeadFeatureExtrusion, SupportInterfaceProof};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FeatureKind {
    Model,
    OverhangWall,
    SupportBody,
    SupportInterface,
    PrimeTower,
    BrimOrSkirt,
    /// Known waste (skirt, brim, purge) and moves the slicer has not named yet.
    #[default]
    Other,
    /// A `;TYPE:` label Drawplate does not know. It may be model material.
    Unclassified,
}

impl FeatureKind {
    /// The one place a role is classified. Volume, the first model line and release isolation
    /// all follow from this result, so they cannot disagree.
    pub(super) fn from_role(role: &str) -> Self {
        const MODEL: [&str; 9] = [
            "wall",
            "fill",
            "surface",
            "solid",
            "bridge",
            "skin",
            "perimeter",
            "iron",
            "shell",
        ];
        const WASTE: [&str; 9] = [
            "custom", "skirt", "brim", "wipe", "purge", "prime", "ooze", "shield", "raft",
        ];
        let role = role.split(';').next().unwrap_or_default();
        let role = role.trim().to_ascii_lowercase().replace(['-', '_'], " ");
        if matches!(
            role.as_str(),
            "support interface" | "support material interface"
        ) {
            Self::SupportInterface
        } else if matches!(
            role.as_str(),
            "support" | "support body" | "support material" | "support transition"
        ) {
            Self::SupportBody
        } else if matches!(role.as_str(), "prime tower" | "wipe tower") {
            Self::PrimeTower
        } else if role.starts_with("support")
            || role.contains("prime tower")
            || role.contains("wipe tower")
        {
            // "Prime tower wall" or "Support ironing" could be either. One word must not decide it.
            Self::Unclassified
        } else if matches!(
            role.as_str(),
            "skirt" | "brim" | "skirt/brim" | "brim/skirt"
        ) {
            Self::BrimOrSkirt
        } else if role.contains("overhang") {
            Self::OverhangWall
        } else if MODEL.iter().any(|word| role.contains(word)) {
            Self::Model
        } else if WASTE.iter().any(|word| role.contains(word)) {
            Self::Other
        } else {
            Self::Unclassified
        }
    }

    pub(super) fn is_model(self) -> bool {
        matches!(self, Self::Model | Self::OverhangWall)
    }
}

/// Credit one deposited move to its feature. `unclassified` keeps the first line whose label
/// Drawplate does not know.
pub(super) fn add(
    head: &mut HeadFeatureExtrusion,
    unclassified: &mut Option<usize>,
    kind: FeatureKind,
    mm3: f64,
    line: usize,
) {
    if kind == FeatureKind::Unclassified {
        unclassified.get_or_insert(line);
    }
    *match kind {
        FeatureKind::Model | FeatureKind::OverhangWall => &mut head.model_mm3,
        FeatureKind::SupportBody => &mut head.support_body_mm3,
        FeatureKind::SupportInterface => &mut head.support_interface_mm3,
        FeatureKind::PrimeTower => &mut head.prime_tower_mm3,
        FeatureKind::BrimOrSkirt | FeatureKind::Other | FeatureKind::Unclassified => {
            &mut head.other_mm3
        }
    } += mm3;
}

/// `may_print_model` marks heads with a first model line or an unknown role. A release head is
/// isolated only when it has neither and no model volume.
pub(super) fn summarize(
    mut heads: [HeadFeatureExtrusion; 4],
    may_print_model: [bool; 4],
) -> FeatureExtrusionSummary {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let interface: Vec<(u8, bool)> = (1u8..)
        .zip(heads.iter().zip(may_print_model))
        .filter(|(_, (h, _))| h.support_interface_mm3 > 0.0)
        .map(|(n, (h, may_print_model))| (n, may_print_model || h.model_mm3 > 0.0))
        .collect();
    let used_heads = heads
        .iter()
        .filter(|h| {
            h.model_mm3 > 0.0
                || h.support_body_mm3 > 0.0
                || h.support_interface_mm3 > 0.0
                || h.prime_tower_mm3 > 0.0
                || h.other_mm3 > 0.0
        })
        .count();
    let support_interface_proof = (!interface.is_empty()).then(|| {
        let release = |dirty: bool| -> Vec<u8> {
            // A single-head print has no separate release head, so ordinary same-material
            // supports are not reported as a contaminated multi-material release head.
            if dirty && used_heads <= 1 {
                return Vec::new();
            }
            interface
                .iter()
                .filter(|(_, d)| *d == dirty)
                .map(|(n, _)| *n)
                .collect()
        };
        SupportInterfaceProof {
            interface_heads: interface.iter().map(|(n, _)| *n).collect(),
            isolated_release_heads: release(false),
            contaminated_release_heads: release(true),
            total_support_interface_mm3: round(heads.iter().map(|h| h.support_interface_mm3).sum()),
            prime_tower_mm3: round(heads.iter().map(|h| h.prime_tower_mm3).sum()),
        }
    });
    for (n, h) in (1u8..).zip(&mut heads) {
        h.head = n;
        h.model_mm3 = round(h.model_mm3);
        h.support_body_mm3 = round(h.support_body_mm3);
        h.support_interface_mm3 = round(h.support_interface_mm3);
        h.prime_tower_mm3 = round(h.prime_tower_mm3);
        h.other_mm3 = round(h.other_mm3);
    }
    FeatureExtrusionSummary {
        heads,
        support_interface_proof,
        support_layers: None,
    }
}

#[cfg(test)]
mod tests {
    use super::FeatureKind;
    use crate::gcode_verify::{U1GcodeVerifyPolicy, U1GcodeVerifyReport, verify_u1_gcode};
    use drawplate_contracts::SupportInterfaceProof;

    fn proof(tail: &str) -> SupportInterfaceProof {
        report(tail)
            .feature_extrusion
            .expect("feature totals")
            .support_interface_proof
            .expect("interface proof")
    }

    /// Head 1 prints a wall. Head 2 prints a tower, the interface and then `tail`.
    fn report(tail: &str) -> U1GcodeVerifyReport {
        let gcode = format!(
            "M83\nG28\nT0\nM109 S215\nG1 Z0.2 F600\nG1 X10 Y10 F6000\n;TYPE:Outer wall\nG1 X20 E0.5 F1200\n\
             T1\nM109 S240\n;TYPE:Prime tower\nG1 X40 Y40 F6000\nG1 X50 E0.5 F1200\n\
             ;TYPE:Support interface\nG1 X60 Y60 F6000\nG1 X70 E0.5 F1200\n{tail}"
        );
        let mut policy = U1GcodeVerifyPolicy::default();
        policy.head_polymers[1] = "PETG".into();
        verify_u1_gcode(&gcode, &policy)
    }

    /// E03: the isolation claim, the first model line and the model volume always agree.
    #[test]
    fn e03_release_isolation_never_contradicts_model_deposition() {
        let move_on = "G1 X80 E0.5\n";
        let switch = "G1 Z2 F600\nT0\nM109 S215\n;TYPE:Outer wall\nG1 X90 E0.5\nT1\nM109 S240\n";
        let cases = [
            // Model roles, spelled the way Orca, PrusaSlicer and Cura do.
            (format!(";TYPE:Ironing\n{move_on}"), true, false),
            (format!(";TYPE:Fill\n{move_on}"), true, false),
            (format!(";TYPE:Gap fill\n{move_on}"), true, false),
            (format!(";TYPE:WALL-INNER\n{move_on}"), true, false),
            (
                format!(";TYPE:Bridge\n;LAYER_CHANGE\n{move_on}"),
                true,
                false,
            ),
            // Labels Drawplate does not know are flagged, never called isolated.
            (format!(";TYPE:Unknown\n{move_on}"), false, true),
            (format!(";TYPE:Mixed\n{move_on}"), false, true),
            (format!(";TYPE:\n{move_on}"), false, true),
            (";TYPE:Unknown\nG1 E0.5\n".to_owned(), false, true),
            // No role after a tool switch: model, unless a waste or support role follows.
            (format!("{switch}{move_on}"), true, false),
            (
                format!("{switch}{move_on};LAYER_CHANGE\n;TYPE:Support interface\nG1 X85 E0.5\n"),
                true,
                false,
            ),
            (
                format!("{switch}{move_on};TYPE:Inner wall\nG1 X85 E0.5\n"),
                true,
                false,
            ),
        ];
        for (tail, has_model, unclassified) in cases {
            let r = report(&tail);
            let features = r.feature_extrusion.as_ref().unwrap();
            let p = features.support_interface_proof.as_ref().unwrap();
            assert!(p.isolated_release_heads.is_empty(), "{tail}");
            assert_eq!(p.contaminated_release_heads, [2], "{tail}");
            assert_eq!(
                r.heads[1].first_model_deposition_line.is_some(),
                has_model,
                "{tail}"
            );
            assert_eq!(
                r.advisories
                    .iter()
                    .any(|a| a.code == "UNCLASSIFIED_RELEASE_DEPOSITION"),
                unclassified,
                "{tail}"
            );
        }
        // These leave the head clean, with no model line and no model volume.
        for tail in [
            format!(";LAYER_CHANGE\n{move_on}"),
            format!("; MACHINE_START_GCODE_END\n{move_on}"),
            format!("SET_PRINT_STATS_INFO CURRENT_LAYER=2\n{move_on}"),
            format!(";TYPE:Skirt\n{move_on}"),
            format!(";TYPE:Custom\n{move_on}"),
            format!(";TYPE:SUPPORT-INTERFACE\n{move_on}"),
            format!("{switch}{move_on};TYPE:Prime tower\nG1 X85 E0.5\n"),
            format!("{switch}{move_on};TYPE:Support interface\nG1 X85 E0.5\n"),
        ] {
            let r = report(&tail);
            let features = r.feature_extrusion.as_ref().unwrap();
            let p = features.support_interface_proof.as_ref().unwrap();
            assert_eq!(p.isolated_release_heads, [2], "{tail}");
            assert!(p.contaminated_release_heads.is_empty(), "{tail}");
            assert_eq!(r.heads[1].first_model_deposition_line, None, "{tail}");
            assert_eq!(features.heads[1].model_mm3, 0.0, "{tail}");
        }
    }

    /// E03: every deposited move lands in exactly one bucket.
    #[test]
    fn e03_feature_volumes_add_up_to_the_deposited_volume() {
        let r = report(
            ";TYPE:Ironing\nG1 X80 E0.5\n;TYPE:Fill\nG1 X85 E0.5\n;TYPE:Unknown\nG1 X90 E0.5\n;TYPE:Skirt\nG1 X95 E0.5\n",
        );
        for (head, f) in r
            .heads
            .iter()
            .zip(&r.feature_extrusion.as_ref().unwrap().heads)
        {
            let sum = f.model_mm3
                + f.support_body_mm3
                + f.support_interface_mm3
                + f.prime_tower_mm3
                + f.other_mm3;
            assert!(
                (sum - head.deposited_mm3).abs() < 0.01,
                "{sum} vs {}",
                head.deposited_mm3
            );
        }
        for role in [
            "OUTER WALL",
            "WALL-OUTER",
            "Sparse infill",
            "Top surface",
            "Iron",
            "Ironing",
            "FILL",
        ] {
            assert!(FeatureKind::from_role(role).is_model(), "{role}");
        }
        for (role, kind) in [
            ("Overhang wall", FeatureKind::OverhangWall),
            ("Support", FeatureKind::SupportBody),
            ("PRIME-TOWER", FeatureKind::PrimeTower),
            ("Skirt/Brim", FeatureKind::BrimOrSkirt),
            ("Undefined", FeatureKind::Unclassified),
        ] {
            assert_eq!(FeatureKind::from_role(role), kind, "{role}");
        }
    }

    #[test]
    fn interface_only_head_is_isolated() {
        let p = proof("");
        assert_eq!(p.interface_heads, [2]);
        assert_eq!(p.isolated_release_heads, [2]);
        assert!(p.contaminated_release_heads.is_empty());
        assert!(p.prime_tower_mm3 > 0.0);
        assert_eq!(p.total_support_interface_mm3, 1.203);
    }

    #[test]
    fn interface_head_that_prints_walls_is_contaminated() {
        let p = proof(";TYPE:Outer wall\nG1 X80 E0.5\n");
        assert_eq!(p.contaminated_release_heads, [2]);
        assert!(p.isolated_release_heads.is_empty());
    }

    #[test]
    fn post_toolchange_purge_before_type_does_not_contaminate_release_head() {
        let gcode = "M83\nG28\nT0\nM109 S215\nG1 Z0.2 F600\nG1 X10 Y10 F6000\n;TYPE:Outer wall\nG1 X20 E0.5 F1200\n\
             T1\nM109 S240\nG1 X25 E0.2 F600\n;TYPE:Support interface\nG1 X60 Y60 F6000\nG1 X70 E0.5 F1200\n";
        let mut policy = U1GcodeVerifyPolicy::default();
        policy.head_polymers[1] = "PETG".into();
        let p = verify_u1_gcode(gcode, &policy)
            .feature_extrusion
            .expect("feature totals")
            .support_interface_proof
            .expect("interface proof");
        assert_eq!(p.isolated_release_heads, [2]);
        assert!(p.contaminated_release_heads.is_empty());
    }

    #[test]
    fn single_head_normal_supports_are_not_flagged_as_contaminated_release() {
        let gcode = "M83\nG28\nT0\nM109 S215\nG1 Z0.2 F600\nG1 X10 Y10 F6000\n;TYPE:Outer wall\nG1 X20 E0.5 F1200\n\
             ;TYPE:Support interface\nG1 X30 E0.5 F1200\n";
        let p = verify_u1_gcode(gcode, &U1GcodeVerifyPolicy::default())
            .feature_extrusion
            .expect("feature totals")
            .support_interface_proof
            .expect("interface proof");
        assert_eq!(p.interface_heads, [1]);
        assert!(p.isolated_release_heads.is_empty());
        assert!(p.contaminated_release_heads.is_empty());
    }
}
