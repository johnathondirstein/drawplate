use std::borrow::Cow;

/// Letter, value and the value as written.
pub(super) type Word<'a> = (char, f64, &'a str);

const ON_STACK: usize = 16;

/// The words of one command, on the stack. Slicers write at most nine. Only a longer line than
/// `ON_STACK` uses the heap.
pub(super) struct Words<'a> {
    len: usize,
    stack: [Word<'a>; ON_STACK],
    heap: Vec<Word<'a>>,
}

impl<'a> Words<'a> {
    fn new() -> Self {
        Self {
            len: 0,
            stack: [(' ', 0.0, ""); ON_STACK],
            heap: Vec::new(),
        }
    }

    fn push(&mut self, word: Word<'a>) {
        if self.len < ON_STACK {
            self.stack[self.len] = word;
        } else {
            if self.heap.is_empty() {
                self.heap.extend_from_slice(&self.stack);
            }
            self.heap.push(word);
        }
        self.len += 1;
    }
}

impl<'a> std::ops::Deref for Words<'a> {
    type Target = [Word<'a>];

    fn deref(&self) -> &Self::Target {
        if self.len <= ON_STACK {
            &self.stack[..self.len]
        } else {
            &self.heap
        }
    }
}

pub(super) type ParsedClassicLine<'a> = (Cow<'a, str>, Words<'a>, Vec<char>, bool);

/// 10^22 is the largest power of ten an `f64` holds exactly.
const TENS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];
/// Every whole number up to here is an exact `f64`.
const EXACT_WHOLE: u64 = 1 << 53;

/// A number as it stands in the text, without its sign.
struct Decimal {
    value: f64,
    /// Where it ends.
    end: usize,
    decimals: usize,
    point: bool,
}

/// Reads `123`, `1.25`, `.5` or `5.` from `at`. `None` when there is no digit, or when the digits do
/// not fit an exact `f64`. Both numbers of the division are exact, so IEEE 754 rounds the quotient
/// once, to the same bits `str::parse` gives.
#[inline(always)]
fn exact_decimal(bytes: &[u8], at: usize) -> Option<Decimal> {
    let digits = |from: usize, whole: &mut u64| {
        let mut i = from;
        while let Some(digit) = bytes.get(i).map(|b| b.wrapping_sub(b'0')).filter(|d| *d < 10) {
            // Wraps only past 19 digits, and those are refused below.
            *whole = whole.wrapping_mul(10).wrapping_add(digit.into());
            i += 1;
        }
        i
    };
    let mut whole = 0u64;
    let mut end = digits(at, &mut whole);
    let mut count = end - at;
    let mut decimals = 0;
    let point = bytes.get(end) == Some(&b'.');
    if point {
        let from = end + 1;
        end = digits(from, &mut whole);
        decimals = end - from;
        count += decimals;
    }
    if count == 0 || count > 18 || whole > EXACT_WHOLE {
        return None;
    }
    let value = whole as f64;
    Some(Decimal {
        value: if decimals == 0 { value } else { value / TENS[decimals] },
        end,
        decimals,
        point,
    })
}

/// The same number `str::parse::<f64>` gives, for any text.
pub(super) fn parse_decimal(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let (negative, at) = match bytes.first() {
        Some(b'-') => (true, 1),
        Some(b'+') => (false, 1),
        _ => (false, 0),
    };
    match exact_decimal(bytes, at) {
        Some(Decimal { value, end, .. }) if end == bytes.len() => {
            Some(if negative { -value } else { value })
        }
        _ => text.parse().ok(),
    }
}

/// The words of one `G0` to `G3` move by letter. A letter given twice keeps its last value, as in
/// Klipper. One of these is filled again for every line, so nothing is copied or allocated.
#[derive(Default)]
pub(super) struct MoveWords {
    /// One bit for each letter the line has. Values of other letters are left over from earlier lines.
    seen: u32,
    values: [f64; 32],
    /// Digits behind the point of the E word.
    pub(super) e_decimals: usize,
    /// The F word has a decimal point.
    pub(super) f_has_point: bool,
}

impl MoveWords {
    pub(super) fn of(words: &[Word]) -> Self {
        let mut all = Self::default();
        for &(letter, value, raw) in words {
            let after_point = raw.split_once('.').map(|(_, digits)| digits.len());
            all.set(letter as u8, value, after_point.unwrap_or(0), after_point.is_some());
        }
        all
    }

