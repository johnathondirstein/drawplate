use super::*;

#[test]
fn inflates_stored_fixed_and_dynamic_deflate_streams() {
    let fixed_hello: &[u8] = &[243, 72, 205, 201, 201, 87, 240, 64, 144, 138, 0];
    let text = String::from_utf8(inflate_raw(fixed_hello).expect("fixed inflate")).unwrap();
    assert_eq!(text, "Hello Hello Hello!");

    let stored: &[u8] = &[0x01, 0x04, 0x00, 0xFB, 0xFF, b'3', b'M', b'F', b'!'];
    assert_eq!(inflate_raw(stored).unwrap(), b"3MF!");

    let dynamic_xml: &[u8] = &[
        125, 143, 75, 14, 195, 32, 12, 68, 175, 98, 249, 2, 148, 116, 211, 5, 112, 149, 42, 31,
        171, 117, 5, 33, 34, 14, 74, 122, 250, 42, 80, 169, 172, 186, 25, 141, 244, 60, 35, 143, 9,
        113, 34, 15, 219, 204, 98, 49, 176, 247, 28, 72, 40, 161, 51, 137, 214, 184, 165, 145, 86,
        103, 226, 240, 162, 81, 128, 39, 139, 26, 65, 142, 133, 44, 150, 28, 58, 19, 104, 125, 58,
        147, 41, 9, 151, 219, 211, 209, 14, 187, 197, 11, 194, 81, 244, 125, 170, 106, 145, 254,
        195, 42, 210, 13, 83, 191, 118, 73, 220, 207, 15, 223, 90, 200, 186, 132, 114, 87, 190,
        203, 87, 139, 29, 194, 210, 243, 44, 247, 49, 250, 152, 44, 222, 74, 75, 147, 85, 245, 107,
        85, 135, 57, 163, 154, 177, 195, 198, 126, 114, 134, 133, 2, 84, 94, 119, 159, 21, 95, 166,
        202, 120, 247, 1,
    ];
    let xml = String::from_utf8(inflate_raw(dynamic_xml).expect("dynamic inflate")).unwrap();
    assert!(xml.contains(r#"paint_color="8""#) && xml.ends_with("</model>"));
}

#[test]
fn long_codes_and_truncated_tails() {
    let tree =
        HuffmanTree::build(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 15]).unwrap();
    let mut reader = BitReader::new(&[0xff, 0x7f]);
    assert_eq!(tree.decode(&mut reader).unwrap(), 15);
    assert_eq!(tree.decode(&mut reader).unwrap(), 0);
    assert!(tree.decode(&mut reader).is_err());
    assert!(HuffmanTree::build(&[1, 1, 1]).is_err());
    assert_eq!(inflate_raw(&[3, 0]).unwrap(), b"");
    // Empty fixed block followed by a stored block whose header was prefetched.
    assert_eq!(inflate_raw(&[2, 4, 1, 0, 254, 255, 42]).unwrap(), [42]);
    assert!(inflate_raw(&[3]).is_err());
    assert!(inflate_raw(&[0x03, 0x02, 0]).is_err());
}

fn unpack(packed: &[u8], most: usize, careful: bool) -> Result<Vec<u8>, String> {
    let mut stream = Inflater::new(packed, most);
    stream.careful = careful;
    let mut out = Vec::new();
    loop {
        let piece = stream.next_piece()?;
        if piece.is_empty() {
            return Ok(out);
        }
        out.extend_from_slice(piece);
    }
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Lengths of a complete code for `used` of `symbols` symbols, some of them 15 bits long.
fn random_code(rng: &mut Rng, symbols: usize, used: &[usize]) -> Vec<u8> {
    let mut leaves = vec![0u8];
    while leaves.len() < used.len() {
        // Mostly split a deep leaf, so that long codes are common.
        let at = if rng.below(3) == 0 {
            rng.below(leaves.len())
        } else {
            leaves.len() - 1
        };
        if leaves[at] < 15 {
            leaves[at] += 1;
            leaves.push(leaves[at]);
        } else {
            let at = leaves.iter().position(|&l| l < 15).unwrap();
            leaves[at] += 1;
            leaves.push(leaves[at]);
        }
    }
    let mut lengths = vec![0; symbols];
    for (&symbol, len) in used.iter().zip(leaves) {
        lengths[symbol] = len.max(1);
    }
    lengths
}

#[derive(Default)]
struct Bits(Vec<u8>, usize);
impl Bits {
    fn put(&mut self, value: usize, width: u8) {
        for i in 0..usize::from(width) {
            if self.1.is_multiple_of(8) {
                self.0.push(0);
            }
            *self.0.last_mut().unwrap() |= ((value >> i & 1) as u8) << (self.1 % 8);
            self.1 += 1;
        }
    }
    /// The canonical code of a symbol, first bit first.
    fn code(&mut self, lengths: &[u8], symbol: usize) {
        let len = lengths[symbol];
        let shorter: usize = lengths
            .iter()
            .filter(|&&l| l > 0 && l < len)
            .map(|&l| 1 << (len - l))
            .sum();
        let before = lengths[..symbol].iter().filter(|&&l| l == len).count();
        for i in (0..len).rev() {
            self.put((shorter + before) >> i & 1, 1);
        }
    }
}

/// A stream of blocks with random codes, and what it unpacks to.
fn random_stream(rng: &mut Rng, blocks: usize, symbols: usize) -> (Vec<u8>, Vec<u8>) {
    let (mut bits, mut plain) = (Bits::default(), Vec::<u8>::new());
    for block in 0..blocks {
        bits.put(usize::from(block + 1 == blocks), 1);
        if rng.below(6) == 0 {
            bits.put(0, 2);
            let count = rng.below(9_000);
            bits.put(0, ((8 - bits.1 % 8) % 8) as u8);
            bits.put(count, 16);
            bits.put(!count & 0xFFFF, 16);
            for _ in 0..count {
                plain.push(rng.below(256) as u8);
                bits.put(usize::from(*plain.last().unwrap()), 8);
            }
            continue;
        }
        bits.put(2, 2);
        let mut lit_used: Vec<usize> = (0..286).filter(|s| *s == 256 || rng.below(3) > 0).collect();
        let mut dist_used: Vec<usize> = (0..30).filter(|_| rng.below(4) > 0).collect();
        if dist_used.len() < 2 {
            dist_used = vec![0, 29];
        }
        for list in [&mut lit_used, &mut dist_used] {
            for i in 0..list.len() {
                let other = rng.below(list.len());
                list.swap(i, other);
            }
        }
        let lit = random_code(rng, 286, &lit_used);
        let dist = random_code(rng, 30, &dist_used);
        // Every length is written out, with a flat code of four bits for 0 to 15.
        bits.put(286 - 257, 5);
        bits.put(30 - 1, 5);
        bits.put(19 - 4, 4);
        let flat: Vec<u8> = (0..19).map(|s| if s < 16 { 4 } else { 0 }).collect();
        for symbol in CL_ORDER {
            bits.put(usize::from(flat[symbol]), 3);
        }
        for &len in lit.iter().chain(&dist) {
            bits.code(&flat, usize::from(len));
        }
        let ends = [256];
        for symbol in (0..symbols)
            .map(|_| lit_used[rng.below(lit_used.len())])
            .filter(|&s| s != 256)
            .collect::<Vec<_>>()
            .into_iter()
            .chain(ends)
        {
            if symbol < 257 {
                bits.code(&lit, symbol);
                if symbol < 256 {
                    plain.push(symbol as u8);
                }
                continue;
            }
            let far = dist_used[rng.below(dist_used.len())];
            let extra = rng.below(1 << DIST_EXTRA[far]);
            let back = usize::from(DIST_BASE[far]) + extra;
            if back > plain.len() {
                continue;
            }
            let more = rng.below(1 << LEN_EXTRA[symbol - 257]);
            bits.code(&lit, symbol);
            bits.put(more, LEN_EXTRA[symbol - 257]);
            bits.code(&dist, far);
            bits.put(extra, DIST_EXTRA[far]);
            for _ in 0..usize::from(LEN_BASE[symbol - 257]) + more {
                plain.push(plain[plain.len() - back]);
            }
        }
    }
    (bits.0, plain)
}

/// The fast path only saves time: on good streams, on damaged ones and at every size limit, it gives
/// the bytes or the error of the path that checks each symbol.
#[test]
fn the_fast_path_agrees_with_the_careful_one() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut errors, mut long) = (std::collections::BTreeSet::new(), 0);
    for round in 0..60 {
        let (blocks, symbols) = (1 + rng.below(5), [40, 400, 12_000][round % 3]);
        let (packed, plain) = random_stream(&mut rng, blocks, symbols);
        long = long.max(plain.len());
        for careful in [false, true] {
            assert!(unpack(&packed, plain.len(), careful).unwrap() == plain);
        }
        for _ in 0..30 {
            let most = rng.below(plain.len() + 1);
            assert_eq!(
                unpack(&packed, most, false).map(|out| out.len()),
                unpack(&packed, most, true).map(|out| out.len())
            );
            let mut damaged = packed.clone();
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(damaged.len());
                damaged[at] ^= 1 << rng.below(8);
            }
            damaged.truncate(damaged.len() - rng.below(2) * rng.below(damaged.len()));
            let most = plain.len() + rng.below(2) * 1_000_000;
            let fast = unpack(&damaged, most, false);
            assert!(fast == unpack(&damaged, most, true));
            errors.extend(fast.err());
        }
    }
    assert!(long > 2 * BUFFER, "{long}");
    assert!(errors.len() >= 9, "{errors:#?}");
}

