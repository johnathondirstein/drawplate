#![forbid(unsafe_code)]

//! WebAssembly (`wasm32-unknown-unknown`) API for Drawplate for Snapmaker U1.
//! Runs 100% locally inside the user's browser: zero files uploaded, zero install.
//! Heavy payloads (`Float32Array` toolpath segments, converted `.3mf`, X-ray PNG)
//! return directly as typed arrays without JSON byte-array overhead.

use drawplate_3mf::{
    BambuConvertOptions, BambuTranspileReceipt, MultiBodyVolumePart, StlConvertOptions,
    build_multibody_3mf_bytes, convert_bambu_3mf_to_u1, convert_stl_bytes,
    mesh3mf::{MAX_TOTAL_POINTS, MAX_TOTAL_TRIANGLES},
    sliced::PlateInfo,
    split_3mf_by_bed_temp,
};
use drawplate_contracts::{DesignDoc, FilamentKind, MeshBuffers};
use drawplate_u1_core::gcode_file::GcodeFile;
use drawplate_u1_core::{
    FlightCheckReceipt, ScarMapSummary, ShowcaseGcodeVariant, ToolpathPreviewData,
    U1GcodeVerifyPolicy, U1GcodeVerifyReport, VisualCompilerReport, build_reference_four_head_3mf,
    build_showcase_nozzle_caddy_3mf, build_showcase_nozzle_caddy_gcode,
    compute_flight_check_receipt, compute_scar_map, decode_gcode_bytes,
    mesh3mf::{Scene3mf, load_3mf_scene_from_bytes},
    preview_sheet_from_bytes,
    profiles::{build_u1_printer_profile, gcode_with_archive_settings, resolve_policy_for_plate},
    run_offline_proof_suite, suggest_safe_gcode_patch, verify_and_extract_toolpath,
    verify_u1_gcode,
};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum InferredMaterials {
    Live,
    Archive,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyOptions {
    plate: Option<u32>,
    allow_full_bed: Option<bool>,
    allow_high_swaps: Option<bool>,
    expected_filename: Option<String>,
    preset: Option<String>,
    nozzle_mm: Option<f64>,
    polymers: Option<[String; 4]>,
    /// A loadout supplied automatically must not count as the owner's confirmation.
    inferred_materials: Option<InferredMaterials>,
    /// Context of a plate extracted before checking. Never an owner's override.
    source_archive: Option<PlateInfo>,
    /// What the telemetry recorder kept and dropped. Read only by the run audit.
    coverage: Option<drawplate_u1_core::TelemetryCoverage>,
    /// Size of the `.gcode.3mf` the printer ran. Needed only when the caller passes the G-code
    /// taken out of an archive, and ignored for a whole archive. Read only by the run audit.
    #[serde(alias = "container_bytes")]
    container_bytes: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConvertOptions {
    nozzle_mm: Option<f64>,
    polymers: Option<Vec<String>>,
    target_head: Option<u8>,
    unit_scale: Option<f64>,
    preserve_source_loadout: Option<bool>,
    promote_zero_scar_support: Option<bool>,
    #[serde(default)]
    enable_supports: Option<bool>,
    buddy: Option<String>,
    render_xray: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FidelityDiffReport {
    source_objects: usize,
    output_objects: usize,
    source_triangles: usize,
    output_triangles: usize,
    output_extruders: Vec<u8>,
    fits_u1_bed: bool,
    auto_centered: bool,
    suspected_unit: Option<String>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConvertInspectReport {
    receipt: BambuTranspileReceipt,
    fidelity_diff: FidelityDiffReport,
    scar_map: ScarMapSummary,
    xray_report: Option<VisualCompilerReport>,
    xray_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReceiptEnvelope {
    receipt: FlightCheckReceipt,
    report: U1GcodeVerifyReport,
}

/// Zero-copy result handle for G-code verification + Canvas2D toolpath exploration.
#[wasm_bindgen]
pub struct GcodePreviewResult {
    metadata_json: String,
    receipt_json: String,
    segments: Vec<f32>,
}

#[wasm_bindgen]
impl GcodePreviewResult {
    #[wasm_bindgen(js_name = metadataJson)]
    pub fn metadata_json(&self) -> String {
        self.metadata_json.clone()
    }

    #[wasm_bindgen(js_name = receiptJson)]
    pub fn receipt_json(&self) -> String {
        self.receipt_json.clone()
    }

    /// Moves the packed stride-7 segment buffer out as a `Float32Array` (zero JSON overhead).
    #[wasm_bindgen(js_name = takeSegments)]
    pub fn take_segments(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.segments)
    }
}

/// Zero-copy result handle for `.3mf` conversion, round-trip Fidelity Diff, and decoupled X-ray.
#[wasm_bindgen]
pub struct Convert3mfResult {
    report_json: String,
    output_3mf_bytes: Vec<u8>,
    xray_png_bytes: Option<Vec<u8>>,
    mesh_positions: Vec<f32>,
    mesh_extruders: Vec<u8>,
    scar_classes: Vec<u8>,
}

#[wasm_bindgen]
impl Convert3mfResult {
    #[wasm_bindgen(js_name = reportJson)]
    pub fn report_json(&self) -> String {
        self.report_json.clone()
    }

    #[wasm_bindgen(js_name = take3mfBytes)]
    pub fn take_3mf_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output_3mf_bytes)
    }

    #[wasm_bindgen(js_name = takeMeshPositions)]
    pub fn take_mesh_positions(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.mesh_positions)
    }

    #[wasm_bindgen(js_name = takeMeshExtruders)]
    pub fn take_mesh_extruders(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.mesh_extruders)
    }

    /// One class per preview triangle: 0 clean, 1 support reaches the bed, 2 support lands on the model.
    #[wasm_bindgen(js_name = takeScarClasses)]
    pub fn take_scar_classes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.scar_classes)
    }

    #[wasm_bindgen(js_name = takeXrayPng)]
    pub fn take_xray_png(&mut self) -> Option<Vec<u8>> {
        self.xray_png_bytes.take()
    }
}

#[wasm_bindgen]
pub fn inspect_upload_kind(bytes: &[u8]) -> String {
    if let Some(kind) = drawplate_3mf::stl::kind(bytes) {
        return kind.into();
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let Ok(names) = drawplate_3mf::zip_entry_names(bytes) else {
            return "unknown".into();
        };
        if names.iter().any(|name| {
            name.to_ascii_lowercase()
                .strip_prefix("metadata/plate_")
                .and_then(|s| s.strip_suffix(".gcode"))
                .is_some_and(|s| !s.is_empty() && !s.contains('/'))
        }) {
            return "sliced_3mf".into();
        }
        return "project_3mf".into();
    }
    if let Ok(text) = decode_gcode_bytes(bytes, &Default::default())
        && text.trim_start_matches('\u{feff}').lines().any(|line| {
            let line = line.trim_start();
            let command = line
                .trim_start_matches(['N', 'n'])
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start();
            matches!(
                command.as_bytes(),
                [b'G' | b'g' | b'M' | b'm' | b'T' | b't', b'0'..=b'9', ..]
            ) || command.starts_with("PRINT_START")
                || command.starts_with("SET_VELOCITY_LIMIT")
        })
    {
        return "gcode".into();
    }
    "unknown".into()
}

#[wasm_bindgen]
pub fn inspect_sliced_3mf(bytes: &[u8]) -> Result<String, JsValue> {
    let metadata = drawplate_3mf::sliced::inspect(bytes).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&metadata).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn extract_sliced_plate(bytes: &[u8], entry_name: &str) -> Result<Vec<u8>, JsValue> {
    drawplate_3mf::sliced::extract_plate(bytes, entry_name).map_err(|e| JsValue::from_str(&e))
}

#[wasm_bindgen]
pub fn repack_sliced_plate(
    bytes: &[u8],
    entry_name: &str,
    patched_gcode: &[u8],
) -> Result<Vec<u8>, JsValue> {
    drawplate_3mf::passport::repack_plate_checked(bytes, entry_name, patched_gcode)
        .map(|repacked| repacked.bytes)
        .map_err(|e| JsValue::from_str(&e))
}

#[wasm_bindgen]
pub fn sanitize_project_3mf(bytes: &[u8]) -> Result<Vec<u8>, JsValue> {
    drawplate_3mf::sliced::sanitize_project_3mf(bytes).map_err(|e| JsValue::from_str(&e))
}

fn mesh_buffers(scene: &Scene3mf, warnings: &mut Vec<String>) -> (Vec<f32>, Vec<u8>) {
    let parts = scene
        .parts
        .iter()
        .zip(&scene.triangle_paint)
        .zip(&scene.meta)
        .filter(|(_, meta)| meta.prints())
        .map(|(part, _)| part);
    let count: usize = parts.clone().map(|(p, _)| p.tris.len()).sum();
    if count > 250_000 {
        warnings.push(
            "The 3D preview is limited to 250,000 triangles. The full model is in the project."
                .into(),
        );
        return Default::default();
    }
    if parts.clone().any(|(p, _)| !(1..=4).contains(&p.extruder)) {
        return Default::default();
    }
    let mut positions = Vec::with_capacity(count * 9);
    let mut extruders = Vec::with_capacity(count);
    if parts.clone().any(|(_, p)| p.contains(&u8::MAX)) {
        warnings.push(
            "Subdivided paint uses the part head in the preview. Inspect individual painted regions in Orca."
                .into(),
        );
    }
    for (part, paint) in parts {
        for (triangle, &head) in part.tris.iter().zip(paint) {
            for &index in triangle {
                let xyz = part.verts[index as usize].map(|v| v as f32);
                if !xyz.iter().all(|v| v.is_finite()) {
                    return Default::default();
                }
                positions.extend(xyz);
            }
            extruders.push(if (1..=4).contains(&head) {
                head
            } else {
                part.extruder
            });
        }
    }
    (positions, extruders)
}

