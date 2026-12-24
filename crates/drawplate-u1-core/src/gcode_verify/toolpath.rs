use super::*;

/// Maximum packed 2D segments returned to the browser Canvas2D explorer.
/// Keeps peak memory bounded (< 5.1 MB Float32Array) and rendering at 60 FPS
/// even on multi-hundred-thousand-line 4-head G-code files.
pub const MAX_TOOLPATH_SEGMENTS: usize = 180_000;

/// Maximum clickable violation markers serialized in preview metadata.
pub const MAX_VIOLATION_MARKERS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViolationMarker {
    pub line: usize,
    pub layer: usize,
    pub x_mm: f64,
    pub y_mm: f64,
    pub z_mm: f64,
    pub code: String,
    pub head: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heater: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_c: Option<f64>,

    pub detail: String,
    pub snippet: String,
    pub candidate_safe_feedrate_mm_min: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolpathPreviewMeta {
    pub report: U1GcodeVerifyReport,
    pub layer_z_mm: Vec<f32>,
    pub layer_segment_offsets: Vec<u32>,
    /// Exact number of drawable moves in the file. `total_segments_seen` is the older name.
    #[serde(default)]
    pub total_segments: usize,
    pub total_segments_seen: usize,
    /// Moves kept in `segments`, never more than [`MAX_TOOLPATH_SEGMENTS`].
    pub retained_segments: usize,
    pub decimated: bool,
    pub markers: Vec<ViolationMarker>,
}

#[derive(Debug, Clone)]
pub struct ToolpathPreviewData {
    pub meta: ToolpathPreviewMeta,
    /// Packed stride-7 segments:
    /// `[x0, y0, x1, y1, head_index_0_to_3, flow_ratio, flag]`
    /// where `flag`: `0.0` = extrude, `1.0` = travel, `2.0` = violation.
    pub segments: Vec<f32>,
}

/// What a drawn move says about its layer's height. A later kind outranks an earlier one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Drawn {
    /// Still at the last layer's height, as when Orca crosses before it steps up.
    #[default]
    Travel,
    /// The start-up purge, or a prime tower that may lag behind the part.
    Aside,
    Part,
}

#[derive(Debug, Default)]
struct LayerBucket {
    z_mm: f32,
    /// Where `z_mm` comes from.
    height_from: Drawn,
    segments: Vec<[f32; 7]>,
}

#[derive(Debug)]
pub(super) struct ToolpathRecorder {
    layers: Vec<LayerBucket>,
    active_layer_idx: usize,
    last_auto_z: f64,
    total_segments_seen: usize,
    stored_segments: usize,
    stride: usize,
    non_violation_counter: usize,
    /// Above 1 only once violations alone exceed the cap.
    violation_stride: usize,
    violation_counter: usize,
    pub(super) markers: Vec<ViolationMarker>,
    pub(super) line_snippets: HashMap<usize, String>,
}

impl ToolpathRecorder {
    pub(super) fn new() -> Self {
        Self {
            layers: Vec::with_capacity(256),
            active_layer_idx: 0,
            last_auto_z: -1.0,
            total_segments_seen: 0,
            stored_segments: 0,
            stride: 1,
            non_violation_counter: 0,
            violation_stride: 1,
            violation_counter: 0,
            markers: Vec::new(),
            line_snippets: HashMap::new(),
        }
    }

    pub(super) fn current_layer_number(&self, current_layer: usize) -> usize {
        if current_layer > 0 {
            current_layer
        } else {
            self.active_layer_idx + 1
        }
    }

    pub(super) fn remember_line_snippet(&mut self, line_no: usize, raw: &str) {
        if self.line_snippets.len() < 128 {
            self.line_snippets
                .entry(line_no)
                .or_insert_with(|| trim_snippet(raw));
        }
    }

