#![forbid(unsafe_code)]

use std::collections::HashMap;

pub type Mat3x4 = [f64; 12];

pub const IDENTITY_3X4: Mat3x4 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

pub const MAX_EXPANDED_INSTANCES: usize = 4_096;

#[derive(Debug, Clone)]
pub struct ComponentRef3mf {
    pub object_id: u32,
    pub path: Option<String>,
    pub transform: Mat3x4,
}

#[derive(Debug, Clone)]
pub struct ObjectDef3mf {
    pub id: u32,
    pub name: String,
    pub verts: Vec<[f64; 3]>,
    pub tris: Vec<[u32; 3]>,
    pub tri_ext: Option<u8>,
    pub triangle_paint: Vec<u8>,
    /// Paint strings of the faces marked 255 in `triangle_paint`, by triangle number. Only
    /// filled for a loader that asks for them.
    pub split_paint: Vec<(u32, Box<str>)>,
    pub components: Vec<ComponentRef3mf>,
    /// False when the 3MF object `type` says it is not a printed solid, such as `other`.
    pub is_model: bool,
}

#[derive(Debug, Clone)]
pub struct BuildItem3mf {
    pub object_id: u32,
    pub transform: Mat3x4,
    pub printable: bool,
}

/// What a mesh volume is for. Only `Normal` volumes become plastic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PartSubtype3mf {
    #[default]
    Normal,
    Modifier,
    Negative,
    SupportBlocker,
    SupportEnforcer,
    /// A mesh whose 3MF object `type` is not `model`.
    Other,
}

impl PartSubtype3mf {
    /// Unknown names count as printed solids, so every check still applies to them.
    pub fn from_config(subtype: &str) -> Self {
        match subtype {
            "modifier_part" => Self::Modifier,
            "negative_part" | "negative_volume" => Self::Negative,
            "support_blocker" => Self::SupportBlocker,
            "support_enforcer" => Self::SupportEnforcer,
            _ => Self::Normal,
        }
    }
}

/// Slicer settings from `model_settings.config`. Parts are keyed by (object id, part id),
/// because part ids can repeat between objects.
#[derive(Debug, Clone, Default)]
pub struct PartConfig3mf {
    /// The name the slicer shows for an object.
    pub object_name: HashMap<u32, String>,
    pub object_ext: HashMap<u32, u8>,
    pub part_ext: HashMap<(u32, u32), u8>,
    pub part_subtype: HashMap<(u32, u32), PartSubtype3mf>,
}

/// One mesh placed on the plate after component expansion.
#[derive(Debug, Clone)]
pub struct LeafInstance3mf {
    pub model_path: String,
    pub object_id: u32,
    pub name: String,
    pub transform: Mat3x4,
    pub extruder: Option<u8>,
    pub subtype: PartSubtype3mf,
    /// Index of the `<item>` this mesh came from.
    pub build_item: usize,
}

#[derive(Clone, Copy)]
struct ItemRoot {
    index: usize,
    object_id: u32,
}

pub enum XmlEvent<'a, 'b> {
    Start {
        name: &'a str,
        attrs: &'b [(&'a str, &'a str)],
        self_closing: bool,
    },
    End {
        name: &'a str,
    },
}

pub fn local_xml_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

pub fn attr_val<'a>(attrs: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    attrs.iter().find(|&&(k, _)| k == key).map(|&(_, v)| v)
}

pub fn parse_attrs_strict<'a>(
    raw: &'a str,
    out: &mut Vec<(&'a str, &'a str)>,
) -> Result<(), String> {
    out.clear();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let k_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        if i == k_start {
            return Err("malformed XML attribute name".to_string());
        }
        let key = &raw[k_start..i];
        if out.iter().any(|&(existing, _)| existing == key) {
            return Err(format!("duplicate XML attribute '{key}'"));
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(format!("XML attribute '{key}' missing '='"));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(format!("XML attribute '{key}' must be quoted"));
        }
        let q = bytes[i];
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != q {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(format!("unterminated quote on XML attribute '{key}'"));
        }
        out.push((key, &raw[v_start..i]));
        i += 1;
    }
    Ok(())
}

