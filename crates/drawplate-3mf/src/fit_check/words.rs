#![forbid(unsafe_code)]

//! Lane C. Every sentence a maker reads.
//!
//! The rules pick a [`Say`] and fill in numbers. Nothing here may promise that a part fits, or
//! give a size that nobody measured.

use super::group::Place;
use super::types::{
    FitCheckVerdict, FitCode, FitFinding, FitKind, FitMode, FitReport, NotChecked, Severity, Unit,
};
use std::fmt::Write;

/// What this method never looks at, on any file.
pub(crate) const SCOPE: [&str; 4] = [
    "Real size after printing: shrinkage, squash and strings are not known from a file.",
    "The first layer, except for brim and painted colors.",
    "Raised details under 0.3 mm tall, steps lower than one layer, tips that taper to nothing, and extra plastic or narrowing over less than 0.5 mm or three layers of height.",
    "Walls thicker than two lines, thin walls with no opening beside them, side-open gaps wider than 12 mm, and openings wider than 60 mm. Corners are only checked beside openings up to 12 mm.",
];

/// Findings or notes of one sort that fit on a screen.
const SHOWN: usize = 5;

/// Names of the things that are counted as too small: more than one, exactly one.
pub(crate) const TIPS: &str = "tapering tips";
pub(crate) const LAST_STEPS: &str = "last steps of a shape";
pub(crate) const SHORT_GAPS: &str = "short gaps in thin edges";
pub(crate) const SPECKS: &str = "painted specks";
pub(crate) const CRUMBS: &str = "ragged paint edges";
const ONE: [(&str, &str); 5] = [
    (TIPS, "tapering tip"),
    (LAST_STEPS, "last step of a shape"),
    (SHORT_GAPS, "short gap in a thin edge"),
    (SPECKS, "painted speck"),
    (CRUMBS, "ragged paint edge"),
];

/// What a finding tells, with its numbers. Heights are `[from, to]` above the bed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Say<'a> {
    Narrowed {
        name: &'a str,
        drawn: f64,
        left: f64,
        z: [f64; 2],
        /// The hole compensation, when it explains what was lost.
        compensation: Option<f64>,
    },
    /// An opening filled completely.
    Shut {
        name: &'a str,
        z: [f64; 2],
        lw: f64,
    },
    Hairline {
        gap: f64,
        lw: f64,
    },
    Wall {
        name: &'a str,
        room: f64,
        laid: f64,
        places: usize,
        z: [f64; 2],
        arachne: Option<bool>,
    },
    WallLittle {
        name: &'a str,
        room: f64,
        laid: f64,
    },
    ShortBand {
        name: &'a str,
        high: f64,
        ratio: f64,
    },
    Corner {
        name: &'a str,
        ratio: f64,
    },
    /// Too thin for a line.
    Shape {
        count: usize,
        thick: f64,
        high: f64,
        lw: f64,
    },
    /// Thick enough for a line and still without one.
    BigShape {
        count: usize,
        size: [f64; 2],
        high: f64,
    },
    Skin {
        thick: f64,
        long: f64,
        lw: f64,
    },
    OpeningWall {
        name: &'a str,
        places: usize,
        thick: f64,
        lw: f64,
    },
    Colour {
        colour: Option<&'a str>,
        /// mm2, when only a part of the painted area is lost.
        part: Option<f64>,
        size: [f64; 2],
        z: f64,
        want: u8,
        got: Option<u8>,
        /// The wanted head prints something on this plate.
        used: bool,
    },
    Brim {
        name: &'a str,
        area: f64,
    },
    BrimInGap {
        gap: f64,
    },
}

const TEST_FIT: &str = "Print a test fit before the full part.";
const PEEL: &str =
    "Peel all of it out before you fit anything, or turn the brim off for this part.";

