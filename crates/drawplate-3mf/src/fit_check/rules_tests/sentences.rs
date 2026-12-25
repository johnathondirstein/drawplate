#![forbid(unsafe_code)]

//! Lane C, test C14: what a maker reads.

use super::super::group::Place;
use super::super::report;
use super::super::types::*;
use super::super::words::{SCOPE, Say, finding_of};
use super::Bench;

/// One of every sentence. A new kind does not compile until it has one here.
fn every_say() -> Vec<Say<'static>> {
    let name = "4.2 mm cross-shaped socket";
    let mut all = Vec::new();
    for kind in [
        FitKind::Narrowed,
        FitKind::Closed,
        FitKind::Hairline,
        FitKind::Wall,
        FitKind::ShortBand,
        FitKind::Corner,
        FitKind::Shape,
        FitKind::Skin,
        FitKind::OpeningWall,
        FitKind::Colour,
        FitKind::SideOpen,
    ] {
        match kind {
            FitKind::Narrowed => all.extend([None, Some(-0.2)].map(|compensation| Say::Narrowed {
                name,
                drawn: 4.0,
                left: 3.6,
                z: [0.4, 3.0],
                compensation,
            })),
            FitKind::Closed => all.extend([
                Say::Shut {
                    name,
                    z: [0.4, 3.0],
                    lw: 0.62,
                },
                Say::Brim { name, area: 125.0 },
            ]),
            FitKind::Hairline => all.push(Say::Hairline {
                gap: 0.07,
                lw: 0.62,
            }),
            FitKind::Wall => {
                all.extend([None, Some(true), Some(false)].map(|arachne| Say::Wall {
                    name,
                    room: 0.76,
                    laid: 1.15,
                    places: 4,
                    z: [0.4, 4.0],
                    arachne,
                }));
                all.push(Say::WallLittle {
                    name,
                    room: 0.8,
                    laid: 0.94,
                });
            }
            FitKind::ShortBand => all.push(Say::ShortBand {
                name,
                high: 0.9,
                ratio: 1.45,
            }),
            FitKind::Corner => all.push(Say::Corner { name, ratio: 1.65 }),
            FitKind::Shape => all.extend([
                Say::Shape {
                    count: 9,
                    thick: 0.5,
                    high: 0.7,
                    lw: 0.62,
                },
                Say::BigShape {
                    count: 1,
                    size: [5.0, 3.0],
                    high: 4.0,
                },
            ]),
            FitKind::Skin => all.push(Say::Skin {
                thick: 0.12,
                long: 2.2,
                lw: 0.62,
            }),
            FitKind::OpeningWall => all.push(Say::OpeningWall {
                name,
                places: 4,
                thick: 0.12,
                lw: 0.62,
            }),
            FitKind::Colour => all.extend([Some(1), None].map(|got| Say::Colour {
                colour: got.and(Some("orange")),
                part: got.is_none().then_some(4.0),
                size: [2.0, 1.5],
                z: 12.3,
                want: 2,
                got,
                used: got.is_some(),
            })),
            FitKind::SideOpen => all.push(Say::BrimInGap { gap: 5.0 }),
        }
    }
    all
}

pub(super) fn sample_finding(code: FitCode, kind: FitKind) -> FitFinding {
    let say = every_say()
        .into_iter()
        .find(|s| s.kind() == (code, kind))
        .unwrap();
    finding_of(
        &say,
        Severity::Problem,
        &Place::default(),
        1.5,
        1.0,
        Unit::Ratio,
    )
}

#[test]
fn c14_every_kind_has_a_message_and_a_fix_in_plain_words() {
    let says = every_say();
    for code in [
        FitCode::OpeningTight,
        FitCode::ThinWallOverfilled,
        FitCode::DetailLost,
        FitCode::BrimInOpening,
    ] {
        assert!(says.iter().any(|s| s.kind().0 == code));
    }
    let mut texts: Vec<String> = SCOPE.map(str::to_owned).to_vec();
    for say in &says {
        let (message, fix) = (say.message(), say.fix());
        assert!(message.len() > 20 && message.ends_with('.'), "{message}");
        assert!(fix.len() > 20 && fix.ends_with('.'), "{fix}");
        texts.extend([message, fix]);
    }
    for text in &texts {
        let low = text.to_lowercase();
        for word in [
            "will not fit",
            "won't fit",
            "will fit",
            "guarantee",
            "cou\u{70}on",
            "error",
            "prototype",
            "bulge",
            "nan",
            "inf ",
            "\u{b7}",
            "\u{2022}",
            "  ",
        ] {
            assert!(!low.contains(word), "{word:?} in {text}");
        }
    }
}

#[test]
fn the_screen_shows_five_per_code_and_says_what_was_left_open() {
    let mut out = Out::default();
    for i in 0..7 {
        let mut finding = sample_finding(FitCode::ThinWallOverfilled, FitKind::Wall);
        finding.x_mm = f64::from(i);
        out.findings.push(Found {
            track: None,
            item: 0,
            finding,
        });
    }
    out.not_checked = (0..7)
        .map(|i| NotChecked::new(format!("Part {i}"), "it is torn.").at(3, [1.0, 2.0, 3.0]))
        .collect();
    out.skipped_small = vec![
        NotChecked::new("tapering tips", "x").at(8, [194.0, 167.0, 9.0]),
        NotChecked::new("painted specks", "x").at(1, [1.0, 1.0, 9.0]),
    ];
    let paths = Bench::new(3, 0.2).paths;
    let settings = Settings {
        flow_ratio: vec![0.95; 4],
        ..Settings::default()
    };
    let make = |out| report(&settings, &paths, FitMode::Model, Some(2), out);
    let text = make(out).text();
    assert_eq!(text.matches("The wall beside").count(), 5, "{text}");
    assert_eq!(text.matches("and 2 more, see --json").count(), 2, "{text}");
    assert!(text.contains(
        "with the flow setting (0.95) taken out. Nothing was measured on a printed part."
    ));
    assert!(text.contains(
        "Left out as too small: 8 tapering tips (largest near x 194, y 167) and 1 painted speck."
    ));
    assert!(SCOPE.iter().all(|s| text.contains(s)));

    let clean = make(Out::default()).text();
    assert!(
        clean.contains("No problem found in what was checked."),
        "{clean}"
    );
    assert!(!clean.contains("taken out"));
    let raft = NotChecked::new("Everything on this plate", "it stands on a raft.");
    let refused = Out {
        not_checked: vec![raft],
        ..Out::default()
    };
    let refused = make(refused).text();
    assert!(refused.contains("Nothing was checked.") && !refused.contains("No problem found"));
}
