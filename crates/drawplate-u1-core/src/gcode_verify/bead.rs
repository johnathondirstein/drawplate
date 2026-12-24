//! Compares each printed line with the width and height the slicer wrote above it.

use super::*;

/// A line counts as too thick from this many times the plastic its own label calls for. Over 1 mm or
/// more, the highest in 1,624 good sliced files was 1.09, which is the filament's flow ratio. One layer
/// at five times its filament reads 4.69 or more. Orca lets a person set a flow ratio up to 2.
const TOO_THICK: f64 = 2.5;
/// How much of one layer has to be that thick. A rounded short move is far below both.
const MIN_LINES_MM: f64 = 20.0;
const MIN_EXTRA_MM3: f64 = 2.0;
/// X and Y are printed to 3 decimals and E to 5, so a move can be this much longer, with this much less.
const XY_ROUNDING_MM: f64 = std::f64::consts::SQRT_2 * 0.001;
const E_ROUNDING_MM: f64 = 0.000005;

/// The lines of one head on one layer that are too thick.
#[derive(Clone, Copy, Default)]
struct Thick {
    lines_mm: f64,
    printed_mm3: f64,
    called_for_mm3: f64,
    /// First such line, the layer number people see, and the middle of that line.
    first: Option<(usize, usize, [f64; 3])>,
}

impl Thick {
    fn counts(&self) -> bool {
        self.lines_mm >= MIN_LINES_MM && self.printed_mm3 - self.called_for_mm3 >= MIN_EXTRA_MM3
    }
}

#[derive(Default)]
pub(super) struct Beads {
    width_mm: Option<f64>,
    height_mm: Option<f64>,
    layer: [Thick; 4],
    /// The first layer that fails on each head, and how many do.
    over: [Option<(Thick, usize)>; 4],
    /// A layer marker ended the brim's label, and the slicer has not named the next feature yet.
    /// Orca can leave that out, so these lines count like any other.
    pub(super) unnamed_after_brim: bool,
}

impl Beads {
    /// `;WIDTH:` and `;HEIGHT:` as Orca writes them, only when the value changes. So a value holds
    /// until the next one, across roles and layers. `; layer_height = 0.2` is a setting, not a label.
    pub(super) fn label(&mut self, comment: &str) {
        let Some((key, value)) = comment.split_once(':') else {
            return;
        };
        let key = key.trim();
        let slot = if key.eq_ignore_ascii_case("WIDTH") {
            &mut self.width_mm
        } else if key.eq_ignore_ascii_case("HEIGHT") {
            &mut self.height_mm
        } else {
            return;
        };
        *slot = value
            .trim()
            .parse()
            .ok()
            .filter(|mm: &f64| mm.is_finite() && *mm > 0.0);
    }

    /// Area of a line with round sides. A bridge line has equal width and height, which makes a circle.
    fn called_for_mm2(&self) -> Option<f64> {
        let (width, height) = (self.width_mm?, self.height_mm?);
        let area = height * (width - height * (1.0 - std::f64::consts::FRAC_PI_4));
        (area > 0.0).then_some(area)
    }

    fn end_layer(&mut self) {
        for (layer, over) in std::mem::take(&mut self.layer).iter().zip(&mut self.over) {
            if layer.counts() {
                over.get_or_insert((*layer, 0)).1 += 1;
            }
        }
    }
}

impl Replay {
    /// Weigh one moving line of the part, its support or its brim. The prime tower, tool changes and
    /// start G-code push out what they need to, whatever their labels say.
    pub(super) fn note_bead(&mut self, line_no: usize, m: &Move, length_mm: f64) {
        let Some(area) = self.called_for_mm2() else {
            return;
        };
        let printed = (m.net_deposition_e - E_ROUNDING_MM).max(0.0) * FILAMENT_175_AREA_MM2;
        let called_for = area * (length_mm + XY_ROUNDING_MM);
        if printed <= TOO_THICK * called_for {
            return;
        }
        let shown_layer = self.recorder.as_ref().map_or(self.current_layer, |r| {
            r.current_layer_number(self.current_layer)
        });
        let thick = &mut self.beads.layer[self.active_phys_tool];
        thick.lines_mm += length_mm;
        thick.printed_mm3 += printed;
        thick.called_for_mm3 += called_for;
        thick.first.get_or_insert((
            line_no,
            shown_layer,
            [(m.sx + m.nx) * 0.5, (m.sy + m.ny) * 0.5, m.nz],
        ));
    }

    /// `note_bead` does nothing for a line with at most this much plastic for each mm of its way.
    pub(super) fn too_thick_mm2(&self) -> f64 {
        self.called_for_mm2()
            .map_or(f64::INFINITY, |area| TOO_THICK * area)
    }

    /// The area the slicer's labels give the current lines, where they are to be weighed at all.
    fn called_for_mm2(&self) -> Option<f64> {
        let judged = match self.deposited_feature() {
            features::FeatureKind::Other => self.beads.unnamed_after_brim,
            features::FeatureKind::PrimeTower | features::FeatureKind::Unclassified => false,
            _ => true,
        };
        if self.in_tower || self.tower_block || self.awaiting_role || !judged {
            return None;
        }
        self.beads.called_for_mm2()
    }

    pub(super) fn end_bead_layer(&mut self) {
        self.beads.end_layer();
    }

    /// One finding for each head, at its first bad layer, with the number of layers as its count.
    pub(super) fn finish_beads(&mut self) {
        self.beads.end_layer();
        for (tool, over) in std::mem::take(&mut self.beads.over).into_iter().enumerate() {
            let Some((thick, layers)) = over else {
                continue;
            };
            let Some((line, layer, [x, y, z])) = thick.first else {
                continue;
            };
            let more = match layers {
                1 => String::new(),
                2 => " One more layer has the same fault.".into(),
                n => format!(" {} more layers have the same fault.", n - 1),
            };
            let detail = format!(
                "T{tool} prints layer {layer} (Z {z:.2} mm) with {:.1} times the plastic its line width and height call for: {:.1} mm^3 instead of {:.1}.{more} In Orca, check the flow ratio of this filament and any custom G-code or height range at that layer, then slice and export again.",
                thick.printed_mm3 / thick.called_for_mm3,
                thick.printed_mm3,
                thick.called_for_mm3,
            );
            // That layer is over, so the usual per-line marker cannot place this finding.
            if let Some(recorder) = self.recorder.as_mut() {
                recorder.push_marker(toolpath::ViolationMarker {
                    line,
                    layer,
                    x_mm: x,
                    y_mm: y,
                    z_mm: z,
                    code: "LAYER_FLOW_EXCESS".into(),
                    head: tool + 1,
                    heater: None,
                    limit_c: None,
                    detail: detail.clone(),
                    snippet: String::new(),
                    candidate_safe_feedrate_mm_min: None,
                });
            }
            push_repeated(
                &mut self.violations,
                line,
                "LAYER_FLOW_EXCESS",
                detail,
                layers,
            );
        }
    }
}