impl Say<'_> {
    pub fn kind(&self) -> (FitCode, FitKind) {
        use {FitCode::*, FitKind as K};
        match self {
            Say::Narrowed { .. } => (OpeningTight, K::Narrowed),
            Say::Shut { .. } => (OpeningTight, K::Closed),
            Say::Hairline { .. } => (OpeningTight, K::Hairline),
            Say::Wall { .. } | Say::WallLittle { .. } => (ThinWallOverfilled, K::Wall),
            Say::ShortBand { .. } => (ThinWallOverfilled, K::ShortBand),
            Say::Corner { .. } => (ThinWallOverfilled, K::Corner),
            Say::Shape { .. } | Say::BigShape { .. } => (DetailLost, K::Shape),
            Say::Skin { .. } => (DetailLost, K::Skin),
            Say::OpeningWall { .. } => (DetailLost, K::OpeningWall),
            Say::Colour { .. } => (DetailLost, K::Colour),
            Say::Brim { .. } => (BrimInOpening, K::Closed),
            Say::BrimInGap { .. } => (BrimInOpening, K::SideOpen),
        }
    }

    pub fn message(&self) -> String {
        let up = |z: &[f64; 2]| format!("from {:.1} to {:.1} mm up", z[0], z[1]);
        let places = |n: usize| match n {
            0 | 1 => String::new(),
            n => format!(" in {n} places"),
        };
        match self {
            Say::Narrowed {
                name,
                drawn,
                left,
                z,
                ..
            } => format!(
                "The {name} is drawn {drawn:.2} mm wide, but the paths leave {left:.2} mm, {}. What goes in there may not fit.",
                up(z)
            ),
            Say::Shut { name, z, .. } => {
                format!("The paths fill the {name} completely, {}.", up(z))
            }
            Say::Hairline { gap, .. } => {
                format!("A {gap:.2} mm gap here is closed, so its two sides will be joined.")
            }
            Say::Wall {
                name,
                room,
                laid,
                places: n,
                z,
                ..
            } => {
                let places = match places(*n) {
                    p if p.is_empty() => p,
                    p => format!(",{p}"),
                };
                format!(
                    "The wall beside the {name} has room for {room:.2} mm of plastic, but the paths lay {laid:.2} mm there{places}, {}. The extra can push into the opening.",
                    up(z)
                )
            }
            Say::WallLittle { name, room, laid } => format!(
                "The wall beside the {name} gets a little more plastic than it has room for ({room:.2} mm of room, {laid:.2} mm laid)."
            ),
            Say::ShortBand { name, high, ratio } => format!(
                "For {high:.1} mm of height, the wall beside the {name} gets {ratio:.2} times the plastic it has room for."
            ),
            Say::Corner { name, ratio } => format!(
                "Plastic piles up in the corners around the {name}, up to {ratio:.2} times the room there."
            ),
            Say::Shape {
                count, thick, high, ..
            } => {
                let (what, is) = counted(*count);
                format!(
                    "{what} about {thick:.2} mm thick and {high:.1} mm tall {is} in the model but {} no paths.",
                    has(*count)
                )
            }
            Say::BigShape { count, size, high } => {
                let (what, is) = counted(*count);
                format!(
                    "{what} about {:.1} by {:.1} mm and {high:.1} mm tall {is} in the model but {} no paths.",
                    size[0],
                    size[1],
                    has(*count)
                )
            }
            Say::Skin { thick, long, .. } => format!(
                "A thin wall here, {thick:.2} mm thick and {long:.1} mm long, has no paths, so there will be a gap."
            ),
            Say::OpeningWall {
                name, places: n, ..
            } => format!(
                "The wall beside the {name} has no paths{}, so the opening will have a gap in its side.",
                match n {
                    0 | 1 => " in one place".to_owned(),
                    n => places(*n),
                }
            ),
            Say::Colour {
                colour,
                part,
                size,
                z,
                want,
                got,
                used,
            } => {
                let colour = colour.map_or(String::new(), |c| format!("{c} "));
                let mut out = match part {
                    Some(area) => format!(
                        "About {area:.1} mm2 of a {colour}area, {z:.1} mm up, should be printed by head {want},"
                    ),
                    None => {
                        let thing = if size[0] > 10.0 { "area" } else { "detail" };
                        format!(
                            "The {colour}{thing} about {:.1} by {:.1} mm, {z:.1} mm up, should be printed by head {want},",
                            size[0], size[1]
                        )
                    }
                };
                match got {
                    Some(got) => write!(out, " but head {got} prints it."),
                    None => write!(out, " but nothing prints it."),
                }
                .ok();
                if !used {
                    write!(out, " Head {want} prints nothing on this plate.").ok();
                }
                out
            }
            Say::Brim { name, area } => format!(
                "Brim is laid inside the {name} on the first layer, {} mm2 of it.",
                rounded(*area)
            ),
            Say::BrimInGap { gap } => format!(
                "Brim is laid in the {} on the first layer.",
                super::group::gap_name(*gap)
            ),
        }
    }

    pub fn fix(&self) -> String {
        // A piece as thick as a line is not missing because it is thin.
        const LOOK: &str = "Look at this height in the sliced preview. If it is missing there too, slice the model again.";
        let too_thin = |many: bool, thick: f64, lw: f64| {
            if thick > lw {
                return LOOK.to_owned();
            }
            let (they, them) = if many {
                ("They are", "them")
            } else {
                ("It is", "it")
            };
            format!(
                "{they} too thin for a {lw:.2} mm line. Make {them} thicker, or use a smaller nozzle."
            )
        };
        match self {
            Say::Narrowed {
                compensation: Some(set),
                ..
            } => format!(
                "X-Y hole compensation is {set:.2} mm in this file. If you did not mean that, set it to 0."
            ),
            Say::Narrowed { drawn, left, .. } => format!(
                "Make the opening {:.2} mm wider, or print a test fit first.",
                drawn - left
            ),
            Say::Shut { lw, .. } => format!("Make it wider than one line ({lw:.2} mm)."),
            Say::Hairline { lw, .. } => {
                format!("If they should stay apart, make the gap at least {lw:.2} mm.")
            }
            Say::Wall {
                arachne: Some(false),
                ..
            } => "Try the Arachne wall generator, slice again and run this check again. It helps thin walls but can move the extra into corners, so print a test fit first.".to_owned(),
            Say::Wall { .. } => {
                "Make the wall thicker or use a thinner line, then print a test fit.".to_owned()
            }
            Say::WallLittle { .. } | Say::ShortBand { .. } => TEST_FIT.to_owned(),
            Say::Corner { .. } => {
                "Print a test fit first. If it is too tight, make the opening a little wider."
                    .to_owned()
            }
            Say::Shape {
                count, thick, lw, ..
            } => too_thin(*count > 1, *thick, *lw),
            Say::BigShape { .. } => LOOK.to_owned(),
            Say::Skin { thick, lw, .. } | Say::OpeningWall { thick, lw, .. } => {
                too_thin(false, *thick, *lw)
            }
            Say::Colour { .. } => {
                "Check the head for this color in Orca, or make the detail wider than one line."
                    .to_owned()
            }
            Say::Brim { .. } | Say::BrimInGap { .. } => PEEL.to_owned(),
        }
    }
}

