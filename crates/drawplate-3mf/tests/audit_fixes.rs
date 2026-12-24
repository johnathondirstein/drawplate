//! One test per defect found by the Rust audit and U1-Bench. Each failed before its fix.
//! Every archive and program here is made up. None comes from a public file.

use drawplate_3mf::bug_shrinker::{same_finding, sanitize_metadata};
use drawplate_3mf::my_u1_fit::FileMotion;
use drawplate_3mf::passport::{RuleStatus, check_passport, repack_plate_checked};
use drawplate_3mf::{
    StlConvertOptions, convert_stl_bytes, crc32_ieee, inspect_3mf_zip_binary, sliced,
    split_3mf_by_bed_temp, write_pkzip_stored_bytes, zip_entry_names,
};
use drawplate_contracts::FilamentKind;

const PLATE: &str = "Metadata/plate_1.gcode";

// ---------------------------------------------------------------------------------------------
// ZIP
// ---------------------------------------------------------------------------------------------

fn end_record(zip: &[u8]) -> usize {
    zip.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap()
}

#[test]
fn a_directory_that_hides_an_entry_is_refused() {
    let project = br#"{"printer_model":"Bambu Lab X1 Carbon"}"#;
    let zip = write_pkzip_stored_bytes(&[
        (PLATE, b"G28\n"),
        ("Metadata/project_settings.config", project),
    ]);
    assert!(
        sliced::selected_gcode(&zip, None)
            .unwrap_err()
            .contains("different printer")
    );

    let end = end_record(&zip);
    // Both counts, either count, one entry too many, a short directory, a spanned archive.
    let edits: [&[(usize, u8)]; 6] = [
        &[(8, 1), (10, 1)],
        &[(10, 1)],
        &[(8, 1)],
        &[(8, 3), (10, 3)],
        &[(12, 60)],
        &[(4, 1)],
    ];
    for edit in edits {
        let mut bad = zip.clone();
        for &(at, value) in edit {
            bad[end + at] = value;
        }
        assert!(
            sliced::selected_gcode(&bad, None)
                .is_err_and(|e| e.contains("PKZIP") || e.contains("Central Directory")),
            "{edit:?}"
        );
        assert!(
            inspect_3mf_zip_binary(&bad).is_err() && zip_entry_names(&bad).is_err(),
            "{edit:?}"
        );
    }
    // A comment after the directory is ordinary.
    let mut commented = zip.clone();
    commented[end + 20] = 5;
    commented.extend(b"hello");
    assert_eq!(zip_entry_names(&commented).unwrap().len(), 2);
}

