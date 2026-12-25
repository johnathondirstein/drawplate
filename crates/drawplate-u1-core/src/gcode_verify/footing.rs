//! What a printed line lands on.

use super::*;

/// Lowest height at which a nozzle can still lay down a line, as a share of the layer height, and
/// never less than this many mm. In 892 sliced files no line was printed below its full layer height.
const LOWEST_SHARE: f64 = 0.25;
const LOWEST_MM: f64 = 0.05;

/// Most new filament the nozzle may push out on one spot of the part. Repaying a retraction is not
/// new filament. The most in 892 sliced files was 0.0001 mm.
const MOST_ON_ONE_SPOT_MM: f64 = 3.0;
/// Pushes closer together than this land on the same spot.
const SPOT_MM: f64 = 1.0;
/// Thickest line Klipper accepts, in squared nozzle widths. A move that leaves more than this along
/// its way is a push on one spot, however far its X and Y say it goes.
const THICKEST_LINE_NOZZLES2: f64 = 4.0;
/// X and Y are printed to 3 decimals, so a move can be this much longer than its text says.
const XY_ROUNDING_MM: f64 = std::f64::consts::SQRT_2 * 0.001;
/// A part line this close to the bed belongs to the first layer.
const FIRST_LAYER_TOP_MM: f64 = 0.45;

/// New filament a standing nozzle may push out after the end of the job. Less is a rounding leftover.
const MOST_AFTER_END_MM: f64 = 0.05;

/// The collision grid keeps only the top of each cell, so a layer hides what it was printed on, and
/// flat prints are checked without that grid. This coarser map also keeps the height below the top,
/// and works the same for every file.
const CELL_MM: f64 = 1.0;
const CELLS: usize = 280;
/// A line is looked at in steps of half a cell. One of more steps than this is over a metre long, so
/// it cannot fit the plate.
const LONG_LINE_STEPS: f64 = 2_048.0;
/// Steps of one line that are remembered, 8 mm of it.
const KEPT_STEPS: usize = 16;
/// So many steps go to such lines in one file, 16.7 km of them. A damaged `X99999999999999999999`
/// used to keep the check busy forever.
const MOST_LONG_STEPS: f64 = 33_554_432.0;
/// A line may lean this many cells sideways past what is under it.
const REACH_CELLS: usize = 2;
/// Widest gap over a raft or support that a file can ask for. That is the widest nozzle Drawplate
/// covers. A line that falls further than its own width is no longer pressed onto anything.
const WIDEST_SUPPORT_GAP_MM: f64 = 0.6;
/// Spiral vase turns and scarf ramps rise gradually across a single layer, while a real layer
/// underneath sits a full layer height below (never less than 0.04 mm).
const SAME_LAYER_SHARE: f64 = 0.18;
const MAX_SAME_LAYER_MM: f64 = 0.035;
/// Shorter layers say too little for a share to mean much.
const MIN_LAYER_MM: f64 = 5.0;
/// Between this and `MIN_LAYER_MM` a layer counts only when all of it hangs in the air and the file
/// calls none of it a bridge or overhang.
const MIN_FLOATING_MM: f64 = 1.0;
/// Share of a layer that may hang in the air. Bridges and overhangs are left out of the count when
/// the file labels them. The most in 1,169 sliced files that print fine was 0.084. A 30 mm box that
/// shifts 8 mm sideways reaches 0.25.
const AIR_SHARE: f64 = 0.2;
/// The same when the file does not say that overhang walls are labelled. A healthy bridge then has
/// two plain walls over open air. In 357 sliced files with that label taken out they reached 0.4993.
const AIR_SHARE_PLAIN_OVERHANGS: f64 = 0.5;
/// A line this many cells or fewer from what is under it can still lean on it, when the layer below
/// leans the same way. Further out, layer after layer, nothing holds.
const CLOSE_CELLS: usize = 1;
/// So many layers in a row with more than `LOOSE_SHARE` of them out of that reach have come loose.
/// A bridge does this for one layer, and the next layer rests on it.
/// None of 1,138 healthy slices reached 0.15, nor did 99 of them with their overhang labels taken out
/// reach 0.3. A hollow box that steps 2 mm sideways on every layer is near 0.46.
const LOOSE_LAYERS: usize = 3;
const LOOSE_SHARE: f64 = 0.3;
/// Without labels a bridge looks like any other line, so only a layer that touches nothing counts.
const AIR_SHARE_UNLABELLED: f64 = 0.95;

/// The first line of a layer that hangs in the air.
#[derive(Clone, Copy)]
struct AirLine {
    line: usize,
    tool: usize,
    at_mm: [f64; 3],
    gap_mm: f64,
    /// Share of the layer in the air, once the layer is complete.
    share: f64,
    shown_layer: usize,
}

