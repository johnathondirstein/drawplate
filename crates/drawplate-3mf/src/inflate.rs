#![forbid(unsafe_code)]

//! Pure safe-Rust RFC 1951 raw DEFLATE decompressor (`crates/drawplate-3mf/src/inflate.rs`).
//! Zero external crates, zero `unsafe`. Decompresses Bambu Studio & MakerWorld `.3mf` ZIP entries.

const FAST_BITS: usize = 9;
/// DEFLATE cannot pack better than this: one bit for a match and one for its distance give 258 bytes.
const MOST_TIMES_DEFLATED: usize = 1032;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u64,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    #[inline]
    fn ensure(&mut self, n: u8) {
        if self.bit_cnt >= n {
            return;
        }
        if let Some(word) = self.data[self.byte_pos..].first_chunk::<4>() {
            self.bit_buf |= u64::from(u32::from_le_bytes(*word)) << self.bit_cnt;
            self.byte_pos += 4;
            self.bit_cnt += 32;
            return;
        }
        while self.bit_cnt < n && self.byte_pos < self.data.len() {
            self.bit_buf |= (self.data[self.byte_pos] as u64) << self.bit_cnt;
            self.byte_pos += 1;
            self.bit_cnt += 8;
        }
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n);
        if self.bit_cnt < n {
            return Err("Unexpected EOF in DEFLATE bitstream".to_owned());
        }
        let mask = (1u64 << n) - 1;
        let val = (self.bit_buf & mask) as u32;
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bit_cnt % 8;
        self.bit_buf >>= drop;
        self.bit_cnt -= drop;
    }

    /// Gives back the whole bytes that were read ahead and returns the rest of the input.
    fn aligned_rest(&mut self) -> &'a [u8] {
        self.align_byte();
        self.byte_pos -= usize::from(self.bit_cnt / 8);
        (self.bit_buf, self.bit_cnt) = (0, 0);
        &self.data[self.byte_pos..]
    }
}

struct HuffmanTree {
    fast: [u16; 1 << FAST_BITS],
    first: [u16; 16],
    offsets: [u16; 16],
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn build(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize > 15 {
                return Err("Invalid Huffman code length > 15".to_owned());
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut fast = [0u16; 1 << FAST_BITS];
        let mut first = [0u16; 16];
        let mut offsets = [0u16; 16];
        let mut total = 0;
        for bits in 1..=15 {
            first[bits] = (first[bits - 1] + counts[bits - 1]) << 1;
            if first[bits] + counts[bits] > 1 << bits {
                return Err("Oversubscribed Huffman tree".into());
            }
            offsets[bits] = total;
            total += counts[bits];
        }
        // A lone one-bit code and an unused distance alphabet are legal.
        if first[15] + counts[15] != 1 << 15 && (total != counts[1] || total > 1) {
            return Err("Incomplete Huffman tree".into());
        }
        let mut symbols = vec![0; total as usize];
        let mut next = offsets;
        for (sym, &len) in lengths.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let bits = len as usize;
            let pos = next[bits];
            symbols[pos as usize] = sym as u16;
            next[bits] += 1;
            if bits <= FAST_BITS {
                // Canonical codes arrive MSB first in an LSB-first buffer.
                let code = first[bits] + pos - offsets[bits];
                let prefix = (code.reverse_bits() >> (16 - bits)) as usize;
                for slot in fast[prefix..].iter_mut().step_by(1 << bits) {
                    *slot = (u16::from(len) << 12) | sym as u16;
                }
            }
        }
        Ok(Self {
            fast,
            first,
            offsets,
            counts,
            symbols,
        })
    }

    #[inline]
    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        br.ensure(FAST_BITS as u8);
        let entry = self.fast[br.bit_buf as usize & (self.fast.len() - 1)];
        let bits = (entry >> 12) as u8;
        // The final EOB may have fewer than FAST_BITS available.
        if bits != 0 && bits <= br.bit_cnt {
            br.bit_buf >>= bits;
            br.bit_cnt -= bits;
            return Ok(entry & 0xfff);
        }
        self.decode_long(br)
    }

    fn decode_long(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        br.ensure(15);
        let word = (br.bit_buf as u16).reverse_bits();
        for bits in FAST_BITS + 1..=15.min(br.bit_cnt as usize) {
            let index = (word >> (16 - bits)).wrapping_sub(self.first[bits]);
            if index < self.counts[bits] {
                br.bit_buf >>= bits;
                br.bit_cnt -= bits as u8;
                return Ok(self.symbols[(self.offsets[bits] + index) as usize]);
            }
        }
        Err("Invalid Huffman code in DEFLATE stream".to_owned())
    }
}