    pub(super) fn record_segment(
        &mut self,
        current_layer: usize,
        z_mm: f64,
        seg: [f32; 7],
        drawn: Drawn,
    ) {
        let is_extrude = drawn != Drawn::Travel;
        let is_violation = seg[6] >= 1.5;
        // Skip degenerate zero-length non-violation moves.
        if !is_violation && (seg[2] - seg[0]).abs() < 1e-4 && (seg[3] - seg[1]).abs() < 1e-4 {
            return;
        }
        // Clamp visual coordinates to generous bed margin so malformed moves never break Canvas scale.
        let mut s = seg;
        s[0] = s[0].clamp(-20.0, 300.0);
        s[1] = s[1].clamp(-20.0, 300.0);
        s[2] = s[2].clamp(-20.0, 300.0);
        s[3] = s[3].clamp(-20.0, 300.0);

        let target_idx = if current_layer > 0 {
            current_layer - 1
        } else {
            if is_extrude && z_mm.is_finite() && z_mm > 0.01 {
                if self.last_auto_z < 0.0 {
                    self.last_auto_z = z_mm;
                } else if z_mm > self.last_auto_z + 0.05 {
                    self.active_layer_idx += 1;
                    self.last_auto_z = z_mm;
                }
            }
            self.active_layer_idx
        };

        while self.layers.len() <= target_idx {
            self.layers.push(LayerBucket {
                z_mm: if z_mm.is_finite() { z_mm as f32 } else { 0.0 },
                height_from: Drawn::Travel,
                segments: Vec::new(),
            });
        }
        if is_extrude && z_mm.is_finite() && z_mm > 0.0 {
            let bucket = &mut self.layers[target_idx];
            if drawn > bucket.height_from
                || (drawn == bucket.height_from && (z_mm as f32) < bucket.z_mm)
            {
                bucket.z_mm = z_mm as f32;
                bucket.height_from = drawn;
            }
        }
        self.active_layer_idx = target_idx;
        self.total_segments_seen += 1;

        if !is_violation {
            self.non_violation_counter += 1;
            if self.stride > 1 && !self.non_violation_counter.is_multiple_of(self.stride) {
                return;
            }
        } else {
            self.violation_counter += 1;
            if self.violation_stride > 1
                && !self.violation_counter.is_multiple_of(self.violation_stride)
                && !self.layers[target_idx].segments.is_empty()
            {
                return;
            }
        }

        self.layers[target_idx].segments.push(s);
        self.stored_segments += 1;

        if self.stored_segments > MAX_TOOLPATH_SEGMENTS * 2 {
            self.compact_non_violations();
            if self.stored_segments > MAX_TOOLPATH_SEGMENTS + MAX_TOOLPATH_SEGMENTS / 2 {
                self.thin_all();
            }
        }
    }

    pub(super) fn push_marker(&mut self, marker: ViolationMarker) {
        if self.markers.len() >= MAX_VIOLATION_MARKERS {
            return;
        }
        // Avoid duplicate markers for the exact same (line, code).
        if self
            .markers
            .iter()
            .any(|m| m.line == marker.line && m.code == marker.code)
        {
            return;
        }
        self.markers.push(marker);
    }

    /// Draw the moves without any judgement of them.
    pub(super) fn forget_findings(&mut self) {
        self.markers.clear();
        for seg in self.layers.iter_mut().flat_map(|layer| &mut layer.segments) {
            // Slot 5 is the share of the flow limit, which only a deposit has.
            seg[6] = if seg[5] > 0.0 || seg[6] < 0.5 {
                0.0
            } else {
                1.0
            };
            seg[5] = 0.0;
        }
    }

    fn compact_non_violations(&mut self) {
        self.stride = self.stride.saturating_mul(2).max(2);
        let mut kept_total = 0usize;
        for bucket in &mut self.layers {
            let mut keep_idx = 0usize;
            bucket.segments.retain(|seg| {
                if seg[6] >= 1.5 {
                    true
                } else {
                    keep_idx += 1;
                    keep_idx % 2 == 1
                }
            });
            kept_total += bucket.segments.len();
        }
        self.stored_segments = kept_total;
    }

    /// Drops every other segment, violations included. Each layer keeps its first segment unless
    /// that frees nothing, so this always shrinks a preview of two segments or more.
    fn thin_all(&mut self) {
        self.violation_stride = self.violation_stride.saturating_mul(2);
        for per_layer in [true, false] {
            let before = self.stored_segments;
            let mut index = 0usize;
            let mut kept_total = 0usize;
            for bucket in &mut self.layers {
                if per_layer {
                    index = 0;
                }
                bucket.segments.retain(|_| {
                    index += 1;
                    index % 2 == 1
                });
                kept_total += bucket.segments.len();
            }
            self.stored_segments = kept_total;
            if kept_total < before {
                break;
            }
        }
    }