/// Lines that wait for their exact length. This takes 0.4 MB.
const MOST_WAITING: usize = 16_384;

/// The length of the printed lines, added up step by step. The exact length of a line takes long to work
/// out, and a layer with nothing in the air only has to know whether it is more than a few mm. So the
/// lines wait here until the sum itself is needed.
#[derive(Default)]
struct Printed {
    mm: f64,
    /// X and Y from start to end, and the number of steps.
    waiting: Vec<[f64; 3]>,
    /// Length of the waiting lines, give or take a rounding.
    about_mm: f64,
}

impl Printed {
    #[inline(always)]
    fn add(&mut self, dx: f64, dy: f64, steps: f64, about_mm: f64) {
        if self.waiting.len() == MOST_WAITING {
            self.exact_mm();
        }
        self.waiting.push([dx, dy, steps]);
        self.about_mm += about_mm;
    }

    fn exact_mm(&mut self) -> f64 {
        for [dx, dy, steps] in self.waiting.drain(..) {
            let step_mm = dx.hypot(dy) / steps;
            for _ in 0..steps as usize {
                self.mm += step_mm;
            }
        }
        self.about_mm = 0.0;
        self.mm
    }

    /// `self.exact_mm() >= mm`
    fn reaches(&mut self, mm: f64) -> bool {
        let about = self.mm + self.about_mm;
        if (about - mm).abs() > 1e-3 {
            about >= mm
        } else {
            self.exact_mm() >= mm
        }
    }
}

#[derive(Default)]
struct Layer {
    printed: Printed,
    air_mm: f64,
    first: Option<AirLine>,
    /// Printed out of `CLOSE_CELLS` of everything below, and the first such line.
    loose_mm: f64,
    first_loose: Option<AirLine>,
    /// Some of the layer is labelled as a bridge or overhang.
    bridged: bool,
}

#[derive(Default)]
pub(super) struct Footing {
    /// Everything printed.
    printed: Tops,
    /// Rafts and supports alone. They are meant to stay a gap below the part.
    supports: Tops,
    /// `;LAYER_CHANGE` count and `CURRENT_LAYER` of `layer`.
    key: (usize, Option<usize>),
    layer: Layer,
    /// Lines of a new head the slicer has not named yet. They count unless they turn out a purge.
    unnamed: Layer,
    /// Layers in a row that came loose, and the first line of them.
    loose: Option<(AirLine, usize)>,
    /// The first layer printed in the air, and how many there are.
    in_air: Option<(AirLine, usize)>,
    /// `Some` in a file that finishes a part already on the bed: the height it starts at.
    carries_on_from: Option<Option<f64>>,
    /// New filament pushed out since the last printed line, and where.
    spot: Option<([f64; 2], f64)>,
    /// Pushes near the bed on layer 1 before any of the part is there: where, how much, which line and
    /// tool. The part may still be printed through one.
    early: Vec<([f64; 3], f64, usize, usize)>,
    /// New filament pushed out by a standing nozzle since the job ended.
    pushed_after_end_mm: f64,
    /// The slicer labels the current line as a bridge or overhang, which is meant to cross air.
    pub(super) crosses_air: bool,
    /// Steps spent on lines longer than the plate.
    long_steps: f64,
}

fn blob_detail(tool: usize, mm: f64) -> String {
    format!(
        "T{tool} pushes out {mm:.1} mm of filament while it stands still over the part. That leaves a blob the nozzle can hit or drag. Purge on the prime tower or beside the part instead."
    )
}

/// `[top, height below the top]` per cell. Zero is the bed.
#[derive(Default)]
struct Tops(Vec<[f32; 2]>);

impl Tops {
    fn cell(mm: f64) -> usize {
        ((mm / CELL_MM).max(0.0) as usize).min(CELLS - 1)
    }

    fn cell_at(x: f64, y: f64) -> usize {
        Self::cell(y) * CELLS + Self::cell(x)
    }

    #[inline(always)]
    fn is_new_top(top: f32, z: f32, same_mm: f32) -> bool {
        if top <= 0.0 {
            z > 1e-4
        } else {
            z > top + same_mm
        }
    }

    #[inline(always)]
    fn height_below([top, under]: [f32; 2], z: f32, same_mm: f32) -> f32 {
        let hides = |h: f32| h > 0.0 && Self::is_new_top(h, z, same_mm);
        if hides(top) {
            top
        } else if hides(under) {
            under
        } else {
            0.0
        }
    }

    /// `below` for one cell only.
    fn straight_below(&self, cell: usize, z: f64, same_mm: f32) -> f64 {
        self.0
            .get(cell)
            .map_or(0.0, |&pair| Self::height_below(pair, z as f32, same_mm))
            .into()
    }