fn parse_verify_options(options_json: &str) -> Result<VerifyOptions, JsValue> {
    if options_json.trim().is_empty() {
        Ok(VerifyOptions::default())
    } else {
        serde_json::from_str(options_json)
            .map_err(|e| JsValue::from_str(&format!("Invalid verify options: {e}")))
    }
}

/// `resolve` reads the settings of the G-code: preset, nozzle, materials, archive.
fn resolve_verify_policy(
    resolve: impl FnOnce(
        Option<&str>,
        Option<f64>,
        Option<[&str; 4]>,
        Option<&PlateInfo>,
    ) -> Result<U1GcodeVerifyPolicy, String>,
    opts: &VerifyOptions,
    plate: Option<&PlateInfo>,
) -> Result<U1GcodeVerifyPolicy, String> {
    let poly_refs = opts
        .polymers
        .as_ref()
        .map(|p| [p[0].as_str(), p[1].as_str(), p[2].as_str(), p[3].as_str()]);
    let plate = plate.or(opts.source_archive.as_ref());
    let mut policy = resolve(opts.preset.as_deref(), opts.nozzle_mm, poly_refs, plate)?;
    if let Some(source) = &opts.inferred_materials
        && policy.policy_source == "custom"
    {
        policy.policy_source = match source {
            InferredMaterials::Live => "live",
            InferredMaterials::Archive => "archive",
        }
        .into();
    }
    policy.allow_full_bed = opts.allow_full_bed.unwrap_or(false);
    policy.allow_high_swaps = opts.allow_high_swaps.unwrap_or(false);
    Ok(policy)
}

/// Returns the version identifier of the Drawplate WASM engine.
#[wasm_bindgen]
pub fn api_version() -> String {
    format!("drawplate-wasm/{}", env!("CARGO_PKG_VERSION"))
}

type CheckedInput<'a> = (std::borrow::Cow<'a, [u8]>, Option<PlateInfo>);

fn verification_input(bytes: &[u8], plate: Option<u32>) -> Result<CheckedInput<'_>, String> {
    if plate == Some(0) {
        return Err("Plate numbers start at 1.".into());
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return drawplate_3mf::sliced::selected_gcode(bytes, plate)
            .map(|(data, info)| (data.into(), Some(info)));
    }
    drawplate_3mf::fits_in_browser(bytes.len())?;
    Ok((bytes.into(), None))
}

/// Checks a plate while it is being unpacked, so that the page never holds all of its G-code. `None`
/// for loose G-code, and for a plate that has to be in memory to check it or to say what is wrong.
fn verify_packed<T>(
    bytes: &[u8],
    opts: &VerifyOptions,
    check: impl FnOnce(
        &mut GcodeFile<drawplate_3mf::EntryReader<'_>>,
        &U1GcodeVerifyPolicy,
    ) -> std::io::Result<T>,
) -> Option<(T, PlateInfo)> {
    if !bytes.starts_with(b"PK\x03\x04") || opts.plate == Some(0) {
        return None;
    }
    let (source, plate) = drawplate_3mf::sliced::selected_reader(bytes, opts.plate).ok()?;
    let mut file = GcodeFile::open(source).ok()??;
    let policy = resolve_verify_policy(
        |preset, nozzle, polymers, archive| file.resolve_policy(preset, nozzle, polymers, archive),
        opts,
        Some(&plate),
    )
    .ok()?;
    Some((check(&mut file, &policy).ok()?, plate))
}

fn resolve_text_policy(
    text: &str,
    opts: &VerifyOptions,
    plate: Option<&PlateInfo>,
) -> Result<U1GcodeVerifyPolicy, JsValue> {
    resolve_verify_policy(
        |preset, nozzle, polymers, archive| {
            resolve_policy_for_plate(text, preset, nozzle, polymers, archive)
        },
        opts,
        plate,
    )
    .map_err(|e| JsValue::from_str(&e))
}

/// Verify raw G-code or one numbered plate of a sliced archive.
#[wasm_bindgen]
pub fn verify_gcode_bytes(bytes: &[u8], options_json: &str) -> Result<String, JsValue> {
    let opts = parse_verify_options(options_json)?;
    if let Some(((mut report, _), plate)) =
        verify_packed(bytes, &opts, |file, policy| file.verify(policy))
    {
        report.note_plate(Some(&plate));
        return serde_json::to_string(&report)
            .map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")));
    }
    let (selected, plate) =
        verification_input(bytes, opts.plate).map_err(|e| JsValue::from_str(&e))?;
    let bytes = selected.as_ref();
    let mut report = match decode_gcode_bytes(bytes, &U1GcodeVerifyPolicy::default()) {
        Ok(text) => {
            let policy = resolve_text_policy(text, &opts, plate.as_ref())?;
            verify_u1_gcode(text, &policy)
        }
        Err(invalid_report) => *invalid_report,
    };
    report.note_plate(plate.as_ref());
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))
}

/// Convenience string wrapper around `verify_gcode_bytes`.
#[wasm_bindgen]
pub fn verify_gcode_json(gcode: &str, options_json: &str) -> Result<String, JsValue> {
    verify_gcode_bytes(gcode.as_bytes(), options_json)
}

/// Verify raw G-code bytes and return both the deterministic `drawplate.receipt/v1` and full report.
#[wasm_bindgen]
pub fn verify_gcode_receipt_json(bytes: &[u8], options_json: &str) -> Result<String, JsValue> {
    let opts = parse_verify_options(options_json)?;
    if let Some(((mut report, receipt), plate)) =
        verify_packed(bytes, &opts, |file, policy| file.verify(policy))
    {
        report.note_plate(Some(&plate));
        return serde_json::to_string(&VerifyReceiptEnvelope { receipt, report })
            .map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")));
    }
    let (selected, plate) =
        verification_input(bytes, opts.plate).map_err(|e| JsValue::from_str(&e))?;
    let bytes = selected.as_ref();
    let default_policy = U1GcodeVerifyPolicy::default();
    let (policy, mut report) = match decode_gcode_bytes(bytes, &default_policy) {
        Ok(text) => {
            let policy = resolve_text_policy(text, &opts, plate.as_ref())?;
            let rep = verify_u1_gcode(text, &policy);
            (policy, rep)
        }
        Err(invalid_report) => (default_policy, *invalid_report),
    };
    report.note_plate(plate.as_ref());
    let receipt = compute_flight_check_receipt(bytes, &policy, &report);
    serde_json::to_string(&VerifyReceiptEnvelope { receipt, report })
        .map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))
}

/// Verify G-code and extract packed toolpaths, markers and a `drawplate.receipt/v1` together.
/// A path that needs earlier material outside the fast replay window restarts on the full grid.
#[wasm_bindgen]
pub fn extract_gcode_preview_bytes(
    bytes: &[u8],
    options_json: &str,
) -> Result<GcodePreviewResult, JsValue> {
    let opts = parse_verify_options(options_json)?;
    if let Some(((mut data, receipt), plate)) =
        verify_packed(bytes, &opts, |file, policy| file.verify_with_toolpath(policy))
    {
        data.meta.report.note_plate(Some(&plate));
        return preview_result(data, &receipt);
    }
    let (selected, plate) =
        verification_input(bytes, opts.plate).map_err(|e| JsValue::from_str(&e))?;
    let bytes = selected.as_ref();
    let default_policy = U1GcodeVerifyPolicy::default();
    let (policy, mut data) = match decode_gcode_bytes(bytes, &default_policy) {
        Ok(text) => {
            let policy = resolve_text_policy(text, &opts, plate.as_ref())?;
            let d = verify_and_extract_toolpath(text, &policy);
            (policy, d)
        }
        Err(invalid_report) => (
            default_policy.clone(),
            drawplate_u1_core::verify_and_extract_toolpath_bytes(bytes, &default_policy)
                .with_report_override(*invalid_report),
        ),
    };
    data.meta.report.note_plate(plate.as_ref());
    let receipt = compute_flight_check_receipt(bytes, &policy, &data.meta.report);
    preview_result(data, &receipt)
}

fn preview_result(
    data: ToolpathPreviewData,
    receipt: &FlightCheckReceipt,
) -> Result<GcodePreviewResult, JsValue> {
    let metadata_json = serde_json::to_string(&data.meta)
        .map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))?;
    let receipt_json = serde_json::to_string(receipt)
        .map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))?;
    Ok(GcodePreviewResult {
        metadata_json,
        receipt_json,
        segments: data.segments,
    })
}

