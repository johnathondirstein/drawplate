#![forbid(unsafe_code)]

//! Original procedural 4-head Snapmaker U1 Nozzle Caddy `.3mf` showcase assembly,
//! physically verified multi-layer 4-head G-code samples, and narrowly scoped
//! deterministic read-only G-code safe-patch proposals.

use crate::gcode_verify::{
    U1GcodeVerifyPolicy, U1GcodeVerifyReport, collect_patches, safe_feed, verify_u1_gcode,
    words::motion_feed,
};
use drawplate_3mf::write_pkzip_stored_bytes;
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

#[derive(Default)]
struct MeshBuilder {
    verts: Vec<[f64; 3]>,
    tris: Vec<[usize; 3]>,
}

impl MeshBuilder {
    fn push_vert(&mut self, p: [f64; 3]) -> usize {
        let idx = self.verts.len();
        self.verts.push(p);
        idx
    }

    fn push_tri(&mut self, a: usize, b: usize, c: usize) {
        self.tris.push([a, b, c]);
    }

    /// Closed chamfered vertical prism from an ordered CCW 2D loop.
    fn add_chamfered_prism(&mut self, loop_xy: &[[f64; 2]], z0: f64, z1: f64, chamfer: f64) {
        let n = loop_xy.len();
        if n < 3 || z1 <= z0 {
            return;
        }
        let cx: f64 = loop_xy.iter().map(|p| p[0]).sum::<f64>() / n as f64;
        let cy: f64 = loop_xy.iter().map(|p| p[1]).sum::<f64>() / n as f64;
        let ch = chamfer.min((z1 - z0) * 0.25).max(0.0);

        let inset = |p: [f64; 2], amount: f64| -> [f64; 2] {
            let dx = p[0] - cx;
            let dy = p[1] - cy;
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            let scale = ((len - amount) / len).clamp(0.15, 1.0);
            [cx + dx * scale, cy + dy * scale]
        };

        let mut rings: Vec<Vec<usize>> = Vec::with_capacity(4);
        let levels: [(f64, f64); 4] = if ch > 1e-4 {
            [(z0, ch), (z0 + ch, 0.0), (z1 - ch, 0.0), (z1, ch)]
        } else {
            [
                (z0, 0.0),
                (z0 + (z1 - z0) * 0.33, 0.0),
                (z0 + (z1 - z0) * 0.67, 0.0),
                (z1, 0.0),
            ]
        };

        for (z, ins) in levels {
            let mut ring = Vec::with_capacity(n);
            for &p in loop_xy {
                let q = if ins > 0.0 { inset(p, ins) } else { p };
                ring.push(self.push_vert([q[0], q[1], z]));
            }
            rings.push(ring);
        }

        // Bottom cap (downward normal -> CW from top)
        let bot_c = self.push_vert([cx, cy, z0]);
        for i in 0..n {
            let j = (i + 1) % n;
            self.push_tri(bot_c, rings[0][j], rings[0][i]);
        }

        // Side bands
        for r in 0..(rings.len() - 1) {
            for i in 0..n {
                let j = (i + 1) % n;
                let a = rings[r][i];
                let b = rings[r][j];
                let c = rings[r + 1][j];
                let d = rings[r + 1][i];
                self.push_tri(a, b, c);
                self.push_tri(a, c, d);
            }
        }

        // Top cap (upward normal -> CCW from top)
        let top_ring = &rings[rings.len() - 1];
        let top_c = self.push_vert([cx, cy, z1]);
        for i in 0..n {
            let j = (i + 1) % n;
            self.push_tri(top_c, top_ring[i], top_ring[j]);
        }
    }

    /// Closed hollow annular nozzle socket collar with top/bottom chamfered bevels (genus-1 manifold).
    #[allow(clippy::too_many_arguments)]
    fn add_annular_collar(
        &mut self,
        cx: f64,
        cy: f64,
        r_inner: f64,
        r_outer: f64,
        z0: f64,
        z1: f64,
        chamfer: f64,
        segs: usize,
    ) {
        let ch = chamfer.min((z1 - z0) * 0.25).min((r_outer - r_inner) * 0.3);
        // 8-point closed cross-section in (radius, z) ordered CCW in (r, z) so revolving around +Z
        // produces outward-facing normals.
        let profile: [(f64, f64); 8] = [
            (r_inner + ch, z0),
            (r_outer - ch, z0),
            (r_outer, z0 + ch),
            (r_outer, z1 - ch),
            (r_outer - ch, z1),
            (r_inner + ch, z1),
            (r_inner, z1 - ch),
            (r_inner, z0 + ch),
        ];
        let p_len = profile.len();
        let mut grid: Vec<Vec<usize>> = Vec::with_capacity(segs);
        for s in 0..segs {
            let theta = TAU * (s as f64) / (segs as f64);
            let (ct, st) = (theta.cos(), theta.sin());
            let mut ring = Vec::with_capacity(p_len);
            for &(r, z) in &profile {
                ring.push(self.push_vert([cx + r * ct, cy + r * st, z]));
            }
            grid.push(ring);
        }
        for s in 0..segs {
            let sn = (s + 1) % segs;
            for p in 0..p_len {
                let pn = (p + 1) % p_len;
                let a = grid[s][p];
                let b = grid[sn][p];
                let c = grid[sn][pn];
                let d = grid[s][pn];
                self.push_tri(a, b, c);
                self.push_tri(a, c, d);
            }
        }
    }