/// Structural single-pass XML tokenizer skipping comments & CDATA, validating element
/// open/close hierarchy, rejecting duplicate attributes, and requiring closed tags.
pub fn scan_xml_events<'a>(
    xml: &'a str,
    mut on_event: impl FnMut(&[&'a str], XmlEvent<'a, '_>) -> Result<(), String>,
) -> Result<(), String> {
    let bytes = xml.as_bytes();
    let mut stack: Vec<&'a str> = Vec::with_capacity(16);
    let mut attrs_buf: Vec<(&'a str, &'a str)> = Vec::with_capacity(8);
    let mut i = 0;

    while let Some(rel) = xml[i..].find('<') {
        i += rel;
        let tail = &xml[i..];
        if let Some(after) = tail.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return Err("malformed XML: unterminated <!-- comment".to_string());
            };
            i += 4 + end + 3;
        } else if let Some(after) = tail.strip_prefix("<![CDATA[") {
            let Some(end) = after.find("]]>") else {
                return Err("malformed XML: unterminated <![CDATA[ section".to_string());
            };
            i += 9 + end + 3;
        } else if let Some(after) = tail.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return Err("malformed XML: unterminated <? processing instruction".to_string());
            };
            i += 2 + end + 2;
        } else if tail.starts_with("<!") {
            return Err("unsupported <! declaration in 3MF XML".to_string());
        } else if tail.starts_with("</") {
            let mut p = i + 2;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            let n_start = p;
            while p < bytes.len() && !bytes[p].is_ascii_whitespace() && bytes[p] != b'>' {
                p += 1;
            }
            let close_name = &xml[n_start..p];
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if p >= bytes.len() || bytes[p] != b'>' || close_name.is_empty() {
                return Err(format!("malformed closing tag '</{close_name}'"));
            }
            let popped = stack
                .pop()
                .ok_or_else(|| format!("unexpected closing tag '</{close_name}>'"))?;
            if popped != close_name {
                return Err(format!(
                    "mismatched closing tag '</{close_name}>' (expected '</{popped}>')"
                ));
            }
            on_event(&stack, XmlEvent::End { name: close_name })?;
            i = p + 1;
        } else {
            let mut p = i + 1;
            let n_start = p;
            while p < bytes.len()
                && !bytes[p].is_ascii_whitespace()
                && bytes[p] != b'>'
                && bytes[p] != b'/'
            {
                p += 1;
            }
            let name = &xml[n_start..p];
            if name.is_empty() {
                return Err("malformed XML start tag '<'".to_string());
            }
            let attr_start = p;
            let mut quote: Option<u8> = None;
            let mut gt_pos = None;
            while p < bytes.len() {
                let b = bytes[p];
                match quote {
                    Some(q) if b == q => quote = None,
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    None if b == b'>' => {
                        gt_pos = Some(p);
                        break;
                    }
                    _ => {}
                }
                p += 1;
            }
            let Some(gt) = gt_pos else {
                return Err(format!("unterminated XML start tag '<{name}'"));
            };
            let before_gt = xml[attr_start..gt].trim_end();
            let (raw_attrs, self_closing) = if let Some(stripped) = before_gt.strip_suffix('/') {
                (stripped, true)
            } else {
                (before_gt, false)
            };
            parse_attrs_strict(raw_attrs, &mut attrs_buf)?;
            on_event(
                &stack,
                XmlEvent::Start {
                    name,
                    attrs: &attrs_buf,
                    self_closing,
                },
            )?;
            if self_closing {
                on_event(&stack, XmlEvent::End { name })?;
            } else {
                stack.push(name);
            }
            i = gt + 1;
        }
    }

    if let Some(unclosed) = stack.last() {
        return Err(format!("unclosed XML tag '<{unclosed}>'"));
    }
    Ok(())
}

pub fn unit_scale_from_str(unit: Option<&str>) -> f64 {
    match unit
        .unwrap_or("millimeter")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "micron" => 0.001,
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "meter" => 1000.0,
        "inch" => 25.4,
        "foot" => 304.8,
        _ => 1.0,
    }
}

pub fn parse_transform_attr(raw: Option<&str>) -> Result<Mat3x4, String> {
    let Some(s) = raw else {
        return Ok(IDENTITY_3X4);
    };
    let mut vals = Vec::with_capacity(12);
    for tok in s.split_whitespace() {
        let v = tok
            .parse::<f64>()
            .map_err(|_| format!("malformed 3MF transform value '{tok}'"))?;
        if !v.is_finite() {
            return Err("non-finite 3MF transform value".to_string());
        }
        vals.push(v);
    }
    if vals.len() != 12 {
        return Err(format!(
            "invalid 3MF transform attribute (expected 12 values, got {})",
            vals.len()
        ));
    }
    let mut m = [0.0_f64; 12];
    m.copy_from_slice(&vals);
    Ok(m)
}

