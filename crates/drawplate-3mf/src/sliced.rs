//! Read a sliced plate directory without expanding any toolpaths.
use crate::{
    bambu_xml::{attr, start_tags},
    zip::extract,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The plate a check covers, plus the archive's own settings for when its G-code names none.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlateInfo {
    // Extracted plates may pass their source settings back to the verifier.
    // Only inspection of the archive itself can establish the plate scope.
    #[serde(skip)]
    pub entry_name: String,
    #[serde(skip)]
    pub index: u32,
    #[serde(skip)]
    pub count: usize,
    pub nozzles_mm: Vec<f64>,
    pub polymers: Vec<String>,
    /// One flow limit per filament, in the slicer's order. `None` where the project gives none.
    #[serde(default)]
    pub flow_limits_mm3_s: Vec<Option<f64>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plate {
    pub index: u32,
    pub entry_name: String,
    pub bytes: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub plates: Vec<Plate>,
    pub printer_model: Option<String>,
    pub is_u1_printer: bool,
    pub has_3d_model: bool,
    pub archive_nozzle_mm: Option<f64>,
    /// One size per tool, or a single size for all of them.
    pub archive_nozzles_mm: Vec<f64>,
    pub archive_polymers: Vec<String>,
    /// `filament_max_volumetric_speed` of the project settings, one entry per filament. A
    /// command-line slice writes only the first of them into the G-code (Snapmaker/OrcaSlicer#1068).
    pub archive_flow_limits_mm3_s: Vec<Option<f64>>,
}

pub(crate) fn plate_index(name: &str) -> Option<u32> {
    let path = name.to_ascii_lowercase();
    let digits = path
        .strip_prefix("metadata/plate_")?
        .strip_suffix(".gcode")?;
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())?
}

const CONFIGS: [&str; 3] = [
    "metadata/project_settings.config",
    "metadata/slice_info.config",
    "metadata/model_settings.config",
];
fn model(path: &str) -> bool {
    path == "3d/3dmodel.model" || (path.starts_with("3d/objects/") && path.ends_with(".model"))
}

fn settings(text: &str) -> Result<Map<String, Value>, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.starts_with('{') {
        return serde_json::from_str(text)
            .map_err(|_| "Cannot read sliced project settings.".into());
    }
    let mut out = Map::new();
    let mut spools = std::collections::BTreeMap::new();
    for (name, tag) in start_tags(text) {
        if name == "filament"
            && let (Some(id), Some(poly)) = (
                attr(tag, "id").and_then(|s| s.parse::<usize>().ok()),
                attr(tag, "type"),
            )
            && (1..=256).contains(&id)
        {
            spools.entry(id).or_insert(poly);
        }
        for key in [
            "printer_model",
            "printer_settings_id",
            "nozzle_diameter",
            "filament_type",
        ] {
            let value = if attr(tag, "key") == Some(key) {
                attr(tag, "value")
            } else {
                attr(tag, key)
            };
            if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
                out.entry(key).or_insert(v.into());
            }
        }
    }
    if let Some(&last) = spools.keys().next_back() {
        out.entry("filament_type").or_insert(Value::Array(
            (1..=last)
                .map(|i| spools.get(&i).copied().unwrap_or("").into())
                .collect(),
        ));
    }
    Ok(out)
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|s| match s {
                Value::Number(n) => n.to_string(),
                _ => s.as_str().unwrap_or("").trim().to_owned(),
            })
            .collect(),
        Value::Number(n) => vec![n.to_string()],
        Value::String(s) => s.split([';', ',']).map(|s| s.trim().to_owned()).collect(),
        _ => vec![],
    }
}

pub(crate) fn is_u1(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty());
    matches!(
        (words.next(), words.next()),
        (Some("u1"), _) | (Some("snapmaker"), Some("u1"))
    )
}

