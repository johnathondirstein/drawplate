#![forbid(unsafe_code)]

use super::*;
use crate::tests::make_box_mesh;

#[test]
fn support_is_measured_at_the_physical_bed_plane() {
    let mut p = make_box_mesh("Pedestal", 1, 0., 10., 0., 10., 0., 26.);
    for v in &mut p.verts[4..] {
        v[0] *= 6.;
        v[1] *= 6.;
    }
    p.aabb_max = [60., 60., 26.];
    let b = diagnostics::inspect(&p, false).unwrap();
    assert_eq!(b.bed_footprint_min_span_mm, 10.);
    assert_eq!(b.bed_contact_area_mm2, 100.);
    assert_eq!(b.stability_grade, "tip_over_risk");
    assert!(b.overhang_risk && b.max_overhang_deg > 45.);
    assert_eq!(b.overhang_gt45_tris, 4);
    assert!(b.com_mm[2] > 13.);
    assert!(b.fits_u1_bed);
}

#[test]
fn floating_cube_has_zero_bed_contact_and_off_bed_is_flagged() {
    let floating = make_box_mesh("FloatingCube", 1, 10., 30., 10., 30., 5., 25.);
    let b = diagnostics::inspect(&floating, false).unwrap();
    assert_eq!(b.bed_contact_area_mm2, 0.0);
    assert_eq!(b.stability_grade, "tip_over_risk");

    let off_bed = make_box_mesh("OffBedCube", 1, 300., 320., 10., 30., 0., 20.);
    let ob = diagnostics::inspect(&off_bed, false).unwrap();
    assert!(!ob.fits_u1_bed);
}

#[test]
fn stability_thresholds_and_zero_volume_fallback() {
    for (height, grade) in [(49.9, "stable"), (50., "watch"), (80., "tip_over_risk")] {
        let p = make_box_mesh("Box", 3, 0., 20., 0., 20., 0., height);
        assert_eq!(
            diagnostics::inspect(&p, false).unwrap().stability_grade,
            grade
        );
    }
    let lid = make_box_mesh("Lid", 1, 0., 60., 0., 60., 30., 36.);
    assert_eq!(
        diagnostics::inspect(&lid, false).unwrap().stability_grade,
        "tip_over_risk"
    );
    assert_eq!(
        diagnostics::inspect(&lid, true).unwrap().stability_grade,
        "stable"
    );
    let mut p = make_box_mesh("Skin", 1, 0., 20., 0., 20., 1., 1.);
    p.tris.truncate(2);
    let b = diagnostics::inspect(&p, false).unwrap();
    assert_eq!(b.com_mm, [10., 10., 1.]);
    assert!(b.thin_feature_risk);
    assert_eq!(b.stability_grade, "tip_over_risk");
}

#[test]
fn reference_extents_in_millimetres() {
    for (span, kind, height) in [
        (44., "hand", 185.),
        (46., "iphone", 147.),
        (91., "mug", 95.),
        (261., "cat", 170.),
    ] {
        assert_eq!(scale_buddy::suggest(span), kind);
        let buddy = scale_buddy::Buddy::new(kind, 0., span);
        let top = buddy.faces.iter().flatten().map(|v| v.z).fold(0., f64::max);
        assert_eq!(top, height);
    }
}

#[test]
fn hollow_section_keeps_the_cavity_open_and_encodes_png() {
    let mut shell = make_box_mesh("Shell", 2, 0., 100., 0., 100., 0., 100.);
    let cavity = make_box_mesh("Void", 2, 10., 90., 10., 90., 10., 90.);
    shell.verts.extend(cavity.verts);
    shell.tris.extend(
        cavity
            .tris
            .into_iter()
            .map(|[a, b, c]| [a + 8, c + 8, b + 8]),
    );
    let body = diagnostics::inspect(&shell, false).unwrap();
    assert_eq!(body.volume_cm3, 488.);
    assert_eq!(body.com_mm, [50.; 3]);
    let rgb = raster::render(&[shell], &[body], V::zeros(), V::repeat(100.), "none");
    let row = (400 + 207) * 1200 + 400;
    assert_eq!(rgb[row + 60], [255, 169, 93]);
    assert_ne!(rgb[row + 200], [255, 169, 93]);
    assert_eq!(rgb[row + 340], [255, 169, 93]);
    let png = png_out::encode(&rgb);
    assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
}