    #[inline(always)]
    fn set(&mut self, letter: u8, value: f64, decimals: usize, point: bool) {
        let slot = usize::from(letter & 31);
        self.seen |= 1 << slot;
        self.values[slot] = value;
        match letter {
            b'E' => self.e_decimals = decimals,
            b'F' => self.f_has_point = point,
            _ => {}
        }
    }

    #[inline(always)]
    pub(super) fn has(&self, letter: char) -> bool {
        self.seen >> (letter as u32 & 31) & 1 == 1
    }

    /// Nothing but X, Y and E.
    #[inline(always)]
    pub(super) fn only_xye(&self) -> bool {
        const XYE: u32 = 1 << (b'X' & 31) | 1 << (b'Y' & 31) | 1 << (b'E' & 31);
        self.seen & !XYE == 0
    }

    #[inline(always)]
    pub(super) fn get(&self, letter: char) -> Option<f64> {
        self.has(letter).then(|| self.values[letter as usize & 31])
    }

    /// Reads the line that starts at `at` if it is a `G0` to `G3` move the way slicers write it:
    /// capitals, spaces and plain decimals, and maybe a comment. For such a line this gives what
    /// `parse_classic_line` gives after both checksum strips, in one pass that also finds the end of
    /// the line. Returns that end and where the next line starts, as `str::lines` splits them.
    /// `None` for any other line, which then takes the full parser.
    #[inline(always)]
    pub(super) fn read(&mut self, text: &str, at: usize) -> Option<(usize, usize)> {
        let bytes = text.as_bytes();
        if !matches!(bytes.get(at..)?, [b'G', b'0'..=b'3', b' ', ..]) {
            return None;
        }
        self.seen = 0;
        self.e_decimals = 0;
        let mut i = at + 2;
        loop {
            match bytes.get(i) {
                Some(b' ') => i += 1,
                Some(b'\n') => return Some((i, i + 1)),
                Some(b'\r') if bytes.get(i + 1) == Some(&b'\n') => return Some((i, i + 2)),
                Some(b';') => return Some(line_end(text, i)),
                None => return Some((i, i)),
                Some(_) => return None,
            }
            let Some(&letter @ b'A'..=b'Z') = bytes.get(i) else {
                continue;
            };
            let start = i + 1;
            let negative = bytes.get(start) == Some(&b'-');
            let number = exact_decimal(bytes, start + usize::from(negative))?;
            let value = if negative { -number.value } else { number.value };
            self.set(letter, value, number.decimals, number.point);
            i = number.end;
        }
    }
}

/// Where the line around `from` ends and where the next one starts, as `str::lines` splits them.
pub(super) fn line_end(text: &str, from: usize) -> (usize, usize) {
    match text[from..].find('\n') {
        Some(n) => {
            let end = from + n;
            let cr = n > 0 && text.as_bytes()[end - 1] == b'\r';
            (end - usize::from(cr), end + 1)
        }
        None => (text.len(), text.len()),
    }
}

/// `text` without `prefix`, which may be in either case.
pub(super) fn strip_prefix_any_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|start| start.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

pub(super) fn starts_any_case(text: &str, prefix: &str) -> bool {
    strip_prefix_any_case(text, prefix).is_some()
}

/// `text` in lower case, without the heap. `None` when it is longer than any key Drawplate knows.
pub(super) fn known_key<'a>(text: &str, buffer: &'a mut [u8; 40]) -> Option<&'a str> {
    let key = buffer.get_mut(..text.len())?;
    key.copy_from_slice(text.as_bytes());
    key.make_ascii_lowercase();
    std::str::from_utf8(key).ok()
}

/// `text` in upper case. Commands almost always are already.
pub(super) fn upper_case(text: &str) -> Cow<'_, str> {
    if text.bytes().any(|b| b.is_ascii_lowercase()) {
        Cow::Owned(text.to_ascii_uppercase())
    } else {
        Cow::Borrowed(text)
    }
}

