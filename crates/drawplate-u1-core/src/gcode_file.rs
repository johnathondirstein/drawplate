#![forbid(unsafe_code)]

//! Checks a G-code file without holding all of it in memory, whether it comes from a disk or is
//! being unpacked from an archive.
//!
//! The settings stand after the moves, so the file is read once to find them and again to replay
//! the moves. Both passes check every byte in the same way. The second also computes the digest for
//! the receipt, so the receipt names exactly the bytes that were replayed.
//!
//! What a pass does with the bytes alone does not wait for the replay. A long file gets a second
//! thread for it where there are threads. The replay sees the same pieces in the same order.

use crate::file_settings::{FileSettings, Scan};
use crate::gcode_verify::{
    Replayed, ToolpathPreviewData, U1GcodeVerifyPolicy, U1GcodeVerifyReport, plain_piece,
};
use crate::receipt::{FlightCheckReceipt, ReceiptInputDigest, receipt_for};
use crate::sha256::Sha256Stream;
use drawplate_3mf::sliced::PlateInfo;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::sync::mpsc::{channel, sync_channel};

/// How much of the file is in memory at a time, unless one line is longer.
const PIECE_BYTES: usize = 256 * 1024;
/// Pieces that may wait for the replay.
const PIECES_AHEAD: usize = 2;

/// Hands out a source in pieces that end where a line ends.
struct Pieces<R> {
    source: R,
    buffer: Vec<u8>,
    filled: usize,
    /// The start of `buffer` that was handed out last time.
    given: usize,
    /// The start of the file was handed out.
    begun: bool,
}

impl<R: Read + Seek> Pieces<R> {
    fn rewind(&mut self) -> io::Result<()> {
        (self.filled, self.given, self.begun) = (0, 0, false);
        self.source.seek(SeekFrom::Start(0)).map(|_| ())
    }