/// Convert a `.3mf` archive into a native 4-head Snapmaker U1 `.3mf`, verify it with a
/// round-trip Fidelity Diff reopen, and independently render its 6-panel X-ray PNG.
#[wasm_bindgen]
pub fn convert_and_inspect_3mf(
    input_3mf: &[u8],
    options_json: &str,
) -> Result<Convert3mfResult, JsValue> {
    let (opts, profile) =
        conversion_options(options_json, Some(input_3mf)).map_err(|e| JsValue::from_str(&e))?;
    let convert_opts = BambuConvertOptions {
        enable_supports: opts.enable_supports.unwrap_or(false),
        zero_scar_supports: opts.promote_zero_scar_support.unwrap_or(false),
        preserve_source_loadout: opts.preserve_source_loadout.unwrap_or(false),
    };

    let receipt = convert_bambu_3mf_to_u1(input_3mf, &profile, &convert_opts)
        .map_err(|e| JsValue::from_str(&e))?;
    let (objects, triangles) = load_3mf_scene_from_bytes(input_3mf)
        .map(|scene| {
            scene
                .parts
                .iter()
                .zip(&scene.meta)
                .filter(|(_, meta)| meta.prints())
                .fold((0, 0), |(n, tris), (part, _)| {
                    (n + 1, tris + part.tris.len())
                })
        })
        .unwrap_or_default();
    inspect_conversion(receipt, opts, objects, triangles, false)
}

/// A `project` has a nozzle of its own, and maybe line widths that fit no other. An `.stl` has none.
fn conversion_options(
    options_json: &str,
    project: Option<&[u8]>,
) -> Result<(ConvertOptions, drawplate_contracts::PrinterProfile), String> {
    let opts: ConvertOptions = if options_json.trim().is_empty() {
        ConvertOptions::default()
    } else {
        serde_json::from_str(options_json).map_err(|e| format!("Invalid convert options: {e}"))?
    };

    let nozzle_mm = opts
        .nozzle_mm
        .unwrap_or_else(|| project.map_or(0.4, drawplate_3mf::project_u1_nozzle_mm));
    let poly_refs = match opts.polymers.as_deref() {
        Some([a, b, c, d]) => Some([a.as_str(), b.as_str(), c.as_str(), d.as_str()]),
        Some(_) => return Err("Choose one material for each of the four heads.".to_owned()),
        None => None,
    };
    let profile = build_u1_printer_profile(nozzle_mm, poly_refs)?;

    Ok((opts, profile))
}

#[wasm_bindgen]
pub fn prepare_stl_for_u1(bytes: &[u8], opts_json: &str) -> Result<Convert3mfResult, JsValue> {
    // `conversion_options` has already checked the nozzle and the four materials.
    let (opts, profile) =
        conversion_options(opts_json, None).map_err(|e| JsValue::from_str(&e))?;
    // With no materials given, use the same loadout as the `.3mf` path.
    let polymers = opts
        .polymers
        .clone()
        .and_then(|names| <[String; 4]>::try_from(names).ok())
        .unwrap_or_else(|| {
            profile
                .effective_toolheads()
                .map(|slot| slot.filament.slicer_label().to_owned())
        });
    let (receipt, suspect) = convert_stl_bytes(
        bytes,
        &StlConvertOptions {
            nozzle_mm: Some(opts.nozzle_mm.unwrap_or(0.4)),
            polymers: Some(polymers),
            target_head: opts.target_head,
            unit_scale: opts.unit_scale,
            enable_supports: opts.enable_supports.unwrap_or(false),
            zero_scar_supports: opts.promote_zero_scar_support.unwrap_or(false),
        },
    )
    .map_err(|e| JsValue::from_str(&e))?;
    let triangles = receipt.triangle_count;
    inspect_conversion(receipt, opts, 1, triangles, suspect)
}

fn inspect_conversion(
    mut receipt: BambuTranspileReceipt,
    opts: ConvertOptions,
    source_objects: usize,
    source_triangles: usize,
    suspect: bool,
) -> Result<Convert3mfResult, JsValue> {
    let output_3mf_bytes = std::mem::take(&mut receipt.output_bytes);
    let mut warnings = receipt.polymer_warnings.clone();
    let mut mesh: (Vec<f32>, Vec<u8>) = Default::default();
    let mut scar_classes = Vec::new();
    let mut scar_map = compute_scar_map(&[], 45.0).summary;
    let (output_objects, output_triangles, output_extruders, fits_u1_bed) =
        match load_3mf_scene_from_bytes(&output_3mf_bytes) {
            Ok(scene) => {
                mesh = mesh_buffers(&scene, &mut warnings);
                let mut fits = true;
                let mut out_parts = Vec::new();
                for (part, meta) in scene.parts.into_iter().zip(scene.meta) {
                    if !meta.prints() {
                        continue;
                    }
                    let [ox, oy] = meta.plate_offset_mm;
                    if [ox, oy, 0.0].into_iter().enumerate().any(|(axis, offset)| {
                        part.aabb_min[axis] - offset < -0.5 || part.aabb_max[axis] - offset > 270.5
                    }) {
                        fits = false;
                        warnings.push(format!(
                            "Part '{}' extends outside the 270×270×270 mm U1 build volume.",
                            part.name
                        ));
                    }
                    out_parts.push(part);
                }
                let scars = compute_scar_map(&out_parts, 45.0);
                scar_map = scars.summary;
                // Empty whenever the preview mesh is empty, so the two stay aligned.
                if !mesh.1.is_empty() {
                    scar_classes = scars.classes;
                }
                let tris: usize = out_parts.iter().map(|p| p.tris.len()).sum();
                let mut exts: Vec<u8> = out_parts.iter().map(|p| p.extruder).collect();
                exts.sort_unstable();
                exts.dedup();
                (out_parts.len(), tris, exts, fits)
            }
            Err(e) => {
                warnings.push(format!("Round-trip geometry verification failed: {e}"));
                (0, 0, Vec::new(), false)
            }
        };

    let fidelity_diff = FidelityDiffReport {
        source_objects,
        auto_centered: receipt.auto_centered,
        suspected_unit: suspect.then(|| "inch".into()),
        output_objects,
        source_triangles,
        output_triangles,
        output_extruders,
        fits_u1_bed,
        warnings,
    };

    // Independent X-ray render: conversion succeeds even if X-ray fails on an exotic mesh.
    let buddy = opts
        .buddy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto");
    let (xray_report, xray_error, xray_png_bytes) = if opts.render_xray.unwrap_or(true) {
        match preview_sheet_from_bytes(&output_3mf_bytes, buddy, false) {
            Ok((rep, png)) => (Some(rep), None, Some(png)),
            Err(err) => (None, Some(err), None),
        }
    } else {
        (None, None, None)
    };

    let report = ConvertInspectReport {
        receipt,
        fidelity_diff,
        scar_map,
        xray_report,
        xray_error,
    };
    let report_json = serde_json::to_string(&report)
        .map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))?;

    Ok(Convert3mfResult {
        report_json,
        output_3mf_bytes,
        mesh_positions: mesh.0,
        mesh_extruders: mesh.1,
        scar_classes,
        xray_png_bytes,
    })
}

/// The built-in overhang bridge part, for comparing normal and easy-peel supports.
#[wasm_bindgen]
pub fn sample_peel_test_stl() -> Vec<u8> {
    drawplate_3mf::build_peel_test_stl()
}

/// Render a 1200x800 6-panel X-ray diagnostics PNG directly in memory from `.3mf` bytes.
#[wasm_bindgen]
pub fn render_preview_sheet_png(input_3mf: &[u8], buddy: &str) -> Result<Vec<u8>, JsValue> {
    let b = if buddy.trim().is_empty() {
        "auto"
    } else {
        buddy.trim()
    };
    let (_report, png) =
        preview_sheet_from_bytes(input_3mf, b, false).map_err(|e| JsValue::from_str(&e))?;
    Ok(png)
}

/// Run the built-in 18-case mathematical oracle, mutation trap, and 3MF X-ray self-test suite.
#[wasm_bindgen]
pub fn run_offline_proofs_json() -> Result<String, JsValue> {
    let report = run_offline_proof_suite();
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))
}

/// Return an original 4-head reference `.3mf` archive for zero-file browser testing.
#[wasm_bindgen]
pub fn generate_reference_3mf() -> Vec<u8> {
    build_reference_four_head_3mf()
}

/// Return the rich procedural 4-head Snapmaker U1 Nozzle Caddy `.3mf` (> 3,500 triangles, 4 distinct heads).
#[wasm_bindgen]
pub fn generate_showcase_3mf() -> Vec<u8> {
    build_showcase_nozzle_caddy_3mf()
}

#[wasm_bindgen]
pub fn generate_showcase_support_3mf() -> Vec<u8> {
    drawplate_3mf::generate_showcase_support_3mf()
}

/// Return a physically verified multi-layer 4-head Nozzle Caddy G-code sample by variant ID:
/// `"tpu-spike"`, `"clean-four-head"`, or `"cold-heat"`.
#[wasm_bindgen]
pub fn generate_showcase_gcode(variant: &str) -> Result<String, JsValue> {
    let kind = match variant.trim() {
        "tpu-spike" => ShowcaseGcodeVariant::NozzleCaddyTpuSpike,
        "clean-four-head" => ShowcaseGcodeVariant::NozzleCaddyClean,
        "cold-heat" => ShowcaseGcodeVariant::NozzleCaddyColdStart,
        other => {
            return Err(JsValue::from_str(&format!(
                "Unknown showcase variant: {other}"
            )));
        }
    };
    Ok(build_showcase_nozzle_caddy_gcode(kind))
}

/// Zero-copy result handle for thermodynamic Layer-1 `.3mf` plate splitting.
#[wasm_bindgen]
pub struct SplitPlatesResult {
    report_json: String,
    plates: Vec<Vec<u8>>,
}

