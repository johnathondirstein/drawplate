#![forbid(unsafe_code)]

//! The lines of a file that its settings come from.
//!
//! Orca writes its settings after the moves, and several parts of a check read them. Going through
//! the whole file each time is slow, and needs all of it in memory. One scan keeps the few lines
//! that any of them can use, exactly as they are and in order, so they read the same answer from a
//! few kilobytes.

use crate::extra_tools::{selected_tool, table_entry};
use crate::receipt::is_receipt_line;

const BOM: char = '\u{feff}';

/// Every setting that `profiles`, `extra_tools` and `gcode_verify::replay::declared` read by name.
/// A key that is missing here is invisible to them.
const KEYS: [&str; 19] = [
    "filament_type",
    "filament_settings_id",
    "filament_density",
    "filament_max_volumetric_speed",
    "filament_retract_restart_extra",
    "filament used [g]",
    "filament used [mm]",
    "nozzle_diameter",
    "print_sequence",
    "enable_support",
    "enable_pressure_advance",
    "enable_prime_tower",
    "retract_restart_extra",
    "layer_height",
    "initial_layer_print_height",
    "raft_contact_distance",
    "support_top_z_distance",
    "detect_overhang_wall",
    "timelapse_type",
];
/// Custom G-code settings, such as `filament_start_gcode`.
const CUSTOM_GCODE: &str = "_gcode";