    /// The highest plastic (or the bed) that is lower than `z` by more than `same_mm`, at most
    /// `reach` cells from `(x, y)`.
    fn below(&self, reach: usize, [x, y, z]: [f64; 3], same_mm: f32) -> f64 {
        let around = |c: usize| c.saturating_sub(reach)..=(c + reach).min(CELLS - 1);
        let (cx, cy) = (Self::cell(x), Self::cell(y));
        let z = z as f32;
        around(cy)
            .flat_map(|row| around(cx).map(move |column| row * CELLS + column))
            .map(|i| {
                self.0
                    .get(i)
                    .map_or(0.0, |&pair| Self::height_below(pair, z, same_mm))
            })
            .fold(0.0, f32::max)
            .into()
    }

    fn make_room(&mut self) {
        if self.0.is_empty() {
            self.0.resize(CELLS * CELLS, [0.0; 2]);
        }
    }

    fn raise(&mut self, cell: usize, z: f64, same_mm: f32) {
        self.make_room();
        let cell = &mut self.0[cell];
        let z = z as f32;
        if Self::is_new_top(cell[0], z, same_mm) {
            *cell = [z, cell[0]];
        }
    }
}

impl Footing {
    /// The nozzle pushed out filament on one spot and has not left it yet.
    pub(super) fn follows_a_push(&self) -> bool {
        self.spot.is_some()
    }

    /// Where the current line counts.
    fn current(&mut self, unnamed: bool) -> &mut Layer {
        if unnamed {
            &mut self.unnamed
        } else {
            &mut self.layer
        }
    }

    /// The unnamed lines of a new head were part of the model, or a purge.
    pub(super) fn settle_unnamed(&mut self, is_model: bool) {
        let mut unnamed = std::mem::take(&mut self.unnamed);
        let used = unnamed.printed.mm != 0.0 || !unnamed.printed.waiting.is_empty();
        if is_model && used {
            let layer = &mut self.layer;
            layer.printed.exact_mm();
            layer.printed.mm += unnamed.printed.exact_mm();
            layer.air_mm += unnamed.air_mm;
            layer.loose_mm += unnamed.loose_mm;
            layer.first = layer.first.or(unnamed.first);
            layer.first_loose = layer.first_loose.or(unnamed.first_loose);
        }
    }
}

impl Replay {
    /// Record a printed line, and how much of it has nothing close below. `from` is where the new
    /// plastic starts.
    pub(super) fn track_footing(&mut self, line_no: usize, from: [f64; 3], to: [f64; 3]) {
        let of_part = (!self.saw_startup_context || self.in_body_after_startup)
            && !self.tower_block
            && !self.in_excluded_feature_type;
        let is_part = of_part && !self.footing.crosses_air;
        let key = (self.current_layer, self.stats_layer);
        if of_part && key != self.footing.key {
            self.end_layer_footing();
            self.footing.key = key;
        }
        self.footing.layer.bridged |= of_part && self.footing.crosses_air;
        if of_part && !self.footing.early.is_empty() {
            self.check_early_pushes(from, to);
        }
        let already_there = self
            .footing
            .carries_on_from
            .as_mut()
            .map_or(0.0, |z| *z.get_or_insert(from[2]));
        let is_support = !self.tower_block
            && !self.awaiting_role
            && matches!(
                self.current_feature,
                features::FeatureKind::SupportBody | features::FeatureKind::SupportInterface
            );
        let judged = is_part.then_some(already_there);
        if !self.track_flat_line(line_no, from, to, judged, is_support) {
            self.track_any_line(line_no, from, to, judged, is_support);
        }
    }

    /// One layer below, plus the gap slicers leave over supports.
    fn footing_reach(&self) -> f64 {
        (2.0 * self.layer_height).max(self.layer_height + 0.3) + 0.05
    }

    /// Height step within which two adjacent points belong to the same spiral turn or ramp rather
    /// than a separate layer below.
    #[inline(always)]
    fn same_layer_mm(&self) -> f32 {
        (SAME_LAYER_SHARE * self.layer_height).clamp(1e-4, MAX_SAME_LAYER_MM) as f32
    }