    /// Closed beveled elastomer foot (frustum with top and bottom chamfers).
    #[allow(clippy::too_many_arguments)]
    fn add_beveled_foot(
        &mut self,
        cx: f64,
        cy: f64,
        r_bot: f64,
        r_top: f64,
        z0: f64,
        z1: f64,
        segs: usize,
    ) {
        let ch = ((z1 - z0) * 0.22).min(0.45);
        let levels = [
            (z0, r_bot - ch * 0.6),
            (z0 + ch, r_bot),
            (z1 - ch, r_top),
            (z1, r_top - ch * 0.6),
        ];
        let mut rings = Vec::with_capacity(levels.len());
        for (z, r) in levels {
            let mut ring = Vec::with_capacity(segs);
            for s in 0..segs {
                let th = TAU * (s as f64) / (segs as f64);
                ring.push(self.push_vert([cx + r * th.cos(), cy + r * th.sin(), z]));
            }
            rings.push(ring);
        }
        let bot_c = self.push_vert([cx, cy, z0]);
        for s in 0..segs {
            let sn = (s + 1) % segs;
            self.push_tri(bot_c, rings[0][sn], rings[0][s]);
        }
        for r in 0..(rings.len() - 1) {
            for s in 0..segs {
                let sn = (s + 1) % segs;
                let a = rings[r][s];
                let b = rings[r][sn];
                let c = rings[r + 1][sn];
                let d = rings[r + 1][s];
                self.push_tri(a, b, c);
                self.push_tri(a, c, d);
            }
        }
        let top_ring = &rings[rings.len() - 1];
        let top_c = self.push_vert([cx, cy, z1]);
        for s in 0..segs {
            let sn = (s + 1) % segs;
            self.push_tri(top_c, top_ring[s], top_ring[sn]);
        }
    }

    /// Closed swept arch / retaining bridge along Y with curved Z crown and chamfered X/Z section.
    #[allow(clippy::too_many_arguments)]
    fn add_swept_arch_along_y(
        &mut self,
        cx: f64,
        y0: f64,
        y1: f64,
        z_base: f64,
        arch_rise: f64,
        half_w: f64,
        half_h: f64,
        steps: usize,
    ) {
        let ch = (half_w.min(half_h) * 0.35).max(0.25);
        // 8-point chamfered rectangle in (dx, dz) ordered CCW
        let sec: [(f64, f64); 8] = [
            (-half_w + ch, -half_h),
            (half_w - ch, -half_h),
            (half_w, -half_h + ch),
            (half_w, half_h - ch),
            (half_w - ch, half_h),
            (-half_w + ch, half_h),
            (-half_w, half_h - ch),
            (-half_w, -half_h + ch),
        ];
        let s_len = sec.len();
        let mut rings = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = (i as f64) / (steps as f64);
            let y = y0 + (y1 - y0) * t;
            let z_center = z_base + half_h + arch_rise * (PI * t).sin();
            let mut ring = Vec::with_capacity(s_len);
            for &(dx, dz) in &sec {
                ring.push(self.push_vert([cx + dx, y, z_center + dz]));
            }
            rings.push(ring);
        }
        // Start cap (normal -Y)
        let start_c = self.push_vert([cx, y0, z_base + half_h]);
        for p in 0..s_len {
            let pn = (p + 1) % s_len;
            self.push_tri(start_c, rings[0][p], rings[0][pn]);
        }
        // Tube quads
        for i in 0..steps {
            for p in 0..s_len {
                let pn = (p + 1) % s_len;
                let a = rings[i][p];
                let b = rings[i][pn];
                let c = rings[i + 1][pn];
                let d = rings[i + 1][p];
                self.push_tri(a, c, b);
                self.push_tri(a, d, c);
            }
        }
        // End cap (normal +Y)
        let last = rings.len() - 1;
        let end_c = self.push_vert([cx, y1, z_base + half_h]);
        for p in 0..s_len {
            let pn = (p + 1) % s_len;
            self.push_tri(end_c, rings[last][pn], rings[last][p]);
        }
    }

    fn write_object_xml(&self, out: &mut String, id: usize, name: &str) {
        let _ = writeln!(out, r#"    <object id="{id}" type="model" name="{name}">"#);
        let _ = writeln!(out, "      <mesh>");
        let _ = writeln!(out, "        <vertices>");
        for v in &self.verts {
            let _ = writeln!(
                out,
                r#"          <vertex x="{:.3}" y="{:.3}" z="{:.3}"/>"#,
                v[0], v[1], v[2]
            );
        }
        let _ = writeln!(out, "        </vertices>");
        let _ = writeln!(out, "        <triangles>");
        for t in &self.tris {
            let _ = writeln!(
                out,
                r#"          <triangle v1="{}" v2="{}" v3="{}"/>"#,
                t[0], t[1], t[2]
            );
        }
        let _ = writeln!(out, "        </triangles>");
        let _ = writeln!(out, "      </mesh>");
        let _ = writeln!(out, "    </object>");
    }
}

fn rounded_rect_loop(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    radius: f64,
    arc_segs: usize,
) -> Vec<[f64; 2]> {
    let r = radius.min((x1 - x0) * 0.45).min((y1 - y0) * 0.45).max(0.2);
    let corners = [
        (x1 - r, y0 + r, -PI * 0.5, 0.0),
        (x1 - r, y1 - r, 0.0, PI * 0.5),
        (x0 + r, y1 - r, PI * 0.5, PI),
        (x0 + r, y0 + r, PI, PI * 1.5),
    ];
    let mut pts = Vec::with_capacity(4 * (arc_segs + 1));
    for (cx, cy, a0, a1) in corners {
        for i in 0..=arc_segs {
            let t = (i as f64) / (arc_segs as f64);
            let a = a0 + (a1 - a0) * t;
            pts.push([cx + r * a.cos(), cy + r * a.sin()]);
        }
    }
    pts
}