/// The layout Snapmaker Orca's own calibration models use: sizes and offsets only in the ZIP64
/// extra field, and the directory offset only in the ZIP64 end record.
fn zip64(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let (offset, crc) = (out.len() as u64, crc32_ieee(data).to_le_bytes());
        let (size, len) = (data.len() as u64, (name.len() as u16).to_le_bytes());
        out.extend(
            [
                b"PK\x03\x04".as_slice(),
                &[45, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                &crc,
            ]
            .concat(),
        );
        out.extend(
            [
                &(size as u32).to_le_bytes()[..],
                &(size as u32).to_le_bytes(),
                &len,
                &[0, 0],
                name.as_bytes(),
                data,
            ]
            .concat(),
        );
        directory.extend(
            [
                b"PK\x01\x02".as_slice(),
                &[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                &crc,
                &[0xff; 8],
                &len,
                &[28, 0],
            ]
            .concat(),
        );
        directory.extend([&[0; 10][..], &[0xff; 4], name.as_bytes(), &[1, 0, 24, 0]].concat());
        directory.extend([size, size, offset].iter().flat_map(|v| v.to_le_bytes()));
    }
    let (start, count) = (out.len() as u64, entries.len() as u64);
    out.extend(&directory);
    let record = out.len() as u64;
    out.extend(
        [
            b"PK\x06\x06".as_slice(),
            &44u64.to_le_bytes(),
            &[45, 0, 45, 0],
            &[0; 8],
        ]
        .concat(),
    );
    out.extend(
        [count, count, directory.len() as u64, start]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    out.extend(
        [
            b"PK\x06\x07".as_slice(),
            &[0; 4],
            &record.to_le_bytes(),
            &1u32.to_le_bytes(),
        ]
        .concat(),
    );
    let short = (count as u16).to_le_bytes();
    out.extend(
        [
            b"PK\x05\x06".as_slice(),
            &[0; 4],
            &short,
            &short,
            &(directory.len() as u32).to_le_bytes(),
            &[0xff; 4],
            &[0, 0],
        ]
        .concat(),
    );
    out
}

#[test]
fn zip64_packages_open_and_damaged_ones_do_not() {
    let entries: [(&str, &[u8]); 3] = [
        ("[Content_Types].xml", b"<Types/>"),
        ("3D/3dmodel.model", b"<model/>"),
        ("Metadata/notes.txt", b"hello"),
    ];
    let zip = zip64(&entries);
    let files = inspect_3mf_zip_binary(&zip).unwrap();
    assert_eq!(files.len(), 3);
    for (name, data) in entries {
        assert_eq!(files[name], data);
    }
    let first_rule = check_passport(&zip)
        .rules
        .into_iter()
        .find(|r| r.id == "P01")
        .unwrap();
    assert_eq!(first_rule.status, RuleStatus::Pass);

    let end = end_record(&zip);
    let (locator, record) = (end - 20, end - 76);
    let directory = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let extra = directory + 46 + entries[0].0.len();
    for (what, at, value) in [
        ("locator signature", locator, 0),
        ("locator offset", locator + 8, 1),
        ("locator offset, high half", locator + 15, 0x80),
        ("disk count", locator + 16, 2),
        ("record signature", record, 0),
        ("record length", record + 4, 45),
        ("disk number", record + 16, 1),
        ("count here", record + 24, 2),
        ("count in total", record + 32, 2),
        ("count, high half", record + 39, 0xff),
        ("directory length", record + 40, 1),
        ("directory start", record + 48, 1),
        ("directory start, high half", record + 55, 0x80),
        ("short count disagrees", end + 10, 2),
        ("extra field tag", extra, 2),
        ("extra field length", extra + 2, 16),
        ("extra field runs past its end", extra + 2, 0xff),
        ("stored size, high half", extra + 19, 0x80),
        ("file offset, high half", extra + 27, 0x80),
    ] {
        let mut bad = zip.clone();
        assert_ne!(bad[at], value, "{what} changes nothing");
        bad[at] = value;
        assert!(inspect_3mf_zip_binary(&bad).is_err(), "{what}");
    }
}

// ---------------------------------------------------------------------------------------------
// Plate split
// ---------------------------------------------------------------------------------------------

fn block(id: usize, x0: usize) -> String {
    let x1 = x0 + 15;
    let corner = |x: usize, y: usize, z: usize| format!(r#"<vertex x="{x}" y="{y}" z="{z}"/>"#);
    let corners: String = [0, 10]
        .iter()
        .map(|&z| corner(x0, 10, z) + &corner(x1, 10, z) + &corner(x1, 25, z) + &corner(x0, 25, z))
        .collect();
    let faces = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ];
    let faces: String = faces
        .iter()
        .map(|[a, b, c]| format!(r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#))
        .collect();
    format!(
        r#"<object id="{id}" type="model"><mesh><vertices>{corners}</vertices><triangles>{faces}</triangles></mesh></object>"#
    )
}

fn two_materials(project: &str, heads: [u8; 2]) -> Vec<u8> {
    let model = format!(
        r#"<?xml version="1.0"?><model unit="millimeter"><resources>{}{}</resources><build><item objectid="2"/><item objectid="3"/></build></model>"#,
        block(2, 10),
        block(3, 60)
    );
    let object = |id: usize, head: u8| {
        format!(
            r#"<object id="{id}"><metadata key="name" value="p{id}"/><metadata key="extruder" value="{head}"/></object>"#
        )
    };
    let settings = format!(
        "<config>{}{}</config>",
        object(2, heads[0]),
        object(3, heads[1])
    );
    let layers = r#"<custom_gcodes_per_layer><plate><plate_info id="1"/><layer top_z="2" type="4" extruder="2" color="" extra="M620 S1A" gcode="M620 S1A"/></plate></custom_gcodes_per_layer>"#;
    write_pkzip_stored_bytes(&[
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/model_settings.config", settings.as_bytes()),
        ("Metadata/project_settings.config", project.as_bytes()),
        ("Metadata/custom_gcode_per_layer.xml", layers.as_bytes()),
    ])
}

const KINDS: [FilamentKind; 4] = [
    FilamentKind::PETG,
    FilamentKind::TPU,
    FilamentKind::PLA,
    FilamentKind::PLA,
];

#[test]
fn splitting_a_bambu_project_leaves_no_bambu_commands() {
    let project = r#"{"printer_model":"Bambu Lab P1S","printer_settings_id":"Bambu Lab P1S 0.4 nozzle","nozzle_diameter":["0.4"],
        "filament_type":["PETG","TPU","PLA","PLA"],"printable_area":["0x0","256x0","256x256","0x256"],
        "machine_start_gcode":"M1002 gcode_claim_action : 2\nM620 S0A\nG28","change_filament_gcode":"M620 S1A\nM621 S1A",
        "filament_start_gcode":["M620 S0","M620 S1"],"time_lapse_gcode":"M971 S11"}"#;
    // Two heads that need different beds, then two that share one plate.
    for (heads, plates) in [([1, 2], 2), ([3, 4], 1)] {
        let result = split_3mf_by_bed_temp(&two_materials(project, heads), KINDS, 0.4).unwrap();
        assert_eq!(result.archives.len(), plates);
        for archive in &result.archives {
            for (name, data) in inspect_3mf_zip_binary(&archive.output_bytes).unwrap() {
                let text = String::from_utf8(data).unwrap();
                for command in ["M620", "M621", "M1002", "M971", "Bambu Lab", "256x"] {
                    assert!(!text.contains(command), "{command} in {name}");
                }
            }
            let ps = &inspect_3mf_zip_binary(&archive.output_bytes).unwrap()["Metadata/project_settings.config"];
            let ps: serde_json::Value = serde_json::from_slice(ps).unwrap();
            assert_eq!(
                (&ps["printer_model"], &ps["printer_settings_id"]),
                (&"Snapmaker U1".into(), &"Snapmaker U1 (0.4 nozzle)".into())
            );
        }
    }
}

#[test]
fn splitting_a_u1_project_keeps_its_own_start_code() {
    let project = r#"{"printer_model":"Snapmaker U1","printer_settings_id":"My U1","nozzle_diameter":["0.4"],
        "filament_type":["PETG","TPU","PLA","PLA"],"machine_start_gcode":"PRINT_START"}"#;
    for archive in &split_3mf_by_bed_temp(&two_materials(project, [1, 2]), KINDS, 0.4)
        .unwrap()
        .archives
    {
        let ps = &inspect_3mf_zip_binary(&archive.output_bytes).unwrap()["Metadata/project_settings.config"];
        let ps: serde_json::Value = serde_json::from_slice(ps).unwrap();
        assert_eq!(
            (&ps["machine_start_gcode"], &ps["printer_settings_id"]),
            (&"PRINT_START".into(), &"My U1".into())
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Meshes
// ---------------------------------------------------------------------------------------------

#[test]
fn copies_of_a_part_with_spare_points_cannot_exhaust_memory() {
    let points: String = (0..20_000)
        .map(|i| format!(r#"<vertex x="{}" y="{}" z="0"/>"#, i % 100, i / 100))
        .collect();
    let parts = |copies: usize| {
        let items = r#"<item objectid="1"/>"#.repeat(copies);
        let model = format!(
            r#"<model unit="millimeter"><resources><object id="1" type="model"><mesh><vertices>{points}</vertices><triangles><triangle v1="0" v2="1" v3="100"/></triangles></mesh></object></resources><build>{items}</build></model>"#
        );
        drawplate_3mf::mesh3mf::load_3mf_parts_from_bytes(&write_pkzip_stored_bytes(&[(
            "3D/3dmodel.model",
            model.as_bytes(),
        )]))
    };
    assert_eq!(parts(20).unwrap().len(), 20);
    let error = parts(400).unwrap_err();
    assert!(error.contains("points"), "{error}");
}

fn stl(facets: &[[[f32; 3]; 3]]) -> Vec<u8> {
    let mut out = vec![0; 80];
    out.extend((facets.len() as u32).to_le_bytes());
    for facet in facets {
        out.extend([0; 12]);
        out.extend(facet.iter().flatten().flat_map(|v| v.to_le_bytes()));
        out.extend([0; 2]);
    }
    out
}

#[test]
fn one_flat_facet_does_not_reject_the_whole_stl() {
    let [a, b, c, d] = [
        [0.0, 0.0, 0.0],
        [20.0, 0.0, 0.0],
        [0.0, 20.0, 0.0],
        [0.0, 0.0, 20.0],
    ];
    let solid = [[a, c, b], [a, b, d], [b, c, d], [c, a, d]];
    let lost = [90.0, 90.0, 90.0];
    let convert =
        |facets: &[[[f32; 3]; 3]]| convert_stl_bytes(&stl(facets), &StlConvertOptions::default());
    let clean = convert(&solid).unwrap().0.output_bytes;
    // The skipped facet leaves nothing behind, not even its points.
    for flat in [[a, a, b], [a, b, a], [b, a, a], [lost, lost, lost]] {
        for at in [0, 2, 4] {
            let mut facets = solid.to_vec();
            facets.insert(at, flat);
            let got = inspect_3mf_zip_binary(&convert(&facets).unwrap().0.output_bytes).unwrap();
            let model = String::from_utf8(got["3D/3dmodel.model"].clone()).unwrap();
            assert_eq!(
                (
                    model.matches("<vertex ").count(),
                    model.matches("<triangle ").count()
                ),
                (4, 4)
            );
        }
    }
    assert!(!clean.is_empty());
    assert!(convert(&[[a, a, b]]).is_err(), "nothing is left to print");
    assert!(convert(&[solid[0], [a, b, [f32::NAN, 0.0, 0.0]]]).is_err());
}

// ---------------------------------------------------------------------------------------------
// G-code reading
// ---------------------------------------------------------------------------------------------

#[test]
fn moves_are_seen_however_the_line_is_written() {
    for line in [
        "G1 X400",
        "G01 X400",
        "g1 x400",
        "N12 G1 X400",
        "N12 G01X400*71",
        "N 12 G1 X400",
        "G1X400",
        "G001 X400",
        "G00 X400",
    ] {
        let motion = FileMotion::from_gcode(&format!("T0\nG1 X10 Y10\n{line}\n"));
        let furthest = motion.tools[&0].max_x.as_ref().unwrap();
        assert_eq!((furthest.commanded_mm, furthest.line), (400.0, 3), "{line}");
    }
    for swap in ["T1", "N7 T1", "T01"] {
        assert!(
            FileMotion::from_gcode(&format!("T0\nG1 X1\n{swap}\nG1 X5\n"))
                .tools
                .contains_key(&1),
            "{swap}"
        );
    }
    // Modes and offsets take the same spellings, and a macro that starts with N is not a line number.
    let motion = FileMotion::from_gcode("T0\nG1 X10\nN4 G091\nG1 X5\nNOZZLE_CLEAN\n");
    assert_eq!(motion.tools[&0].max_x.as_ref().unwrap().commanded_mm, 15.0);
}

// ---------------------------------------------------------------------------------------------
// Repacking and shrinking
// ---------------------------------------------------------------------------------------------

#[test]
fn an_empty_patch_is_refused() {
    let zip = write_pkzip_stored_bytes(&[(PLATE, b"G28\nG1 X1\n")]);
    for empty in [&b""[..], b"\n", b" \r\n\t\n", b"\xef\xbb\xbf\n"] {
        assert!(
            repack_plate_checked(&zip, PLATE, empty)
                .unwrap_err()
                .contains("empty"),
            "{empty:?}"
        );
        assert!(
            sliced::repack_plate(&zip, PLATE, empty)
                .unwrap_err()
                .contains("empty"),
            "{empty:?}"
        );
    }
    assert!(repack_plate_checked(&zip, PLATE, b"G28\n").is_ok());
}

#[test]
fn the_settings_a_missing_colour_depends_on_survive_cleaning() {
    for line in [
        "; timelapse_type = 0",
        "; enable_prime_tower = 1",
        "; enable_pressure_advance = 0,0,1",
        "; filament used [g] = 0.00, 6.88",
    ] {
        assert_eq!(sanitize_metadata(line), format!("{line}\n"));
    }
    assert_eq!(sanitize_metadata("; timelapse_type = my holiday"), "");
}

#[test]
fn only_line_numbers_may_differ_between_two_reports_of_one_finding() {
    let first = "Tool switch to T1 while Z (1.70 mm) is below 38.35 mm, restored at line 120.";
    assert!(same_finding(first, &first.replace("line 120", "line 9")));
    for other in [
        "Tool switch to T1 while Z (1.70 mm) is below 2.35 mm, restored at line 120.",
        "",
        "restored at line 120.",
    ] {
        assert!(!same_finding(first, other), "{other}");
    }
}