    /// `track_any_line` in one pass, for a level line of ordinary length. `false` for any other.
    /// `judged` is the height that is already there, for a line whose footing counts.
    #[inline(always)]
    fn track_flat_line(
        &mut self,
        line_no: usize,
        from: [f64; 3],
        to: [f64; 3],
        judged: Option<f64>,
        is_support: bool,
    ) -> bool {
        let (dx, dy, z) = (to[0] - from[0], to[1] - from[1], from[2]);
        // `hypot` decides how long the line is, but takes long to answer. This differs from it in the
        // last bits only, so away from a whole number both round up to the same count.
        let about = (dx * dx + dy * dy).sqrt() / (0.5 * CELL_MM);
        let steps = about.ceil();
        let clear = steps - about > 1e-6 && about - (steps - 1.0) > 1e-6;
        if !clear || steps > LONG_LINE_STEPS || to[2] != z {
            return false;
        }
        let count = steps as usize;
        let reach = self.footing_reach();
        let top_z = z as f32;
        let same_mm = self.same_layer_mm();
        self.footing.printed.make_room();
        for i in 0..count {
            let t = (i as f64 + 0.5) / steps;
            let (x, y) = (from[0] + t * dx, from[1] + t * dy);
            let cell = Tops::cell_at(x, y);
            let [top, under] = self.footing.printed.0[cell];
            // Straight down settles nearly every line, and is much cheaper than looking around.
            let below = f64::from(Tops::height_below([top, under], top_z, same_mm));
            if let Some(already_there) = judged
                && z - below.max(already_there) > reach
            {
                let step_mm = dx.hypot(dy) / steps;
                self.look_around(line_no, [x, y, z], already_there, step_mm);
            }
            // The steps after this one must not see what this one adds, and they do not: a new top hides
            // itself from its own height, and leaves the old one in sight under it.
            let higher = Tops::is_new_top(top, top_z, same_mm);
            // Always written. Nobody can guess whether a step enters a new cell, the processor included.
            self.footing.printed.0[cell] = [
                if higher { top_z } else { top },
                if higher { top } else { under },
            ];
        }
        if is_support {
            for i in 0..count {
                let t = (i as f64 + 0.5) / steps;
                let cell = Tops::cell_at(from[0] + t * dx, from[1] + t * dy);
                self.footing.supports.raise(cell, z, same_mm);
            }
        }
        if judged.is_some() {
            let layer = self.footing.current(self.awaiting_role);
            layer.printed.add(dx, dy, steps, about * (0.5 * CELL_MM));
        }
        true
    }

    /// Looks at the whole line first and adds it to the map afterwards.
    #[inline(never)]
    fn track_any_line(
        &mut self,
        line_no: usize,
        from: [f64; 3],
        to: [f64; 3],
        judged: Option<f64>,
        is_support: bool,
    ) {
        let reach = self.footing_reach();
        let same_mm = self.same_layer_mm();
        let span: [f64; 3] = std::array::from_fn(|k| to[k] - from[k]);
        let length = span[0].hypot(span[1]);
        let mut steps = (length / (0.5 * CELL_MM)).ceil().max(1.0);
        if steps > LONG_LINE_STEPS {
            let left = MOST_LONG_STEPS - self.footing.long_steps;
            steps = steps.min(left.max(LONG_LINE_STEPS));
            self.footing.long_steps += steps;
        }
        let step_mm = length / steps;
        let at = |i: usize| {
            let t = (i as f64 + 0.5) / steps;
            std::array::from_fn(|k| from[k] + t * span[k])
        };
        let count = steps as usize;
        // Most lines are short. Their steps are worked out once and used twice.
        let mut kept = [(0, 0.0); KEPT_STEPS];
        let kept = kept.get_mut(..count);
        let step = |i: usize| {
            let [x, y, z] = at(i);
            (Tops::cell_at(x, y), z)
        };
        let kept = kept.map(|kept| {
            for (i, slot) in kept.iter_mut().enumerate() {
                *slot = step(i);
            }
            &*kept
        });
        let step = |i: usize| kept.map_or_else(|| step(i), |kept| kept[i]);
        if let Some(already_there) = judged {
            let layer = self.footing.current(self.awaiting_role);
            layer.printed.add(span[0], span[1], steps, length);
            for i in 0..count {
                let (cell, z) = step(i);
                // Straight down settles nearly every line, and is much cheaper than looking around.
                let below = self.footing.printed.straight_below(cell, z, same_mm);
                if z - below.max(already_there) > reach {
                    self.look_around(line_no, at(i), already_there, step_mm);
                }
            }
        }
        // This has to wait until the whole line was looked at.
        for i in 0..count {
            let (cell, z) = step(i);
            self.footing.printed.raise(cell, z, same_mm);
            if is_support {
                self.footing.supports.raise(cell, z, same_mm);
            }
        }
    }