pub fn inspect(bytes: &[u8]) -> Result<Inspection, String> {
    let mut plates = Vec::new();
    let entries = extract(bytes, |name, size| {
        if let Some(index) = plate_index(name) {
            plates.push(Plate {
                index,
                entry_name: name.into(),
                bytes: size,
            });
            return false;
        }
        let path = name.to_ascii_lowercase();
        CONFIGS.contains(&path.as_str()) || model(&path)
    })?;
    if plates.is_empty() {
        return Err("No numbered G-code plates were found in this archive.".into());
    }
    plates.sort_by_key(|p| p.index);
    if plates[0].index == 0 || plates.windows(2).any(|pair| pair[0].index == pair[1].index) {
        return Err("Plate numbers must be positive and unique.".into());
    }
    let has_3d_model = entries.iter().any(|(name, bytes)| {
        model(&name.to_ascii_lowercase())
            && std::str::from_utf8(bytes)
                .is_ok_and(|xml| start_tags(xml).any(|(tag, _)| tag == "triangle"))
    });
    // The model names the machine. A preset is the owner's own label, so it only stands in for
    // a model that no file gives.
    let [mut named_model, mut named_preset] = [None, None];
    let mut archive_nozzles_mm = Vec::new();
    let mut archive_polymers = Vec::new();
    let mut archive_flow_limits_mm3_s = Vec::new();
    for path in CONFIGS {
        let Some((_, raw)) = entries
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(path))
        else {
            continue;
        };
        let data =
            settings(std::str::from_utf8(raw).map_err(|_| "Invalid UTF-8 in sliced settings.")?)?;
        for (key, named) in [
            ("printer_model", &mut named_model),
            ("printer_settings_id", &mut named_preset),
        ] {
            if let Some(value) = data.get(key) {
                for name in strings(value).into_iter().filter(|m| !m.is_empty()) {
                    if named.is_none() || !is_u1(&name) {
                        *named = Some(name);
                    }
                }
            }
        }
        if path == CONFIGS[0]
            && let Some(limits) = data.get("filament_max_volumetric_speed")
        {
            // A limit that cannot be read stays a gap, so later filaments never shift down.
            archive_flow_limits_mm3_s = strings(limits)
                .iter()
                .map(|s| s.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0))
                .collect();
        }
        if archive_nozzles_mm.is_empty() {
            // One unreadable size makes the whole list unusable, so later tools never shift down.
            archive_nozzles_mm = data
                .get("nozzle_diameter")
                .and_then(|v| {
                    strings(v)
                        .iter()
                        .map(|s| s.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0))
                        .collect::<Option<Vec<f64>>>()
                })
                .unwrap_or_default();
        }
        if archive_polymers.is_empty()
            && let Some(v) = data.get("filament_type")
        {
            let parsed = strings(v);
            if parsed.iter().any(|v| !v.is_empty()) {
                archive_polymers = parsed;
            }
        }
    }
    let printer_model = named_model.or(named_preset);
    let is_u1_printer = printer_model.as_deref().is_some_and(is_u1);
    Ok(Inspection {
        plates,
        printer_model,
        is_u1_printer,
        has_3d_model,
        archive_nozzle_mm: archive_nozzles_mm.first().copied(),
        archive_nozzles_mm,
        archive_polymers,
        archive_flow_limits_mm3_s,
    })
}

pub(crate) fn require_unsliced<'a>(paths: impl Iterator<Item = &'a String>) -> Result<(), String> {
    for path in paths {
        let lower = path.to_ascii_lowercase();
        if lower.starts_with("metadata/plate_") && lower.ends_with(".gcode") {
            return Err(
                "Open the unsliced project and slice again after editing the geometry.".into(),
            );
        }
    }
    Ok(())
}

