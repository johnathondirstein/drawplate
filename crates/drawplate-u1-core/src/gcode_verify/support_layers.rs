//! Locations in the final file, separate from safety findings. The layer ledger
//! covers labelled, moving interface deposits. A crossing is a single place to
//! inspect in the slicer. Unmatched and unlabelled paths imply no negative claim.
use super::{Move, features::FeatureKind};
use drawplate_contracts::{SupportCrossing, SupportLayerEvidence};
use std::collections::BTreeMap;

// Bound both memory and pairwise work independently of the preview sampler.
const MAX_RANGES_PER_HEAD: usize = 24;
const MAX_SEGMENTS_PER_LAYER: usize = 4096;
const MAX_COMPARISONS: usize = 250_000;
const MAX_OBJECTS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Interface,
    Top,
    Body,
    Bridge,
}

#[derive(Clone, Copy)]
struct Segment {
    role: Role,
    object: usize,
    line: usize,
    head: u8,
    z: i32,
    start: [i32; 2],
    end: [i32; 2],
}

#[derive(Default)]
pub(super) struct Collector {
    summary: SupportLayerEvidence,
    role: Option<Role>,
    /// The label before a tool change, until the slicer names the new head's feature.
    before_switch: FeatureKind,
    names: BTreeMap<String, usize>,
    object: Option<usize>,
    invalid_scope: bool,
    layer: usize,
    z: Option<f64>,
    /// Step up from the layer before, which Orca writes right after the layer's Z.
    step: Option<f64>,
    /// Height of the path itself. A thick bridge can be taller than its layer.
    height: Option<f64>,
    // Top surface, interface and ordinary support body have distinct limits.
    // A dense tree must not evict the paths at its ends.
    pending: [Vec<Segment>; 3],
    previous: [Vec<Segment>; 3],
    comparisons: usize,
}

impl Collector {
    pub(super) fn setting(&mut self, key: &str, value: &str) {
        // The bottom setting -1 means "same as top". Keep it distinct from zero.
        let data = &mut self.summary;
        match key {
            "support_interface_top_layers" => match value.parse::<u32>() {
                Ok(n) if data.top_layers.is_none_or(|old| n == old) => data.top_layers = Some(n),
                _ => data.settings_conflict = true,
            },
            "support_interface_bottom_layers" => match value.parse::<i32>() {
                Ok(n) if n >= -1 && data.bottom_layers.is_none_or(|old| n == old) => {
                    data.bottom_layers = Some(n)
                }
                _ => data.settings_conflict = true,
            },
            "support_interface_spacing" | "support_bottom_interface_spacing" => {
                let space = if key == "support_interface_spacing" {
                    &mut data.top_spacing_mm
                } else {
                    &mut data.bottom_spacing_mm
                };
                match value.parse::<f64>() {
                    Ok(mm) if mm.is_finite() && mm >= 0.0 && space.is_none_or(|old| mm == old) => {
                        *space = Some(mm);
                    }
                    _ => data.settings_conflict = true,
                }
            }
            _ => (),
        }
    }

    pub(super) fn next_layer(&mut self, layer: usize) {
        self.layer = layer;
        self.reset_role();
        self.z = None;
        self.step = None;
        self.height = None;
        std::mem::swap(&mut self.previous, &mut self.pending);
        self.pending.iter_mut().for_each(Vec::clear);
    }

    pub(super) fn level(&mut self, z: f64) {
        self.z = Some(z);
    }

    /// `;HEIGHT:` gives the layer's step once and then the height of each path that differs.
    pub(super) fn step(&mut self, height: f64) {
        self.step.get_or_insert(height);
        self.height = Some(height);
    }

    pub(super) fn has_role(&self) -> bool {
        self.role.is_some()
    }

    pub(super) fn reset_role(&mut self) {
        self.role = None;
    }

    /// Nothing says what the new head prints until the next label.
    pub(super) fn switch_head(&mut self, label: FeatureKind) {
        self.reset_role();
        if label != FeatureKind::Other {
            self.before_switch = label;
        }
    }

    /// A deposit that cannot be placed on a layer. Say so if it may belong to the support.
    pub(super) fn skip(&mut self, kind: FeatureKind) {
        let kind = if kind == FeatureKind::Other {
            self.before_switch
        } else {
            kind
        };
        self.summary.ranges_incomplete |= kind == FeatureKind::SupportInterface;
        self.summary.search_limited |= self.role.is_some()
            || matches!(
                kind,
                FeatureKind::SupportInterface | FeatureKind::SupportBody
            );
    }