    pub(super) fn finish(mut self, report: U1GcodeVerifyReport) -> ToolpathPreviewData {
        // Ordinary moves go first. Violations are sampled only when they alone exceed the cap.
        while self.stored_segments > MAX_TOOLPATH_SEGMENTS {
            let before = self.stored_segments;
            self.compact_non_violations();
            if self.stored_segments == before {
                self.thin_all();
            }
        }

        // Backfill markers for any EOF/global violation (e.g. EXCESSIVE_TEMPERATURE on bed, PA_AUTHORITY_CONFLICT)
        // that did not emit during a line-level motion step, so every report violation is clickable.
        for v in &report.violations {
            if self.markers.len() >= MAX_VIOLATION_MARKERS {
                break;
            }
            if self
                .markers
                .iter()
                .any(|m| m.line == v.line && m.code == v.code)
            {
                continue;
            }
            let snippet = self.line_snippets.get(&v.line).cloned().unwrap_or_default();
            self.markers.push(ViolationMarker {
                line: v.line,
                layer: 1,
                x_mm: 135.0,
                y_mm: 135.0,
                z_mm: 0.2,
                code: v.code.clone(),
                head: v.toolhead.unwrap_or(0),
                heater: v.heater.clone(),
                limit_c: v.limit_c,
                detail: v.detail.clone(),
                snippet,
                candidate_safe_feedrate_mm_min: None,
            });
        }

        // Remove completely empty trailing layers unless the file had no segments at all.
        while self.layers.len() > 1 && self.layers.last().is_some_and(|l| l.segments.is_empty()) {
            self.layers.pop();
        }

        let mut layer_z_mm = Vec::with_capacity(self.layers.len());
        let mut layer_segment_offsets = Vec::with_capacity(self.layers.len() + 1);
        let mut segments = Vec::with_capacity(self.stored_segments * 7);
        let mut running = 0u32;
        layer_segment_offsets.push(0);

        for bucket in &self.layers {
            layer_z_mm.push(bucket.z_mm);
            for seg in &bucket.segments {
                segments.extend_from_slice(seg);
            }
            running = running.saturating_add(bucket.segments.len() as u32);
            layer_segment_offsets.push(running);
        }

        let retained_segments = running as usize;
        let decimated = retained_segments < self.total_segments_seen;

        ToolpathPreviewData {
            meta: ToolpathPreviewMeta {
                report,
                layer_z_mm,
                layer_segment_offsets,
                total_segments: self.total_segments_seen,
                total_segments_seen: self.total_segments_seen,
                retained_segments,
                decimated,
                markers: self.markers,
            },
            segments,
        }
    }
}

pub(super) fn trim_snippet(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::new();
    for ch in trimmed.chars().take(120) {
        out.push(ch);
    }
    out
}

pub(super) fn empty_preview_for_report(report: U1GcodeVerifyReport) -> ToolpathPreviewData {
    let markers = report
        .violations
        .iter()
        .take(MAX_VIOLATION_MARKERS)
        .map(|v| ViolationMarker {
            line: v.line,
            layer: 1,
            x_mm: 135.0,
            y_mm: 135.0,
            z_mm: 0.0,
            code: v.code.clone(),
            head: v.toolhead.unwrap_or(0),
            heater: v.heater.clone(),
            limit_c: v.limit_c,
            detail: v.detail.clone(),
            snippet: String::new(),
            candidate_safe_feedrate_mm_min: None,
        })
        .collect();
    ToolpathPreviewData {
        meta: ToolpathPreviewMeta {
            report,
            layer_z_mm: Vec::new(),
            layer_segment_offsets: vec![0],
            total_segments: 0,
            total_segments_seen: 0,
            retained_segments: 0,
            decimated: false,
            markers,
        },
        segments: Vec::new(),
    }
}