/// Select by the plate number stored in the file, never its position in the directory.
pub fn select_plate(bytes: &[u8], number: Option<u32>) -> Result<PlateInfo, String> {
    let info = inspect(bytes)?;
    if info.printer_model.is_some() && !info.is_u1_printer {
        return Err("The sliced archive names a different printer. Slice for Snapmaker U1.".into());
    }
    let count = info.plates.len();
    let plate = info
        .plates
        .into_iter()
        .find(|p| number.is_none_or(|n| n == p.index))
        .ok_or_else(|| format!("Requested plate {} is missing.", number.unwrap_or(1)))?;
    Ok(PlateInfo {
        entry_name: plate.entry_name,
        index: plate.index,
        count,
        nozzles_mm: info.archive_nozzles_mm,
        polymers: info.archive_polymers,
        flow_limits_mm3_s: info.archive_flow_limits_mm3_s,
    })
}

pub fn selected_gcode(bytes: &[u8], number: Option<u32>) -> Result<(Vec<u8>, PlateInfo), String> {
    let plate = select_plate(bytes, number)?;
    Ok((read_plate(bytes, &plate.entry_name)?, plate))
}

/// [`selected_gcode`] without unpacking the plate into memory. What is read has to be valid UTF-8
/// and has to be read to its end, where a wrong size or checksum shows.
pub fn selected_reader(
    bytes: &[u8],
    number: Option<u32>,
) -> Result<(crate::zip::EntryReader<'_>, PlateInfo), String> {
    let plate = select_plate(bytes, number)?;
    let reader = crate::zip::EntryReader::open(bytes, &plate.entry_name)?;
    Ok((reader, plate))
}

fn validate_entry(bytes: &[u8], name: &str) -> Result<(), String> {
    let number = plate_index(name).ok_or("Select a numbered G-code plate.")?;
    if select_plate(bytes, Some(number))?.entry_name != name {
        return Err("The selected plate is missing.".into());
    }
    Ok(())
}

pub fn extract_plate(bytes: &[u8], name: &str) -> Result<Vec<u8>, String> {
    validate_entry(bytes, name)?;
    read_plate(bytes, name)
}

fn read_plate(bytes: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let data = extract(bytes, |path, _| path == name)?
        .remove(name)
        .ok_or("The selected plate is missing.")?;
    std::str::from_utf8(&data).map_err(|_| "The selected plate is not UTF-8 G-code.")?;
    Ok(data)
}

/// Replaces one sliced plate's G-code inside a `.gcode.3mf` archive, updating its
/// sibling `.md5` digest if present while preserving all other archive entries.
pub fn repack_plate(bytes: &[u8], name: &str, patched_gcode: &[u8]) -> Result<Vec<u8>, String> {
    validate_entry(bytes, name)?;
    let patched =
        std::str::from_utf8(patched_gcode).map_err(|_| "Patched plate must be UTF-8 G-code.")?;
    if patched.trim_start_matches('\u{feff}').trim().is_empty() {
        return Err("The patched plate is empty, so the archive was left alone.".into());
    }
    // Reading every member checks its CRC, so a damaged archive is never written out again.
    let files = crate::zip::inspect_3mf_zip_binary(bytes)?;
    if !files.contains_key(name) {
        return Err("The selected plate is missing.".into());
    }
    let mut edits = BTreeMap::from([(name.to_owned(), patched_gcode.to_vec())]);
    let md5_target = format!("{}.md5", name.to_ascii_lowercase());
    if let Some(md5_key) = files
        .keys()
        .find(|k| k.to_ascii_lowercase() == md5_target)
        .cloned()
    {
        edits.insert(md5_key, md5_hex_upper(patched_gcode).into_bytes());
    }
    crate::zip::rewrite_with(bytes, &edits)
}