    pub(super) fn label(&mut self, kind: FeatureKind, upper: &str) {
        self.before_switch = FeatureKind::Other;
        self.role = match (kind, upper.split(';').next().unwrap_or("").trim()) {
            (FeatureKind::SupportInterface, _) => Some(Role::Interface),
            (FeatureKind::SupportBody, _) => Some(Role::Body),
            (FeatureKind::Model, "TOP SURFACE") => Some(Role::Top),
            (FeatureKind::Model, "BRIDGE") => Some(Role::Bridge),
            _ => None,
        };
    }

    pub(super) fn scope(&mut self, opening: bool, params: &str) {
        if opening && self.role.is_some() {
            // A label outside the object cannot locate a move inside it.
            self.summary.search_limited = true;
        }
        self.reset_role();
        // Only the unambiguous single-token form emitted by Orca. Splitting
        // "mesh alpha" and "mesh beta" at a space would merge two parts.
        let (key, name) = params.trim().split_once('=').unwrap_or_default();
        if !key.eq_ignore_ascii_case("NAME")
            || name.is_empty()
            || name.len() > 192
            || name.contains(['"', '\'', '='])
            || name.contains(char::is_whitespace)
        {
            self.invalid_scope = true;
            return;
        }
        if opening {
            if self.object.is_some() {
                self.invalid_scope = true;
            }
            let id = self.names.len();
            self.object = if let Some(&known) = self.names.get(name) {
                Some(known)
            } else if id < MAX_OBJECTS {
                self.names.insert(name.to_string(), id);
                Some(id)
            } else {
                self.invalid_scope = true;
                None
            };
        } else if self
            .object
            .take()
            .is_none_or(|id| self.names.get(name) != Some(&id))
        {
            self.invalid_scope = true;
        }
    }

    fn range(&mut self, tool: usize) {
        let ranges = &mut self.summary.interface_by_head[tool];
        if let Some([_, end]) = ranges.last_mut()
            && self.layer <= *end + 1
        {
            *end = self.layer;
        } else if ranges.len() < MAX_RANGES_PER_HEAD {
            ranges.push([self.layer, self.layer]);
        } else {
            self.summary.ranges_incomplete = true;
        }
    }

    pub(super) fn deposit(
        &mut self,
        kind: FeatureKind,
        tool: usize,
        line: usize,
        m: Move,
        certain_z: bool,
    ) {
        if kind == FeatureKind::SupportInterface {
            if self.role == Some(Role::Interface) && self.layer > 0 {
                self.range(tool);
            } else {
                self.summary.ranges_incomplete = true;
            }
        }
        let Some(role) = self.role else {
            if kind == FeatureKind::Other {
                self.skip(kind);
            }
            return;
        };
        if self.layer == 0 || self.invalid_scope || self.comparisons >= MAX_COMPARISONS {
            self.summary.search_limited = true;
            return;
        }
        // No inferred features, extrapolated arcs, partial unretractions, or
        // unlocated moves. Do not carry roles into the next object/layer/tool.
        let segment = self.object.and_then(|object| {
            if m.is_arc
                || !m.prev_x_known
                || !m.prev_y_known
                || !m.prev_z_known
                || !certain_z
                || m.repaid_debt > 0.0
                || m.net_deposition_e <= 0.0
                || m.nz != m.sz
                || (self.z? - m.nz).abs() > 0.0001
                || !self.z?.is_finite()
            {
                return None;
            }
            Some(Segment {
                role,
                object,
                head: (tool + 1) as u8,
                line,
                start: [microns(m.sx)?, microns(m.sy)?],
                end: [microns(m.nx)?, microns(m.ny)?],
                z: microns(m.nz)?,
            })
        });
        let Some(upper) = segment else {
            self.summary.search_limited = true;
            return;
        };
        if role != Role::Bridge {
            let pending = &mut self.pending[role as usize];
            if pending.len() < MAX_SEGMENTS_PER_LAYER {
                pending.push(upper);
            } else {
                self.summary.search_limited = true;
            }
        }
        // Observe both ends. A support can rest on the part as well as holding it up.
        match role {
            Role::Top => (),
            Role::Interface | Role::Body => self.locate(upper, Role::Top),
            Role::Bridge => {
                self.locate(upper, Role::Interface);
                self.locate(upper, Role::Body);
            }
        }
    }

