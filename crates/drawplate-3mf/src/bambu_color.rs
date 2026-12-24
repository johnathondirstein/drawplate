#![forbid(unsafe_code)]

//! CIEDE2000 (`ΔE_00`) color + polymer U1 toolhead solver and Z-liveness head reload
//! scheduler for projects with more filaments than heads (`bambu_color.rs`).

use drawplate_contracts::{FilamentKind, PrinterProfile, ToolheadSlot, TranspiledSlotMapping};
use std::f64::consts::PI;

/// Classifies a slicer filament name by whole tokens, so `PCTG` is never read as `PC`.
/// Returns `None` for a polymer the U1 tables do not cover.
pub fn try_parse_filament_kind(raw: &str) -> Option<FilamentKind> {
    let upper = raw.to_uppercase();
    let mut fiber = false;
    let mut tokens: Vec<&str> = Vec::new();
    for token in upper
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        match token
            .strip_suffix("CF")
            .or_else(|| token.strip_suffix("GF"))
        {
            Some(base) => {
                fiber = true;
                if !base.is_empty() {
                    tokens.push(base);
                }
            }
            None => tokens.push(token),
        }
    }
    // A grade number may follow the polymer directly: TPU95A, PA6, PA12.
    let is = |token: &str, names: &[&str]| {
        names.iter().any(|name| {
            token.strip_prefix(*name).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit())
            })
        })
    };
    let has = |names: &[&str]| tokens.iter().any(|token| is(token, names));
    // Preset names also say "PA 0.02" (pressure advance), "PA settings" and "PC-look".
    // Only "0.0x" is pressure advance: "PA 0.4" is nylon for a 0.4 nozzle.
    let nylon = tokens.iter().enumerate().any(|(i, &token)| match token {
        "PA" => {
            let pressure_advance = tokens.get(i + 1) == Some(&"0")
                && tokens
                    .get(i + 2)
                    .is_some_and(|digits| digits.starts_with('0'));
            !pressure_advance
                && !tokens[..i]
                    .iter()
                    .any(|t| is(t, &["PLA", "PETG", "PCTG", "ABS", "ASA", "TPU"]))
        }
        // "PA0.02" is pressure advance written without the space.
        "PA0"
            if tokens
                .get(i + 1)
                .is_some_and(|digits| digits.starts_with('0')) =>
        {
            false
        }
        _ => is(token, &["PA", "PAHT", "PPA", "NYLON"]),
    });
    let polycarbonate = tokens
        .iter()
        .take_while(|t| !is(t, &["PLA", "PETG", "PCTG"]))
        .any(|t| is(t, &["PC"]));
    if has(&["PEBA"]) {
        Some(FilamentKind::PEBA)
    } else if has(&["TPU", "TPE"]) {
        Some(FilamentKind::TPU)
    } else if has(&["PVA", "BVOH"]) {
        Some(FilamentKind::PVA)
    } else if nylon {
        Some(FilamentKind::PA)
    } else if polycarbonate {
        Some(FilamentKind::PC)
    } else if has(&["ASA"]) {
        Some(FilamentKind::ASA)
    } else if has(&["ABS"]) {
        Some(FilamentKind::ABS)
    } else if has(&["PETG", "PCTG"]) {
        Some(if fiber {
            FilamentKind::PETGCF
        } else {
            FilamentKind::PETG
        })
    } else if has(&["PLA"]) {
        Some(FilamentKind::PLA)
    } else if has(&["FLEX"]) {
        // Last, because "flex plate" is common. Alone it still means a flexible filament.
        Some(FilamentKind::TPU)
    } else {
        None
    }
}

/// [`try_parse_filament_kind`] with PLA for unknown names.
pub fn parse_filament_kind(raw: &str) -> FilamentKind {
    try_parse_filament_kind(raw).unwrap_or(FilamentKind::PLA)
}