/// Validates a `.3mf` / `.gcode.3mf` ZIP and fails closed on any `post_process` hooks across
/// metadata configs so untrusted archives cannot execute shell commands during headless Orca runs.
pub fn sanitize_project_3mf(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err("Input is not a valid .3mf ZIP archive.".into());
    }
    let mut files = crate::zip::inspect_3mf_zip_binary(bytes)?;
    let has_model = files
        .keys()
        .any(|k| k.to_ascii_lowercase().ends_with(".model"));
    let has_plate = files.keys().any(|k| plate_index(k).is_some());
    if !has_model && !has_plate {
        return Err("Archive contains no 3D .model or sliced plate entry.".into());
    }
    let changed = strip_post_process(&mut files)?;
    let edits = changed
        .iter()
        .filter_map(|key| files.remove_entry(key))
        .collect();
    crate::zip::rewrite_with(bytes, &edits)
}

/// The one rule for `post_process` hooks in an untrusted archive: JSON metadata loses the key,
/// and any other metadata that sets one is refused. Returns the entries it changed.
pub(crate) fn strip_post_process(
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    let inspect_keys: Vec<String> = files
        .keys()
        .filter(|k| {
            let low = k.to_ascii_lowercase();
            (low.starts_with("metadata/")
                || low.ends_with(".config")
                || low.ends_with(".json")
                || low.ends_with(".xml"))
                && !low.ends_with(".gcode")
                && !low.ends_with(".gcode.md5")
                && !low.ends_with(".png")
                && !low.ends_with(".jpg")
                && !low.ends_with(".jpeg")
                && !low.ends_with(".bmp")
                && !low.ends_with(".webp")
        })
        .cloned()
        .collect();
    for key in inspect_keys {
        let Some(raw) = files.get(&key) else {
            continue;
        };
        let text = std::str::from_utf8(raw)
            .map_err(|_| format!("Metadata entry '{key}' is not valid UTF-8."))?;
        let trimmed = text.trim_start_matches('\u{feff}').trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let low_key = key.to_ascii_lowercase();
        let is_json_entry = low_key == "metadata/project_settings.config"
            || low_key.ends_with(".json")
            || trimmed.starts_with('{');
        if is_json_entry {
            let mut json: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("Malformed JSON metadata in '{key}': {e}"))?;
            let Some(obj) = json.as_object_mut() else {
                return Err(format!("Metadata '{key}' must be a JSON object."));
            };
            let hook_keys: Vec<String> = obj
                .keys()
                .filter(|k| k.eq_ignore_ascii_case("post_process"))
                .cloned()
                .collect();
            if !hook_keys.is_empty() {
                for hk in hook_keys {
                    obj.remove(&hk);
                }
                let cleaned = serde_json::to_vec(&json)
                    .map_err(|e| format!("Failed to re-encode sanitized '{key}': {e}"))?;
                changed.push(key.clone());
                files.insert(key, cleaned);
            }
        } else if trimmed.lines().any(sets_post_process) {
            return Err(format!(
                "Refused untrusted metadata '{key}' containing post_process instructions."
            ));
        }
    }
    Ok(changed)
}

/// PrusaSlicer writes `; post_process = ` with no value into every project. Any other mention of
/// the key counts as a hook.
fn sets_post_process(line: &str) -> bool {
    let blank = line
        .trim_start_matches(|c: char| c == ';' || c.is_whitespace())
        .split_once('=')
        .is_some_and(|(key, value)| {
            key.trim().eq_ignore_ascii_case("post_process") && matches!(value.trim(), "" | "\"\"")
        });
    !blank && line.to_ascii_lowercase().contains("post_process")
}

