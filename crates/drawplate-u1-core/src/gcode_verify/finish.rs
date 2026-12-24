use super::*;

/// From this many separate outer walls on layer 1, a plate without a brim gets a note.
const MANY_SMALL_PARTS: usize = 20;

/// What the replay knows about a file that a print log can be held against.
pub(crate) struct RunFacts {
    /// Highest bed temperature the file asks for.
    pub(crate) peak_bed_target_c: f64,
    /// The layer total the file tells the printer, when it says one thing.
    pub(crate) declared_layers: Option<usize>,
    /// Physical heads in the order the file uses them.
    pub(crate) head_order: Vec<u8>,
}

impl U1GcodeVerifyReport {
    /// Keep the peak target from the same replay, including commands outside Layer 1.
    pub(crate) fn verify_for_run_audit(
        gcode: &str,
        policy: &U1GcodeVerifyPolicy,
    ) -> (Self, RunFacts) {
        let file = FileSettings::read(gcode);
        let (policy, support) = policy.with_settings(&file);
        let mut replay = Replay::new(&policy, support, false);
        replay.read_declarations(file.text(), &policy);
        for (idx, raw) in gcode.lines().enumerate() {
            replay.total_lines = idx + 1;
            replay.process(raw, idx + 1, &policy);
        }
        let facts = RunFacts {
            peak_bed_target_c: replay
                .bed_temp_commands
                .iter()
                .map(|&(_, c)| c)
                .fold(0.0, f64::max),
            declared_layers: replay
                .declared_layers
                .first()
                .copied()
                .filter(|_| replay.declared_layers.len() == 1),
            head_order: replay.print_changes.order.clone(),
        };
        (replay.finish(&policy), facts)
    }
}

impl Replay {
    pub(super) fn finish_with_preview(
        mut self,
        policy: &U1GcodeVerifyPolicy,
    ) -> toolpath::ToolpathPreviewData {
        // The last layer needs the recorder to place its markers.
        self.finish_tower();
        self.finish_footing();
        self.finish_beads();
        let mut recorder = self
            .recorder
            .take()
            .unwrap_or_else(toolpath::ToolpathRecorder::new);
        if self.unsupported_nozzle_um(policy).is_some() {
            recorder.forget_findings();
        }
        let report = self.finish(policy);
        recorder.finish(report)
    }

    /// A nozzle declaration with explicit layer markers also identifies sliced jobs.
    /// Short flow probes can declare nozzles and materials without defining layers.
    pub(super) fn has_slicer_context(&self) -> bool {
        self.saw_slicer_config_headers
            || (self.declared_nozzles_mm.is_some()
                && (self.current_layer > 0 || self.stats_layer.is_some()))
    }

    /// The model names the machine. A preset is the owner's own label, so it only stands in for
    /// a missing model, as in `drawplate_3mf::sliced::inspect`.
    fn check_target_printer(&mut self) {
        let Some(line) = self.named_model.or(self.named_preset).flatten() else {
            return;
        };
        push_violation(
            &mut self.violations,
            line,
            "TARGET_PRINTER_MISMATCH",
            "This file names a different printer. Choose Snapmaker U1 in Orca and slice again."
                .into(),
        );
        // The first violation is the headline. Keep this one ahead of findings from later lines.
        let items = &mut self.violations.items;
        if let Some(finding) = items.pop_if(|v| v.code == "TARGET_PRINTER_MISMATCH") {
            let at = items
                .iter()
                .position(|v| v.line > line)
                .unwrap_or(items.len());
            items.insert(at, finding);
        }
    }

    /// Compare the file with its own layer count. No nozzle or material choice affects this.
    fn check_structure(&mut self) {
        let counted = self.current_layer;
        if let Some(&declared) = self.declared_layers.last().filter(|&&n| counted < n) {
            let end = if self.executable_block_open {
                " and has no end marker"
            } else {
                ""
            };
            push_violation(
                &mut self.violations,
                0,
                "PROGRAM_TRUNCATED",
                format!(
                    "The file declares {declared} layers but contains {counted}{end}. Export it again from the slicer."
                ),
            );
        } else if self.executable_block_open {
            push_violation(&mut self.violations, 0, "PROGRAM_TRUNCATED",
                "The slicer's executable block never ends, so the end of the print is missing. Export the file again.".into());
        }
        // A spiral ends with one more turn at its top height. Orca's header counts that turn as a
        // layer and its footer does not, so the footer is right too once the header matches.
        let heights = counted - self.repeated_heights.min(counted);
        let both_totals = self.declared_layers.contains(&counted);
        if let Some(&declared) = self
            .declared_layers
            .iter()
            .find(|&&n| n != counted && !(both_totals && n == heights))
        {
            push_violation(
                &mut self.violations,
                0,
                "LAYER_COUNT_MISMATCH",
                format!(
                    "The file declares {declared} layers but contains {counted} layer markers."
                ),
            );
        }
    }

    /// Orca can export a plate with a filament missing and still report success
    /// (Snapmaker/OrcaSlicer#1124). Its own usage header agrees with the damaged moves, but the
    /// prime tower stays. Orca builds that tower only for a planned filament change, or for a
    /// smooth timelapse. Idle spools never cause one, so a one-color print cannot match.
    fn check_dropped_heads(&mut self) {
        let incomplete = ["PROGRAM_TRUNCATED", "LAYER_COUNT_MISMATCH"]
            .iter()
            .any(|code| self.violations.counts.contains_key(*code));
        if incomplete {
            return;
        }
        let printed: Vec<usize> = (0..4).filter(|&h| self.heads[h].used).collect();
        if let [only] = printed[..]
            && self.toolchange_count == 0
            && self.tower_blocks > 0
            && self.declared.tower_means_two_filaments
        {
            push_violation(
                &mut self.violations,
                0,
                "MISSING_HEAD_DEPOSITION",
                format!(
                    "This file has a prime tower, but only Head {} prints. Orca builds that tower only when a plate changes filament, so another head's part of the print is probably missing. In Orca, check the colors in the sliced preview before printing.",
                    only + 1
                ),
            );
        }
        if printed.is_empty() {
            return;
        }
        for (tool, pairs) in self.used_logical_phys_pairs.iter().enumerate() {
            if self.declared.used[tool] && !pairs.contains(&true) {
                push_violation(
                    &mut self.violations,
                    0,
                    "MISSING_HEAD_DEPOSITION",
                    format!(
                        "The file says T{tool} uses filament, but T{tool} never prints. Slice the plate again."
                    ),
                );
            }
        }
    }

