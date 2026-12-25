//! Pure safe-Rust IEEE 802.3 CRC32 + PKZIP Store (method 0) & DEFLATE (method 8) `.3mf` container engine.

use crate::inflate::{Inflater, WRONG_SIZE, can_unpack_to, inflate_raw_sized};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ZIP_ENTRIES: usize = 2_048;
const MB: usize = 1024 * 1024;
/// Every archive may unpack to this much, all its files together, however well it is packed.
const ALWAYS_UNPACKED: usize = 128 * MB;
/// Above that an archive may unpack to this many times its own size. With every file counted, the
/// highest in 3,587 sliced archives was 68 times, for one of 0.5 MB, and 6 times for the two that
/// unpack to more than 128 MB. A decompression bomb reaches 1,000.
const MOST_TIMES_PACKED: usize = 100;
/// The most a page can check, packed or not. A browser tab holds several copies of the file.
const MOST_IN_BROWSER: usize = 256 * MB;
const MOST_UNPACKED: usize = if cfg!(target_family = "wasm") {
    MOST_IN_BROWSER
} else {
    2048 * MB
};
/// The web app looks for these words to tell a large file from a damaged one.
const TOO_LARGE: &str = "too large to check here";

/// How much all the files of one archive may unpack to together. Plates are read one at a time, so
/// a limit on each read would let a small archive with many plates through.
fn unpack_limit(archive_bytes: usize) -> usize {
    archive_bytes
        .saturating_mul(MOST_TIMES_PACKED)
        .max(ALWAYS_UNPACKED)
}

/// The one size limit: what an archive, or a lone stream, of this many bytes may unpack to here.
pub(crate) fn most_unpacked(packed_bytes: usize) -> usize {
    unpack_limit(packed_bytes).min(MOST_UNPACKED)
}

/// `whole` is what every file in the archive says it unpacks to, read or not.
fn packs_like_a_print(whole: usize, archive_bytes: usize) -> Result<(), String> {
    if whole > unpack_limit(archive_bytes) {
        return Err(format!(
            "This archive unpacks to {} MB, over {MOST_TIMES_PACKED} times its own size. No print packs that well, so it was not opened.",
            whole.div_ceil(MB)
        ));
    }
    Ok(())
}

fn whole_size(entries: &[Entry]) -> usize {
    entries.iter().fold(0, |sum, e| sum.saturating_add(e.size))
}

/// For a command that goes through every plate: the whole archive has to fit under the limit, not
/// just each plate. Only the file list is read. `advice` follows the message for a large file.
pub fn fits_in_one_check(bytes: &[u8], advice: &str) -> Result<(), String> {
    let whole = whole_size(&read_entries(bytes)?);
    packs_like_a_print(whole, bytes.len())?;
    if whole > MOST_UNPACKED {
        return Err(too_large(whole) + advice);
    }
    Ok(())
}

fn too_large(total: usize) -> String {
    large_file(total, MOST_UNPACKED, cfg!(target_family = "wasm"))
}

fn large_file(total: usize, limit: usize, in_browser: bool) -> String {
    let next = if in_browser {
        " Check it with the command line: drawplate verify, then the file name."
    } else {
        ""
    };
    format!(
        "This file is {TOO_LARGE}: it holds {} MB and the limit is {} MB.{next}",
        total.div_ceil(MB),
        limit / MB
    )
}

/// The browser engine's limit for loose G-code, the same as for G-code in an archive.
pub fn fits_in_browser(bytes: usize) -> Result<(), String> {
    if bytes > MOST_IN_BROWSER {
        return Err(large_file(bytes, MOST_IN_BROWSER, true));
    }
    Ok(())
}

pub(crate) fn package_3mf_zip(
    model_xml: &str,
    model_settings: &str,
    project_settings: &str,
    custom_gcode_per_layer: Option<&str>,
) -> Vec<u8> {
    let content_types = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
  <Default Extension="config" ContentType="text/xml"/>
  <Default Extension="xml" ContentType="text/xml"/>
  <Default Extension="json" ContentType="application/json"/>
  <Default Extension="txt" ContentType="text/plain"/>
  <Default Extension="png" ContentType="image/png"/>
</Types>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;

    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("3D/3dmodel.model", model_xml.as_bytes()),
        ("Metadata/model_settings.config", model_settings.as_bytes()),
        (
            "Metadata/project_settings.config",
            project_settings.as_bytes(),
        ),
    ];
    if let Some(gcode_xml) = custom_gcode_per_layer {
        entries.push(("Metadata/custom_gcode_per_layer.xml", gcode_xml.as_bytes()));
    }
    write_pkzip_stored_bytes(&entries)
}