fn is_setting(key: &str) -> bool {
    let tail = key.len().checked_sub(CUSTOM_GCODE.len());
    KEYS.iter().any(|known| known.eq_ignore_ascii_case(key))
        || tail
            .and_then(|at| key.get(at..))
            .is_some_and(|tail| tail.eq_ignore_ascii_case(CUSTOM_GCODE))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FileSettings {
    text: String,
    /// Size of the whole file.
    pub(crate) file_bytes: usize,
    /// Bytes between an overhang wall's role comment and the next role comment.
    pub(crate) overhang_bytes: usize,
    /// A line of the file is a Drawplate receipt.
    pub(crate) stamped: bool,
}

impl FileSettings {
    pub(crate) fn read(gcode: &str) -> Self {
        let mut scan = Scan::default();
        scan.take(gcode);
        scan.finish()
    }

    /// The lines that were kept, each as the file writes it.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

/// Reads a file in pieces. Each piece has to end where a line ends.
#[derive(Default)]
pub(crate) struct Scan {
    found: FileSettings,
    /// Length of the byte order marks that start the file. Offsets are counted from behind them.
    bom: usize,
    /// Where the current overhang wall's role comment stands.
    overhang_from: Option<usize>,
    tools_seen: u32,
}

/// The first byte that can make its line worth a look: a comment, or the `T` that starts a tool
/// change and is part of `SET_PRINT_EXTRUDER_MAP`. Moves have neither.
fn next_candidate(bytes: &[u8]) -> Option<usize> {
    let hit = |b: u8| (b == b';') | (b | 0x20 == b't');
    let (blocks, rest) = bytes.as_chunks::<32>();
    // Without an early exit inside a block, the compiler compares its bytes all at once.
    let clean = blocks
        .iter()
        .take_while(|block| !block.iter().fold(false, |any, &b| any | hit(b)))
        .count();
    let tail = blocks.get(clean).map_or(rest, |block| &block[..]);
    Some(clean * 32 + tail.iter().position(|&b| hit(b))?)
}

impl Scan {
    pub(crate) fn take(&mut self, piece: &str) {
        if piece.is_empty() {
            return;
        }
        let begin = self.found.file_bytes;
        self.found.file_bytes += piece.len();
        let bytes = piece.as_bytes();
        let mut at = 0;
        if begin == 0 {
            let first = piece.split('\n').next().unwrap_or(piece);
            let bare = first.trim_start_matches(BOM);
            self.bom = first.len() - bare.len();
            // Some readers skip byte order marks at the very start and no others do. An empty first
            // line keeps a mark from further down away from the start.
            if self.bom > 0 {
                self.found.stamped |= is_receipt_line(bare.as_bytes());
                self.keep(first);
                self.role(bare, 0);
                at = first.len();
            } else {
                self.found.text.push('\n');
            }
        }
        while let Some(hit) = next_candidate(&bytes[at..]) {
            let hit = at + hit;
            let start = bytes[at..hit]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(at, |newline| at + newline + 1);
            let end = piece[hit..].find('\n').map_or(piece.len(), |n| hit + n);
            self.line(&piece[start..end], begin + start);
            at = end;
        }
    }

    pub(crate) fn finish(mut self) -> FileSettings {
        if let Some(from) = self.overhang_from {
            self.found.overhang_bytes += self.found.file_bytes - from;
        }
        self.found
    }

    fn keep(&mut self, line: &str) {
        self.found.text.push_str(line);
        self.found.text.push('\n');
    }

    fn line(&mut self, line: &str, at: usize) {
        // Not every reader accepts a mark before the semicolon. They decide that for themselves.
        let inner = line.trim_start_matches(|c: char| c.is_whitespace() || c == BOM);
        match inner.as_bytes().first() {
            Some(b';') => {
                self.found.stamped |= is_receipt_line(line.as_bytes());
                if let Some((key, _)) = inner[1..].split_once(['=', ':']) {
                    if is_setting(key.trim()) {
                        self.keep(line);
                    } else {
                        self.role(line, at - self.bom);
                    }
                }
            }
            Some(b'T' | b't') => {
                if let Some(tool) = selected_tool(line)
                    && let Some(bit) = u32::try_from(tool).ok().and_then(|t| 1u32.checked_shl(t))
                    && self.tools_seen & bit == 0
                {
                    self.tools_seen |= bit;
                    self.keep(line);
                }
            }
            Some(b'S') if table_entry(line).is_some() => self.keep(line),
            _ => {}
        }
    }

    /// `at` is where the line starts, counted from behind the marks that start the file.
    fn role(&mut self, line: &str, at: usize) {
        let comment = line.trim_start();
        let Some((key, value)) = comment
            .strip_prefix(';')
            .and_then(|body| body.split_once(['=', ':']))
        else {
            return;
        };
        let key = key.trim();
        if key.eq_ignore_ascii_case("type") || key.eq_ignore_ascii_case("feature") {
            let at = at + line.len() - comment.len();
            if let Some(from) = self.overhang_from.take() {
                self.found.overhang_bytes += at - from;
            }
            self.overhang_from = value
                .trim()
                .eq_ignore_ascii_case("Overhang wall")
                .then_some(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode_verify::declared_debug;
    use crate::profiles::resolve_from_settings;

    const LINES: [&str; 41] = [
        "G1 X1 Y2 E0.1",
        "G1 X1 Y2 E0.1 ; T5",
        "G1 X1 Y2 E0.1 ; filament_type = ABS",
        "; filament_type = PLA;PETG;TPU;ABS;PLA",
        ";filament_type:PLA",
        "; FILAMENT_TYPE = PETG,TPU",
        "\u{2009}; filament_type = PVA;PLA\r",
        "\u{feff}; filament_type = PC;PLA;PLA;PLA;ASA",
        "\u{feff}\u{feff} ; nozzle_diameter = 0.6",
        ";; filament_type = PA",
        "; filament_type_x = PA",
        "; my filament_type = PA",
        "; filament_type",
        "; filament_settings_id = \"Snapmaker PETG HF\";\"a, \\\"b\"",
        "; nozzle_diameter = 0.4",
        "; nozzle_diameter=0.6,0.4",
        "; Nozzle_Diameter: 0.6",
        "; filament_max_volumetric_speed = 12,8,,nil",
        "; filament_max_volumetric_speed = 9",
        "; filament used [g] = 1,0,2,0,3",
        "; Filament Used [mm] = 100.5,nil",
        "; filament used [cm3] = 1",
        "; filament_density = 1.3",
        "; Machine_Start_GCODE = \"M221 S97\\nT5\"",
        "; _gcode = M221 S105",
        "; layer_height = 0.28",
        "; enable_support = 0",
        "; enable_support = \"1\"",
        "; print_sequence = by object",
        "; retract_restart_extra = 0.05",
        "; detect_overhang_wall = 1",
        ";TYPE:Overhang wall",
        " ; feature = overhang WALL",
        "\u{feff};TYPE:Overhang wall",
        ";TYPE:Outer wall",
        "T4",
        "  t5 ; next",
        "T40",
        "Tx",
        "SET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=4 MAP_EXTRUDER=1",
        "",
    ];

    /// Every reader gets the same answer from the kept lines as from the whole file, in one piece or
    /// in many.
    #[test]
    fn the_kept_lines_say_what_the_file_says() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for case in 0..20_000 {
            let mut file = String::new();
            for _ in 0..below(14) {
                file += LINES[below(LINES.len())];
                file.push('\n');
            }
            if case % 3 == 0 {
                file.pop();
            }
            let whole = FileSettings::read(&file);
            let kept = whole.text();
            let mut scan = Scan::default();
            for line in file.split_inclusive('\n') {
                scan.take(line);
            }
            assert_eq!(scan.finish(), whole, "{file:?}");
            assert_eq!(whole.overhang_bytes, overhang_bytes(&file), "{file:?}");
            // The readers on the whole file, as they were before anything was left out.
            let all = FileSettings {
                text: file.clone(),
                ..FileSettings::read(&file)
            };
            for (preset, nozzle, polymers) in [
                (None, None, None),
                (Some("u1-0.4-stock"), None, None),
                (None, Some(0.6), Some(["PLA", "PETG", "TPU", "PEBA"])),
            ] {
                let ask =
                    |from| resolve_from_settings(from, preset, nozzle, polymers, None).unwrap();
                let (ours, theirs) = (ask(&whole), ask(&all));
                assert_eq!(format!("{ours:?}"), format!("{theirs:?}"), "{file:?}");
                assert_eq!(
                    declared_debug(kept, &ours),
                    declared_debug(&file, &ours),
                    "{file:?}"
                );
                let support = |from| crate::profiles::apply_flow_headers(from, &mut ours.clone());
                assert_eq!(support(&whole), support(&all), "{file:?}");
            }
        }
    }

    /// The same sum, worked out from offsets into the text as the first version did.
    fn overhang_bytes(gcode: &str) -> usize {
        let text = gcode.trim_start_matches(BOM);
        let (mut at, mut from, mut sum) = (0, None, 0);
        for line in text.split_inclusive('\n') {
            let comment = line.trim_start();
            let body = comment.strip_prefix(';');
            if let Some((key, value)) = body.and_then(|b| b.split_once(['=', ':']))
                && matches!(key.trim().to_ascii_lowercase().as_str(), "type" | "feature")
            {
                let here = at + line.len() - comment.len();
                sum += from.take().map_or(0, |from| here - from);
                from = value.trim().eq_ignore_ascii_case("overhang wall").then_some(here);
            }
            at += line.len();
        }
        sum + from.map_or(0, |from| gcode.len() - from)
    }

    #[test]
    fn a_candidate_is_found_at_every_offset() {
        for len in 0..100 {
            assert_eq!(next_candidate(&vec![b'G'; len]), None);
            for at in 0..len {
                for byte in *b";Tt" {
                    let mut line = vec![b'1'; len];
                    line[at..].fill(b';');
                    line[at] = byte;
                    assert_eq!(next_candidate(&line), Some(at));
                }
            }
        }
    }
}