    /// Compare the filament the moves push out with the slicer's own total, counting the start-up
    /// pull-back as the slicer does. In files as the slicer wrote them the two differed by 0.5% at
    /// most, so a larger gap means the moves no longer match the slice. An `M221` the file's own
    /// settings ask for is no such gap. An extra length on restart is one when it adds up to more
    /// than the margin, declared or not. Each tool is held to the same margin on its own, so that one
    /// with too much cannot make up for another with too little.
    fn check_filament_amount(&mut self) {
        const MARGIN: f64 = 0.03;
        /// Less than this on one tool can be rounding. In 1,416 tools of healthy slices the two
        /// numbers were at most 0.02 mm apart once the start-up pull-back is counted.
        const TOOL_MARGIN_MM: f64 = 0.5;
        // Missing layers already explain missing filament.
        if self.violations.counts.contains_key("PROGRAM_TRUNCATED") {
            return;
        }
        let pushed = self.heads.iter().map(|h| h.deposited_mm3).sum::<f64>()
            / FILAMENT_175_AREA_MM2
            + self.start_repaid_mm
            + self.flow_factor_mm;
        // Without a clear total only the extra is judged, against what the moves themselves print.
        // A total that skips a tool which does print is not clear either.
        let skips_a_printed_tool = self
            .used_logical_phys_pairs
            .iter()
            .zip(self.declared.used_mm_missing)
            .any(|(heads, missing)| missing && heads.contains(&true));
        let declared = self
            .declared
            .used_mm
            .filter(|mm| *mm >= 1.0 && !skips_a_printed_tool);
        let declared = declared.unwrap_or(pushed);
        if declared <= 0.0 {
            return;
        }
        let extra = self.restart_extra_pushed_mm.iter().sum::<f64>();
        let off = pushed / declared - 1.0;
        let why = match self.unasked_flow_factor {
            Some((line, factor)) => format!("Line {line} sets the flow to {:.0}% with M221, and the slicer did not count that. Remove the line, or change the filament's flow ratio in Orca, then slice and export again.", factor * 100.0),
            None => "The file does not say why. A mix of M82 and M83, or a changed retraction, can do this. Slice and export it again.".into(),
        };
        if off.abs() > MARGIN {
            let word = if off > 0.0 { "more" } else { "less" };
            push_violation(
                &mut self.violations,
                0,
                "FILAMENT_AMOUNT_MISMATCH",
                format!(
                    "The slicer says this print uses {declared:.1} mm of filament, but the moves in the file push out {pushed:.1} mm, {:.1}% {word}. {why}",
                    off.abs() * 100.0
                ),
            );
        } else if extra / declared > MARGIN {
            // Judged on its own. Added to `pushed`, it could hide behind lines that are missing.
            push_violation(
                &mut self.violations,
                0,
                "FILAMENT_AMOUNT_MISMATCH",
                format!(
                    "\"Extra length on restart\" pushes out {extra:.1} mm of filament on top of the {declared:.1} mm this print uses, {:.1}% more, and the slicer's total does not count it. Lower that setting in Orca (0 is the usual value), then slice and export again.",
                    extra / declared * 100.0
                ),
            );
        } else if self.declared.used_mm.is_some_and(|mm| mm >= 1.0)
            && (0..4).all(|t| {
                self.declared.used_mm_by_tool[t].is_some()
                    || !self.used_logical_phys_pairs[t].contains(&true)
            })
        {
            for tool in 0..4 {
                let Some(says) = self.declared.used_mm_by_tool[tool] else {
                    continue;
                };
                let most = (MARGIN * says).max(TOOL_MARGIN_MM);
                let (pushed, extra) = (self.pushed_mm[tool], self.restart_extra_pushed_mm[tool]);
                let detail = if (pushed - says).abs() > most {
                    let word = if pushed > says { "more" } else { "less" };
                    format!(
                        "The slicer says T{tool} uses {says:.1} mm of filament, but its moves in the file push out {pushed:.1} mm, {:.1} mm {word}. The other tools hide this in the total. {why}",
                        (pushed - says).abs()
                    )
                } else if extra > most {
                    format!(
                        "\"Extra length on restart\" pushes out {extra:.1} mm of filament on top of the {says:.1} mm T{tool} uses, and the slicer's total does not count it. Lower that setting in Orca (0 is the usual value), then slice and export again."
                    )
                } else {
                    continue;
                };
                push_violation(&mut self.violations, 0, "FILAMENT_AMOUNT_MISMATCH", detail);
            }
        }
    }

    /// A mesh without its own limits only probes the area of the objects the file defines. The first
    /// layer of a tower outside it prints over a bed nobody measured.
    fn note_tower_outside_mesh(&mut self) {
        // Less than this can be the width of a line, which the object outlines do not include.
        const LINE_MM: f64 = 1.0;
        let (true, Some(parts), Some(tower)) = (
            self.adaptive_mesh,
            self.exclude_bounds_mm,
            self.layer1_tower_bounds_mm,
        ) else {
            return;
        };
        let [min_x, min_y, max_x, max_y] = parts;
        let sides = [
            (min_x - tower[0], "left", "raise wipe_tower_x"),
            (min_y - tower[1], "front", "raise wipe_tower_y"),
            (tower[2] - max_x, "right", "lower wipe_tower_x"),
            (tower[3] - max_y, "back", "lower wipe_tower_y"),
        ];
        let past: Vec<_> = sides.into_iter().filter(|s| s.0 > LINE_MM).collect();
        if past.is_empty() {
            return;
        }
        let reach: Vec<String> = past
            .iter()
            .map(|(mm, side, _)| format!("{mm:.1} mm past the {side} side"))
            .collect();
        let fix: Vec<String> = past
            .iter()
            .map(|(mm, _, change)| format!("{change} by at least {mm:.1} mm"))
            .collect();
        let (reach, fix) = (reach.join(" and "), fix.join(" and "));
        push_violation(
            &mut self.advisories,
            0,
            "PRIME_TOWER_OUTSIDE_MESH",
            format!(
                "On layer 1 the prime tower reaches {reach} of the parts' bounding box X=[{min_x:.1}..{max_x:.1}] Y=[{min_y:.1}..{max_y:.1}]. BED_MESH_CALIBRATE has no MESH_MIN or MESH_MAX here, so the bed under that part of the tower is not probed and the tower can come loose. In Orca, {fix} to move the tower inside that box, then slice and export again."
            ),
        );
    }

    /// Check only tools that actually extruded. A confirmed material has already driven the
    /// entire replay, including flow and temperature limits. A nozzle choice alone cannot resolve it.
    fn check_material_headers(&mut self, policy: &U1GcodeVerifyPolicy) -> bool {
        use crate::profiles::parse_polymer_kind;
        let mut unresolved = false;
        for (logical, used) in self.used_logical_phys_pairs.iter().enumerate() {
            let kind = self
                .declared_types
                .get(logical)
                .and_then(|s| parse_polymer_kind(s));
            // "Support for PLA" names the model polymer, not its own.
            let preset = self
                .declared_presets
                .get(logical)
                .filter(|s| !s.to_ascii_lowercase().contains("support for"))
                .and_then(|s| parse_polymer_kind(s));
            let duplicate = self.material_conflict_lines[logical];
            let conflict = duplicate.is_some() || kind.zip(preset).is_some_and(|(a, b)| a != b);
            for (physical, &printed) in used.iter().enumerate() {
                if !printed {
                    continue;
                }
                let head = physical + 1;
                let chosen = &policy.head_polymers[physical];
                let applied = parse_polymer_kind(chosen);
                if policy.policy_source == "custom" && applied.is_some() {
                    if conflict || kind.or(preset).is_some_and(|file| Some(file) != applied) {
                        push_violation(
                            &mut self.advisories,
                            duplicate.unwrap_or(0),
                            "MATERIAL_OVERRIDE",
                            format!(
                                "Head {head} was checked using your choice of {chosen}. The file lists a different material or preset."
                            ),
                        );
                    }
                } else if !conflict
                    && policy.policy_source == "preset"
                    && kind.or(preset).is_some_and(|file| Some(file) != applied)
                {
                    let file = kind
                        .or(preset)
                        .map_or("another material", |k| k.slicer_label());
                    push_violation(
                        &mut self.advisories,
                        0,
                        "MATERIAL_OVERRIDE",
                        format!(
                            "The chosen profile puts {chosen} on Head {head}, but the file lists {file}. The stricter flow and bed limits of the two were used. Choose the filament you loaded and check again."
                        ),
                    );
                } else if conflict {
                    unresolved = true;
                    let detail = match (kind, preset) {
                        (Some(a), Some(b)) if a != b => format!(
                            "The file lists both {} and {} for Head {head}. Choose the filament you loaded and check again.",
                            a.slicer_label(),
                            b.slicer_label(),
                        ),
                        _ => format!(
                            "Head {head} has two different filament settings. Confirm the spool and check again."
                        ),
                    };
                    push_violation(
                        &mut self.advisories,
                        duplicate.unwrap_or(0),
                        "MATERIAL_HEADER_CONFLICT",
                        detail,
                    );
                }
            }
        }
        unresolved
    }