/// What a symbol of the fast tables stands for. The low four bits are the length of its code. An
/// entry of zero sends the decoder to the careful path: the end of a block, or a code that no stream
/// may use.
const EXTRA_SHIFT: u32 = 8;
const IS_LITERAL: u32 = 1 << 12;
const IS_LINK: u32 = 1 << 13;
const VALUE_SHIFT: u32 = 16;

fn literal_or_length(symbol: usize) -> u32 {
    match symbol {
        0..=255 => IS_LITERAL | (symbol as u32) << VALUE_SHIFT,
        _ => with_extra(&LEN_BASE, &LEN_EXTRA, symbol.wrapping_sub(257)),
    }
}

fn distance(symbol: usize) -> u32 {
    with_extra(&DIST_BASE, &DIST_EXTRA, symbol)
}

fn with_extra(base: &[u16], extra: &[u8], index: usize) -> u32 {
    match (base.get(index), extra.get(index)) {
        (Some(&base), Some(&extra)) => {
            u32::from(base) << VALUE_SHIFT | u32::from(extra) << EXTRA_SHIFT
        }
        _ => 0,
    }
}

/// Decodes any code in one or two lookups: the first `PRIMARY` bits, then the rest of a longer code
/// in a second table that follows the first one.
struct FastTable<const PRIMARY: u32> {
    entries: Vec<u32>,
    second_mask: usize,
}

impl<const PRIMARY: u32> FastTable<PRIMARY> {
    /// `tree` was built from the same lengths, so they form a valid code.
    fn build(lengths: &[u8], tree: &HuffmanTree, meaning: fn(usize) -> u32) -> Self {
        let longest = u32::from(lengths.iter().copied().max().unwrap_or(0));
        let second_bits = longest.saturating_sub(PRIMARY);
        let mut entries = vec![0; 1 << PRIMARY];
        let mut next = tree.first;
        for (symbol, &len) in lengths.iter().enumerate().filter(|(_, len)| **len > 0) {
            let code = next[usize::from(len)];
            next[usize::from(len)] += 1;
            let len = u32::from(len);
            let code = usize::from(code.reverse_bits() >> (16 - len));
            let entry = match meaning(symbol) {
                0 => 0,
                known => known | len,
            };
            let (range, step) = if len <= PRIMARY {
                (code..1 << PRIMARY, 1 << len)
            } else {
                let prefix = code & ((1 << PRIMARY) - 1);
                if entries[prefix] == 0 {
                    entries[prefix] = IS_LINK | (entries.len() as u32) << VALUE_SHIFT;
                    entries.resize(entries.len() + (1 << second_bits), 0);
                }
                let table = (entries[prefix] >> VALUE_SHIFT) as usize;
                (
                    table + (code >> PRIMARY)..table + (1 << second_bits),
                    1 << (len - PRIMARY),
                )
            };
            for slot in entries[range].iter_mut().step_by(step) {
                *slot = entry;
            }
        }
        Self {
            entries,
            second_mask: (1 << second_bits) - 1,
        }
    }

    #[inline(always)]
    fn entry(&self, bits: u64) -> u32 {
        let entry = self.entries[bits as usize & ((1 << PRIMARY) - 1)];
        if entry & IS_LINK == 0 {
            return entry;
        }
        let second = (bits >> PRIMARY) as usize & self.second_mask;
        self.entries[(entry >> VALUE_SHIFT) as usize + second]
    }
}

struct BlockCodes {
    lit_tree: HuffmanTree,
    dist_tree: HuffmanTree,
    lit: FastTable<10>,
    dist: FastTable<9>,
}

