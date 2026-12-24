//! U1 File Passport: a pass/fail check of a sliced `.gcode.3mf` against Snapmaker's public draft.
//!
//! Clean-room. The rules below are this project's own reading of the draft pages, checked against
//! real Snapmaker Orca 2.4.3 exports. No specification text is reproduced. Every rule links the
//! page it came from, pinned to the commit that was read (2026-12-18):
//! <https://github.com/Snapmaker/3mf-standards-wiki>
//!
//! The draft says the software wins wherever the two disagree. So `FAIL` is kept for files a
//! careful reader should refuse to start, and `WARN` covers the places where genuine Orca exports
//! already differ from the draft.

use crate::mesh3mf_xform::{XmlEvent, local_xml_name, scan_xml_events};
use crate::my_u1_fit::config_lines;
use crate::sliced::{is_u1, md5_hex_upper, plate_index};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

macro_rules! spec {
    ($page:literal) => {
        concat!(
            "https://github.com/Snapmaker/3mf-standards-wiki/blob/",
            "0bc3d8ed95eeaf8fc885cab5ce8db567e065280b/wiki/specification/gcode.3mf/",
            $page
        )
    };
}
const CONTAINER: &str = spec!("gcode_3mf_standard.md");
const GCODE: &str = spec!("gcode_standard.md");