    /// The named preset whose published flow limit applies to each physical head.
    fn recognized_presets(&self, policy: &U1GcodeVerifyPolicy) -> [Option<String>; 4] {
        std::array::from_fn(|physical| {
            let logical = policy
                .logical_to_physical_map
                .iter()
                .position(|&p| p == physical)?;
            let kind = crate::profiles::parse_polymer_kind(&policy.head_polymers[physical])?;
            let nozzle_um = i64::from(policy.heads[physical].diameter_um.unwrap_or(400));
            [&self.declared_presets, &self.declared_types]
                .into_iter()
                .find_map(|list| {
                    let name = list.get(if list.len() == 1 { 0 } else { logical })?;
                    (crate::profiles::parse_polymer_kind(name) == Some(kind)
                        && kind.named_preset_flow_limit(name, nozzle_um).is_some())
                    .then(|| name.clone())
                })
        })
    }

    /// The size of a nozzle this job uses that Drawplate has no limits for.
    pub(super) fn unsupported_nozzle_um(&self, policy: &U1GcodeVerifyPolicy) -> Option<u32> {
        (0..4)
            .filter(|&t| self.heads[t].used || self.header_used_heads[t])
            .find_map(|t| {
                policy.heads[t]
                    .diameter_um
                    .filter(|um| !matches!(um, 400 | 600))
            })
    }

    /// The usual limit is what counts until a move goes past it.
    fn shown_flow_cap(&self, head: usize) -> f64 {
        let cap = self.declared.flow_caps[head];
        let passed = self.flow_unproven[head].is_some() || self.heads[head].peak_flow_mm3_s > cap;
        self.declared.usual_cap[head]
            .filter(|_| !passed)
            .unwrap_or(cap)
    }

    /// The file calls everything this head prints PCTG. The policy only knows it as PETG.
    fn is_pctg_head(&self, policy: &U1GcodeVerifyPolicy, head: usize) -> bool {
        let printed = |tool: usize| self.used_logical_phys_pairs[tool][head];
        let any_printed = (0..4).any(printed);
        let mut tools = (0..4)
            .filter(|&t| {
                if any_printed {
                    printed(t)
                } else {
                    policy.logical_to_physical_map[t] == head
                }
            })
            .peekable();
        let kind = crate::profiles::parse_polymer_kind(&policy.head_polymers[head]);
        kind == Some(drawplate_contracts::FilamentKind::PETG)
            && tools.peek().is_some()
            && tools.all(|t| self.declared.pctg[t])
    }

    /// Hottest bed each head's material allows: `[while any layer prints, on layer 1 only]`.
    fn bed_limits(&self, policy: &U1GcodeVerifyPolicy, head: usize) -> [f64; 2] {
        use drawplate_contracts::FilamentKind;
        let kind = crate::profiles::parse_polymer_kind(&policy.head_polymers[head]);
        let physical = if self.is_pctg_head(policy, head) {
            100.0
        } else {
            kind.map_or(100.0, |k| f64::from(k.bed_softening_ceiling_c()))
        };
        let limit = policy.heads[head].max_bed_temp_c.min(physical);
        // Snapmaker's own PLA profile starts at 70 C and drops to 65 C for layer 2.
        [
            limit,
            if kind == Some(FilamentKind::PLA) && limit >= physical {
                70.0
            } else {
                limit
            },
        ]
    }

    /// Bed targets against the materials that rest on the bed.
    fn check_bed_heat(&mut self, policy: &U1GcodeVerifyPolicy) -> f64 {
        /// How much too hot the bed may be for a material that first prints well above it.
        const LATE_MARGIN_C: f64 = 20.0;
        let mut counted: Vec<usize> = (0..4)
            .filter(|&t| {
                self.heads[t].used || self.selected_phys_heads[t] || self.header_used_heads[t]
            })
            .collect();
        // An unused PLA or TPU head must not block a PETG print. Neither does one that only prints
        // higher up. It still counts in full unless its own moves show that.
        let late: Vec<usize> = counted
            .iter()
            .copied()
            .filter(|&t| self.heads[t].used && !self.near_bed[t])
            .collect();
        if late.len() < counted.len() {
            counted.retain(|t| !late.contains(t));
        }
        if counted.is_empty() {
            counted = (0..4).collect();
        }
        let global = policy.max_bed_temp_c.min(100.0);
        let lowest = |at: usize| {
            counted
                .iter()
                .map(|&t| self.bed_limits(policy, t)[at])
                .fold(global, f64::min)
        };
        let (limit, first_layer_limit) = (lowest(0), lowest(1));
        let has_layers = self.current_layer > 0 || self.stats_layer.is_some();
        for (&(line, bed_c), &last_layer) in self.bed_temp_commands.iter().zip(&self.bed_last_layer)
        {
            let first_layer_only = has_layers && last_layer <= 1;
            let limit = if first_layer_only {
                first_layer_limit
            } else {
                limit
            };
            if bed_c > 100.0 {
                temperature_violation(
                    &mut self.violations,
                    line,
                    None,
                    100.0,
                    format!(
                        "Bed target {bed_c:.1} C exceeds the Snapmaker U1 100 C hardware bed ceiling."
                    ),
                );
            } else if bed_c > limit {
                temperature_violation(
                    &mut self.violations,
                    line,
                    None,
                    limit,
                    format!(
                        "Bed temperature {bed_c:.1} C exceeds active-head softening ceiling {limit:.1} C for the materials used in this job."
                    ),
                );
            }
        }
        if late.iter().all(|t| counted.contains(t)) {
            return limit;
        }
        for t in late {
            let own = self.bed_limits(policy, t)[0];
            if own >= limit {
                continue; // Checked above, for a head that prints on the bed.
            }
            let Some(&(line, bed_c)) = self
                .bed_temp_commands
                .iter()
                .filter(|(_, c)| *c > own)
                .max_by(|a, b| a.1.total_cmp(&b.1))
            else {
                continue;
            };
            let detail = format!(
                "Head {} prints {}, which softens above {own:.0} C, and the bed is at {bed_c:.0} C. Its lowest line is {:.1} mm up, on other material, so this may be fine. Watch that it does not stay soft.",
                t + 1,
                policy.head_polymers[t],
                self.lowest_deposit_mm[t]
            );
            if bed_c > own + LATE_MARGIN_C {
                temperature_violation(
                    &mut self.violations,
                    line,
                    None,
                    own + LATE_MARGIN_C,
                    detail,
                );
            } else {
                push_violation(
                    &mut self.advisories,
                    line,
                    "BED_HOT_FOR_LATER_MATERIAL",
                    detail,
                );
            }
        }
        limit
    }