/// `[x0, x1, y0, y1, z0, z1]`
type Bounds = [f64; 6];

const BASE: Bounds = [100., 120., 100., 120., 0., 10.];

fn box_object(id: usize, kind: &str, [x0, x1, y0, y1, z0, z1]: Bounds) -> String {
    let p = make_box_mesh("Box", 1, x0, x1, y0, y1, z0, z1);
    let verts: String = p
        .verts
        .iter()
        .map(|[x, y, z]| format!(r#"<vertex x="{x}" y="{y}" z="{z}"/>"#))
        .collect();
    let tris: String = p
        .tris
        .iter()
        .map(|[a, b, c]| format!(r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#))
        .collect();
    format!(
        r#"<object id="{id}" name="Box{id}" type="{kind}"><mesh><vertices>{verts}</vertices><triangles>{tris}</triangles></mesh></object>"#
    )
}

fn xray(resources: &str, build: &str, config: &str) -> Result<VisualCompilerReport, String> {
    let model = format!(
        r#"<model unit="millimeter"><resources>{resources}</resources><build>{build}</build></model>"#
    );
    let config = format!("<config>{config}</config>");
    let bytes = drawplate_3mf::write_pkzip_stored_bytes(&[
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/model_settings.config", config.as_bytes()),
    ]);
    preview_sheet_from_bytes(&bytes, "none", false).map(|(report, _)| report)
}

/// One build item made of several boxes. Each has a subtype and a source extruder.
fn xray_assembly(volumes: &[(&str, u8, Bounds)]) -> VisualCompilerReport {
    let (mut objects, mut components, mut config) = (String::new(), String::new(), String::new());
    for (i, &(subtype, ext, bounds)) in volumes.iter().enumerate() {
        let id = i + 1;
        objects += &box_object(id, "model", bounds);
        components += &format!(r#"<component objectid="{id}"/>"#);
        config += &format!(
            r#"<part id="{id}" subtype="{subtype}"><metadata key="extruder" value="{ext}"/></part>"#
        );
    }
    xray(
        &format!(r#"{objects}<object id="90" type="model"><components>{components}</components></object>"#),
        r#"<item objectid="90"/>"#,
        &format!(r#"<object id="90"><metadata key="extruder" value="3"/>{config}</object>"#),
    )
    .unwrap()
}

#[test]
fn volumes_that_do_not_print_are_left_out_of_every_check() {
    // Overlaps the base and hangs far above the bed.
    let ghost: Bounds = [105., 115., 105., 115., 5., 60.];
    for subtype in [
        "negative_part",
        "modifier_part",
        "support_blocker",
        "support_enforcer",
    ] {
        let r = xray_assembly(&[("normal_part", 1, BASE), (subtype, 2, ghost)]);
        assert!(r.ok, "{subtype}: {:?}", r.blocking_issues);
        assert_eq!(r.bodies.len(), 1, "{subtype}");
        assert_eq!(
            r.advisory_issues.len(),
            1,
            "{subtype}: {:?}",
            r.advisory_issues
        );
    }

    // The same without slicer settings: a non-model object, then an unprintable item.
    for (kind, item) in [
        ("other", r#"<item objectid="2"/>"#),
        ("model", r#"<item objectid="2" printable="0"/>"#),
    ] {
        let resources = box_object(1, "model", BASE) + &box_object(2, kind, ghost);
        let r = xray(&resources, &format!(r#"<item objectid="1"/>{item}"#), "").unwrap();
        assert!(
            r.ok && r.bodies.len() == 1,
            "{kind}: {:?}",
            r.blocking_issues
        );
        assert!(
            xray(&resources, item, "").is_err(),
            "{kind}: nothing left to print"
        );
    }
}

#[test]
fn a_cap_seated_on_its_base_is_one_stable_assembly() {
    let stack = |cap: Bounds| xray_assembly(&[("normal_part", 1, BASE), ("normal_part", 2, cap)]);

    let seated = stack([100., 120., 100., 120., 10., 14.]);
    assert!(seated.ok, "{:?}", seated.blocking_issues);
    assert!(
        seated.advisory_issues.is_empty(),
        "{:?}",
        seated.advisory_issues
    );
    assert_eq!(seated.colliding_part_pairs, 0);
    let cap = &seated.bodies[1];
    assert_eq!(
        (cap.extruder, cap.stability_grade, cap.overhang_gt45_tris),
        (2, "stable", 0)
    );
    assert_eq!(cap.bed_contact_area_mm2, 0.);

    // Wider than its base: still stable, but the brim is a real overhang.
    let wide = stack([90., 130., 90., 130., 10., 14.]);
    assert!(wide.ok && wide.bodies[1].overhang_risk);

    // A 2 mm air gap means nothing carries the cap.
    let floating = stack([100., 120., 100., 120., 12., 16.]);
    assert!(!floating.ok);
    assert_eq!(floating.bodies[0].stability_grade, "stable");
    assert_eq!(floating.bodies[1].stability_grade, "tip_over_risk");
    assert!(floating.bodies[1].overhang_risk);

    // The whole tower is graded: each half alone would pass.
    let tower = xray_assembly(&[
        ("normal_part", 1, [100., 120., 100., 120., 0., 45.]),
        ("normal_part", 2, [100., 120., 100., 120., 45., 90.]),
    ]);
    assert!(
        tower
            .bodies
            .iter()
            .all(|b| b.stability_grade == "tip_over_risk")
    );
}

#[test]
fn only_overlap_between_build_items_blocks() {
    let text: Bounds = [105., 115., 105., 115., 5., 12.];
    let inlay = xray_assembly(&[("normal_part", 1, BASE), ("normal_part", 2, text)]);
    assert!(inlay.ok, "{:?}", inlay.blocking_issues);
    assert_eq!(inlay.colliding_part_pairs, 0);
    assert!(!inlay.bodies[1].overhang_risk);

    let resources =
        box_object(1, "model", BASE) + &box_object(2, "model", [110., 130., 105., 115., 0., 10.]);
    let clash = xray(
        &resources,
        r#"<item objectid="1"/><item objectid="2"/>"#,
        "",
    )
    .unwrap();
    assert!(!clash.ok);
    assert_eq!(clash.colliding_part_pairs, 1);
}

#[test]
fn extruder_zero_inherits_the_object_extruder() {
    let r = xray_assembly(&[
        ("normal_part", 1, BASE),
        ("normal_part", 0, [100., 120., 100., 120., 10., 14.]),
    ]);
    assert_eq!(
        r.bodies.iter().map(|b| b.extruder).collect::<Vec<_>>(),
        [1, 3]
    );
}

#[test]
fn parts_on_a_second_plate_are_checked_against_their_own_bed() {
    let resources =
        box_object(1, "model", BASE) + &box_object(2, "model", [407.2, 427.2, 100., 120., 0., 10.]);
    let build = r#"<item objectid="1"/><item objectid="2"/>"#;
    let plates: String = (1..=2)
        .map(|n| {
            format!(
                r#"<plate><metadata key="plater_id" value="{n}"/><model_instance><metadata key="object_id" value="{n}"/><metadata key="instance_id" value="0"/></model_instance></plate>"#
            )
        })
        .collect();
    let r = xray(&resources, build, &plates).unwrap();
    assert!(r.ok, "{:?}", r.blocking_issues);
    // Without a second plate the same part really is off the bed.
    assert_eq!(xray(&resources, build, "").unwrap().out_of_bounds_parts, 1);
}