    /// Empty at the end of the file.
    fn next(&mut self) -> io::Result<&[u8]> {
        self.buffer.copy_within(self.given..self.filled, 0);
        self.filled -= self.given;
        loop {
            let mut ended = false;
            while self.filled < self.buffer.len() && !ended {
                match self.source.read(&mut self.buffer[self.filled..]) {
                    Ok(n) => {
                        self.filled += n;
                        ended = n == 0;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            let bytes = &self.buffer[..self.filled];
            let last_line_end = bytes.iter().rposition(|&b| b == b'\n');
            if ended || last_line_end.is_some() {
                self.given = match last_line_end {
                    Some(at) if !ended => at + 1,
                    _ => self.filled,
                };
                return Ok(&self.buffer[..self.given]);
            }
            // One line fills the whole buffer.
            self.buffer.resize(self.buffer.len() * 2, 0);
        }
    }
}

/// What stands next in a file. `P` is a piece of its text.
enum Next<P> {
    Text(P),
    End,
    NotPlain,
}

impl<R: Read + Seek> Pieces<R> {
    fn next_text(&mut self) -> io::Result<Next<&str>> {
        let starts_file = !std::mem::replace(&mut self.begun, true);
        let piece = self.next()?;
        if piece.is_empty() {
            return Ok(Next::End);
        }
        Ok(plain_piece(piece, starts_file).map_or(Next::NotPlain, Next::Text))
    }
}

/// One pass over the file. Every piece goes to `ahead` first, maybe on another thread and before
/// `each` is done with an earlier one. `each` stops the pass with `false`. `false` when the pass was
/// stopped, or when the file is not plain G-code text.
fn pass<R: Read + Seek + Send>(
    pieces: &mut Pieces<R>,
    mut ahead: impl FnMut(&str) + Send,
    mut each: impl FnMut(&str) -> bool,
) -> io::Result<bool> {
    pieces.rewind()?;
    let mut alone = cfg!(target_family = "wasm");
    let half = pieces.buffer.len() / 2;
    loop {
        let text = match pieces.next_text()? {
            Next::Text(text) => text,
            end => return Ok(matches!(end, Next::End)),
        };
        // More is likely to follow a full piece.
        let long = text.len() > half;
        ahead(text);
        if !each(text) {
            return Ok(false);
        }
        if long && !std::mem::replace(&mut alone, true)
            && let Some(done) = rest_with_a_helper(pieces, &mut ahead, &mut each)
        {
            return done;
        }
    }
}

/// The rest of a pass, with everything but `each` on a second thread. `None` when there is none to
/// be had, and then nothing was read.
fn rest_with_a_helper<R: Read + Seek + Send>(
    pieces: &mut Pieces<R>,
    ahead: &mut (impl FnMut(&str) + Send),
    each: &mut impl FnMut(&str) -> bool,
) -> Option<io::Result<bool>> {
    std::thread::scope(|scope| {
        let (give, given) = sync_channel::<io::Result<Next<String>>>(PIECES_AHEAD);
        let (hand_back, used) = channel::<String>();
        let helper = move || {
            loop {
                let next = pieces.next_text().map(|next| match next {
                    Next::Text(text) => {
                        ahead(text);
                        let mut copy = used.try_recv().unwrap_or_default();
                        copy.clear();
                        copy.push_str(text);
                        Next::Text(copy)
                    }
                    Next::End => Next::End,
                    Next::NotPlain => Next::NotPlain,
                });
                let last = !matches!(next, Ok(Next::Text(_)));
                // Nobody takes it once `each` has stopped the pass.
                if give.send(next).is_err() || last {
                    return;
                }
            }
        };
        std::thread::Builder::new().spawn_scoped(scope, helper).ok()?;
        // Without an end the helper panicked, and `scope` passes that on.
        while let Ok(next) = given.recv() {
            match next {
                Ok(Next::Text(text)) => {
                    if !each(&text) {
                        break;
                    }
                    let _ = hand_back.send(text);
                }
                Ok(end) => return Some(Ok(matches!(end, Next::End))),
                Err(e) => return Some(Err(e)),
            }
        }
        Some(Ok(false))
    })
}

/// A plain G-code file that carries no receipt.
pub struct GcodeFile<R> {
    pieces: Pieces<R>,
    settings: FileSettings,
}

impl<R: Read + Seek + Send> GcodeFile<R> {
    /// `None` for an archive, for anything that is not plain G-code text and for a file with a
    /// receipt in it. Read those whole and use [`crate::decode_gcode_bytes`].
    pub fn open(source: R) -> io::Result<Option<Self>> {
        Self::with_pieces_of(source, PIECE_BYTES)
    }

    fn with_pieces_of(source: R, bytes: usize) -> io::Result<Option<Self>> {
        let mut pieces = Pieces {
            source,
            buffer: vec![0; bytes],
            filled: 0,
            given: 0,
            begun: false,
        };
        let mut scan = Scan::default();
        let plain = pass(
            &mut pieces,
            |_| {},
            |text| {
                scan.take(text);
                true
            },
        )?;
        let settings = scan.finish();
        Ok((plain && !settings.stamped).then_some(Self { pieces, settings }))
    }

    /// [`crate::profiles::resolve_policy_for_plate`] for this file.
    pub fn resolve_policy(
        &self,
        preset: Option<&str>,
        nozzle_mm: Option<f64>,
        polymers: Option<[&str; 4]>,
        archive: Option<&PlateInfo>,
    ) -> Result<U1GcodeVerifyPolicy, String> {
        crate::profiles::resolve_from_settings(&self.settings, preset, nozzle_mm, polymers, archive)
    }

    /// The same report and receipt as [`crate::verify_u1_gcode`] and
    /// [`crate::compute_flight_check_receipt`] give for these bytes in memory. An error when the file
    /// cannot be read again or is no longer the one that was opened.
    pub fn verify(
        &mut self,
        policy: &U1GcodeVerifyPolicy,
    ) -> io::Result<(U1GcodeVerifyReport, FlightCheckReceipt)> {
        let (replayed, effective, input) = self.replay(policy, false)?;
        let report = replayed.report(&effective);
        let receipt = receipt_for(input, &effective, &report);
        Ok((report, receipt))
    }

    /// [`Self::verify`] with the toolpaths of [`crate::verify_and_extract_toolpath`].
    pub fn verify_with_toolpath(
        &mut self,
        policy: &U1GcodeVerifyPolicy,
    ) -> io::Result<(ToolpathPreviewData, FlightCheckReceipt)> {
        let (replayed, effective, input) = self.replay(policy, true)?;
        let preview = replayed.preview(&effective);
        let receipt = receipt_for(input, &effective, &preview.meta.report);
        Ok((preview, receipt))
    }

    fn replay(
        &mut self,
        policy: &U1GcodeVerifyPolicy,
        preview: bool,
    ) -> io::Result<(Replayed, U1GcodeVerifyPolicy, ReceiptInputDigest)> {
        let (effective, support) = policy.with_settings(&self.settings);
        let (pieces, settings) = (&mut self.pieces, &self.settings);
        let mut sha256 = String::new();
        let replayed = Replayed::run(settings, &effective, support, preview, |replay| {
            let (mut digest, mut scan) = (Sha256Stream::default(), Scan::default());
            let mut useful = true;
            let whole = pass(
                pieces,
                |piece| {
                    digest.update(piece.as_bytes());
                    scan.take(piece);
                },
                |piece| {
                    useful = replay(piece);
                    useful
                },
            )?;
            if useful && !(whole && scan.finish() == *settings) {
                return Err(io::Error::other(
                    "the file changed while it was being checked",
                ));
            }
            sha256 = digest.hex();
            Ok(())
        })?;
        let input = ReceiptInputDigest {
            sha256,
            bytes: settings.file_bytes,
        };
        Ok((replayed, effective, input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::showcase::{ShowcaseGcodeVariant, build_showcase_nozzle_caddy_gcode};
    use crate::{
        compute_flight_check_receipt, decode_gcode_bytes, verify_and_extract_toolpath,
        verify_u1_gcode,
    };
    use std::io::Cursor;

    /// The answer in memory, or `None` where the file is refused or stamped.
    fn whole(bytes: &[u8], preset: Option<&str>) -> Option<String> {
        let text = decode_gcode_bytes(bytes, &U1GcodeVerifyPolicy::default()).ok()?;
        if crate::receipt::strip_drawplate_stamp(bytes).len() != bytes.len() {
            return None;
        }
        let policy =
            crate::profiles::resolve_policy_for_gcode(text, preset, None, None).unwrap();
        let report = verify_u1_gcode(text, &policy);
        let receipt = compute_flight_check_receipt(bytes, &policy, &report);
        let preview = verify_and_extract_toolpath(text, &policy);
        let drawn = (&preview.meta, &preview.segments);
        Some(serde_json::to_string(&((report, &receipt), (drawn, &receipt))).unwrap())
    }

    fn in_pieces(bytes: &[u8], preset: Option<&str>, size: usize) -> Option<String> {
        let mut file = GcodeFile::with_pieces_of(Cursor::new(bytes), size).unwrap()?;
        let policy = file.resolve_policy(preset, None, None, None).unwrap();
        let checked = file.verify(&policy).unwrap();
        let (preview, receipt) = file.verify_with_toolpath(&policy).unwrap();
        let drawn = (&preview.meta, &preview.segments);
        Some(serde_json::to_string(&(checked, (drawn, &receipt))).unwrap())
    }

    #[test]
    fn a_file_in_pieces_gets_the_answer_it_gets_in_memory() {
        let clean = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyClean);
        let spike = build_showcase_nozzle_caddy_gcode(ShowcaseGcodeVariant::NozzleCaddyTpuSpike);
        // The low move at the end makes the replay start again with the full grid.
        let twice = format!("{clean}G1 X60 Y60 Z0.2 F9000\nG1 X120 Y120\n");
        let files = [
            clean.replace('\n', "\r\n"),
            format!("\u{feff}{clean}"),
            clean.trim_end().to_owned(),
            clean,
            spike,
            twice,
            String::new(),
            "\n".into(),
            "G28".into(),
            "; no line end = 1".into(),
        ];
        for text in &files {
            for preset in [None, Some("u1-0.6-hardened")] {
                let expected = whole(text.as_bytes(), preset);
                assert!(expected.is_some());
                for size in [1, 7, 64, 4_096, PIECE_BYTES] {
                    assert!(
                        in_pieces(text.as_bytes(), preset, size) == expected,
                        "{size} {preset:?} {:?}",
                        &text[..text.len().min(40)]
                    );
                }
            }
        }
    }

    #[test]
    fn what_is_not_plain_unstamped_text_is_left_to_the_whole_file_path() {
        for bytes in [
            &b"PK\x03\x04 G28\n"[..],
            b"PK\x05\x06",
            b"\x1f\x8b G28",
            b"\x89PNG\r\n\x1a\nG28\n",
            b"\xff\xfeG\0",
            b"G28\nG1 X1\0\n",
            b"G28\n; \xff\nG1 X1\n",
            b"G28\n; cut \xe2\x82",
            b"G28\rG1 X1\n",
            b"G28\nG1 X1\r",
            b"G28\n; drawplate-receipt: sha256:a\n",
            b"; drawplate-unstamped: earlier\nG28\n",
            b"\xef\xbb\xbf; drawplate-receipt: sha256:a\nG28\n",
        ] {
            assert_eq!(whole(bytes, None), None, "{bytes:?}");
            for size in [16, 64, PIECE_BYTES] {
                assert_eq!(in_pieces(bytes, None, size), None, "{size} {bytes:?}");
            }
        }
        // These only look like it.
        for bytes in [&b"G28 ; drawplate-receipt: x\n"[..], b"G28\nPK\x03\x04\n"] {
            assert_eq!(in_pieces(bytes, None, 8), whole(bytes, None));
            assert!(whole(bytes, None).is_some());
        }
    }

    /// Gives other bytes from the second pass on.
    struct Changing(Vec<Cursor<Vec<u8>>>);
    impl Read for Changing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0[0].read(buf)
        }
    }
    impl Seek for Changing {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            if self.0[0].position() > 0 && self.0.len() > 1 {
                self.0.remove(0);
            }
            self.0[0].seek(to)
        }
    }

    #[test]
    fn a_file_with_other_settings_the_second_time_is_an_error() {
        let first = b"; nozzle_diameter = 0.4\nG28\n".to_vec();
        for second in [
            &b"; nozzle_diameter = 0.6\nG28\n"[..],
            b"; nozzle_diameter = 0.4\nG28",
            b"; nozzle_diameter = 0.4\nG2\0\n",
            b"",
        ] {
            let source = Changing(vec![Cursor::new(first.clone()), Cursor::new(second.to_vec())]);
            let mut file = GcodeFile::open(source).unwrap().unwrap();
            let policy = file.resolve_policy(None, None, None, None).unwrap();
            let error = file.verify(&policy).unwrap_err();
            assert!(error.to_string().contains("changed"), "{error}");
        }
    }
}