    /// Nothing is close straight below this step of a line. Count it as loose or in the air unless
    /// something beside it holds it.
    #[inline(never)]
    fn look_around(
        &mut self,
        line: usize,
        here: [f64; 3],
        already_there: f64,
        step_mm: f64,
    ) {
        let (reach, layer, same_mm) = (
            self.footing_reach(),
            self.current_layer,
            self.same_layer_mm(),
        );
        // Right above a raft or support the file's own gap counts too, when it is wider.
        let over_support =
            self.layer_height + self.declared.support_gap_mm.min(WIDEST_SUPPORT_GAP_MM) + 0.05;
        let footing = &mut self.footing;
        let gap_to = |cells: usize| {
            here[2] - footing.printed.below(cells, here, same_mm).max(already_there)
        };
        let (close, gap) = (gap_to(CLOSE_CELLS), gap_to(REACH_CELLS));
        if close <= reach {
            return;
        }
        let top = footing.supports.below(REACH_CELLS, here, same_mm);
        if top > 0.0 && here[2] - top <= over_support {
            return;
        }
        let recorder = self.recorder.as_ref();
        let shown_layer = recorder.map_or(layer, |r| r.current_layer_number(layer));
        let tool = self.active_phys_tool;
        let air_line = |gap_mm| AirLine {
            line,
            tool,
            at_mm: here,
            gap_mm,
            share: 0.0,
            shown_layer,
        };
        let layer = footing.current(self.awaiting_role);
        layer.loose_mm += step_mm;
        layer.first_loose.get_or_insert_with(|| air_line(close));
        if gap > reach {
            layer.air_mm += step_mm;
            layer.first.get_or_insert_with(|| air_line(gap));
        }
    }

    /// Keep the layer that just ended if most of it was printed in the air.
    fn end_layer_footing(&mut self) {
        let Layer {
            mut printed,
            air_mm,
            first,
            loose_mm,
            first_loose,
            bridged,
        } = std::mem::take(&mut self.footing.layer);
        if first_loose.is_none() {
            // All of it rests on something. Then only a layer too short to judge changes nothing.
            if printed.reaches(MIN_LAYER_MM) {
                self.footing.loose = None;
            }
            return;
        }
        let printed_mm = printed.exact_mm();
        let limit = match (self.saw_role, self.declared.labels_overhangs) {
            (false, _) => AIR_SHARE_UNLABELLED,
            (true, false) => AIR_SHARE_PLAIN_OVERHANGS,
            (true, true) => AIR_SHARE,
        };
        let floats = if printed_mm >= MIN_LAYER_MM {
            air_mm > limit * printed_mm
        } else {
            printed_mm >= MIN_FLOATING_MM && !bridged && air_mm >= printed_mm - 1e-6
        };
        if printed_mm >= MIN_LAYER_MM {
            let share = loose_mm / printed_mm;
            self.footing.loose = first_loose.filter(|_| share > LOOSE_SHARE).map(|line| {
                let (first, layers) = self.footing.loose.unwrap_or((AirLine { share, ..line }, 0));
                (first, layers + 1)
            });
        }
        if let Some(line) = first
            && floats
        {
            let share = air_mm / printed_mm;
            let (_, layers) = self
                .footing
                .in_air
                .get_or_insert((AirLine { share, ..line }, 0));
            *layers += 1;
        } else if let Some((line, run)) = self.footing.loose
            && printed_mm >= MIN_LAYER_MM
            && run >= LOOSE_LAYERS
        {
            let (_, layers) = self
                .footing
                .in_air
                .get_or_insert((line, LOOSE_LAYERS - 1));
            *layers += 1;
        }
    }

    /// The part is printed through a push that came before it.
    fn check_early_pushes(&mut self, from: [f64; 3], to: [f64; 3]) {
        if from[2].min(to[2]) > FIRST_LAYER_TOP_MM {
            self.footing.early.clear();
            return;
        }
        let hit = self.footing.early.iter().position(|&([x, y, _], mm, ..)| {
            let near = dist_sq_point_to_segment(x, y, from[0], from[1], to[0], to[1]);
            mm > MOST_ON_ONE_SPOT_MM && near <= SPOT_MM * SPOT_MM
        });
        if let Some(hit) = hit {
            let (at, mm, line, tool) = self.footing.early.swap_remove(hit);
            self.report_blob(line, tool, mm);
            let detail = blob_detail(tool, mm);
            let layer = self
                .recorder
                .as_ref()
                .map_or(1, |r| r.current_layer_number(self.current_layer));
            self.mark_finding(line, layer, at, tool, "BLOB_ON_PART", detail);
        }
    }

