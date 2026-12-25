//! Runs the real `drawplate fit-check` and reads what a person or a script reads: the text, the
//! JSON and the exit code. Every shape here is made in this file.
use drawplate_3mf::write_pkzip_stored_bytes;
use serde_json::Value;
use std::f64::consts::PI;
use std::fmt::Write;
use std::path::PathBuf;
use std::process::Command;

/// A private folder that is removed when the test ends, pass or fail.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("drawplate-fit-check-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Exit code, what was printed, and what was said on the error stream.
fn fit_check(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_drawplate"))
        .arg("fit-check")
        .args(args)
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (
        out.status.code().unwrap(),
        text(out.stdout),
        text(out.stderr),
    )
}

const LINE: f64 = 0.62;
const HIGH: f64 = 0.2;
const LAYERS: usize = 10;

/// Lines of a frame from 100 to 120 with a square hole from 104 to 116, two lines to a wall.
/// `hole` moves the sides of the hole inward, `brim` lays brim in it.
fn gcode(hole: f64, brim: bool) -> String {
    let mut out = String::from("; HEADER_BLOCK_START\n; HEADER_BLOCK_END\nG90\nM83\nT0\nG92 E0\n");
    // As wide as a solid block with the same plastic.
    let block = LINE - HIGH * (1.0 - PI / 4.0);
    let per_mm = HIGH * block * 0.95 / (PI / 4.0 * 1.75 * 1.75);
    let ring = |out: &mut String, low: f64, high: f64| {
        writeln!(out, "G1 X{low:.3} Y{low:.3} F9000").unwrap();
        for [x, y] in [[high, low], [high, high], [low, high], [low, low]] {
            writeln!(out, "G1 X{x:.3} Y{y:.3} E{:.5}", per_mm * (high - low)).unwrap();
        }
    };
    for i in 1..=LAYERS {
        let z = i as f64 * HIGH;
        writeln!(
            out,
            ";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:{HIGH}\nG1 Z{z:.2} F600"
        )
        .unwrap();
        let half = LINE / 2.0;
        writeln!(out, ";TYPE:Outer wall\n;WIDTH:{LINE}").unwrap();
        ring(&mut out, 100.0 + half, 120.0 - half);
        ring(&mut out, 104.0 + hole - half, 116.0 - hole + half);
        writeln!(out, ";TYPE:Inner wall").unwrap();
        for k in 1..6 {
            let inset = half + block * k as f64;
            if inset + block < 4.0 {
                ring(&mut out, 100.0 + inset, 120.0 - inset);
            }
        }
        if brim && i == 1 {
            writeln!(out, ";TYPE:Brim").unwrap();
            for k in 0..4 {
                let inset = 0.5 + 0.6 * k as f64;
                ring(&mut out, 104.0 + inset, 116.0 - inset);
            }
        }
    }
    out.push_str("; CONFIG_BLOCK_START\n");
    for (key, value) in [
        ("wall_generator", "classic"),
        ("nozzle_diameter", "0.6,0.6,0.6,0.6"),
        ("filament_flow_ratio", "0.95,0.95,0.95,0.95"),
        ("filament_diameter", "1.75,1.75,1.75,1.75"),
        ("filament_colour", "#FFFFFF;#000000;#FF0000;#00FF00"),
    ] {
        writeln!(out, "; {key} = {value}").unwrap();
    }
    out.push_str("; CONFIG_BLOCK_END\n");
    out
}