/// 3MF affine transform composition: p' = (p * A) * B = p * compose(A, B)
pub fn compose_3x4(local: Mat3x4, parent: Mat3x4) -> Mat3x4 {
    let a = [
        [local[0], local[1], local[2]],
        [local[3], local[4], local[5]],
        [local[6], local[7], local[8]],
        [local[9], local[10], local[11]],
    ];
    let b = [
        [parent[0], parent[1], parent[2]],
        [parent[3], parent[4], parent[5]],
        [parent[6], parent[7], parent[8]],
        [parent[9], parent[10], parent[11]],
    ];
    let mut out = [0.0_f64; 12];
    for r in 0..3 {
        for c in 0..3 {
            out[r * 3 + c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    for c in 0..3 {
        out[9 + c] = a[3][0] * b[0][c] + a[3][1] * b[1][c] + a[3][2] * b[2][c] + b[3][c];
    }
    out
}

pub fn apply_3x4_scaled(p: [f64; 3], m: Mat3x4, unit_scale: f64) -> [f64; 3] {
    [
        (p[0] * m[0] + p[1] * m[3] + p[2] * m[6] + m[9]) * unit_scale,
        (p[0] * m[1] + p[1] * m[4] + p[2] * m[7] + m[10]) * unit_scale,
        (p[0] * m[2] + p[1] * m[5] + p[2] * m[8] + m[11]) * unit_scale,
    ]
}

pub fn det_linear_3x4(m: Mat3x4) -> f64 {
    m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
        + m[2] * (m[3] * m[7] - m[4] * m[6])
}

/// Expands build items into placed meshes with their extruder and purpose.
pub struct LeafResolver3mf<'a> {
    root_path: &'a str,
    objs: &'a HashMap<(String, u32), ObjectDef3mf>,
    config: &'a PartConfig3mf,
    leaves: Vec<LeafInstance3mf>,
}

impl<'a> LeafResolver3mf<'a> {
    pub fn new(
        root_path: &'a str,
        objs: &'a HashMap<(String, u32), ObjectDef3mf>,
        config: &'a PartConfig3mf,
    ) -> Self {
        Self {
            root_path,
            objs,
            config,
            leaves: Vec::new(),
        }
    }

    pub fn into_leaves(self) -> Vec<LeafInstance3mf> {
        self.leaves
    }

    pub fn add_item(&mut self, index: usize, item: &BuildItem3mf) -> Result<(), String> {
        let root = ItemRoot {
            index,
            object_id: item.object_id,
        };
        self.visit(
            root,
            self.root_path,
            item.object_id,
            item.transform,
            None,
            0,
        )
    }

    fn visit(
        &mut self,
        root: ItemRoot,
        model_path: &str,
        oid: u32,
        xform: Mat3x4,
        parent_ext: Option<u8>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 16 {
            return Err(format!(
                "3MF component nesting exceeded max depth 16 at object {oid}"
            ));
        }
        if self.leaves.len() >= MAX_EXPANDED_INSTANCES {
            return Err(format!(
                "3MF component expansion exceeded safety cap of {MAX_EXPANDED_INSTANCES} instances"
            ));
        }
        let (objs, config) = (self.objs, self.config);
        let obj = objs
            .get(&(model_path.to_owned(), oid))
            .ok_or_else(|| format!("3MF references missing objectid {oid} in '{model_path}'"))?;
        let has_mesh = !obj.verts.is_empty() && !obj.tris.is_empty();
        // A part in another file may reuse the root object's id, so a pure container skips
        // the part table.
        let part_key = (root.object_id, oid);
        let is_part = has_mesh || depth > 0;
        let object_ext = config.object_ext.get(&oid).copied();
        let ext = config
            .part_ext
            .get(&part_key)
            .copied()
            .filter(|_| is_part)
            .or(object_ext.filter(|_| model_path == self.root_path))
            .or(parent_ext)
            .or(object_ext)
            .or(obj.tri_ext);
        if has_mesh {
            let by_type = if obj.is_model {
                PartSubtype3mf::Normal
            } else {
                PartSubtype3mf::Other
            };
            self.leaves.push(LeafInstance3mf {
                model_path: model_path.to_owned(),
                object_id: obj.id,
                name: obj.name.clone(),
                transform: xform,
                extruder: ext,
                subtype: config
                    .part_subtype
                    .get(&part_key)
                    .copied()
                    .unwrap_or(by_type),
                build_item: root.index,
            });
        }
        for c in &obj.components {
            let child_path = c.path.as_deref().unwrap_or(model_path);
            let composed = compose_3x4(c.transform, xform);
            self.visit(root, child_path, c.object_id, composed, ext, depth + 1)?;
        }
        Ok(())
    }
}
