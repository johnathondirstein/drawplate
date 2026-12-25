#![forbid(unsafe_code)]

//! Test shapes and test slices, all made here.
//!
//! - [`Mesh`]: straight prisms, cones and their damaged relatives. Use it as a [`Body`] or put it
//!   in a 3MF with [`project`].
//! - [`Plan`]: explicit lines per layer. The same plan gives [`Paths`] straight away or Orca-style
//!   G-code text, so a rule can be tested without the reader and the reader against known numbers.
//!
//! These prove the logic. They do not prove how a real Orca slice looks.

use super::types::{Body, Layer, Line, LineKind, Paths};
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

pub(crate) type P = [f64; 2];

// ---------------------------------------------------------------------------------------------
// Outlines, counter-clockwise
// ---------------------------------------------------------------------------------------------

pub(crate) fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<P> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// A square or rectangle by its centre and sides.
pub(crate) fn centred(c: P, w: f64, h: f64) -> Vec<P> {
    rect(
        c[0] - w / 2.0,
        c[1] - h / 2.0,
        c[0] + w / 2.0,
        c[1] + h / 2.0,
    )
}

pub(crate) fn circle(c: P, r: f64, n: usize) -> Vec<P> {
    (0..n)
        .map(|i| TAU * i as f64 / n as f64)
        .map(|t| [c[0] + r * t.cos(), c[1] + r * t.sin()])
        .collect()
}

/// A plus sign: `arm` from the centre to the end of each arm, `width` across an arm.
pub(crate) fn cross(c: P, arm: f64, width: f64) -> Vec<P> {
    let (a, w) = (arm, width / 2.0);
    [
        [a, -w],
        [a, w],
        [w, w],
        [w, a],
        [-w, a],
        [-w, w],
        [-a, w],
        [-a, -w],
        [-w, -w],
        [-w, -a],
        [w, -a],
        [w, -w],
    ]
    .map(|[x, y]| [c[0] + x, c[1] + y])
    .to_vec()
}

/// Moves every side of a counter-clockwise outline outward by `d`, or inward when negative. It
/// does not clean up an outline that folds over itself, so keep `d` small against the shape.
pub(crate) fn grow(outline: &[P], d: f64) -> Vec<P> {
    let n = outline.len();
    let side = |i: usize| {
        let (a, b) = (outline[i % n], outline[(i + 1) % n]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        [(b[1] - a[1]) / len, (a[0] - b[0]) / len]
    };
    (0..n)
        .map(|i| {
            let (m, k) = (side(i + n - 1), side(i));
            // Both sides move by d, so the corner moves by d / (1 + cos) along their sum.
            let s = d / (1.0 + m[0] * k[0] + m[1] * k[1]);
            [
                outline[i][0] + s * (m[0] + k[0]),
                outline[i][1] + s * (m[1] + k[1]),
            ]
        })
        .collect()
}

/// Signed area, positive when counter-clockwise.
pub(crate) fn area(outline: &[P]) -> f64 {
    let n = outline.len();
    (0..n)
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % n]);
            a[0] * b[1] - a[1] * b[0]
        })
        .sum::<f64>()
        / 2.0
}