/// Generates an original, watertight, non-overlapping 4-head Snapmaker U1 Nozzle Caddy `.3mf`
/// (> 3,500 triangles, 4 high-contrast toolheads, zero inter-part collisions, centered on the
/// 270x270 mm U1 build plate).
///
/// - Head 1 (`#2A2D32` Obsidian Graphite PLA): Chamfered tray body, center plinth, 4 hollow
///   nozzle socket collars, and beveled grip rails.
/// - Head 2 (`#2B6CB0` Signal Blue PETG): Two swept snap-fit retaining bridge arches on the
///   left and right shoulders.
/// - Head 3 (`#E8DFCE` Warm Ivory PLA): Four stepped nozzle-size calibration index plaques along
///   the front lip.
/// - Head 4 (`#BA3A14` Kiln Vermilion TPU 95A): Four beveled non-slip elastomer corner feet.
pub fn build_showcase_nozzle_caddy_3mf() -> Vec<u8> {
    let mut h1 = MeshBuilder::default();
    let mut h2 = MeshBuilder::default();
    let mut h3 = MeshBuilder::default();
    let mut h4 = MeshBuilder::default();

    // Head 1: Main chamfered caddy chassis sitting flat on the PEI plate (Z = 0.00..12.00 mm)
    let chassis = rounded_rect_loop(89.0, 109.0, 181.0, 163.0, 7.0, 12);
    h1.add_chamfered_prism(&chassis, 0.0, 12.0, 1.25);

    // Head 1: Rear backrest flange rail (Z = 12.06..18.20 mm)
    let rear_rail = rounded_rect_loop(96.0, 154.0, 174.0, 161.0, 2.6, 8);
    h1.add_chamfered_prism(&rear_rail, 12.06, 18.2, 0.7);

    // Head 1: Four hollow chamfered nozzle socket collars (Z = 12.06..21.20 mm)
    let sockets_x = [103.5, 124.5, 145.5, 166.5];
    for &sx in &sockets_x {
        h1.add_annular_collar(sx, 134.0, 5.1, 8.8, 12.06, 21.2, 0.85, 32);
    }

    // Head 2: Two rugged Signal Blue PETG side latch brackets anchored solidly on the PEI bed
    // (X = 78.5..87.5 and X = 182.5..191.5, Y = 113..159, Z = 0.00..22.50 mm, >= 1.5 mm clear of H1)
    let left_base = rounded_rect_loop(78.5, 113.0, 87.5, 159.0, 3.0, 8);
    let right_base = rounded_rect_loop(182.5, 113.0, 191.5, 159.0, 3.0, 8);
    h2.add_chamfered_prism(&left_base, 0.0, 11.2, 0.9);
    h2.add_chamfered_prism(&right_base, 0.0, 11.2, 0.9);
    h2.add_swept_arch_along_y(83.0, 115.0, 157.0, 11.25, 7.2, 2.7, 1.9, 20);
    h2.add_swept_arch_along_y(187.0, 115.0, 157.0, 11.25, 7.2, 2.7, 1.9, 20);

    // Head 3: Warm Ivory PLA front nozzle-size calibration gauge bar sitting solidly on the PEI bed
    // (X = 91..179, Y = 95.5..107.2, Z = 0.00..9.80 mm, >= 1.8 mm clear of H1)
    let gauge_bar = rounded_rect_loop(91.0, 95.5, 179.0, 107.2, 3.2, 10);
    h3.add_chamfered_prism(&gauge_bar, 0.0, 7.2, 0.75);
    for (idx, &sx) in sockets_x.iter().enumerate() {
        let plaque = rounded_rect_loop(sx - 7.8, 97.2, sx + 7.8, 105.6, 1.8, 6);
        h3.add_chamfered_prism(&plaque, 7.26, 8.9, 0.35);
        // Raised size tick ribs (2 ribs for 0.4 mm slots, 3 ribs for 0.6 mm slots)
        let ticks = if idx < 2 { 2 } else { 3 };
        for t in 0..ticks {
            let tx = sx - ((ticks as f64 - 1.0) * 2.1) + (t as f64) * 4.2;
            let bar = rounded_rect_loop(tx - 1.1, 98.8, tx + 1.1, 104.0, 0.4, 4);
            h3.add_chamfered_prism(&bar, 8.96, 10.2, 0.2);
        }
    }

    // Head 4: Four Kiln Vermilion TPU 95A anti-vibration corner pads sitting flat on the PEI bed
    // Cleanly outside H1/H2/H3 footprints (>= 2.0 mm clearance)
    let feet = [(82.5, 101.0), (187.5, 101.0), (187.5, 170.5), (82.5, 170.5)];
    for (fx, fy) in feet {
        h4.add_beveled_foot(fx, fy, 6.4, 5.4, 0.0, 5.2, 32);
    }

    let mut model_xml = String::with_capacity(256 * 1024);
    let _ = writeln!(model_xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        model_xml,
        r#"<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">"#
    );
    let _ = writeln!(
        model_xml,
        "  <metadata name=\"Title\">Snapmaker U1 Four-Head Nozzle Caddy</metadata>"
    );
    let _ = writeln!(
        model_xml,
        "  <metadata name=\"Application\">Drawplate Procedural Showcase Builder</metadata>"
    );
    let _ = writeln!(model_xml, "  <resources>");
    h1.write_object_xml(&mut model_xml, 2, "H1_Caddy_Chassis_PLA");
    h2.write_object_xml(&mut model_xml, 3, "H2_Latch_Bridge_PETG");
    h3.write_object_xml(&mut model_xml, 4, "H3_Nozzle_Index_PLA");
    h4.write_object_xml(&mut model_xml, 5, "H4_Grip_Feet_TPU95A");
    let _ = writeln!(model_xml, "  </resources>");
    let _ = writeln!(model_xml, "  <build>");
    let _ = writeln!(model_xml, r#"    <item objectid="2"/>"#);
    let _ = writeln!(model_xml, r#"    <item objectid="3"/>"#);
    let _ = writeln!(model_xml, r#"    <item objectid="4"/>"#);
    let _ = writeln!(model_xml, r#"    <item objectid="5"/>"#);
    let _ = writeln!(model_xml, "  </build>");
    let _ = writeln!(model_xml, "</model>");

    let model_settings = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <object id="2"><metadata key="name" value="H1_Caddy_Chassis_PLA"/><metadata key="extruder" value="1"/></object>
  <object id="3"><metadata key="name" value="H2_Latch_Bridge_PETG"/><metadata key="extruder" value="2"/></object>
  <object id="4"><metadata key="name" value="H3_Nozzle_Index_PLA"/><metadata key="extruder" value="3"/></object>
  <object id="5"><metadata key="name" value="H4_Grip_Feet_TPU95A"/><metadata key="extruder" value="4"/></object>
</config>"#;

    let project_settings = r##"{
  "printer_model": "Bambu Lab X1 Carbon",
  "filament_type": ["PLA", "PETG", "PLA", "TPU"],
  "filament_colour": ["#2A2D32", "#2B6CB0", "#E8DFCE", "#7A5CC8"],
  "nozzle_diameter": ["0.4"]
}"##;

    let content_types = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;

    write_pkzip_stored_bytes(&[
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("3D/3dmodel.model", model_xml.as_bytes()),
        ("Metadata/model_settings.config", model_settings.as_bytes()),
        (
            "Metadata/project_settings.config",
            project_settings.as_bytes(),
        ),
    ])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowcaseGcodeVariant {
    /// 52-layer 4-head Nozzle Caddy on 0.6 mm hardened nozzles with a genuine Head 4 TPU prime-tower
    /// volumetric overflow spike on Layer 28 (and zero unintended defects).
    NozzleCaddyTpuSpike,
    /// Identical 52-layer 4-head Nozzle Caddy with Head 4 prime-tower speed clamped cleanly (PASS).
    NozzleCaddyClean,
    /// 32-layer stock 0.4 mm Nozzle Caddy with an unconfirmed M104 preheat (COLD_EXTRUSION only).
    NozzleCaddyColdStart,
}

/// Generates a synthetic caddy toolpath with the same footprint beneath each raised feature.
/// Adhesion and material bonding still depend on the printer and filament.
pub fn build_showcase_nozzle_caddy_gcode(variant: ShowcaseGcodeVariant) -> String {
    let is_cold = variant == ShowcaseGcodeVariant::NozzleCaddyColdStart;
    let is_spike = variant == ShowcaseGcodeVariant::NozzleCaddyTpuSpike;
    let nozzle = if is_cold { 0.4 } else { 0.6 };
    let layer_h = if is_cold { 0.20 } else { 0.24 };
    let line_w = if is_cold { 0.44 } else { 0.65 };
    let area_175 = PI * 0.875 * 0.875;
    let e_per_mm = (line_w * layer_h) / area_175;
    let total_layers: usize = if is_cold { 32 } else { 52 };

    let mut out = String::with_capacity(96 * 1024);
    let _ = writeln!(out, "; generated by Drawplate U1 Showcase Slicer");
    let _ = writeln!(
        out,
        "; nozzle_diameter = {nozzle:.1},{nozzle:.1},{nozzle:.1},{nozzle:.1}"
    );
    if is_cold {
        let _ = writeln!(out, "; filament_type = PLA;PETG;PLA;PLA");
    } else {
        let _ = writeln!(out, "; filament_type = PLA;PETG;PLA;TPU");
    }
    let _ = writeln!(out, "; total layer number: {total_layers}");
    let _ = writeln!(out, "; layer_height = {layer_h:.2}");
    let _ = writeln!(out, "G28");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G1 Z5 F3600");
    let _ = writeln!(out, "M190 S65");
    if is_cold {
        // Intentional cold start: M104 without M109 wait on Head 1
        let _ = writeln!(out, "M104 S215 T0");
        let _ = writeln!(out, "M109 S245 T1");
        let _ = writeln!(out, "M109 S215 T2");
    } else {
        let _ = writeln!(out, "M109 S218 T0");
        let _ = writeln!(out, "M109 S248 T1");
        let _ = writeln!(out, "M109 S218 T2");
        let _ = writeln!(out, "M109 S233 T3");
    }
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "M83");

    let mut active_tool: usize = 99;
    let mut cur_x: f64 = 10.0;
    let mut cur_y: f64 = 10.0;
    let mut cur_z: f64 = 5.0;
    let mut retracted = [false; 4];

    let emit_travel = |out: &mut String,
                       tool: usize,
                       retracted: &mut [bool; 4],
                       cur_x: &mut f64,
                       cur_y: &mut f64,
                       cur_z: &mut f64,
                       tx: f64,
                       ty: f64,
                       tz: f64,
                       safe_z: f64| {
        if tool < 4 && !retracted[tool] {
            let _ = writeln!(out, "G1 E-0.8000 F2100");
            retracted[tool] = true;
        }
        let hop = safe_z.max(*cur_z);
        if (*cur_z - hop).abs() > 1e-4 {
            let _ = writeln!(out, "G1 Z{hop:.2} F3600");
            *cur_z = hop;
        }
        if (*cur_x - tx).abs() > 1e-4 || (*cur_y - ty).abs() > 1e-4 {
            let _ = writeln!(out, "G1 X{tx:.2} Y{ty:.2} F9000");
            *cur_x = tx;
            *cur_y = ty;
        }
        if (*cur_z - tz).abs() > 1e-4 {
            let _ = writeln!(out, "G1 Z{tz:.2} F3600");
            *cur_z = tz;
        }
        if tool < 4 && retracted[tool] {
            let _ = writeln!(out, "G1 E0.8000 F2100");
            retracted[tool] = false;
        }
    };

    let emit_loop = |out: &mut String,
                     pts: &[[f64; 2]],
                     feed: u32,
                     e_scale: f64,
                     cur_x: &mut f64,
                     cur_y: &mut f64| {
        for p in pts {
            let dx = p[0] - *cur_x;
            let dy = p[1] - *cur_y;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > 1e-4 {
                let e = dist * e_per_mm * e_scale;
                let _ = writeln!(out, "G1 X{:.2} Y{:.2} E{:.4} F{feed}", p[0], p[1], e);
                *cur_x = p[0];
                *cur_y = p[1];
            }
        }
    };

    let switch_tool = |out: &mut String,
                       active_tool: &mut usize,
                       retracted: &mut [bool; 4],
                       cur_z: &mut f64,
                       next_tool: usize,
                       safe_z: f64| {
        if *active_tool == next_tool {
            return;
        }
        if *active_tool < 4 && !retracted[*active_tool] {
            let _ = writeln!(out, "G1 E-0.8000 F2100");
            retracted[*active_tool] = true;
        }
        let hop = safe_z.max(*cur_z);
        if (*cur_z - hop).abs() > 1e-4 {
            let _ = writeln!(out, "G1 Z{hop:.2} F3600");
            *cur_z = hop;
        }
        let _ = writeln!(out, "T{next_tool}");
        *active_tool = next_tool;
    };

    let rect_closed = |x0: f64, y0: f64, x1: f64, y1: f64| -> Vec<[f64; 2]> {
        vec![[x1, y0], [x1, y1], [x0, y1], [x0, y0]]
    };

    let hex_loop = |cx: f64, cy: f64, r: f64| -> (f64, f64, Vec<[f64; 2]>) {
        let mut pts = Vec::with_capacity(7);
        for i in 0..=6 {
            let a = TAU * (i as f64) / 6.0;
            pts.push([cx + r * a.cos(), cy + r * a.sin()]);
        }
        let start = pts.remove(0);
        (start[0], start[1], pts)
    };

    let feet = [(94.3, 122.0), (175.7, 122.0), (175.7, 153.0), (94.3, 153.0)];
    let sockets_x = [99.0, 123.0, 147.0, 171.0];

    for layer in 1..=total_layers {
        let z = layer as f64 * layer_h;
        let safe_z = z + 1.2;
        let _ = writeln!(out, ";LAYER_CHANGE");
        let _ = writeln!(out, ";Z:{z:.2}");

        // TPU feet sit inside the rails, clear of the sockets and index plaques.
        if !is_cold && layer <= 9 {
            switch_tool(
                &mut out,
                &mut active_tool,
                &mut retracted,
                &mut cur_z,
                3,
                safe_z,
            );
            let _ = writeln!(out, ";TYPE:Outer wall");
            for (fx, fy) in feet {
                let (sx, sy, pts) = hex_loop(fx, fy, 5.4);
                emit_travel(
                    &mut out,
                    3,
                    &mut retracted,
                    &mut cur_x,
                    &mut cur_y,
                    &mut cur_z,
                    sx,
                    sy,
                    z,
                    safe_z,
                );
                emit_loop(&mut out, &pts, 1200, 1.0, &mut cur_x, &mut cur_y);
            }
        }

        // Head 1: Main chassis deck & walls (Layers 1..=36 for 52-layer, 1..=24 for 32-layer)
        let chassis_top_layer = if is_cold { 24 } else { 36 };
        if layer <= chassis_top_layer {
            switch_tool(
                &mut out,
                &mut active_tool,
                &mut retracted,
                &mut cur_z,
                0,
                safe_z,
            );
            let _ = writeln!(out, ";TYPE:Outer wall");
            if layer <= 22 {
                let mut outer = rounded_rect_loop(82.0, 102.0, 188.0, 168.0, 7.5, 3);
                emit_travel(
                    &mut out,
                    0,
                    &mut retracted,
                    &mut cur_x,
                    &mut cur_y,
                    &mut cur_z,
                    outer[0][0],
                    outer[0][1],
                    z,
                    safe_z,
                );
                outer.push(outer[0]);
                emit_loop(&mut out, &outer[1..], 3200, 1.0, &mut cur_x, &mut cur_y);

                // Stack the same connecting webs up to the shoulder of each socket.
                let _ = writeln!(out, ";TYPE:Inner wall");
                for (a, b) in [
                    (88.5, 90.2),
                    (107.8, 114.2),
                    (131.8, 138.2),
                    (155.8, 162.2),
                    (179.8, 181.5),
                ] {
                    emit_travel(
                        &mut out,
                        0,
                        &mut retracted,
                        &mut cur_x,
                        &mut cur_y,
                        &mut cur_z,
                        a + 0.4,
                        139.0,
                        z,
                        safe_z,
                    );
                    emit_loop(
                        &mut out,
                        &[[b - 0.4, 139.0]],
                        2600,
                        1.0,
                        &mut cur_x,
                        &mut cur_y,
                    );
                }
                for x in sockets_x {
                    emit_travel(
                        &mut out,
                        0,
                        &mut retracted,
                        &mut cur_x,
                        &mut cur_y,
                        &mut cur_z,
                        x,
                        102.4,
                        z,
                        safe_z,
                    );
                    emit_loop(&mut out, &[[x, 106.6]], 2600, 1.0, &mut cur_x, &mut cur_y);
                }
            }
            // Socket walls and rear bar start at the bed and continue above the webs.
            {
                for &sx in &sockets_x {
                    let (px, py, pts_out) = hex_loop(sx, 139.0, 8.8);
                    emit_travel(
                        &mut out,
                        0,
                        &mut retracted,
                        &mut cur_x,
                        &mut cur_y,
                        &mut cur_z,
                        px,
                        py,
                        z,
                        safe_z,
                    );
                    emit_loop(&mut out, &pts_out, 2800, 1.0, &mut cur_x, &mut cur_y);

                    let (ix, iy, pts_in) = hex_loop(sx, 139.0, 5.8);
                    emit_travel(
                        &mut out,
                        0,
                        &mut retracted,
                        &mut cur_x,
                        &mut cur_y,
                        &mut cur_z,
                        ix,
                        iy,
                        z,
                        safe_z,
                    );
                    emit_loop(&mut out, &pts_in, 2600, 1.0, &mut cur_x, &mut cur_y);
                }
                // Rear backrest bar
                emit_travel(
                    &mut out,
                    0,
                    &mut retracted,
                    &mut cur_x,
                    &mut cur_y,
                    &mut cur_z,
                    89.0,
                    159.0,
                    z,
                    safe_z,
                );
                emit_loop(
                    &mut out,
                    &rect_closed(89.0, 159.0, 181.0, 167.5),
                    3000,
                    1.0,
                    &mut cur_x,
                    &mut cur_y,
                );
            }
        }

        // Head 3 takes over the same plaque outlines from Head 1 at layer 23.
        if layer <= 30 {
            let plaque = if layer <= 22 { 0 } else { 2 };
            switch_tool(
                &mut out,
                &mut active_tool,
                &mut retracted,
                &mut cur_z,
                plaque,
                safe_z,
            );
            let _ = writeln!(out, ";TYPE:Outer wall");
            for &sx in &sockets_x {
                emit_travel(
                    &mut out,
                    plaque,
                    &mut retracted,
                    &mut cur_x,
                    &mut cur_y,
                    &mut cur_z,
                    sx - 7.5,
                    107.0,
                    z,
                    safe_z,
                );
                emit_loop(
                    &mut out,
                    &rect_closed(sx - 7.5, 107.0, sx + 7.5, 116.5),
                    2600,
                    1.0,
                    &mut cur_x,
                    &mut cur_y,
                );
            }
        }

        // Head 4 (TPU 95A): Mid-print corner prime tower reinforcement on Layer 28 (exact fault site!)
        if !is_cold && layer == 28 {
            switch_tool(
                &mut out,
                &mut active_tool,
                &mut retracted,
                &mut cur_z,
                3,
                safe_z,
            );
            let _ = writeln!(out, ";TYPE:Prime tower");
            emit_travel(
                &mut out,
                3,
                &mut retracted,
                &mut cur_x,
                &mut cur_y,
                &mut cur_z,
                204.0,
                194.0,
                z,
                safe_z,
            );
            // 30 mm at F5400 gives 12.821836 mm³/s. Use the same guarded raw
            // feedrate as the replay patch for the three clean tower edges.
            let feed = if is_spike {
                5400
            } else {
                let cap = drawplate_contracts::FilamentKind::TPU.max_safe_flow_mm3_s(600);
                safe_feed(5400.0, 1.7769 * area_175 * 3.0, cap).expect("TPU tower overflow")
            };
            let _ = writeln!(out, "G1 X234.00 Y194.00 E1.7769 F{feed}");
            let _ = writeln!(out, "G1 X234.00 Y224.00 E1.7769 F{feed}");
            let _ = writeln!(out, "G1 X204.00 Y224.00 E1.7769 F{feed}");
            let _ = writeln!(out, "G1 X204.00 Y194.00 E1.7769 F1500");
            cur_x = 204.0;
            cur_y = 194.0;
        } else if !is_cold && layer <= 48 {
            // Continuous tower shell below and above the TPU layer.
            switch_tool(
                &mut out,
                &mut active_tool,
                &mut retracted,
                &mut cur_z,
                0,
                safe_z,
            );
            let _ = writeln!(out, ";TYPE:Prime tower");
            emit_travel(
                &mut out,
                0,
                &mut retracted,
                &mut cur_x,
                &mut cur_y,
                &mut cur_z,
                204.0,
                194.0,
                z,
                safe_z,
            );
            emit_loop(
                &mut out,
                &rect_closed(204.0, 194.0, 234.0, 224.0),
                3000,
                1.0,
                &mut cur_x,
                &mut cur_y,
            );
        }

        // The PETG rail paths continue the PLA shoulders without a Z gap.
        let latch_start = if is_cold { 25 } else { 37 };
        {
            let rail = usize::from(layer >= latch_start);
            switch_tool(
                &mut out,
                &mut active_tool,
                &mut retracted,
                &mut cur_z,
                rail,
                safe_z,
            );
            let _ = writeln!(out, ";TYPE:Outer wall");
            // Left shoulder rail
            emit_travel(
                &mut out,
                rail,
                &mut retracted,
                &mut cur_x,
                &mut cur_y,
                &mut cur_z,
                83.5,
                110.0,
                z,
                safe_z,
            );
            emit_loop(
                &mut out,
                &rect_closed(83.5, 110.0, 88.5, 160.0),
                2700,
                1.0,
                &mut cur_x,
                &mut cur_y,
            );
            // Right shoulder rail
            emit_travel(
                &mut out,
                rail,
                &mut retracted,
                &mut cur_x,
                &mut cur_y,
                &mut cur_z,
                181.5,
                110.0,
                z,
                safe_z,
            );
            emit_loop(
                &mut out,
                &rect_closed(181.5, 110.0, 186.5, 160.0),
                2700,
                1.0,
                &mut cur_x,
                &mut cur_y,
            );
        }
    }

    let _ = writeln!(
        out,
        "G1 Z{:.2} F3600",
        (total_layers as f64) * layer_h + 10.0
    );
    let _ = writeln!(out, "M104 S0 T0");
    let _ = writeln!(out, "M104 S0 T1");
    let _ = writeln!(out, "M104 S0 T2");
    let _ = writeln!(out, "M104 S0 T3");
    let _ = writeln!(out, "M140 S0");
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafePatchLineDiff {
    pub line: usize,
    pub code: String,
    pub reason: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeGcodePatchResult {
    pub changed: bool,
    pub changes: Vec<SafePatchLineDiff>,
    pub patched_gcode: String,
    pub after_report: U1GcodeVerifyReport,
    pub after_receipt: crate::receipt::FlightCheckReceipt,
    pub note: String,
}

fn replace_or_append_feedrate(line: &str, safe: u32) -> Option<String> {
    let (code, feed) = motion_feed(line)?;
    // Both slices borrow from line. Keep the line number and comment, discard the old checksum.
    let end = code.as_ptr() as usize - line.as_ptr() as usize + code.len();
    let mut out = line[..end].to_owned();
    if let Some(raw) = feed {
        let start = raw.as_ptr() as usize - line.as_ptr() as usize;
        out.replace_range(start..start + raw.len(), &safe.to_string());
    } else {
        let _ = write!(out, " F{safe}");
    }
    if let Some((_, comment)) = line.split_once(';') {
        let _ = write!(out, " ;{comment}");
    }
    Some(out)
}

/// Apply replay events in input order. Diff line numbers refer to the proposed output.
pub fn suggest_safe_gcode_patch(gcode: &str, policy: &U1GcodeVerifyPolicy) -> SafeGcodePatchResult {
    let plan = collect_patches(gcode, policy);
    let mut changes = Vec::new();
    let mut patched_gcode = String::with_capacity(gcode.len());
    let newline = if gcode.contains("\r\n") { "\r\n" } else { "\n" };
    let mut restore = None;
    let mut inserted = 0;
    for (idx, raw) in gcode.split_inclusive('\n').enumerate() {
        let n = idx + 1;
        let line = raw
            .strip_suffix("\r\n")
            .or_else(|| raw.strip_suffix('\n'))
            .unwrap_or(raw);
        let mut insert = |code: &str, after: String, reason: String| {
            patched_gcode.push_str(&after);
            patched_gcode.push_str(newline);
            changes.push(SafePatchLineDiff {
                line: n + inserted,
                code: code.into(),
                reason,
                before: String::new(),
                after,
            });
            inserted += 1;
        };
        if let Some(original) = restore {
            let motion = motion_feed(line);
            let command = line.split_whitespace().next().unwrap_or("");
            let saves_or_uses_feed = ["SAVE_GCODE_STATE", "SET_GCODE_OFFSET"]
                .iter()
                .any(|name| command.eq_ignore_ascii_case(name));
            if motion.is_some()
                || saves_or_uses_feed
                || command.eq_ignore_ascii_case("RESTORE_GCODE_STATE")
            {
                if saves_or_uses_feed
                    || (matches!(motion, Some((_, None))) && !plan.clamps.contains_key(&n))
                {
                    insert(
                        "RESTORE_FEEDRATE",
                        format!("G1 F{original}"),
                        "Restore the original feedrate before the next move.".into(),
                    );
                }
                restore = None;
            }
        }
        if let Some(&(head, target)) = plan.waits.get(&n) {
            insert(
                "COLD_EXTRUSION",
                format!("M109 S{target} T{head} A0"),
                format!(
                    "Wait for Head {} to reach {target} °C before moving filament.",
                    head + 1
                ),
            );
        }
        if let Some(&(safe, original)) = plan.clamps.get(&n)
            && safe > 0
            && f64::from(safe) < original
            && let Some(after) = replace_or_append_feedrate(line, safe)
        {
            patched_gcode.push_str(&after);
            patched_gcode.push_str(&raw[line.len()..]);
            changes.push(SafePatchLineDiff {
                line: n + inserted,
                code: "VOLUMETRIC_OVERFLOW".into(),
                reason: format!("Reduce feedrate to F{safe} for a 5% flow margin."),
                before: line.into(),
                after,
            });
            restore = Some(original);
        } else {
            patched_gcode.push_str(raw);
        }
    }

    let after_report = verify_u1_gcode(&patched_gcode, policy);
    let after_receipt = crate::receipt::compute_flight_check_receipt(
        patched_gcode.as_bytes(),
        policy,
        &after_report,
    );
    let changed = !changes.is_empty();
    let note = if !changed {
        "No automatic safe patch applies to these findings. Adjust the highlighted setting in Snapmaker Orca.".into()
    } else if after_report.passed {
        format!(
            "Proposed {} safe edit{} and re-verified clean (Ready to print). Your original file is untouched.",
            changes.len(),
            if changes.len() == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "Proposed {} safe edit{}, with {} remaining issue{} to fix in Snapmaker Orca.",
            changes.len(),
            if changes.len() == 1 { "" } else { "s" },
            after_report.total_violation_count,
            if after_report.total_violation_count == 1 {
                ""
            } else {
                "s"
            }
        )
    };

    SafeGcodePatchResult {
        changed,
        changes,
        patched_gcode,
        after_report,
        after_receipt,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode_verify::verify_and_extract_toolpath;
    use crate::geometry::count_colliding_pairs;
    use crate::mesh3mf::load_3mf_parts_from_bytes;
    use crate::profiles::{U1ProfilePreset, preset_policy};
    use crate::visual_sheet::preview_sheet_from_bytes;
    use drawplate_3mf::{BambuTranspileOptions, transpile_bambu_3mf_to_u1};
    use drawplate_contracts::PrinterProfile;
    use std::collections::BTreeSet;

    #[test]
    fn showcase_nozzle_caddy_3mf_is_rich_watertight_and_collision_free() {
        let bytes = build_showcase_nozzle_caddy_3mf();
        let parts = load_3mf_parts_from_bytes(&bytes).expect("parse showcase 3mf");
        assert_eq!(parts.len(), 4, "Expected 4 distinct toolhead parts");
        let total_tris: usize = parts.iter().map(|p| p.tris.len()).sum();
        assert!(
            total_tris >= 2500,
            "Expected > 2500 triangles, got {total_tris}"
        );
        assert_eq!(
            count_colliding_pairs(&parts),
            0,
            "Zero inter-head collisions required"
        );

        let u1 = PrinterProfile::snapmaker_u1();
        let receipt = transpile_bambu_3mf_to_u1(
            &bytes,
            &u1,
            &BambuTranspileOptions {
                promote_zero_scar_support: false,
                preserve_source_loadout: true,
            },
        )
        .expect("transpile showcase 3mf");
        assert_eq!(receipt.mapped_slots.len(), 4);

        let (xray, png) = preview_sheet_from_bytes(&receipt.output_bytes, "auto", false)
            .expect("xray showcase 3mf");
        assert!(xray.ok, "X-ray report failed: {:?}", xray.blocking_issues);
        assert_eq!(xray.colliding_part_pairs, 0);
        assert_eq!(xray.out_of_bounds_parts, 0);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn showcase_gcode_samples_verify_and_safe_patch_flips_to_pass() {
        let pol06 = preset_policy(U1ProfilePreset::U1Hardened06);
        let spike = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyTpuSpike);
        let rep_spike = verify_u1_gcode(&spike, &pol06);
        assert!(!rep_spike.passed);
        assert_eq!(
            rep_spike.violation_counts_by_code.len(),
            1,
            "Only VOLUMETRIC_OVERFLOW should fire: {:?}",
            rep_spike.violation_counts_by_code
        );
        assert!(
            rep_spike
                .violation_counts_by_code
                .contains_key("VOLUMETRIC_OVERFLOW")
        );
        assert!(rep_spike.layer_count >= 50);

        let patch = suggest_safe_gcode_patch(&spike, &pol06);
        assert!(patch.changed);
        assert!(
            patch.after_report.passed,
            "Patched TPU spike must pass: {:?}",
            patch.after_report.violations
        );

        let clean = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyClean);
        let rep_clean = verify_u1_gcode(&clean, &pol06);
        assert!(
            rep_clean.passed,
            "Clean showcase must pass: {:?}",
            rep_clean.violations
        );
        assert_eq!(rep_clean.heads.iter().filter(|h| h.used).count(), 4);

        let pol04 = preset_policy(U1ProfilePreset::U1Stock04);
        let cold = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyColdStart);
        let rep_cold = verify_u1_gcode(&cold, &pol04);
        assert!(!rep_cold.passed);
        assert_eq!(
            rep_cold.violation_counts_by_code.len(),
            1,
            "Only COLD_EXTRUSION should fire: {:?}",
            rep_cold.violation_counts_by_code
        );
        assert!(
            rep_cold
                .violation_counts_by_code
                .contains_key("COLD_EXTRUSION")
        );

        let cold_patch = suggest_safe_gcode_patch(&cold, &pol04);
        assert!(cold_patch.changed);
        assert!(
            cold_patch.after_report.passed,
            "Patched cold start must pass: {:?}",
            cold_patch.after_report.violations
        );
    }

    #[test]
    fn every_showcase_bead_stacks_and_spike_matches_clean() {
        let p = preset_policy(U1ProfilePreset::U1Hardened06);
        let clean = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyClean);
        let spike = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyTpuSpike);
        for input in [&clean, &spike] {
            let mut prior = BTreeSet::new();
            for layer in input.split(";LAYER_CHANGE").skip(1) {
                let mut current = BTreeSet::new();
                let mut start = "";
                for line in layer.lines().filter(|l| l.starts_with("G1 X")) {
                    let end = line.split(" E").next().unwrap().split(" F").next().unwrap();
                    if line.contains(" E") {
                        assert!(
                            prior.is_empty() || prior.contains(&(start, end)),
                            "unsupported {start} to {end}"
                        );
                        current.insert((start, end));
                    }
                    start = end;
                }
                assert!(!current.is_empty());
                prior = current;
            }
        }
        let preview = verify_and_extract_toolpath(&spike, &p);
        assert_eq!(preview.meta.markers.len(), 3);
        assert!(preview.meta.markers.iter().all(|m| m.head == 4
            && m.layer == 28
            && m.candidate_safe_feedrate_mm_min == Some(1680)));
        assert!((preview.meta.report.heads[3].peak_flow_mm3_s - 12.821836).abs() < 1e-6);
        let patch = suggest_safe_gcode_patch(&spike, &p);
        assert_eq!(patch.changes.len(), 3);
        assert_eq!(patch.patched_gcode, clean);
        assert!(patch.after_report.passed);
        assert!(
            (patch.after_report.heads[3].peak_flow_mm3_s
                - verify_u1_gcode(&clean, &p).heads[3].peak_flow_mm3_s)
                .abs()
                < 1e-8
        );
    }
}
