//! What a file says about its prime tower, and when that is enough to block a print. A crossing
//! needs two labelled paths at one height. Doubtful labels end in INCOMPLETE, never in a guess.
use super::super::*;

const CODE: &str = "PRIME_TOWER_CROSSES_PART";
const HEAD: &str = "M83\nG28\nT0\nM109 S215\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 Z0.2 F600\n";
/// A tower line along Y60 and a wall along X60. They meet at X60 Y60.
const TOWER: &str = "G1 X50 Y60 F6000\n;TYPE:Prime tower\nG1 X70 E0.7 F1200\n";
const WALL: &str = "G1 X60 Y50 F6000\n;TYPE:Outer wall\nG1 Y70 E0.7 F1200\n";
/// A wall far from everything else.
const AWAY: &str = "G1 X150 Y150 F6000\n;TYPE:Outer wall\nG1 X170 E0.7 F1200\n";
const TO_HEAD_2: &str = "G1 Z1 F600\nT1\nM109 S215\nG1 Z0.2 F600\n";

fn report(body: &str) -> U1GcodeVerifyReport {
    verify_u1_gcode(&format!("{HEAD}{body}"), &U1GcodeVerifyPolicy::default())
}

fn crossings(r: &U1GcodeVerifyReport) -> usize {
    r.violation_counts_by_code.get(CODE).copied().unwrap_or(0)
}

