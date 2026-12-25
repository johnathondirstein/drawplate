#![forbid(unsafe_code)]

//! Filaments above T3. The U1 has four heads, but a file may list up to 32 filaments. The printer
//! keeps a table that gives each one a head. It is set when the print starts, so the file does not
//! show it.
//!
//! A filament above T3 has to land on a head that no other filament of the job uses, or it would
//! print through the wrong spool. So when a head is free, this filament is checked there: its own
//! material, heat, flow and moves, whichever free head the owner picks. When none is free, it
//! shares a head that nobody can name, and its heat and flow are left out of the check.
//! Either way the result is never a PASS.

use crate::profiles::all_fields;

const HEADS: usize = 4;
/// Size of the firmware's table.
const MAX_TOOLS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Home {
    /// The file lists no such filament, so the command is a mistake.
    #[default]
    Unlisted,
    /// Checked in place of this unused tool number below T4.
    Slot(u8),
    /// Shares a head with another filament.
    Shared,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ExtraTools {
    homes: [Home; MAX_TOOLS - HEADS],
    /// The file sets the table itself, one bit per tool.
    mapped: u32,
}

/// The last `; key = value` or `; key: value` line. Orca writes its settings after the moves, so
/// searching from the end finds them at once.
fn last_setting<'a>(gcode: &'a str, key: &str) -> Option<&'a str> {
    gcode.rmatch_indices(key).find_map(|(at, _)| {
        let before = gcode[..at].rsplit('\n').next()?;
        let value = gcode[at + key.len()..]
            .lines()
            .next()?
            .trim_start()
            .strip_prefix(['=', ':'])?;
        (before.trim() == ";").then(|| value.trim())
    })
}

/// `T4` on a line of its own, with or without words after it.
pub(crate) fn selected_tool(line: &str) -> Option<usize> {
    let rest = line.trim_start().strip_prefix(['T', 't'])?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let ends_well = rest[end..]
        .chars()
        .next()
        .is_none_or(|c| c.is_whitespace() || c == ';');
    rest[..end].parse().ok().filter(|_| ends_well)
}

/// `SET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=4 MAP_EXTRUDER=1`
pub(crate) fn table_entry(line: &str) -> Option<(usize, usize)> {
    let args = line
        .trim()
        .split(';')
        .next()?
        .strip_prefix("SET_PRINT_EXTRUDER_MAP")?;
    let value = |key: &str| {
        args.split_whitespace()
            .find_map(|w| w.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
    };
    Some((
        value("CONFIG_EXTRUDER")?,
        value("MAP_EXTRUDER").filter(|&head| head < HEADS)?,
    ))
}

impl ExtraTools {
    pub(crate) fn read(gcode: &str, head_of: &[usize; HEADS]) -> Self {
        let gcode = gcode.trim_start_matches('\u{feff}');
        let mut found = Self::default();
        let listed =
            last_setting(gcode, "filament_type").map_or(0, |list| all_fields(list).count());
        if listed <= HEADS {
            return found;
        }
        let mut busy = [false; MAX_TOOLS];
        let mut table = [None; MAX_TOOLS];
        for line in gcode.lines() {
            if let Some(used) = selected_tool(line).and_then(|tool| busy.get_mut(tool)) {
                *used = true;
            } else if let Some((tool, head)) = table_entry(line)
                && let Some(entry) = table.get_mut(tool)
            {
                *entry = Some(head);
            }
        }
        for (tool, grams) in last_setting(gcode, "filament used [g]")
            .into_iter()
            .flat_map(all_fields)
            .take(MAX_TOOLS)
            .enumerate()
        {
            busy[tool] |= grams.parse::<f64>().is_ok_and(|g| g > 0.0001);
        }
        for tool in HEADS..listed.min(MAX_TOOLS) {
            let slot = match table[tool] {
                Some(head) => {
                    found.mapped |= 1 << tool;
                    head_of
                        .iter()
                        .position(|&h| h == head)
                        .filter(|&slot| !busy[slot])
                }
                None => (0..HEADS).find(|&slot| !busy[slot]),
            };
            found.homes[tool - HEADS] = match slot.filter(|_| busy[tool]) {
                Some(slot) => {
                    busy[slot] = true;
                    Home::Slot(slot as u8)
                }
                None => Home::Shared,
            };
        }
        found
    }

    /// `None` for T0 to T3, which need no stand-in.
    pub(crate) fn home(&self, tool: usize) -> Option<Home> {
        Some(
            self.homes
                .get(tool.checked_sub(HEADS)?)
                .copied()
                .unwrap_or_default(),
        )
    }

    pub(crate) fn is_mapped(&self, tool: usize) -> bool {
        tool < MAX_TOOLS && self.mapped & (1 << tool) != 0
    }

    /// The filament checked in this slot, as the slicer numbers it.
    pub(crate) fn tool_in(&self, slot: usize) -> usize {
        let guest = self
            .homes
            .iter()
            .position(|&home| home == Home::Slot(slot as u8));
        guest.map_or(slot, |at| at + HEADS)
    }

    /// The first four values of a per-filament list, with each stand-in slot holding the value of
    /// the filament it stands in for.
    pub(crate) fn list<'a>(&self, value: &'a str) -> Vec<&'a str> {
        let all: Vec<_> = all_fields(value).collect();
        let mut out = all[..all.len().min(HEADS)].to_vec();
        for (slot, value) in out.iter_mut().enumerate() {
            if let Some(own) = all.get(self.tool_in(slot)) {
                *value = own;
            }
        }
        out
    }
}