/// `CRC_TABLES[n][byte]` is what `byte` does to the checksum once `n` more bytes have followed it.
static CRC_TABLES: [[u32; 256]; 16] = {
    let mut tables = [[0; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut n = 1;
    while n < 16 {
        let mut i = 0;
        while i < 256 {
            let before = tables[n - 1][i];
            tables[n][i] = (before >> 8) ^ tables[0][(before & 255) as usize];
            i += 1;
        }
        n += 1;
    }
    tables
};

/// Carries a checksum on over more bytes. It starts at `u32::MAX` and its inverse is the result.
fn crc32_more(mut crc: u32, data: &[u8]) -> u32 {
    let (blocks, rest) = data.as_chunks::<16>();
    for block in blocks {
        let mut block = *block;
        for (byte, old) in block.iter_mut().zip(crc.to_le_bytes()) {
            *byte ^= old;
        }
        crc = 0;
        for (byte, table) in block.iter().zip(CRC_TABLES.iter().rev()) {
            crc ^= table[usize::from(*byte)];
        }
    }
    for &byte in rest {
        crc = (crc >> 8) ^ CRC_TABLES[0][(crc as u8 ^ byte) as usize];
    }
    crc
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    !crc32_more(u32::MAX, data)
}

/// One archive member, with its payload exactly as the archive stores it.
struct Entry<'a> {
    name: &'a str,
    method: u16,
    crc: u32,
    /// Size after inflation.
    size: usize,
    data: &'a [u8],
}

impl<'a> Entry<'a> {
    fn stored(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            method: 0,
            crc: crc32_ieee(data),
            size: data.len(),
            data,
        }
    }
}

/// # Panics
/// When the entries do not fit in a plain ZIP: 4 GB in all, 65,534 files or a name over 65,535
/// bytes. An archive with cut-off sizes would look whole and be damaged.
pub fn write_pkzip_stored_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    write_entries(
        entries
            .iter()
            .map(|&(name, data)| Entry::stored(name, data)),
    )
    .expect("the files fit in a plain ZIP archive")
}

/// Writes `source` again with `edits` replacing or adding members. Every other member keeps its
/// compressed bytes. This does not inflate them, so read the archive first to check their CRCs.
pub(crate) fn rewrite_with(
    source: &[u8],
    edits: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let kept = read_entries(source)?;
    let kept: Vec<_> = kept
        .into_iter()
        .filter(|e| !e.name.ends_with('/'))
        .collect();
    let added: Vec<_> = edits
        .iter()
        .filter(|(name, _)| !kept.iter().any(|e| e.name == name.as_str()))
        .collect();
    let kept = kept.into_iter().map(|e| match edits.get(e.name) {
        Some(data) => Entry::stored(e.name, data),
        None => e,
    });
    write_entries(
        kept.chain(
            added
                .into_iter()
                .map(|(name, data)| Entry::stored(name, data)),
        ),
    )
}

fn too_large_to_write() -> String {
    "This archive is too large to write: a ZIP without ZIP64 holds 4 GB and 65,534 files."
        .to_owned()
}

/// A 32-bit ZIP field. All ones means "look in the ZIP64 record", which is not written here.
fn field32(value: usize) -> Result<u32, String> {
    u32::try_from(value)
        .ok()
        .filter(|&v| v != u32::MAX)
        .ok_or_else(too_large_to_write)
}

/// Sizes go into the headers, so a streamed member comes out without its data descriptor.
fn write_entries<'a>(entries: impl Iterator<Item = Entry<'a>>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();
    let mut count = 0u16;

    for Entry {
        name,
        method,
        crc,
        size,
        data,
    } in entries
    {
        // Like the sizes, a full count sends the reader to a ZIP64 record.
        count = count
            .checked_add(1)
            .filter(|&n| n != u16::MAX)
            .ok_or_else(too_large_to_write)?;
        let local_offset = field32(out.len())?;
        let packed = field32(data.len())?;
        let size = field32(size)?;
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| "A file name is too long for a ZIP archive.".to_owned())?;
        // Bit 11 marks the name as UTF-8. Without it readers assume code page 437.
        let flags: u16 = if name.is_ascii() { 0 } else { 1 << 11 };

        for slice in [
            &0x0403_4B50u32.to_le_bytes()[..],
            &20u16.to_le_bytes(),
            &flags.to_le_bytes(),
            &method.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &crc.to_le_bytes(),
            &packed.to_le_bytes(),
            &size.to_le_bytes(),
            &name_len.to_le_bytes(),
            &0u16.to_le_bytes(),
            name_bytes,
            data,
        ] {
            out.extend_from_slice(slice);
        }

        for slice in [
            &0x0201_4B50u32.to_le_bytes()[..],
            &20u16.to_le_bytes(),
            &20u16.to_le_bytes(),
            &flags.to_le_bytes(),
            &method.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &crc.to_le_bytes(),
            &packed.to_le_bytes(),
            &size.to_le_bytes(),
            &name_len.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u32.to_le_bytes(),
            &local_offset.to_le_bytes(),
            name_bytes,
        ] {
            central_dir.extend_from_slice(slice);
        }
    }

    let cd_offset = field32(out.len())?;
    let cd_size = field32(central_dir.len())?;
    out.extend_from_slice(&central_dir);

    for slice in [
        &0x0605_4B50u32.to_le_bytes()[..],
        &0u16.to_le_bytes(),
        &0u16.to_le_bytes(),
        &count.to_le_bytes(),
        &count.to_le_bytes(),
        &cd_size.to_le_bytes(),
        &cd_offset.to_le_bytes(),
        &0u16.to_le_bytes(),
    ] {
        out.extend_from_slice(slice);
    }
    Ok(out)
}

