use super::*;

pub(super) mod declared;
pub(super) mod heat;
pub(super) mod lift;

/// Mutable Klipper state for one file. No state is shared between jobs.
pub(super) struct Replay {
    pub(super) violations: ViolationTracker,
    pub(super) advisories: ViolationTracker,
    pub(super) heads: [HeadVerifySummary; 4],
    pub(super) feature_extrusion: [drawplate_contracts::HeadFeatureExtrusion; 4],
    pub(super) support_layers: support_layers::Collector,
    pub(super) tower_check: tower_crossing::TowerCheck,
    pub(super) footing: footing::Footing,
    pub(super) beads: bead::Beads,
    /// `G28` or `SENSORLESS_HOME_Z` was seen.
    pub(super) homed: bool,
    /// The first command that ends the job: its line, its name and what it does.
    pub(super) job_end: Option<(usize, String, &'static str)>,
    pub(super) current_feature: features::FeatureKind,
    /// First line per head that deposits under a `;TYPE:` label Drawplate does not know.
    pub(super) unclassified_line: [Option<usize>; 4],
    pub(super) saw_role: bool,
    /// A tool switch happened and the slicer has not named the new head's feature yet.
    pub(super) awaiting_role: bool,
    /// First deposit made while `awaiting_role`. The next role decides if it was a purge.
    pub(super) unnamed_deposit: Option<FirstDepositionEvent>,
    pub(super) current_layer: usize,
    /// Every distinct total the file declares. A whole file declares one, equal to its markers.
    pub(super) declared_layers: std::collections::BTreeSet<usize>,
    /// `; EXECUTABLE_BLOCK_START` was seen without its end marker.
    pub(super) executable_block_open: bool,
    pub(super) last_layer_z_mm: Option<f64>,
    /// Layer markers that name the same height as the marker before them.
    pub(super) repeated_heights: usize,
    pub(super) layer_step_mm: Option<f64>,
    pub(super) restart_bed_z_mm: Option<f64>,
    /// `Some` once the file names a printer; the inner line is the first that names another machine.
    pub(super) named_model: Option<Option<usize>>,
    pub(super) named_preset: Option<Option<usize>>,
    /// `filament_type` and `filament_settings_id` as the file lists them, in logical tool order.
    pub(super) declared_types: Vec<String>,
    pub(super) declared_presets: Vec<String>,
    /// Duplicate declarations can precede the first tool change. Resolve them after replay.
    pub(super) material_conflict_lines: [Option<usize>; 4],
    pub(super) unknown_macros_seen: Vec<String>,
    pub(super) tiles: Vec<Tile>,
    pub(super) occ_grid: Vec<f32>,
    pub(super) spatial: Spatial,
    pending: std::collections::VecDeque<[f64; 6]>,
    omitted_height: f32,
    pub(super) saved_states: HashMap<String, SavedGcodeState>,
    pub(super) abs_xyz: bool,
    pub(super) abs_e: bool,
    pub(super) arc_plane: ArcPlane,
    pub(super) active_logical_tool: usize,
    pub(super) active_phys_tool: usize,
    pub(super) prev_tool_set: bool,
    pub(super) toolchange_count: usize,
    /// Head changes of the print itself, counted as the swap bill counts them.
    pub(super) print_changes: crate::swap_bill::PrintHeadChanges,
    pub(super) head_pickups: [usize; 4],
    pub(super) saw_slicer_config_headers: bool,
    pub(super) initial_layer_line_width_raw: Option<String>,
    pub(super) printed_brim: bool,
    pub(super) brim_type: Option<String>,
    pub(super) brim_width_mm: Option<f64>,
    pub(super) brim_object_gap_mm: Option<f64>,
    pub(super) elefant_foot_compensation_mm: Option<f64>,
    pub(super) enable_support_header: Option<bool>,
    pub(super) support_setting_conflict: bool,
    pub(super) overhang_unsupported_low_z_area_mm2: f64,
    pub(super) overhang_unsupported_total_area_mm2: f64,
    pub(super) overhang_first_line: Option<usize>,
    pub(super) overhang_first_z_mm: f64,
    pub(super) last_x: f64,
    pub(super) last_y: f64,
    pub(super) last_z: f64,
    pub(super) pos_z_hi_delta: f64,
    pub(super) base_z_hi_delta: f64,
    pub(super) base_x: f64,
    pub(super) base_y: f64,
    pub(super) base_z: f64,
    pub(super) homing_x: f64,
    pub(super) homing_y: f64,
    pub(super) homing_z: f64,
    pub(super) homing_e: f64,
    pub(super) pos_x_known: bool,
    pub(super) pos_y_known: bool,
    pub(super) pos_z_known: bool,
    pub(super) last_e: [f64; 4],
    pub(super) base_e: [f64; 4],
    pub(super) retract_debt_mm: [f64; 4],
    /// E words since the head last owed nothing, the one that pays back included.
    pub(super) retract_words: [u32; 4],
    /// Pull-back from the start-up lines that a moving line paid back, such as the stock purge
    /// line. The slicer counts that whole line, so the filament total needs it too.
    pub(super) start_repaid_mm: f64,
    /// What the moves would have pushed out on top without the flow multipliers the file's own
    /// settings ask for. The slicer's total does not know about them.
    pub(super) flow_factor_mm: f64,
    /// Filament pushed out by the file's own extra length on restart. The slicer's total and the
    /// deposited volume both leave it out.
    pub(super) restart_extra_pushed_mm: [f64; 4],
    /// What each tool pushes out, as the slicer counts it: deposits, `start_repaid_mm` and
    /// `flow_factor_mm`. Per tool as the slicer numbers them.
    pub(super) pushed_mm: [f64; 4],
    /// First `M221` the file's settings do not ask for: its line and multiplier.
    pub(super) unasked_flow_factor: Option<(usize, f64)>,
    pub(super) preextruded: [bool; 4],
    pub(super) stationary_forgiven_dust_mm: [f64; 4],
    pub(super) quantized_micro_bead_e_mm: [f64; 4],
    pub(super) stationary_unbilled_e_mm: [f64; 4],
    pub(super) stationary_unbilled_max_q: [f64; 4],
    pub(super) stationary_unbilled_had_cold: [bool; 4],
    pub(super) stationary_unbilled_line: [usize; 4],
    pub(super) stationary_unbilled_logical: [usize; 4],
    pub(super) stationary_unbilled_feature: [features::FeatureKind; 4],
    pub(super) selected_phys_heads: [bool; 4],
    pub(super) header_used_heads: [bool; 4],
    pub(super) head_parked: [bool; 4],
    pub(super) used_logical_phys_pairs: [[bool; 4]; 4],
    pub(super) declared_nozzles_mm: Option<Vec<f64>>,
    pub(super) declared_nozzle_malformed: bool,
    pub(super) saw_startup_context: bool,
    pub(super) in_body_after_startup: bool,
    pub(super) in_excluded_feature_type: bool,
    pub(super) feed_mm_min: f64,
    pub(super) speed_factor: f64,
    pub(super) speed_factor_backup: f64,
    pub(super) extrude_factor: f64,
    pub(super) temp_target: [f64; 4],
    pub(super) confirmed_temp_c: [Option<f64>; 4],
    pub(super) nozzle_ranges: [(f64, f64); 4],
    /// The head has a known filament that is not an elastomer.
    pub(super) hard_filament: [bool; 4],
    /// Time and heat for swaps that do not wait.
    pub(super) heat: heat::HeatClock,
    pub(super) timed_heat_noted: [bool; 4],
    pub(super) declared: declared::Declared,
    pub(super) tower_blocks: usize,
    pub(super) swap_travel: lift::SwapTravel,
    /// Half of the last printed digit of the current feed rate.
    pub(super) feed_rounding: f64,
    /// The feed was set on the prime tower, the one place where Orca always rounds it to a whole number.
    pub(super) feed_from_tower: bool,
    pub(super) patches: Option<PatchPlan>,
    pub(super) layer_height: f64,
    /// `layer_height` comes from a comment above the current line, not from the default.
    pub(super) layer_height_known: bool,
    pub(super) in_tower: bool,
    pub(super) tower_block: bool,
    pub(super) in_toolchange_ramming: bool,
    pub(super) ramming_vol_mm3: f64,
    pub(super) pa_value: [Option<f64>; 4],
    /// Where the tower zeroed this head's pressure advance, and what the head had printed by then.
    pub(super) pa_reset: [Option<(usize, f64)>; 4],
    pub(super) calibrated: [bool; 4],
    /// The file itself loaded the saved calibration with `FLOW_APPLY_CALIBRATE_K`.
    pub(super) calibration_applied: [bool; 4],
    /// Pressure advance lines the file's own preset did not ask for: heads, first line, how many.
    pub(super) pa_unasked: Option<([bool; 4], usize, usize)>,
    /// First line that names each kind of filament above T3 without a known head.
    pub(super) unmapped_tools: std::collections::BTreeMap<usize, usize>,
    /// The active filament shares a head nobody can name, so its heat and flow are not checked.
    pub(super) on_shared_head: bool,
    /// Pulled-back filament of whichever user of that head is not printing.
    pub(super) other_debt_mm: f64,
    pub(super) other_retract_words: u32,
    /// First line and highest flow above the limit but inside the rounding margin.
    pub(super) flow_at_limit: [Option<(usize, f64)>; 4],
    /// The same for a flow above the usual limit, on a head whose own limit is not in the file.
    pub(super) flow_unproven: [Option<(usize, f64)>; 4],
    pub(super) last_m109: Option<(usize, f64)>,
    pub(super) bed_temp_commands: Vec<(usize, f64)>,
    /// `PRINT_START` gets a bed temperature, so the macro may heat the bed itself.
    pub(super) start_heats_bed: bool,
    /// Last layer printed under each of those commands. 0 before the first layer.
    pub(super) bed_last_layer: Vec<usize>,
    /// The head printed something within [`flow::NEAR_BED_MM`] of the bed.
    pub(super) near_bed: [bool; 4],
    pub(super) lowest_deposit_mm: [f64; 4],
    pub(super) current_bed_temp_c: f64,
    pub(super) active_bed_temp_high_c: f64,
    pub(super) layer1_model_heads: [bool; 4],
    pub(super) layer1_bed_temp_c: Option<f64>,
    pub(super) layer1_bounds_mm: Option<[f64; 4]>,
    pub(super) layer1_tower_bounds_mm: Option<[f64; 4]>,
    /// Box around the outlines of every `EXCLUDE_OBJECT_DEFINE`.
    pub(super) exclude_bounds_mm: Option<[f64; 4]>,
    /// The last `BED_MESH_CALIBRATE` leaves the area to probe to the objects.
    pub(super) adaptive_mesh: bool,
    /// How often the slicer starts an outer wall on layer 1.
    pub(super) layer1_outer_walls: usize,
    /// First line and furthest reach of the prime tower past the back edge, inside
    /// [`motion::TOWER_EDGE_SLACK_MM`].
    pub(super) tower_past_edge: Option<(usize, f64)>,
    pub(super) bed_drop_pending: Option<(usize, f64, f64)>,
    pub(super) stats_layer: Option<usize>,
    pub(super) last_model_layer: Option<usize>,
    pub(super) bed_drop_reported: bool,
    pub(super) max_deposited_z: f64,
    pub(super) total_extruding_moves: usize,
    pub(super) total_lines: usize,
    pub(super) recorder: Option<toolpath::ToolpathRecorder>,
    /// Open while the latest line was an ordinary printed one.
    pub(super) lane: Option<lane::Lane>,
    #[cfg(test)]
    pub(super) lane_was_taken: bool,
    pub(super) last_move_mid: [f64; 3],
    pub(super) last_move_flow_mm3_s: f64,
    pub(super) last_move_flow_cap_mm3_s: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spatial {
    Heights,
    Retry,
    Grid,
}

impl Replay {
    pub(super) fn new(
        policy: &U1GcodeVerifyPolicy,
        support: crate::profiles::SupportSetting,
        preview: bool,
    ) -> Self {
        Self::build(policy, support, preview, Spatial::Grid)
    }

    /// Use the settings the file declares after its moves.
    pub(super) fn read_declarations(&mut self, gcode: &str, policy: &U1GcodeVerifyPolicy) {
        self.declared = declared::Declared::read(gcode, policy);
    }

    /// Flat paths alone reach this queue. Delayed stamps retain the same
    /// coordinates, width and height as the full rasterizer. The cap is 1.5 MiB.
    pub(super) fn stamp(&mut self, [x, y, z]: [f64; 3], [u, v, w]: [f64; 3], r: f64) {
        if self.spatial == Spatial::Grid {
            mark_deposited_segment(&mut self.occ_grid, &mut self.tiles, x, y, z, u, v, w, r);
            return;
        }
        debug_assert_eq!(z, w);
        if self.enable_support_header != Some(false) {
            self.omitted_height = self.omitted_height.max(z as f32);
            return;
        }
        if self.pending.len() == 32_768
            && let Some(old) = self.pending.pop_front()
        {
            self.omitted_height = self.omitted_height.max(old[2] as f32);
        }
        self.pending.push_back([x, y, z, u, v, r]);
    }

    /// Only deposits at or above this query's exact f32 cutoff can change the
    /// fraction. A lower future query may revive discarded paths, forcing replay.
    pub(super) fn prepare_support(&mut self, target_z: f64) -> bool {
        if self.spatial == Spatial::Grid {
            return true;
        }
        let floor = support_floor(target_z, self.layer_height);
        if floor <= self.omitted_height {
            self.spatial = Spatial::Retry;
            return false;
        }
        if self.occ_grid.is_empty() {
            self.occ_grid.resize(GRID_DIM * GRID_DIM, 0.0);
            self.tiles.resize(TILE_DIM * TILE_DIM, Tile::EMPTY);
        }
        for [x, y, z, u, v, r] in self.pending.drain(..) {
            let h = z as f32;
            if h < floor {
                self.omitted_height = self.omitted_height.max(h);
                continue;
            }
            mark_deposited_segment(&mut self.occ_grid, &mut self.tiles, x, y, z, u, v, z, r);
        }
        true
    }

    /// Every spatial query in a heights-only pass must prove clearance from the
    /// global maximum. Discard the partial pass before retrying from the first byte.
    pub(super) fn checked(
        gcode: &str,
        file: &FileSettings,
        policy: &U1GcodeVerifyPolicy,
        support: crate::profiles::SupportSetting,
        preview: bool,
    ) -> Self {
        let done = Self::checked_with(file, policy, support, preview, |state| {
            state.feed(gcode, policy);
            Ok::<_, std::convert::Infallible>(())
        });
        match done {
            Ok(state) => state,
        }
    }

    /// Replays lines that directly follow the ones before. `false` when this pass is of no use.
    pub(super) fn feed(&mut self, lines: &str, policy: &U1GcodeVerifyPolicy) -> bool {
        let mut words = MoveWords::default();
        let mut at = 0;
        while at < lines.len() {
            self.total_lines += 1;
            // Nearly every line of a print is a plain move, and is read without looking for its end first.
            let plain = words.read(lines, at);
            let (end, next) = plain.unwrap_or_else(|| line_end(lines, at));
            let raw = &lines[at..end];
            at = next;
            if plain.is_some() {
                self.process_move(raw, &words, self.total_lines, policy);
            } else {
                self.process(raw, self.total_lines, policy);
            }
            if self.spatial == Spatial::Retry {
                return false;
            }
        }
        true
    }

    /// `each_pass` feeds the whole file from its first byte.
    pub(super) fn checked_with<E>(
        file: &FileSettings,
        policy: &U1GcodeVerifyPolicy,
        support: crate::profiles::SupportSetting,
        preview: bool,
        mut each_pass: impl FnMut(&mut Self) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut spatial = if support.prefer_grid {
            Spatial::Grid
        } else {
            Spatial::Heights
        };
        let declared = declared::Declared::read(file.text(), policy);
        loop {
            let mut state = Self::build(policy, support, preview, spatial);
            state.declared = declared;
            // Avoid repeated reallocations that can fragment WASM memory.
            if spatial == Spatial::Heights
                && support.enabled == Some(false)
                && file.file_bytes > 1024 * 1024
            {
                state.pending.reserve_exact(32_768);
            }
            each_pass(&mut state)?;
            if state.spatial != Spatial::Retry {
                return Ok(state);
            }
            assert!(spatial == Spatial::Heights);
            spatial = Spatial::Grid;
        }
    }

    pub(super) fn build(
        policy: &U1GcodeVerifyPolicy,
        support: crate::profiles::SupportSetting,
        preview: bool,
        spatial: Spatial,
    ) -> Self {
        let recorder = preview.then(toolpath::ToolpathRecorder::new);
        Self {
            violations: ViolationTracker::default(),
            advisories: ViolationTracker::default(),
            heads: Default::default(),
            feature_extrusion: Default::default(),
            support_layers: Default::default(),
            tower_check: Default::default(),
            footing: Default::default(),
            beads: Default::default(),
            homed: false,
            job_end: None,
            current_feature: Default::default(),
            unclassified_line: [None; 4],
            saw_role: false,
            awaiting_role: false,
            unnamed_deposit: None,
            current_layer: 0,
            declared_layers: Default::default(),
            executable_block_open: false,
            last_layer_z_mm: None,
            repeated_heights: 0,
            layer_step_mm: None,
            restart_bed_z_mm: None,
            named_model: None,
            named_preset: None,
            declared_types: Vec::new(),
            declared_presets: Vec::new(),
            material_conflict_lines: [None; 4],
            unknown_macros_seen: Vec::new(),
            spatial,
            pending: Default::default(),
            omitted_height: 0.0,
            tiles: if spatial == Spatial::Grid {
                vec![Tile::EMPTY; TILE_DIM * TILE_DIM]
            } else {
                Vec::new()
            },
            occ_grid: if spatial == Spatial::Grid {
                vec![0.0; GRID_DIM * GRID_DIM]
            } else {
                Vec::new()
            },
            saved_states: HashMap::new(),

            abs_xyz: true,
            abs_e: true,
            arc_plane: ArcPlane::Xy,
            active_logical_tool: 0,
            active_phys_tool: policy.logical_to_physical_map[0].min(3),
            prev_tool_set: false,
            toolchange_count: 0,
            print_changes: Default::default(),
            head_pickups: [0; 4],
            saw_slicer_config_headers: false,
            initial_layer_line_width_raw: None,
            printed_brim: false,
            brim_type: None,
            brim_width_mm: None,
            brim_object_gap_mm: None,
            elefant_foot_compensation_mm: None,
            enable_support_header: support.enabled,
            support_setting_conflict: support.conflict,
            overhang_unsupported_low_z_area_mm2: 0.0,
            overhang_unsupported_total_area_mm2: 0.0,
            overhang_first_line: None,
            overhang_first_z_mm: 0.0,

            // Physical position (`last_pos`), G92/SET_GCODE_OFFSET coordinate offset (`base_pos`),
            // and Klipper `homing_position` per `gcode_move.py:255-273`.
            last_x: 0.0f64,
            last_y: 0.0f64,
            last_z: 0.0f64,
            pos_z_hi_delta: 0.0f64,
            base_z_hi_delta: 0.0f64,
            base_x: 0.0f64,
            base_y: 0.0f64,
            base_z: 0.0f64,
            homing_x: 0.0f64,
            homing_y: 0.0f64,
            homing_z: 0.0f64,
            homing_e: 0.0f64,
            pos_x_known: false,
            pos_y_known: false,
            pos_z_known: false,

            last_e: [0.0f64; 4],
            base_e: [0.0f64; 4],
            retract_debt_mm: [0.0f64; 4],
            retract_words: [0; 4],
            start_repaid_mm: 0.0,
            flow_factor_mm: 0.0,
            restart_extra_pushed_mm: [0.0; 4],
            pushed_mm: [0.0; 4],
            unasked_flow_factor: None,
            preextruded: [false; 4],
            stationary_forgiven_dust_mm: [0.0f64; 4],
            quantized_micro_bead_e_mm: [0.0f64; 4],
            stationary_unbilled_e_mm: [0.0f64; 4],
            stationary_unbilled_max_q: [0.0f64; 4],
            stationary_unbilled_had_cold: [false; 4],
            stationary_unbilled_line: [0usize; 4],
            stationary_unbilled_logical: [0usize; 4],
            stationary_unbilled_feature: Default::default(),
            selected_phys_heads: [false; 4],
            header_used_heads: [false; 4],
            head_parked: [false; 4],
            used_logical_phys_pairs: [[false; 4]; 4],
            declared_nozzles_mm: None,
            declared_nozzle_malformed: false,
            saw_startup_context: false,
            in_body_after_startup: false,
            in_excluded_feature_type: false,

            // Snapmaker U1 Klipper `gcode_move.py:45-46` initializes motion speed to 25 mm/s (1500 mm/min).
            feed_mm_min: 1500.0f64,
            speed_factor: 1.0f64,
            speed_factor_backup: 1.0f64,
            extrude_factor: 1.0f64,

            temp_target: [0.0f64; 4],
            confirmed_temp_c: [None; 4],
            nozzle_ranges: std::array::from_fn(|i| policy.nozzle_range(i)),
            hard_filament: std::array::from_fn(|i| {
                crate::profiles::parse_polymer_kind(&policy.head_polymers[i])
                    .is_some_and(|kind| !kind.is_elastomer())
            }),
            heat: Default::default(),
            timed_heat_noted: [false; 4],
            declared: declared::Declared::policy_only(policy),
            tower_blocks: 0,
            swap_travel: Default::default(),
            feed_rounding: 0.0,
            feed_from_tower: false,
            patches: None,
            layer_height: 0.2,
            layer_height_known: false,
            in_tower: false,
            tower_block: false,
            in_toolchange_ramming: false,
            ramming_vol_mm3: 0.0,
            pa_value: [None; 4],
            pa_reset: [None; 4],
            calibrated: [false; 4],
            calibration_applied: [false; 4],
            pa_unasked: None,
            unmapped_tools: Default::default(),
            on_shared_head: false,
            other_debt_mm: 0.0,
            other_retract_words: 0,
            flow_at_limit: [None; 4],
            flow_unproven: [None; 4],
            last_m109: None,
            bed_temp_commands: Vec::new(),
            start_heats_bed: false,
            bed_last_layer: Vec::new(),
            near_bed: [false; 4],
            lowest_deposit_mm: [f64::INFINITY; 4],
            current_bed_temp_c: 0.0,
            active_bed_temp_high_c: 0.0,
            layer1_model_heads: [false; 4],
            layer1_bed_temp_c: None,
            layer1_bounds_mm: None,
            layer1_tower_bounds_mm: None,
            exclude_bounds_mm: None,
            adaptive_mesh: false,
            layer1_outer_walls: 0,
            tower_past_edge: None,
            bed_drop_pending: None,
            stats_layer: None,
            last_model_layer: None,
            bed_drop_reported: false,

            max_deposited_z: 0.0f64,
            total_extruding_moves: 0usize,
            total_lines: 0usize,
            recorder,
            lane: None,
            #[cfg(test)]
            lane_was_taken: false,
            last_move_mid: [135.0, 135.0, 0.2],
            last_move_flow_mm3_s: 0.0,
            last_move_flow_cap_mm3_s: 0.0,
        }
    }
}

#[cfg(test)]
mod height_tests {
    use super::*;

    const WALL: &str = "; filament_type = PLA\n; nozzle_diameter = 0.4\n; layer_height = 0.2\n\
        M83\nM109 S220\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
        G1 X35 Y40 Z1 F1200\nG1 X125 E2\nG1 X100 Y35\n";

    // Force the original grid path as an independent control even on a flat print.
    fn compare(tail: &str, needs_grid: bool) -> U1GcodeVerifyReport {
        compare_on(WALL, tail, needs_grid)
    }

    fn compare_on(header: &str, tail: &str, needs_grid: bool) -> U1GcodeVerifyReport {
        let gcode = format!("{header}{tail}\n; enable_support = 0\n");
        let file = FileSettings::read(&gcode);
        let (policy, support) =
            crate::profiles::auto_policy_from_gcode(&gcode).with_settings(&file);
        let mut exact = Replay::new(&policy, support, true);
        exact.read_declarations(&gcode, &policy);
        for (index, raw) in gcode.lines().enumerate() {
            exact.total_lines = index + 1;
            exact.process(raw, index + 1, &policy);
        }
        let exact = exact.finish_with_preview(&policy);
        let fast = Replay::checked(&gcode, &file, &policy, support, true);
        assert_eq!(fast.spatial == Spatial::Grid, needs_grid, "{tail}");
        let fast = fast.finish_with_preview(&policy);
        assert_eq!(
            serde_json::to_vec(&fast.meta).unwrap(),
            serde_json::to_vec(&exact.meta).unwrap()
        );
        assert_eq!(fast.segments, exact.segments);
        fast.meta.report
    }

    #[test]
    fn vertical_clearance_preserves_contacts_and_arc_travel() {
        compare("G1 Z0.84\nG1 X50 Y45", false);
        let low = compare("G1 Z0.83995\nG1 X50 Y45", true);
        assert!(
            low.violations
                .iter()
                .any(|v| v.code == "TRAVEL_THROUGH_DEPOSITED_PART")
        );
        compare("G2 I5 J0 Z1.5", false);
        compare("G2 I5 J0 Z1.5 E1", true);
        compare("G1 E-1\nG1 X50 Y45 Z0.7 E2", true);
        compare("G1 Z9\nG1 X140 E2\nG1 X145\nG1 Z0.6\nG1 X120", true);
        compare("SET_GCODE_OFFSET Z_ADJUST=-0.22 MOVE=1", true);
        compare(
            "SAVE_GCODE_STATE NAME=p\nG1 Z1.5\nRESTORE_GCODE_STATE NAME=p MOVE=1",
            true,
        );
    }

    #[test]
    fn supports_use_real_prior_deposits_and_replay_on_lower_cutoff() {
        let anchored = compare("G1 X35 Y40 Z1.35\n;TYPE:Overhang wall\nG1 X125 E2", false);
        let risk = |r: &U1GcodeVerifyReport| {
            r.violations
                .iter()
                .any(|v| v.code == "UNSUPPORTED_OVERHANG_NO_SUPPORT")
        };
        assert!(!risk(&anchored));
        let open = compare(
            "G1 X35 Y40 Z1.35001\n;TYPE:Overhang wall\nG1 X125 E2",
            false,
        );
        assert!(risk(&open));
        compare(
            "G1 X35 Y40 Z1.36\n;TYPE:Overhang wall\nG1 X125 E2\n;HEIGHT:0.5\nG1 X35 Z1.4\nG1 X125 E2",
            true,
        );
    }

    #[test]
    fn high_layers_large_nozzles_and_by_object_descents_match_the_grid() {
        for z in [256.0_f64, 256.0000152, 256.000016, 269.9999847, 270.0] {
            let header = WALL
                .replace("0.4", "0.6")
                .replace("Z1 F", &format!("Z{z} F"));
            assert_eq!(
                crate::profiles::auto_policy_from_gcode(&header).heads[0].diameter_um,
                Some(600)
            );
            compare_on(&header, &format!("G1 X50 Y45 Z{}", z - 0.15999), false);
            compare_on(&header, &format!("G1 X50 Y45 Z{}", z - 0.16005), true);
        }
        compare(
            "G1 X35 Y40 Z3\nG1 X125 E2\nG1 X180 Y180\nG1 Z0.2\nG1 X200 E0.5",
            true,
        );
        compare("SET_GCODE_OFFSET Z=0 MOVE=0\nG1 X45 Y50", false);
        compare(
            "SAVE_GCODE_STATE NAME=p\nG1 Z3\nRESTORE_GCODE_STATE NAME=p",
            false,
        );
        let plain = compare("G1 X50 Y45", false);
        let inline = compare("G1 X50 Y45 ; nozzle_diameter = 0.6", false);
        assert_eq!(
            serde_json::to_vec(&plain).unwrap(),
            serde_json::to_vec(&inline).unwrap()
        );
    }

    #[test]
    fn long_first_layer_overhang_keeps_evicted_anchors_in_the_public_verifier() {
        let tail = "G1 X101 E0.01\nG1 X100 E0.01\n".repeat(16_384)
            + "G1 X35 Y40 Z1.2\n;TYPE:Overhang wall\nG1 X125 E2";
        let expected = compare(&tail, true);
        let gcode = format!("{WALL}{tail}\n; enable_support = 0\n");
        let policy = crate::profiles::auto_policy_from_gcode(&gcode);
        let actual = verify_u1_gcode(&gcode, &policy);
        assert_eq!(
            serde_json::to_vec(&actual).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        assert!(
            !actual
                .violations
                .iter()
                .any(|v| v.code == "UNSUPPORTED_OVERHANG_NO_SUPPORT")
        );
    }

    #[test]
    fn dense_overhang_and_by_object_routes_keep_the_full_report() {
        compare(
            &";TYPE:Overhang wall\nG1 X125 E2\nG1 X45 E2\n".repeat(12),
            true,
        );
        compare("G1 X35 Y40 Z1.2\n; print_sequence = by object", true);
        compare("G1 X35 Y40 Z1.2\n; print_sequence = by layer", false);
    }

    #[test]
    fn evicted_material_can_never_disappear_from_a_relevant_query() {
        let mut state = Replay::build(
            &U1GcodeVerifyPolicy::default(),
            crate::profiles::SupportSetting {
                enabled: Some(false),
                ..Default::default()
            },
            false,
            Spatial::Heights,
        );
        for _ in 0..32_768 {
            state.stamp([35., 40., 1.], [85., 40., 1.], 0.4);
        }
        assert_eq!(state.pending.len(), 32_768);
        state.stamp([105., 40., 1.], [125., 40., 1.], 0.4);
        assert_eq!(state.pending.len(), 32_768);
        assert!(!state.prepare_support(1.35));
        assert!(state.spatial == Spatial::Retry);
    }
}
