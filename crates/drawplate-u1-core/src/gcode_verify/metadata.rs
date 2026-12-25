pub(super) enum DeclaredNozzleParse {
    Valid(Vec<f64>),
    Malformed(String),
}

pub(super) fn parse_declared_nozzle_diameters_mm(raw: &str) -> Option<DeclaredNozzleParse> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    // The same key match as `profiles`, or the two would disagree about what the file declares.
    let (key, val) = trimmed.strip_prefix(';')?.split_once(['=', ':'])?;
    if !key.trim().eq_ignore_ascii_case("nozzle_diameter") {
        return None;
    }
    let val = val.trim();
    if val.is_empty() {
        return Some(DeclaredNozzleParse::Malformed(
            "Empty '; nozzle_diameter =' declaration.".into(),
        ));
    }
    let mut out = Vec::new();
    for part in val.split([',', ';']) {
        let p = part.trim().trim_matches('"').trim_matches('\'');
        if p.is_empty() {
            return Some(DeclaredNozzleParse::Malformed(format!(
                "Empty token in '; nozzle_diameter = {}' declaration.",
                val
            )));
        }
        let Ok(mm) = p.parse::<f64>() else {
            return Some(DeclaredNozzleParse::Malformed(format!(
                "Invalid token '{}' in '; nozzle_diameter = {}' declaration.",
                p, val
            )));
        };
        if !mm.is_finite() || mm <= 0.0 || mm > 5.0 {
            return Some(DeclaredNozzleParse::Malformed(format!(
                "Out-of-range nozzle '{}' in '; nozzle_diameter = {}' declaration.",
                p, val
            )));
        }
        out.push(mm);
    }
    if out.is_empty() || out.len() > 4 {
        return Some(DeclaredNozzleParse::Malformed(format!(
            "Invalid nozzle count ({}) in '; nozzle_diameter = {}' declaration.",
            out.len(),
            val
        )));
    }
    Some(DeclaredNozzleParse::Valid(out))
}

/// True only for a real `;LAYER_CHANGE` / `;CHANGE_LAYER` marker, optionally followed by
/// whitespace-separated arguments. Config lines such as `; layer_change_gcode = ...` never count.
pub(super) fn is_layer_marker(comment_body: &str) -> bool {
    is_marker(comment_body, ["LAYER_CHANGE", "CHANGE_LAYER"])
}

/// `Some(true)` where a tower block starts, `Some(false)` where it ends.
pub(super) fn tower_block_marker(comment_body: &str) -> Option<bool> {
    if is_marker(comment_body, ["WIPE_TOWER_START", "PRIME_TOWER_START"]) {
        Some(true)
    } else {
        is_marker(comment_body, ["WIPE_TOWER_END", "PRIME_TOWER_END"]).then_some(false)
    }
}

/// The comment's first word is exactly one of `names`, and the comment is not a setting.
fn is_marker(comment_body: &str, names: [&str; 2]) -> bool {
    let mut words = comment_body.split_whitespace();
    words
        .next()
        .is_some_and(|w| names.iter().any(|name| w.eq_ignore_ascii_case(name)))
        && words.next().is_none_or(|w| !w.starts_with(['=', ':']))
}

/// Total layers declared by the slicer: `; total layer number: N`, `;LAYER_COUNT:N`.
pub(super) fn parse_declared_layer_count(comment_body: &str) -> Option<usize> {
    let (key, value) = comment_body.split_once([':', '='])?;
    let key = key.trim();
    if !["total layer number", "total layers count", "layer_count"]
        .iter()
        .any(|k| key.eq_ignore_ascii_case(k))
    {
        return None;
    }
    value.trim().parse().ok().filter(|&n| n > 0)
}

pub(super) fn parse_slicer_header_kv(comment_body: &str) -> Option<(&str, &str)> {
    let (key, val) = comment_body.split_once('=')?;
    let k = key.trim();
    let v = val.trim().trim_matches('"').trim_matches('\'');
    if k.is_empty() || v.is_empty() {
        return None;
    }
    Some((k, v))
}

pub(super) fn parse_line_width_mm(raw: &str, nozzle_mm: f64) -> Option<f64> {
    let s = raw.trim().trim_matches('"').trim_matches('\'');
    if let Some(pct_s) = s.strip_suffix('%') {
        let pct = pct_s.trim().parse::<f64>().ok()?;
        (pct.is_finite() && pct > 0.0).then_some(nozzle_mm * pct / 100.0)
    } else {
        let mm = s.parse::<f64>().ok()?;
        (mm.is_finite() && mm > 0.0).then_some(mm)
    }
}