fn hex_to_lab(hex: &str) -> [f64; 3] {
    let clean = hex.trim().trim_start_matches('#');
    let rgb = if clean.is_ascii() && clean.len() >= 6 {
        u32::from_str_radix(&clean[..6], 16).unwrap_or(0x27292E)
    } else {
        0x27292E
    };
    let lin = |c: u32| -> f64 {
        let s = (c as f64) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (
        lin((rgb >> 16) & 0xFF),
        lin((rgb >> 8) & 0xFF),
        lin(rgb & 0xFF),
    );
    let x = (r * 0.412_456_4 + g * 0.357_576_1 + b * 0.180_437_5) / 0.950_47;
    let y = r * 0.212_672_9 + g * 0.715_152_2 + b * 0.072_175_0;
    let z = (r * 0.019_333_9 + g * 0.119_192_0 + b * 0.950_304_1) / 1.088_83;
    let f = |t: f64| {
        if t > 0.008_856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Exact CIEDE2000 (`ΔE_00`) perceptual color difference between two sRGB hex strings.
pub fn delta_e00_hex(hex_a: &str, hex_b: &str) -> f64 {
    let [l1, a1, b1] = hex_to_lab(hex_a);
    let [l2, a2, b2] = hex_to_lab(hex_b);
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let c_bar = 0.5 * (c1 + c2);
    let c7 = c_bar.powi(7);
    let g = 0.5 * (1.0 - (c7 / (c7 + 25.0_f64.powi(7))).sqrt());
    let (ap1, ap2) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (cp1, cp2) = (ap1.hypot(b1), ap2.hypot(b2));
    let hp = |b: f64, ap: f64| {
        if b == 0.0 && ap == 0.0 {
            0.0
        } else {
            b.atan2(ap).to_degrees().rem_euclid(360.0)
        }
    };
    let (hp1, hp2) = (hp(b1, ap1), hp(b2, ap2));
    let dlp = l2 - l1;
    let dcp = cp2 - cp1;
    let dhp_deg = if cp1 * cp2 == 0.0 {
        0.0
    } else if (hp2 - hp1).abs() <= 180.0 {
        hp2 - hp1
    } else if hp2 - hp1 > 180.0 {
        hp2 - hp1 - 360.0
    } else {
        hp2 - hp1 + 360.0
    };
    let dhp = 2.0 * (cp1 * cp2).sqrt() * (0.5 * dhp_deg.to_radians()).sin();
    let lp_bar = 0.5 * (l1 + l2);
    let cp_bar = 0.5 * (cp1 + cp2);
    let hp_bar = if cp1 * cp2 == 0.0 {
        hp1 + hp2
    } else if (hp1 - hp2).abs() <= 180.0 {
        0.5 * (hp1 + hp2)
    } else if hp1 + hp2 < 360.0 {
        0.5 * (hp1 + hp2 + 360.0)
    } else {
        0.5 * (hp1 + hp2 - 360.0)
    };
    let t = 1.0 - 0.17 * (hp_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hp_bar).to_radians().cos()
        + 0.32 * (3.0 * hp_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hp_bar - 63.0).to_radians().cos();
    let dtheta = 30.0 * (-((hp_bar - 275.0) / 25.0).powi(2)).exp();
    let cp7 = cp_bar.powi(7);
    let rc = 2.0 * (cp7 / (cp7 + 25.0_f64.powi(7))).sqrt();
    let sl = 1.0 + (0.015 * (lp_bar - 50.0).powi(2)) / (20.0 + (lp_bar - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cp_bar;
    let sh = 1.0 + 0.015 * cp_bar * t;
    let rt = -(2.0 * dtheta * PI / 180.0).sin() * rc;
    let (kl, kc, kh) = (dl(dlp, sl), dl(dcp, sc), dl(dhp, sh));
    ((kl * kl + kc * kc + kh * kh + rt * kc * kh).max(0.0)).sqrt()
}

fn dl(d: f64, s: f64) -> f64 {
    d / s.max(1e-9)
}

const PERMS_4: [[usize; 4]; 24] = [
    [0, 1, 2, 3],
    [0, 1, 3, 2],
    [0, 2, 1, 3],
    [0, 2, 3, 1],
    [0, 3, 1, 2],
    [0, 3, 2, 1],
    [1, 0, 2, 3],
    [1, 0, 3, 2],
    [1, 2, 0, 3],
    [1, 2, 3, 0],
    [1, 3, 0, 2],
    [1, 3, 2, 0],
    [2, 0, 1, 3],
    [2, 0, 3, 1],
    [2, 1, 0, 3],
    [2, 1, 3, 0],
    [2, 3, 0, 1],
    [2, 3, 1, 0],
    [3, 0, 1, 2],
    [3, 0, 2, 1],
    [3, 1, 0, 2],
    [3, 1, 2, 0],
    [3, 2, 0, 1],
    [3, 2, 1, 0],
];

/// Polymer distance. Every inexact match costs at least 1000, so matching more polymers
/// exactly always beats any combination of near misses.
fn polymer_rank(source: FilamentKind, bay: &ToolheadSlot) -> u32 {
    use FilamentKind::{ABS, ASA, PEBA, PETG, PETGCF, TPU};
    if !bay.loaded {
        1_000_000
    } else if bay.filament == source {
        0
    } else if matches!(
        (source, bay.filament),
        (ABS, ASA) | (ASA, ABS) | (PETG, PETGCF) | (PETGCF, PETG) | (TPU, PEBA) | (PEBA, TPU)
    ) {
        1_001
    } else if bay.filament.is_elastomer() != source.is_elastomer() {
        1_100
    } else if bay.filament.requires_enclosure() != source.requires_enclosure() {
        1_020
    } else {
        1_004
    }
}

/// One source filament that the project really extrudes.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceSlot {
    /// 1-based slot number in the source project.
    pub slot: u8,
    pub material: String,
    pub color_hex: String,
    pub z_range_mm: [f64; 2],
}

/// Two filaments of one polymer closer than this look the same and may share a head.
const SAME_COLOR_DELTA_E: f64 = 2.0;

/// Maps the used source filaments onto the four U1 heads.
///
/// The first filaments to print (up to the loaded head count) are matched exactly over all `4!`
/// assignments, ranked by polymer and then by `ΔE_00`. Each further filament must either look
/// the same as the one in a head, or start at a height where a head of its own polymer has
/// finished, which schedules a reload pause. Otherwise the project cannot run on four heads and
/// this returns an error.
pub fn solve_u1_slot_mapping(
    source_slots: &[SourceSlot],
    u1_profile: &PrinterProfile,
) -> Result<Vec<TranspiledSlotMapping>, String> {
    let bays = u1_profile.effective_toolheads();
    let loaded = bays.iter().filter(|b| b.loaded).count();
    if loaded == 0 {
        return Err("The Snapmaker U1 profile has no loaded toolheads".to_owned());
    }
    let kinds: Vec<FilamentKind> = source_slots
        .iter()
        .map(|s| parse_filament_kind(&s.material))
        .collect();
    let mut order: Vec<usize> = (0..source_slots.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&source_slots[a], &source_slots[b]);
        a.z_range_mm[0]
            .total_cmp(&b.z_range_mm[0])
            .then(a.slot.cmp(&b.slot))
    });
    let primary_n = order.len().min(loaded);

    let mut best_perm = PERMS_4[0];
    let mut best = (u32::MAX, f64::INFINITY);
    for perm in PERMS_4 {
        let (mut rank, mut delta) = (0u32, 0.0f64);
        for (&i, &bay) in order.iter().zip(&perm).take(primary_n) {
            rank += polymer_rank(kinds[i], &bays[bay]);
            delta += delta_e00_hex(&source_slots[i].color_hex, &bays[bay].color_hex);
        }
        if rank < best.0 || (rank == best.0 && delta < best.1 - 1e-9) {
            best = (rank, delta);
            best_perm = perm;
        }
    }

    let mut busy_until = [f64::NEG_INFINITY; 4];
    let mut occupant: [Option<usize>; 4] = [None; 4];
    let mut reloaded = [false; 4];
    let mut out = Vec::with_capacity(source_slots.len());
    for (pos, &i) in order.iter().enumerate() {
        let source = &source_slots[i];
        let [z0, z1] = source.z_range_mm;
        let look_alike = (0..4).find(|&b| {
            occupant[b].is_some_and(|j| {
                kinds[j] == kinds[i]
                    && delta_e00_hex(&source_slots[j].color_hex, &source.color_hex)
                        <= SAME_COLOR_DELTA_E
            })
        });
        // A head of another polymer would print this filament at the wrong temperatures.
        let idle = (0..4)
            .filter(|&b| {
                bays[b].loaded
                    && bays[b].filament == kinds[i]
                    && z0 > 0.0
                    && busy_until[b] <= z0 + 1e-6
            })
            .min_by(|&a, &b| busy_until[a].total_cmp(&busy_until[b]));
        let (bay, reload) = if pos < primary_n {
            (best_perm[pos], false)
        } else if let Some(b) = look_alike {
            (b, reloaded[b])
        } else if let Some(b) = idle {
            (b, true)
        } else {
            return Err(format!(
                "Filament slot {} ({} {}, Z {z0:.2} to {z1:.2} mm) needs a head, but this project \
                 uses {} filaments and no U1 head loaded with {} is finished at that height. \
                 Reduce it to {loaded} filaments, or convert plates that use different filaments \
                 as separate projects.",
                source.slot,
                source.material,
                source.color_hex,
                source_slots.len(),
                kinds[i].slicer_label(),
            ));
        };
        busy_until[bay] = busy_until[bay].max(z1);
        occupant[bay] = Some(i);
        reloaded[bay] = reload;
        let head = &bays[bay];
        // After a reload the head holds the source filament itself.
        let u1_hex = if reload {
            &source.color_hex
        } else {
            &head.color_hex
        };
        out.push(TranspiledSlotMapping {
            source_slot: source.slot,
            source_material: source.material.clone(),
            source_hex: source.color_hex.clone(),
            assigned_toolhead: bay as u8,
            u1_material: head.filament.slicer_label().to_owned(),
            u1_hex: u1_hex.clone(),
            delta_e00: (delta_e00_hex(&source.color_hex, u1_hex) * 100.0).round() / 100.0,
            z_range_mm: source.z_range_mm,
            docked_reload_at_z_mm: reload.then_some(z0),
        });
    }
    out.sort_by_key(|m| m.source_slot);
    Ok(out)
}