/// More than this much data from a tiny file is a decompression bomb, not a print.
const BOMB_RATIO: usize = 200;
const MAX_IMAGE_SIDE_PX: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RuleStatus {
    Pass,
    Warn,
    Fail,
    /// Not checked, because an earlier rule failed or the file has nothing to check.
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleResult {
    pub id: &'static str,
    pub title: &'static str,
    pub status: RuleStatus,
    pub detail: String,
    /// Draft section this rule reads, or `own safety rule`.
    pub section: &'static str,
    pub reference: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PassportVerdict {
    Conforms,
    ConformsWithWarnings,
    /// At least one rule failed: a careful reader should not start this file.
    Refuse,
    /// Nothing failed, but the file is too large for this reader to check fully.
    NotChecked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Passport {
    pub schema: &'static str,
    pub verdict: PassportVerdict,
    pub plates: Vec<u32>,
    pub rules: Vec<RuleResult>,
}

impl Passport {
    pub fn rule(&self, id: &str) -> Option<&RuleResult> {
        self.rules.iter().find(|r| r.id == id)
    }

    pub fn count(&self, status: RuleStatus) -> usize {
        self.rules.iter().filter(|r| r.status == status).count()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("plain data always serializes")
    }
}

/// `(id, title, draft section, page)` in the order the rules run.
pub const RULES: [(&str, &str, &str, &str); 21] = [
    (
        "P01",
        "ZIP opens and its directory is intact",
        "4.1, 8.3",
        CONTAINER,
    ),
    (
        "P02",
        "File names stay inside the package",
        "own safety rule",
        CONTAINER,
    ),
    ("P03", "Unpacked size is sane", "own safety rule", CONTAINER),
    (
        "P04",
        "Every stored file passes its CRC32",
        "8.3",
        CONTAINER,
    ),
    (
        "P05",
        "[Content_Types].xml is present and valid",
        "4.2",
        CONTAINER,
    ),
    (
        "P06",
        "_rels/.rels points at the main model",
        "4.2",
        CONTAINER,
    ),
    (
        "P07",
        "3D/3dmodel.model is present and names its maker",
        "5.1, 5.2",
        CONTAINER,
    ),
    ("P08", "Has numbered plate G-code", "6.1, 6.5", CONTAINER),
    ("P09", "Every plate has a checksum file", "6.5", CONTAINER),
    (
        "P10",
        "Checksum files use the exact 32-character form",
        "6.5",
        CONTAINER,
    ),
    ("P11", "Checksums match the G-code bytes", "6.5", CONTAINER),
    (
        "P12",
        "model_settings.config lists the plates",
        "6.2",
        CONTAINER,
    ),
    (
        "P13",
        "G-code relationships point at real files",
        "6.3",
        CONTAINER,
    ),
    (
        "P14",
        "slice_info.config summarizes the plates",
        "6.4",
        CONTAINER,
    ),
    (
        "P15",
        "Plate index, summary, links and files agree",
        "8.1, 8.3",
        CONTAINER,
    ),
    (
        "P16",
        "project_settings.config is a readable snapshot",
        "7.1",
        CONTAINER,
    ),
    (
        "P17",
        "G-code header agrees with the file",
        "7.1, 7.5",
        GCODE,
    ),
    ("P18", "Tool numbers have a filament slot", "5.2", GCODE),
    (
        "P19",
        "Preview images exist and are safe to decode",
        "4.2, 6.7",
        CONTAINER,
    ),
    (
        "P20",
        "Slicer raised no stop-level warning",
        "6.4, 8.2",
        CONTAINER,
    ),
    (
        "P21",
        "No scripts or personal folders in the settings",
        "own safety rule",
        CONTAINER,
    ),
];

/// Notes collected by one rule. The worst note decides the status.
#[derive(Default)]
struct Notes {
    fails: Vec<String>,
    warns: Vec<String>,
    skipped: Option<String>,
}

impl Notes {
    fn fail(&mut self, text: impl Into<String>) {
        self.fails.push(text.into());
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.warns.push(text.into());
    }
}

#[derive(Default)]
struct Builder {
    rules: Vec<RuleResult>,
}

impl Builder {
    fn rule(&mut self, ok: impl Into<String>, check: impl FnOnce(&mut Notes)) -> RuleStatus {
        let mut notes = Notes::default();
        check(&mut notes);
        let (status, detail) = if !notes.fails.is_empty() {
            (RuleStatus::Fail, join(&notes.fails))
        } else if !notes.warns.is_empty() {
            (RuleStatus::Warn, join(&notes.warns))
        } else if let Some(why) = notes.skipped {
            (RuleStatus::Skip, why)
        } else {
            (RuleStatus::Pass, ok.into())
        };
        let (id, title, section, reference) = RULES[self.rules.len()];
        self.rules.push(RuleResult {
            id,
            title,
            status,
            detail,
            section,
            reference,
        });
        status
    }

    fn skip_rest(&mut self, why: &str) {
        while self.rules.len() < RULES.len() {
            self.rule("", |n| n.skipped = Some(why.to_owned()));
        }
    }

    fn finish(self, plates: Vec<u32>) -> Passport {
        let has = |s| self.rules.iter().any(|r| r.status == s);
        let too_large = self.rules[2].status == RuleStatus::Skip && !has(RuleStatus::Fail);
        let verdict = if has(RuleStatus::Fail) {
            PassportVerdict::Refuse
        } else if too_large {
            PassportVerdict::NotChecked
        } else if has(RuleStatus::Warn) {
            PassportVerdict::ConformsWithWarnings
        } else {
            PassportVerdict::Conforms
        };
        Passport {
            schema: "drawplate.u1-file-passport/v1",
            verdict,
            plates,
            rules: self.rules,
        }
    }
}

/// Keeps a report readable when hundreds of plates share one fault.
fn join(notes: &[String]) -> String {
    let mut text = notes.iter().take(6).cloned().collect::<Vec<_>>().join("; ");
    if notes.len() > 6 {
        text.push_str(&format!("; and {} more", notes.len() - 6));
    }
    text
}

type Files = BTreeMap<String, Vec<u8>>;

/// Package paths are case-sensitive in the draft, so this is an exact lookup.
fn text<'a>(files: &'a Files, name: &str) -> Result<&'a str, String> {
    let raw = files
        .get(name)
        .ok_or_else(|| format!("{name} is missing"))?;
    let text = std::str::from_utf8(raw).map_err(|_| format!("{name} is not UTF-8 text"))?;
    Ok(text.trim_start_matches('\u{feff}'))
}

/// One element: its name, its parent and its attributes, all as written.
struct Tag {
    name: String,
    parent: String,
    attrs: Vec<(String, String)>,
    /// Counts `<plate>` starts, so a child can be tied to its own plate.
    plate: usize,
}

impl Tag {
    fn get(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn xml(files: &Files, name: &str, root: &str) -> Result<Vec<Tag>, String> {
    let source = text(files, name)?;
    let mut tags: Vec<Tag> = Vec::new();
    let mut plate = 0;
    scan_xml_events(source, |stack, event| {
        if let XmlEvent::Start { name, attrs, .. } = event {
            let local = local_xml_name(name);
            plate += usize::from(local == "plate");
            // Meshes hold millions of vertices that no rule reads.
            if !matches!(local, "vertex" | "triangle") {
                tags.push(Tag {
                    name: local.to_owned(),
                    parent: stack
                        .last()
                        .map(|s| local_xml_name(s))
                        .unwrap_or("")
                        .to_owned(),
                    attrs: attrs
                        .iter()
                        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                        .collect(),
                    plate,
                });
            }
        }
        Ok(())
    })
    .map_err(|e| format!("{name} is not valid XML ({e})"))?;
    match tags.first() {
        Some(first) if first.name == root => Ok(tags),
        Some(first) => Err(format!(
            "{name} starts with <{}> instead of <{root}>",
            first.name
        )),
        None => Err(format!("{name} has no XML content")),
    }
}

/// `<metadata key="..." value="..."/>` directly under each `<plate>`, in file order.
fn plate_metadata(tags: &[Tag]) -> Vec<BTreeMap<String, String>> {
    let count = tags.iter().map(|t| t.plate).max().unwrap_or(0);
    let mut plates = vec![BTreeMap::new(); count];
    for tag in tags
        .iter()
        .filter(|t| t.name == "metadata" && t.parent == "plate")
    {
        if let (Some(k), Some(v)) = (tag.get("key"), tag.get("value")) {
            plates[tag.plate - 1].insert(k.to_owned(), v.to_owned());
        }
    }
    plates
}

/// A leading `/` means the package root. Otherwise the path starts at the owning part's folder.
fn resolve(target: &str, folder: &str) -> String {
    match target.strip_prefix('/') {
        Some(rooted) => rooted.to_owned(),
        None if folder.is_empty() => target.to_owned(),
        None => format!("{folder}/{target}"),
    }
}

struct PlateFile {
    number: u32,
    entry: String,
    md5: Option<String>,
}

fn plate_files(names: &[String]) -> Vec<PlateFile> {
    let mut plates: Vec<PlateFile> = names
        .iter()
        .filter_map(|name| {
            let number = plate_index(name)?;
            let wanted = format!("{}.md5", name.to_ascii_lowercase());
            let md5 = names
                .iter()
                .find(|n| n.to_ascii_lowercase() == wanted)
                .cloned();
            Some(PlateFile {
                number,
                entry: name.clone(),
                md5,
            })
        })
        .collect();
    plates.sort_by_key(|p| p.number);
    plates
}

/// The digest a checksum file means, whatever its letter case or trailing newline.
fn digest_value(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim().to_ascii_uppercase()
}

fn is_digest_form(raw: &[u8]) -> bool {
    raw.len() == 32
        && raw
            .iter()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(b))
}

/// Runs all rules. This never fails itself: an unreadable file is reported as a failed rule.
pub fn check_passport(bytes: &[u8]) -> Passport {
    let mut out = Builder::default();
    let mut sizes: Vec<(String, usize)> = Vec::new();
    let directory = crate::zip::extract(bytes, |name, size| {
        sizes.push((name.to_owned(), size));
        false
    });
    // The archive reader stops at the first bad name, so its message says which rule was broken.
    let name_fault = directory
        .as_ref()
        .err()
        .filter(|e| e.contains("Unsafe PKZIP") || e.contains("Duplicate PKZIP"))
        .cloned();
    let opened = out.rule(format!("{} files listed", sizes.len()), |n| {
        if let Err(e) = &directory
            && name_fault.is_none()
        {
            n.fail(e.clone());
        }
    });
    if opened == RuleStatus::Fail {
        out.skip_rest("the ZIP could not be opened");
        return out.finish(vec![]);
    }
    let names = out.rule("no path escapes, control characters or repeats", |n| {
        if let Some(e) = name_fault {
            n.fail(e);
        }
    });
    if names == RuleStatus::Fail {
        out.skip_rest("the package has an unsafe file name");
        return out.finish(vec![]);
    }
    let names: Vec<String> = sizes.iter().map(|(n, _)| n.clone()).collect();
    let plates = plate_files(&names);
    let numbers: Vec<u32> = plates.iter().map(|p| p.number).collect();

    let total = sizes
        .iter()
        .fold(0usize, |sum, (_, size)| sum.saturating_add(*size));
    let ratio = total / bytes.len().max(1);
    // The archive reader's own limit. A larger file is out of scope here, not broken.
    let limit = crate::zip::most_unpacked(bytes.len());
    let size = out.rule(
        format!("{total} bytes unpacked, {ratio}x the package"),
        |n| {
            if ratio > BOMB_RATIO && total > 16 * 1024 * 1024 {
                n.fail(format!(
                    "{} bytes claim to unpack to {total} ({ratio}x). That is a decompression bomb",
                    bytes.len()
                ));
            } else if total > limit {
                n.skipped = Some(format!(
                    "unpacks to {total} bytes, over this reader's {limit} byte limit"
                ));
            }
        },
    );
    if size != RuleStatus::Pass {
        out.skip_rest("the package was not unpacked");
        return out.finish(numbers);
    }
    let unpacked = crate::zip::inspect_3mf_zip_binary(bytes);
    let intact = out.rule("all files unpack to their recorded size and CRC32", |n| {
        if let Err(e) = &unpacked {
            n.fail(e.clone());
        }
    });
    let files = match unpacked {
        Ok(files) if intact != RuleStatus::Fail => files,
        _ => {
            out.skip_rest("a stored file is damaged");
            return out.finish(numbers);
        }
    };
    check_opc(&mut out, &files);
    check_plates(&mut out, &files, &plates);
    check_index(&mut out, &files, &plates);
    check_snapshot(&mut out, &files, &plates);
    check_extras(&mut out, &files);
    out.finish(numbers)
}

fn check_opc(out: &mut Builder, files: &Files) {
    out.rule(
        "declares the model, relationship and G-code types",
        |n| match xml(files, "[Content_Types].xml", "Types") {
            Err(e) => n.fail(e),
            Ok(tags) => {
                let has = |ext: &str| {
                    tags.iter().any(|t| {
                        t.get("Extension")
                            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                            || t.get("PartName").is_some_and(|p| {
                                p.to_ascii_lowercase().ends_with(&format!(".{ext}"))
                            })
                    })
                };
                for ext in ["rels", "model"] {
                    if !has(ext) {
                        n.fail(format!("no content type for .{ext}"));
                    }
                }
                if !has("gcode") {
                    n.warn("no content type for .gcode");
                }
            }
        },
    );
    out.rule("the main model is linked and present", |n| {
        match xml(files, "_rels/.rels", "Relationships") {
            Err(e) => n.fail(e),
            Ok(tags) => {
                let mut ids = BTreeSet::new();
                for id in tags.iter().filter_map(|t| t.get("Id")) {
                    if !ids.insert(id) {
                        n.fail(format!("relationship id {id:?} is used twice"));
                    }
                }
                let model = tags
                    .iter()
                    .find(|t| t.get("Type").is_some_and(|v| v.ends_with("/3dmodel")));
                match model.and_then(|t| t.get("Target")) {
                    None => n.fail("no main model relationship"),
                    Some(t) if !files.contains_key(&resolve(t, "")) => {
                        n.fail(format!("main model {t} is missing"))
                    }
                    Some(_) => {}
                }
            }
        }
    });
    out.rule("empty model shell with maker and version", |n| {
        match xml(files, "3D/3dmodel.model", "model") {
            Err(e) => n.fail(e),
            Ok(tags) => {
                // Metadata text sits between tags, so read the named elements from the source.
                let source = text(files, "3D/3dmodel.model").unwrap_or("");
                let value = |key: &str| {
                    let start = source.find(&format!("name=\"{key}\""))?;
                    let body = source[start..].split_once('>')?.1;
                    Some(body.split('<').next().unwrap_or("").trim().to_owned()).filter(|v| !v.is_empty())
                };
                for key in ["Application", "Snapmaker_Orca:3mfVersion"] {
                    if value(key).is_none() {
                        n.warn(format!("no {key} metadata"));
                    }
                }
                if tags.iter().any(|t| t.name == "object") {
                    n.warn("still carries model geometry, which the draft leaves out (Orca 2.4.3 command-line exports do this too)");
                }
            }
        }
    });
}

fn check_plates(out: &mut Builder, files: &Files, plates: &[PlateFile]) {
    let listed = plates
        .iter()
        .map(|p| p.number.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    out.rule(format!("plate {listed}"), |n| {
        if plates.is_empty() {
            n.fail("no Metadata/plate_N.gcode, so there is nothing to print");
        }
        if plates.first().is_some_and(|p| p.number == 0) {
            n.fail("plate numbers start at 1");
        }
        if plates.windows(2).any(|w| w[0].number == w[1].number) {
            n.fail("two files claim the same plate number");
        }
        for p in plates {
            match files.get(&p.entry).map(|b| std::str::from_utf8(b)) {
                Some(Ok(t)) if t.trim().is_empty() => n.fail(format!("{} is empty", p.entry)),
                Some(Ok(_)) => {}
                _ => n.fail(format!("{} is not readable text", p.entry)),
            }
            if p.entry != format!("Metadata/plate_{}.gcode", p.number) {
                n.warn(format!(
                    "{} is not spelled the way readers look it up",
                    p.entry
                ));
            }
        }
    });
    let digests: Vec<(&PlateFile, &[u8])> = plates
        .iter()
        .filter_map(|p| Some((p, files.get(p.md5.as_ref()?)?.as_slice())))
        .collect();
    out.rule(
        format!("{} of {} plates", digests.len(), plates.len()),
        |n| {
            for p in plates.iter().filter(|p| p.md5.is_none()) {
                n.fail(format!("{}.md5 is missing", p.entry));
            }
            if plates.is_empty() {
                n.skipped = Some("no plates".into());
            }
        },
    );
    out.rule("32 uppercase hex characters, nothing else", |n| {
        for (p, raw) in digests.iter().filter(|(_, raw)| !is_digest_form(raw)) {
            n.fail(format!(
                "{}.md5 holds {} bytes that are not a bare uppercase digest",
                p.entry,
                raw.len()
            ));
        }
        if digests.is_empty() {
            n.skipped = Some("no checksum files".into());
        }
    });
    out.rule("recomputed MD5 is identical", |n| {
        for (p, raw) in &digests {
            let actual = md5_hex_upper(&files[&p.entry]);
            // A digest with a stray newline or lowercase letters is a format fault, not a mismatch.
            let stored = digest_value(raw);
            if stored != actual {
                n.fail(format!(
                    "{} is {actual} but its checksum file says {:?}",
                    p.entry,
                    stored.chars().take(40).collect::<String>()
                ));
            }
        }
        if digests.is_empty() {
            n.skipped = Some("no checksum files".into());
        }
    });
}

fn check_index(out: &mut Builder, files: &Files, plates: &[PlateFile]) {
    const INDEX: &str = "Metadata/model_settings.config";
    const LINKS: &str = "Metadata/_rels/model_settings.config.rels";
    const SUMMARY: &str = "Metadata/slice_info.config";
    let index = xml(files, INDEX, "config").map(|t| plate_metadata(&t));
    let links = xml(files, LINKS, "Relationships").map(|tags| {
        tags.iter()
            .filter(|t| t.get("Type").is_some_and(|v| v.ends_with("/gcode")))
            .filter_map(|t| Some(resolve(t.get("Target")?, "Metadata")))
            .collect::<Vec<_>>()
    });
    let summary = xml(files, SUMMARY, "config").map(|t| {
        let header = t.iter().any(|t| {
            t.name == "header_item"
                && t.get("key") == Some("X-SM-Client-Version")
                && t.get("value").is_some_and(|v| !v.is_empty())
        });
        (plate_metadata(&t), header)
    });
    let number = |m: &BTreeMap<String, String>, key: &str| {
        m.get(key)
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|n| *n > 0)
    };

    out.rule("every plate has a number", |n| match &index {
        Err(e) => n.fail(e.clone()),
        Ok(list) => {
            if list.is_empty() {
                n.fail("lists no plates");
            }
            if list.iter().any(|m| number(m, "plater_id").is_none()) {
                n.fail("a plate has no positive plater_id");
            }
            let ids: BTreeSet<_> = list.iter().filter_map(|m| number(m, "plater_id")).collect();
            if ids.len()
                < list
                    .iter()
                    .filter(|m| number(m, "plater_id").is_some())
                    .count()
            {
                n.fail("two plates share a plater_id");
            }
            if list
                .iter()
                .all(|m| m.get("gcode_file").is_none_or(|v| v.is_empty()))
                && !plates.is_empty()
            {
                n.fail("no plate names its G-code file");
            }
        }
    });
    out.rule("all G-code links resolve", |n| match &links {
        Err(e) => n.fail(e.clone()),
        Ok(list) => {
            if list.is_empty() {
                n.fail("links no G-code");
            }
            for t in list.iter().filter(|t| !files.contains_key(*t)) {
                n.fail(format!("links to {t}, which is not in the package"));
            }
        }
    });
    out.rule("every sliced plate has a summary", |n| match &summary {
        Err(e) => n.fail(e.clone()),
        Ok((list, header)) => {
            if list.is_empty() {
                n.fail("summarizes no plates");
            }
            if list.iter().any(|m| number(m, "index").is_none()) {
                n.fail("a plate has no positive index");
            }
            if !header {
                n.warn("no slicer version in the header (Orca 2.4.3 command-line exports leave it blank)");
            }
            if list.iter().any(|m| m.get("printer_model_id").is_none_or(|v| v.is_empty())) {
                n.warn("no printer model id (Orca 2.4.3 command-line exports leave it blank)");
            }
        }
    });
    out.rule("all four records name the same plates", |n| {
        let (Ok(index), Ok(links), Ok((summary, _))) = (&index, &links, &summary) else {
            n.skipped = Some("one of the records could not be read".into());
            return;
        };
        for p in plates {
            let row = index
                .iter()
                .find(|m| number(m, "plater_id") == Some(p.number));
            match row
                .and_then(|m| m.get("gcode_file"))
                .filter(|v| !v.is_empty())
            {
                None => n.fail(format!(
                    "plate {} is not listed with a G-code file",
                    p.number
                )),
                Some(f) if resolve(f, "") != p.entry => {
                    n.fail(format!("plate {} points at {f}, not {}", p.number, p.entry))
                }
                Some(_) => {}
            }
            if !summary.iter().any(|m| number(m, "index") == Some(p.number)) {
                n.fail(format!("plate {} has no slice summary", p.number));
            }
            if !links.contains(&p.entry) {
                n.fail(format!("plate {} is not linked", p.number));
            }
        }
        for m in index {
            if let Some(f) = m.get("gcode_file").filter(|v| !v.is_empty())
                && !files.contains_key(&resolve(f, ""))
            {
                n.fail(format!(
                    "plate {} names {f}, which is not in the package",
                    m.get("plater_id").map_or("?", String::as_str)
                ));
            }
        }
        for m in summary {
            if let Some(i) = number(m, "index").filter(|i| !plates.iter().any(|p| p.number == *i)) {
                n.fail(format!("the summary lists plate {i}, which has no G-code"));
            }
        }
    });
}

fn list(value: &str) -> Vec<&str> {
    value.split([',', ';']).map(str::trim).collect()
}

fn same_numbers(a: &str, b: &str) -> bool {
    let nums = |s: &str| {
        list(s)
            .iter()
            .map(|v| v.parse::<f64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    match (nums(a), nums(b)) {
        (Some(a), Some(b)) => {
            a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6)
        }
        _ => a == b,
    }
}

fn setting(settings: &Value, key: &str) -> Option<String> {
    match settings.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => Some(
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(","),
        ),
        other => Some(other.to_string()),
    }
}

fn check_snapshot(out: &mut Builder, files: &Files, plates: &[PlateFile]) {
    const SETTINGS: &str = "Metadata/project_settings.config";
    let parsed = text(files, SETTINGS).and_then(|t| {
        serde_json::from_str::<Value>(t).map_err(|e| format!("{SETTINGS} is not valid JSON ({e})"))
    });
    let settings = parsed.as_ref().ok().filter(|v| v.is_object());
    out.rule("JSON object with text values", |n| match &parsed {
        Err(e) => n.fail(e.clone()),
        Ok(Value::Object(map)) => {
            let typed: Vec<&str> = map
                .iter()
                .filter(|(_, v)| match v {
                    Value::String(_) => false,
                    Value::Array(a) => !a.iter().all(Value::is_string),
                    _ => true,
                })
                .map(|(k, _)| k.as_str())
                .collect();
            if !typed.is_empty() {
                n.warn(format!(
                    "{} settings are not stored as text, such as {}",
                    typed.len(),
                    typed[0]
                ));
            }
            match map.get("printer_model").and_then(Value::as_str) {
                None | Some("") => n.warn("does not name a printer"),
                Some(m) if !is_u1(m) => {
                    n.fail(format!("was sliced for \"{m}\", not a Snapmaker U1"))
                }
                Some(_) => {}
            }
        }
        Ok(_) => n.fail(format!("{SETTINGS} is not a JSON object")),
    });
    let summary = xml(files, "Metadata/slice_info.config", "config")
        .map(|t| plate_metadata(&t))
        .unwrap_or_default();
    let plate_text: Vec<(&PlateFile, &str)> = plates
        .iter()
        .filter_map(|p| Some((p, std::str::from_utf8(files.get(&p.entry)?).ok()?)))
        .collect();
    out.rule("layer count, printer, nozzles and weight agree", |n| {
        if plate_text.is_empty() {
            n.skipped = Some("no readable plate".into());
        }
        for (p, gcode) in &plate_text {
            let who = format!("plate {}", p.number);
            let mut at = 0;
            for marker in [
                "HEADER_BLOCK_START",
                "HEADER_BLOCK_END",
                "EXECUTABLE_BLOCK_START",
                "EXECUTABLE_BLOCK_END",
                "CONFIG_BLOCK_START",
                "CONFIG_BLOCK_END",
            ] {
                match gcode[at..]
                    .find(&format!("; {marker}\n"))
                    .or_else(|| gcode[at..].find(&format!("; {marker}")))
                {
                    Some(found) => at += found + marker.len(),
                    None => {
                        n.warn(format!("{who} has no {marker} in its expected place"));
                        break;
                    }
                }
            }
            let claimed = gcode.lines().find_map(|l| {
                l.strip_prefix("; total layer number:")?
                    .trim()
                    .parse::<usize>()
                    .ok()
            });
            let counted = gcode.lines().filter(|l| *l == ";LAYER_CHANGE").count();
            if let Some(claimed) = claimed.filter(|c| *c != counted && counted > 0) {
                n.warn(format!(
                    "{who} claims {claimed} layers but contains {counted}"
                ));
            }
            let config = config_lines(gcode);
            for key in ["printer_model", "nozzle_diameter"] {
                if let (Some(a), Some(b)) =
                    (config.get(key), settings.and_then(|s| setting(s, key)))
                    && !same_numbers(a, &b)
                {
                    n.fail(format!(
                        "{who} says {key} = {a} but the settings file says {b}"
                    ));
                }
            }
            let row = summary
                .iter()
                .find(|m| m.get("index").is_some_and(|i| *i == p.number.to_string()));
            if let (Some(a), Some(b)) = (
                config.get("nozzle_diameter"),
                row.and_then(|m| m.get("nozzle_diameters")),
            ) && !same_numbers(a, b)
            {
                n.fail(format!("{who} says nozzles {a} but its summary says {b}"));
            }
            let grams = gcode.lines().find_map(|l| {
                l.strip_prefix("; total filament used [g] =")?
                    .trim()
                    .parse::<f64>()
                    .ok()
            });
            let weight = row
                .and_then(|m| m.get("weight"))
                .and_then(|w| w.parse::<f64>().ok());
            if let (Some(a), Some(b)) = (grams, weight)
                && (a - b).abs() > 0.05
            {
                n.warn(format!(
                    "{who} lists {a} g in the G-code but {b} g in its summary"
                ));
            }
        }
    });
    let slots = settings
        .and_then(|s| setting(s, "filament_type"))
        .map(|v| list(&v).len());
    out.rule("every head the G-code picks is configured", |n| {
        if plate_text.is_empty() {
            n.skipped = Some("no readable plate".into());
        }
        for (p, gcode) in &plate_text {
            let tools: BTreeSet<u32> = gcode
                .lines()
                .filter_map(|l| l.split(';').next()?.trim().strip_prefix('T')?.parse().ok())
                .collect();
            if tools.is_empty() {
                n.warn(format!("plate {} never picks a head", p.number));
            }
            if let Some(slots) = slots {
                for t in tools.iter().filter(|t| **t as usize >= slots) {
                    n.fail(format!(
                        "plate {} picks T{t}, but only {slots} filaments are set up",
                        p.number
                    ));
                }
            }
            if let Some(t) = tools.iter().find(|t| **t > 3) {
                n.warn(format!(
                    "plate {} picks T{t}. The U1 has heads T0 to T3, so this needs a slot map",
                    p.number
                ));
            }
        }
    });
}

/// Reads a PNG's size from its header without decoding any pixels.
fn png_size(raw: &[u8]) -> Option<(u32, u32)> {
    let head = raw.get(..24)?;
    if head[..8] != *b"\x89PNG\r\n\x1a\n" || head[12..16] != *b"IHDR" {
        return None;
    }
    let read = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    Some((read(16), read(20)))
}

fn check_extras(out: &mut Builder, files: &Files) {
    out.rule("referenced previews are present and small enough", |n| {
        if let Ok(tags) = xml(files, "_rels/.rels", "Relationships") {
            let absent: BTreeSet<String> = tags
                .iter()
                .filter(|t| t.get("Type").is_some_and(|v| v.contains("thumbnail")))
                .filter_map(|t| Some(resolve(t.get("Target")?, "")))
                .filter(|t| !files.contains_key(t))
                .collect();
            if !absent.is_empty() {
                n.warn(format!(
                    "cover images are linked but missing: {}",
                    absent.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        for (name, raw) in files
            .iter()
            .filter(|(name, _)| name.to_ascii_lowercase().ends_with(".png"))
        {
            match png_size(raw) {
                None => n.warn(format!("{name} is not a PNG image")),
                Some((w, h))
                    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE_PX || h > MAX_IMAGE_SIDE_PX =>
                {
                    n.warn(format!("{name} claims to be {w} x {h} pixels"));
                }
                Some(_) => {}
            }
        }
    });
    out.rule("no plate is out of bounds or marked as an error", |n| {
        let Ok(tags) = xml(files, "Metadata/slice_info.config", "config") else {
            n.skipped = Some("slice_info.config could not be read".into());
            return;
        };
        for (i, m) in plate_metadata(&tags).iter().enumerate() {
            if m.get("outside").is_some_and(|v| v == "true") {
                n.warn(format!(
                    "plate {} has toolpaths outside the bed",
                    m.get("index")
                        .cloned()
                        .unwrap_or_else(|| (i + 1).to_string())
                ));
            }
        }
        for t in tags.iter().filter(|t| t.name == "warning") {
            if t.get("level")
                .and_then(|l| l.parse::<u32>().ok())
                .is_some_and(|l| l >= 2)
            {
                n.warn(format!(
                    "slicer error {}",
                    t.get("msg").unwrap_or("without a name")
                ));
            }
        }
    });
    out.rule("nothing personal and nothing to execute", |n| {
        for (name, raw) in files {
            let lower = name.to_ascii_lowercase();
            if !(lower.ends_with(".config")
                || lower.ends_with(".gcode")
                || lower.ends_with(".model")
                || lower.ends_with(".xml"))
            {
                continue;
            }
            let Ok(body) = std::str::from_utf8(raw) else {
                continue;
            };
            if ["/Users/", "/home/", ":\\Users\\", ":\\\\Users\\\\"]
                .iter()
                .any(|p| body.contains(p))
            {
                n.warn(format!("{name} contains a personal folder path"));
            }
        }
        let hook = text(files, "Metadata/project_settings.config")
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(t).ok())
            .and_then(|v| v.get("post_process").cloned());
        let set = match &hook {
            Some(Value::String(s)) => !s.trim().is_empty(),
            Some(Value::Array(a)) => a
                .iter()
                .any(|v| v.as_str().is_none_or(|s| !s.trim().is_empty())),
            Some(Value::Null) | None => false,
            Some(_) => true,
        };
        if set {
            n.warn("post_process names a script that would run on the next person's computer");
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Checksum repair
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Md5Repair {
    /// The package to write out. Identical to the input when nothing was missing.
    pub bytes: Vec<u8>,
    /// Checksum files that were missing.
    pub added: Vec<String>,
    /// Checksum files that were right but written in the wrong form, such as lowercase.
    pub reformatted: Vec<String>,
}

/// Adds the checksum file for every plate that has none, and rewrites a correct one that is not in
/// the exact 32-character form.
///
/// A checksum with a different value is never replaced. If one does not match, the G-code changed after it was
/// exported, and writing a fresh checksum over it would hide that. That case is an error.
pub fn ensure_plate_md5(bytes: &[u8]) -> Result<Md5Repair, String> {
    let files = crate::zip::inspect_3mf_zip_binary(bytes)?;
    let names: Vec<String> = files.keys().cloned().collect();
    let plates = plate_files(&names);
    if plates.is_empty() {
        return Err("No numbered G-code plates were found in this archive.".into());
    }
    let mut edits = BTreeMap::new();
    let (mut added, mut reformatted) = (Vec::new(), Vec::new());
    for p in &plates {
        let actual = md5_hex_upper(&files[&p.entry]);
        match &p.md5 {
            None => {
                added.push(format!("{}.md5", p.entry));
                edits.insert(format!("{}.md5", p.entry), actual.into_bytes());
            }
            Some(sidecar) if digest_value(&files[sidecar]) == actual => {
                if files[sidecar] != actual.as_bytes() {
                    reformatted.push(sidecar.clone());
                    edits.insert(sidecar.clone(), actual.into_bytes());
                }
            }
            Some(sidecar) => {
                return Err(format!(
                    "{sidecar} does not match its G-code. The file changed after export or is damaged, so it was left alone."
                ));
            }
        }
    }
    let bytes = if edits.is_empty() {
        bytes.to_vec()
    } else {
        crate::zip::rewrite_with(bytes, &edits)?
    };
    Ok(Md5Repair {
        bytes,
        added,
        reformatted,
    })
}

/// [`crate::sliced::repack_plate`] for a file that will be printed: every plate in the result has
/// a correct checksum, including plates that arrived without one.
///
/// The input is verified first, so a damaged plate is refused instead of being re-signed.
pub fn repack_plate_checked(
    bytes: &[u8],
    name: &str,
    patched_gcode: &[u8],
) -> Result<Md5Repair, String> {
    let before = ensure_plate_md5(bytes)?;
    let bytes = crate::sliced::repack_plate(&before.bytes, name, patched_gcode)?;
    Ok(Md5Repair { bytes, ..before })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_form_is_strict() {
        assert!(is_digest_form(b"24ECD16D2325B63E76B128F2DB707BC9"));
        for bad in [
            &b"24ecd16d2325b63e76b128f2db707bc9"[..],
            b"24ECD16D2325B63E76B128F2DB707BC9\n",
            b"24ECD16D",
            b"",
            b"24ECD16D2325B63E76B128F2DB707BCG",
        ] {
            assert!(!is_digest_form(bad));
        }
    }

    #[test]
    fn png_header_is_read_without_decoding() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(512u32.to_be_bytes());
        png.extend(256u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((512, 256)));
        assert_eq!(png_size(&png[..20]), None);
        assert_eq!(png_size(b"GIF89a"), None);
    }

    #[test]
    fn relationship_targets_resolve_from_their_folder() {
        assert_eq!(
            resolve("/Metadata/plate_1.gcode", "Metadata"),
            "Metadata/plate_1.gcode"
        );
        assert_eq!(
            resolve("plate_1.gcode", "Metadata"),
            "Metadata/plate_1.gcode"
        );
        assert_eq!(resolve("3D/3dmodel.model", ""), "3D/3dmodel.model");
    }
}