fn turn(a: P, b: P, c: P) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Cuts a flat shape with holes into triangles. Returns the points it used, outline first and
/// then every hole, and the triangles, all counter-clockwise.
fn triangulate(outline: &[P], holes: &[Vec<P>]) -> (Vec<P>, Vec<[usize; 3]>) {
    let mut points = outline.to_vec();
    let mut ring: Vec<usize> = (0..outline.len()).collect();
    let mut rings: Vec<Vec<usize>> = vec![ring.clone()];
    for hole in holes {
        let from = points.len();
        points.extend(hole);
        rings.push((from..points.len()).rev().collect());
    }
    let sides: Vec<(usize, usize)> = rings
        .iter()
        .flat_map(|r| (0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()])))
        .collect();
    let mut bridges: Vec<(usize, usize)> = Vec::new();
    let mut open: Vec<Vec<usize>> = rings.split_off(1);
    while !open.is_empty() {
        // The shortest link to a hole that crosses nothing.
        let mut best: Option<(f64, usize, usize, usize)> = None;
        for (h, hole) in open.iter().enumerate() {
            for (j, &q) in hole.iter().enumerate() {
                for (i, &p) in ring.iter().enumerate() {
                    let (a, b) = (points[p], points[q]);
                    let d = (a[0] - b[0]).hypot(a[1] - b[1]);
                    if best.is_none_or(|(old, ..)| d < old - 1e-12)
                        && !sides.iter().chain(&bridges).any(|&(s, e)| {
                            let (s, e) = (points[s], points[e]);
                            ![s, e].iter().any(|c| *c == a || *c == b)
                                && turn(a, b, s) * turn(a, b, e) <= 0.0
                                && turn(s, e, a) * turn(s, e, b) <= 0.0
                        })
                    {
                        best = Some((d, h, j, i));
                    }
                }
            }
        }
        let (_, h, j, i) = best.expect("a hole outside its outline");
        let hole = open.remove(h);
        bridges.push((ring[i], hole[j]));
        let link: Vec<usize> = (0..=hole.len())
            .map(|k| hole[(j + k) % hole.len()])
            .chain([ring[i]])
            .collect();
        ring.splice(i + 1..i + 1, link);
    }

    let mut tris = Vec::new();
    while ring.len() > 3 {
        let n = ring.len();
        let corner = |i: usize| [ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]];
        let is_ear = |i: usize| {
            let [a, b, c] = corner(i).map(|k| points[k]);
            turn(a, b, c) > 1e-12
                && !ring.iter().any(|&k| {
                    let p = points[k];
                    ![a, b, c].contains(&p)
                        && turn(a, b, p) >= 0.0
                        && turn(b, c, p) >= 0.0
                        && turn(c, a, p) >= 0.0
                })
        };
        let i = (0..n)
            .find(|&i| is_ear(i))
            .expect("a shape that cannot be cut");
        tris.push(corner(i));
        ring.remove(i);
    }
    tris.push([ring[0], ring[1], ring[2]]);
    (points, tris)
}

// ---------------------------------------------------------------------------------------------
// Meshes
// ---------------------------------------------------------------------------------------------

/// A closed surface facing outward, until a test damages it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mesh {
    pub verts: Vec<[f64; 3]>,
    pub tris: Vec<[u32; 3]>,
    /// Raw paint string per triangle, empty for none.
    pub paint: Vec<String>,
}

impl Mesh {
    /// A straight prism. Outline and holes are all counter-clockwise.
    pub fn prism(outline: &[P], holes: &[Vec<P>], z0: f64, z1: f64) -> Self {
        let (points, caps) = triangulate(outline, holes);
        let n = points.len() as u32;
        let mut out = Self::default();
        for z in [z0, z1] {
            out.verts.extend(points.iter().map(|p| [p[0], p[1], z]));
        }
        for cap in caps {
            let [a, b, c] = cap.map(|i| i as u32);
            out.tris.push([a, c, b]);
            out.tris.push([a + n, b + n, c + n]);
        }
        let mut from = 0u32;
        for (i, ring) in std::iter::once(outline)
            .chain(holes.iter().map(Vec::as_slice))
            .enumerate()
        {
            let len = ring.len() as u32;
            for k in 0..len {
                let (mut a, mut b) = (from + k, from + (k + 1) % len);
                if i > 0 {
                    std::mem::swap(&mut a, &mut b);
                }
                out.tris.push([a, b, b + n]);
                out.tris.push([a, b + n, a + n]);
            }
            from += len;
        }
        out.paint = vec![String::new(); out.tris.len()];
        out
    }

    pub fn block([x0, y0, z0]: [f64; 3], [x1, y1, z1]: [f64; 3]) -> Self {
        Self::prism(&rect(x0, y0, x1, y1), &[], z0, z1)
    }