    fn locate(&mut self, upper: Segment, below: Role) {
        let target = match (upper.role, below) {
            (Role::Interface, Role::Top) => &mut self.summary.above_surface,
            (Role::Body, Role::Top) => &mut self.summary.body_above_surface,
            (Role::Bridge, Role::Interface) => &mut self.summary.under_bridge,
            (Role::Bridge, Role::Body) => &mut self.summary.body_under_bridge,
            _ => return,
        };
        let paths = &self.previous[below as usize];
        if target.is_some() || paths.is_empty() {
            return;
        }
        let valid = |h: Option<f64>| h.filter(|h| (0.01..=0.6).contains(h));
        let (Some(step), Some(height)) = (valid(self.step), valid(self.height)) else {
            self.summary.search_limited = true;
            return;
        };
        // A path thinner than its layer leaves a gap below it.
        if height < step - 0.0001 {
            return;
        }
        for lower in paths {
            if self.comparisons >= MAX_COMPARISONS {
                self.summary.search_limited = true;
                return;
            }
            self.comparisons += 1;
            if lower.object != upper.object
                || (f64::from(upper.z - lower.z) / 1000.0 - step).abs() > 0.0001
            {
                continue;
            }
            if let Some(xy_mm) = crossing(*lower, upper) {
                let (support, model, sl, ml) = if below == Role::Top {
                    (&upper, lower, self.layer, self.layer - 1)
                } else {
                    (lower, &upper, self.layer - 1, self.layer)
                };
                let path =
                    |s: &Segment| [s.start, s.end].map(|xy| xy.map(|v| f64::from(v) / 1000.0));
                *target = Some(SupportCrossing {
                    support_head: support.head,
                    support_layer: sl,
                    support_z_mm: f64::from(support.z) / 1000.0,
                    support_line: support.line,
                    support_path_mm: path(support),
                    model_head: model.head,
                    model_layer: ml,
                    model_z_mm: f64::from(model.z) / 1000.0,
                    model_line: model.line,
                    model_path_mm: path(model),
                    xy_mm,
                });
                return;
            }
        }
    }

    pub(super) fn finish(mut self, uncertain: bool) -> SupportLayerEvidence {
        self.summary.ranges_incomplete |= uncertain;
        if self.summary.settings_conflict {
            self.summary.top_layers = None;
            self.summary.bottom_layers = None;
            self.summary.top_spacing_mm = None;
            self.summary.bottom_spacing_mm = None;
        }
        if uncertain || self.object.is_some() || self.invalid_scope {
            self.summary.under_bridge = None;
            self.summary.above_surface = None;
            self.summary.body_above_surface = None;
            self.summary.body_under_bridge = None;
            self.summary.search_limited = true;
        }
        self.summary
    }
}

/// Bound coordinates before multiplication. Even the largest cross product
/// (2 × 280000²) fits i64. Decline sub-micron inputs rather than moving paths.
fn microns(mm: f64) -> Option<i32> {
    let n = mm * 1000.0;
    ((0.0..=280_000.0).contains(&n) && (n - n.round()).abs() < 1e-5).then(|| n.round() as i32)
}