fn decompress_entry(
    method: u16,
    raw: &[u8],
    expected_crc: u32,
    name: &str,
    size: usize,
) -> Result<Vec<u8>, String> {
    let plain = match method {
        0 if raw.len() != size => return Err(WRONG_SIZE.to_owned()),
        0 => raw.to_vec(),
        // The declared size has passed the limit, and the output may not grow past it.
        8 => inflate_raw_sized(raw, size)?,
        m => {
            return Err(format!(
                "Unsupported PKZIP compression method {m} on '{name}'"
            ));
        }
    };
    if plain.len() != size {
        return Err(WRONG_SIZE.to_owned());
    }
    if crc32_ieee(&plain) != expected_crc {
        return Err(format!("CRC32 mismatch on '{name}'"));
    }
    Ok(plain)
}

/// One member of an archive, unpacked while it is read. The same limits, size and checksum rules
/// apply as in [`extract`], and the last read fails when the size or the checksum is wrong. It can
/// only be sought back to its start.
pub struct EntryReader<'a> {
    entry: Entry<'a>,
    /// `None` for a member that is stored as it is.
    packed: Option<Inflater<'a>>,
    piece: Vec<u8>,
    /// How much of `piece` was read.
    taken: usize,
    unpacked: usize,
    crc: u32,
}

impl<'a> EntryReader<'a> {
    pub(crate) fn open(bytes: &'a [u8], name: &str) -> Result<Self, String> {
        let entries = read_entries(bytes)?;
        packs_like_a_print(whole_size(&entries), bytes.len())?;
        let entry = entries
            .into_iter()
            .find(|e| e.name == name)
            .ok_or("The file is not in this archive.")?;
        if entry.size > MOST_UNPACKED {
            return Err(too_large(entry.size));
        }
        match entry.method {
            0 if entry.data.len() == entry.size => {}
            8 if can_unpack_to(entry.data, entry.size) => {}
            0 | 8 => return Err(WRONG_SIZE.to_owned()),
            m => return Err(format!("Unsupported PKZIP compression method {m} on '{name}'")),
        }
        let mut reader = Self {
            entry,
            packed: None,
            piece: Vec::new(),
            taken: 0,
            unpacked: 0,
            crc: 0,
        };
        reader.start();
        Ok(reader)
    }

    fn start(&mut self) {
        self.packed =
            (self.entry.method == 8).then(|| Inflater::new(self.entry.data, self.entry.size));
        self.piece.clear();
        (self.taken, self.unpacked, self.crc) = (0, 0, u32::MAX);
    }
}

impl std::io::Read for EntryReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use std::io::Error;
        if out.is_empty() {
            return Ok(0);
        }
        if self.taken == self.piece.len() {
            let piece = match &mut self.packed {
                Some(stream) => stream.next_piece().map_err(Error::other)?,
                None => {
                    let rest = &self.entry.data[self.unpacked..];
                    &rest[..rest.len().min(128 * 1024)]
                }
            };
            self.crc = crc32_more(self.crc, piece);
            self.unpacked += piece.len();
            self.piece.clear();
            self.piece.extend_from_slice(piece);
            self.taken = 0;
            if piece.is_empty() {
                if self.unpacked != self.entry.size {
                    return Err(Error::other(WRONG_SIZE));
                }
                if !self.crc != self.entry.crc {
                    let name = self.entry.name;
                    return Err(Error::other(format!("CRC32 mismatch on '{name}'")));
                }
                return Ok(0);
            }
        }
        let rest = &self.piece[self.taken..];
        let count = rest.len().min(out.len());
        out[..count].copy_from_slice(&rest[..count]);
        self.taken += count;
        Ok(count)
    }
}