impl BlockCodes {
    fn build(lit_lengths: &[u8], dist_lengths: &[u8]) -> Result<Box<Self>, String> {
        let lit_tree = HuffmanTree::build(lit_lengths)?;
        let dist_tree = HuffmanTree::build(dist_lengths)?;
        Ok(Box::new(Self {
            lit: FastTable::build(lit_lengths, &lit_tree, literal_or_length),
            dist: FastTable::build(dist_lengths, &dist_tree, distance),
            lit_tree,
            dist_tree,
        }))
    }

    fn fixed() -> Result<Box<Self>, String> {
        let mut lengths = [8u8; 288];
        lengths[144..=255].fill(9);
        lengths[256..=279].fill(7);
        Self::build(&lengths, &[5; 32])
    }
}

fn decode_dynamic_trees(br: &mut BitReader<'_>) -> Result<Box<BlockCodes>, String> {
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;

    if hlit > 286 {
        return Err("Invalid HLIT".into());
    }
    let mut cl_lens = [0u8; 19];
    for i in 0..hclen {
        cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::build(&cl_lens)?;
    if cl_tree.symbols.len() < 2 {
        return Err("Incomplete code-length alphabet".into());
    }

    let total = hlit + hdist;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let sym = cl_tree.decode(br)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths
                    .last()
                    .ok_or("Repeat code 16 with no previous length")?;
                let rep = br.read_bits(2)? as usize + 3;
                lengths.extend(std::iter::repeat_n(prev, rep));
            }
            17 => {
                let rep = br.read_bits(3)? as usize + 3;
                lengths.extend(std::iter::repeat_n(0, rep));
            }
            18 => {
                let rep = br.read_bits(7)? as usize + 11;
                lengths.extend(std::iter::repeat_n(0, rep));
            }
            _ => return Err("Invalid code-length symbol".to_owned()),
        }
    }
    if lengths.len() != total || lengths[256] == 0 {
        return Err("Invalid repeat length or missing end-of-block".into());
    }
    BlockCodes::build(&lengths[..hlit], &lengths[hlit..])
}

/// For a file that unpacks to more or less than the archive says. The web app looks for "gives the
/// wrong size" to tell a damaged archive from a setting that can be changed.
pub(crate) const WRONG_SIZE: &str = "This archive gives the wrong size for a file inside it, so nothing was checked: export it again from Snapmaker Orca.";

/// How far back a match can reach.
const WINDOW: usize = 32 * 1024;
const LONGEST_MATCH: usize = 258;
/// A short match is copied in steps of this many bytes, which may write past its end.
const COPY: usize = 16;
const BUFFER: usize = WINDOW + 128 * 1024;

enum Block {
    /// The next bits are a block header.
    Header,
    /// This many bytes follow as they are.
    Stored(usize),
    Coded(Box<BlockCodes>),
}

/// Unpacks a DEFLATE stream piece by piece. Only the last 32 KB and the current piece are in memory.
pub(crate) struct Inflater<'a> {
    br: BitReader<'a>,
    /// The bytes before `len` are unpacked. The oldest are dropped once no match can reach them.
    buffer: Vec<u8>,
    len: usize,
    /// How many more bytes may come out.
    room: usize,
    block: Block,
    last_block: bool,
    /// Leaves out the fast path, to compare the two.
    #[cfg(test)]
    careful: bool,
}

impl<'a> Inflater<'a> {
    /// Longer output than `most` is refused.
    pub(crate) fn new(compressed: &'a [u8], most: usize) -> Self {
        Self {
            br: BitReader::new(compressed),
            buffer: vec![0; BUFFER],
            len: 0,
            room: most,
            block: Block::Header,
            last_block: false,
            #[cfg(test)]
            careful: false,
        }
    }