fn crossing(a: Segment, b: Segment) -> Option<[f64; 2]> {
    let sub = |p: [i32; 2], q: [i32; 2]| [i64::from(p[0] - q[0]), i64::from(p[1] - q[1])];
    let cross = |p: [i64; 2], q: [i64; 2]| p[0] * q[1] - p[1] * q[0];
    let u = sub(a.end, a.start);
    let v = sub(b.end, b.start);
    let gap = sub(b.start, a.start);
    let d = cross(u, v);
    let t = cross(gap, v);
    let s = cross(gap, u);
    let inside = |n: i64| n > d.min(0) && n < d.max(0);
    if !inside(t) || !inside(s) {
        return None; // parallel, collinear, endpoint or disjoint
    }
    let fraction = t as f64 / d as f64;
    Some(std::array::from_fn(|i| {
        (f64::from(a.start[i]) + fraction * u[i] as f64) / 1000.0
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode_verify::{U1GcodeVerifyPolicy, verify_u1_gcode};

    const THREE_LAYERS: &str = "\
; support_interface_top_layers = 1
; support_interface_bottom_layers = 2
M83
G28
T0
M109 S215
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
EXCLUDE_OBJECT_START NAME=arch
G1 X50 Y55 Z0.2 F600
;TYPE:Top surface
G1 X60 E0.4 F1200
EXCLUDE_OBJECT_END NAME=arch
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
G1 Z1 F600
T1
M109 S240
G1 Z0.4 F600
EXCLUDE_OBJECT_START NAME=arch
G1 X55 Y50 F6000
;TYPE:Support interface
G1 Y60 E0.4 F1200
EXCLUDE_OBJECT_END NAME=arch
;LAYER_CHANGE
;Z:0.6
;HEIGHT:0.2
G1 Z1 F600
T0
M109 S215
G1 Z0.6 F600
EXCLUDE_OBJECT_START NAME=arch
G1 X50 Y57 F6000
;TYPE:Bridge
G1 X60 E0.4 F1200
EXCLUDE_OBJECT_END NAME=arch
";

    fn inspect(input: &str) -> SupportLayerEvidence {
        let mut policy = U1GcodeVerifyPolicy::default();
        policy.head_polymers[1] = "PETG".into();
        let r = verify_u1_gcode(input, &policy);
        assert!(r.passed, "{:?}", r.violations);
        r.feature_extrusion.unwrap().support_layers.unwrap()
    }

    #[test]
    fn one_interface_can_cross_a_top_surface_below_and_a_bridge_above() {
        let r = inspect(THREE_LAYERS);
        assert_eq!(r.interface_by_head[1], [[2, 2]]);
        assert_eq!((r.top_layers, r.bottom_layers), (Some(1), Some(2)));
        let a = r.above_surface.unwrap();
        let b = r.under_bridge.unwrap();
        assert_eq!(
            (a.support_head, a.model_head, a.support_layer, a.model_layer),
            (2, 1, 2, 1)
        );
        assert_eq!(
            (b.support_head, b.model_head, b.support_layer, b.model_layer),
            (2, 1, 2, 3)
        );
        assert_eq!(a.xy_mm, [55.0, 55.0]);
        assert_eq!(b.xy_mm, [55.0, 57.0]);
        assert_eq!(
            THREE_LAYERS.lines().nth(b.support_line - 1),
            Some("G1 Y60 E0.4 F1200")
        );
        assert_eq!(
            THREE_LAYERS.lines().nth(b.model_line - 1),
            Some("G1 X60 E0.4 F1200")
        );
        assert_eq!(
            inspect(&THREE_LAYERS.replace("Support interface", "Support material interface"))
                .under_bridge,
            Some(b)
        );
    }

    #[test]
    fn crossed_lines_need_scope_motion_labels_and_matching_heights() {
        for (before, after) in [
            (";TYPE:Bridge", ";TYPE:Internal Bridge"),
            (";TYPE:Bridge", ";TYPE:Outer wall"),
            (";TYPE:Bridge", ""),
            (";Z:0.6", ";Z:0.599"),
            (";Z:0.6", ""),
            (";Z:0.6\n;HEIGHT:0.2", ";Z:0.6\n;HEIGHT:0.21"),
            ("X50 Y57", "X50 Y60"),
            ("X50 Y57", "X50 Y60.001"),
            ("X50 Y57", "X55 Y57"),
            ("X50 Y57", "X50.0001 Y57"),
            ("X50 Y57", "X50 Y57 E-0.05"),
            (";TYPE:Bridge\nG1 X60", ";TYPE:Bridge\nG1 Z0.61 X60"),
        ] {
            let r = inspect(&THREE_LAYERS.replace(before, after));
            assert!(r.under_bridge.is_none(), "{after}");
        }
        let new_part = THREE_LAYERS.replacen("NAME=arch", "NAME=base", 4);
        assert!(inspect(&new_part).under_bridge.is_none());
        let unclosed = THREE_LAYERS.trim_end_matches("EXCLUDE_OBJECT_END NAME=arch\n");
        let r = inspect(unclosed);
        assert!(r.search_limited && r.above_surface.is_none() && r.under_bridge.is_none());
        for gap in [
            THREE_LAYERS.replace(";Z:0.6", ";Z:0.7"),
            THREE_LAYERS.replace(";Z:0.6\n;HEIGHT:0.2", ";Z:0.6\n;HEIGHT:0.15"),
        ] {
            let report = verify_u1_gcode(&gap, &U1GcodeVerifyPolicy::default());
            assert!(
                report
                    .violation_counts_by_code
                    .contains_key("LAYER_SEQUENCE_GAP")
            );
            let data = report.feature_extrusion.unwrap().support_layers.unwrap();
            assert!(
                data.search_limited && data.above_surface.is_none() && data.under_bridge.is_none()
            );
        }
    }

    /// Orca writes `;HEIGHT:` again when a path differs from its layer, as thick bridges do.
    #[test]
    fn a_thick_bridge_still_touches_and_a_thin_one_does_not() {
        let bridge = |height: &str| {
            THREE_LAYERS.replace(
                ";TYPE:Bridge\n",
                &format!(";TYPE:Bridge\n;HEIGHT:{height}\n"),
            )
        };
        for height in ["0.2", "0.4", "0.6"] {
            let r = inspect(&bridge(height));
            assert_eq!(
                r.under_bridge.map(|c| c.xy_mm),
                Some([55.0, 57.0]),
                "{height}"
            );
        }
        assert!(inspect(&bridge("0.12")).under_bridge.is_none());
        let unknown = inspect(&bridge("0.9"));
        assert!(unknown.under_bridge.is_none() && unknown.search_limited);
        // An earlier thick path must not change the layer step for the paths after it.
        let earlier = THREE_LAYERS.replace(
            "G1 X50 Y57 F6000\n",
            "G1 X50 Y57 F6000\n;TYPE:Internal Bridge\n;HEIGHT:0.6\n",
        );
        assert!(inspect(&earlier).under_bridge.is_some());
    }

    /// A head that starts printing without its own label may continue the support.
    #[test]
    fn support_that_cannot_be_placed_is_reported_as_incomplete() {
        let quiet = inspect(THREE_LAYERS);
        assert!(!quiet.ranges_incomplete && !quiet.search_limited);
        let change =
            "G1 Z1 F600\nT2\nM109 S215\nG1 Z0.4 F600\nG1 X80 Y50 F6000\nG1 Y60 E0.4 F1200\n";
        let add = |tail: &str| {
            THREE_LAYERS.replace("G1 Y60 E0.4 F1200\n", &format!("G1 Y60 E0.4 F1200\n{tail}"))
        };
        let r = inspect(&add(change));
        assert!(r.ranges_incomplete && r.search_limited);
        // A new label settles it.
        let r = inspect(&add(&change.replace("G1 X80", ";TYPE:Inner wall\nG1 X80")));
        assert!(!r.ranges_incomplete && !r.search_limited);
        // An offset command can print interface that never reaches the layer list.
        let r = inspect(&add(
            "SET_GCODE_OFFSET X=3 E=0.1 MOVE=1 MOVE_SPEED=10\nSET_GCODE_OFFSET X=0\n",
        ));
        assert!(r.ranges_incomplete && r.search_limited);
    }

    /// "Iron" in the name must not turn support into part material. It does not prove a clean
    /// release head either, because Drawplate has not seen what a slicer prints under it.
    #[test]
    fn unknown_support_labels_are_neither_part_nor_proof() {
        let after = |label: &str| {
            let g = THREE_LAYERS.replace(
                "G1 Y60 E0.4 F1200\n",
                &format!("G1 Y60 E0.4 F1200\n;TYPE:{label}\nG1 X56 E0.03\n"),
            );
            verify_u1_gcode(&g, &U1GcodeVerifyPolicy::default())
        };
        for label in ["Support ironing", "Support shell"] {
            let r = after(label);
            let f = r.feature_extrusion.unwrap();
            assert!(
                f.heads[1].model_mm3 == 0.0 && f.heads[1].other_mm3 > 0.0,
                "{label}"
            );
            assert_eq!(
                f.support_interface_proof
                    .unwrap()
                    .contaminated_release_heads,
                [2],
                "{label}"
            );
            assert!(
                r.advisories
                    .iter()
                    .any(|a| a.code == "UNCLASSIFIED_RELEASE_DEPOSITION"),
                "{label}"
            );
        }
        assert!(after("Ironing").feature_extrusion.unwrap().heads[1].model_mm3 > 0.0);
    }

    #[test]
    fn global_counts_never_decide_which_paths_exist() {
        let changed = THREE_LAYERS
            .replace("layers = 1", "layers = 0")
            .replace("layers = 2", "layers = -1");
        let r = inspect(&changed);
        assert_eq!((r.top_layers, r.bottom_layers), (Some(0), Some(-1)));
        assert!(r.under_bridge.is_some());
        for value in ["", "1", "-1", "two", "2.5"] {
            let r = inspect(&format!(
                "{changed}; support_interface_top_layers = {value}\n"
            ));
            assert!(r.settings_conflict);
            assert!(r.top_layers.is_none() && r.bottom_layers.is_none());
            assert!(r.under_bridge.is_some());
        }
    }

    #[test]
    fn bounds_are_explicit_and_do_not_erase_earlier_layer_ranges() {
        let mut collector = Collector::default();
        for n in 0..MAX_RANGES_PER_HEAD {
            collector.next_layer(n * 2 + 1);
            collector.range(3);
            collector.range(3);
        }
        assert!(!collector.summary.ranges_incomplete);
        collector.next_layer(MAX_RANGES_PER_HEAD * 2 + 1);
        collector.range(3);
        assert!(collector.summary.ranges_incomplete);
        assert_eq!(
            collector.summary.interface_by_head[3].len(),
            MAX_RANGES_PER_HEAD
        );
        assert_eq!(collector.summary.interface_by_head[3][0], [1, 1]);
        collector.comparisons = MAX_COMPARISONS;
        collector.reset_role();
        collector.label(FeatureKind::SupportInterface, "SUPPORT INTERFACE");
        collector.deposit(
            FeatureKind::SupportInterface,
            1,
            14,
            Move {
                is_arc: false,
                prev_x_known: true,
                prev_y_known: true,
                prev_z_known: true,
                prev_pos_z_hi_delta: 0.0,
                nx: 25.0,
                ny: 20.0,
                nz: 1.0,
                sx: 20.0,
                sy: 20.0,
                sz: 1.0,
                raw_delta_e: 0.2,
                net_deposition_e: 0.2,
                repaid_debt: 0.0,
            },
            true,
        );
        assert!(collector.summary.search_limited);
        assert_eq!(collector.summary.interface_by_head[1].len(), 1);
    }

    #[test]
    fn explicit_tower_block_survives_a_tool_switch_and_ends_before_the_interface() {
        let input = THREE_LAYERS.replace("T1\nM109 S240\nG1 Z0.4 F600",
            ";TYPE:Prime tower\n; WIPE_TOWER_START\nT1\nM109 S240\nG1 Z0.4 F600\nG1 X40 Y40 F6000\nG1 X45 E0.5 F600\n; WIPE_TOWER_END");
        let r = verify_u1_gcode(&input, &U1GcodeVerifyPolicy::default());
        let f = r.feature_extrusion.unwrap();
        assert_eq!(f.heads[1].prime_tower_mm3, 1.203);
        assert_eq!(f.heads[1].other_mm3, 0.0);
        assert_eq!(f.heads[1].support_interface_mm3, 0.962);
        assert_eq!(f.heads[1].model_mm3, 0.0);
    }

    #[test]
    fn object_names_and_comment_text_cannot_invent_or_erase_a_contact() {
        for (a, b) in [
            ("mesh alpha", "mesh beta"),
            ("\"mesh alpha\"", "\"mesh beta\""),
            ("arch NAME=other", "arch NAME=third"),
            ("arch X=10", "arch X=20"),
        ] {
            let mut id = 0;
            let mut g = String::new();
            for line in THREE_LAYERS.lines() {
                let name = if (2..4).contains(&id) { b } else { a };
                g.push_str(&line.replace("NAME=arch", &format!("NAME={name}")));
                g.push('\n');
                if line.contains("NAME=arch") {
                    id += 1;
                }
            }
            let r = inspect(&g);
            assert!(
                r.search_limited && r.above_surface.is_none() && r.under_bridge.is_none(),
                "{a}"
            );
        }
        for model in [
            "purge line clip",
            "prime line holder",
            "machine_start_gcode panel",
        ] {
            let g = THREE_LAYERS.replace(
                ";TYPE:Support interface",
                &format!("; printing object {model} id:0 copy 0\n;TYPE:Support interface"),
            );
            let r = inspect(&g);
            assert_eq!(r.interface_by_head[1], [[2, 2]], "{model}");
            assert!(r.under_bridge.is_some());
        }
    }

    #[test]
    fn incomplete_reports_and_labels_outside_the_object_cannot_imply_complete_coverage() {
        let g = THREE_LAYERS.replace(
            "EXCLUDE_OBJECT_START NAME=arch\nG1 X50 Y57 F6000\n;TYPE:Bridge\n",
            ";TYPE:Bridge\nEXCLUDE_OBJECT_START NAME=arch\nG1 X50 Y57 F6000\n",
        );
        let r = inspect(&g);
        assert!(r.under_bridge.is_none() && r.search_limited);
        let g = format!("{THREE_LAYERS}SET_PRINT_STATS_INFO TOTAL_LAYER=9\n");
        let r = verify_u1_gcode(&g, &U1GcodeVerifyPolicy::default());
        assert!(!r.passed);
        let proof = r.feature_extrusion.unwrap().support_layers.unwrap();
        assert!(proof.ranges_incomplete && proof.search_limited);
        assert!(proof.under_bridge.is_none() && proof.above_surface.is_none());
    }

    #[test]
    fn supports_without_a_dedicated_interface_have_separate_locations() {
        let raw = THREE_LAYERS.replace(";TYPE:Support interface", ";TYPE:Support");
        let r = inspect(&raw);
        assert!(r.under_bridge.is_none() && r.above_surface.is_none());
        assert!(r.interface_by_head.iter().all(Vec::is_empty));
        let a = r.body_above_surface.unwrap();
        let b = r.body_under_bridge.unwrap();
        assert_eq!(a.xy_mm, [55., 55.]);
        assert_eq!(b.xy_mm, [55., 57.]);
        assert_eq!(b.model_path_mm, [[50., 57.], [60., 57.]]);
        assert_eq!(b.support_path_mm, [[55., 50.], [55., 60.]]);
        let incomplete = inspect(&raw.replace(
            "EXCLUDE_OBJECT_END NAME=arch",
            "EXCLUDE_OBJECT_END NAME=other",
        ));
        assert!(incomplete.body_above_surface.is_none() && incomplete.body_under_bridge.is_none());
    }

    /// Every label counted as support body must also be searched for contact.
    #[test]
    fn every_support_body_label_is_searched_for_contact() {
        let with = |label: &str| {
            inspect(&THREE_LAYERS.replace(";TYPE:Support interface", &format!(";TYPE:{label}")))
        };
        let plain = with("Support");
        assert!(plain.body_above_surface.is_some() && plain.body_under_bridge.is_some());
        for label in [
            "Support transition",
            "SUPPORT-TRANSITION",
            "support_transition",
            "Support body",
            "Support material",
        ] {
            assert_eq!(
                FeatureKind::from_role(label),
                FeatureKind::SupportBody,
                "{label}"
            );
            let r = with(label);
            assert_eq!(r.body_above_surface, plain.body_above_surface, "{label}");
            assert_eq!(r.body_under_bridge, plain.body_under_bridge, "{label}");
            assert!(
                !r.search_limited && r.interface_by_head.iter().all(Vec::is_empty),
                "{label}"
            );
        }
    }

    #[test]
    fn preserve_distinct_top_and_bottom_spacing_without_assuming_defaults() {
        let file = format!(
            "{THREE_LAYERS}; support_interface_spacing = 0\n; support_bottom_interface_spacing = 0.5\n"
        );
        let r = inspect(&file);
        assert_eq!(
            (r.top_spacing_mm, r.bottom_spacing_mm),
            (Some(0.), Some(0.5))
        );
        let absent = inspect(THREE_LAYERS);
        assert!(absent.top_spacing_mm.is_none() && absent.bottom_spacing_mm.is_none());
        for invalid in ["0", "bad", "NaN", "inf", "-0.1", "0.5 mm"] {
            let r = inspect(&format!(
                "{file}; support_bottom_interface_spacing = {invalid}\n"
            ));
            assert!(
                r.settings_conflict && r.top_spacing_mm.is_none() && r.bottom_spacing_mm.is_none()
            );
            assert!(r.under_bridge.is_some());
        }
    }
}