    /// Round, `r0` at the bottom and `r1` at the top. `r1 = 0` gives a point.
    pub fn cone(c: P, [r0, r1]: [f64; 2], z0: f64, z1: f64, n: usize) -> Self {
        let mut out = Self::prism(&circle(c, 1.0, n), &[], z0, z1);
        for (i, v) in out.verts.iter_mut().enumerate() {
            let r = if i < n { r0 } else { r1 };
            (v[0], v[1]) = (c[0] + (v[0] - c[0]) * r, c[1] + (v[1] - c[1]) * r);
        }
        if r1 == 0.0 {
            // All top corners are one point now: make them one corner and drop the flat faces.
            for t in &mut out.tris {
                *t = t.map(|i| i.min(n as u32));
            }
            out.verts.truncate(n + 1);
            out.tris
                .retain(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]);
            out.paint.truncate(out.tris.len());
        }
        out
    }

    /// Both surfaces in one mesh, overlapping or not. Nothing is joined.
    pub fn with(mut self, other: Self) -> Self {
        let n = self.verts.len() as u32;
        self.verts.extend(other.verts);
        self.tris
            .extend(other.tris.iter().map(|t| t.map(|i| i + n)));
        self.paint.extend(other.paint);
        self
    }

    /// Moves every corner. A mapping that mirrors also turns the surface inside out.
    pub fn mapped(mut self, f: impl Fn([f64; 3]) -> [f64; 3]) -> Self {
        for v in &mut self.verts {
            *v = f(*v);
        }
        self
    }

    pub fn moved(self, d: [f64; 3]) -> Self {
        self.mapped(|v| [v[0] + d[0], v[1] + d[1], v[2] + d[2]])
    }

    /// Faces inward. Inside another mesh this makes a cavity.
    pub fn inside_out(mut self) -> Self {
        for t in &mut self.tris {
            t.swap(1, 2);
        }
        self
    }

    /// Leaves out the triangles whose centre `pick` accepts, which tears the surface.
    pub fn torn(mut self, pick: impl Fn([f64; 3]) -> bool) -> Self {
        let keep: Vec<bool> = (0..self.tris.len())
            .map(|i| !pick(self.centre(i).0))
            .collect();
        let mut at = keep.iter();
        self.tris.retain(|_| *at.next().unwrap());
        let mut at = keep.iter();
        self.paint.retain(|_| *at.next().unwrap());
        self
    }

    /// Paints every triangle that `pick` accepts, by its centre and outward normal. `4`, `8`,
    /// `0C` and `1C` are heads 1 to 4. Anything longer paints a face in pieces.
    pub fn painted(mut self, paint: &str, pick: impl Fn([f64; 3], [f64; 3]) -> bool) -> Self {
        for i in 0..self.tris.len() {
            let (c, n) = self.centre(i);
            if pick(c, n) {
                self.paint[i] = paint.to_owned();
            }
        }
        self
    }

    fn corners(&self, i: usize) -> [[f64; 3]; 3] {
        self.tris[i].map(|v| self.verts[v as usize])
    }

    /// Centre and unit normal of a triangle.
    pub fn centre(&self, i: usize) -> ([f64; 3], [f64; 3]) {
        let [a, b, c] = self.corners(i);
        let u: [f64; 3] = std::array::from_fn(|k| b[k] - a[k]);
        let v: [f64; 3] = std::array::from_fn(|k| c[k] - a[k]);
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let len = n.iter().map(|x| x * x).sum::<f64>().sqrt();
        (
            std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0),
            n.map(|x| x / len),
        )
    }

    /// Signed: negative for a surface that faces inward.
    pub fn volume(&self) -> f64 {
        (0..self.tris.len())
            .map(|i| {
                let [a, b, c] = self.corners(i);
                a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum::<f64>()
            / 6.0
    }

    /// The mesh as the loader hands it on, without a 3MF in between.
    pub fn body(&self, item: usize, head: u8) -> Body {
        let mut split = Vec::new();
        let paint = self
            .paint
            .iter()
            .enumerate()
            .map(|(i, p)| match p.as_str() {
                "" => 0,
                "4" => 1,
                "8" => 2,
                "0C" => 3,
                "1C" => 4,
                raw => {
                    split.push((i as u32, raw.into()));
                    255
                }
            })
            .collect();
        Body {
            item,
            head,
            verts: self.verts.clone(),
            tris: self.tris.clone(),
            paint,
            split,
            swapped: false,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 3MF files
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct Volume {
    pub mesh: Mesh,
    /// `normal_part`, `negative_part`, `modifier_part`, `support_blocker`, ...
    pub subtype: &'static str,
    pub head: u8,
}

#[derive(Debug, Clone)]
pub(crate) struct Thing {
    pub name: String,
    pub volumes: Vec<Volume>,
    /// Counted from 1.
    pub plate: usize,
    /// The nine turn and scale numbers of the placement.
    pub turn: [f64; 9],
}

/// One printed object. Its mesh is in plate coordinates.
pub(crate) fn thing(name: &str, plate: usize, mesh: Mesh, head: u8) -> Thing {
    Thing {
        name: name.to_owned(),
        volumes: vec![Volume {
            mesh,
            subtype: "normal_part",
            head,
        }],
        plate,
        turn: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    }
}

/// The files of a project the way Orca lays them out: a root model, one model file per object
/// (`3D/Objects/object_1.model` and so on) and the settings. With `list_parts` off, the plates
/// name none of their parts, as many real files do.
pub(crate) fn project(
    things: &[Thing],
    plates: usize,
    settings: serde_json::Value,
    list_parts: bool,
) -> Vec<(String, Vec<u8>)> {
    let cols = (plates as f64).sqrt().ceil() as usize;
    let (mut resources, mut build, mut config) = (String::new(), String::new(), String::new());
    let mut files = Vec::new();
    for (i, thing) in things.iter().enumerate() {
        let (id, file) = (100 + i, format!("3D/Objects/object_{}.model", i + 1));
        let mut objects = String::new();
        write!(resources, r#"<object id="{id}" type="model"><components>"#).unwrap();
        write!(
            config,
            r#"<object id="{id}"><metadata key="name" value="{}"/><metadata key="extruder" value="{}"/>"#,
            thing.name, thing.volumes[0].head
        )
        .unwrap();
        for (k, volume) in thing.volumes.iter().enumerate() {
            let part = k + 1;
            write!(
                resources,
                r#"<component p:path="/{file}" objectid="{part}"/>"#
            )
            .unwrap();
            write!(
                config,
                r#"<part id="{part}" subtype="{}"><metadata key="extruder" value="{}"/></part>"#,
                volume.subtype, volume.head
            )
            .unwrap();
            write!(
                objects,
                r#"<object id="{part}" type="model"><mesh><vertices>"#
            )
            .unwrap();
            for [x, y, z] in &volume.mesh.verts {
                write!(objects, r#"<vertex x="{x}" y="{y}" z="{z}"/>"#).unwrap();
            }
            objects.push_str("</vertices><triangles>");
            for ([a, b, c], paint) in volume.mesh.tris.iter().zip(&volume.mesh.paint) {
                write!(objects, r#"<triangle v1="{a}" v2="{b}" v3="{c}""#).unwrap();
                if !paint.is_empty() {
                    write!(objects, r#" paint_color="{paint}""#).unwrap();
                }
                objects.push_str("/>");
            }
            objects.push_str("</triangles></mesh></object>");
        }
        resources.push_str("</components></object>");
        config.push_str("</object>");
        let at = thing.plate - 1;
        let turn: Vec<String> = thing.turn.iter().map(f64::to_string).collect();
        write!(
            build,
            r#"<item objectid="{id}" transform="{} {} {} 0" printable="1"/>"#,
            turn.join(" "),
            324 * (at % cols),
            -324 * (at / cols) as i64
        )
        .unwrap();
        files.push((
            file,
            format!("<model unit=\"millimeter\"><resources>{objects}</resources><build/></model>")
                .into_bytes(),
        ));
    }
    for plate in 1..=plates {
        write!(
            config,
            r#"<plate><metadata key="plater_id" value="{plate}"/>"#
        )
        .unwrap();
        for (i, _) in things
            .iter()
            .enumerate()
            .filter(|(_, t)| list_parts && t.plate == plate)
        {
            write!(config, r#"<model_instance><metadata key="object_id" value="{}"/><metadata key="instance_id" value="0"/></model_instance>"#, 100 + i).unwrap();
        }
        config.push_str("</plate>");
    }
    let mut settings = settings;
    settings["printer_model"] = "Snapmaker U1".into();
    files.push(("3D/3dmodel.model".to_owned(), format!("<model unit=\"millimeter\"><resources>{resources}</resources><build>{build}</build></model>").into_bytes()));
    files.push((
        "Metadata/model_settings.config".to_owned(),
        format!("<config>{config}</config>").into_bytes(),
    ));
    files.push((
        "Metadata/project_settings.config".to_owned(),
        settings.to_string().into_bytes(),
    ));
    files
}

/// Adds sliced plates, so the project becomes a `.gcode.3mf`. Plates count from 1.
pub(crate) fn sliced(
    mut files: Vec<(String, Vec<u8>)>,
    plates: &[(u32, String)],
) -> Vec<(String, Vec<u8>)> {
    for (n, gcode) in plates {
        files.push((
            format!("Metadata/plate_{n}.gcode"),
            gcode.clone().into_bytes(),
        ));
    }
    files
}

pub(crate) fn pack(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let files: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    crate::write_pkzip_stored_bytes(&files)
}

// ---------------------------------------------------------------------------------------------
// Slices
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Op {
    Layer { top: f64, h: f64 },
    Head(u8),
    Label(LineKind),
    Run(Vec<P>, f64),
    Raw(String),
}

/// Commanded lines, layer by layer. Every line knows its width, so its plastic is known exactly.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    ops: Vec<Op>,
    /// Layer height and line width now in force.
    pub h: f64,
    pub w: f64,
    pub flow: f64,
    pub diameter: f64,
    pub relative_e: bool,
    /// Extra settings for the footer.
    pub footer: Vec<(String, String)>,
}

fn label(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Outer => "Outer wall",
        LineKind::Overhang => "Overhang wall",
        LineKind::Inner => "Inner wall",
        LineKind::Fill => "Internal solid infill",
        LineKind::Brim => "Brim",
        LineKind::Support => "Support",
        LineKind::Unknown => "",
    }
}

impl Plan {
    /// 0.62 mm lines and the 0.95 flow of the known case.
    pub fn new() -> Self {
        Self {
            ops: Vec::new(),
            h: 0.2,
            w: 0.62,
            flow: 0.95,
            diameter: 1.75,
            relative_e: true,
            footer: Vec::new(),
        }
    }

    pub fn layer(&mut self, top: f64, h: f64) -> &mut Self {
        self.h = h;
        self.ops.push(Op::Layer { top, h });
        self
    }

    /// `count` layers of height `h` from the bed up, each drawn by `draw(plan, number from 0)`.
    pub fn stack(&mut self, count: usize, h: f64, draw: impl Fn(&mut Self, usize)) -> &mut Self {
        for i in 0..count {
            self.layer((i + 1) as f64 * h, h);
            draw(self, i);
        }
        self
    }

    /// 1 to 4.
    pub fn head(&mut self, head: u8) -> &mut Self {
        self.ops.push(Op::Head(head));
        self
    }

    /// Writes a `;TYPE:` line. `Unknown` writes none, so the label before it goes on.
    pub fn label(&mut self, kind: LineKind) -> &mut Self {
        self.ops.push(Op::Label(kind));
        self
    }

    /// One connected path in the current width.
    pub fn run(&mut self, points: &[P]) -> &mut Self {
        self.ops.push(Op::Run(points.to_vec(), self.w));
        self
    }

    /// The same, back to its start.
    pub fn ring(&mut self, points: &[P]) -> &mut Self {
        let mut points = points.to_vec();
        points.push(points[0]);
        self.run(&points)
    }

    /// A G-code line as it is. Only shows up in [`Plan::gcode`].
    pub fn raw(&mut self, line: &str) -> &mut Self {
        self.ops.push(Op::Raw(line.to_owned()));
        self
    }

    /// Width of a solid block with the same plastic, for a line of width `w`.
    pub fn block_width(&self, w: f64) -> f64 {
        w - self.h * (1.0 - PI / 4.0)
    }

    /// `count` walls that follow an outline and its holes: the outer one half a line inside the
    /// material, the others side by side behind it.
    pub fn walls(&mut self, outline: &[P], holes: &[Vec<P>], count: usize) -> &mut Self {
        let pitch = self.block_width(self.w);
        for i in 0..count {
            let kind = [LineKind::Outer, LineKind::Inner][i.min(1)];
            let inset = self.w / 2.0 + pitch * i as f64;
            self.label(kind).ring(&grow(outline, -inset));
            for hole in holes {
                self.ring(&grow(hole, inset));
            }
        }
        self
    }

    /// Straight infill along X that stays `inset` away from the outline and its holes.
    pub fn fill(&mut self, outline: &[P], holes: &[Vec<P>], inset: f64) -> &mut Self {
        self.label(LineKind::Fill);
        let mut rings = vec![grow(outline, -inset)];
        rings.extend(holes.iter().map(|h| grow(h, inset)));
        let ys = rings[0].iter().map(|p| p[1]);
        let (low, high) = ys.fold((f64::MAX, f64::MIN), |(l, h), y| (l.min(y), h.max(y)));
        let rows = ((high - low) / self.block_width(self.w)).round().max(1.0) as usize;
        for row in 0..rows {
            let y = low + (high - low) * (row as f64 + 0.5) / rows as f64;
            let mut xs: Vec<f64> = rings
                .iter()
                .flat_map(|r| (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()])))
                .filter(|(a, b)| (a[1] > y) != (b[1] > y))
                .map(|(a, b)| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]))
                .collect();
            xs.sort_by(f64::total_cmp);
            for x in xs.as_chunks::<2>().0.iter().filter(|x| x[1] - x[0] > 0.05) {
                self.run(&[[x[0], y], [x[1], y]]);
            }
        }
        self
    }

    /// `count` walls and infill for the rest: an ordinary solid layer.
    pub fn solid(&mut self, outline: &[P], holes: &[Vec<P>], count: usize) -> &mut Self {
        let inset = self.w / 2.0 + self.block_width(self.w) * (count as f64 - 0.5);
        self.walls(outline, holes, count)
            .fill(outline, holes, inset)
    }

    /// The plan as the reader should hand it on. Support lines go to the part layer that holds
    /// their height, and layers without part lines disappear.
    pub fn paths(&self) -> Paths {
        let mut drawn: Vec<(f64, f64, Vec<Line>)> = Vec::new();
        let mut support: Vec<(f64, Line)> = Vec::new();
        let mut out = Paths::default();
        let (mut kind, mut head, mut widths) = (LineKind::Unknown, 1, Vec::new());
        for op in &self.ops {
            match op {
                Op::Layer { top, h } => {
                    if matches!(kind, LineKind::Brim) {
                        kind = LineKind::Unknown;
                    }
                    drawn.push((*top, *h, Vec::new()));
                }
                Op::Head(n) => (head, kind) = (*n, LineKind::Unknown),
                Op::Label(k) => kind = *k,
                Op::Raw(_) => {}
                Op::Run(points, w) => {
                    let (top, h, lines) = drawn.last_mut().expect("a layer first");
                    if kind == LineKind::Outer {
                        widths.push(*w);
                    }
                    for pair in points.windows(2) {
                        let line = Line {
                            a: pair[0].map(|x| x as f32),
                            b: pair[1].map(|x| x as f32),
                            v: (w - *h * (1.0 - PI / 4.0)) as f32,
                            w: *w as f32,
                            kind,
                            head,
                        };
                        match kind {
                            LineKind::Brim => out.brim.push(line),
                            LineKind::Support => support.push((*top, line)),
                            _ => lines.push(line),
                        }
                    }
                }
            }
        }
        drawn.retain(|(.., lines)| !lines.is_empty());
        for (i, (top, h, lines)) in drawn.iter().enumerate() {
            let below = i.checked_sub(1).map_or(f64::MIN, |i| drawn[i].0);
            let (from, held) = (out.lines.len(), out.support.len());
            out.lines.extend(lines);
            out.support.extend(
                support
                    .iter()
                    .filter(|(z, _)| *z > below + 1e-9 && *z <= top + 1e-9)
                    .map(|(_, line)| line),
            );
            out.layers.push(Layer {
                top: *top,
                h: *h,
                lines: from..out.lines.len(),
                support: held..out.support.len(),
            });
        }
        widths.sort_by(f64::total_cmp);
        out.lw = widths.get(widths.len() / 2).copied().unwrap_or(self.w);
        out
    }

    /// The plan as Orca writes it, settings footer included.
    pub fn gcode(&self) -> String {
        let mut out =
            String::from("; HEADER_BLOCK_START\n; HEADER_BLOCK_END\nG90\nM83\nT0\nG92 E0\n");
        if !self.relative_e {
            out.push_str("M82\n");
        }
        let mut e = 0.0;
        let mut h = self.h;
        let mut width = 0.0;
        for op in &self.ops {
            match op {
                Op::Layer { top, h: height } => {
                    h = *height;
                    writeln!(
                        out,
                        ";LAYER_CHANGE\n;Z:{top:.4}\n;HEIGHT:{h:.4}\nG1 Z{top:.4} F600"
                    )
                    .unwrap();
                }
                Op::Head(n) => writeln!(out, "T{}", n - 1).unwrap(),
                Op::Label(LineKind::Unknown) => {}
                Op::Label(kind) => writeln!(out, ";TYPE:{}", label(*kind)).unwrap(),
                Op::Raw(line) => writeln!(out, "{line}").unwrap(),
                Op::Run(points, w) => {
                    if *w != width {
                        width = *w;
                        writeln!(out, ";WIDTH:{w:.4}").unwrap();
                    }
                    let per_mm = h * (w - h * (1.0 - PI / 4.0)) * self.flow
                        / (PI / 4.0 * self.diameter * self.diameter);
                    writeln!(out, "G1 X{:.3} Y{:.3} F9000", points[0][0], points[0][1]).unwrap();
                    for pair in points.windows(2) {
                        let [a, b] = [pair[0], pair[1]];
                        let push = per_mm * (b[0] - a[0]).hypot(b[1] - a[1]);
                        e = if self.relative_e { push } else { e + push };
                        writeln!(out, "G1 X{:.3} Y{:.3} E{e:.5}", b[0], b[1]).unwrap();
                    }
                }
            }
        }
        out.push_str("; CONFIG_BLOCK_START\n");
        writeln!(out, "; filament_flow_ratio = {0},{0},{0},{0}", self.flow).unwrap();
        writeln!(out, "; filament_diameter = {0},{0},{0},{0}", self.diameter).unwrap();
        for (key, value) in &self.footer {
            writeln!(out, "; {key} = {value}").unwrap();
        }
        out.push_str("; CONFIG_BLOCK_END\n");
        out
    }
}