#[wasm_bindgen]
impl SplitPlatesResult {
    #[wasm_bindgen(js_name = reportJson)]
    pub fn report_json(&self) -> String {
        self.report_json.clone()
    }

    #[wasm_bindgen(js_name = plateCount)]
    pub fn plate_count(&self) -> usize {
        self.plates.len()
    }

    #[wasm_bindgen(js_name = takePlateBytes)]
    pub fn take_plate_bytes(&mut self, index: usize) -> Vec<u8> {
        self.plates
            .get_mut(index)
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

#[wasm_bindgen]
pub fn analyze_and_split_3mf_plates(
    bytes: &[u8],
    options_json: &str,
) -> Result<SplitPlatesResult, JsValue> {
    let opts: ConvertOptions = if options_json.trim().is_empty() {
        ConvertOptions::default()
    } else {
        serde_json::from_str(options_json)
            .map_err(|e| JsValue::from_str(&format!("Invalid split options JSON: {e}")))?
    };
    let nozzle_mm = drawplate_3mf::plate_split::split_nozzle_mm(bytes, opts.nozzle_mm)
        .map_err(|e| JsValue::from_str(&e))?;
    let polymers = if let Some(poly_names) = opts.polymers {
        if poly_names.len() != 4 {
            return Err(JsValue::from_str(
                "polymers must contain exactly 4 entries.",
            ));
        }
        let mut parsed = [drawplate_contracts::FilamentKind::PLA; 4];
        for (i, name) in poly_names.iter().enumerate() {
            parsed[i] = drawplate_u1_core::profiles::parse_polymer_kind(name).ok_or_else(|| {
                JsValue::from_str(&format!("Unknown polymer for Head {}: {name}", i + 1))
            })?;
        }
        parsed
    } else {
        drawplate_3mf::detect_polymers_from_3mf(bytes)
    };
    let res =
        split_3mf_by_bed_temp(bytes, polymers, nozzle_mm).map_err(|e| JsValue::from_str(&e))?;
    let report_json = serde_json::to_string(&res.report)
        .map_err(|e| JsValue::from_str(&format!("Serialize split report failed: {e}")))?;
    let plates = res.archives.into_iter().map(|a| a.output_bytes).collect();
    Ok(SplitPlatesResult {
        report_json,
        plates,
    })
}

#[wasm_bindgen]
pub fn analyze_bed_topography_json(
    mesh_json: &str,
    footprint_json: &str,
) -> Result<String, JsValue> {
    let mesh = serde_json::from_str(mesh_json)
        .map_err(|e| JsValue::from_str(&format!("Invalid bed mesh: {e}")))?;
    let footprint = serde_json::from_str(footprint_json)
        .map_err(|e| JsValue::from_str(&format!("Invalid footprint: {e}")))?;
    let report = drawplate_u1_core::analyze_bed_topography(&mesh, &footprint)
        .map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn translate_3mf_xy(bytes: &[u8], dx_mm: f64, dy_mm: f64) -> Result<Vec<u8>, JsValue> {
    drawplate_3mf::translate_project_3mf_xy(bytes, dx_mm, dy_mm).map_err(|e| JsValue::from_str(&e))
}

/// Accept explicit sliced requirements to preserve per-tool temperature and pressure settings.
#[wasm_bindgen]
pub fn evaluate_head_contract_json(
    gcode_or_req_json: &str,
    live_heads_json: &str,
) -> Result<String, JsValue> {
    let requirements: Vec<drawplate_u1_core::SlicedHeadRequirement> =
        serde_json::from_str(gcode_or_req_json)
            .map_err(|e| JsValue::from_str(&format!("Invalid sliced tool requirements: {e}")))?;
    let live: [drawplate_u1_core::LiveHeadState; 4] = serde_json::from_str(live_heads_json)
        .map_err(|e| JsValue::from_str(&format!("Invalid U1 heads: {e}")))?;
    let report = drawplate_u1_core::evaluate_head_contract(&requirements, &live)
        .map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Audit a completed Snapmaker U1 print by binding sliced G-code, Moonraker JSONL telemetry,
/// and optional Peel Lab receipt into a single tamper-evident SHA-256 chain.
#[wasm_bindgen]
pub fn audit_print_run_json(
    gcode_bytes: &[u8],
    telemetry_bytes: &[u8],
    peel_receipt_bytes: Option<Vec<u8>>,
    options_json: &str,
) -> Result<String, JsValue> {
    let opts = parse_verify_options(options_json)?;
    let (selected, plate) =
        verification_input(gcode_bytes, opts.plate).map_err(|e| JsValue::from_str(&e))?;
    // A claimed size only counts when the archive itself is not here to measure.
    let container_bytes = plate
        .is_some()
        .then_some(gcode_bytes.len() as u64)
        .or(opts.container_bytes);
    let gcode_bytes = selected.as_ref();
    let text = decode_gcode_bytes(gcode_bytes, &U1GcodeVerifyPolicy::default())
        .map_err(|_| JsValue::from_str("G-code must be valid UTF-8 text."))?;
    let policy = resolve_text_policy(text, &opts, plate.as_ref())?;
    let audit = drawplate_u1_core::audit_covered_run(
        gcode_bytes,
        &policy,
        telemetry_bytes,
        peel_receipt_bytes.as_deref(),
        opts.expected_filename.as_deref(),
        opts.coverage.as_ref(),
        container_bytes,
    )
    .map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&audit)
        .map_err(|e| JsValue::from_str(&format!("Serialize run audit failed: {e}")))
}

/// Propose a strictly read-only, deterministic safe patch (feedrate clamp + missing M109 wait)
/// with line-by-line diff and immediate re-verification report. Never alters the user's file.
#[wasm_bindgen]
pub fn suggest_safe_gcode_patch_json(bytes: &[u8], options_json: &str) -> Result<String, JsValue> {
    let opts = parse_verify_options(options_json)?;
    let (selected, plate) =
        verification_input(bytes, opts.plate).map_err(|e| JsValue::from_str(&e))?;
    let text = decode_gcode_bytes(&selected, &U1GcodeVerifyPolicy::default()).map_err(|_| {
        JsValue::from_str("Only plain-text G-code can receive a safe patch proposal.")
    })?;
    // The patched text leaves the archive behind, so what only the archive states goes along in it.
    // The report and the receipt are then about the very text that is handed over.
    let text: std::borrow::Cow<'_, str> = match &plate {
        Some(plate) => gcode_with_archive_settings(text, plate).into(),
        None => text.into(),
    };
    let policy = resolve_text_policy(&text, &opts, plate.as_ref())?;
    let result = suggest_safe_gcode_patch(&text, &policy);
    serde_json::to_string(&result).map_err(|e| JsValue::from_str(&format!("Serialize failed: {e}")))
}

trait ToolpathOverrideExt {
    fn with_report_override(self, report: drawplate_u1_core::U1GcodeVerifyReport) -> Self;
}

impl ToolpathOverrideExt for drawplate_u1_core::ToolpathPreviewData {
    fn with_report_override(mut self, report: drawplate_u1_core::U1GcodeVerifyReport) -> Self {
        self.meta.report = report;
        self
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MultibodyPartSpec {
    extruder: u8,
    label: String,
    #[serde(default)]
    color_hex: Option<String>,
    filament: FilamentKind,
    positions: Vec<f32>,
    indices: Vec<u32>,
    #[serde(default)]
    sparse_infill_density_pct: Option<u8>,
    #[serde(default)]
    sparse_infill_pattern: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Multibody3mfSpec {
    #[serde(default)]
    part_name: Option<String>,
    #[serde(default)]
    enable_support: bool,
    #[serde(default)]
    nozzle_mm: Option<f64>,
    #[serde(default)]
    layer_height_mm: Option<f64>,
    #[serde(default)]
    wall_loops: Option<u8>,
    #[serde(default)]
    infill_pct: Option<u8>,
    parts: Vec<MultibodyPartSpec>,
}

/// The caps of the `.3mf` reader, so that a project written here can also be opened here.
fn check_mesh_size(points: usize, triangles: usize) -> Result<(), String> {
    if triangles > MAX_TOTAL_TRIANGLES || points > MAX_TOTAL_POINTS {
        return Err(format!(
            "multibody spec has {triangles} triangles and {points} points. The most is {MAX_TOTAL_TRIANGLES} triangles and {MAX_TOTAL_POINTS} points."
        ));
    }
    Ok(())
}

/// A mesh that can be written as `.3mf` XML: whole triangles, real numbers and existing points.
fn check_mesh(positions: &[f32], indices: &[u32]) -> Result<(), String> {
    if positions.len() < 9 || !positions.len().is_multiple_of(3) {
        return Err("positions must be a non-empty multiple of 3".to_owned());
    }
    if indices.len() < 3 || !indices.len().is_multiple_of(3) {
        return Err("indices must be a non-empty multiple of 3".to_owned());
    }
    if let Some(bad) = positions.iter().find(|v| !v.is_finite()) {
        return Err(format!(
            "has the coordinate {bad}, which is not a finite number"
        ));
    }
    let vertex_count = positions.len() / 3;
    if let Some(bad) = indices.iter().find(|&&i| i as usize >= vertex_count) {
        return Err(format!(
            "index {bad} out of bounds for {vertex_count} vertices"
        ));
    }
    Ok(())
}

fn build_multibody_3mf_inner(spec_json: &str) -> Result<Vec<u8>, String> {
    let spec: Multibody3mfSpec =
        serde_json::from_str(spec_json).map_err(|e| format!("invalid multibody spec: {e}"))?;
    if spec.parts.is_empty() {
        return Err("multibody spec requires at least one part".to_owned());
    }
    check_mesh_size(
        spec.parts
            .iter()
            .fold(0usize, |acc, p| acc.saturating_add(p.positions.len() / 3)),
        spec.parts
            .iter()
            .fold(0usize, |acc, p| acc.saturating_add(p.indices.len() / 3)),
    )?;
    let mut doc = DesignDoc::empty();
    if let Some(mm) = spec.nozzle_mm {
        doc.printer_profile.nozzle_um = [400, 600]
            .into_iter()
            .find(|&um| (mm - um as f64 / 1000.0).abs() < 0.01)
            .ok_or_else(|| format!("Unsupported nozzle diameter {mm} mm. Choose 0.4 or 0.6 mm."))?;
    }
    if let Some(layer_mm) = spec.layer_height_mm.filter(|v| v.is_finite() && *v >= 0.05) {
        doc.printer_profile.layer_height_um = (layer_mm * 1000.0).round() as i64;
    }
    if let Some(walls) = spec.wall_loops {
        doc.wall_loops = walls.clamp(1, 12);
    }
    if let Some(infill) = spec.infill_pct {
        doc.infill_pct = infill.min(100);
    }

    let mut filaments: [Option<FilamentKind>; 4] = [None; 4];
    let mut parts = Vec::with_capacity(spec.parts.len());
    for (idx, p) in spec.parts.into_iter().enumerate() {
        if !(1..=4).contains(&p.extruder) {
            return Err(format!(
                "{} uses Head {}. Choose a U1 head from 1 to 4.",
                p.label, p.extruder
            ));
        }
        let slot = &mut filaments[usize::from(p.extruder - 1)];
        if let Some(previous) = *slot
            && previous != p.filament
        {
            return Err(format!(
                "Head {} cannot use both {} and {}. Assign {} to another head.",
                p.extruder,
                previous.slicer_label(),
                p.filament.slicer_label(),
                p.label
            ));
        }
        *slot = Some(p.filament);
        check_mesh(&p.positions, &p.indices)
            .map_err(|e| format!("part {idx} ({}) {e}", p.label))?;
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in p.positions.as_chunks::<3>().0 {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(v[axis]);
                hi[axis] = hi[axis].max(v[axis]);
            }
        }
        let mesh = MeshBuffers {
            triangle_tools: Vec::new(),
            positions: p.positions,
            normals: Vec::new(),
            indices: p.indices,
            overhang_class: Vec::new(),
            z_shear_risk: Vec::new(),
            wall_thickness_um: Vec::new(),
            face_ids: Vec::new(),
            bounds_min_mm: lo,
            bounds_max_mm: hi,
            volume_mm3: 0.0,
            estimated_grams: 0.0,
            estimated_minutes: 0,
            watertight: true,
        };
        parts.push(MultiBodyVolumePart {
            extruder: p.extruder,
            label: p.label,
            color_hex: p.color_hex.unwrap_or_else(|| "#181A1F".to_owned()),
            filament: p.filament,
            z_range_mm: [f64::from(lo[2]), f64::from(hi[2])],
            sparse_infill_density_pct: p.sparse_infill_density_pct,
            sparse_infill_pattern: p.sparse_infill_pattern,
            mesh,
        });
    }

    Ok(build_multibody_3mf_bytes(
        &doc,
        spec.part_name.as_deref(),
        &parts,
        spec.enable_support,
    ))
}

/// Builds a multi-body Snapmaker U1 `.3mf` assembly with per-part extruders, filaments,
/// and optional per-part infill overrides (e.g. 100% rectilinear for light pipes).
#[wasm_bindgen(js_name = buildMultibody3mf)]
pub fn build_multibody_3mf(spec_json: &str) -> Result<Vec<u8>, JsValue> {
    build_multibody_3mf_inner(spec_json).map_err(|e| JsValue::from_str(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_gcode_over_the_browser_limit_is_sent_to_the_command_line() {
        let most = 256 * 1024 * 1024;
        let bytes = vec![0; most + 1];
        assert!(verification_input(&bytes[..most], None).is_ok());
        let text = verification_input(&bytes, None).unwrap_err();
        assert!(text.contains("too large to check here"), "{text}");
        assert!(text.contains("command line"), "{text}");
    }

    #[test]
    fn automatic_spools_cannot_confirm_their_own_material_conflict() {
        let bytes = b"; nozzle_diameter = 0.6\n; filament_type = PLA\n; filament_settings_id = Generic TPU\n\
            G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n";
        for source in [Some("live"), Some("archive"), None] {
            let opts = serde_json::json!({
                "nozzleMm": 0.6, "polymers": ["PLA", "PLA", "PLA", "PLA"], "inferredMaterials": source,
            }).to_string();
            let json = verify_gcode_receipt_json(bytes, &opts).unwrap();
            let envelope: serde_json::Value = serde_json::from_str(&json).unwrap();
            let report = &envelope["report"];
            let verdict = if source.is_some() {
                "INCOMPLETE"
            } else {
                "PASS"
            };
            assert_eq!(report["verdict"], verdict, "{report}");
            assert_eq!(
                report["materialSources"][0],
                source.unwrap_or("user-confirmed")
            );
            assert_eq!(envelope["receipt"]["claim"]["verdict"], verdict);
            assert_eq!(
                envelope["receipt"]["claim"]["incompleteCoverage"],
                source.is_some()
            );
            // `drawplate receipt verify --inferred-materials` rebuilds this same policy.
            let text = std::str::from_utf8(bytes).unwrap();
            let mut policy =
                resolve_policy_for_plate(text, None, Some(0.6), Some(["PLA"; 4]), None).unwrap();
            policy.policy_source = source.unwrap_or("custom").into();
            let core =
                compute_flight_check_receipt(bytes, &policy, &verify_u1_gcode(text, &policy));
            assert_eq!(envelope["receipt"], serde_json::to_value(core).unwrap());
        }
    }

    #[test]
    fn mesh_cap_is_all_or_nothing_and_keeps_world_coordinates_and_paint() {
        let model = br#"<model unit="millimeter"><resources><object id="1" type="model"><mesh><vertices><vertex x="1" y="2" z="3"/><vertex x="4" y="5" z="6"/><vertex x="7" y="8" z="10"/></vertices><triangles><triangle v1="0" v2="1" v3="2" paint_color="1C"/></triangles></mesh></object></resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 100 90 80"/></build></model>"#;
        let bytes = drawplate_3mf::write_pkzip_stored_bytes(&[("3D/3dmodel.model", model)]);
        let mut scene = load_3mf_scene_from_bytes(&bytes).unwrap();
        let mut warnings = Vec::new();
        let (points, heads) = mesh_buffers(&scene, &mut warnings);
        assert_eq!(&points[..3], &[101., 92., 83.]);
        assert_eq!(heads, [4]);
        scene.parts[0].tris.resize(250_000, [0, 1, 2]);
        scene.triangle_paint[0].resize(250_000, 0);
        assert_eq!(mesh_buffers(&scene, &mut warnings).0.len(), 2_250_000);
        scene.parts[0].tris.push([0, 1, 2]);
        scene.triangle_paint[0].push(0);
        assert_eq!(mesh_buffers(&scene, &mut warnings), Default::default());
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;
    use drawplate_3mf::{inspect_3mf_zip, write_pkzip_stored_bytes};
    use serde_json::Value;

    const ASCII: &[u8] = b"SOLID test\nFACET NORMAL 0 0 1\nOUTER LOOP\nVERTEX 0 0 -1\nVERTEX 2 0 -1\nVERTEX 0 2 0\nENDLOOP\nENDFACET\nENDSOLID";
    fn binary() -> Vec<u8> {
        let mut bytes = vec![0; 134];
        bytes[..5].copy_from_slice(b"solid");
        bytes[80] = 1;
        for (i, v) in [0f32, 0., -1., 2., 0., -1., 0., 2., 0.]
            .into_iter()
            .enumerate()
        {
            bytes[96 + 4 * i..100 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn inspection_uses_plate_local_bounds_and_only_printed_triangles() {
        let triangle = |id| {
            format!(
                r#"<object id="{id}" type="model"><mesh><vertices>
            <vertex x="0" y="0" z="5"/><vertex x="10" y="0" z="5"/><vertex x="0" y="10" z="5"/>
            </vertices><triangles><triangle v1="0" v2="2" v3="1"/></triangles></mesh></object>"#
            )
        };
        let resources: String = (1..=4).map(triangle).collect();
        let settings = br#"<config><object id="5">
            <part id="2" subtype="support_blocker"/><part id="3" subtype="modifier_part"/>
            <part id="4" subtype="negative_volume"/></object>
            <plate></plate><plate></plate><plate><model_instance>
            <metadata key="object_id" value="5"/><metadata key="instance_id" value="0"/>
            </model_instance></plate></config>"#;
        for (y, fits) in [(-314, true), (-325, false)] {
            let model = format!(
                r#"<model><resources>{resources}<object id="5"><components>
                <component objectid="1"/>
                <component objectid="2" transform="1 0 0 0 1 0 0 0 1 300 0 0"/>
                <component objectid="3" transform="1 0 0 0 1 0 0 0 1 320 0 0"/>
                <component objectid="4" transform="1 0 0 0 1 0 0 0 1 340 0 0"/>
                </components></object></resources><build>
                <item objectid="5" transform="1 0 0 0 1 0 0 0 1 20 {y} 0"/>
                </build></model>"#
            );
            let (mut receipt, _) = convert_stl_bytes(ASCII, &StlConvertOptions::default()).unwrap();
            receipt.output_bytes = write_pkzip_stored_bytes(&[
                ("3D/3dmodel.model", model.as_bytes()),
                ("Metadata/model_settings.config", settings),
                (
                    "Metadata/project_settings.config",
                    br#"{"printer_model":"Snapmaker U1"}"#,
                ),
            ]);
            let opts = ConvertOptions {
                render_xray: Some(false),
                ..Default::default()
            };
            let mut output = inspect_conversion(receipt, opts, 1, 1, false).unwrap();
            let report: Value = serde_json::from_str(&output.report_json()).unwrap();
            let diff = &report["fidelityDiff"];
            assert_eq!(diff["fitsU1Bed"], fits, "{diff}");
            assert_eq!(diff["outputTriangles"], 1);
            assert_eq!(diff["outputObjects"], 1);
            assert_eq!(report["scarMap"]["totalAreaCm2"], 0.5);
            assert_eq!(output.take_mesh_extruders(), [1]);
            assert_eq!(output.take_mesh_positions()[1], y as f32);
            assert_eq!(output.take_scar_classes().len(), 1);
        }
    }

    #[test]
    fn wasm_acknowledgements_and_archive_patch_match_raw_gcode() {
        let mut code = String::from(
            "; nozzle_diameter = 0.6,0.6,0.6,0.6\n; initial_layer_line_width = 0.72\n\
            G28\nM190 S60\nG90\nM83\nT0\nM109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
            G1 X11 Y15 Z0.28 F1200\nG1 X60 Y15 E3.0\n",
        );
        code.push_str(&"T1\nT0\n".repeat(31));
        for (bed, swaps) in [(false, false), (true, false), (false, true), (true, true)] {
            let opts = serde_json::json!({"allowFullBed": bed, "allowHighSwaps": swaps});
            let result = verify_gcode_json(&code, &opts.to_string()).unwrap();
            let report: Value = serde_json::from_str(&result).unwrap();
            let has = |key: &str| {
                report["advisories"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a["code"] == key)
            };
            assert_eq!(has("COLD_CORE_INTRUSION"), !bed);
            assert_eq!(has("EXCESSIVE_SWAP_BUDGET"), !swaps);
        }
        let bytes = write_pkzip_stored_bytes(&[
            ("Metadata/plate_1.gcode", b"G28"),
            ("Metadata/plate_3.gcode", code.as_bytes()),
        ]);
        let raw = suggest_safe_gcode_patch_json(code.as_bytes(), "{}").unwrap();
        assert_ne!(raw, suggest_safe_gcode_patch_json(b"G28", "{}").unwrap());
        assert_eq!(
            suggest_safe_gcode_patch_json(&bytes, r#"{"plate":3}"#).unwrap(),
            raw
        );
    }

    /// CG-02: a `.gcode.3mf` job matches on the archive size, with or without an explicit option.
    #[test]
    fn run_audit_compares_the_archive_size_for_archive_jobs() {
        let code = b"; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\nG28\nM190 S60\nM83\nT0\n\
            M109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
        let zip = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", code)]);
        let audit = |input: &[u8], opts: &str| -> Value {
            let row = |state: &str, seconds: u32| {
                serde_json::json!({
                    "state": state, "filename": "job.gcode.3mf", "layer": 1, "total_layer": 1, "print_duration": seconds,
                    "filament_used": 3.2, "bedC": 60, "corexyDriftMm": 0, "fileSize": zip.len(),
                    "e0": {"error_count": 0, "retry_count": 0}
                })
            };
            let trace = format!("{}\n{}", row("printing", 5), row("complete", 10));
            serde_json::from_str(
                &audit_print_run_json(input, trace.as_bytes(), None, opts).unwrap(),
            )
            .unwrap()
        };
        let name = r#""expectedFilename":"job.gcode.3mf""#;
        let whole = audit(&zip, &format!("{{{name}}}"));
        assert_eq!(whole["verdict"], "VERIFIED", "{}", whole["findings"]);
        let extracted = audit(
            code,
            &format!("{{{name},\"containerBytes\":{}}}", zip.len()),
        );
        assert_eq!(
            extracted["verdict"], "VERIFIED",
            "{}",
            extracted["findings"]
        );
        assert_eq!(extracted["chainSha256"], whole["chainSha256"]);
        assert_eq!(audit(code, &format!("{{{name}}}"))["verdict"], "FAILED");
    }

    /// The archive is right here, so its real size always beats a size the caller claims.
    #[test]
    fn run_audit_ignores_a_claimed_size_for_a_real_archive() {
        let code = b"; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\nG28\nM190 S60\nM83\nT0\n\
            M109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
        let zip = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", code)]);
        let audit = |printed_bytes: usize, claimed: Option<usize>| -> Value {
            let row = |state: &str, seconds: u32| {
                serde_json::json!({
                    "state": state, "filename": "job.gcode.3mf", "layer": 1, "total_layer": 1, "print_duration": seconds,
                    "filament_used": 3.2, "bedC": 60, "corexyDriftMm": 0, "fileSize": printed_bytes,
                    "e0": {"error_count": 0, "retry_count": 0}
                })
            };
            let trace = format!("{}\n{}", row("printing", 5), row("complete", 10));
            let opts =
                serde_json::json!({"expectedFilename": "job.gcode.3mf", "containerBytes": claimed})
                    .to_string();
            serde_json::from_str(
                &audit_print_run_json(&zip, trace.as_bytes(), None, &opts).unwrap(),
            )
            .unwrap()
        };
        let spoofed = audit(999_999, Some(999_999));
        assert_eq!(spoofed["verdict"], "FAILED", "{}", spoofed["checks"]);
        let size = spoofed["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "job_file_identity")
            .unwrap();
        assert_eq!(size["passed"], false, "{size}");

        let honest = audit(zip.len(), None);
        assert_eq!(honest["verdict"], "VERIFIED", "{}", honest["findings"]);
        assert_eq!(audit(zip.len(), Some(999_999)), honest);
    }

    #[test]
    fn wasm_selects_literal_archive_numbers() {
        let bytes = write_pkzip_stored_bytes(&[
            ("Metadata/plate_2.gcode", b"G28"),
            ("Metadata/plate_9.gcode", b"G90"),
        ]);
        assert_eq!(
            verification_input(&bytes, Some(2)).unwrap().0.as_ref(),
            b"G28"
        );
        assert!(verification_input(&bytes, Some(0)).is_err());
        assert!(verification_input(&bytes, Some(1)).is_err());
        let foreign = write_pkzip_stored_bytes(&[
            ("Metadata/plate_2.gcode", b"G28"),
            (
                "Metadata/project_settings.config",
                br#"{"printer_model":"Prusa MK4"}"#,
            ),
        ]);
        assert!(verification_input(&foreign, Some(2)).is_err());
    }

    /// A page may hand over the whole archive, or take the plate out first and pass its settings
    /// along. Both must know every head's flow limit.
    #[test]
    fn a_whole_archive_and_an_extracted_plate_get_the_same_flow_limits() {
        const GCODE: &str = "; nozzle_diameter = 0.4,0.4\n; filament_type = PLA;PLA\nG28\nM190 S60\nM83\nT1\nM109 S215 T1\n\
            ;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X50 Y50 Z0.2 F1200\nG1 X150 E20 F2400\n; filament_max_volumetric_speed = 12\n";
        let zip = write_pkzip_stored_bytes(&[
            ("Metadata/plate_1.gcode", GCODE.as_bytes()),
            (
                "Metadata/project_settings.config",
                br#"{"printer_model":"Snapmaker U1","filament_max_volumetric_speed":["12","20"]}"#,
            ),
        ]);
        let verdict = |bytes: &[u8], opts: &str| -> (Value, Value) {
            let out: Value =
                serde_json::from_str(&verify_gcode_receipt_json(bytes, opts).unwrap()).unwrap();
            (
                out["report"]["verdict"].clone(),
                out["receipt"]["receiptId"].clone(),
            )
        };
        let info: Value = serde_json::from_str(&inspect_sliced_3mf(&zip).unwrap()).unwrap();
        assert_eq!(
            info["archiveFlowLimitsMm3S"],
            serde_json::json!([12.0, 20.0])
        );
        let source = serde_json::json!({"sourceArchive": {"nozzlesMm": [], "polymers": [], "flowLimitsMm3S": info["archiveFlowLimitsMm3S"]}});
        let plate = extract_sliced_plate(&zip, "Metadata/plate_1.gcode").unwrap();
        let whole = verdict(&zip, "{}");
        assert_eq!(whole.0, "PASS");
        assert_eq!(verdict(&plate, &source.to_string()), whole);
        // An older page does not send the limits. That is missing evidence, never an error.
        assert_eq!(
            verdict(
                &plate,
                r#"{"sourceArchive":{"nozzlesMm":[],"polymers":[]}}"#
            )
            .0,
            "INCOMPLETE"
        );
    }

    /// E02: the patch was checked with the archive's settings and handed over without them, so the
    /// loose file got another answer than its own receipt.
    #[test]
    fn a_patch_from_an_archive_carries_the_archive_settings() {
        const BODY: &str = "G28\nM190 S60\nM83\nT0\nM109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
            G1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
        let zip = write_pkzip_stored_bytes(&[
            ("Metadata/plate_1.gcode", BODY.as_bytes()),
            (
                "Metadata/project_settings.config",
                br#"{"printer_model":"Snapmaker U1","nozzle_diameter":["0.6","0.6","0.6","0.6"],"filament_type":["PLA","PETG","PLA","TPU"],"filament_max_volumetric_speed":["2","9","20","3"]}"#,
            ),
        ]);
        let patch: Value =
            serde_json::from_str(&suggest_safe_gcode_patch_json(&zip, "{}").unwrap()).unwrap();
        assert_eq!(patch["changes"][0]["code"], "VOLUMETRIC_OVERFLOW");
        let text = patch["patchedGcode"].as_str().unwrap();
        for line in [
            "; filament_type = \"PLA\";\"PETG\";\"PLA\";\"TPU\"",
            "; nozzle_diameter = 0.6,0.6,0.6,0.6",
            "; filament_max_volumetric_speed = 2,9,20,3",
        ] {
            assert_eq!(text.lines().filter(|l| *l == line).count(), 1, "{line}");
        }
        // On its own the text gives the same answer and the same receipt.
        let alone: Value =
            serde_json::from_str(&verify_gcode_receipt_json(text.as_bytes(), "{}").unwrap())
                .unwrap();
        assert_eq!(alone["report"]["verdict"], "PASS", "{alone}");
        assert_eq!(patch["afterReport"]["verdict"], "PASS");
        assert_eq!(
            alone["receipt"]["receiptId"],
            patch["afterReceipt"]["receiptId"]
        );
        // What the G-code states itself is kept, and nothing is stated twice.
        let own = format!("; nozzle_diameter = 0.4\n; filament_type = PETG\n{BODY}");
        let plate = PlateInfo {
            nozzles_mm: vec![0.6; 4],
            polymers: vec!["PLA".into(); 4],
            ..Default::default()
        };
        assert_eq!(gcode_with_archive_settings(&own, &plate), own);
    }

    /// P0-05: caller, then G-code headers, then the archive's settings, then INCOMPLETE.
    #[test]
    fn archive_settings_fill_only_what_the_gcode_leaves_out() {
        const BODY: &str = "G28\nM190 S60\nM83\nT0\nM109 S215 T0\n;LAYER_CHANGE\n;TYPE:Outer wall\n\
            G1 X50 Y50 Z0.24 F1200\nG1 X120 E3.2\n";
        const CONFIG: &str = r#"{"printer_model":"Snapmaker U1","nozzle_diameter":["0.6","0.6","0.6","0.6"],"filament_type":["PLA","PETG","PLA","TPU"]}"#;
        let check = |gcode: &str, config: Option<&str>, opts: &str| -> Value {
            let mut entries = vec![
                ("Metadata/plate_1.gcode", gcode.as_bytes()),
                ("Metadata/plate_2.gcode", b"G28" as &[u8]),
            ];
            if let Some(config) = config {
                entries.push(("Metadata/project_settings.config", config.as_bytes()));
            }
            let zip = write_pkzip_stored_bytes(&entries);
            let report: Value =
                serde_json::from_str(&verify_gcode_bytes(&zip, opts).unwrap()).unwrap();
            let envelope: Value =
                serde_json::from_str(&verify_gcode_receipt_json(&zip, opts).unwrap()).unwrap();
            assert_eq!(envelope["report"], report);
            let preview: Value = serde_json::from_str(
                &extract_gcode_preview_bytes(&zip, opts)
                    .unwrap()
                    .metadata_json(),
            )
            .unwrap();
            assert_eq!(preview["report"], report);
            report
        };

        let archive = check(BODY, Some(CONFIG), "{}");
        assert_eq!(archive["verdict"], "PASS", "{archive}");
        assert_eq!(archive["nozzleSource"], "archive");
        assert_eq!(
            archive["appliedNozzleMm"],
            serde_json::json!([0.6, 0.6, 0.6, 0.6])
        );
        assert_eq!(archive["materialSources"][0], "archive");
        assert_eq!(archive["overrideActive"], false);
        assert_eq!(archive["fileDeclaredNozzleMm"], serde_json::json!([]));
        assert_eq!(
            (&archive["plateIndex"], &archive["plateCount"]),
            (&1.into(), &2.into())
        );
        assert_eq!(archive["checkedScope"], "single_plate");

        let headers = format!(
            "; nozzle_diameter = 0.4,0.4,0.4,0.4\n; filament_type = PETG;PETG;PETG;PETG\n{BODY}"
        );
        let headers = check(&headers, Some(CONFIG), "{}");
        assert_eq!(headers["nozzleSource"], "headers");
        assert_eq!(headers["appliedNozzleMm"][0], 0.4);
        assert_eq!(headers["appliedPolymers"][0], "PETG");

        let caller = check(
            BODY,
            Some(CONFIG),
            r#"{"nozzleMm":0.4,"polymers":["PLA","PLA","PLA","PLA"]}"#,
        );
        assert_eq!(caller["overrideActive"], true);
        assert_eq!(caller["appliedNozzleMm"][0], 0.4);

        let missing = check(BODY, None, "{}");
        assert_eq!(missing["verdict"], "INCOMPLETE");
        assert_eq!(missing["appliedNozzleMm"][0], Value::Null);
        let material_only = check(
            &format!("; filament_type = PLA;PLA;PLA;PLA\n{BODY}"),
            None,
            "{}",
        );
        assert_eq!(material_only["verdict"], "INCOMPLETE");
        assert!(
            material_only["advisories"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["code"] == "MISSING_NOZZLE")
        );
    }

    #[test]
    fn six_upload_kinds_use_bytes_including_solid_binary_headers() {
        assert_eq!(inspect_upload_kind(&binary()), "stl_binary");
        assert_eq!(inspect_upload_kind(ASCII), "stl_ascii");
        assert_eq!(inspect_upload_kind(b"solid name\nendsolid"), "unknown");
        assert_eq!(inspect_upload_kind(b"; header\nG1 X100"), "gcode");
        assert_eq!(
            inspect_upload_kind(&generate_showcase_support_3mf()),
            "project_3mf"
        );
        let sliced = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", b"G28")]);
        assert_eq!(inspect_upload_kind(&sliced), "sliced_3mf");
    }

    #[test]
    fn stl_round_trip_preserves_chosen_head_and_only_scales_on_request() {
        let mut h = prepare_stl_for_u1(
            ASCII,
            r#"{"targetHead":3,"polymers":["PLA","PETG","PLA","TPU"],"nozzleMm":0.6}"#,
        )
        .unwrap();
        let report: Value = serde_json::from_str(&h.report_json()).unwrap();
        let diff = &report["fidelityDiff"];
        assert_eq!(diff["autoCentered"], true);
        assert_eq!(diff["suspectedUnit"], "inch");
        assert_eq!(diff["fitsU1Bed"], true);
        assert_eq!(h.take_mesh_extruders(), [3]);
        assert_eq!(
            h.take_mesh_positions(),
            [134., 134., 0., 136., 134., 0., 134., 136., 1.]
        );
        assert!(h.take_xray_png().unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        let entries = inspect_3mf_zip(&h.take_3mf_bytes()).unwrap();
        let ps: Value = serde_json::from_str(&entries["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps["nozzle_diameter"][2], "0.60");
        assert_eq!(ps["filament_type"][2], "PLA");
        let mut h =
            prepare_stl_for_u1(&binary(), r#"{"unitScale":25.4,"renderXray":false}"#).unwrap();
        let report: Value = serde_json::from_str(&h.report_json()).unwrap();
        assert!(report["fidelityDiff"]["suspectedUnit"].is_null());
        assert_eq!(h.take_mesh_extruders(), [1]);
        assert_eq!(h.take_mesh_positions()[8], 25.4);
        assert!(h.take_xray_png().is_none());
    }

    #[test]
    fn explicit_loadout_remaps_material_and_color_in_output() {
        let bytes = generate_showcase_support_3mf();
        let mut h = convert_and_inspect_3mf(
            &bytes,
            r#"{"polymers":["TPU","PETG","PLA","ABS"],"promoteZeroScarSupport":true,"renderXray":false}"#,
        )
        .unwrap();
        let report: Value = serde_json::from_str(&h.report_json()).unwrap();
        assert_eq!(report["receipt"]["supportStatus"]["interfaceExtruder"], 2);
        assert_eq!(h.take_mesh_extruders(), vec![3; 28]);
        let entries = inspect_3mf_zip(&h.take_3mf_bytes()).unwrap();
        let ps: Value = serde_json::from_str(&entries["Metadata/project_settings.config"]).unwrap();
        assert_eq!(
            ps["filament_type"],
            serde_json::json!(["TPU", "PETG", "PLA", "ABS"])
        );
        assert_eq!(
            ps["filament_colour"][2],
            report["receipt"]["mappedSlots"][0]["sourceHex"]
        );
        assert_eq!(ps["support_interface_filament"], "2");
    }

    #[test]
    fn peel_test_stl_reports_scar_map_and_applies_release_support() {
        let mut h = prepare_stl_for_u1(
            &sample_peel_test_stl(),
            r#"{"enableSupports":true,"promoteZeroScarSupport":true,"renderXray":false}"#,
        )
        .unwrap();
        let report: Value = serde_json::from_str(&h.report_json()).unwrap();
        assert!(report["scarMap"]["bedAreaCm2"].as_f64().unwrap() > 10.0);
        assert!(report["scarMap"]["modelAreaCm2"].as_f64().unwrap() > 1.0);
        assert_eq!(report["receipt"]["releaseSupport"]["applied"], true);
        let classes = h.take_scar_classes();
        assert!(!classes.is_empty());
        assert_eq!(classes.len(), h.take_mesh_extruders().len());
    }

    fn multibody_spec() -> Value {
        serde_json::json!({
            "partName": "Totem Diffuser",
            "enableSupport": false,
            "parts": [
                {
                    "extruder": 1,
                    "label": "Opaque Baffle",
                    "colorHex": "#181A1F",
                    "filament": "PETG",
                    "positions": [0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0],
                    "indices": [0, 2, 1, 0, 1, 3, 1, 2, 3, 2, 0, 3]
                },
                {
                    "extruder": 2,
                    "label": "Clear Light Pipe",
                    "colorHex": "#FFFFFF",
                    "filament": "PETG",
                    "positions": [12.0, 0.0, 0.0, 22.0, 0.0, 0.0, 12.0, 10.0, 0.0, 12.0, 0.0, 10.0],
                    "indices": [0, 2, 1, 0, 1, 3, 1, 2, 3, 2, 0, 3],
                    "sparseInfillDensityPct": 100,
                    "sparseInfillPattern": "rectilinear"
                }
            ]
        })
    }

    /// ENGINE-P1-12: no `<vertex x="NaN">`, no triangle without its points, no endless mesh.
    #[test]
    fn multibody_rejects_broken_and_oversized_meshes() {
        let mut points = [0., 0., 0., 10., 0., 0., 0., 10., 0.];
        assert_eq!(check_mesh(&points, &[0, 1, 2]), Ok(()));
        assert!(
            check_mesh(&points, &[0, 1, 3])
                .unwrap_err()
                .contains("index 3")
        );
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            points[4] = bad;
            let error = check_mesh(&points, &[0, 1, 2]).unwrap_err();
            assert!(error.contains("finite"), "{error}");
        }

        // JSON has no word for infinity, but a number can be too large for the mesh.
        let mut spec = multibody_spec();
        spec["parts"][1]["positions"][0] = 1e39.into();
        let error = build_multibody_3mf_inner(&spec.to_string()).unwrap_err();
        assert!(
            error.contains("part 1 (Clear Light Pipe)") && error.contains("finite"),
            "{error}"
        );
        let mut spec = multibody_spec();
        spec["parts"][0]["indices"][0] = 4.into();
        let error = build_multibody_3mf_inner(&spec.to_string()).unwrap_err();
        assert!(error.contains("index 4 out of bounds"), "{error}");

        assert_eq!(
            check_mesh_size(MAX_TOTAL_POINTS, MAX_TOTAL_TRIANGLES),
            Ok(())
        );
        assert!(check_mesh_size(3, MAX_TOTAL_TRIANGLES + 1).is_err());
        assert!(check_mesh_size(MAX_TOTAL_POINTS + 1, 1).is_err());
    }

    /// ENGINE-P1-6: without `nozzleMm`, WASM keeps a 0.6 mm U1 project's own nozzle; when another
    /// nozzle is requested (e.g. converting a 0.4 mm MakerWorld file for a 0.6 mm U1), conversion
    /// succeeds and strips foreign fixed-mm line widths while keeping `%` widths.
    #[test]
    fn wasm_conversion_keeps_project_nozzle_by_default_and_strips_foreign_fixed_line_widths() {
        let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter"><resources><object id="2" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/><vertex x="0" y="0" z="10"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="0" v2="3" v3="2"/><triangle v1="1" v2="2" v3="3"/></triangles></mesh></object></resources><build><item objectid="2"/></build></model>"#;
        let project = |width: &str| {
            let settings = serde_json::json!({
                "nozzle_diameter": ["0.6", "0.6"],
                "filament_type": ["PLA"],
                "line_width": width,
                "outer_wall_line_width": "105%"
            });
            write_pkzip_stored_bytes(&[
                ("3D/3dmodel.model", model.as_bytes()),
                (
                    "Metadata/project_settings.config",
                    settings.to_string().as_bytes(),
                ),
            ])
        };
        let nozzle = |options: &str, bytes: Option<&[u8]>| {
            conversion_options(options, bytes).map(|(_, profile)| profile.nozzle_um)
        };
        let fixed = project("0.62");
        assert_eq!(nozzle("{}", Some(&fixed)), Ok(600));
        assert_eq!(nozzle(r#"{"nozzleMm":0.6}"#, Some(&fixed)), Ok(600));
        assert_eq!(nozzle(r#"{"nozzleMm":0.4}"#, Some(&fixed)), Ok(400));

        let (_, profile_04) = conversion_options(r#"{"nozzleMm":0.4}"#, Some(&fixed)).unwrap();
        let converted = convert_bambu_3mf_to_u1(
            &fixed,
            &profile_04,
            &BambuConvertOptions {
                enable_supports: false,
                zero_scar_supports: false,
                preserve_source_loadout: false,
            },
        )
        .unwrap();
        let out = inspect_3mf_zip(&converted.output_bytes).unwrap();
        let ps: Value = serde_json::from_str(&out["Metadata/project_settings.config"]).unwrap();
        assert!(ps.get("line_width").is_none(), "{ps}");
        assert_eq!(ps["outer_wall_line_width"], "105%");

        let relative = project("105%");
        assert_eq!(nozzle(r#"{"nozzleMm":0.4}"#, Some(&relative)), Ok(400));
        assert_eq!(nozzle("{}", None), Ok(400));
    }

    #[test]
    fn multibody_rejects_out_of_range_heads() {
        for head in [0, 5] {
            let mut spec = multibody_spec();
            spec["parts"][0]["extruder"] = head.into();
            let error = build_multibody_3mf_inner(&spec.to_string()).unwrap_err();
            assert!(error.contains(&format!("Head {head}")), "{error}");
        }
    }

    #[test]
    fn multibody_shared_head_requires_one_filament() {
        let mut spec = multibody_spec();
        spec["parts"][1]["extruder"] = 1.into();
        build_multibody_3mf_inner(&spec.to_string()).unwrap();
        spec["parts"][0]["filament"] = "PLA".into();
        spec["parts"][1]["filament"] = "TPU".into();
        let error = build_multibody_3mf_inner(&spec.to_string()).unwrap_err();
        assert!(
            error.contains("Head 1") && error.contains("PLA") && error.contains("TPU"),
            "{error}"
        );
    }

    #[test]
    fn multibody_checks_and_normalizes_nozzle_diameters() {
        let mut spec = multibody_spec();
        for mm in [0.2, 0.8, 0.0, -0.4, 0.5] {
            spec["nozzleMm"] = mm.into();
            let error = build_multibody_3mf_inner(&spec.to_string()).unwrap_err();
            assert!(error.contains("nozzle"), "{error}");
        }
        for mm in [0.4, 0.6] {
            spec["nozzleMm"] = (mm + 0.00001).into();
            let bytes = build_multibody_3mf_inner(&spec.to_string()).unwrap();
            let entries = inspect_3mf_zip(&bytes).unwrap();
            let ps: Value =
                serde_json::from_str(&entries["Metadata/project_settings.config"]).unwrap();
            assert_eq!(ps["nozzle_diameter"][0], format!("{mm:.2}"));
            assert_eq!(ps["printer_variant"], format!("{mm:.1}"));
        }
    }

    #[test]
    fn wasm_multibody_3mf_builder_preserves_filaments_heads_and_light_pipe_infill() {
        let spec = multibody_spec();
        let bytes = build_multibody_3mf_inner(&spec.to_string()).expect("valid multibody 3mf");
        let entries = inspect_3mf_zip(&bytes).expect("valid 3mf zip");
        let ms = &entries["Metadata/model_settings.config"];
        assert!(ms.contains(r#"<metadata key="extruder" value="2"/>"#));
        assert!(ms.contains(r#"<metadata key="sparse_infill_density" value="100%"/>"#));
        assert!(ms.contains(r#"<metadata key="sparse_infill_pattern" value="rectilinear"/>"#));
        let ps: Value = serde_json::from_str(&entries["Metadata/project_settings.config"]).unwrap();
        assert_eq!(ps["filament_type"][0], "PETG");
        assert_eq!(ps["filament_type"][1], "PETG");
        assert_eq!(ps["hot_plate_temp"], "75");
        assert_eq!(ps["seam_slope_type"], "contour");
        assert_eq!(ps["filament_max_volumetric_speed"][1], "12");
        for (filament, seam, flow) in [
            ("PLA", "contour", "18"),
            ("TPU", "none", "4.2"),
            ("PEBA", "none", "5.5"),
        ] {
            let mut spec = spec.clone();
            spec["nozzleMm"] = 0.6.into();
            for part in spec["parts"].as_array_mut().unwrap() {
                part["filament"] = filament.into();
            }
            let bytes = build_multibody_3mf_inner(&spec.to_string()).unwrap();
            let entries = inspect_3mf_zip(&bytes).unwrap();
            let ps: Value =
                serde_json::from_str(&entries["Metadata/project_settings.config"]).unwrap();
            assert_eq!(ps["filament_max_volumetric_speed"][0], flow);
            assert_eq!(ps["seam_slope_type"], seam);
            assert_eq!(ps["ironing_type"], "no ironing");
            assert!(!entries["Metadata/model_settings.config"].contains("seam_slope_"));
        }
    }
}