/// Check every case before failing, so one run shows all that is wrong.
#[track_caller]
fn expect(verdict: &str, count: usize, cases: impl IntoIterator<Item = String>) {
    let wrong: Vec<String> = cases
        .into_iter()
        .filter_map(|body| {
            let r = report(&body);
            let only_this = r.total_violation_count == crossings(&r);
            ((r.verdict.as_str(), crossings(&r)) != (verdict, count) || !only_this)
                .then(|| format!("{} {:?}\n{body}", r.verdict, r.violation_counts_by_code))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "wanted {verdict} with {count}:\n{}",
        wrong.join("\n---\n")
    );
}

#[test]
fn layer_comments_never_hide_a_crossing_at_one_height() {
    expect(
        "FAIL",
        1,
        [
            ";LAYER_CHANGE\n",
            "; CHANGE_LAYER\n",
            ";LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n",
            ";LAYER_CHANGE\n;LAYER_CHANGE\n;LAYER_CHANGE\n",
            // The nozzle rises and comes back without printing.
            "G1 Z3 F600\n;LAYER_CHANGE\n;Z:0.2\nG1 Z0.2 F600\n",
        ]
        .into_iter()
        .flat_map(|split| {
            [
                format!("{TOWER}{split}{WALL}"),
                format!("{WALL}{split}{TOWER}"),
            ]
        }),
    );
    // Other paths at the same height may come in between.
    expect(
        "FAIL",
        1,
        [format!("{TOWER};LAYER_CHANGE\n{AWAY};LAYER_CHANGE\n{WALL}")],
    );
    // An arc, and a second head.
    expect("FAIL", 1, [
        "G1 X50 Y60 F6000\n;TYPE:Prime tower\nG2 X70 Y60 I10 J0 E1.1 F1200\n;LAYER_CHANGE\nG1 X60 Y65 F6000\n;TYPE:Outer wall\nG1 Y75 E0.35 F1200\n".into(),
        format!("{TOWER};LAYER_CHANGE\n{TO_HEAD_2}{WALL}"),
    ]);
    // The finding names the layer of the later path, in the report and in the preview.
    let gcode = format!("{HEAD}{TOWER};LAYER_CHANGE\n{WALL};LAYER_CHANGE\nG1 Z0.4 F600\n{AWAY}");
    let meta = verify_and_extract_toolpath(&gcode, &U1GcodeVerifyPolicy::default()).meta;
    assert!(
        meta.report.violations[0]
            .detail
            .contains("Z0.20 on layer 2."),
        "{:?}",
        meta.report.violations
    );
    let marks: Vec<_> = meta
        .markers
        .iter()
        .map(|m| (m.code.as_str(), m.line, m.layer, m.x_mm, m.y_mm))
        .collect();
    assert_eq!(marks, [(CODE, 15, 2, 60.0, 60.0)]);
}

#[test]
fn paths_at_different_heights_never_cross() {
    let next = |z: &str| format!(";LAYER_CHANGE\nG1 Z{z} F600\n");
    expect("PASS", 0, [
        format!("{TOWER}{}{WALL}", next("0.4")),
        // Very thin layers.
        format!("{TOWER}{}{WALL}", next("0.24")),
        // A layer that finishes at the old height before it rises.
        format!("{TOWER};LAYER_CHANGE\n{AWAY}G1 Z0.4 F600\n{WALL}"),
        // The marker comes first and the nozzle rises later.
        format!("{TOWER};LAYER_CHANGE\n;TYPE:Outer wall\nG1 Z0.4 F600\n{WALL}"),
        // A ramp that starts on the finished layer only touches its height.
        format!("{TOWER};LAYER_CHANGE\nG1 X60 Y60 F6000\n;TYPE:Outer wall\nG1 Y70 Z0.4 E0.35 F1200\n"),
        // The tower of each layer crosses only the wall of the layer above it.
        (1..40).map(|n| {
            let (z, y) = (0.2 + 0.2 * f64::from(n), if n % 2 == 0 { 0 } else { 60 });
            format!("{}G1 X50 Y{} F6000\n;TYPE:Prime tower\nG1 X70 E0.7 F1200\nG1 X60 Y{} F6000\n;TYPE:Outer wall\nG1 Y{} E0.7 F1200\n",
                next(&format!("{z:.1}")), 60 + y, 110 - y, 130 - y)
        }).collect(),
    ]);
}

/// Coming back down to print through something taller is caught by the older height check.
#[test]
fn returning_below_a_taller_tower_still_fails() {
    let up =
        format!("{TOWER};LAYER_CHANGE\nG1 Z0.4 F600\n{TOWER};LAYER_CHANGE\nG1 Z0.6 F600\n{TOWER}");
    let r = report(&format!(
        "{up}G1 X60 Y50 F6000\n;LAYER_CHANGE\nG1 Z0.2 F600\n{WALL}"
    ));
    assert_eq!(r.verdict, "FAIL");
    assert!(
        r.violation_counts_by_code
            .contains_key("NON_MONOTONIC_Z_DESCENT"),
        "{:?}",
        r.violation_counts_by_code
    );
}

/// The paths of a finished height are gone, so a return beside the tower cannot be cleared.
#[test]
fn returning_to_a_finished_height_beside_the_tower_is_incomplete() {
    let up = |body: &str| format!(";LAYER_CHANGE\nG1 Z0.4 F600\n{body};LAYER_CHANGE\n");
    let back = |body: &str| {
        format!(
            "G1 {} F6000\nG1 Z0.2 F600\n{body}",
            body[3..].split(" F6000").next().unwrap()
        )
    };
    // A wall comes back to the tower, and a tower comes back to a wall inside its area.
    let corner = "G1 X50 Y40 F6000\n;TYPE:Prime tower\nG1 X51 E0.04 F1200\nG1 X50 Y80 F6000\nG1 X51 E0.04 F1200\nG1 X70 Y80 F6000\nG1 X71 E0.04 F1200\n";
    expect(
        "INCOMPLETE",
        0,
        [
            format!("{TOWER}{}{}", up(AWAY), back(WALL)),
            format!("{corner}{WALL}{}{}", up(AWAY), back(TOWER)),
            // The tower only reaches the wall after the wall has finished.
            format!("{WALL}{}{}", up(&TOWER.replace("Y60", "Y160")), back(TOWER)),
            format!("{WALL}{}{}", up(AWAY), back(TOWER)),
        ],
    );
    expect(
        "PASS",
        0,
        [
            // A second part away from the tower, and a tower that catches up beside a taller part.
            format!("{TOWER}{}{}", up(AWAY), back(&AWAY.replace("Y150", "Y170"))),
            format!(
                "{TOWER}{AWAY};LAYER_CHANGE\nG1 Z0.4 F600\n{};LAYER_CHANGE\nG1 Z0.6 F600\n{}{}",
                AWAY.replace("X170", "X171"),
                AWAY.replace("X170", "X172"),
                back(TOWER).replace("Z0.2", "Z0.4")
            ),
        ],
    );
}

/// Without layer comments, only the printed heights separate the layers.
#[test]
fn files_without_layer_comments_follow_the_printed_height() {
    let bare = |body: &str| {
        let gcode = format!("{HEAD}{body}").replace(";LAYER_CHANGE\n", "");
        let r = verify_u1_gcode(&gcode, &U1GcodeVerifyPolicy::default());
        (r.verdict.clone(), crossings(&r), r.layer_count)
    };
    let rise = "G1 Z0.4 F600\n";
    let slope = "G1 X60 Y50 Z0.1 F6000\n;TYPE:Outer wall\nG1 Y70 Z0.3 E0.7 F1200\n";
    for (body, verdict, count) in [
        (format!("{TOWER}{WALL}"), "FAIL", 1),
        (format!("{TOWER}{WALL}{rise}{WALL}{TOWER}"), "FAIL", 2),
        (format!("{TOWER}{rise}{WALL}"), "PASS", 0),
        // A sloped wall passes the tower at its own height, or below it.
        (format!("{TOWER}{slope}"), "FAIL", 1),
        (
            format!("{TOWER}{}", slope.replace("Z0.3", "Z0.15")),
            "PASS",
            0,
        ),
    ] {
        assert_eq!(bare(&body), (verdict.to_owned(), count, 0), "{body}");
    }
}

#[test]
fn a_label_written_before_the_tool_change_belongs_to_the_new_head() {
    let wall = |label: &str, change: &str| {
        format!("{TOWER}{label}{change}G1 X60 Y50 F6000\nG1 Y70 E0.7 F1200\n")
    };
    let picked = "G1 Z1 F600\nACTIVATE_EXTRUDER EXTRUDER=extruder1\nM109 S215\nG1 Z0.2 F600\n";
    let twice = "G1 Z1 F600\nT2\nT1\nM109 S215\nG1 Z0.2 F600\n";
    expect(
        "FAIL",
        1,
        [
            wall(";TYPE:Inner wall\n", TO_HEAD_2),
            wall("; FEATURE: Support interface\n", TO_HEAD_2),
            wall(";TYPE:Inner wall\n", picked),
            wall(";TYPE:Inner wall\n", twice),
            wall(";TYPE:Inner wall\n", &format!(";LAYER_CHANGE\n{TO_HEAD_2}")),
            // The tower can be the part that changes heads.
            format!("{WALL};TYPE:Prime tower\n{TO_HEAD_2}G1 X50 Y60 F6000\nG1 X70 E0.7 F1200\n"),
        ],
    );
    // The new head's volume is still not called model material until the slicer names it.
    let r = report(&wall(";TYPE:Inner wall\n", TO_HEAD_2));
    assert_eq!(r.feature_extrusion.unwrap().heads[1].model_mm3, 0.0);
}

/// The old head already printed under this label, so it may not describe the new head.
#[test]
fn a_used_label_after_a_tool_change_is_doubtful() {
    let after =
        |tail: &str| format!("{TOWER}{AWAY}{TO_HEAD_2}G1 X60 Y50 F6000\nG1 Y70 E0.7 F1200\n{tail}");
    expect(
        "INCOMPLETE",
        0,
        [after(""), after(&AWAY.replace("Y150", "Y160"))],
    );
    // The next label shows it was a purge. A path clear of the tower raises no doubt either.
    expect(
        "PASS",
        0,
        [
            after(";TYPE:Custom\n"),
            after(";TYPE:Skirt\n"),
            after(";TYPE:Prime tower\n"),
            format!("{TOWER}{AWAY}{TO_HEAD_2}G1 X80 Y50 F6000\nG1 Y70 E0.7 F1200\n"),
        ],
    );
}

#[test]
fn a_tower_block_replaces_the_label_before_it() {
    let block = |stale: &str, inside: &str| {
        format!(
            "{WALL}{stale}G1 X50 Y60 F6000\n; WIPE_TOWER_START\n{inside}G1 X70 E0.7 F1200\n; WIPE_TOWER_END\n"
        )
    };
    expect(
        "FAIL",
        1,
        [
            "",
            ";TYPE:Overhang wall\n",
            ";TYPE:Support\n",
            ";TYPE:Skirt\n",
            ";TYPE:Custom\n",
            ";TYPE:Novel path\n",
        ]
        .map(|stale| block(stale, "")),
    );
    expect(
        "FAIL",
        1,
        [
            // Tower brims and purges inside the block belong to the tower.
            block("", ";TYPE:Brim\n"),
            block("", ";TYPE:Custom\n"),
            block("", ";TYPE:Prime tower\n"),
            block("", ";LAYER_CHANGED\n"),
            block("", "").replace("WIPE_TOWER", "PRIME_TOWER"),
            block("", "").replace("; WIPE", ";wipe"),
        ],
    );
    // The tower's filament is not counted as part, support or brim.
    for (stale, inside) in [
        ("", ""),
        (";TYPE:Support interface\n", ""),
        (";TYPE:Brim\n", ""),
        ("", ";TYPE:Brim\n"),
    ] {
        let h = report(&block(stale, inside))
            .feature_extrusion
            .unwrap()
            .heads[0]
            .clone();
        assert_eq!(
            (h.prime_tower_mm3, h.support_interface_mm3, h.other_mm3),
            (h.model_mm3, 0.0, 0.0),
            "{stale}{inside}"
        );
    }
}

/// SET_GCODE_OFFSET can also print. It must credit the tower inside a block.
#[test]
fn offset_moves_inside_a_block_are_tower_material() {
    let r = report(&format!(
        "{WALL}G1 X40 Y80 F6000\n; WIPE_TOWER_START\nSET_GCODE_OFFSET Y=5 E=0.2 MOVE=1 MOVE_SPEED=10\n; WIPE_TOWER_END\n"
    ));
    let h = &r.feature_extrusion.as_ref().unwrap().heads[0];
    assert!(
        (h.prime_tower_mm3 - 0.481).abs() < 0.001 && (h.model_mm3 - 1.684).abs() < 0.001,
        "{h:?}"
    );
    assert!(
        (r.heads[0].moving_deposited_mm3 - 1.684).abs() < 0.001,
        "{:?}",
        r.heads[0]
    );
}

#[test]
fn conflicting_or_unfinished_tower_blocks_are_incomplete_not_a_pass() {
    let start = "G1 X50 Y40 F6000\n;TYPE:Prime tower\n; WIPE_TOWER_START\nG1 X70 E0.7 F1200\n";
    expect(
        "INCOMPLETE",
        0,
        [
            // A part or support label inside the block, with and without an end marker.
            format!("{start}{WALL}; WIPE_TOWER_END\n"),
            format!("{start}{WALL}"),
            format!(
                "{start}{}; WIPE_TOWER_END\n",
                WALL.replace("Outer wall", "Support")
            ),
            format!(
                "{start}{}; WIPE_TOWER_END\n",
                WALL.replace("Outer wall", "Novel path")
            ),
            // A block cannot run on into the next layer.
            format!(
                "{start};LAYER_CHANGE\nG1 Z0.4 F600\nG1 X60 Y50 F6000\nG1 Y70 E0.7 F1200\n; WIPE_TOWER_END\n"
            ),
            // The file stops inside the block.
            format!("{WALL}{start}"),
        ],
    );
    // A label that nothing was printed under does no harm.
    expect(
        "PASS",
        0,
        [format!("{start};TYPE:Outer wall\n; WIPE_TOWER_END\n{AWAY}")],
    );
    // One broken block does not hide a crossing elsewhere.
    let r = report(&format!("{TOWER}{WALL}{start}{AWAY}"));
    assert_eq!(
        (r.verdict.as_str(), crossings(&r), r.incomplete_coverage),
        ("FAIL", 1, true)
    );
}

#[test]
fn only_exact_tower_names_count_as_a_tower() {
    let named = |label: &str| format!("G1 X50 Y60 F6000\n;TYPE:{label}\nG1 X70 E0.7 F1200\n{WALL}");
    expect(
        "FAIL",
        1,
        [
            "Prime tower",
            "PRIME-TOWER",
            "prime_tower",
            "Wipe tower",
            " Prime Tower ",
            "Prime tower ; first",
        ]
        .map(named),
    );
    expect(
        "PASS",
        0,
        [
            "Prime towerhouse",
            "Prime tower legend only",
            "Prime tower wall",
            "My wipe tower",
            "Not a prime tower",
        ]
        .map(named),
    );
    // An unknown name is never quietly counted as part material or as a tower.
    for label in ["Prime tower wall", "Wipe tower fill", "Support surface"] {
        let r = report(&named(label));
        let f = r.feature_extrusion.unwrap();
        assert_eq!(
            (f.heads[0].prime_tower_mm3, f.heads[0].other_mm3),
            (0.0, f.heads[0].model_mm3),
            "{label}"
        );
    }
    let block = |start: &str, end: &str| {
        format!("G1 X50 Y60 F6000\n; {start}\nG1 X70 E0.7 F1200\n; {end}\n{WALL}")
    };
    expect(
        "FAIL",
        1,
        [
            block("WIPE_TOWER_START", "WIPE_TOWER_END"),
            block("PRIME_TOWER_START 1", "PRIME_TOWER_END 1"),
        ],
    );
    expect(
        "PASS",
        0,
        [
            block("WIPE_TOWER_STARTUP", "WIPE_TOWER_END"),
            block("WIPE_TOWER_START=1", "WIPE_TOWER_END"),
            block("PRIME_TOWER_START : 1", "PRIME_TOWER_END"),
        ],
    );
    // A longer word does not end the block either.
    expect(
        "INCOMPLETE",
        0,
        [block("WIPE_TOWER_START", "WIPE_TOWER_ENDING")],
    );
}

/// The higher flow limit for ramming applies only inside a real tower.
#[test]
fn a_tower_like_label_never_unlocks_the_ramming_limit() {
    let ram = |label: &str| {
        report(&format!("G1 X50 Y60 F6000\n;TYPE:{label}\n; CP TOOLCHANGE UNLOAD\nG1 X55 E1 F2400\n; CP TOOLCHANGE WIPE\n"))
        .violation_counts_by_code.contains_key("VOLUMETRIC_OVERFLOW")
    };
    assert!(!ram("Prime tower"));
    assert!(ram("Prime towerhouse") && ram("Prime tower legend only"));
}

#[test]
fn overlap_adds_up_across_short_joined_moves() {
    let along = |moves: &str| format!("{TOWER}G1 X55 Y60 F6000\n;TYPE:Inner wall\n{moves}");
    let short = "G1 X50 Y60 F6000\n;TYPE:Prime tower\nG1 X50.3 E0.01 F1200\nG1 X50.6 E0.01\nG1 X50.9 E0.01\n";
    expect(
        "FAIL",
        1,
        [
            along("G1 X55.3 E0.01 F1200\nG1 X55.6 E0.01\nG1 X55.9 E0.01\n"),
            along("G1 X54.7 E0.01 F1200\nG1 X54.4 E0.01\nG1 X54.1 E0.01\n"),
            // Both paths come in short moves, in the same and in the opposite direction.
            format!(
                "{short}G1 X50.1 Y60 F6000\n;TYPE:Inner wall\nG1 X50.35 E0.01 F1200\nG1 X50.6 E0.01\nG1 X50.85 E0.01\n"
            ),
            format!(
                "{short}G1 X50.85 Y60 F6000\n;TYPE:Inner wall\nG1 X50.6 E0.01 F1200\nG1 X50.35 E0.01\nG1 X50.1 E0.01\n"
            ),
        ],
    );
    // On a slanted line, every point is rounded to 1 um.
    let slanted = "G1 X50 Y60 F6000\n;TYPE:Prime tower\nG1 X70 Y67 E0.7 F1200\nG1 X55 Y61.75 F6000\n;TYPE:Inner wall\n";
    expect(
        "FAIL",
        1,
        [format!(
            "{slanted}G1 X55.2 Y61.82 E0.01 F1200\nG1 X55.41 Y61.894 E0.01\nG1 X55.63 Y61.971 E0.01\n"
        )],
    );
    expect(
        "PASS",
        0,
        [
            // Less than 0.4 mm in all.
            along("G1 X55.15 E0.005 F1200\nG1 X55.3 E0.005\n"),
            // Two separate touches are not one overlap.
            along("G1 X55.3 E0.01 F1200\nG1 X65 F6000\nG1 X65.3 E0.01 F1200\n"),
            // The path turns away, or runs alongside.
            along("G1 X55.3 E0.01 F1200\nG1 Y60.3 E0.01\nG1 X55.6 E0.01\n"),
            along("G1 X55.3 E0.01 F1200\nG1 X55.6 Y60.004 E0.01\nG1 X55.9 Y60.008 E0.01\n"),
            // It turns back on itself, so no more of the tower is covered.
            along("G1 X55.3 E0.01 F1200\nG1 X55 E0.01\nG1 X55.3 E0.01\n"),
        ],
    );
}

#[test]
fn refills_and_near_misses_stay_clear_across_layer_comments() {
    expect(
        "PASS",
        0,
        [
            // The move over the tower only refills the nozzle.
            format!(
                "{TOWER}G1 E-0.7 F1800\n;LAYER_CHANGE\nG1 X60 Y50 F6000\n;TYPE:Outer wall\nG1 Y70 E0.7 F1200\n"
            ),
            format!(
                "{TOWER}G1 E-1 F1800\n;LAYER_CHANGE\nG1 X60 Y50 F6000\n;TYPE:Outer wall\nG1 Y70 E1.2 F1200\n"
            ),
            // A wall that ends on the tower, stops 1 um short, or shares its end point.
            format!("{TOWER};LAYER_CHANGE\n{}", WALL.replace("Y70", "Y60")),
            format!("{TOWER};LAYER_CHANGE\n{}", WALL.replace("Y70", "Y59.999")),
            format!("{TOWER};LAYER_CHANGE\n{}", WALL.replace("X60", "X70")),
        ],
    );
}

/// The two paths Snapmaker Orca 2.4.3 really printed through each other, with its own labels and
/// order. The complete export is private. Both paths and the reported point are unchanged.
const ORCA_EXCERPT: &str = "; HEADER_BLOCK_START\n; generated by Snapmaker Orca 2.4.3\n; total layer number: 2\n\
    ; HEADER_BLOCK_END\n; EXECUTABLE_BLOCK_START\nG90\nM83\nG28\nM190 S60\nT0\nM109 S215 T0\n\
    ;LAYER_CHANGE\n;Z:0.3\n;HEIGHT:0.3\nSET_PRINT_STATS_INFO TOTAL_LAYER=2 CURRENT_LAYER=1\n\
    G1 X149.247 Y134.251 Z.7 F30000\nG1 Z.3\n;HEIGHT:0.3\n;TYPE:Prime tower\n;WIDTH:0.75\n; WIPE_TOWER_START\n\
    G1  X121.497 Y134.251  E2.3730 F2100\nG1  Y122.251  E1.0262\n; WIPE_TOWER_END\n\n;WIPE_START\nG1 F3600\n\
    G1 X121.497 Y123.251 E-.5\n;WIPE_END\nG1 E-.9 F1800\nEXCLUDE_OBJECT_START NAME=part\n\
    G1 X147.229 Y139.949 Z.7 F30000\nG1 Z.3\nG1 E1.4 F1800\n;TYPE:Inner wall\nG1 F2100\n\
    G1 X122.771 Y139.949 E1.6949\nG1 X122.771 Y130.051 E.6859\nEXCLUDE_OBJECT_END NAME=part\n\
    ;LAYER_CHANGE\n;Z:0.5\n;HEIGHT:0.2\nSET_PRINT_STATS_INFO TOTAL_LAYER=2 CURRENT_LAYER=2\n\
    G1 X100 Y100 Z.7 F30000\nG1 Z.5\n;TYPE:Outer wall\nG1 X110 E.4 F2100\n; EXECUTABLE_BLOCK_END\n\
    ; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_type = PLA;PLA;PLA;PLA\n";

#[test]
fn the_retained_orca_crossing_fails_raw_and_packed() {
    use drawplate_3mf::{sliced::selected_gcode, write_pkzip_stored_bytes};
    let archive = write_pkzip_stored_bytes(&[("Metadata/plate_1.gcode", ORCA_EXCERPT.as_bytes())]);
    let (unpacked, _) = selected_gcode(&archive, None).unwrap();
    for bytes in [ORCA_EXCERPT.as_bytes(), &unpacked] {
        let r = verify_u1_gcode_bytes(
            bytes,
            &crate::profiles::auto_policy_from_gcode(ORCA_EXCERPT),
        );
        assert_eq!(
            (r.verdict.as_str(), r.total_violation_count, crossings(&r)),
            ("FAIL", 1, 1),
            "{:?}",
            r.violations
        );
        assert!(
            r.violations[0]
                .detail
                .contains("X122.77 Y134.25 Z0.30 on layer 1."),
            "{:?}",
            r.violations
        );
    }
    // The same paths two millimetres apart are fine.
    let clear = ORCA_EXCERPT.replace("Y130.051", "Y136.251");
    assert!(verify_u1_gcode(&clear, &crate::profiles::auto_policy_from_gcode(&clear)).passed);
}

#[test]
fn long_jobs_pass_and_repeated_layer_comments_stay_bounded() {
    // 1,500 ordinary layers with a tower beside the part.
    let tall: String = (1..=1_500).map(|n| format!(
        ";LAYER_CHANGE\nG1 Z{:.2} F600\nG1 X50 Y60 F6000\n;TYPE:Prime tower\nG1 X70 E0.7 F1200\nG1 Y70 E0.35\n\
         G1 X60 Y80 F6000\n;TYPE:Outer wall\nG1 Y100 E0.7 F1200\nG1 X80 E0.7\n", 0.2 + 0.1 * f64::from(n))).collect();
    expect("PASS", 0, [tall]);
    // Every line is its own layer at one height. The work must end, and an unfinished search says so.
    let split: String = (0..30_000)
        .map(|n| {
            format!(
                ";LAYER_CHANGE\nG1 X{} Y{:.3} F6000\n;TYPE:{}\nG1 X{} E0.01 F1200\n",
                if n % 2 == 0 { 50 } else { 52 },
                60.0 + f64::from(n / 2) * 0.01,
                if n % 2 == 0 {
                    "Prime tower"
                } else {
                    "Outer wall"
                },
                if n % 2 == 0 { 51 } else { 53 }
            )
        })
        .collect();
    let r = report(&split);
    assert!(
        matches!(r.verdict.as_str(), "PASS" | "INCOMPLETE") && crossings(&r) == 0,
        "{} {:?}",
        r.verdict,
        r.violation_counts_by_code
    );
}

/// The tower comments are gone, but the settings promise a tower and the moves still show it.
#[test]
fn a_tower_without_any_label_is_found_by_the_walls_it_runs_through() {
    const SETTINGS: &str = "; filament used [g] = 1.00, 1.00, 0.00, 0.00\n; enable_prime_tower = 1\n; timelapse_type = 0\n";
    // Each layer starts with a line along Y`tower`, which no label describes. Then come a wall along
    // X60 from Y50 to Y70, infill that crosses itself and ends on the wall, and Head 2 elsewhere.
    let print = |layers: usize, tower: &str, settings: &str| {
        let mut g = String::from("M83\nG28\nT0\nM109 T0 S215\nM109 T1 S215\n");
        for i in 1..=layers {
            let z = 0.2 * i as f64;
            g += &format!(
                ";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\nT0\nG1 Z{:.1} F600\n{tower}\n\
                 G1 X60 Y50 F6000\n;TYPE:Outer wall\nG1 Y70 E0.7 F1200\n\
                 G1 X61 Y52 F6000\n;TYPE:Sparse infill\nG1 X70 Y60 E0.4 F1200\nG1 X70 Y52 F6000\nG1 X60 Y60 E0.4 F1200\n\
                 G1 Z{:.1} F600\nT1\nG1 X150 Y150 F6000\nG1 Z{z:.1} F600\n;TYPE:Outer wall\nG1 X170 E0.7 F1200\nG1 Z{:.1} F600\n",
                z,
                z + 1.0,
                z + 1.0
            );
        }
        verify_u1_gcode(&(g + settings), &U1GcodeVerifyPolicy::default())
    };
    const THROUGH: &str = "G1 X50 Y65 F6000\nG1 X70 E0.7 F1200";
    let r = print(4, THROUGH, SETTINGS);
    assert_eq!(
        (r.verdict.as_str(), crossings(&r), r.total_violation_count),
        ("FAIL", 4, 4),
        "{:?}",
        r.violations
    );
    assert_eq!(r.violations[0].toolhead, Some(1));
    assert!(
        r.violations[0]
            .detail
            .contains("X60.00 Y65.00 Z0.20, and lines do so on 4 layers"),
        "{}",
        r.violations[0].detail
    );
    // Beside the part. Its own lines cross each other under the wall label before them.
    const BESIDE: &str =
        "G1 X90 Y90 F6000\nG1 X110 E0.7 F1200\nG1 X100 Y80 F6000\nG1 Y100 E0.7 F1200";
    for (layers, tower, settings, why) in [
        (4, BESIDE, SETTINGS.to_owned(), "a tower beside the part"),
        (
            4,
            "G1 X50 Y65 F6000\nG1 X60.2 E0.4 F1200",
            SETTINGS.to_owned(),
            "a line that ends on the wall",
        ),
        (2, THROUGH, SETTINGS.to_owned(), "two layers prove nothing"),
        (
            4,
            THROUGH,
            SETTINGS.replace("tower = 1", "tower = 0"),
            "no tower in the settings",
        ),
    ] {
        let r = print(layers, tower, &settings);
        assert_eq!(crossings(&r), 0, "{why}: {:?}", r.violations);
    }
}