impl std::io::Seek for EntryReader<'_> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        if to != std::io::SeekFrom::Start(0) {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        self.start();
        Ok(0)
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(std::array::from_fn(|i| bytes[at + i]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(std::array::from_fn(|i| bytes[at + i]))
}

/// Where the central directory lies and how many members it lists.
struct Directory {
    start: usize,
    end: usize,
    count: usize,
}

/// The central directory is the only complete file list, so its end record has to agree with the
/// bytes: one disk, one count, and a directory that ends exactly where the end record begins. A
/// record that lists fewer members than there are would otherwise hide them from every check.
///
/// Both records are read once, at the place the format puts them. Nothing is searched for twice.
fn find_directory(bytes: &[u8]) -> Result<Directory, String> {
    const END: usize = 22;
    const LOCATOR64: usize = 20;
    const RECORD64: usize = 56;
    let unreadable =
        || "PKZIP archive has no readable central directory (truncated or damaged file)".to_owned();
    let last = bytes.len().checked_sub(END).ok_or_else(unreadable)?;
    let end = (last.saturating_sub(usize::from(u16::MAX))..=last)
        .rev()
        .find(|&at| u32_at(bytes, at) == 0x0605_4B50)
        .filter(|&at| at + END + usize::from(u16_at(bytes, at + 20)) <= bytes.len())
        .ok_or_else(unreadable)?;
    let short = [
        u16_at(bytes, end + 4),
        u16_at(bytes, end + 6),
        u16_at(bytes, end + 8),
        u16_at(bytes, end + 10),
    ];
    let long = [u32_at(bytes, end + 12), u32_at(bytes, end + 16)];
    let mut fields: [u64; 6] = std::array::from_fn(|i| {
        if i < 4 {
            short[i].into()
        } else {
            long[i - 4].into()
        }
    });
    let mut directory_end = end;

    let needs_64 = short.contains(&u16::MAX) || long.contains(&u32::MAX);
    let locator = end
        .checked_sub(LOCATOR64)
        .filter(|&at| u32_at(bytes, at) == 0x0706_4B50);
    if needs_64 || locator.is_some() {
        let damaged = || "PKZIP archive has a damaged ZIP64 end record".to_owned();
        let locator = locator.ok_or_else(damaged)?;
        let record = usize::try_from(u64_at(bytes, locator + 8)).map_err(|_| damaged())?;
        // The record sits directly before its locator. It may carry extra data, but no gap.
        if record
            .checked_add(RECORD64)
            .is_none_or(|min_end| min_end > locator)
            || u32_at(bytes, record) != 0x0606_4B50
            || u64_at(bytes, record + 4) != (locator - record - 12) as u64
            || u32_at(bytes, locator + 4) != 0
            || u32_at(bytes, locator + 16) > 1
        {
            return Err(damaged());
        }
        let wide: [u64; 6] = [
            u32_at(bytes, record + 16).into(),
            u32_at(bytes, record + 20).into(),
            u64_at(bytes, record + 24),
            u64_at(bytes, record + 32),
            u64_at(bytes, record + 40),
            u64_at(bytes, record + 48),
        ];
        // A short field either says "look in the ZIP64 record" or repeats the same value.
        let full = |i: usize| {
            if i < 4 {
                u64::from(u16::MAX)
            } else {
                u64::from(u32::MAX)
            }
        };
        let agrees = |i: usize| fields[i] == wide[i] || fields[i] == full(i);
        if !(0..6).all(agrees) {
            return Err(damaged());
        }
        fields = wide;
        directory_end = record;
    }

    let [disk, directory_disk, count_here, count, size, start] = fields;
    if disk != 0 || directory_disk != 0 || count_here != count {
        return Err("PKZIP archive is split or its entry counts disagree".to_owned());
    }
    if count > MAX_ZIP_ENTRIES as u64 {
        return Err(format!(
            "PKZIP entry count {count} exceeds safety limit of {MAX_ZIP_ENTRIES}"
        ));
    }
    if start.checked_add(size) != Some(directory_end as u64) {
        return Err("PKZIP central directory does not end where its end record says".to_owned());
    }
    // `start` is now known to lie inside `bytes`, so neither cast can lose anything.
    Ok(Directory {
        start: start as usize,
        end: directory_end,
        count: count as usize,
    })
}

/// Reads the real sizes and offset of a member whose 32-bit fields are full, from its ZIP64 extra
/// field. That field holds only the values that are missing, in this fixed order.
fn read_zip64_extra(mut extra: &[u8], fields: [u32; 3]) -> Option<[usize; 3]> {
    let mut wide = loop {
        let (head, rest) = extra.split_at_checked(4)?;
        let (data, next) = rest.split_at_checked(usize::from(u16_at(head, 2)))?;
        if u16_at(head, 0) == 1 {
            break data;
        }
        extra = next;
    };
    let mut out = [0; 3];
    for (slot, short) in out.iter_mut().zip(fields) {
        *slot = if short == u32::MAX {
            let (value, rest) = wide.split_at_checked(8)?;
            wide = rest;
            usize::try_from(u64_at(value, 0)).ok()?
        } else {
            usize::try_from(short).ok()?
        };
    }
    Some(out)
}

#[cfg(test)]
pub(crate) fn find_eocd(bytes: &[u8]) -> Option<(usize, usize)> {
    find_directory(bytes).ok().map(|d| (d.start, d.count))
}

/// Unzips both Store (method 0) and DEFLATE (method 8) PKZIP `.3mf` archives,
/// supporting Central Directory lookup for streaming data-descriptor archives (Bambu Studio / MakerWorld).
pub fn inspect_3mf_zip_binary(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    extract(bytes, |_, _| true)
}

/// Proofs need the entire manufacturing payload. Preserve unknown extensions
/// and textures too. Only recognized preview images may bypass inflation.
pub fn inspect_3mf_for_proof(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    extract(bytes, |name, _| {
        let path = name.to_ascii_lowercase();
        if matches!(
            path.as_str(),
            "[content_types].xml"
                | "3d/3dmodel.model"
                | "metadata/model_settings.config"
                | "metadata/drawplate-contract.json"
                | "metadata/project_settings.config"
                | "metadata/custom_gcode_per_layer.xml"
        ) || path.ends_with(".rels")
            || path.ends_with(".gcode")
            || (path.starts_with("3d/objects/") && path.ends_with(".model"))
        {
            return true;
        }
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", &path));
        let image = [".png", ".jpg", ".jpeg", ".webp"]
            .iter()
            .any(|ext| file.ends_with(ext));
        let plate_view = ["plate_", "top_", "pick_"].iter().any(|prefix| {
            file.strip_prefix(prefix)
                .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit()))
        });
        !(image
            && (matches!(
                dir,
                "thumbnails" | "previews" | "metadata/thumbnails" | "metadata/previews"
            ) || (matches!(dir, "metadata" | "" | "auxiliaries/.thumbnails")
                && (file.starts_with("thumbnail") || file.starts_with("preview") || plate_view))))
    })
}