/// Parses a classic G/M/T line into `(command_code, [(letter, value, raw_token)], malformed_letters)`, handling both spaced
/// (`M104 T0 S220`) and compact (`M104S220`, `G01X10.5Y-2E1.2`) firmware syntax.
/// Flags classic letters missing a valid numeric value (e.g. `G1 Xfoo`) in `malformed_letters`.
pub(super) fn parse_classic_line(line: &str) -> Option<ParsedClassicLine<'_>> {
    let stripped = strip_line_number_and_checksum(line);
    let bytes = stripped.as_bytes();
    let i = 0usize;
    if i >= bytes.len() {
        return None;
    }
    let lead = bytes[i].to_ascii_uppercase();
    if lead != b'G' && lead != b'M' && lead != b'T' {
        return None;
    }
    // Klipper `klippy/gcode.py:197-224` allows optional whitespace between G/M/T and command digits (e.g. `G 1 X300`).
    let mut num_start = i + 1;
    while num_start < bytes.len() && bytes[num_start].is_ascii_whitespace() {
        num_start += 1;
    }
    if num_start >= bytes.len() || !bytes[num_start].is_ascii_digit() {
        return None;
    }
    let mut j = num_start;
    while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
        j += 1;
    }
    let num_str = &stripped[num_start..j];
    // Written the way the match arms name it: `M104`, not `m104`, `M 104` or `M0104`.
    let already_normal = num_start == 1
        && bytes[0] == lead
        && (bytes[1] != b'0' || j == 2 || bytes[2] == b'.');
    let cmd = if already_normal {
        Cow::Borrowed(&stripped[..j])
    } else {
        let normalized_num = if let Some(dot) = num_str.find('.') {
            let int_part = num_str[..dot].trim_start_matches('0');
            let int_part = if int_part.is_empty() { "0" } else { int_part };
            format!("{}{}", int_part, &num_str[dot..])
        } else {
            let int_part = num_str.trim_start_matches('0');
            if int_part.is_empty() {
                "0".to_string()
            } else {
                int_part.to_string()
            }
        };
        Cow::Owned(format!("{}{}", lead as char, normalized_num))
    };

    let mut words = Words::new();
    let mut malformed_letters = Vec::new();
    let mut saw_comma_decimal = false;
    while j < bytes.len() {
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let ch = bytes[j].to_ascii_uppercase();
        if !ch.is_ascii_alphabetic() {
            malformed_letters.push(ch as char);
            j += 1;
            continue;
        }
        j += 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let val_start = j;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        let mut saw_digit = false;
        while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
            if bytes[j].is_ascii_digit() {
                saw_digit = true;
            }
            j += 1;
        }
        // Detect European comma-decimal syntax (e.g. `X10,5`) rather than silently truncating to `X10`.
        if saw_digit && j + 1 < bytes.len() && bytes[j] == b',' && bytes[j + 1].is_ascii_digit() {
            saw_comma_decimal = true;
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            malformed_letters.push(ch as char);
            continue;
        }
        // An `e`/`E` after digits is an exponent only inside the E word itself (`E1e-5`).
        // After any other word it starts the extruder word, in either case and with or without
        // a sign: `X300E-1` is X=300 and E=-1, never X=30, and `X30e1` is X=30 and E=1.
        if ch == b'E' && saw_digit && j < bytes.len() && bytes[j].eq_ignore_ascii_case(&b'E') {
            let mut exp_j = j + 1;
            if exp_j < bytes.len() && (bytes[exp_j] == b'+' || bytes[exp_j] == b'-') {
                exp_j += 1;
            }
            let exp_digits_start = exp_j;
            while exp_j < bytes.len() && bytes[exp_j].is_ascii_digit() {
                exp_j += 1;
            }
            if exp_j > exp_digits_start {
                j = exp_j;
            }
        }
        if saw_digit {
            let raw_tok = &stripped[val_start..j];
            if let Some(v) = parse_decimal(raw_tok) {
                if v.is_finite() {
                    words.push((ch as char, v, raw_tok));
                } else {
                    malformed_letters.push(ch as char);
                }
            } else {
                malformed_letters.push(ch as char);
            }
        } else {
            malformed_letters.push(ch as char);
        }
    }
    Some((cmd, words, malformed_letters, saw_comma_decimal))
}

pub(super) fn word_val(words: &[(char, f64, &str)], key: char) -> Option<f64> {
    // Klipper `klippy/gcode.py:205-224` stores params in a dict: duplicate keys retain the LAST value.
    words
        .iter()
        .rev()
        .find(|(k, _, _)| *k == key)
        .map(|(_, v, _)| *v)
}

pub(super) fn word_raw<'a>(words: &[(char, f64, &'a str)], key: char) -> Option<&'a str> {
    words
        .iter()
        .rev()
        .find(|(k, _, _)| *k == key)
        .map(|(_, _, raw)| *raw)
}