#[test]
fn a_stream_never_gives_more_than_it_may() {
    let (packed, plain) = random_stream(&mut Rng(7), 3, 2_000);
    for most in (0..plain.len()).step_by(911).chain([plain.len() - 1]) {
        let mut stream = Inflater::new(&packed, most);
        let mut given = 0;
        let error = loop {
            match stream.next_piece() {
                Ok(piece) => {
                    assert!(!piece.is_empty());
                    given += piece.len();
                    assert!(given <= most);
                }
                Err(e) => break e,
            }
        };
        assert_eq!(error, WRONG_SIZE);
    }
    assert!(inflate_raw_limited(&packed, plain.len()).unwrap() == plain);
}

/// E11: a few bytes that claim gigabytes took that much memory before the first one was unpacked.
#[test]
fn a_size_the_stream_cannot_reach_takes_no_room() {
    let hello: &[u8] = &[243, 72, 205, 201, 201, 87, 240, 64, 144, 138, 0];
    assert_eq!(inflate_raw_sized(hello, 18).unwrap(), b"Hello Hello Hello!");
    for size in [17, 11 * 1032 + 1, usize::MAX] {
        assert_eq!(inflate_raw_sized(hello, size).unwrap_err(), WRONG_SIZE);
    }
    // The best DEFLATE can do: one literal, then matches of 258 bytes at two bits each. A fixed
    // block needs 13 bits for each, so a dynamic one is written out here.
    // Bits: final, dynamic, 286 lengths, 1 distance, 18 code lengths.
    let mut bits: Vec<u8> = Vec::new();
    let mut put =
        |value: u32, count: u32| bits.extend((0..count).map(|i| ((value >> i) & 1) as u8));
    put(1, 1);
    put(2, 2);
    put(29, 5);
    put(0, 5);
    put(14, 4);
    // Code lengths in the order 16 17 18 0 8 7 9 6 10 5 11 4 12 3 13 2 14 1. Symbols 18, 1 and 2
    // are used: 18 has one bit, 1 and 2 have two.
    for symbol in [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1] {
        put(
            match symbol {
                18 => 1,
                1 | 2 => 2,
                _ => 0,
            },
            3,
        );
    }
    // Canonical codes: 18 is 0, 1 is 10 and 2 is 11, first bit first.
    let (one, two) = ((0b01, 2), (0b11, 2));
    // Literal 0 has two bits, 1 to 255 are unused (138 + 117), 256 has two bits, 257 to 284 are
    // unused (28) and 285, a match of 258, has one bit. The one distance has one bit.
    put(two.0, two.1);
    for run in [138, 117] {
        put(0, 1);
        put(run - 11, 7);
    }
    put(two.0, two.1);
    put(0, 1);
    put(28 - 11, 7);
    put(one.0, one.1);
    put(one.0, one.1);
    // Codes: 285 is 0, literal 0 is 10, the end is 11. Distance 1 is 0.
    put(0b01, 2);
    let matches = 40_000;
    put_zeros(&mut bits, 2 * matches);
    bits.extend([1, 1]);
    let packed: Vec<u8> = bits
        .chunks(8)
        .map(|byte| byte.iter().rev().fold(0u8, |all, &bit| (all << 1) | bit))
        .collect();
    let size = 1 + 258 * matches;
    assert!(size > packed.len() * 1000);
    assert!(inflate_raw_sized(&packed, size).unwrap() == vec![0; size]);
}