/// Validate directory bounds without inflating potentially large toolpaths.
pub fn zip_entry_names(bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    extract(bytes, |name, _| {
        names.push(name.to_owned());
        false
    })?;
    Ok(names)
}

pub(crate) fn extract(
    bytes: &[u8],
    mut keep: impl FnMut(&str, usize) -> bool,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let entries = read_entries(bytes)?;
    let whole = whole_size(&entries);
    let mut total_inflated = 0usize;
    let mut files = BTreeMap::new();
    for Entry {
        name,
        method,
        crc,
        size,
        data,
    } in entries
    {
        if !name.ends_with('/') && keep(name, size) {
            packs_like_a_print(whole, bytes.len())?;
            total_inflated = total_inflated.saturating_add(size);
            if total_inflated > MOST_UNPACKED {
                return Err(too_large(total_inflated));
            }
            let plain = decompress_entry(method, data, crc, name, size)?;
            files.insert(name.to_owned(), plain);
        }
    }
    Ok(files)
}

/// A rewritten archive keeps its member names, so a name that could leave the folder it is
/// unpacked into must not get through. Windows also reads `\` and `:` as path syntax. A leading
/// slash, `.` and `//` give one file a second name, which no check would look under. Only a folder
/// entry may end in a slash.
fn is_safe_name(name: &str) -> bool {
    !name.bytes().any(|b| b < 0x20 || matches!(b, b'\\' | b':'))
        && !name
            .strip_suffix('/')
            .unwrap_or(name)
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
}

/// Every member in central directory order, with bounds checked and nothing inflated.
fn read_entries(bytes: &[u8]) -> Result<Vec<Entry<'_>>, String> {
    // An archive cut off at an entry boundary still has valid local headers, so scanning those
    // would hide missing files. Only the directory is read.
    let Directory {
        start,
        end: directory_end,
        count,
    } = find_directory(bytes)?;
    let mut cd_pos = start;
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let cd_hdr_end = cd_pos
            .checked_add(46)
            .filter(|&end| end <= directory_end)
            .ok_or_else(|| "Truncated PKZIP Central Directory header".to_owned())?;
        let sig = u32::from_le_bytes(bytes[cd_pos..cd_pos + 4].try_into().unwrap());
        if sig != 0x0201_4B50 {
            return Err(format!("Invalid Central Directory signature: {sig:#x}"));
        }
        let method = u16::from_le_bytes([bytes[cd_pos + 10], bytes[cd_pos + 11]]);
        let crc = u32::from_le_bytes(bytes[cd_pos + 16..cd_pos + 20].try_into().unwrap());
        let nlen = u16::from_le_bytes([bytes[cd_pos + 28], bytes[cd_pos + 29]]) as usize;
        let elen = u16::from_le_bytes([bytes[cd_pos + 30], bytes[cd_pos + 31]]) as usize;
        let clen = u16::from_le_bytes([bytes[cd_pos + 32], bytes[cd_pos + 33]]) as usize;
        let name_end = cd_hdr_end
            .checked_add(nlen)
            .ok_or_else(|| "PKZIP Central Directory offset overflow".to_owned())?;
        let next_cd = name_end
            .checked_add(elen)
            .and_then(|v| v.checked_add(clen))
            .filter(|&end| end <= directory_end)
            .ok_or_else(|| "Truncated PKZIP Central Directory entry".to_owned())?;
        let fields = [
            u32_at(bytes, cd_pos + 24),
            u32_at(bytes, cd_pos + 20),
            u32_at(bytes, cd_pos + 42),
        ];
        let [size, comp_size, local_off] = if fields.contains(&u32::MAX) {
            read_zip64_extra(&bytes[name_end..name_end + elen], fields)
                .ok_or_else(|| "PKZIP entry has a damaged ZIP64 size field".to_owned())?
        } else {
            fields.map(|v| v as usize)
        };
        let local_hdr_end = local_off
            .checked_add(30)
            .filter(|&end| end <= start)
            .ok_or_else(|| "Truncated PKZIP local header".to_owned())?;
        if bytes[local_off..local_off + 4] != 0x0403_4B50u32.to_le_bytes() {
            return Err("Invalid PKZIP local header signature".to_owned());
        }
        let name = std::str::from_utf8(&bytes[cd_hdr_end..name_end]).map_err(|e| e.to_string())?;
        if !is_safe_name(name) {
            return Err(format!("Unsafe PKZIP entry name {name:?}"));
        }
        // Readers disagree on which copy wins, and 3MF part names ignore ASCII case.
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!("Duplicate PKZIP entry name '{name}'"));
        }
        let l_nlen = u16::from_le_bytes([bytes[local_off + 26], bytes[local_off + 27]]) as usize;
        let l_elen = u16::from_le_bytes([bytes[local_off + 28], bytes[local_off + 29]]) as usize;
        let data_start = local_hdr_end
            .checked_add(l_nlen)
            .and_then(|v| v.checked_add(l_elen))
            .ok_or_else(|| format!("PKZIP offset overflow on '{name}'"))?;
        let data_end = data_start
            .checked_add(comp_size)
            .filter(|&end| end <= start)
            .ok_or_else(|| format!("Truncated PKZIP payload for '{name}'"))?;
        // Some readers trust the local header. They must see the same file as the checks here. Its
        // sizes and checksum may be zeros, because a streamed member has them after the payload.
        if bytes[local_hdr_end..local_hdr_end + l_nlen] != *name.as_bytes()
            || u16_at(bytes, local_off + 8) != method
        {
            return Err(format!(
                "PKZIP local header of '{name}' disagrees with the central directory"
            ));
        }
        entries.push(Entry {
            name,
            method,
            crc,
            size,
            data: &bytes[data_start..data_end],
        });
        cd_pos = next_cd;
    }
    if cd_pos != directory_end {
        return Err(
            "PKZIP central directory lists more entries than its end record says".to_owned(),
        );
    }
    Ok(entries)
}