pub(super) fn parse_strict_nonneg_int(raw: &str) -> Option<usize> {
    let trimmed = raw.trim();
    let digits = trimmed.strip_prefix('+').unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

/// Strips `;` comments per Klipper `klippy/gcode.py:197-224`.
/// Note: `#` only terminates extended-command parameters (handled inside `parse_klipper_params`),
/// NOT classic G/M/T lines (where `G1 X20 # X300` still parses `X300`!).
pub(super) fn strip_gcode_comments(raw: &str) -> &str {
    match raw.find(';') {
        Some(idx) => raw[..idx].trim(),
        None => raw.trim(),
    }
}

/// Strips leading non-`[A-Za-z_*/]` dispatcher prefix (`%G1`, `:G1`, `1G1`, `%T3`, pure `%` tape delimiter),
/// optional leading Klipper `N` line number token (`N123`, `N 12`, `N-1`, `N:1G1`, `N1:G1`, `N:1T3`, `N G1`, `N123T3`),
/// and optional trailing `*<digits>` checksum per Snapmaker U1 Klipper `klippy/gcode.py:196-224`
/// (`args_r = ([A-Z_]+|[A-Z*/])`). Never touches alphabetic commands like `NOZZLE_CLEAN`.
pub(super) fn strip_line_number_and_checksum(line: &str) -> &str {
    let mut s = line.trim();
    // Klipper `args_r.split(line.upper())` discards `parts[0]` (any leading characters outside `[A-Za-z_*/]`).
    let mut lead = 0usize;
    let s_bytes = s.as_bytes();
    while lead < s_bytes.len()
        && !s_bytes[lead].is_ascii_alphabetic()
        && s_bytes[lead] != b'_'
        && s_bytes[lead] != b'*'
        && s_bytes[lead] != b'/'
    {
        lead += 1;
    }
    s = &s[lead..];
    let bytes = s.as_bytes();
    if !bytes.is_empty()
        && bytes[0].eq_ignore_ascii_case(&b'N')
        && (bytes.len() == 1 || (!bytes[1].is_ascii_alphabetic() && bytes[1] != b'_'))
    {
        let mut j = 1usize;
        while j < bytes.len()
            && !bytes[j].is_ascii_alphabetic()
            && bytes[j] != b'_'
            && bytes[j] != b'*'
            && bytes[j] != b'/'
        {
            j += 1;
        }
        s = s[j..].trim_start();
    }
    if let Some(star) = s.rfind('*') {
        let after = &s[star + 1..];
        if !after.is_empty() && after.bytes().all(|b| b.is_ascii_digit()) {
            let prefix = &s[..star];
            let single_q = prefix.bytes().filter(|&b| b == b'\'').count();
            let double_q = prefix.bytes().filter(|&b| b == b'"').count();
            if single_q % 2 == 0 && double_q % 2 == 0 {
                s = prefix.trim_end();
            }
        }
    }
    s
}

/// Parses Klipper extended command `KEY=VALUE` arguments in exact two-stage order per Snapmaker U1 Klipper
/// `klippy/gcode.py:275-319`:
/// 1) Truncate `rest` at the FIRST `#`, `*`, or `;` BEFORE quote stripping.
/// 2) Strip single/double quote delimiters across each whitespace-delimited token BEFORE splitting on `=`.
pub(super) fn parse_klipper_params(rest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let active = match rest.find(['#', '*', ';']) {
        Some(idx) => &rest[..idx],
        None => rest,
    };
    let bytes = active.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let mut token = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                break;
            }
            if b == b'"' || b == b'\'' {
                let quote = b;
                i += 1;
                let inner_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                token.push_str(&active[inner_start..i]);
                if i < bytes.len() && bytes[i] == quote {
                    i += 1;
                }
            } else {
                let ch_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'"'
                    && bytes[i] != b'\''
                {
                    i += 1;
                }
                token.push_str(&active[ch_start..i]);
            }
        }
        if let Some(eq_idx) = token.find('=') {
            let key = token[..eq_idx].trim().to_ascii_uppercase();
            let val = token[eq_idx + 1..].to_string();
            if !key.is_empty() {
                out.push((key, val));
            }
        }
    }
    out
}

pub(super) fn klipper_param_i64(params: &[(String, String)], key: &str) -> Option<i64> {
    klipper_param_str(params, key).and_then(|s| s.trim().parse::<i64>().ok())
}