fn put_zeros(bits: &mut Vec<u8>, count: usize) {
    bits.resize(bits.len() + count, 0);
}

/// Deflated bytes of one entry. The size comes from the central directory, because a streamed
/// archive leaves zeros in the local header and writes a data descriptor after the payload.
fn deflated_entry<'a>(zip: &'a [u8], name: &str) -> &'a [u8] {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([zip[at], zip[at + 1]]));
    let u32_at = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap()) as usize;
    let (mut cd, count) = crate::zip::find_eocd(zip).expect("central directory");
    for _ in 0..count {
        let name_len = u16_at(cd + 28);
        if &zip[cd + 46..cd + 46 + name_len] == name.as_bytes() {
            assert_eq!(u16_at(cd + 10), 8, "{name} is not deflated");
            let local = u32_at(cd + 42);
            let start = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            return &zip[start..start + u32_at(cd + 20)];
        }
        cd += 46 + name_len + u16_at(cd + 30) + u16_at(cd + 32);
    }
    panic!("{name} is not in the archive");
}

#[test]
fn streamed_entry_size_comes_from_the_central_directory() {
    let (name, plain) = ("3D/3dmodel.model", b"Hello Hello Hello!");
    let deflated: &[u8] = &[243, 72, 205, 201, 201, 87, 240, 64, 144, 138, 0];
    let crc = crate::crc32_ieee(plain).to_le_bytes();
    let comp = (deflated.len() as u32).to_le_bytes();
    let size = (plain.len() as u32).to_le_bytes();
    let payload = [deflated, b"PK\x07\x08", &crc, &comp, &size].concat();
    let mut zip = crate::write_pkzip_stored_bytes(&[("a.txt", b"first"), (name, &payload)]);

    // Mark the second entry as deflated and streamed, the way Bambu Studio writes it.
    let cd = crate::zip::find_eocd(&zip).unwrap().0 + 46 + "a.txt".len();
    let local = 30 + "a.txt".len() + "first".len();
    let patches: [(usize, &[u8]); 6] = [
        (local + 6, &[8, 0, 8, 0]),
        (local + 14, &[0; 12]),
        (cd + 8, &[8, 0, 8, 0]),
        (cd + 16, &crc),
        (cd + 20, &comp),
        (cd + 24, &size),
    ];
    for (at, bytes) in patches {
        zip[at..at + bytes.len()].copy_from_slice(bytes);
    }
    assert_eq!(deflated_entry(&zip, name), deflated);
    assert_eq!(inflate_raw(deflated_entry(&zip, name)).unwrap(), plain);
    assert_eq!(crate::inspect_3mf_zip_binary(&zip).unwrap()[name], plain);
}

#[test]
#[ignore = "set DRAWPLATE_BENCH_3MF to a deflated archive with 3D/3dmodel.model"]
fn benchmark_real_model() {
    let path = std::env::var("DRAWPLATE_BENCH_3MF").unwrap();
    let zip = std::fs::read(&path).unwrap();
    let name = "3D/3dmodel.model";
    let reference = std::process::Command::new("unzip")
        .args(["-p", &path, name])
        .output()
        .unwrap();
    assert!(reference.status.success());
    let compressed = deflated_entry(&zip, name);
    assert!(inflate_raw(compressed).unwrap() == reference.stdout);
    let now = std::time::Instant::now();
    for _ in 0..20 {
        std::hint::black_box(inflate_raw(compressed).unwrap());
    }
    let rate = 20.0 * reference.stdout.len() as f64 / 1048576.0 / now.elapsed().as_secs_f64();
    eprintln!("{} bytes, {rate:.1} MiB/s", reference.stdout.len());
}