fn counted(count: usize) -> (String, &'static str) {
    if count > 1 {
        (format!("{count} raised details"), "are")
    } else {
        ("A raised detail".to_owned(), "is")
    }
}

fn has(count: usize) -> &'static str {
    if count > 1 { "have" } else { "has" }
}

/// Whole numbers, but never a zero for something that is there.
fn rounded(x: f64) -> String {
    if x < 9.95 {
        format!("{x:.1}")
    } else {
        format!("{x:.0}")
    }
}

pub(crate) fn finding_of(
    say: &Say<'_>,
    severity: Severity,
    place: &Place,
    measured: f64,
    limit: f64,
    unit: Unit,
) -> FitFinding {
    let (code, kind) = say.kind();
    FitFinding {
        code,
        kind,
        severity,
        x_mm: place.at[0],
        y_mm: place.at[1],
        z_from_mm: place.z[0],
        z_to_mm: place.z[1],
        head: (1..=4).contains(&place.head).then_some(place.head),
        measured,
        limit,
        unit,
        places: place.places,
        opening: place.opening.clone(),
        message: say.message(),
        fix: say.fix(),
    }
}

/// The plain name nearest to a `#RRGGBB` color, or nothing when it cannot be read.
pub(crate) fn colour_name(code: &str) -> Option<&'static str> {
    const NAMES: [(&str, [i32; 3]); 13] = [
        ("black", [0, 0, 0]),
        ("white", [255, 255, 255]),
        ("grey", [128, 128, 128]),
        ("dark grey", [90, 90, 96]),
        ("red", [210, 30, 30]),
        ("orange", [250, 125, 25]),
        ("yellow", [245, 215, 30]),
        ("green", [30, 160, 60]),
        ("blue", [30, 80, 210]),
        ("light blue", [110, 180, 235]),
        ("purple", [130, 50, 170]),
        ("pink", [245, 130, 180]),
        ("brown", [120, 70, 35]),
    ];
    let hex = code.trim().strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |k: usize| i32::from_str_radix(&hex[2 * k..2 * k + 2], 16).ok();
    let rgb = [part(0)?, part(1)?, part(2)?];
    NAMES
        .iter()
        .min_by_key(|(_, c)| (0..3).map(|k| (c[k] - rgb[k]).pow(2)).sum::<i32>())
        .map(|(name, _)| *name)
}