/// Parses and CRC32-verifies UTF-8 XML/JSON/config entries in a `.3mf` archive.
pub fn inspect_3mf_zip(bytes: &[u8]) -> Result<BTreeMap<String, String>, String> {
    let raw_map = inspect_3mf_zip_binary(bytes)?;
    let mut text_map = BTreeMap::new();
    for (name, data) in raw_map {
        if let Ok(s) = String::from_utf8(data) {
            text_map.insert(name, s);
        }
    }
    Ok(text_map)
}

/// Sixteen bytes at a time or one by one, from any start and in any pieces.
#[test]
fn the_checksum_does_not_depend_on_how_the_bytes_are_split() {
    let bytes: Vec<u8> = (0..700u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    for from in 0..20 {
        for to in from..bytes.len() {
            let part = &bytes[from..to];
            let slow = part.iter().fold(u32::MAX, |crc, &byte| {
                (0..8).fold(crc ^ u32::from(byte), |crc, _| {
                    (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
                })
            });
            assert_eq!(crc32_ieee(part), !slow, "{from}..{to}");
            let (a, b) = part.split_at(part.len() / 3);
            assert_eq!(crc32_more(crc32_more(u32::MAX, a), b), slow);
        }
    }
}

#[test]
fn an_entry_read_in_pieces_is_the_entry_extracted_whole() {
    use std::io::{Read, Seek, SeekFrom};
    let name = "Metadata/plate_1.gcode";
    let plain = b"3MF!";
    let deflated = [0x33, 0xf6, 0x75, 0x53, 0x04, 0x00];
    let read = |zip: &[u8]| -> Result<Vec<u8>, String> {
        let mut entry = EntryReader::open(zip, name)?;
        let mut out = Vec::new();
        for _ in 0..2 {
            entry.seek(SeekFrom::Start(0)).unwrap();
            out.clear();
            let mut byte = [0];
            while entry.read(&mut byte).map_err(|e| e.to_string())? > 0 {
                out.push(byte[0]);
            }
        }
        Ok(out)
    };
    for (method, packed) in [(0, &plain[..]), (8, &deflated[..]), (9, &deflated[..])] {
        for size in [4, 3, 5, 200 * MB] {
            let zip = declares(method, plain, packed, size);
            let whole = inspect_3mf_zip_binary(&zip).map(|mut files| files.remove(name).unwrap());
            if method != 9 || size == 200 * MB {
                assert_eq!(read(&zip), whole, "{method} {size}");
            }
            assert_eq!(read(&zip).is_ok(), size == 4 && method != 9);
            let mut damaged = zip.clone();
            let crc = find_eocd(&damaged).unwrap().0 + 16;
            damaged[crc] ^= 1;
            assert!(read(&damaged).is_err());
        }
    }
    let large: Vec<u8> = (0..400_000u32).map(|i| (i / 7) as u8).collect();
    assert_eq!(read(&declares(0, &large, &large, large.len())).unwrap(), large);
    assert!(EntryReader::open(&declares(0, plain, plain, 4), "other").is_err());
}

#[test]
fn proof_crc_and_selection() {
    assert_eq!(crc32_ieee(b"123456789"), 0xcbf43926);
    assert_eq!(crc32_ieee(b""), 0);
    let names = [
        "[Content_Types].xml",
        "_rels/.rels",
        "3D/3dmodel.model",
        "3D/Objects/plate_1.model",
        "Metadata/model_settings.config",
        "Metadata/drawplate-contract.json",
        "Metadata/project_settings.config",
        "Metadata/custom_gcode_per_layer.xml",
        "3D/Textures/plate_1.png",
        "vendor.bin",
    ];
    let mut entries = names.map(|name| (name, &b"payload"[..])).to_vec();
    entries.push(("Metadata/plate_1.png", b"preview bytes"));
    let mut zip = write_pkzip_stored_bytes(&entries);
    let pos = zip.windows(13).position(|w| w == b"preview bytes").unwrap();
    zip[pos] ^= 1;
    let end = find_eocd(&zip).unwrap().0;
    assert!(inspect_3mf_zip_binary(&zip).is_err());
    let files = inspect_3mf_for_proof(&zip).unwrap();
    assert_eq!(files.len(), names.len());
    for name in names {
        assert_eq!(files[name], b"payload");
    }
    // Every local entry is intact here, but the central directory is gone.
    assert!(
        inspect_3mf_for_proof(&zip[..end])
            .unwrap_err()
            .contains("central directory")
    );
    let pos = zip.windows(7).position(|w| w == b"payload").unwrap();
    zip[pos] ^= 1;
    assert!(inspect_3mf_for_proof(&zip).is_err());
}

/// B-05: every reader and the rewriter refuse a name that could escape its folder.
#[test]
fn unsafe_entry_names_are_rejected() {
    for name in [
        "../../evil",
        "/../evil",
        "3D/../../evil",
        "3D/..",
        "..",
        "Metadata\\evil",
        "C:evil",
        "/C:/evil",
        "Metadata/a\nb",
        "Metadata/a\0b",
        "",
        "/",
        "//",
        // ENGINE-P0-4: other spellings of a name that a check looks for.
        "Metadata/./project_settings.config",
        "./Metadata/project_settings.config",
        "Metadata//project_settings.config",
        "/Metadata/project_settings.config",
        "Metadata/.",
        "Metadata//",
        ".",
    ] {
        let zip = write_pkzip_stored_bytes(&[("3D/3dmodel.model", b"a"), (name, b"b")]);
        for err in [
            inspect_3mf_zip_binary(&zip).unwrap_err(),
            inspect_3mf_for_proof(&zip).unwrap_err(),
            zip_entry_names(&zip).unwrap_err(),
            rewrite_with(&zip, &BTreeMap::new()).unwrap_err(),
        ] {
            assert!(err.contains("Unsafe PKZIP entry name"), "{name:?}: {err}");
        }
    }
    // Dots inside a name and folder entries are ordinary.
    for name in ["3D/a..b.model", "3D/...", "Metadata/.hidden", "Metadata/"] {
        zip_entry_names(&write_pkzip_stored_bytes(&[(name, b"x")])).unwrap();
    }
}

/// ENGINE-P0-4: two readers of one archive must not see two different files.
#[test]
fn a_local_header_that_disagrees_with_the_directory_is_refused() {
    let project = "Metadata/project_settings.config";
    let good = write_pkzip_stored_bytes(&[("3D/3dmodel.model", b"a"), (project, b"{}")]);
    assert_eq!(inspect_3mf_zip_binary(&good).unwrap().len(), 2);
    // The first copy of the name is in the local header and the last is in the directory.
    let is_name = |w: &[u8]| w == project.as_bytes();
    let local = good.windows(project.len()).position(is_name).unwrap() - 30;
    let listed = good.windows(project.len()).rposition(is_name).unwrap() - 46;
    assert!(local < listed);
    for (what, at, value) in [
        ("local name", local + 30, b'X'),
        ("local name, case only", local + 30, b'm'),
        ("listed name", listed + 46, b'X'),
        ("local method", local + 8, 8),
        ("listed method", listed + 10, 8),
        ("local name length", local + 26, project.len() as u8 - 1),
    ] {
        let mut bad = good.clone();
        assert_ne!(bad[at], value, "{what} changes nothing");
        bad[at] = value;
        for err in [
            inspect_3mf_zip_binary(&bad).unwrap_err(),
            inspect_3mf_for_proof(&bad).unwrap_err(),
            zip_entry_names(&bad).unwrap_err(),
            rewrite_with(&bad, &BTreeMap::new()).unwrap_err(),
        ] {
            assert!(err.contains("disagrees with"), "{what}: {err}");
        }
    }
}

/// A-04: the directory must point at a real local header, not at bytes that only look like one.
#[test]
fn a_corrupt_local_header_signature_is_rejected() {
    let zip = write_pkzip_stored_bytes(&[("a.txt", b"x"), ("b.txt", b"y")]);
    let second = zip
        .windows(4)
        .rposition(|w| w == 0x0403_4B50u32.to_le_bytes())
        .unwrap();
    assert!(second > 0);
    for at in [0, 3, second, second + 3] {
        let mut bad = zip.clone();
        bad[at] ^= 1;
        assert!(
            inspect_3mf_zip_binary(&bad)
                .unwrap_err()
                .contains("local header signature"),
            "{at}"
        );
    }
}

#[test]
fn duplicate_names_are_rejected_and_utf8_names_are_flagged() {
    for second in ["3D/3dmodel.model", "3d/3DMODEL.model"] {
        let zip = write_pkzip_stored_bytes(&[("3D/3dmodel.model", b"a"), (second, b"b")]);
        assert!(
            inspect_3mf_zip_binary(&zip)
                .unwrap_err()
                .contains("Duplicate")
        );
    }
    let flags = |name: &str| {
        let zip = write_pkzip_stored_bytes(&[(name, b"x")]);
        assert_eq!(inspect_3mf_zip_binary(&zip).unwrap()[name], b"x");
        let cd = find_eocd(&zip).unwrap().0;
        (
            u16::from_le_bytes([zip[6], zip[7]]),
            u16::from_le_bytes([zip[cd + 8], zip[cd + 9]]),
        )
    };
    assert_eq!(flags("plain.txt"), (0, 0));
    assert_eq!(flags("Pi\u{e8}ce.txt"), (0x0800, 0x0800));
}

/// A large print is read. An archive that claims far more than it could hold is not.
#[test]
fn the_limit_grows_with_the_archive_and_stops_at_a_ceiling() {
    let native = |archive| unpack_limit(archive).min(2048 * MB);
    let browser = |archive| unpack_limit(archive).min(MOST_IN_BROWSER);
    // The real slice this rule was written for: 28 MB holding 155 MB of G-code.
    assert!(native(28 * MB) > 155 * MB && browser(28 * MB) > 155 * MB);
    // One six times as long, on the command line only.
    assert!(native(165 * MB) > 930 * MB && browser(165 * MB) < 930 * MB);
    // Small archives keep the 128 MB they always had, and a bomb gets no more.
    for small in [0, 22, 40_000, MB] {
        assert_eq!(native(small), 128 * MB);
        assert_eq!(browser(small), 128 * MB);
    }
    assert_eq!(native(2 * MB), 200 * MB);
    assert_eq!(native(usize::MAX), 2048 * MB);
}

/// `size` as the directory gives it, over a stored or deflated payload.
#[cfg(test)]
fn declares(method: u16, plain: &[u8], packed: &[u8], size: usize) -> Vec<u8> {
    write_entries(std::iter::once(Entry {
        name: "Metadata/plate_1.gcode",
        method,
        crc: crc32_ieee(plain),
        size,
        data: packed,
    }))
    .unwrap()
}

/// E11: sizes past 32 bits were cut off without a word, which gave a damaged archive.
#[cfg(target_pointer_width = "64")]
#[test]
fn what_a_plain_zip_cannot_hold_is_refused_and_not_cut_off() {
    let entry = |name, size| Entry {
        name,
        method: 8,
        crc: 0,
        size,
        data: b"",
    };
    let full = u32::MAX as usize;
    assert!(write_entries(std::iter::once(entry("a", full - 1))).is_ok());
    // All ones is the mark for ZIP64, so that size cannot be written either.
    for size in [full, full + 1, full + 5] {
        let err = write_entries(std::iter::once(entry("a", size))).unwrap_err();
        assert!(err.contains("too large to write"), "{size}: {err}");
    }
    let long = "a".repeat(usize::from(u16::MAX) + 1);
    let err = write_entries(std::iter::once(entry(long.as_str(), 0))).unwrap_err();
    assert!(err.contains("name is too long"), "{err}");
    let many = usize::from(u16::MAX);
    assert!(write_entries((1..many).map(|_| entry("a", 0))).is_ok());
    let err = write_entries((0..many).map(|_| entry("a", 0))).unwrap_err();
    assert!(err.contains("too large to write"), "{err}");
}

/// The whole way in, for a plate just over the old 128 MB. It is written as DEFLATE blocks that hold
/// their bytes as they are, so the archive is as large as the plate.
#[test]
fn a_plate_over_128_mb_is_unpacked() {
    let plain = vec![b'\n'; 129 * MB];
    let mut packed = Vec::with_capacity(plain.len() + 16 * 1024);
    let blocks = plain.chunks(usize::from(u16::MAX));
    let last = blocks.len() - 1;
    for (i, block) in blocks.enumerate() {
        let len = block.len() as u16;
        packed.push(u8::from(i == last));
        packed.extend(len.to_le_bytes());
        packed.extend((!len).to_le_bytes());
        packed.extend(block);
    }
    let files = inspect_3mf_zip_binary(&declares(8, &plain, &packed, plain.len())).unwrap();
    assert!(files["Metadata/plate_1.gcode"] == plain);
}

#[test]
fn an_archive_that_lies_about_its_size_is_refused() {
    let plain = b"3MF!";
    let deflated = [0x33, 0xf6, 0x75, 0x53, 0x04, 0x00];
    for (method, packed) in [(0, &plain[..]), (8, &deflated[..])] {
        let zip = declares(method, plain, packed, 4);
        let files = inspect_3mf_zip_binary(&zip).unwrap();
        assert_eq!(files["Metadata/plate_1.gcode"], plain);
        // Too small, too large, and more than so small an archive can hold.
        for (size, why) in [(3, WRONG_SIZE), (5, WRONG_SIZE), (200 * MB, "100 times")] {
            let err = inspect_3mf_zip_binary(&declares(method, plain, packed, size)).unwrap_err();
            assert!(err.contains(why), "{method} {size}: {err}");
        }
    }
}

#[test]
fn a_file_over_the_ceiling_is_called_large_and_not_damaged() {
    let text = too_large(MOST_UNPACKED + 1);
    assert!(text.contains(TOO_LARGE), "{text}");
    let bomb = packs_like_a_print(200 * MB, MB).unwrap_err();
    assert!(!bomb.contains(TOO_LARGE), "{bomb}");
    // Large enough to be a real print, but over the ceiling. Nothing is unpacked to find that out.
    let junk = vec![0; 21 * MB];
    let zip = declares(0, b"", &junk, MOST_UNPACKED + 1);
    let err = inspect_3mf_zip_binary(&zip).unwrap_err();
    assert_eq!(err, text);
    assert_eq!(fits_in_one_check(&zip, " Do this."), Err(err + " Do this."));
    // Loose G-code has the same limit in a browser, and is sent to the command line.
    assert_eq!(fits_in_browser(MOST_IN_BROWSER), Ok(()));
    let text = fits_in_browser(MOST_IN_BROWSER + 1).unwrap_err();
    assert!(text.starts_with("This file is too large to check here: it holds 257 MB"));
    assert!(text.contains("drawplate verify"), "{text}");
}