/// The frame as a mesh.
fn frame() -> String {
    let square = |low: f64, high: f64| [[low, low], [high, low], [high, high], [low, high]];
    let rings = [square(100.0, 120.0), square(104.0, 116.0)];
    let top = LAYERS as f64 * HIGH;
    let mut out = String::from("<mesh><vertices>");
    for z in [0.0, top] {
        for [x, y] in rings.concat() {
            write!(out, r#"<vertex x="{x}" y="{y}" z="{z}"/>"#).unwrap();
        }
    }
    out.push_str("</vertices><triangles>");
    // Corners 0 to 3 are outside and 4 to 7 inside, and 8 more of each on top.
    let mut face = |a: usize, b: usize, c: usize, d: usize| {
        for [a, b, c] in [[a, b, c], [a, c, d]] {
            write!(out, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#).unwrap();
        }
    };
    for k in 0..4 {
        let next = (k + 1) % 4;
        face(k, next, next + 8, k + 8);
        face(next + 4, k + 4, k + 12, next + 12);
        face(k + 8, next + 8, next + 12, k + 12);
        face(next, k, k + 4, next + 4);
    }
    out.push_str("</triangles></mesh>");
    out
}

/// A project with the frame on every plate, sliced when there is G-code.
fn archive(plates: usize, sliced: Option<&str>) -> Vec<u8> {
    let (mut items, mut objects, mut config) = (String::new(), String::new(), String::new());
    for i in 0..plates {
        let id = i + 1;
        write!(
            objects,
            r#"<object id="{id}" type="model">{}</object>"#,
            frame()
        )
        .unwrap();
        write!(
            items,
            r#"<item objectid="{id}" transform="1 0 0 0 1 0 0 0 1 {} 0 0" printable="1"/>"#,
            324 * i
        )
        .unwrap();
        write!(config, r#"<object id="{id}"><metadata key="name" value="Frame {id}"/><metadata key="extruder" value="1"/><part id="{id}" subtype="normal_part"><metadata key="extruder" value="1"/></part></object>"#).unwrap();
    }
    for id in 1..=plates {
        write!(config, r#"<plate><metadata key="plater_id" value="{id}"/><model_instance><metadata key="object_id" value="{id}"/><metadata key="instance_id" value="0"/></model_instance></plate>"#).unwrap();
    }
    let model = format!(
        r#"<model unit="millimeter"><resources>{objects}</resources><build>{items}</build></model>"#
    );
    let config = format!("<config>{config}</config>");
    let settings = r##"{"printer_model":"Snapmaker U1","wall_generator":"classic","nozzle_diameter":["0.6","0.6","0.6","0.6"],"filament_flow_ratio":["0.95","0.95","0.95","0.95"],"filament_diameter":["1.75","1.75","1.75","1.75"],"filament_colour":["#FFFFFF","#000000","#FF0000","#00FF00"]}"##;
    let mut files = vec![
        ("3D/3dmodel.model".to_owned(), model),
        ("Metadata/model_settings.config".to_owned(), config),
        (
            "Metadata/project_settings.config".to_owned(),
            settings.to_owned(),
        ),
    ];
    for id in (1..=plates).filter(|_| sliced.is_some()) {
        files.push((
            format!("Metadata/plate_{id}.gcode"),
            sliced.unwrap().to_owned(),
        ));
    }
    let files: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_bytes()))
        .collect();
    write_pkzip_stored_bytes(&files)
}

#[test]
fn help_shows_the_usage_and_nothing_else() {
    for flag in ["--help", "-h"] {
        let (exit, out, _) = fit_check(&[flag]);
        assert_eq!(exit, 0);
        assert!(out.contains("drawplate fit-check <file.gcode|file.gcode.3mf>"));
        assert!(out.contains("--project") && out.contains("--plate"));
        assert_eq!(out.matches("drawplate ").count(), 1, "{out}");
    }
}

#[test]
fn bad_input_gives_two_and_a_file_that_cannot_be_read_gives_three() {
    let dir = TempDir::new("input");
    let prose = dir.file("notes.gcode", b"Remember to buy filament.\n");
    let good = dir.file("good.gcode", gcode(0.0, false).as_bytes());
    for (args, exit) in [
        (vec![], 2),
        (vec![prose.as_str()], 2),
        (vec![good.as_str(), good.as_str()], 2),
        (vec![good.as_str(), "--plate", "0"], 2),
        (vec![good.as_str(), "--limit", "3"], 2),
        (vec!["/nowhere/at-all.gcode"], 3),
        (vec![good.as_str(), "--project", "/nowhere/at-all.3mf"], 3),
    ] {
        let (code, out, err) = fit_check(&args);
        assert_eq!(code, exit, "{args:?}: {out}{err}");
        assert!(out.is_empty() && !err.is_empty(), "{args:?}: {out}{err}");
    }
}

#[test]
fn several_plates_need_a_number() {
    let dir = TempDir::new("plates");
    let text = gcode(0.0, false);
    let sliced = dir.file("two.gcode.3mf", &archive(2, Some(&text)));
    let loose = dir.file("plate.gcode", text.as_bytes());
    let project = dir.file("two.3mf", &archive(2, None));
    for args in [
        vec![sliced.as_str()],
        vec![sliced.as_str(), "--json"],
        vec![loose.as_str(), "--project", project.as_str()],
    ] {
        let (code, out, err) = fit_check(&args);
        assert_eq!((code, out.as_str()), (2, ""), "{err}");
        assert!(err.contains("Nothing was checked. Add --plate N."), "{err}");
    }
}

#[test]
fn the_exit_code_says_how_it_went() {
    let dir = TempDir::new("exit");
    let project = dir.file("frame.3mf", &archive(1, None));
    let clean = gcode(0.0, false);
    let good = dir.file("good.gcode", clean.as_bytes());
    let tight = dir.file("tight.gcode", gcode(0.2, false).as_bytes());
    let little = dir.file("little.gcode", gcode(0.06, false).as_bytes());
    let brim = dir.file("brim.gcode", gcode(0.0, true).as_bytes());
    let packed = dir.file("good.gcode.3mf", &archive(1, Some(&clean)));
    let twice = dir.file("two.gcode.3mf", &archive(2, Some(&clean)));
    for (args, exit, says) in [
        (
            vec![packed.as_str()],
            0,
            "No problem found in what was checked.",
        ),
        (
            vec![twice.as_str(), "--plate", "2"],
            0,
            "Plate 2: No problem found",
        ),
        (
            vec![good.as_str(), "--project", project.as_str()],
            0,
            "No problem found",
        ),
        (
            vec![little.as_str(), "--project", project.as_str()],
            0,
            "[CAUTION]",
        ),
        (
            vec![tight.as_str(), "--project", project.as_str()],
            1,
            "is drawn 12.00 mm wide, but the paths leave 11.60 mm",
        ),
        (
            vec![brim.as_str(), "--project", project.as_str()],
            1,
            "Brim is laid inside the 12 mm square socket",
        ),
        (vec![brim.as_str()], 1, "Brim is laid inside the opening"),
        (
            vec![good.as_str()],
            2,
            "Add --project with the .3mf you sliced.",
        ),
    ] {
        let (code, out, err) = fit_check(&args);
        assert_eq!(code, exit, "{args:?}: {out}{err}");
        assert!(out.contains(says), "{args:?}: {out}");
        assert!(out.contains("This check never covers:"), "{out}");
    }
}

#[test]
fn json_is_the_only_thing_on_standard_output() {
    let dir = TempDir::new("json");
    let project = dir.file("frame.3mf", &archive(1, None));
    for (shift, brim, exit) in [(0.0, false, 0), (0.2, false, 1), (0.0, true, 1)] {
        let file = dir.file("one.gcode", gcode(shift, brim).as_bytes());
        let (code, out, err) = fit_check(&[&file, "--project", &project, "--json"]);
        assert_eq!(code, exit, "{out}{err}");
        let json: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["schema"], "drawplate.fit-check/v1");
        assert_eq!(json["mode"], "model");
        assert_eq!(json["verdict"], if exit == 0 { "clear" } else { "problem" });
        assert!(json["seconds"].is_f64());
        assert_eq!(json["scope"].as_array().unwrap().len(), 4);
        for f in json["findings"].as_array().unwrap() {
            assert!(f["xMm"].is_f64() && f["zFromMm"].is_f64() && f["fix"].is_string());
        }
    }
    let loose = dir.file("one.gcode", gcode(0.0, false).as_bytes());
    let (code, out, _) = fit_check(&[&loose, "--json"]);
    let json: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, &json["verdict"]), (2, &"notChecked".into()));
    assert_eq!(json["mode"], "pathsOnly");
}