    /// The next piece, empty at the end of the stream.
    pub(crate) fn next_piece(&mut self) -> Result<&[u8], String> {
        if self.len > WINDOW {
            self.buffer.copy_within(self.len - WINDOW..self.len, 0);
            self.len = WINDOW;
        }
        let from = self.len;
        while self.len + LONGEST_MATCH <= self.buffer.len() {
            let ended = match &mut self.block {
                Block::Header if self.last_block => break,
                Block::Header => {
                    self.last_block = self.br.read_bits(1)? == 1;
                    self.block = match self.br.read_bits(2)? {
                        0 => Block::Stored(self.stored_length()?),
                        1 => Block::Coded(BlockCodes::fixed()?),
                        2 => Block::Coded(decode_dynamic_trees(&mut self.br)?),
                        _ => return Err("Reserved DEFLATE block type 3".to_owned()),
                    };
                    false
                }
                Block::Stored(left) => {
                    let count = (*left).min(self.buffer.len() - self.len);
                    let bytes = &self.br.aligned_rest()[..count];
                    self.buffer[self.len..self.len + count].copy_from_slice(bytes);
                    self.br.byte_pos += count;
                    self.len += count;
                    *left -= count;
                    *left == 0
                }
                Block::Coded(codes) => {
                    #[cfg(test)]
                    let fast = !self.careful;
                    #[cfg(not(test))]
                    let fast = true;
                    if fast {
                        let (br, buffer) = (&mut self.br, &mut self.buffer);
                        let done = fast_symbols(br, codes, buffer, self.len, self.room);
                        self.room -= done - self.len;
                        self.len = done;
                        if self.len + LONGEST_MATCH > self.buffer.len() {
                            break;
                        }
                    }
                    one_symbol(
                        &mut self.br,
                        codes,
                        &mut self.buffer,
                        &mut self.len,
                        &mut self.room,
                    )?
                }
            };
            if ended {
                self.block = Block::Header;
            }
        }
        Ok(&self.buffer[from..self.len])
    }

    fn stored_length(&mut self) -> Result<usize, String> {
        let truncated = || "Truncated uncompressed DEFLATE block".to_owned();
        let (header, rest) = self
            .br
            .aligned_rest()
            .split_first_chunk::<4>()
            .ok_or_else(truncated)?;
        let len = u16::from_le_bytes([header[0], header[1]]);
        if len != !u16::from_le_bytes([header[2], header[3]]) {
            return Err("Corrupt stored DEFLATE block LEN/NLEN".to_owned());
        }
        let len = usize::from(len);
        self.room = self
            .room
            .checked_sub(len)
            .ok_or_else(|| WRONG_SIZE.to_owned())?;
        if rest.len() < len {
            return Err(truncated());
        }
        self.br.byte_pos += 4;
        Ok(len)
    }
}

/// Unpacks symbols while there is so much input and room left that nothing has to be checked twice.
/// It stops in front of the first symbol that is not plainly fine. Returns the new end.
fn fast_symbols(
    br: &mut BitReader<'_>,
    codes: &BlockCodes,
    out: &mut [u8],
    mut at: usize,
    room: usize,
) -> usize {
    // One round writes up to three literals or one match.
    let stop = out
        .len()
        .min(at.saturating_add(room))
        .saturating_sub(LONGEST_MATCH + COPY);
    let (mut bits, mut count, mut pos) = (br.bit_buf, u32::from(br.bit_cnt), br.byte_pos);
    // Tops `bits` up to at least 56. The bits above `count` may be set already, to the same values.
    macro_rules! refill {
        () => {{
            let Some(word) = br.data.get(pos..).and_then(|rest| rest.first_chunk::<8>()) else {
                break;
            };
            bits |= u64::from_le_bytes(*word) << count;
            pos += ((63 - count) >> 3) as usize;
            count |= 56;
        }};
    }
    'symbols: while at < stop {
        refill!();
        let mut entry = codes.lit.entry(bits);
        // Three codes of 15 bits fit in 56.
        for _ in 0..3 {
            if entry & IS_LITERAL == 0 {
                break;
            }
            out[at] = (entry >> VALUE_SHIFT) as u8;
            at += 1;
            bits >>= entry & 15;
            count -= entry & 15;
            entry = codes.lit.entry(bits);
        }
        if entry & IS_LITERAL != 0 {
            continue;
        }
        // A match takes at most 15 + 5 + 15 + 13 bits.
        if count < 48 {
            refill!();
        }
        let extra = |entry: u32, bits: u64| {
            let width = (entry >> EXTRA_SHIFT) & 15;
            let more = (bits >> (entry & 15)) as usize & ((1 << width) - 1);
            ((entry >> VALUE_SHIFT) as usize + more, (entry & 15) + width)
        };
        if entry == 0 {
            break;
        }
        let (len, used) = extra(entry, bits);
        let after = bits >> used;
        let far = codes.dist.entry(after);
        let (dist, more_used) = extra(far, after);
        if far == 0 || dist > at {
            break 'symbols;
        }
        bits = after >> more_used;
        count -= used + more_used;
        let from = at - dist;
        if dist >= COPY {
            for step in (0..len).step_by(COPY) {
                let (old, new) = out.split_at_mut(at + step);
                new[..COPY].copy_from_slice(&old[from + step..][..COPY]);
            }
        } else if dist == 1 {
            let byte = out[from];
            out[at..at + len].fill(byte);
        } else {
            for i in 0..len {
                out[at + i] = out[from + i];
            }
        }
        at += len;
    }
    br.bit_buf = bits & ((1 << count) - 1);
    br.bit_cnt = count as u8;
    br.byte_pos = pos;
    at
}

