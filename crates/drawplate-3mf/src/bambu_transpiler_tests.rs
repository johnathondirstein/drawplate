use super::*;
use crate::bambu_xml::transcode_paint;
use crate::inspect_3mf_zip;

const VERTICES: &str = r#"<vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="12"/></vertices>"#;

/// One mesh object per id, all with the same extra attributes on the first triangle.
fn model(ids: &[usize], paint: &str, items: &str) -> String {
    let objects: String = ids
        .iter()
        .map(|id| {
            format!(
                r#"<object id="{id}" type="model"><mesh>{VERTICES}<triangles><triangle v1="0" v2="2" v3="1"{paint}/><triangle v1="0" v2="1" v3="3"/></triangles></mesh></object>"#
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0"?><model unit="millimeter"><metadata name="Application">BambuStudio-02.00</metadata><resources>{objects}</resources><build>{items}</build></model>"#
    )
}

fn item(id: usize, x: f64, y: f64) -> String {
    format!(r#"<item objectid="{id}" transform="1 0 0 0 1 0 0 0 1 {x} {y} 0"/>"#)
}

fn objects_config(slots: &[(usize, usize)]) -> String {
    let body: String = slots
        .iter()
        .map(|(id, slot)| {
            format!(r#"<object id="{id}"><metadata key="extruder" value="{slot}"/></object>"#)
        })
        .collect();
    format!("<config>{body}</config>")
}

fn convert(
    root: &str,
    settings: &str,
    project: &Value,
    layers: Option<&str>,
    opts: &BambuTranspileOptions,
) -> Result<BambuTranspileReceipt, String> {
    let project = project.to_string();
    let mut entries: Vec<(&str, &[u8])> = vec![
        (ROOT_MODEL, root.as_bytes()),
        (MODEL_SETTINGS, settings.as_bytes()),
        (PROJECT_SETTINGS, project.as_bytes()),
    ];
    if let Some(xml) = layers {
        entries.push((LAYER_GCODE, xml.as_bytes()));
    }
    transpile_bambu_3mf_to_u1(
        &write_pkzip_stored_bytes(&entries),
        &PrinterProfile::snapmaker_u1(),
        opts,
    )
}

fn output(receipt: &BambuTranspileReceipt) -> (BTreeMap<String, String>, Value) {
    let files = inspect_3mf_zip(&receipt.output_bytes).unwrap();
    let ps = serde_json::from_str(&files[PROJECT_SETTINGS]).unwrap();
    (files, ps)
}

const SHELF: BambuTranspileOptions = BambuTranspileOptions {
    promote_zero_scar_support: false,
    preserve_source_loadout: false,
};
const PROMOTE: BambuTranspileOptions = BambuTranspileOptions {
    promote_zero_scar_support: true,
    preserve_source_loadout: false,
};
const PRESERVE: BambuTranspileOptions = BambuTranspileOptions {
    promote_zero_scar_support: false,
    preserve_source_loadout: true,
};

#[test]
fn ambiguous_parts_disclose_the_default_without_flagging_explicit_or_single_filaments() {
    let root = model(&[2, 3], "", &(item(2, 64.0, 64.0) + &item(3, 160.0, 160.0)));
    let multi = serde_json::json!({"filament_type":["PLA","PETG"]});
    let one = serde_json::json!({"filament_type":["PLA"]});
    let assigned = objects_config(&[(2, 1), (3, 1)]);
    let partial = objects_config(&[(2, 1)]);
    let by_part = r#"<config><object id="2"><part id="1"><metadata key="extruder" value="1"/></part></object><object id="3"><metadata key="extruder" value="1"/></object></config>"#;
    for (settings, project, review) in [
        (None, Some(&multi), true),
        (Some(partial.as_str()), Some(&multi), true),
        (
            Some(r#"<config><object id="2"/><object id="3"/></config>"#),
            Some(&multi),
            true,
        ),
        (Some(by_part), Some(&multi), false),
        (Some(assigned.as_str()), Some(&multi), false),
        (None, Some(&one), false),
        (None, Some(&serde_json::json!({})), true),
        (None, None, false),
    ] {
        let config = project.map(ToString::to_string);
        let mut entries = vec![(ROOT_MODEL, root.as_bytes())];
        if let Some(xml) = settings {
            entries.push((MODEL_SETTINGS, xml.as_bytes()));
        }
        if let Some(ps) = &config {
            entries.push((PROJECT_SETTINGS, ps.as_bytes()));
        }
        let bytes = write_pkzip_stored_bytes(&entries);
        let result =
            transpile_bambu_3mf_to_u1(&bytes, &PrinterProfile::snapmaker_u1(), &PRESERVE).unwrap();
        let receipt = serde_json::to_value(&result).unwrap();
        assert_eq!(
            receipt
                .get("assumedObjectFilaments")
                .and_then(Value::as_bool),
            review.then_some(true)
        );
        assert_eq!(
            result
                .polymer_warnings
                .iter()
                .any(|s| s.contains("in Snapmaker Orca.")),
            review
        );
        assert_eq!(result.mapped_slots.len(), 1);
        assert_eq!(result.mapped_slots[0].source_slot, 1);
    }
}

#[test]
fn converted_bambu_project_keeps_its_producer_without_mislabeling_the_writer() {
    let source = "BambuStudio-02.08.02.61";
    let root = model(&[2], "", &item(2, 128.0, 128.0))
        .replace("BambuStudio-02.00", source)
        .replace(
            "<metadata",
            "<!-- <metadata name=\"Application\">Ignore</metadata> --><metadata",
        );
    let objects = objects_config(&[(2, 1)]);
    let settings =
        br#"{"printer_model":"Bambu Lab P1S","version":"02.08.02.61","filament_type":["PLA"]}"#;
    let input = write_pkzip_stored_bytes(&[
        (ROOT_MODEL, root.as_bytes()),
        (MODEL_SETTINGS, objects.as_bytes()),
        (PROJECT_SETTINGS, settings),
    ]);
    let sanitized = crate::sliced::sanitize_project_3mf(&input).unwrap();
    assert_eq!(inspect_3mf_zip(&sanitized).unwrap()[ROOT_MODEL], root);
    let receipt =
        transpile_bambu_3mf_to_u1(&input, &PrinterProfile::snapmaker_u1(), &PRESERVE).unwrap();
    assert_eq!(receipt.source_slicer, source);
    let (archive, ps) = output(&receipt);
    let xml = &archive[ROOT_MODEL];
    assert!(xml.contains(r#"<metadata name="Application">Drawplate</metadata>"#));
    assert!(xml.contains(
        r#"<metadata name="DrawplateSourceApplication">BambuStudio-02.08.02.61</metadata>"#
    ));
    assert!(xml.contains(r#"<!-- <metadata name="Application">Ignore</metadata> -->"#));
    assert_eq!(ps["version"], "02.08.02.61");
    assert_eq!(inspect_3mf_zip(&input).unwrap()[ROOT_MODEL], root);
    for (producer, project) in [
        (source, false),
        ("Snapmaker Orca-2.4.3", true),
        ("My custom writer", true),
    ] {
        let mut untouched = root.replace(source, producer);
        let before = untouched.clone();
        assert_eq!(
            record_conversion_source(&mut untouched, project).as_deref(),
            Some(producer)
        );
        assert_eq!(untouched, before);
    }
}

fn mapping(source_slot: u8, assigned_toolhead: u8) -> TranspiledSlotMapping {
    TranspiledSlotMapping {
        source_slot,
        source_material: "PLA".into(),
        source_hex: "#181A1F".into(),
        assigned_toolhead,
        u1_material: "PLA".into(),
        u1_hex: "#181A1F".into(),
        delta_e00: 0.0,
        z_range_mm: [0.0, 10.0],
        docked_reload_at_z_mm: None,
    }
}

#[test]
fn transpiles_production_ext_bambu_3mf_preserving_paint_modifiers_and_6color_hueforge() {
    let root_model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
  <metadata name="Application">BambuStudio-01.10.01.50</metadata>
  <resources><object id="2" type="model"><components><component p:path="/3D/Objects/object_1.model" objectid="1"/></components></object></resources>
  <build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 128.0000 128.0000 0"/></build>
</model>"#;
    let sub_model = model(&[1], r#" paint_color="8""#, "");
    let model_settings = r#"<?xml version="1.0" encoding="UTF-8"?><config>
  <object id="2"><part id="1" subtype="normal_part"><metadata key="extruder" value="1"/></part><part id="2" subtype="modifier_part"><metadata key="wall_loops" value="5"/></part></object>
  <plate><metadata key="plater_id" value="1"/></plate></config>"#;
    let project_settings = serde_json::json!({
        "printer_model": "Bambu Lab AMS Host", "wall_loops": "5", "sparse_infill_density": "35%",
        "machine_start_gcode": "M1002 gcode_claim_action\nG29.1 Z0.02\nM620 S0A",
        "filament_type": ["PLA", "PLA", "PLA", "PLA", "PLA", "PLA"],
        "filament_colour": ["#181A1F", "#E5E2DC", "#1F2328", "#5F7D6E", "#FF5500", "#FFD700"],
        "flush_volumes_matrix": ["0", "520", "480", "510", "520", "0", "490", "500"]
    })
    .to_string();
    let layer_gcode = r#"<?xml version="1.0" encoding="utf-8"?><custom_gcode_per_layer><plate>
  <code_at_layer layer_num="10" z="2.0" extruder="2" gcode="M620 S1"/>
  <code_at_layer layer_num="20" z="4.0" type="pause" gcode="M400 U1"/>
  <code_at_layer layer_num="30" z="6.0" extruder="5" gcode="M620 S4"/>
  <code_at_layer layer_num="45" z="9.0" extruder="6" gcode="M620 S5"/>
</plate></custom_gcode_per_layer>"#;

    let raw_zip = write_pkzip_stored_bytes(&[
        (ROOT_MODEL, root_model.as_bytes()),
        ("3D/Objects/object_1.model", sub_model.as_bytes()),
        (MODEL_SETTINGS, model_settings.as_bytes()),
        (PROJECT_SETTINGS, project_settings.as_bytes()),
        (LAYER_GCODE, layer_gcode.as_bytes()),
        ("Metadata/plate_1.gcode", b"M1002 pre-sliced"),
        (
            "Metadata/layer_heights_profile.txt",
            b"0.00 0.20\n4.00 0.12\n",
        ),
    ]);
    let receipt = transpile_bambu_3mf_to_u1(&raw_zip, &PrinterProfile::snapmaker_u1(), &PRESERVE)
        .expect("transpile succeeds");

    assert_eq!(receipt.preserved_paint_triangles, 1);
    assert_eq!(receipt.preserved_modifiers, 1);
    assert!(receipt.stripped_gcode_tokens.contains(&"M1002".to_owned()));
    assert!(
        receipt
            .stripped_gcode_tokens
            .contains(&"M400 U1".to_owned())
    );
    // Slots 3 and 4 are never printed, so 5 and 6 get heads of their own.
    let pairs: Vec<_> = receipt
        .mapped_slots
        .iter()
        .map(|m| (m.source_slot, m.assigned_toolhead))
        .collect();
    assert_eq!(pairs, [(1, 0), (2, 1), (5, 2), (6, 3)]);

    let (files, ps) = output(&receipt);
    assert!(!files.contains_key("Metadata/plate_1.gcode"));
    assert!(files.contains_key("Metadata/layer_heights_profile.txt"));
    assert!(files["3D/Objects/object_1.model"].contains(r#"paint_color="8""#));
    assert!(files[ROOT_MODEL].contains("135.0000 135.0000 0"));
    let layers = &files[LAYER_GCODE];
    assert!(!layers.contains("M400 U1") && !layers.contains("M620"));
    assert!(layers.contains(r#"gcode="PAUSE""#));
    assert!(!layers.contains(r#"extruder="5""#) && !layers.contains(r#"extruder="6""#));
    assert!(layers.contains(r#"z="6.0" extruder="3" gcode="T2""#));
    assert!(layers.contains(r#"z="9.0" extruder="4" gcode="T3""#));

    assert_eq!(ps["printer_model"], "Snapmaker U1");
    assert_eq!(ps["wall_loops"], "5");
    assert_eq!(ps["hot_plate_temp"].as_array().unwrap().len(), 4);
    assert!(ps["filament_density"].is_array());
    assert!(ps.get("machine_start_gcode").is_none());
}

/// ENGINE-P0-3: a part name in another case is the same part, so it is cleaned like any other.
#[test]
fn metadata_in_any_case_is_cleaned_and_written_once() {
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let config = objects_config(&[(2, 1)]);
    let project = serde_json::json!({
        "printer_model": "Bambu Lab P1S", "filament_type": ["PLA"],
        "machine_start_gcode": "M1002 gcode_claim_action\nG29.1 Z0.02\nM620 S0A\nT1000"
    })
    .to_string();
    let layers = r#"<custom_gcodes_per_layer><plate><plate_info id="1"/><layer top_z="2" type="4" extruder="1" color="" extra="M620 S1A" gcode="M620 S1A"/></plate></custom_gcodes_per_layer>"#;
    let names = [
        (ROOT_MODEL, root.as_str()),
        (MODEL_SETTINGS, config.as_str()),
        (PROJECT_SETTINGS, project.as_str()),
        (LAYER_GCODE, layers),
    ];
    for respell in [str::to_ascii_lowercase, str::to_ascii_uppercase] {
        let entries = names.map(|(name, text)| (respell(name), text));
        let files: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(n, text)| (n.as_str(), text.as_bytes()))
            .collect();
        let receipt = transpile_bambu_3mf_to_u1(
            &write_pkzip_stored_bytes(&files),
            &PrinterProfile::snapmaker_u1(),
            &PRESERVE,
        )
        .unwrap();
        for token in ["M1002", "M620", "G29.1", "T1000"] {
            assert!(receipt.stripped_gcode_tokens.contains(&token.to_owned()));
        }
        let written = inspect_3mf_zip(&receipt.output_bytes).unwrap();
        for (name, _) in names {
            let same: Vec<_> = written
                .keys()
                .filter(|k| k.eq_ignore_ascii_case(name))
                .collect();
            assert_eq!(same, [name]);
        }
        for (name, text) in &written {
            assert!(!holds_bambu_command(text), "{name}");
        }
    }
}

#[test]
fn two_spellings_of_one_metadata_entry_are_refused() {
    let archive = |names: [&str; 2]| BTreeMap::from(names.map(|name| (name.to_owned(), vec![])));
    for names in [
        [PROJECT_SETTINGS, "metadata/project_settings.config"],
        [
            "METADATA/custom_gcode_per_layer.xml",
            "Metadata/Custom_Gcode_Per_Layer.xml",
        ],
        ["Metadata/notes.txt", "metadata/notes.txt"],
    ] {
        let err = canonicalize_metadata(&mut archive(names)).unwrap_err();
        assert!(err.contains("twice"), "{names:?}: {err}");
    }
    let mut fine = archive(["metadata/notes.txt", "3D/3dmodel.model"]);
    canonicalize_metadata(&mut fine).unwrap();
    assert!(fine.keys().eq(["3D/3dmodel.model", "Metadata/notes.txt"]));
}

#[test]
fn swapped_heads_remap_paint_and_part_extruders_together() {
    let project = serde_json::json!({
        "filament_type": ["PLA", "PLA"], "filament_colour": ["#E5E2DC", "#181A1F"]
    });
    // "485" is a triangle split once, with one child on slot 1 and one on slot 2.
    for (before, after) in [("8", "4"), ("4", "8"), ("485", "845"), ("0", "0")] {
        let root = model(
            &[2],
            &format!(r#" paint_color="{before}""#),
            &item(2, 128.0, 128.0),
        );
        // Slot 2 is always in use, so the solver always swaps the pair.
        let receipt = convert(
            &root,
            &objects_config(&[(2, 1), (9, 2)]),
            &project,
            None,
            &SHELF,
        )
        .unwrap();
        assert_eq!(receipt.mapped_slots[0].assigned_toolhead, 1);
        assert_eq!(receipt.mapped_slots[1].assigned_toolhead, 0);
        let (files, _) = output(&receipt);
        assert!(
            files[ROOT_MODEL].contains(&format!(r#"paint_color="{after}""#)),
            "{before}"
        );
        assert!(
            files[MODEL_SETTINGS]
                .contains(r#"<object id="2"><metadata key="extruder" value="2"/>"#)
        );
    }
}

#[test]
fn paint_codec_handles_extended_states_and_rejects_damage() {
    for raw in ["4", "8", "0C", "1C", "DC", "0", "", "485", "2C1C0C83"] {
        assert_eq!(transcode_paint(raw, Ok).unwrap(), raw);
    }
    let read = |raw: &str| {
        let mut slots = Vec::new();
        transcode_paint(raw, |slot| {
            slots.push(slot);
            Ok(1)
        })
        .map(|out| (slots, out))
    };
    assert_eq!(read("0C").unwrap(), (vec![3], "4".to_owned()));
    assert_eq!(read("2C").unwrap(), (vec![5], "4".to_owned()));
    // Zero padding after the tree is legal and is dropped.
    assert_eq!(read("08").unwrap(), (vec![2], "4".to_owned()));
    for bad in ["5", "C", "FC", "zz", "0C485", "88"] {
        assert!(read(bad).is_err(), "{bad}");
    }
}

#[test]
fn paint_without_a_head_is_an_error() {
    let xml = model(&[1], r#" paint_color="8""#, "");
    let err = remap_triangle_paint(&xml, &[mapping(1, 0)]).unwrap_err();
    assert!(err.contains("slot 2"), "{err}");

    // One triangle split four ways onto slots 2 to 5, inside an object on slot 1.
    let project = serde_json::json!({
        "filament_type": ["PLA", "PLA", "PLA", "PLA", "PLA"],
        "filament_colour": ["#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#00FFFF"]
    });
    let root = model(&[2], r#" paint_color="2C1C0C83""#, &item(2, 128.0, 128.0));
    let err = convert(&root, &objects_config(&[(2, 1)]), &project, None, &PRESERVE).unwrap_err();
    assert!(err.contains("5 filaments"), "{err}");
}

const FIVE_PLA: [&str; 5] = ["#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#00FFFF"];

const FIVE_COLOR_LAYERS: &str = r##"<custom_gcodes_per_layer><plate><plate_info id="1"/>
<layer top_z="2" type="2" extruder="2" color="#00FF00" extra="" gcode="tool_change"/>
<layer top_z="4" type="2" extruder="3" color="#0000FF" extra="" gcode="tool_change"/>
<layer top_z="6" type="2" extruder="4" color="#FFFF00" extra="" gcode="tool_change"/>
<layer top_z="8" type="2" extruder="5" color="#00FFFF" extra="" gcode="tool_change"/>
<mode value="MultiAsSingle"/></plate></custom_gcodes_per_layer>"##;

#[test]
fn fifth_layer_color_pauses_for_a_real_head_reload() {
    let project = serde_json::json!({
        "filament_type": ["PLA", "PLA", "PLA", "PLA", "PLA"], "filament_colour": FIVE_PLA
    });
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let receipt = convert(
        &root,
        &objects_config(&[(2, 1)]),
        &project,
        Some(FIVE_COLOR_LAYERS),
        &PRESERVE,
    )
    .unwrap();
    let fifth = receipt
        .mapped_slots
        .iter()
        .find(|m| m.source_slot == 5)
        .unwrap();
    // Head 1 finished first, at Z 2.
    assert_eq!(
        (fifth.assigned_toolhead, fifth.docked_reload_at_z_mm),
        (0, Some(8.0))
    );
    assert!(
        receipt
            .polymer_warnings
            .iter()
            .any(|w| w.contains("reload at Z 8.00 mm"))
    );

    let layers = output(&receipt).0.remove(LAYER_GCODE).unwrap();
    assert!(!layers.contains(r#"extruder="5""#));
    let pause = layers
        .find(r#"<layer top_z="8.000" type="4" extruder="1""#)
        .expect("reload pause");
    let swap = layers
        .find(r#"<layer top_z="8" type="2" extruder="1""#)
        .expect("remapped swap");
    assert!(pause < swap);
    assert!(layers[pause..swap].contains("RELOAD HEAD 1 (T0): load PLA #00FFFF (source slot 5)"));
    assert!(layers[pause..swap].contains("M400&#10;PAUSE"));
    assert_eq!(
        layers.matches("RELOAD HEAD 1").count(),
        2,
        "one row, in extra and gcode"
    );
}

#[test]
fn fifth_color_fails_closed_when_no_head_of_its_polymer_is_idle() {
    // Every slot also prints a full-height part, so no head is ever free.
    let project = serde_json::json!({
        "filament_type": ["PLA", "PLA", "PLA", "PLA", "PLA"], "filament_colour": FIVE_PLA
    });
    let root = model(
        &[2, 3],
        "",
        &(item(2, 100.0, 128.0) + &item(3, 160.0, 128.0)),
    );
    let config = r#"<config><object id="2"><part id="1" subtype="normal_part"><metadata key="extruder" value="1"/></part>
        <part id="2" subtype="normal_part"><metadata key="extruder" value="2"/></part></object>
        <object id="3"><part id="1" subtype="normal_part"><metadata key="extruder" value="3"/></part>
        <part id="2" subtype="normal_part"><metadata key="extruder" value="4"/></part></object></config>"#;
    let err = convert(&root, config, &project, Some(FIVE_COLOR_LAYERS), &PRESERVE).unwrap_err();
    assert!(
        err.contains("slot 5") && err.contains("5 filaments"),
        "{err}"
    );

    // An idle head of another polymer has the wrong temperatures for the reload.
    let project = serde_json::json!({
        "filament_type": ["PLA", "PLA", "PLA", "PLA", "PETG"], "filament_colour": FIVE_PLA
    });
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let config = objects_config(&[(2, 1)]);
    assert!(convert(&root, &config, &project, Some(FIVE_COLOR_LAYERS), &PRESERVE).is_err());
}

#[test]
fn layer_rows_are_classified_by_type_and_read_every_digit() {
    let xml = r#"<x><plate><layer top_z="1" type="1" extruder="1" gcode="M400 U1"/>
<layer top_z="2" type="0" extruder="1" gcode="M600"/>
<layer top_z="3" type="4" extruder="1" extra="M117 hi" gcode="M117 hi"/>
<layer top_z="4" gcode="M620 S10"/><layer top_z="5" gcode="M620 S255"/>
<layer top_z="6" type="2" extruder="3" gcode="tool_change"/></plate></x>"#;
    let swaps: Vec<_> = parse_layer_swaps(xml)
        .iter()
        .map(|s| (s.z, s.slot))
        .collect();
    assert_eq!(swaps, [(4.0, 11), (6.0, 3)]);

    let out = sanitize_layer_gcode_xml(
        "M620.1 E F523\nM620 S0A\nM621 S0A\nG1 X1\nM6200",
        &[mapping(1, 3)],
    );
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines[1], "T3");
    assert_eq!(lines[3..], ["G1 X1", "M6200"]);
    assert!(lines[0].starts_with(';') && lines[2].starts_with(';'));
}

#[test]
fn filament_tables_follow_their_filament_onto_the_heads() {
    let project = serde_json::json!({
        "filament_type": ["PETG", "PLA", "PLA", "TPU"],
        "filament_colour": ["#5F7D6E", "#181A1F", "#E5E2DC", "#1F2328"],
        "filament_settings_id": ["petg", "black", "white", "tpu"],
        "nozzle_temperature": ["255", "220", "221", "230"],
        "nozzle_temperature_initial_layer": ["250", "222", "223", "231"],
        "filament_flow_ratio": ["0.95", "0.98", "0.97", "1.0"],
        "fan_max_speed": ["40", "100", "90", "50"],
        "retraction_length": ["0.8"],
        "curr_bed_type": "Cool Plate", "cool_plate_temp": ["0", "35", "35", "30"]
    });
    let ids = [2, 3, 4, 5];
    let items: String = ids
        .iter()
        .map(|&id| item(id, 40.0 * id as f64, 100.0))
        .collect();
    let config = objects_config(&[(2, 1), (3, 2), (4, 3), (5, 4)]);
    let receipt = convert(&model(&ids, "", &items), &config, &project, None, &SHELF).unwrap();
    // PETG needs a 70 °C bed, which softens both PLA and TPU. Nothing else is wrong.
    assert_eq!(
        receipt.polymer_warnings.len(),
        2,
        "{:?}",
        receipt.polymer_warnings
    );
    assert!(
        receipt
            .polymer_warnings
            .iter()
            .all(|w| w.contains("no shared bed temperature"))
    );
    let (files, ps) = output(&receipt);
    assert_eq!(
        ps["filament_type"],
        serde_json::json!(["PLA", "PLA", "TPU", "PETG"])
    );
    assert_eq!(
        ps["nozzle_temperature"],
        serde_json::json!(["220", "221", "230", "255"])
    );
    assert_eq!(
        ps["nozzle_temperature_initial_layer"],
        serde_json::json!(["222", "223", "231", "250"])
    );
    assert_eq!(
        ps["filament_flow_ratio"],
        serde_json::json!(["0.98", "0.97", "1.0", "0.95"])
    );
    assert_eq!(
        ps["fan_max_speed"],
        serde_json::json!(["100", "90", "50", "40"])
    );
    assert_eq!(
        ps["filament_settings_id"],
        serde_json::json!(["black", "white", "tpu", "petg"])
    );
    // Printer tables are not per filament.
    assert_eq!(ps["retraction_length"], serde_json::json!(["0.8"]));
    for (id, head) in [(2, 4), (3, 1), (4, 2), (5, 3)] {
        let object = format!(r#"<object id="{id}"><metadata key="extruder" value="{head}"/>"#);
        assert!(files[MODEL_SETTINGS].contains(&object), "{object}");
    }
    let bed = receipt.reconciled_bed_temp_c.to_string();
    assert_eq!(ps["curr_bed_type"], "Textured PEI Plate");
    for key in [
        "cool_plate_temp",
        "eng_plate_temp",
        "hot_plate_temp",
        "textured_plate_temp",
        "textured_plate_temp_initial_layer",
    ] {
        assert_eq!(ps[key], serde_json::json!([bed, bed, bed, bed]), "{key}");
    }
    assert_eq!(ps["machine_pause_gcode"], "PAUSE");
    assert!(ps.get("pause_gcode").is_none());
}

#[test]
fn heads_without_a_matching_filament_get_their_own_nominal_temperature() {
    let project = serde_json::json!({
        "filament_type": ["PLA"], "filament_colour": ["#181A1F"], "nozzle_temperature": ["222"],
        "filament_settings_id": ["black"]
    });
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let receipt = convert(&root, &objects_config(&[(2, 1)]), &project, None, &SHELF).unwrap();
    let ps = output(&receipt).1;
    let nominal = |k: FilamentKind| k.nozzle_nominal_c().to_string();
    let expected = serde_json::json!([
        "222",
        "222",
        nominal(FilamentKind::TPU),
        nominal(FilamentKind::PETG)
    ]);
    assert_eq!(ps["nozzle_temperature"], expected);
    assert_eq!(ps["nozzle_temperature_initial_layer"], expected);
    assert_eq!(
        ps["filament_settings_id"],
        serde_json::json!(["black", "black", "Generic TPU", "Generic PETG"])
    );
}

#[test]
fn recentering_is_one_rigid_shift_for_parts_and_tower() {
    let project = serde_json::json!({
        "printable_area": ["0x0", "256x0", "256x256", "0x256"],
        "filament_type": ["PLA"], "filament_colour": ["#181A1F"],
        "wipe_tower_x": ["165"], "wipe_tower_y": "220.5"
    });
    let rotated = r#"<item objectid="2" transform="0.70710678 0.70710678 0 -0.70710678 0.70710678 0 0 0 1 2 250 3.5" printable="1"/>"#;
    let items = item(2, 60.0, 40.0)
        + &item(2, 60.0, 90.0)
        + &item(2, 220.0, 128.0)
        + rotated
        + r#"<item objectid="2"/>"#;
    let receipt = convert(
        &model(&[2], "", &items),
        &objects_config(&[(2, 1)]),
        &project,
        None,
        &SHELF,
    )
    .unwrap();
    let (files, ps) = output(&receipt);
    let root = &files[ROOT_MODEL];
    for at in [
        "67.0000 47.0000 0\"",
        "67.0000 97.0000 0\"",
        "227.0000 135.0000 0\"",
    ] {
        assert!(root.contains(at), "{at}");
    }
    // Rotation digits survive, and an item near the edge is not clamped.
    assert!(root.contains(
        r#"transform="0.70710678 0.70710678 0 -0.70710678 0.70710678 0 0 0 1 9.0000 257.0000 3.5" printable="1"/>"#
    ));
    assert!(root.contains(r#"<item objectid="2" transform="1 0 0 0 1 0 0 0 1 7.0000 7.0000 0"/>"#));
    assert_eq!(ps["wipe_tower_x"], serde_json::json!(["172.000"]));
    assert_eq!(ps["wipe_tower_y"], "227.500");
}

#[test]
fn native_u1_projects_are_not_shifted() {
    let project = serde_json::json!({
        "printer_model": "snapmaker_u1", "filament_type": ["PLA"], "wipe_tower_x": ["200"]
    });
    let root = model(&[2], "", &item(2, 100.0, 100.0));
    let receipt = convert(&root, &objects_config(&[(2, 1)]), &project, None, &SHELF).unwrap();
    let (files, ps) = output(&receipt);
    assert!(files[ROOT_MODEL].contains(r#"1 0 0 0 1 0 0 0 1 100 100 0"#));
    assert_eq!(ps["wipe_tower_x"], serde_json::json!(["200.000"]));
}

#[test]
fn each_plate_is_rebased_to_the_u1_pitch() {
    // Bambu pitch is 307.2 mm. Three plates use two columns, so plate 3 starts the second row.
    let items = item(2, 128.0, 128.0) + &item(2, 435.2, 100.0) + &item(2, 128.0, -179.2);
    let instances: String = (0..3)
        .map(|n| {
            format!(
                r#"<plate><metadata key="plater_id" value="{}"/><model_instance><metadata key="object_id" value="2"/><metadata key="instance_id" value="{n}"/></model_instance></plate>"#,
                n + 1
            )
        })
        .collect();
    let object = r#"<object id="2"><metadata key="extruder" value="1"/></object>"#;
    let project = serde_json::json!({ "filament_type": ["PLA"] });
    let listed = format!("<config>{object}{instances}</config>");
    // Without an instance list, the position decides the plate.
    let unlisted =
        format!("<config>{object}<plate></plate><plate></plate><plate></plate></config>");
    for config in [listed, unlisted] {
        let receipt = convert(&model(&[2], "", &items), &config, &project, None, &SHELF).unwrap();
        assert_eq!(receipt.plate_count, 3);
        let root = output(&receipt).0.remove(ROOT_MODEL).unwrap();
        for at in [
            "135.0000 135.0000 0",
            "459.0000 107.0000 0",
            "135.0000 -189.0000 0",
        ] {
            assert!(root.contains(at), "{at}");
        }
        let offsets = crate::bambu_xml::build_item_plate_offsets_mm(
            &root,
            &config,
            r#"{"printer_model":"Snapmaker U1"}"#,
        );
        assert_eq!(offsets, [[0.0, 0.0], [324.0, 0.0], [0.0, -324.0]]);
    }
}

#[test]
fn unused_slots_take_no_head_and_do_not_cool_the_bed() {
    let project = serde_json::json!({
        "filament_type": ["ABS", "PLA", "PLA", "PLA"],
        "filament_colour": ["#FF0000", "#00FF00", "#0000FF", "#FFFF00"]
    });
    let root = model(
        &[2, 3],
        "",
        &(item(2, 100.0, 128.0) + &item(3, 160.0, 128.0)),
    );
    let receipt = convert(
        &root,
        &objects_config(&[(2, 1), (3, 1)]),
        &project,
        None,
        &PRESERVE,
    )
    .unwrap();
    assert_eq!(receipt.mapped_slots.len(), 1);
    assert_eq!(
        receipt.reconciled_bed_temp_c,
        FilamentKind::ABS.bed_target_c()
    );
    assert!(
        receipt.polymer_warnings.is_empty(),
        "{:?}",
        receipt.polymer_warnings
    );

    // Both polymers in use have no bed temperature in common.
    let receipt = convert(
        &root,
        &objects_config(&[(2, 1), (3, 2)]),
        &project,
        None,
        &PRESERVE,
    )
    .unwrap();
    assert!(
        receipt
            .polymer_warnings
            .iter()
            .any(|w| w.contains("no shared bed temperature"))
    );
}

#[test]
fn unknown_polymer_is_refused_only_when_used() {
    let project = serde_json::json!({ "filament_type": ["PLA", "PP"] });
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    assert!(convert(&root, &objects_config(&[(2, 1)]), &project, None, &SHELF).is_ok());
    let err = convert(&root, &objects_config(&[(2, 2)]), &project, None, &SHELF).unwrap_err();
    assert!(err.contains("'PP'"), "{err}");
}

#[test]
fn inherited_extruder_zero_stays_zero() {
    let project = serde_json::json!({
        "filament_type": ["PLA", "PLA", "PLA"],
        "filament_colour": ["#FF0000", "#00FF00", "#E5E2DC"]
    });
    let config = r#"<config><object id="2"><metadata key="extruder" value="3"/>
<part id="1" subtype="normal_part"><metadata key="extruder" value="0"/></part>
<part id="5" subtype="modifier_part"><metadata key="extruder" value="0"/></part>
<part id="6" subtype="negative_part"><metadata key="extruder" value="1"/></part></object></config>"#;
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let receipt = convert(&root, config, &project, None, &SHELF).unwrap();
    // Only slot 3 extrudes. The negative volume's slot 1 prints nothing.
    assert_eq!(receipt.mapped_slots.len(), 1);
    assert_eq!(receipt.mapped_slots[0].source_slot, 3);
    let settings = output(&receipt).0.remove(MODEL_SETTINGS).unwrap();
    assert!(settings.contains(r#"<object id="2"><metadata key="extruder" value="2"/>"#));
    assert_eq!(settings.matches(r#"key="extruder" value="0""#).count(), 3);
}

#[test]
fn zero_gap_support_uses_only_the_interface_and_respects_model_polymers() {
    let root = model(
        &[2, 3],
        "",
        &(item(2, 100.0, 128.0) + &item(3, 160.0, 128.0)),
    );
    let project = serde_json::json!({
        "enable_support": "1", "support_filament": "0",
        "filament_type": ["PLA", "PETG"], "filament_colour": ["#181A1F", "#5F7D6E"]
    });
    let receipt = convert(
        &root,
        &objects_config(&[(2, 1), (3, 1)]),
        &project,
        None,
        &PROMOTE,
    )
    .unwrap();
    let ps = output(&receipt).1;
    assert!(receipt.summary.contains("T3 0mm zero-scar support"));
    assert_eq!(ps["support_interface_filament"], "4");
    assert_eq!(ps["support_filament"], "0");
    assert_eq!(ps["support_top_z_distance"], "0");

    // Head 4 also prints PETG model regions, which a zero-gap PETG interface would weld to.
    let receipt = convert(
        &root,
        &objects_config(&[(2, 1), (3, 2)]),
        &project,
        None,
        &PROMOTE,
    )
    .unwrap();
    let ps = output(&receipt).1;
    assert!(!receipt.summary.contains("zero-scar support"));
    assert_eq!(ps["enable_support"], "1");
    assert!(ps.get("support_interface_filament").is_none());
    assert!(ps.get("support_top_z_distance").is_none());
}

/// Converts with both support switches on and the given material on each head.
fn convert_easy_peel(
    root: &str,
    settings: &str,
    project: &Value,
    loadout: [FilamentKind; 4],
) -> (BambuConvertReport, BTreeMap<String, String>, Value) {
    let mut profile = PrinterProfile::snapmaker_u1();
    let mut heads = profile.effective_toolheads();
    for (head, kind) in heads.iter_mut().zip(loadout) {
        head.filament = kind;
        head.max_volumetric_flow_mm3_s = kind.max_safe_flow_mm3_s(head.nozzle_diameter_um);
    }
    profile.toolheads = Some(heads);
    let project = project.to_string();
    let input = write_pkzip_stored_bytes(&[
        (ROOT_MODEL, root.as_bytes()),
        (MODEL_SETTINGS, settings.as_bytes()),
        (PROJECT_SETTINGS, project.as_bytes()),
    ]);
    let opts = BambuConvertOptions {
        enable_supports: true,
        zero_scar_supports: true,
        ..Default::default()
    };
    let receipt = convert_bambu_3mf_to_u1(&input, &profile, &opts).unwrap();
    let (files, ps) = output(&receipt);
    (receipt, files, ps)
}

#[test]
fn supports_off_project_turns_on_easy_peel_from_a_free_head() {
    use FilamentKind::{PETG, PLA, TPU};
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    // The object opts out by itself, and stale selectors name a filament nothing prints.
    let config = r#"<config><object id="2"><metadata key="extruder" value="1"/><metadata key="enable_support" value="0"/><metadata key="support_top_z_distance" value="0.3"/><metadata key="wall_loops" value="4"/></object></config>"#;
    let project = serde_json::json!({
        "enable_support": "0", "support_type": "tree(manual)", "support_filament": "2",
        "support_interface_bottom_layers": "0",
        "prime_tower_brim_width": "2", "elefant_foot_compensation": "0.15",
        "filament_type": ["PLA", "PLA"], "filament_colour": ["#181A1F", "#FFFFFF"]
    });
    let (receipt, files, ps) = convert_easy_peel(&root, config, &project, [PLA, PETG, PLA, TPU]);
    assert_eq!(receipt.mapped_slots.len(), 1);
    let model_head = receipt.mapped_slots[0].assigned_toolhead + 1;
    let status = receipt.release_support.unwrap();
    assert!(status.applied, "{}", status.reason);
    assert_eq!(
        (status.head, status.material.as_deref()),
        (Some(2), Some("PETG"))
    );
    for key in ["nozzle_temperature", "nozzle_temperature_initial_layer"] {
        assert_eq!(ps[key][1], "240");
    }
    assert!(receipt.support_status.active);
    for (key, value) in [
        ("enable_support", "1"),
        ("support_type", "normal(auto)"),
        ("support_threshold_angle", "45"),
        ("support_filament", model_head.to_string().as_str()),
        ("support_interface_filament", "2"),
        ("support_top_z_distance", "0"),
        ("support_bottom_z_distance", "0"),
        ("support_interface_top_layers", "2"),
        ("support_interface_bottom_layers", "2"),
        ("support_interface_spacing", "0"),
        ("independent_support_layer_height", "0"),
        ("enable_prime_tower", "1"),
        ("wipe_tower_filament", model_head.to_string().as_str()),
        ("prime_tower_wall_extruder", model_head.to_string().as_str()),
        ("prime_tower_brim_width", "8"),
        ("wipe_tower_wall_type", "rib"),
        ("elefant_foot_compensation", "0"),
        ("wipe_tower_no_sparse_layers", "0"),
    ] {
        assert_eq!(ps[key], value, "{key}");
    }
    assert_eq!(
        ps["filament_type"],
        serde_json::json!(["PLA", "PETG", "PLA", "TPU"])
    );
    assert_eq!(
        ps["hot_plate_temp"],
        serde_json::json!(["60", "60", "60", "60"])
    );
    let settings = &files[MODEL_SETTINGS];
    assert!(!settings.contains("enable_support") && !settings.contains("support_top_z_distance"));
    assert!(settings.contains(r#"key="wall_loops" value="4""#));
}

#[test]
fn easy_peel_on_source_supports_never_leaves_a_bare_zero_gap_below() {
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let project = serde_json::json!({
        "enable_support": "1", "support_interface_bottom_layers": "0",
        "filament_type": ["PLA"], "filament_colour": ["#181A1F"]
    });
    let receipt = convert(&root, &objects_config(&[(2, 1)]), &project, None, &PROMOTE).unwrap();
    let ps = output(&receipt).1;
    assert!(receipt.release_support.unwrap().applied);
    assert_eq!(ps["support_bottom_z_distance"], "0");
    assert_eq!(ps["support_interface_bottom_layers"], "2");
    assert_eq!(ps["independent_support_layer_height"], "0");
}

#[test]
fn easy_peel_never_takes_a_model_head_or_fakes_success() {
    use FilamentKind::{PETG, PLA};
    let project = serde_json::json!({
        "enable_support": "0", "support_top_z_distance": "0",
        "filament_type": ["PLA", "PLA", "PLA", "PLA"],
        "filament_colour": ["#FF0000", "#00FF00", "#0000FF", "#FFFF00"]
    });
    let ids = [2, 3, 4, 5];
    let items: String = ids
        .iter()
        .map(|&id| item(id, 40.0 * id as f64, 100.0))
        .collect();
    let full = objects_config(&[(2, 1), (3, 2), (4, 3), (5, 4)]);
    let (receipt, _, ps) = convert_easy_peel(&model(&ids, "", &items), &full, &project, [PLA; 4]);
    let status = receipt.release_support.unwrap();
    assert!(!status.applied && status.head.is_none());
    assert_eq!(
        status.reason,
        "All four heads are already in use by this model."
    );
    assert_eq!(ps["enable_support"], "1");
    assert_eq!(ps["support_interface_filament"], "0");
    // The source's zero gap would weld a same-material support to the part.
    assert_eq!(ps["support_top_z_distance"], "0.2");

    // PETG is loaded and free, but the model prints PETG too.
    let project = serde_json::json!({
        "filament_type": ["PLA", "PETG"], "filament_colour": ["#181A1F", "#5F7D6E"]
    });
    let root = model(
        &[2, 3],
        "",
        &(item(2, 100.0, 128.0) + &item(3, 160.0, 128.0)),
    );
    let config = objects_config(&[(2, 1), (3, 2)]);
    let (receipt, _, _) = convert_easy_peel(&root, &config, &project, [PLA, PETG, PETG, PLA]);
    let status = receipt.release_support.unwrap();
    assert!(!status.applied);
    assert!(
        status.reason.starts_with("Load PVA on an unused head"),
        "{}",
        status.reason
    );
}

#[test]
fn f01_zero_gap_same_polymer_supports_are_never_exported() {
    use FilamentKind::PLA;
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let welds = |r: &BambuTranspileReceipt| {
        r.polymer_warnings
            .iter()
            .filter(|w| w.contains("would fuse"))
            .count()
    };
    // The contact layers follow the model, or name a second spool of the same polymer.
    for interface in ["0", "2"] {
        let project = serde_json::json!({
            "enable_support": "1", "support_interface_filament": interface,
            "support_top_z_distance": "0", "support_bottom_z_distance": 0,
            "filament_type": ["PLA", "PLA"], "filament_colour": ["#181A1F", "#E5E2DC"]
        });
        let receipt =
            convert(&root, &objects_config(&[(2, 1)]), &project, None, &PRESERVE).unwrap();
        let ps = output(&receipt).1;
        assert_eq!(ps["support_top_z_distance"], "0.2", "interface {interface}");
        assert_eq!(
            ps["support_bottom_z_distance"], "0.2",
            "interface {interface}"
        );
        assert_eq!(welds(&receipt), 1, "{:?}", receipt.polymer_warnings);
        assert!(!receipt.support_status.active);
    }

    // Some Bambu projects name a dedicated support spool while declaring both slots as PLA.
    for (flag, name) in [
        ("1", "Dedicated filament"),
        ("0", "Bambu Support For PLA @BBL X1C"),
    ] {
        let project = serde_json::json!({
            "enable_support": "1", "support_interface_filament": "2",
            "support_top_z_distance": "0", "support_bottom_z_distance": "0.35",
            "filament_type": ["PLA", "PLA"], "filament_colour": ["#181A1F", "#E5E2DC"],
            "filament_settings_id": ["Generic PLA", name], "filament_is_support": ["0", flag]
        });
        let receipt =
            convert(&root, &objects_config(&[(2, 1)]), &project, None, &PRESERVE).unwrap();
        let ps = output(&receipt).1;
        assert_eq!(ps["support_top_z_distance"], "0.2");
        assert_eq!(ps["support_bottom_z_distance"], "0.35");
        assert_eq!(ps["filament_settings_id"][1], name);
        assert_eq!(ps["filament_is_support"][1], flag);
        assert_eq!(welds(&receipt), 0);
        assert!(
            receipt
                .polymer_warnings
                .iter()
                .any(|w| w.contains("Head 2 is marked as support material")
                    && w.contains("Zero support gaps were raised to 0.2 mm."))
        );
    }

    // The same weld asked for as easy peel, with only PLA loaded.
    let mut profile = PrinterProfile::snapmaker_u1();
    let mut heads = profile.effective_toolheads();
    for head in &mut heads {
        head.filament = PLA;
    }
    profile.toolheads = Some(heads);
    let project = serde_json::json!({
        "enable_support": "1", "support_top_z_distance": "0", "support_bottom_z_distance": "0",
        "filament_type": ["PLA"], "filament_colour": ["#181A1F"]
    })
    .to_string();
    let input = write_pkzip_stored_bytes(&[
        (ROOT_MODEL, root.as_bytes()),
        (MODEL_SETTINGS, objects_config(&[(2, 1)]).as_bytes()),
        (PROJECT_SETTINGS, project.as_bytes()),
    ]);
    let receipt = transpile_bambu_3mf_to_u1(&input, &profile, &PROMOTE).unwrap();
    assert!(!receipt.release_support.as_ref().unwrap().applied);
    assert_eq!(output(&receipt).1["support_top_z_distance"], "0.2");
    assert_eq!(welds(&receipt), 1);

    // One object asks for the weld by itself.
    let config = r#"<config><object id="2"><metadata key="extruder" value="1"/><metadata key="support_top_z_distance" value="0"/></object></config>"#;
    let project = serde_json::json!({
        "enable_support": "1", "support_top_z_distance": "0.2",
        "filament_type": ["PLA"], "filament_colour": ["#181A1F"]
    });
    let receipt = convert(&root, config, &project, None, &PRESERVE).unwrap();
    let settings = output(&receipt).0.remove(MODEL_SETTINGS).unwrap();
    assert!(
        settings.contains(r#"key="support_top_z_distance" value="0.2""#),
        "{settings}"
    );
    assert_eq!(welds(&receipt), 1);
}

#[test]
fn preserved_petg_release_clamps_both_temperatures_only_on_fresh_export() {
    let input = include_bytes!("../../../fixtures/peel_test/peel_test_B_petg_release.3mf");
    let receipt =
        transpile_bambu_3mf_to_u1(input, &PrinterProfile::snapmaker_u1(), &PRESERVE).unwrap();
    let ps = output(&receipt).1;
    assert_eq!(ps["support_interface_filament"], "2");
    assert_eq!(ps["support_top_z_distance"], "0");
    for key in ["nozzle_temperature", "nozzle_temperature_initial_layer"] {
        assert_eq!(ps[key][1], "240");
        assert_eq!(ps[key][0], "215");
    }
}

#[test]
fn f01_authored_release_interface_of_another_polymer_keeps_its_zero_gap() {
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let filaments = |mut project: Value| {
        project["enable_support"] = "1".into();
        project["filament_type"] = serde_json::json!(["PLA", "PETG"]);
        project["filament_colour"] = serde_json::json!(["#181A1F", "#5F7D6E"]);
        project["nozzle_temperature"] = serde_json::json!(["215", "235"]);
        project["nozzle_temperature_initial_layer"] = serde_json::json!(["215", "251"]);
        project
    };
    let global = filaments(serde_json::json!({
        "support_interface_filament": "2",
        "support_top_z_distance": "0", "support_bottom_z_distance": "0"
    }));
    let receipt = convert(&root, &objects_config(&[(2, 1)]), &global, None, &PRESERVE).unwrap();
    let ps = output(&receipt).1;
    assert_eq!(ps["support_top_z_distance"], "0");
    assert_eq!(ps["nozzle_temperature"][1], "240");
    assert_eq!(ps["nozzle_temperature_initial_layer"][1], "251");
    assert!(
        receipt.polymer_warnings.is_empty(),
        "{:?}",
        receipt.polymer_warnings
    );

    // The same choice made on the object, with ordinary project settings.
    let config = r#"<config><object id="2"><metadata key="extruder" value="1"/><metadata key="support_interface_filament" value="2"/><metadata key="support_top_z_distance" value="0"/></object></config>"#;
    let project = filaments(serde_json::json!({ "support_top_z_distance": "0.2" }));
    let receipt = convert(&root, config, &project, None, &PRESERVE).unwrap();
    let (files, ps) = output(&receipt);
    assert_eq!(ps["nozzle_temperature"][1], "240");
    assert_eq!(ps["nozzle_temperature_initial_layer"][1], "251");
    let settings = &files[MODEL_SETTINGS];
    assert!(
        settings.contains(r#"key="support_top_z_distance" value="0""#),
        "{settings}"
    );
    assert!(
        receipt.polymer_warnings.is_empty(),
        "{:?}",
        receipt.polymer_warnings
    );

    // A normal air gap does not turn a PETG donor into a release interface.
    let mut spaced = global;
    spaced["support_top_z_distance"] = "0.2".into();
    spaced["support_bottom_z_distance"] = "0.2".into();
    let receipt = convert(&root, &objects_config(&[(2, 1)]), &spaced, None, &PRESERVE).unwrap();
    assert_eq!(output(&receipt).1["nozzle_temperature"][1], "235");
}

#[test]
fn f02_easy_peel_is_not_applied_when_walls_or_infill_use_the_interface_head() {
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let project = |key: &str, slot: &str| {
        let mut project = serde_json::json!({
            "enable_support": "1", "support_interface_filament": "2",
            "filament_type": ["PLA", "PETG"], "filament_colour": ["#181A1F", "#5F7D6E"]
        });
        project[key] = slot.into();
        project
    };
    let config = objects_config(&[(2, 1)]);
    for (key, name) in [
        ("wall_filament", "wall filament"),
        ("sparse_infill_filament", "sparse infill filament"),
        ("solid_infill_filament", "solid infill filament"),
    ] {
        let receipt = convert(&root, &config, &project(key, "2"), None, &PROMOTE).unwrap();
        let status = receipt.release_support.as_ref().unwrap();
        assert!(!status.applied && status.head.is_none(), "{key}");
        assert!(status.reason.contains(name), "{}", status.reason);
        assert!(receipt.polymer_warnings.contains(&status.reason), "{key}");
        assert!(!receipt.support_status.active, "{key}");
        assert!(
            !receipt.summary.contains("zero-scar support"),
            "{}",
            receipt.summary
        );
        let ps = output(&receipt).1;
        assert_eq!(ps["support_top_z_distance"], "0.2", "{key}");
        assert_eq!(ps["support_bottom_z_distance"], "0.2", "{key}");

        // The same selector on the model's own head is no conflict.
        let receipt = convert(&root, &config, &project(key, "1"), None, &PROMOTE).unwrap();
        assert!(receipt.release_support.as_ref().unwrap().applied, "{key}");
        assert_eq!(output(&receipt).1["support_top_z_distance"], "0", "{key}");
    }
}

#[test]
fn support_free_two_plate_pla_tpu_stays_support_free_with_zero_purge_savings() {
    let root = model(
        &[2, 4],
        "",
        &(item(2, 120.0, 120.0) + &item(4, 420.0, 120.0)),
    );
    let config = r#"<?xml version="1.0" encoding="UTF-8"?><config>
  <object id="2"><metadata key="extruder" value="1"/></object>
  <object id="4"><metadata key="extruder" value="2"/></object>
  <plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="2"/><metadata key="instance_id" value="0"/></model_instance></plate>
  <plate><metadata key="plater_id" value="2"/><model_instance><metadata key="object_id" value="4"/><metadata key="instance_id" value="0"/></model_instance></plate>
</config>"#;
    let project = serde_json::json!({
        "printer_model": "Bambu Lab AMS Host",
        "enable_support": "0", "support_filament": "1", "support_top_z_distance": "0.2",
        "filament_type": ["PLA", "TPU"],
        "filament_colour": ["#52B3CF", "#171717"]
    });
    let receipt = convert(&root, config, &project, None, &PROMOTE).unwrap();
    assert_eq!(receipt.plate_count, 2);
    assert!(!receipt.summary.contains("zero-scar support"));
    let ps = output(&receipt).1;
    assert_eq!(ps["enable_support"], "0");
    assert_eq!(ps["enable_prime_tower"], "0");
    assert!(ps.get("support_filament").is_none());
    assert!(ps.get("support_interface_filament").is_none());
    assert!(ps.get("support_top_z_distance").is_none());
}

#[test]
fn height_range_slots_are_used_and_remapped() {
    let xml = r#"<objects><object id="1"><range min_z="0" max_z="2"><option opt_key="extruder">2</option><option opt_key="layer_height">0.2</option><option opt_key="extruder">0</option></range></object></objects>"#;
    let out = map_height_range_slots(xml, |slot| slot + 1);
    assert_eq!(out, xml.replace(">2<", ">3<"));
}

#[test]
fn polymers_match_whole_tokens() {
    use FilamentKind::*;
    for (raw, kind) in [
        ("PCTG", PETG),
        ("PC", PC),
        ("PC-ABS", PC),
        ("PETG-CF", PETGCF),
        ("PETG_CF", PETGCF),
        ("PETGCF", PETGCF),
        ("PETG", PETG),
        ("ABS", ABS),
        ("ABS-GF", ABS),
        ("ASA Aero", ASA),
        ("PLA-CF", PLA),
        ("PLA+", PLA),
        ("Bambu PLA Basic", PLA),
        ("TPU95A", TPU),
        ("TPU 95A", TPU),
        ("PA6-CF", PA),
        ("PAHT-CF", PA),
        ("Nylon", PA),
        ("PVA", PVA),
        ("PEBA", PEBA),
    ] {
        assert_eq!(try_parse_filament_kind(raw), Some(kind), "{raw}");
    }
    for raw in ["PP", "PET-CF", "HIPS", "SPACE", ""] {
        assert_eq!(try_parse_filament_kind(raw), None, "{raw}");
    }
}

#[test]
fn polymer_match_outranks_a_perfect_color() {
    let mut u1 = PrinterProfile::snapmaker_u1();
    let mut heads = u1.effective_toolheads();
    heads[0].filament = FilamentKind::PLA;
    heads[0].color_hex = "#000000".into();
    heads[1].filament = FilamentKind::PETG;
    heads[1].color_hex = "#FFFFFF".into();
    heads[2].loaded = false;
    heads[3].loaded = false;
    u1.toolheads = Some(heads);
    let white_pla = SourceSlot {
        slot: 1,
        material: "PLA".into(),
        color_hex: "#FFFFFF".into(),
        z_range_mm: [0.0, 10.0],
    };
    let mapped = solve_u1_slot_mapping(&[white_pla], &u1).unwrap();
    assert_eq!(mapped[0].assigned_toolhead, 0);
    assert_eq!(mapped[0].u1_material, "PLA");
}

#[test]
fn m620_s255_and_s10_are_not_corrupted_by_prefix_replace() {
    let slots = [mapping(1, 0), mapping(2, 1)];
    let xml = r#"<layer gcode="M620 S255&#10;M620 S10&#10;M620 S1&#10;M620 S0A"/>"#;
    let out = sanitize_layer_gcode_xml(xml, &slots);
    assert!(!out.contains("T155") && !out.contains("T00"));
    assert!(out.contains("T1&#10;T0"));
}

#[test]
fn u1_adhesion_and_tighter_donor_limits() {
    for (label, expected) in [
        ("PLA", "100"),
        ("PVA", "100"),
        ("HIPS", "100"),
        ("ABS", "200"),
        ("ASA", "200"),
        ("PETG", "300"),
        ("PETG-CF", "300"),
        ("PC", "400"),
        ("PA", "500"),
        ("TPU", "600"),
    ] {
        assert_eq!(crate::adhesion_category(label), Some(expected));
    }
    let project = serde_json::json!({
        "filament_type":["PETG","TPU95A"],
        "filament_adhesiveness_category":["100"],
        "filament_settings_id":["Generic PETG","Generic TPU"],
        "filament_max_volumetric_speed":["8.125","35"]
    });
    let root = model(&[1, 2], "", &(item(1, 60., 60.) + &item(2, 110., 110.)));
    let r = convert(
        &root,
        &objects_config(&[(1, 1), (2, 2)]),
        &project,
        None,
        &SHELF,
    )
    .unwrap();
    let (_, ps) = output(&r);
    assert_eq!(ps["printer_settings_id"], "Snapmaker U1 (0.4 nozzle)");
    assert_eq!(
        ps["filament_adhesiveness_category"],
        serde_json::json!(["100", "100", "600", "300"])
    );
    assert_eq!(ps["filament_max_volumetric_speed"][3], "8.125");
    assert_eq!(ps["filament_max_volumetric_speed"][2], "3.2");
}

#[test]
fn plain_assembly_centers_world_bounds_and_lifts_without_changing_spacing() {
    let items = r#"<item objectid="1" transform="1 0 0 0 1 0 0 0 1 -90 -10 -11"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 -60 -10 -4"/>"#;
    let root = model(&[1, 2], "", items);
    let input = write_pkzip_stored_bytes(&[(ROOT_MODEL, root.as_bytes())]);
    let receipt =
        transpile_bambu_3mf_to_u1(&input, &PrinterProfile::snapmaker_u1(), &PRESERVE).unwrap();
    assert!(receipt.auto_centered);
    let parts = crate::mesh3mf::load_3mf_parts_from_bytes(&receipt.output_bytes).unwrap();
    assert_eq!(parts[0].aabb_min, [110., 125., 0.]);
    assert_eq!(parts[1].aabb_max, [160., 145., 19.]);
}

#[test]
fn plain_near_origin_moves_but_placed_or_oversize_models_stay_put() {
    for (x, width, expected) in [(0., 20., 125.), (60., 20., 60.), (-50., 280., -50.)] {
        let xml = model(&[1], "", &item(1, x, x)).replace(r#"x="20""#, &format!(r#"x="{width}""#));
        let bytes = write_pkzip_stored_bytes(&[(ROOT_MODEL, xml.as_bytes())]);
        let receipt =
            transpile_bambu_3mf_to_u1(&bytes, &PrinterProfile::snapmaker_u1(), &PRESERVE).unwrap();
        let parts = crate::mesh3mf::load_3mf_parts_from_bytes(&receipt.output_bytes).unwrap();
        assert_eq!(parts[0].aabb_min[0], expected);
        assert_eq!(receipt.auto_centered, x != expected);
    }
}

#[test]
fn bridge_has_one_pla_body_and_a_switchable_petg_interface() {
    let input = crate::generate_showcase_support_3mf();
    let original = inspect_3mf_zip(&input).unwrap();
    let settings: Value = serde_json::from_str(&original[PROJECT_SETTINGS]).unwrap();
    assert_eq!(settings["enable_support"], "1");
    assert_eq!(settings["filament_type"][3], "PETG");
    for promote in [false, true] {
        let opts = BambuTranspileOptions {
            promote_zero_scar_support: promote,
            ..PRESERVE
        };
        let receipt =
            transpile_bambu_3mf_to_u1(&input, &PrinterProfile::snapmaker_u1(), &opts).unwrap();
        let parts = crate::mesh3mf::load_3mf_parts_from_bytes(&receipt.output_bytes).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].extruder, 1);
        assert!((parts[0].volume_cm3 - 25.92).abs() < 1e-6);
        assert!(receipt.support_status.eligible);
        assert_eq!(receipt.support_status.active, promote);
        assert_eq!(
            receipt.support_status.interface_extruder,
            promote.then_some(4)
        );
        let files = inspect_3mf_zip(&receipt.output_bytes).unwrap();
        let ps: Value = serde_json::from_str(&files[PROJECT_SETTINGS]).unwrap();
        assert_eq!(ps["support_top_z_distance"] == "0", promote);
    }
}

#[test]
fn orca_safety_sanitizes_sparse_tower_negative_counts_and_zero_filament_picks() {
    let project = serde_json::json!({
        "filament_type": ["PLA", "PETG"],
        "filament_colour": ["#111111", "#2244AA"],
        "enable_support": "1",
        "wipe_tower_no_sparse_layers": "1",
        "prime_tower_brim_width": "-1",
        "tree_support_wall_count": "-1",
        "wall_filament": "0",
        "sparse_infill_filament": "0",
        "solid_infill_filament": "0",
        "support_filament": "0",
        "support_interface_filament": "0"
    });
    // Put wall_filament="0" BEFORE extruder="2" on object 2 to verify order-independent inheritance.
    let cfg = r#"<config>
      <object id="1">
        <metadata key="extruder" value="1"/>
        <metadata key="wall_filament" value="0"/>
      </object>
      <object id="2">
        <metadata key="wall_filament" value="0"/>
        <metadata key="sparse_infill_filament" value="0"/>
        <metadata key="solid_infill_filament" value="0"/>
        <metadata key="support_filament" value="0"/>
        <metadata key="extruder" value="2"/>
      </object>
    </config>"#;
    let root = model(&[1, 2], "", &(item(1, 60., 60.) + &item(2, 110., 110.)));
    let r = convert(&root, cfg, &project, None, &PRESERVE).unwrap();
    let (files, ps) = output(&r);
    assert_eq!(ps["wipe_tower_no_sparse_layers"], "0");
    assert_eq!(ps["prime_tower_brim_width"], "8");
    assert_eq!(ps["tree_support_wall_count"], "0");
    assert_eq!(ps["wall_filament"], "1");
    assert_eq!(ps["sparse_infill_filament"], "1");
    assert_eq!(ps["solid_infill_filament"], "1");
    assert_eq!(ps["support_filament"], "0");
    let xml = &files[MODEL_SETTINGS];
    let obj2_start = xml.find(r#"id="2""#).expect("object 2 present");
    let obj2 = &xml[obj2_start..];
    assert!(
        obj2.contains(r#"key="wall_filament" value="2""#),
        "obj2={obj2}"
    );
    assert!(
        obj2.contains(r#"key="sparse_infill_filament" value="2""#),
        "obj2={obj2}"
    );
    assert!(
        obj2.contains(r#"key="solid_infill_filament" value="2""#),
        "obj2={obj2}"
    );
    assert!(
        obj2.contains(r#"key="support_filament" value="0""#),
        "obj2={obj2}"
    );
}

#[test]
fn donor_temperatures_and_pressure_advance_stay_within_material_limits() {
    let project = serde_json::json!({
        "filament_type": ["PLA"], "filament_colour": ["#181A1F"],
        "nozzle_temperature": ["258"], "nozzle_temperature_initial_layer": ["160"],
        "pressure_advance": ["0.400"], "enable_pressure_advance": ["1"],
        "elefant_foot_compensation": "0.2"
    });
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let receipt = convert(&root, &objects_config(&[(2, 1)]), &project, None, &SHELF).unwrap();
    let ps = output(&receipt).1;
    assert_eq!(ps["nozzle_temperature"][0], "245");
    assert_eq!(ps["nozzle_temperature_initial_layer"][0], "185");
    assert!(ps.get("pressure_advance").is_none() && ps.get("enable_pressure_advance").is_none());
    assert_eq!(ps["elefant_foot_compensation"], "0");
    assert_eq!(ps["wipe_tower_wall_type"], "rib");
}

#[test]
fn convert_and_split_agree_on_every_bed_window() {
    let kinds = ["PLA", "PETG", "PETG-CF", "TPU", "ABS", "PA", "PC", "PVA"];
    let root = model(
        &[2, 3],
        "",
        &(item(2, 100.0, 128.0) + &item(3, 160.0, 128.0)),
    );
    let config = objects_config(&[(2, 1), (3, 2)]);
    for a in kinds {
        for b in kinds {
            let project = serde_json::json!({
                "filament_type": [a, b, a, a], "filament_colour": ["#FF0000", "#00FF00"]
            });
            let receipt = convert(&root, &config, &project, None, &PRESERVE).unwrap();
            let warned = receipt
                .polymer_warnings
                .iter()
                .any(|w| w.contains("no shared bed temperature"));
            let polymers = crate::detect_polymers_from_3mf(&receipt.output_bytes);
            let split = crate::split_3mf_by_bed_temp(&receipt.output_bytes, polymers, 0.4).unwrap();
            assert_eq!(
                warned, split.report.needs_split,
                "{a} + {b}: {:?}",
                receipt.polymer_warnings
            );
        }
    }
    let project = serde_json::json!({ "filament_type": ["PETG-CF", "TPU"] });
    let receipt = convert(&root, &config, &project, None, &PRESERVE).unwrap();
    let warning = receipt.polymer_warnings.join("\n");
    assert!(warning.contains("PETG-CF (bed 70 to 85 °C)"), "{warning}");
    assert!(warning.contains("TPU (bed 40 to 65 °C)"), "{warning}");
}

#[test]
fn slot_heights_use_file_units_and_every_transform() {
    let project = serde_json::json!({ "filament_type": ["PLA"] });
    let config = objects_config(&[(2, 1)]);
    let top = |root: &str| {
        convert(root, &config, &project, None, &SHELF)
            .unwrap()
            .mapped_slots[0]
            .z_range_mm[1]
    };
    let flat = model(&[2], "", &item(2, 128.0, 128.0));
    for (unit, mm) in [
        ("millimeter", 12.0),
        ("centimeter", 120.0),
        ("inch", 304.8),
        ("meter", 12_000.0),
        ("foot", 3_657.6),
    ] {
        let root = flat.replace(r#"unit="millimeter""#, &format!(r#"unit="{unit}""#));
        assert!((top(&root) - mm).abs() < 1e-6, "{unit}: {}", top(&root));
    }
    let placed = |transform: &str| {
        model(
            &[2],
            "",
            &format!(r#"<item objectid="2" transform="{transform}"/>"#),
        )
    };
    // Scaled in Z, then turned on its side so that a 20 mm edge points up.
    assert!((top(&placed("1 0 0 0 1 0 0 0 2.5 128 128 0")) - 30.0).abs() < 1e-6);
    assert!((top(&placed("0 0 1 0 1 0 -1 0 0 128 128 0")) - 20.0).abs() < 1e-6);
    // Two copies: the taller one sets the height.
    let two = r#"<item objectid="2"/><item objectid="2" transform="1 0 0 0 1 0 0 0 3 60 60 0"/>"#;
    assert!((top(&model(&[2], "", two)) - 36.0).abs() < 1e-6);
}

#[test]
fn convert_and_the_bridge_share_one_post_process_rule() {
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let config = objects_config(&[(2, 1)]);
    let project = r#"{"filament_type":["PLA"],"post_process":["/bin/sh -c evil"]}"#;
    let slicer_ini = "Metadata/Slic3r_PE.config";
    for (name, text, accepted) in [
        (
            "Metadata/process_settings_1.config",
            r#"{"post_process":["evil"],"name":"x"}"#,
            true,
        ),
        (
            slicer_ini,
            "; perimeters = 3\n; post_process = \n; post_process = \"\"\n",
            true,
        ),
        ("Metadata/empty.config", "", true),
        (slicer_ini, "; post_process = /bin/sh -c evil\n", false),
        (
            slicer_ini,
            "; post_process = \n; notes = x\npost_process=evil\n",
            false,
        ),
        (
            "Metadata/slice_info.config",
            r#"<config post_process="evil"/>"#,
            false,
        ),
    ] {
        let input = write_pkzip_stored_bytes(&[
            (ROOT_MODEL, root.as_bytes()),
            (MODEL_SETTINGS, config.as_bytes()),
            (PROJECT_SETTINGS, project.as_bytes()),
            (name, text.as_bytes()),
        ]);
        let converted = transpile_bambu_3mf_to_u1(&input, &PrinterProfile::snapmaker_u1(), &SHELF);
        let bridged = crate::sliced::sanitize_project_3mf(&input);
        assert_eq!(converted.is_ok(), accepted, "convert {name}: {text}");
        assert_eq!(bridged.is_ok(), accepted, "bridge {name}: {text}");
        if let (Ok(receipt), Ok(clean)) = (converted, bridged) {
            for bytes in [&receipt.output_bytes, &clean] {
                let files = inspect_3mf_zip(bytes).unwrap();
                assert!(
                    files.values().all(|entry| !entry.contains("evil")),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn preserve_source_keeps_unused_slots_on_their_own_heads() {
    // Slot 3 prints. Slot 1 looks the same but is another spool, and slot 4 has no U1 data.
    let project = serde_json::json!({
        "filament_type": ["PLA", "ABS", "PLA", "PP"],
        "filament_colour": ["#181A1F", "#FF0000", "#181A1F", "#00FF00"],
        "filament_settings_id": ["silk", "abs", "matte", "pp"],
        "nozzle_temperature": ["230", "260", "210", "200"]
    });
    let root = model(&[2], "", &item(2, 128.0, 128.0));
    let config = objects_config(&[(2, 3)]);
    let receipt = convert(&root, &config, &project, None, &PRESERVE).unwrap();
    assert_eq!(receipt.mapped_slots.len(), 1);
    assert_eq!(receipt.mapped_slots[0].assigned_toolhead, 2);
    let ps = output(&receipt).1;
    let shelf = PrinterProfile::snapmaker_u1().effective_toolheads();
    for (head, (kind, color, preset, temp)) in [
        ("PLA", "#181A1F", "silk", "230"),
        ("ABS", "#FF0000", "abs", "260"),
        ("PLA", "#181A1F", "matte", "210"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(ps["filament_type"][head], kind);
        assert_eq!(ps["filament_colour"][head], color);
        assert_eq!(ps["filament_settings_id"][head], preset);
        assert_eq!(ps["nozzle_temperature"][head], temp);
    }
    assert_eq!(ps["filament_type"][3], shelf[3].filament.slicer_label());
    // Spares set neither the bed temperature nor a warning.
    assert_eq!(
        receipt.reconciled_bed_temp_c,
        FilamentKind::PLA.bed_target_c()
    );
    assert!(
        receipt.polymer_warnings.is_empty(),
        "{:?}",
        receipt.polymer_warnings
    );

    // Without the option the heads keep the profile's own loadout.
    let ps = output(&convert(&root, &config, &project, None, &SHELF).unwrap()).1;
    let labels: Vec<_> = shelf.iter().map(|h| h.filament.slicer_label()).collect();
    assert_eq!(ps["filament_type"], serde_json::json!(labels));
}

/// ENG-14: a preset name often carries words that only look like a polymer.
#[test]
fn everyday_words_in_a_preset_name_are_not_read_as_a_polymer() {
    use FilamentKind::*;
    for (raw, kind) in [
        // "PA" is also pressure advance, "PC" a colour look, "flex" a build plate.
        ("PLA PA0.02", PLA),
        ("Sunlu PLA pa 0.03", PLA),
        ("PLA (PA settings tuned)", PLA),
        ("Polymaker PLA Pa-stel", PLA),
        ("PA 0.02 PLA", PLA),
        ("PETG PA0.04", PETG),
        ("ABS PA0.02", ABS),
        ("TPU PA 0.05", TPU),
        ("Generic PLA PC blend", PLA),
        ("Prusament PLA PC-look", PLA),
        ("PLA Flex-Plate", PLA),
        ("FLEX plate PLA", PLA),
        // The real ones keep their reading.
        ("Generic PA-CF", PA),
        ("Generic PA @U1", PA),
        ("PA12", PA),
        ("PA6-GF", PA),
        ("PPA-CF", PA),
        ("Snapmaker Nylon", PA),
        ("Generic PC @U1", PC),
        ("PC-ABS", PC),
        ("Flex", TPU),
        ("TPE Flex", TPU),
        // A nozzle size after "PA" is not a pressure advance value.
        ("Z-Bolt PA @0.4 nozzle", PA),
        ("Anker Generic PA 0.2 nozzle", PA),
        ("PA-CF 0.6 nozzle", PA),
        ("PA0.4 nozzle", PA),
    ] {
        assert_eq!(try_parse_filament_kind(raw), Some(kind), "{raw}");
    }
}

/// Five filaments, two of them used, so filament slots move to other head numbers.
fn two_of_five(extra: Value) -> BambuTranspileReceipt {
    let mut project = serde_json::json!({
        "filament_type": ["PLA", "PETG", "PLA", "PLA", "PLA"],
        "filament_colour": ["#111111", "#222222", "#333333", "#444444", "#555555"],
        "filament_start_gcode": ["; one", "; two", "; three", "; four", "; five"],
    });
    for (key, value) in extra.as_object().unwrap() {
        project[key] = value.clone();
    }
    let root = model(
        &[2, 3],
        "",
        &(item(2, 100.0, 128.0) + &item(3, 160.0, 128.0)),
    );
    convert(
        &root,
        &objects_config(&[(2, 5), (3, 2)]),
        &project,
        None,
        &PRESERVE,
    )
    .unwrap()
}

const MACHINE_GCODE: [(&str, &str); 4] = [
    ("machine_start_gcode", "PRINT_START"),
    ("machine_end_gcode", "PRINT_END"),
    ("change_filament_gcode", "T[next_extruder]"),
    ("layer_change_gcode", ";AFTER_LAYER_CHANGE"),
];

fn with_machine_gcode(printer: &str, start: &str) -> Value {
    let mut extra = serde_json::json!({"printer_model": printer, "machine_pause_gcode": "M600"});
    for (key, value) in MACHINE_GCODE {
        extra[key] = value.into();
    }
    extra["machine_start_gcode"] = start.into();
    extra
}

/// TOOL-3: converting a U1 project must not delete the U1 G-code it came with.
#[test]
fn a_u1_project_keeps_its_own_machine_gcode() {
    let receipt = two_of_five(with_machine_gcode("Snapmaker U1", "PRINT_START"));
    let ps = output(&receipt).1;
    for (key, value) in MACHINE_GCODE {
        assert_eq!(ps[key], value, "{key}");
    }
    assert_eq!(ps["machine_pause_gcode"], "M600");
    // Each filament's own G-code follows that filament to its new head.
    assert!(
        receipt
            .mapped_slots
            .iter()
            .any(|m| m.source_slot != m.assigned_toolhead + 1)
    );
    for m in &receipt.mapped_slots {
        let source =
            ["; one", "; two", "; three", "; four", "; five"][usize::from(m.source_slot) - 1];
        assert_eq!(
            ps["filament_start_gcode"][usize::from(m.assigned_toolhead)],
            source
        );
    }
    assert!(
        receipt.removed_gcode_settings.is_empty(),
        "{:?}",
        receipt.removed_gcode_settings
    );
    assert!(
        receipt
            .summary
            .contains("kept the U1 G-code already in the project"),
        "{}",
        receipt.summary
    );
}

/// TOOL-3: whatever is removed is counted and named.
#[test]
fn removed_machine_gcode_is_counted_and_named() {
    // Another printer's project, and a U1 name on top of Bambu commands.
    for (printer, start) in [
        ("Bambu Lab X1 Carbon", "PRINT_START"),
        ("Snapmaker U1", "M1002 gcode_claim_action : 1"),
    ] {
        let receipt = two_of_five(with_machine_gcode(printer, start));
        let ps = output(&receipt).1;
        for (key, _) in MACHINE_GCODE {
            assert!(ps.get(key).is_none(), "{printer}: {key}");
            assert!(
                receipt.removed_gcode_settings.contains(&key.to_owned()),
                "{printer}: {key}"
            );
            assert!(receipt.summary.contains(key), "{}", receipt.summary);
        }
        assert_eq!(
            receipt.removed_gcode_settings.len(),
            5,
            "{:?}",
            receipt.removed_gcode_settings
        );
        assert!(
            receipt.summary.contains("removed 5 G-code settings"),
            "{}",
            receipt.summary
        );
        assert!(
            receipt
                .summary
                .contains("machine_pause_gcode M600 to PAUSE"),
            "{}",
            receipt.summary
        );
        assert_eq!(ps["machine_pause_gcode"], "PAUSE");
        let printer_change = receipt
            .changed_settings
            .iter()
            .find(|c| c.key == "machine_pause_gcode")
            .unwrap();
        assert_eq!(
            (printer_change.from.as_deref(), printer_change.to.as_deref()),
            (Some("M600"), Some("PAUSE"))
        );
    }
}