    /// Notes on flow, pressure advance and filaments above T3. Returns true when evidence is missing.
    fn note_open_questions(&mut self, policy: &U1GcodeVerifyPolicy) -> bool {
        let mut open = false;
        for h in 0..4 {
            let cap = self.declared.flow_caps[h];
            let material = &policy.head_polymers[h];
            if let Some((line, peak)) = self.flow_at_limit[h] {
                push_violation(
                    &mut self.advisories,
                    line,
                    "FLOW_AT_LIMIT",
                    format!(
                        "Head {} reaches {peak:.2} mm^3/s. Its limit is {cap:.2}. That is within the 3% that slicer rounding can add, so it passes.",
                        h + 1
                    ),
                );
            }
            if let (Some((line, peak)), Some(usual)) =
                (self.flow_unproven[h], self.declared.usual_cap[h])
            {
                open = true;
                push_violation(
                    &mut self.advisories,
                    line,
                    "FLOW_LIMIT_NOT_IN_FILE",
                    format!(
                        "Head {} prints {material} at up to {peak:.1} mm^3/s, but the file gives a flow limit for the first filament only. Drawplate's usual limit is {usual:.0} and the highest Snapmaker publishes is {cap:.0}. Check this filament's own limit in Orca.",
                        h + 1
                    ),
                );
            }
        }
        if let Some((heads, line, times)) = self.pa_unasked.take() {
            let heads: Vec<String> = (0..4)
                .filter(|&h| heads[h])
                .map(|h| (h + 1).to_string())
                .collect();
            push_repeated(
                &mut self.advisories,
                line,
                "PA_SENT_WHILE_OFF",
                format!(
                    "The filament preset turns pressure advance off, but the file still sets it (head {}). This is a known slicer bug, Snapmaker/OrcaSlicer#714. With Flow Calibration on, the printer ignores these lines. With it off, they replace the value saved for the head. The file cannot show which, so check that switch before you print.",
                    heads.join(", ")
                ),
                times,
            );
        }
        for (tool, line) in std::mem::take(&mut self.unmapped_tools) {
            open = true;
            let checked = match self.declared.extra.home(tool) {
                Some(crate::extra_tools::Home::Slot(slot)) => {
                    let head = policy.logical_to_physical_map[usize::from(slot)] + 1;
                    format!(
                        "Drawplate checked it on Head {head}, which no other filament here uses"
                    )
                }
                _ => "Every head is already in use, so its heat and flow were not checked".into(),
            };
            push_violation(
                &mut self.advisories,
                line,
                "TOOL_HEAD_NOT_KNOWN",
                format!(
                    "This job uses filament {} (T{tool}), and a U1 has four heads. You choose its head on the printer, so the file does not show it. {checked}. Before you print, make sure that head holds this filament.",
                    tool + 1
                ),
            );
        }
        open
    }