    /// Put a finding on the map that the current line did not cause.
    fn mark_finding(
        &mut self,
        line: usize,
        layer: usize,
        [x_mm, y_mm, z_mm]: [f64; 3],
        tool: usize,
        code: &str,
        detail: String,
    ) {
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.push_marker(toolpath::ViolationMarker {
                line,
                layer,
                x_mm,
                y_mm,
                z_mm,
                code: code.into(),
                head: tool + 1,
                heater: None,
                limit_c: None,
                detail,
                snippet: String::new(),
                candidate_safe_feedrate_mm_min: None,
            });
        }
    }

    fn report_blob(&mut self, line_no: usize, tool: usize, mm: f64) {
        push_violation(
            &mut self.violations,
            line_no,
            "BLOB_ON_PART",
            blob_detail(tool, mm),
        );
    }

    /// Report layers printed in the air. The settings that show a file was sliced come after its
    /// moves, so this waits for the end of the file. A loose test path has nothing below it to miss.
    pub(super) fn finish_footing(&mut self) {
        self.footing.settle_unnamed(true);
        self.end_layer_footing();
        let Some((first, layers)) = self
            .footing
            .in_air
            .take()
            .filter(|_| self.has_slicer_context())
        else {
            return;
        };
        let AirLine {
            line,
            tool,
            at_mm,
            gap_mm,
            share,
            shown_layer,
        } = first;
        let detail = format!(
            "T{tool} prints at Z {:.2} mm with nothing under it for {gap_mm:.2} mm. {:.0}% of this layer hangs in the air, so it has nothing to stick to. Look for a wrong offset, such as SET_GCODE_OFFSET or G92, or for missing layers, then slice and export again.",
            at_mm[2],
            100.0 * share
        );
        // That line is over, so the usual per-line marker cannot place this finding.
        self.mark_finding(
            line,
            shown_layer,
            at_mm,
            tool,
            "PRINTS_IN_AIR",
            detail.clone(),
        );
        push_repeated(&mut self.violations, line, "PRINTS_IN_AIR", detail, layers);
    }

    /// A file that homes is an ordinary print that starts on an empty bed, so a finish-part line in
    /// it means nothing, wherever it stands.
    pub(super) fn note_homed(&mut self) {
        self.homed = true;
        self.footing.carries_on_from = None;
    }

    /// `;` lines that say a part is already on the bed. Such a file never homes.
    pub(super) fn note_finish_marker(&mut self, raw: &str) {
        if !self.homed && raw.trim_end() == crate::finish_the_part::FINISH_MARKER {
            self.footing.carries_on_from = Some(None);
        }
    }

    /// Whether model plastic at height `z` on layer `layer` sticks to the bed. A file that finishes
    /// a part starts its layer count on top of that part, so only its height can tell.
    pub(super) fn touches_bed(&self, layer: usize, z: f64) -> bool {
        let low = z <= FIRST_LAYER_TOP_MM;
        let ordinary = self.footing.carries_on_from.is_none()
            && (layer <= 1 || (self.current_layer < 2 && low));
        ordinary || (self.footing.carries_on_from.is_some() && low) || self.new_part_on_bed(z)
    }

    /// `command` ends the print or lets go of the motors. That only matters once part of the model
    /// is printed.
    pub(super) fn note_job_end(&mut self, command: &str, line_no: usize, effect: &'static str) {
        if self.last_model_layer.is_some() && self.job_end.is_none() {
            self.job_end = Some((line_no, command.to_owned(), effect));
        }
    }

    /// Report once when the file goes on printing after its own end. What it prints there does not
    /// matter: a support, a brim or the tower needs a hot nozzle and a known position too.
    fn check_job_open(&mut self, line_no: usize) {
        if let Some((line, command, effect)) = self.job_end.take() {
            push_violation(
                &mut self.violations,
                line_no,
                "PRINTS_AFTER_JOB_END",
                format!(
                    "{command} on line {line} {effect}, but the file goes on printing after it. Remove that line, or slice and export again."
                ),
            );
        }
    }

    /// The nozzle stands over the part and pushes out new filament.
    fn push_on_spot(&mut self, line_no: usize, new_mm: f64, [x, y]: [f64; 2]) {
        let before = self
            .footing
            .spot
            .filter(|([u, v], _)| (x - u).hypot(y - v) <= SPOT_MM)
            .map_or(0.0, |(_, mm)| mm);
        let total = before + new_mm;
        self.footing.spot = Some(([x, y], total));
        if before <= MOST_ON_ONE_SPOT_MM && total > MOST_ON_ONE_SPOT_MM {
            self.report_blob(line_no, self.active_phys_tool, total);
        }
    }

    /// Layer 1, near the bed, away from the tower, and nothing of the part is there yet.
    fn push_before_part(&mut self, line_no: usize, new_mm: f64, [x, y, z]: [f64; 3]) {
        /// More separate places than any start-up has. Further ones are not followed.
        const MOST_PLACES: usize = 32;
        let known = self.pos_x_known && self.pos_y_known && self.pos_z_known;
        if self.current_layer != 1
            || self.last_model_layer.is_some()
            || self.in_tower
            || self.tower_block
            || !known
            || z > FIRST_LAYER_TOP_MM
        {
            return;
        }
        let tool = self.active_phys_tool;
        let early = &mut self.footing.early;
        if let Some((_, mm, line, by)) = early
            .iter_mut()
            .find(|([u, v, _], ..)| (x - u).hypot(y - v) <= SPOT_MM)
        {
            *mm += new_mm;
            (*line, *by) = (line_no, tool);
        } else if early.len() < MOST_PLACES {
            early.push(([x, y, z], new_mm, line_no, tool));
        }
    }

    /// Something of the part is under the nozzle, or it is about to print the part's first layer.
    fn stands_on_part(&self, [x, y, z]: [f64; 3]) -> bool {
        if self.in_tower || self.tower_block || !self.pos_x_known || !self.pos_y_known {
            return false;
        }
        let first_layer = self.current_layer == 1
            && self.current_feature.is_model()
            && !self.awaiting_role
            && self.pos_z_known
            && z <= FIRST_LAYER_TOP_MM;
        first_layer
            || (self.last_model_layer.is_some()
                && self
                    .footing
                    .printed
                    .below(REACH_CELLS, [x, y, f64::INFINITY], 0.0)
                    > 0.0)
    }

    /// Checks every command that pushes out new filament, before the move is recorded. `length_mm`
    /// is the way over the plate, which for a full circle is not the distance between its ends.
    pub(super) fn check_landing(
        &mut self,
        line_no: usize,
        new_mm: f64,
        length_mm: f64,
        from: [f64; 3],
        to: [f64; 3],
        policy: &U1GcodeVerifyPolicy,
    ) {
        let moves = length_mm > 1e-5;
        // A slope that starts at the plate and rises is fine, so its higher end counts. On the way
        // down, or up from inside the plate, the lower end is where the nozzle scrapes.
        let rises = to[2] >= from[2] && from[2] >= policy.bed_min_z - FLOAT_BOUNDARY_EPS_MM;
        let lands_at = if rises { to[2] } else { from[2].min(to[2]) };
        let height = lands_at - policy.bed_min_z;
        // Without a comment above the moves, the settings at the end of the file still say it.
        let layer_height = if self.layer_height_known {
            self.layer_height
        } else {
            self.declared
                .height_of_layer(self.current_layer)
                .unwrap_or(self.layer_height)
        };
        let floor = (LOWEST_SHARE * layer_height).max(LOWEST_MM);
        if (moves || to[2] < from[2])
            && self.pos_z_known
            && height + FLOAT_BOUNDARY_EPS_MM < floor
        {
            push_violation(
                &mut self.violations,
                line_no,
                "NOZZLE_ON_BED",
                format!(
                    "T{} prints at Z {height:.2} mm, but this layer is {layer_height:.2} mm high. The nozzle would scrape the plate and the filament has no room to come out. Look for a wrong Z offset, such as SET_GCODE_OFFSET, then slice and export again.",
                    self.active_phys_tool
                ),
            );
        }
        if moves {
            self.check_job_open(line_no);
        } else if self.job_end.is_some() {
            self.footing.pushed_after_end_mm += new_mm;
            if self.footing.pushed_after_end_mm > MOST_AFTER_END_MM {
                self.check_job_open(line_no);
            }
        }
        let nozzle_mm = policy.heads[self.active_phys_tool]
            .diameter_um
            .map_or(0.4, |um| f64::from(um) / 1000.0);
        let most_mm3 = THICKEST_LINE_NOZZLES2 * nozzle_mm.powi(2) * (length_mm + XY_ROUNDING_MM);
        if !moves || new_mm * FILAMENT_175_AREA_MM2 > most_mm3 {
            if self.stands_on_part(to) {
                self.push_on_spot(line_no, new_mm, [to[0], to[1]]);
            } else {
                self.push_before_part(line_no, new_mm, to);
            }
        } else if self
            .footing
            .spot
            .is_some_and(|([x, y], _)| length_mm > SPOT_MM || (to[0] - x).hypot(to[1] - y) > SPOT_MM)
        {
            self.footing.spot = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything the check remembers, to the bit.
    fn remembered(f: &mut Footing) -> String {
        let _ = (f.layer.printed.exact_mm(), f.unnamed.printed.exact_mm());
        let line = |l: Option<AirLine>| {
            l.map(|l| (l.line, l.tool, l.at_mm.map(f64::to_bits), l.gap_mm.to_bits(), l.shown_layer))
        };
        let layer = |l: &Layer| {
            let mm = [l.printed.mm, l.air_mm, l.loose_mm].map(f64::to_bits);
            (mm, line(l.first), line(l.first_loose))
        };
        let tops = |t: &Tops| t.0.iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>();
        let all = (layer(&f.layer), layer(&f.unnamed), tops(&f.supports));
        format!("{all:?} {:?}", tops(&f.printed))
    }

    /// `track_flat_line` relies on it: whatever is high enough to become the new top calls the old top
    /// hidden, however the two comparisons round.
    #[test]
    fn a_new_top_always_hides_the_old_one() {
        for same_mm in [1e-4_f32, 0.0144, 0.035] {
            let hides = |bits: u32| {
                let top = f32::from_bits(bits);
                let lowest_new = if top == 0.0 {
                    1e-4_f32.next_up()
                } else {
                    (top + same_mm).next_up()
                };
                assert!(Tops::is_new_top(top, lowest_new, same_mm), "{top} {lowest_new}");
                assert_eq!(
                    Tops::height_below([lowest_new, top], lowest_new, same_mm),
                    top,
                    "{top} {lowest_new} {same_mm}"
                );
            };
            (0..512.0_f32.to_bits()).step_by(997).for_each(hides);
            (0x3900_0000..0x3918_0000).for_each(hides);
        }
    }

    #[test]
    fn a_sum_that_waits_is_the_sum_to_the_bit() {
        for lines in [0, 1, 9, 10, 11, 3 * MOST_WAITING + 5] {
            let (mut printed, mut plain) = (Printed::default(), 0.0);
            for i in 0..lines {
                // Ten of these are 5 mm, to within their rounding.
                let (dx, dy) = (0.3, if i < 11 { 0.4 } else { f64::from(i as u32) * 1e-4 });
                printed.add(dx, dy, 3.0, (dx * dx + dy * dy).sqrt());
                (0..3).for_each(|_| plain += dx.hypot(dy) / 3.0);
            }
            for limit in [plain, plain.next_up(), plain + 0.01, plain - 0.01, MIN_LAYER_MM] {
                let mut asked = Printed { waiting: printed.waiting.clone(), ..printed };
                assert_eq!(asked.reaches(limit), plain >= limit, "{lines} {limit}");
            }
            assert_eq!(printed.exact_mm().to_bits(), plain.to_bits());
        }
    }

    #[test]
    fn one_pass_over_a_level_line_finds_what_two_passes_find() {
        let mut seed = 3_u64;
        let mut pick = |n: f64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 32) as f64 / u32::MAX as f64 * n
        };
        let new = || Replay::new(&U1GcodeVerifyPolicy::default(), Default::default(), false);
        let (mut one, mut two) = (new(), new());
        let same = f64::from(one.same_layer_mm());
        let (mut quick, mut z) = (0, 0.2);
        for i in 0..40_000 {
            // Small steps in height fall on both sides of `same_layer_mm()`.
            z = match i % 5 {
                0 => (z + same + (pick(4.0) - 2.0) * 1e-5) % 280.0,
                1 if i % 40 == 1 => pick(270.0),
                _ => z,
            };
            let from = [10.0 + pick(5.0), 10.0 + pick(5.0), z];
            let to = match i % 4 {
                0 => [from[0], from[1] + pick(3.0), z],
                1 => [from[0] + pick(3.0), from[1], z],
                2 => [from[0] + pick(6.0).round() * 0.5, from[1], z],
                _ => [from[0] + pick(9.0) - 4.5, from[1] + pick(9.0) - 4.5, z],
            };
            let (judged, support) = ((i % 7 != 0).then_some(0.0), i % 7 == 0);
            (one.awaiting_role, two.awaiting_role) = (i % 11 == 0, i % 11 == 0);
            if one.track_flat_line(i, from, to, judged, support) {
                two.track_any_line(i, from, to, judged, support);
                quick += 1;
            }
            if i % 400 == 0 {
                assert_eq!(remembered(&mut one.footing), remembered(&mut two.footing), "{i}");
            }
        }
        assert_eq!(remembered(&mut one.footing), remembered(&mut two.footing));
        let layer = &one.footing.layer;
        assert!(layer.air_mm > 0.0 && layer.printed.mm > layer.loose_mm);
        assert!(quick > 25_000, "{quick}");
    }

    /// One damaged coordinate used to hang the check. Many of them must not add up either.
    #[test]
    fn a_line_of_any_length_is_checked_in_bounded_time() {
        let start = "M83\nG28\nT0\nM109 S215\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X10 Y10 Z0.2 F600\n";
        let far = "G1 X99999999999999999999999 E1\nG1 X10 E1\n".repeat(500);
        let r = verify_u1_gcode(&format!("{start}{far}"), &U1GcodeVerifyPolicy::default());
        assert_eq!(r.verdict, "FAIL");
        assert_eq!(r.violation_counts_by_code["OUT_OF_ENVELOPE"], 1000);
    }
}