impl FitReport {
    /// The report as a maker reads it on screen: at most five findings per code, then what was
    /// not checked, what was too small and what this check never covers.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write_text(&mut out).ok();
        out
    }

    fn write_text(&self, out: &mut String) -> std::fmt::Result {
        if let Some(plate) = self.plate {
            write!(out, "Plate {plate}: ")?;
        }
        writeln!(out, "{}", self.headline())?;
        if self.mode == FitMode::PathsOnly && !self.nothing_checked() {
            writeln!(
                out,
                "This file has no model in it, so only its paths were checked."
            )?;
        }

        let mut codes: Vec<FitCode> = Vec::new();
        for f in &self.findings {
            if !codes.contains(&f.code) {
                codes.push(f.code);
            }
        }
        for code in codes {
            let all = self.findings.iter().filter(|f| f.code == code);
            for f in all.clone().take(SHOWN) {
                let word = match f.severity {
                    Severity::Problem => "PROBLEM",
                    Severity::Caution => "CAUTION",
                };
                writeln!(out, "\n  [{word}] {}", f.message)?;
                writeln!(out, "    {}", f.fix)?;
                writeln!(
                    out,
                    "    Where: x {:.1}, y {:.1}, {:.1} mm up",
                    f.x_mm, f.y_mm, f.z_from_mm
                )?;
            }
            and_more(out, all.count())?;
        }
        if self
            .findings
            .iter()
            .any(|f| matches!(f.code, FitCode::OpeningTight | FitCode::ThinWallOverfilled))
        {
            writeln!(
                out,
                "\nThese numbers are what the file commands, with the flow setting{} taken out. Nothing was measured on a printed part.",
                self.flow_text()
            )?;
        }

        if !self.not_checked.is_empty() {
            writeln!(out, "\nNot checked:")?;
            for n in self.not_checked.iter().take(SHOWN) {
                writeln!(out, "  {}: {}{}", n.what, n.why, whereabouts(n))?;
            }
            and_more(out, self.not_checked.len())?;
        }
        if !self.skipped_small.is_empty() {
            let parts: Vec<String> = self.skipped_small.iter().map(small).collect();
            writeln!(out, "\nLeft out as too small: {}.", listed(&parts))?;
        }
        writeln!(out, "\nThis check never covers:")?;
        for line in &self.scope {
            writeln!(out, "  {line}")?;
        }
        Ok(())
    }

    /// The whole plate was refused.
    fn nothing_checked(&self) -> bool {
        self.findings.is_empty()
            && self
                .not_checked
                .iter()
                .any(|n| n.what == "Everything on this plate")
    }

    fn headline(&self) -> String {
        if self.nothing_checked() {
            return "Nothing was checked.".to_owned();
        }
        let count = |severity, one: &str| {
            let n = self
                .findings
                .iter()
                .filter(|f| f.severity == severity)
                .count();
            match n {
                0 => None,
                1 => Some(format!("1 {one}")),
                n => Some(format!("{n} {one}s")),
            }
        };
        let found: Vec<String> = [
            count(Severity::Problem, "problem"),
            count(Severity::Caution, "caution"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut out = if found.is_empty() {
            "No problem found in what was checked.".to_owned()
        } else {
            format!("{} found.", listed(&found))
        };
        if self.verdict == FitCheckVerdict::Caution {
            out.push_str(" No problem found in what was checked.");
        }
        if !self.not_checked.is_empty() {
            out.push_str(" Some things were not checked.");
        }
        out
    }

    fn flow_text(&self) -> String {
        let low = self.flow_ratio.iter().copied().fold(f64::MAX, f64::min);
        let high = self.flow_ratio.iter().copied().fold(f64::MIN, f64::max);
        if self.flow_ratio.is_empty() {
            String::new()
        } else if low == high {
            format!(" ({low})")
        } else {
            format!(" ({low} to {high})")
        }
    }
}

fn and_more(out: &mut String, count: usize) -> std::fmt::Result {
    if count > SHOWN {
        writeln!(out, "  and {} more, see --json", count - SHOWN)?;
    }
    Ok(())
}

fn whereabouts(n: &NotChecked) -> String {
    let (Some(x), Some(y), Some(z)) = (n.x_mm, n.y_mm, n.z_mm) else {
        return String::new();
    };
    if n.count > 1 {
        format!(
            " ({} spots, one of them near x {x:.0}, y {y:.0}, {z:.1} mm up)",
            n.count
        )
    } else {
        format!(" (near x {x:.0}, y {y:.0}, {z:.1} mm up)")
    }
}

fn small(n: &NotChecked) -> String {
    let what = match ONE.iter().find(|(many, _)| n.count == 1 && *many == n.what) {
        Some((_, one)) => one,
        None => n.what.as_str(),
    };
    match (n.count, n.x_mm, n.y_mm) {
        (2.., Some(x), Some(y)) => {
            format!("{} {what} (largest near x {x:.0}, y {y:.0})", n.count)
        }
        (count, ..) => format!("{count} {what}"),
    }
}

/// "a", "a and b", "a, b and c".
fn listed(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}