    pub(super) fn finish(mut self, policy: &U1GcodeVerifyPolicy) -> U1GcodeVerifyReport {
        self.check_target_printer();
        self.settle_unnamed(true);
        self.finish_tower();
        self.finish_footing();
        self.finish_beads();
        self.check_structure();
        // Flush any remaining sub-threshold stationary positive extrusion accumulated by EOF
        for t in 0..4 {
            if self.stationary_unbilled_e_mm[t] > 1e-9 {
                let billed_e = self.stationary_unbilled_e_mm[t];
                self.total_extruding_moves += 1;
                let hs = &mut self.heads[t];
                hs.used = true;
                self.used_logical_phys_pairs[self.stationary_unbilled_logical[t]][t] = true;
                hs.extruding_moves += 1;
                hs.deposited_mm3 += billed_e * FILAMENT_175_AREA_MM2;
                self.pushed_mm[self.stationary_unbilled_logical[t]] += billed_e;
                features::add(
                    &mut self.feature_extrusion[t],
                    &mut self.unclassified_line[t],
                    self.stationary_unbilled_feature[t],
                    billed_e * FILAMENT_175_AREA_MM2,
                    self.stationary_unbilled_line[t],
                );
                let q_mm3_s = self.stationary_unbilled_max_q[t];
                let q_cap = self.declared.flow_caps[t];
                let flow_exceeded = q_cap > 0.0 && q_mm3_s > q_cap + FLOW_EPSILON_MM3_S;
                // As in flow.rs, a move that passes on rounding must not read as an overflow.
                let shown_q_mm3_s = if q_cap > 0.0 && !flow_exceeded {
                    q_mm3_s.min(q_cap)
                } else {
                    q_mm3_s
                };
                hs.peak_flow_mm3_s = hs.peak_flow_mm3_s.max(shown_q_mm3_s);
                hs.peak_stationary_flow_mm3_s = hs.peak_stationary_flow_mm3_s.max(shown_q_mm3_s);
                if self.stationary_unbilled_had_cold[t] {
                    push_violation(
                        &mut self.violations,
                        self.stationary_unbilled_line[t],
                        "COLD_EXTRUSION",
                        format!(
                            "T{} accumulated {:.4} mm stationary extrusion without confirmed M109 heating.",
                            t, billed_e
                        ),
                    );
                }
                if flow_exceeded {
                    push_violation(
                        &mut self.violations,
                        self.stationary_unbilled_line[t],
                        "VOLUMETRIC_OVERFLOW",
                        format!(
                            "T{} accumulated stationary flow {:.2} mm^3/s exceeds qualified cap {:.2} mm^3/s.{}",
                            t,
                            q_mm3_s,
                            q_cap,
                            self.declared.outranked_note(t, policy)
                        ),
                    );
                }
            }
            self.finish_trailing_pa_reset(t);
        }

        // Physical head diameter verification, strict 400/600 um whitelist, expected-head authorization,
        // declared nozzle comment reconciliation, and mixed-diameter firmware gate
        if let Some(expected) = &policy.expected_heads {
            for &t in expected {
                if self
                    .heads
                    .get(t)
                    .is_none_or(|h| h.first_model_deposition_line.is_none())
                {
                    push_violation(
                        &mut self.violations,
                        0,
                        "MISSING_HEAD_DEPOSITION",
                        format!(
                            "Required Head {} (T{t}) deposits no model geometry. Check filament assignments and tool changes.",
                            t.saturating_add(1)
                        ),
                    );
                }
            }
            for t in 0..4 {
                if (self.heads[t].used || self.selected_phys_heads[t]) && !expected.contains(&t) {
                    push_violation(
                        &mut self.violations,
                        0,
                        "UNEXPECTED_HEAD_USED",
                        format!(
                            "G-code selects or extrudes on T{} (Head {}), which is outside expected heads {:?}.",
                            t,
                            t + 1,
                            expected.iter().map(|h| h + 1).collect::<Vec<_>>()
                        ),
                    );
                }
            }
        }
        self.check_dropped_heads();
        self.check_filament_amount();
        if let Some(declared) = &self.declared_nozzles_mm {
            let mut phys_all_diameters: [Vec<f64>; 4] = Default::default();
            for logical_t in 0..4 {
                for phys_t in 0..4 {
                    if !self.used_logical_phys_pairs[logical_t][phys_t] {
                        continue;
                    }
                    let decl_mm = declared.get(logical_t).copied();
                    if let Some(d_mm) = decl_mm {
                        phys_all_diameters[phys_t].push(d_mm);
                    } else {
                        push_violation(
                            &mut self.violations,
                            0,
                            "DECLARED_NOZZLE_MISMATCH",
                            format!(
                                "G-code extrudes on logical T{} (physical Head {}), but '; nozzle_diameter =' only declares {} head(s).",
                                logical_t,
                                phys_t + 1,
                                declared.len()
                            ),
                        );
                    }
                }
            }
            // Order-independent range check across ALL hardware readings AND ALL declared logical roles per physical head!
            for phys_t in 0..4 {
                if phys_all_diameters[phys_t].is_empty() {
                    continue;
                }
                let spec = policy.heads[phys_t];
                if let Some(v) = spec.raw_diameter_min_mm {
                    phys_all_diameters[phys_t].push(v);
                }
                if let Some(v) = spec.raw_diameter_max_mm {
                    phys_all_diameters[phys_t].push(v);
                }
                if let Some(v) = spec.raw_diameter_mm {
                    phys_all_diameters[phys_t].push(v);
                } else if spec.raw_diameter_min_mm.is_none()
                    && spec.raw_diameter_max_mm.is_none()
                    && let Some(u) = spec.diameter_um
                {
                    phys_all_diameters[phys_t].push(u as f64 / 1000.0);
                }
                let min_d = phys_all_diameters[phys_t]
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                let max_d = phys_all_diameters[phys_t]
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                if max_d - min_d > 0.001 {
                    push_violation(
                        &mut self.violations,
                        0,
                        "DECLARED_NOZZLE_MISMATCH",
                        format!(
                            "Physical Head {} has inconsistent nozzle diameter range [{:.5}..{:.5}] mm across hardware readings and mapped logical declarations (spread {:.5} mm > 0.001 mm).",
                            phys_t + 1,
                            min_d,
                            max_d,
                            max_d - min_d
                        ),
                    );
                }
            }
            // Stock Snapmaker U1 firmware `print_task_config.py:1263-1274,1410-1422` derives used heads from
            // both execution and reported filament-used headers, comparing every used physical head against
            // the FIRST declared diameter (`declared[0]`) using exact IEEE-754 `abs(a - b) > 0.001`!
            if !policy.firmware_supports_mapped_mixed_nozzles
                && let Some(&first_decl_mm) = declared.first()
            {
                for phys_t in 0..4 {
                    if !self.heads[phys_t].used && !self.header_used_heads[phys_t] {
                        continue;
                    }
                    let spec = policy.heads[phys_t];
                    let phys_lo = spec
                        .raw_diameter_min_mm
                        .or(spec.raw_diameter_mm)
                        .or_else(|| spec.diameter_um.map(|u| u as f64 / 1000.0));
                    let phys_hi = spec
                        .raw_diameter_max_mm
                        .or(spec.raw_diameter_mm)
                        .or_else(|| spec.diameter_um.map(|u| u as f64 / 1000.0));
                    if let (Some(lo), Some(hi)) = (phys_lo, phys_hi) {
                        let min_all = lo.min(first_decl_mm);
                        let max_all = hi.max(first_decl_mm);
                        if max_all - min_all > 0.001 {
                            push_violation(
                                &mut self.violations,
                                0,
                                "MIXED_DIAMETER_FIRMWARE_BLOCKED",
                                format!(
                                    "Stock U1 firmware compares used Head {} ({:.3} mm) against first declared nozzle_diameter[0] ({:.3} mm) and rejects with Error 14 until mapped mixed-nozzle firmware is verified.",
                                    phys_t + 1,
                                    hi,
                                    first_decl_mm
                                ),
                            );
                        }
                    }
                }
            }
        } else if policy.require_declared_nozzle
            && self.total_extruding_moves > 0
            && !self.declared_nozzle_malformed
        {
            push_violation(
                &mut self.violations,
                0,
                "MISSING_DECLARED_NOZZLE",
                "G-code omits '; nozzle_diameter =' header and cannot be reconciled against installed physical nozzles.".into(),
            );
        }
        let material_conflict = self.check_material_headers(policy);
        let mut used_diameters = Vec::new();
        let mut missing_nozzle = Vec::new();
        for t in 0..4 {
            if self.heads[t].used || self.header_used_heads[t] {
                match policy.heads[t].diameter_um {
                    // Detection found no nozzle size. That is missing evidence, not a wrong nozzle.
                    None if policy.nozzle_source == "missing" => missing_nozzle.push(t + 1),
                    None => push_violation(
                        &mut self.violations,
                        0,
                        "UNVERIFIED_HEAD_NOZZLE",
                        format!(
                            "G-code declares or extrudes on T{} (Head {}), whose physical nozzle size is unverified.",
                            t,
                            t + 1
                        ),
                    ),
                    Some(d) => {
                        if !used_diameters.contains(&d) {
                            used_diameters.push(d);
                        }
                    }
                }
            }
        }
        if used_diameters.len() > 1 && !policy.firmware_supports_mapped_mixed_nozzles {
            push_violation(
                &mut self.violations,
                0,
                "MIXED_DIAMETER_FIRMWARE_BLOCKED",
                format!(
                    "G-code extrudes across mixed nozzle diameters {:?} um, which U1 print_task_config.py blocks with Error 14 until mapped mixed-nozzle firmware is verified.",
                    used_diameters
                ),
            );
        }

        let pa_authority_conflict = self.violations.counts.contains_key("PA_AUTHORITY_CONFLICT")
            || self.violations.counts.contains_key("PA_TOWER_RESET");

        let effective_max_bed_temp_c = self.check_bed_heat(policy);
        let shown_flow_caps = std::array::from_fn(|h| self.shown_flow_cap(h));

        // Check Layer-1 Textured PEI bed-temperature feasibility across model heads touching the bed.
        // Disjoint intervals (e.g., PETG-CF [70..85 C] + TPU [40..65 C] on one bed) have NO valid
        // single bed temperature and fail with IMPOSSIBLE_BED_WINDOW recommending `drawplate split`.
        let mut l1_heads = Vec::new();
        let mut l1_polymers = Vec::new();
        let mut l1_details = Vec::new();
        let mut l1_req_min: u16 = 0;
        let mut l1_allow_max: u16 = 100;
        for t in 0..4 {
            if !self.layer1_model_heads[t] {
                continue;
            }
            if let Some(kind) = crate::profiles::parse_polymer_kind(&policy.head_polymers[t]) {
                let (lo, hi) = kind.bed_window_c();
                let hi = if self.is_pctg_head(policy, t) {
                    100
                } else {
                    hi.min(100)
                };
                l1_heads.push((t + 1) as u8);
                l1_polymers.push(kind.slicer_label().to_owned());
                l1_details.push(format!(
                    "Head {} {} [{}..{} C]",
                    t + 1,
                    kind.slicer_label(),
                    lo,
                    hi
                ));
                l1_req_min = l1_req_min.max(lo);
                l1_allow_max = l1_allow_max.min(hi);
            }
        }
        let bed_thermal_window = if !l1_heads.is_empty() {
            let feasible = l1_req_min <= l1_allow_max;
            let bed_line = self.bed_temp_commands.first().map_or(0, |&(l, _)| l);
            if !feasible {
                record_violation(
                    &mut self.violations,
                    GcodeViolation {
                        line: bed_line,
                        code: "IMPOSSIBLE_BED_WINDOW".into(),
                        detail: format!(
                            "Layer 1 mixes incompatible polymers on one Textured PEI plate ({}): required adhesion floor {} C exceeds softening limit {} C. No single bed temperature works; run 'drawplate split' to separate into compatible plates.",
                            l1_details.join(" vs "),
                            l1_req_min,
                            l1_allow_max
                        ),
                        heater: Some("bed".into()),
                        limit_c: Some(f64::from(l1_allow_max)),
                        toolhead: None,
                    },
                );
            } else if let Some(cmd_bed) = self.layer1_bed_temp_c
                && cmd_bed + 0.5 < f64::from(l1_req_min)
            {
                record_violation(
                    &mut self.advisories,
                    GcodeViolation {
                        line: bed_line,
                        code: "BED_ADHESION_RISK".into(),
                        detail: format!(
                            "Layer 1 bed target {:.1} C is below the {} C Textured PEI adhesion floor for {} (window [{}..{} C]). Narrow footprints may lift unless you raise the bed or use adhesive.",
                            cmd_bed,
                            l1_req_min,
                            l1_polymers.join(" + "),
                            l1_req_min,
                            l1_allow_max
                        ),
                        heater: Some("bed".into()),
                        limit_c: Some(f64::from(l1_req_min)),
                        toolhead: None,
                    },
                );
            }
            Some(BedThermalWindowSummary {
                layer1_model_heads: l1_heads,
                layer1_polymers: l1_polymers,
                required_min_c: l1_req_min,
                allowed_max_c: l1_allow_max,
                feasible,
                commanded_layer1_bed_c: self.layer1_bed_temp_c,
            })
        } else {
            None
        };

        if let Some(window) = &bed_thermal_window
            && self.bed_temp_commands.is_empty()
            && !self.start_heats_bed
            && self.has_slicer_context()
        {
            push_violation(
                &mut self.advisories,
                0,
                "NO_BED_HEAT",
                format!(
                    "This file never sets a bed temperature. {} needs at least {} C on layer 1 to hold on Textured PEI. Set the bed temperature in Orca and slice again.",
                    window.layer1_polymers.join(" + "),
                    window.required_min_c
                ),
            );
        }

        let total_moving_deposited_mm3: f64 =
            self.heads.iter().map(|h| h.moving_deposited_mm3).sum();
        if policy.require_non_empty_deposition && total_moving_deposited_mm3 <= 1e-6 {
            push_violation(
                &mut self.violations,
                0,
                "ZERO_DEPOSITION",
                "G-code contains zero moving print deposition; cannot certify an empty or purge-only print job.".into(),
            );
        }

        // P0-1: All-polymer Textured PEI adhesion & elephant-foot brim detachment guardrails
        let first_used_nozzle_mm = (0..4)
            .filter(|&t| self.heads[t].used || self.header_used_heads[t])
            .filter_map(|t| policy.heads[t].diameter_um.map(|u| u as f64 / 1000.0))
            .next()
            .or_else(|| policy.heads[0].diameter_um.map(|u| u as f64 / 1000.0));
        if let (Some(lw_raw), Some(nozzle_mm)) = (
            self.initial_layer_line_width_raw.as_deref(),
            first_used_nozzle_mm,
        ) && let Some(lw_mm) = parse_line_width_mm(lw_raw, nozzle_mm)
        {
            let min_lw = 1.19 * nozzle_mm;
            if lw_mm + 1e-4 < min_lw {
                push_violation(
                    &mut self.advisories,
                    0,
                    "WEAK_PEI_SQUISH",
                    format!(
                        "initial_layer_line_width={lw_mm:.2} mm is below {min_lw:.3} mm (119% of {nozzle_mm:.2} mm nozzle) required to lock Layer 1 into Textured PEI across all polymers."
                    ),
                );
            }
        }
        if self.brim_type.as_deref() == Some("no_brim")
            && self.layer1_outer_walls >= MANY_SMALL_PARTS
        {
            push_violation(
                &mut self.advisories,
                0,
                "MANY_SMALL_PARTS_NO_BRIM",
                format!(
                    "Layer 1 starts {} separate outer walls and brim_type is no_brim. Many small footprints hold the plate with little area each, and one that comes loose can knock over the rest. In Orca, set Brim type to Outer brim only, then slice and export again.",
                    self.layer1_outer_walls
                ),
            );
        }
        let ef = self.elefant_foot_compensation_mm.unwrap_or(0.0);
        let brim_disabled = self.brim_type.as_deref() == Some("no_brim")
            || (self.brim_type.is_none() && self.brim_width_mm.is_some_and(|w| w <= 0.0));
        let brim_active = !brim_disabled
            && (self.brim_type.is_some() || self.brim_width_mm.is_some_and(|w| w > 0.0));
        let gap = self.brim_object_gap_mm.unwrap_or(0.0);
        if self.printed_brim && brim_active && (ef > 0.05 || (gap + ef) > 0.105) {
            push_violation(
                &mut self.advisories,
                0,
                "ELEPHANT_FOOT_BRIM_DETACH",
                format!(
                    "elefant_foot_compensation ({ef:.2} mm) + brim_object_gap ({gap:.2} mm) = {:.2} mm may detach the Layer-1 brim on Textured PEI (set elefant_foot_compensation=0 and brim_object_gap<=0.08).",
                    gap + ef
                ),
            );
        }

        if let Some((line, past_mm)) = self.tower_past_edge {
            push_violation(
                &mut self.advisories,
                line,
                "PRIME_TOWER_PAST_EDGE",
                format!(
                    "The prime tower reaches {past_mm:.2} mm past Y {:.0}, the back edge of the area Drawplate checks. It accepts up to {:.1} mm there, for the tower only. In Orca, lower wipe_tower_y by at least {past_mm:.2} mm to move the tower toward the front, then slice and export again.",
                    policy.bed_max_y,
                    motion::TOWER_EDGE_SLACK_MM
                ),
            );
        }
        self.note_tower_outside_mesh();

        let tower_materials: Vec<_> = self
            .feature_extrusion
            .iter()
            .enumerate()
            .filter(|(_, h)| h.prime_tower_mm3 > 0.0)
            .filter_map(|(i, _)| crate::profiles::parse_polymer_kind(&policy.head_polymers[i]))
            .collect();
        for (i, &a) in tower_materials.iter().enumerate() {
            if let Some(&b) = tower_materials[i + 1..]
                .iter()
                .find(|&&b| a != b && a.requires_mechanical_interlock(b))
            {
                push_violation(
                    &mut self.advisories,
                    0,
                    "PRIME_TOWER_MIXED_MATERIAL_RISK",
                    format!(
                        "{} and {} share this prime tower. A thin rib can separate where the material changes. Check the tower walls in Orca's preview before printing.",
                        a.slicer_label(),
                        b.slicer_label()
                    ),
                );
                break;
            }
        }

        // P0-2: Phantom multi-extruder volume. A tiny share of the part causes repeated head swaps.
        // It may be a leftover assignment or a deliberate small detail, and the file cannot tell which.
        // It is not a fault in the file either way, so this is a note and never stops a PASS.
        let active_head_count = self.heads.iter().filter(|h| h.used).count();
        let total_model_mm3: f64 = self.feature_extrusion.iter().map(|h| h.model_mm3).sum();
        if active_head_count >= 2 && total_model_mm3 > 100.0 {
            for t in 0..4 {
                if !self.heads[t].used {
                    continue;
                }
                let fe = &self.feature_extrusion[t];
                if fe.support_interface_mm3 > 0.0 {
                    continue;
                }
                let model_mm3 = fe.model_mm3;
                if model_mm3 > 0.0 && model_mm3 < 500.0 {
                    let share = model_mm3 / total_model_mm3;
                    let pickups = self.head_pickups[t].max(1);
                    let overhead = (fe.prime_tower_mm3 + fe.other_mm3) / model_mm3.max(1e-6);
                    if share < 0.02 && (pickups >= 3 || overhead > 2.5) {
                        let amount = if overhead < 0.005 {
                            "less than 0.01x".to_owned()
                        } else {
                            format!("{overhead:.2}x")
                        };
                        // Name only what the file has. Support body is not in this ratio.
                        let extra = match (fe.prime_tower_mm3 > 0.0, fe.other_mm3 > 0.0) {
                            (false, false) => "Drawplate found no prime tower, brim or purge material for this head.".to_owned(),
                            (true, false) => format!("Its prime tower adds {amount} that amount."),
                            (false, true) => format!("Its other material, such as brim or purge, adds {amount} that amount."),
                            (true, true) => format!("Its prime tower and other material add {amount} that amount."),
                        };
                        let times = if pickups == 1 {
                            "once".to_owned()
                        } else {
                            format!("{pickups} times")
                        };
                        push_violation(
                            &mut self.advisories,
                            self.heads[t].first_model_deposition_line.unwrap_or(0),
                            "PHANTOM_MULTI_EXTRUDER_VOLUME",
                            format!(
                                "Head {head} prints only {model_mm3:.1} mm^3 of the part ({:.2}%) and is picked up {times}. {extra} If this small detail is meant to use Head {head}, nothing needs changing. If it is not, correct its filament in Snapmaker Orca, then slice and export again.",
                                share * 100.0,
                                head = t + 1,
                            ),
                        );
                    }
                }
            }
        }

        // P0-3: Cold-core keepout, excessive swap budget, and unsupported overhangs without supports
        if !policy.allow_full_bed
            && self.has_slicer_context()
            && let Some([min_x, min_y, max_x, max_y]) = self.layer1_bounds_mm
            && (min_x < 22.0 || min_y < 24.0 || max_x > 248.0 || max_y > 248.0)
        {
            push_violation(
                &mut self.advisories,
                0,
                "COLD_CORE_INTRUSION",
                format!(
                    "Layer-1 extrusion footprint X=[{min_x:.2}..{max_x:.2}] Y=[{min_y:.2}..{max_y:.2}] intrudes outside the U1 flat heated core X=[22..248] Y=[24..248] (use --allow-full-bed only for >224 mm monolithic parts)."
                ),
            );
        }
        if !policy.allow_high_swaps && self.toolchange_count > 60 {
            push_violation(
                &mut self.advisories,
                0,
                "EXCESSIVE_SWAP_BUDGET",
                format!(
                    "This print changes heads {} times, more than the 60 Drawplate treats as usual. Each change adds time. If that is what you want, nothing needs changing. Pass --allow-high-swaps to silence this note.",
                    self.toolchange_count
                ),
            );
        }
        if self.enable_support_header == Some(false)
            && (self.overhang_unsupported_low_z_area_mm2 >= 15.0
                || self.overhang_unsupported_total_area_mm2 >= 60.0)
        {
            push_violation(
                &mut self.violations,
                self.overhang_first_line.unwrap_or(0),
                "UNSUPPORTED_OVERHANG_NO_SUPPORT",
                format!(
                    "enable_support=0 with {:.1} mm^2 of unanchored low-Z overhang wall ({:.1} mm^2 total, first at Z={:.2} mm). Flatten bottom chamfers or enable Easy-Peel support.",
                    self.overhang_unsupported_low_z_area_mm2,
                    self.overhang_unsupported_total_area_mm2,
                    self.overhang_first_z_mm
                ),
            );
        }

        let mut total_estimated_grams = 0.0f64;
        let mut first_deposition_events = Vec::new();
        for t in 0..4 {
            let density = policy.heads[t].density_g_cm3;
            let grams = (self.heads[t].deposited_mm3 * density) / 1000.0;
            self.heads[t].estimated_grams = grams;
            total_estimated_grams += grams;
            if let (Some(line), Some(layer), Some(z_mm)) = (
                self.heads[t].first_model_deposition_line,
                self.heads[t].first_model_deposition_layer,
                self.heads[t].first_model_deposition_z_mm,
            ) {
                first_deposition_events.push(FirstDepositionEvent {
                    head: t + 1,
                    line,
                    layer,
                    z_mm,
                });
            }
        }
        first_deposition_events.sort_by_key(|e| e.line);
        let mut incomplete_coverage =
            material_conflict || !self.unknown_macros_seen.is_empty() || !missing_nozzle.is_empty();
        incomplete_coverage |= self.note_tower_limit();
        incomplete_coverage |= self.note_open_questions(policy);
        if self.support_setting_conflict {
            incomplete_coverage = true;
            push_violation(&mut self.advisories, 0, "SUPPORT_SETTING_CONFLICT",
                "The file has unclear support settings. Confirm Enable support in Snapmaker Orca and export the plate again.".into());
        }
        for head in missing_nozzle {
            push_violation(
                &mut self.advisories,
                0,
                "MISSING_NOZZLE",
                format!(
                    "Head {head} has no nozzle size in the file. Confirm 0.4 or 0.6 mm, or export again with nozzle_diameter."
                ),
            );
        }
        let unsupported_nozzle = self.unsupported_nozzle_um(policy);
        incomplete_coverage |= unsupported_nozzle.is_some();
        for (i, name) in policy.head_polymers.iter().enumerate() {
            if name == "Missing" {
                if self.heads[i].used || self.header_used_heads[i] || self.selected_phys_heads[i] {
                    incomplete_coverage = true;
                    push_violation(
                        &mut self.advisories,
                        0,
                        "MISSING_MATERIAL",
                        format!(
                            "Head {} has no material header. Confirm its polymer and nozzle or re-export with filament_type.",
                            i + 1
                        ),
                    );
                }
            } else if crate::profiles::parse_polymer_kind(name).is_none() {
                incomplete_coverage = true;
                push_violation(
                    &mut self.advisories,
                    0,
                    "UNKNOWN_POLYMER",
                    format!("Head {} material {name} has no qualified limits.", i + 1),
                );
            }
        }
        let may_print_model = std::array::from_fn(|t| {
            self.heads[t].first_model_deposition_line.is_some()
                || self.unclassified_line[t].is_some()
        });
        let recognized_presets = self.recognized_presets(policy);
        let has_support = self
            .feature_extrusion
            .iter()
            .any(|h| h.support_body_mm3 > 0.0 || h.support_interface_mm3 > 0.0);
        let mut feature_extrusion = features::summarize(self.feature_extrusion, may_print_model);
        if has_support || self.enable_support_header == Some(true) {
            feature_extrusion.support_layers = Some(
                self.support_layers
                    .finish(incomplete_coverage || self.violations.total != 0),
            );
        }
        if let Some(proof) = &feature_extrusion.support_interface_proof {
            for &head in &proof.contaminated_release_heads {
                if let Some(line) = self.unclassified_line[usize::from(head) - 1] {
                    push_violation(
                        &mut self.advisories,
                        line,
                        "UNCLASSIFIED_RELEASE_DEPOSITION",
                        format!(
                            "Head {head} prints the support interface and also deposits filament under a ;TYPE: label Drawplate does not know. It is not counted as an isolated release head."
                        ),
                    );
                }
            }
        }
        // The moves were measured with the limits of another nozzle, so nothing found in them is shown.
        // What the file is, for another printer or cut short, does not depend on a nozzle.
        if let Some(um) = unsupported_nozzle {
            self.violations.keep_only(&[
                "TARGET_PRINTER_MISMATCH",
                "PROGRAM_TRUNCATED",
                "LAYER_COUNT_MISMATCH",
            ]);
            self.advisories = ViolationTracker::default();
            push_violation(
                &mut self.advisories,
                0,
                "UNSUPPORTED_NOZZLE_DIAMETER",
                format!(
                    "Drawplate checks 0.4 and 0.6 mm nozzles. This file is for a {} mm nozzle, so it was not checked.",
                    f64::from(um) / 1000.0
                ),
            );
        }
        let pa_authority_conflict = pa_authority_conflict && unsupported_nozzle.is_none();
        let verdict = if !self.violations.items.is_empty() {
            "FAIL"
        } else if incomplete_coverage {
            "INCOMPLETE"
        } else {
            "PASS"
        };

        let details_shown = self.violations.items.len();

        U1GcodeVerifyReport {
            verdict: verdict.to_owned(),
            passed: verdict == "PASS",
            incomplete_coverage,
            total_lines: self.total_lines,
            layer_count: self.current_layer,
            total_extruding_moves: self.total_extruding_moves,
            // A file with no layer markers cannot tell the print from its start-up, so every change counts.
            toolchange_count: self.print_changes.count().unwrap_or(self.toolchange_count),
            max_z_mm: self.max_deposited_z,
            total_estimated_grams,
            effective_max_bed_temp_c,
            detected_from_headers: policy.detected_from_headers,
            head_polymers: policy.head_polymers.clone(),
            material_sources: policy.material_sources(),
            head_flow_caps_mm3_s: shown_flow_caps,
            head_nozzle_mm: std::array::from_fn(|i| {
                policy.heads[i].diameter_um.map(|u| u as f64 / 1000.0)
            }),
            heads: self.heads,
            first_deposition_events,
            pa_authority_conflict,
            total_violation_count: self.violations.total,
            violation_counts_by_code: self.violations.counts,
            unknown_macros_seen: self.unknown_macros_seen,
            violations: self.violations.items,
            advisories: self.advisories.items,
            advisory_counts_by_code: self.advisories.counts,
            feature_extrusion: Some(feature_extrusion),
            bed_thermal_window,
            layer1_bounds_mm: self.layer1_bounds_mm,
            layer1_tower_bounds_mm: self.layer1_tower_bounds_mm,
            declared_layer_count: self.declared_layers.last().copied(),
            override_active: policy.override_active(),
            file_declared_polymers: self.declared_types,
            applied_polymers: policy.head_polymers.clone(),
            file_declared_nozzle_mm: self.declared_nozzles_mm.unwrap_or_default(),
            applied_nozzle_mm: std::array::from_fn(|i| {
                policy.heads[i].diameter_um.map(|u| f64::from(u) / 1000.0)
            }),
            nozzle_source: policy.nozzle_source.to_owned(),
            recognized_presets,
            details_truncated: details_shown < self.violations.total,
            details_shown,
            details_total: self.violations.total,
            plate_index: None,
            plate_count: None,
            checked_scope: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::gcode_verify::{U1GcodeVerifyPolicy, verify_u1_gcode};

    /// Head 1 prints the part. Head 2 is picked up three times for a tiny detail, after `extra`.
    fn small_part(extra: &str) -> (String, [f64; 3]) {
        let mut g = String::from(
            "M83\nG28\nT0\nM109 S215\nM109 S215 T1\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.2 F1200\n",
        );
        for y in 50..70 {
            g.push_str(&format!("G1 X50 Y{y} F3000\nG1 X200 E25 F1200\n"));
        }
        for z in ["0.4", "0.6", "0.8"] {
            g.push_str(&format!(
                ";LAYER_CHANGE\nG1 Z{z} F600\nT1\n{extra};TYPE:Outer wall\nG1 X80 Y80 F3000\nG1 X85 E0.8 F1200\nG1 Z2 F600\nT0\n"
            ));
        }
        let r = verify_u1_gcode(&g, &U1GcodeVerifyPolicy::default());
        // The bare moves here trip other rules. This one is only ever a note.
        assert!(
            !r.violation_counts_by_code
                .contains_key("PHANTOM_MULTI_EXTRUDER_VOLUME")
        );
        let found: Vec<_> = r
            .advisories
            .iter()
            .filter(|v| v.code == "PHANTOM_MULTI_EXTRUDER_VOLUME")
            .collect();
        assert_eq!(found.len(), 1, "{:?}", r.advisories);
        let head = &r.feature_extrusion.as_ref().unwrap().heads[1];
        (
            found[0].detail.clone(),
            [head.prime_tower_mm3, head.other_mm3, head.support_body_mm3],
        )
    }

    #[test]
    fn small_part_message_names_only_the_extra_material_the_file_has() {
        let label =
            |role: &str, e: &str| format!(";TYPE:{role}\nG1 X180 Y180 F3000\nG1 X200 E{e} F1200\n");
        let tower = label("Prime tower", "6");
        let brim = label("Brim", "6");
        let support = label("Support", "6");
        for (extra, volumes, says) in [
            (
                String::new(),
                [false, false, false],
                "Drawplate found no prime tower, brim or purge material for this head.",
            ),
            // Support body is not part of the ratio, so the message must not deny it.
            (
                support,
                [false, false, true],
                "Drawplate found no prime tower, brim or purge material for this head.",
            ),
            (
                label("Prime tower", "0.001"),
                [true, false, false],
                "Its prime tower adds less than 0.01x that amount.",
            ),
            (
                tower.clone(),
                [true, false, false],
                "Its prime tower adds 7.50x that amount.",
            ),
            (
                brim.clone(),
                [false, true, false],
                "Its other material, such as brim or purge, adds 7.50x that amount.",
            ),
            (
                format!("{tower}{brim}"),
                [true, true, false],
                "Its prime tower and other material add 15.00x that amount.",
            ),
        ] {
            let (detail, mm3) = small_part(&extra);
            assert_eq!(mm3.map(|v| v > 0.0), volumes, "{extra}");
            assert!(
                detail.contains(&format!(
                    "is picked up 3 times. {says} If this small detail"
                )),
                "{detail}"
            );
            assert!(!detail.contains(" 0.00x"), "{detail}");
        }
    }
}