/// Minimal pure-Rust RFC 1321 MD5 (uppercase hex) for Orca `.gcode.md5` sidecars.
pub(crate) fn md5_hex_upper(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((input.len() + 72) & !63);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476);
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in chunk.as_chunks::<4>().0.iter().enumerate() {
            m[i] = u32::from_le_bytes(*w);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g): (u32, usize) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_pkzip_stored_bytes;

    #[test]
    fn repack_plate_updates_gcode_and_md5_while_keeping_other_entries() {
        assert_eq!(md5_hex_upper(b""), "D41D8CD98F00B204E9800998ECF8427E");
        assert_eq!(md5_hex_upper(b"abc"), "900150983CD24FB0D6963F7D28E17F72");
        let original = write_pkzip_stored_bytes(&[
            ("Metadata/plate_1.gcode", b"G28\nG1 X10 E1 F5400\n"),
            ("Metadata/plate_1.gcode.md5", b"OLDMD5"),
            ("Metadata/plate_1.png", b"PNGDATA"),
            (
                "Metadata/project_settings.config",
                br#"{"printer_model":"Snapmaker U1"}"#,
            ),
        ]);
        let patched = b"G28\nG1 X10 E1 F1680\n";
        let repacked = repack_plate(&original, "Metadata/plate_1.gcode", patched).unwrap();
        let files = crate::zip::inspect_3mf_zip_binary(&repacked).unwrap();
        assert_eq!(files["Metadata/plate_1.gcode"], patched);
        assert_eq!(
            files["Metadata/plate_1.gcode.md5"],
            md5_hex_upper(patched).as_bytes()
        );
        assert_eq!(files["Metadata/plate_1.png"], b"PNGDATA");
        assert!(inspect(&repacked).unwrap().is_u1_printer);
        assert!(repack_plate(&original, "Metadata/plate_9.gcode", patched).is_err());
    }

    /// `repeats` runs of 258 copies of `a`, after the first one, as a fixed-Huffman DEFLATE block.
    fn deflated_run(repeats: usize) -> Vec<u8> {
        // Block header, literal `a`, then (length 258, distance 1) pairs and the end code.
        let codes = [(0b110, 3), (0x91, 8)]
            .into_iter()
            .chain((0..repeats).flat_map(|_| [(0xC5, 8), (0, 5)]))
            .chain([(0, 7)]);
        let bits: Vec<u8> = codes
            .flat_map(|(code, len)| (0..len).rev().map(move |i| (code >> i & 1) as u8))
            .collect();
        bits.chunks(8)
            .map(|byte| {
                byte.iter()
                    .enumerate()
                    .fold(0, |acc, (i, bit)| acc | bit << i)
            })
            .collect()
    }

    /// Each plate is small enough alone. Together they are far more than so small an archive can hold.
    #[test]
    fn a_small_archive_with_many_large_plates_is_refused() {
        let plate = 50 * 1024 * 1024;
        let repeats = plate / 258;
        let (deflated, plain) = (deflated_run(repeats), vec![b'a'; 1 + 258 * repeats]);
        let archive = |plates: usize| {
            let names: Vec<_> = (1..=plates)
                .map(|n| format!("Metadata/plate_{n}.gcode"))
                .collect();
            let files: Vec<_> = names.iter().map(|n| (n.as_str(), &deflated[..])).collect();
            let mut zip = write_pkzip_stored_bytes(&files);
            let mut at = crate::zip::find_eocd(&zip).unwrap().0;
            for (i, name) in names.iter().enumerate() {
                // Both headers name the method. Every plate name here has the same length.
                zip[i * (30 + name.len() + deflated.len()) + 8] = 8;
                zip[at + 10] = 8;
                zip[at + 16..at + 20].copy_from_slice(&crate::crc32_ieee(&plain).to_le_bytes());
                zip[at + 24..at + 28].copy_from_slice(&(plain.len() as u32).to_le_bytes());
                at += 46 + name.len();
            }
            zip
        };
        // Two come to 100 MB, which any archive may hold. The third goes over 128 MB.
        assert!(selected_gcode(&archive(2), Some(2)).unwrap().0 == plain);
        let three = archive(3);
        for number in [None, Some(1), Some(3)] {
            let err = selected_gcode(&three, number).map(|_| ()).unwrap_err();
            assert!(err.contains("100 times its own size"), "{err}");
        }
        let err = crate::zip::fits_in_one_check(&three, " Advice.").unwrap_err();
        assert!(err.ends_with("so it was not opened."), "{err}");
    }

    /// Carbon ROI #1: untouched members keep their compressed bytes, streamed ones included.
    #[test]
    fn rewriting_an_archive_does_not_inflate_unmodified_entries() {
        const MODEL: &str = "3D/3dmodel.model";
        let plain = vec![b'a'; 1 + 258 * 2_000];
        let deflated = deflated_run(2_000);
        assert_eq!(
            crate::inflate::inflate_raw_limited(&deflated, plain.len()).unwrap(),
            plain
        );
        let crc = crate::crc32_ieee(&plain).to_le_bytes();
        let (packed, size) = (
            (deflated.len() as u32).to_le_bytes(),
            (plain.len() as u32).to_le_bytes(),
        );

        // Bambu Studio streams its members: zeros in the local header, sizes in a data descriptor.
        let streamed = [&deflated[..], b"PK\x07\x08", &crc, &packed, &size].concat();
        let config = br#"{"printer_model":"Snapmaker U1","post_process":["/bin/sh -c evil"]}"#;
        let gcode = b"G28\nG1 X10 E1 F5400\n";
        let mut source = write_pkzip_stored_bytes(&[
            (MODEL, &streamed),
            ("Metadata/project_settings.config", config),
            ("Metadata/plate_1.gcode", gcode),
        ]);
        let cd = crate::zip::find_eocd(&source).unwrap().0;
        let patches: [(usize, &[u8]); 6] = [
            (6, &[8, 0, 8, 0]),
            (14, &[0; 12]),
            (cd + 8, &[8, 0, 8, 0]),
            (cd + 16, &crc),
            (cd + 20, &packed),
            (cd + 24, &size),
        ];
        for (at, bytes) in patches {
            source[at..at + bytes.len()].copy_from_slice(bytes);
        }
        let before = crate::inspect_3mf_zip_binary(&source).unwrap();
        assert_eq!(before[MODEL], plain);

        let patched = b"G28\nG1 X10 E1 F1680\n";
        let sanitized = sanitize_project_3mf(&source).unwrap();
        let repacked = repack_plate(&source, "Metadata/plate_1.gcode", patched).unwrap();
        for (out, edited) in [
            (&sanitized, "Metadata/project_settings.config"),
            (&repacked, "Metadata/plate_1.gcode"),
        ] {
            assert!(
                out.len() <= source.len(),
                "{} bytes grew to {}",
                source.len(),
                out.len()
            );
            assert!(out.windows(deflated.len()).any(|w| w == deflated));
            let after = crate::inspect_3mf_zip_binary(out).unwrap();
            assert_eq!(
                after.keys().collect::<Vec<_>>(),
                before.keys().collect::<Vec<_>>()
            );
            for (name, data) in &after {
                assert_eq!(*data == before[name], name != edited, "{name}");
            }
            // The local header is complete again: deflated, no data descriptor, real sizes.
            assert_eq!(out[6..10], [0, 0, 8, 0]);
            assert_eq!(out[14..26], [crc, packed, size].concat());
        }
        assert!(!sanitized.windows(12).any(|w| w == b"post_process"));

        // A member that fails its CRC is refused, not copied.
        let mut damaged = source.clone();
        let at = cd + 16;
        damaged[at] ^= 1;
        assert!(sanitize_project_3mf(&damaged).is_err());
        assert!(repack_plate(&damaged, "Metadata/plate_1.gcode", patched).is_err());
    }

    #[test]
    fn selection_rejects_zero_duplicate_numbers_and_foreign_printers() {
        for second in ["Metadata/plate_0.gcode", "Metadata/plate_02.gcode"] {
            let bytes =
                write_pkzip_stored_bytes(&[("Metadata/plate_2.gcode", b"G28"), (second, b"G90")]);
            assert!(selected_gcode(&bytes, Some(2)).is_err());
        }
        let bytes = write_pkzip_stored_bytes(&[
            ("Metadata/plate_2.gcode", b"G28"),
            (
                "Metadata/project_settings.config",
                br#"{"printer_model":"Bambu Lab X1"}"#,
            ),
        ]);
        assert!(selected_gcode(&bytes, Some(2)).is_err());
        assert!(extract_plate(&bytes, "Metadata/plate_2.gcode").is_err());
        assert!(repack_plate(&bytes, "Metadata/plate_2.gcode", b"G28").is_err());
    }

    /// A saved preset can have any name, so it only counts when no file names the printer model.
    #[test]
    fn a_renamed_u1_preset_is_not_a_different_printer() {
        const PROJECT: &str = "Metadata/project_settings.config";
        const SLICE: &str = "Metadata/slice_info.config";
        const PLATE: &str = "Metadata/plate_1.gcode";
        let custom_preset =
            r#"<config><metadata key="printer_settings_id" value="My U1 0.6"/></config>"#;
        let foreign_model = r#"<config><metadata key="printer_model" value="Prusa MK4"/></config>"#;
        for (project, slice, accepted) in [
            (
                r#"{"printer_model":"Snapmaker U1","printer_settings_id":"My U1 0.6"}"#,
                "<config/>",
                true,
            ),
            (
                r#"{"printer_model":"Snapmaker U1","printer_settings_id":"Workshop, left"}"#,
                "<config/>",
                true,
            ),
            (r#"{"printer_model":"Snapmaker U1"}"#, custom_preset, true),
            (
                r#"{"printer_settings_id":"Snapmaker U1 (0.6 nozzle)"}"#,
                "<config/>",
                true,
            ),
            (
                r#"{"printer_model":"Prusa MK4","printer_settings_id":"Snapmaker U1 (0.6 nozzle)"}"#,
                "<config/>",
                false,
            ),
            (r#"{"printer_model":"Snapmaker U1"}"#, foreign_model, false),
            (
                r#"{"printer_settings_id":"Bambu Lab P1S 0.4 nozzle"}"#,
                "<config/>",
                false,
            ),
        ] {
            let bytes = write_pkzip_stored_bytes(&[
                (PLATE, b"G28"),
                (PROJECT, project.as_bytes()),
                (SLICE, slice.as_bytes()),
            ]);
            assert_eq!(
                inspect(&bytes).unwrap().is_u1_printer,
                accepted,
                "{project} {slice}"
            );
            assert_eq!(
                selected_gcode(&bytes, None).is_ok(),
                accepted,
                "{project} {slice}"
            );
            assert_eq!(
                repack_plate(&bytes, PLATE, b"G90").is_ok(),
                accepted,
                "{project} {slice}"
            );
        }
    }

    #[test]
    fn numeric_plates_xml_fallback_and_exact_utf8() {
        let first = b"\xef\xbb\xbf; note\r\nG28\r\n";
        let bytes=write_pkzip_stored_bytes(&[
            ("Metadata/plate_10.gcode",b"G90"),
            ("Metadata/plate_2.gcode",first),
            ("Metadata/plate_3.gcode.md5",b"ignore"),
            ("Metadata/model_settings.config",br#"<config><metadata key="printer_settings_id" value="Snapmaker U1 (0.4 nozzle)"/></config>"#),
            ("Metadata/slice_info.config",br#"<plate><metadata key="nozzle_diameter" value="0.4"/><filament id="1" type="PLA"/><filament id="4" type="PETG"/></plate>"#),
            ("3D/3dmodel.model",b"<triangles><!-- <triangle/> --></triangles>"),
            ("3D/Objects/mesh.model",b"<m:triangle v1='0' v2='1' v3='2'/>"),
        ]);
        let info = inspect(&bytes).unwrap();
        assert!(info.is_u1_printer && info.has_3d_model);
        assert_eq!(selected_gcode(&bytes, Some(2)).unwrap().0, first);
        assert!(selected_gcode(&bytes, Some(0)).is_err());
        assert!(selected_gcode(&bytes, Some(1)).is_err());
        assert_eq!(info.archive_nozzle_mm, Some(0.4));
        assert_eq!(info.archive_polymers, ["PLA", "", "", "PETG"]);
        assert_eq!(
            info.plates.iter().map(|p| p.index).collect::<Vec<_>>(),
            [2, 10]
        );
        assert_eq!(info.plates[0].bytes, first.len());
        assert_eq!(
            extract_plate(&bytes, &info.plates[0].entry_name).unwrap(),
            first
        );
        assert!(extract_plate(&bytes, "Metadata/slice_info.config").is_err());
        assert!(extract_plate(&bytes, "Metadata/plate_4.gcode").is_err());
    }

    #[test]
    fn metadata_does_not_require_valid_toolpath_and_other_printers_stay_foreign() {
        for printer in ["Bambu Lab X1", "Bambu P1", "A1 mini", "H2D", "U10", "U1"] {
            let project=serde_json::json!({"printer_model":printer,"filament_type":["PLA","PETG","PLA","TPU"],"nozzle_diameter":[0.6]}).to_string();
            let bytes = write_pkzip_stored_bytes(&[
                ("Metadata/project_settings.config", project.as_bytes()),
                ("Metadata/plate_1.gcode", b"\xff"),
                (
                    "3D/3dmodel.model",
                    b"<triangles><!-- <triangle/> --></triangles>",
                ),
            ]);
            let info = inspect(&bytes).unwrap();
            assert_eq!(info.is_u1_printer, printer == "U1");
            assert!(!info.has_3d_model);
            assert_eq!(info.archive_nozzle_mm, Some(0.6));
            assert_eq!(info.archive_polymers, ["PLA", "PETG", "PLA", "TPU"]);
            assert!(extract_plate(&bytes, "Metadata/plate_1.gcode").is_err());
        }
    }

    #[test]
    fn sanitize_project_3mf_strips_post_process_hooks() {
        let project = serde_json::json!({
            "printer_model": "Snapmaker U1",
            "post_process": ["/bin/sh -c evil"]
        })
        .to_string();
        let bytes = write_pkzip_stored_bytes(&[
            ("Metadata/project_settings.config", project.as_bytes()),
            ("3D/3dmodel.model", b"<model/>"),
        ]);
        let clean = sanitize_project_3mf(&bytes).unwrap();
        let entries = crate::zip::inspect_3mf_zip(&clean).unwrap();
        let ps: serde_json::Value =
            serde_json::from_str(&entries["Metadata/project_settings.config"]).unwrap();
        assert!(ps.get("post_process").is_none());
        assert_eq!(ps["printer_model"], "Snapmaker U1");
        assert!(sanitize_project_3mf(b"not a zip").is_err());

        // UTF-8 BOM prefix must still strip post_process cleanly
        let mut bom_cfg = b"\xEF\xBB\xBF".to_vec();
        bom_cfg.extend_from_slice(project.as_bytes());
        let bom_3mf = write_pkzip_stored_bytes(&[
            ("Metadata/project_settings.config", &bom_cfg),
            ("3D/3dmodel.model", b"<model/>"),
        ]);
        let clean_bom = sanitize_project_3mf(&bom_3mf).unwrap();
        let bom_entries = crate::zip::inspect_3mf_zip(&clean_bom).unwrap();
        let bom_ps: serde_json::Value =
            serde_json::from_str(&bom_entries["Metadata/project_settings.config"]).unwrap();
        assert!(bom_ps.get("post_process").is_none());

        // Malformed INI/XML post_process must fail closed
        let ini_3mf = write_pkzip_stored_bytes(&[
            (
                "Metadata/project_settings.config",
                b"post_process = /bin/sh",
            ),
            ("3D/3dmodel.model", b"<model/>"),
        ]);
        assert!(sanitize_project_3mf(&ini_3mf).is_err());

        // Model-less sliced .gcode.3mf is accepted cleanly
        let sliced_only = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", b"G28\n")]);
        assert!(sanitize_project_3mf(&sliced_only).is_ok());
    }
}