pub(super) fn klipper_param_str<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

pub(super) fn klipper_param_f64(params: &[(String, String)], key: &str) -> Option<f64> {
    let raw = klipper_param_str(params, key)?;
    let v = raw.trim().parse::<f64>().ok()?;
    if v.is_finite() { Some(v) } else { None }
}

/// Returns the executable motion and its last F token, if present.
pub(crate) fn motion_feed(line: &str) -> Option<(&str, Option<&str>)> {
    let code = strip_line_number_and_checksum(strip_gcode_comments(line));
    let (cmd, words, _, _) = parse_classic_line(code)?;
    matches!(cmd.as_ref(), "G0" | "G1" | "G2" | "G3").then(|| (code, word_raw(&words, 'F')))
}

#[cfg(test)]
mod tests {
    use super::*;

    impl<'a> IntoIterator for Words<'a> {
        type Item = Word<'a>;
        type IntoIter = std::vec::IntoIter<Word<'a>>;

        fn into_iter(self) -> Self::IntoIter {
            Vec::from(&*self).into_iter()
        }
    }

    fn random(seed: u64) -> impl FnMut(usize) -> usize {
        let mut state = seed;
        move |n| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % n
        }
    }

    fn same_as_std(text: &str) {
        let (ours, std) = (parse_decimal(text), text.parse::<f64>().ok());
        assert_eq!(ours.map(f64::to_bits), std.map(f64::to_bits), "{text:?}");
    }

    #[test]
    fn decimals_match_the_standard_parser_bit_for_bit() {
        for text in [
            "", "+", "-", ".", "-.", "+.", "0", "-0", "+0", "-0.0", ".0", "0.", "5.", ".5", "-.5",
            "+5", "--5", "1.2.3", "1..2", "nan", "NaN", "-nan", "inf", "-inf", "infinity", "1e5",
            "1E5", "1e", "1e+", "e5", ".e5", "1e400", "-1e400", "1e-400", "5e-324", "2.5e-324",
            "1.7976931348623157e308", "1.7976931348623159e308", " 1", "1 ", "1,5", "0x10", "1_0",
            // Around the last whole number that is exact, and around 18 and 19 digits.
            "9007199254740991", "9007199254740992", "9007199254740993", "9007199254740994",
            "900719925474099.3", "90071992547409.93", ".9007199254740993", "0.30000000000000004",
            "999999999999999999", "9999999999999999999", "18446744073709551615",
            "18446744073709551616", "184467440737095516160", "0.000000000000000001",
            "0.0000000000000000001", "0000000000000000000001", "0000000000000000000001.5",
            "0.0000000000000000000000000000000000001", "123456789012345678", "1234567890123456789",
            // Half way between two neighbours.
            "0.500000000000000166533453693773481063544750213623046875",
            "1.00000000000000011102230246251565404236316680908203125", "2.2250738585072011e-308",
        ] {
            same_as_std(text);
        }
        let mut pick = random(11);
        for _ in 0..400_000 {
            let (before, after) = (pick(9), pick(12));
            let mut text = ["", "-", "+"][pick(3)].to_owned();
            text.extend((0..before).map(|_| char::from(b'0' + pick(10) as u8)));
            if pick(5) > 0 {
                text.push('.');
            }
            text.extend((0..after).map(|_| char::from(b'0' + pick(10) as u8)));
            if pick(40) == 0 {
                text.push(['e', 'E', '.', '-', 'x'][pick(5)]);
                text.push(char::from(b'0' + pick(10) as u8));
            }
            same_as_std(&text);
        }
    }

    /// Every letter with its value, the digits of E and the point of F.
    type PlainWords = (Vec<(char, u64)>, Option<usize>, Option<bool>);

    /// What `process_line` did with every move before there was a short cut.
    fn full(raw: &str) -> Option<(String, PlainWords, Vec<char>, bool)> {
        let code = strip_line_number_and_checksum(strip_gcode_comments(raw));
        parse_classic_line(code).map(|(cmd, words, malformed, comma)| {
            for letter in 'A'..='Z' {
                let same = |v: Option<f64>| v.map(f64::to_bits);
                assert_eq!(same(MoveWords::of(&words).get(letter)), same(word_val(&words, letter)));
            }
            (cmd.into_owned(), plain(&MoveWords::of(&words)), malformed, comma)
        })
    }

    fn plain(words: &MoveWords) -> PlainWords {
        let all = ('A'..='Z').filter_map(|k| Some((k, words.get(k)?.to_bits())));
        (
            all.collect(),
            words.has('E').then_some(words.e_decimals),
            words.has('F').then_some(words.f_has_point),
        )
    }

    #[test]
    fn the_short_cut_for_moves_reads_what_the_full_parser_reads() {
        const PIECES: [&str; 48] = [
            " X10.5", " Y-2", " Z.2", " E.03", " F1200", " E-.8", " X-0", " X+5", " X5.", " I1 J2",
            " ", "  ", "\t", ";", " ; X9 *5", "*7", " *7", " *5 *6", ".", "-", "+", " X", " x5",
            " X1E5", " E1E-5", " X1,5", " 5", "Y3", " N5", " \u{a0}", " é", ";é", "\r", " \"",
            " X9007199254740993", " X0.1234567890123456789", " E1e400", " _", " /", " X 5", " X- 5",
            " S1 P2 K3 A4 B5 C6 D7", " X1", " X2 X3", " M1", " G1", " T2", "1",
        ];
        let mut pick = random(5);
        let mut short = 0;
        // One for all lines, as in a real check. Nothing of an earlier line may show.
        let mut words = MoveWords::default();
        for _ in 0..300_000 {
            let mut line = ["G0", "G1", "G2", "G3", "G1 X1", "G1 Y2.5 E1"][pick(6)].to_owned();
            for _ in 0..pick(7) {
                // Most lines keep to what a slicer writes, so the short cut is really taken.
                let among = if pick(3) == 0 { PIECES.len() } else { 10 };
                line.push_str(PIECES[pick(among)]);
            }
            if let Some(ends) = words.read(&line, 0) {
                let ours = Some((line[..2].to_owned(), plain(&words), Vec::new(), false));
                assert_eq!(ours, full(&line), "{line:?}");
                assert_eq!(ends, (line.len(), line.len()), "{line:?}");
                short += 1;
            }
        }
        assert!((60_000..290_000).contains(&short), "{short}");
        assert!(words.read("G1 X3 *5 *6", 0).is_none() && words.read("G10 X1", 0).is_none());
    }

    #[test]
    fn lines_end_where_the_standard_library_ends_them() {
        const PIECES: [&str; 12] = [
            "G1 X1 Y2", "G1 X1 ; é", "G1 X1 ", ";x", "M83", "\n", "\n", "\r\n", "\r\n", "\r", " ", "é",
        ];
        let mut pick = random(3);
        let mut words = MoveWords::default();
        for _ in 0..200_000 {
            let text: String = (0..pick(9)).map(|_| PIECES[pick(PIECES.len())]).collect();
            let (mut at, mut ours) = (0, Vec::new());
            while at < text.len() {
                let (end, next) = words.read(&text, at).unwrap_or_else(|| line_end(&text, at));
                ours.push(&text[at..end]);
                at = next;
            }
            assert_eq!(ours, text.lines().collect::<Vec<_>>(), "{text:?}");
        }
    }

    #[test]
    fn a_line_with_more_words_than_the_stack_holds_keeps_them_all() {
        for count in [15, 16, 17, 40] {
            let line: String = (0..count).map(|n| format!(" X{n}")).collect();
            let line = format!("G1{line}");
            let (_, words, ..) = parse_classic_line(&line).unwrap();
            assert_eq!(words.len(), count);
            assert_eq!(word_val(&words, 'X'), Some((count - 1) as f64));
            let mut plain_words = MoveWords::default();
            plain_words.read(&line, 0).unwrap();
            assert_eq!(plain(&plain_words), plain(&MoveWords::of(&words)));
        }
    }

    #[test]
    fn a_command_that_needs_no_rewriting_is_not_copied() {
        for (line, name, copied) in [
            ("M104 S1", "M104", false),
            ("M0", "M0", false),
            ("M0.5", "M0.5", false),
            ("G92.1 X1", "G92.1", false),
            ("M0104 S1", "M104", true),
            ("M00", "M0", true),
            ("m104", "M104", true),
            ("M 104", "M104", true),
            ("G01.5", "G1.5", true),
        ] {
            let (cmd, ..) = parse_classic_line(line).unwrap();
            assert_eq!((cmd.as_ref(), matches!(cmd, Cow::Owned(_))), (name, copied), "{line}");
        }
    }
}