/// Unpacks one symbol with every check, and says why when it is not a valid one. `true` at the end of
/// the block. The caller has made room for the longest match.
fn one_symbol(
    br: &mut BitReader<'_>,
    codes: &BlockCodes,
    out: &mut [u8],
    at: &mut usize,
    room: &mut usize,
) -> Result<bool, String> {
    let mut take = |len: usize| -> Result<(), String> {
        *room = room.checked_sub(len).ok_or_else(|| WRONG_SIZE.to_owned())?;
        Ok(())
    };
    let sym = codes.lit_tree.decode(br)?;
    if sym < 256 {
        take(1)?;
        out[*at] = sym as u8;
        *at += 1;
        return Ok(false);
    }
    if sym == 256 {
        return Ok(true);
    }
    let l_idx = sym as usize - 257;
    if l_idx >= LEN_BASE.len() {
        return Err(format!("Invalid DEFLATE length symbol {sym}"));
    }
    let len = LEN_BASE[l_idx] as usize + br.read_bits(LEN_EXTRA[l_idx])? as usize;
    let d_sym = codes.dist_tree.decode(br)? as usize;
    if d_sym >= DIST_BASE.len() {
        return Err(format!("Invalid DEFLATE distance symbol {d_sym}"));
    }
    let dist = DIST_BASE[d_sym] as usize + br.read_bits(DIST_EXTRA[d_sym])? as usize;
    if dist > *at {
        return Err("DEFLATE back-reference precedes output start".to_owned());
    }
    take(len)?;
    for i in *at..*at + len {
        out[i] = out[i - dist];
    }
    *at += len;
    Ok(false)
}

/// Decompresses raw RFC 1951 DEFLATE bytes (PKZIP compression method 8), for a caller that does not
/// know how large the plain bytes are. The limit is the one the archive reader has.
pub fn inflate_raw(compressed: &[u8]) -> Result<Vec<u8>, String> {
    inflate_raw_limited(compressed, crate::zip::most_unpacked(compressed.len()))
}

/// Decompresses raw RFC 1951 DEFLATE bytes enforcing an explicit output byte cap.
pub fn inflate_raw_limited(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let guess = compressed.len().saturating_mul(3).min(1024 * 1024);
    inflate_into(
        compressed,
        max_bytes,
        Vec::with_capacity(guess.min(max_bytes)),
    )
}

/// Decompresses a stream whose plain size is declared. The room is taken once, because growing a
/// large buffer needs the old and the new one side by side. Longer output than declared is refused.
/// A size the stream cannot reach is refused before any room is taken.
pub fn inflate_raw_sized(compressed: &[u8], size: usize) -> Result<Vec<u8>, String> {
    if !can_unpack_to(compressed, size) {
        return Err(WRONG_SIZE.to_owned());
    }
    let mut out = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|_| "Not enough memory to unpack this file".to_owned())?;
    inflate_into(compressed, size, out)
}

fn inflate_into(compressed: &[u8], cap: usize, mut out: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut stream = Inflater::new(compressed, cap);
    loop {
        let piece = stream.next_piece()?;
        if piece.is_empty() {
            return Ok(out);
        }
        out.extend_from_slice(piece);
    }
}

/// A stream whose plain size is declared can only be right when this holds.
pub(crate) fn can_unpack_to(compressed: &[u8], size: usize) -> bool {
    size <= compressed.len().saturating_mul(MOST_TIMES_DEFLATED)
}

#[cfg(test)]
#[path = "inflate_tests.rs"]
mod tests;
