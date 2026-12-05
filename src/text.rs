//! Text rules shared by the encoders. Column choices count UTF-16 code units and classify one unit at a
//! time, as Java and TypeScript strings do (spec 2.3 rule 2.5): a character outside the Basic
//! Multilingual Plane is two units, neither of them a letter, digit or space.

use crate::unicode_tables::{DIGIT, LETTER, SPACE_SEPARATOR};

/// The length of s in UTF-16 code units.
pub(crate) fn len16(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

pub(crate) fn to_units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub(crate) fn from_units(u: &[u16]) -> String {
    String::from_utf16_lossy(u)
}

fn in_table(table: &[(u16, u16)], u: u16) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < u {
                std::cmp::Ordering::Less
            } else if lo > u {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn is_surrogate(u: u16) -> bool {
    (0xD800..=0xDFFF).contains(&u)
}

/// Java's Character.isLetter for one UTF-16 unit.
pub(crate) fn is_letter16(u: u16) -> bool {
    if u < 0x80 {
        return (u as u8).is_ascii_alphabetic();
    }
    !is_surrogate(u) && in_table(LETTER, u)
}

/// Java's Character.isDigit (Nd) for one UTF-16 unit.
pub(crate) fn is_digit16(u: u16) -> bool {
    if u < 0x80 {
        return (u as u8).is_ascii_digit();
    }
    !is_surrogate(u) && in_table(DIGIT, u)
}

/// Java's Character.isWhitespace for one UTF-16 unit.
pub(crate) fn is_whitespace16(u: u16) -> bool {
    match u {
        0x09..=0x0D | 0x1C..=0x1F => true,
        0x00A0 | 0x2007 | 0x202F => false, // non-breaking spaces are not whitespace in Java
        _ => !is_surrogate(u) && in_table(SPACE_SEPARATOR, u),
    }
}

/// Java's Character.isLetterOrDigit on one char: false outside the BMP.
pub(crate) fn letter_or_digit_char(c: char) -> bool {
    let n = c as u32;
    n <= 0xFFFF && (is_letter16(n as u16) || is_digit16(n as u16))
}

// ------------------------------------------------------------------ quoting

/// Characters that end a bare value (and '(' ')' inside a wrapped object).
fn unsafe_char(c: char, in_wrap: bool) -> bool {
    match c {
        ',' | '[' | ']' | '{' | '}' | '"' | '\\' | ';' => true,
        '(' | ')' => in_wrap,
        _ => (c as u32) < 0x20,
    }
}

/// Characters that force a key or header name to be quoted, since the header uses them as markers.
fn unsafe_key_char(c: char) -> bool {
    (c as u32) < 0x20 || ",[]{}()\"\\;=:@?+^$".contains(c)
}

/// A leading or trailing space or tab, which readers would drop around bare text.
fn edge_space(s: &str) -> bool {
    let b = s.as_bytes();
    let (a, z) = (b[0], b[b.len() - 1]);
    a == b' ' || a == b'\t' || z == b' ' || z == b'\t'
}

/// Whether a dictionary entry, affix or row key must be quoted. An affix (prefix true) with '+', '$'
/// or '^' is quoted too, since the header reads a prefix up to '$' and a suffix up to '^'.
pub(crate) fn needs_quote_raw(s: &str, in_wrap: bool, prefix: bool) -> bool {
    if s.is_empty() || edge_space(s) {
        return true;
    }
    s.chars()
        .any(|c| unsafe_char(c, in_wrap) || (prefix && matches!(c, '+' | '$' | '^')))
}

/// Whether a string value must be quoted so it reads back as the same string.
pub(crate) fn needs_quote_value(s: &str, in_wrap: bool, top: bool) -> bool {
    if s.is_empty() || edge_space(s) {
        return true;
    }
    // At the top level, text a reader would take for something else (spec 2.3 rule 7.3): a document
    // header, a byte-order mark (every reader drops it) or the typed marker.
    if top && (s.starts_with('@') || s.starts_with('\u{FEFF}') || s.starts_with("!JDOGO/")) {
        return true;
    }
    if s.chars().any(|c| unsafe_char(c, in_wrap)) {
        return true;
    }
    if matches!(s, "~" | "^" | "true" | "false" | "null") {
        return true;
    }
    looks_numeric(s)
}

/// '-'?, ASCII digits, optional '.digits', at least one digit, optional exponent (Java
/// DocEscaper.looksNumeric). '.5' and '007' are numbers.
pub(crate) fn looks_numeric(s: &str) -> bool {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    if i < n && b[i] == b'-' {
        i += 1;
    }
    let ds = i;
    while i < n && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - ds;
    let mut frac = 0;
    if i < n && b[i] == b'.' {
        i += 1;
        let fs = i;
        while i < n && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = i - fs;
        if frac == 0 {
            return false;
        }
    }
    if int_digits == 0 && frac == 0 {
        return false;
    }
    if i < n && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < n && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let es = i;
        while i < n && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == es {
            return false;
        }
    }
    i == n
}

/// Writes s as a JSON string literal: '\b' and '\f' by name, other control characters as lowercase
/// '\u00xx', everything else as it is (spec 2.3 rule 1.4).
pub(crate) fn push_quoted(out: &mut String, s: &str) {
    crate::value::write_json_string(out, s);
}

pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    push_quoted(&mut out, s);
    out
}

pub(crate) fn push_raw_string(out: &mut String, s: &str, in_wrap: bool) {
    if needs_quote_raw(s, in_wrap, false) {
        push_quoted(out, s);
    } else {
        out.push_str(s);
    }
}

pub(crate) fn push_string(out: &mut String, s: &str, in_wrap: bool, top: bool) {
    if needs_quote_value(s, in_wrap, top) {
        push_quoted(out, s);
    } else {
        out.push_str(s);
    }
}

pub(crate) fn write_affix(s: &str) -> String {
    if needs_quote_raw(s, false, true) {
        quote(s)
    } else {
        s.to_string()
    }
}

pub(crate) fn push_key(out: &mut String, k: &str) {
    if k.is_empty() || edge_space(k) || k.chars().any(unsafe_key_char) {
        push_quoted(out, k);
    } else {
        out.push_str(k);
    }
}

// ------------------------------------------------------------------ token estimate

/// The Java codec's calibrated token estimate over UTF-16 units: a run of ASCII digits costs 1 per 3, a
/// run of letters 1 per 4 (at least 1), whitespace nothing, any other unit 1; a non-empty value costs
/// at least 1 in all.
pub(crate) fn token_estimate(s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }
    let mut tokens = 0;
    let mut it = s.chars().peekable();
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            let mut run: usize = 0;
            while it.peek().is_some_and(char::is_ascii_digit) {
                it.next();
                run += 1;
            }
            tokens += run.div_ceil(3);
            continue;
        }
        if (c as u32) > 0xFFFF {
            tokens += 2; // two surrogate units: two symbols
            it.next();
            continue;
        }
        let u = c as u32 as u16;
        if is_letter16(u) {
            let mut run = 0;
            while it
                .peek()
                .is_some_and(|&d| (d as u32) <= 0xFFFF && is_letter16(d as u32 as u16))
            {
                it.next();
                run += 1;
            }
            tokens += 1.max((run + 2) / 4);
            continue;
        }
        if !is_whitespace16(u) {
            tokens += 1;
        }
        it.next();
    }
    tokens.max(1) // as Java: a non-empty value costs at least one token (a lone space too)
}

// ------------------------------------------------------------------ affixes

fn is_boundary(u: u16) -> bool {
    u < 0x80 && b"_-:/.@#".contains(&(u as u8))
}

/// The Java codec's snapPrefix: the common prefix of every value, cut after its last separator, or
/// after a letter that every value follows with a digit ('ORD-' in 'ORD-1', 'v' in 'v12').
pub(crate) fn snap_prefix(strs: &[&str]) -> String {
    if strs.is_empty() {
        return String::new();
    }
    let units: Vec<Vec<u16>> = strs.iter().map(|s| to_units(s)).collect();
    let mut lcp: &[u16] = &units[0];
    for s in &units[1..] {
        let m = lcp.len().min(s.len());
        let mut k = 0;
        while k < m && lcp[k] == s[k] {
            k += 1;
        }
        if k == 0 {
            return String::new();
        }
        lcp = &lcp[..k];
    }
    let mut best = 0;
    for (i, &c) in lcp.iter().enumerate() {
        if is_boundary(c) || (is_letter16(c) && all_followed_by_digit(&units, i + 1)) {
            best = i + 1;
        }
    }
    if best > 0 && (0xD800..=0xDBFF).contains(&lcp[best - 1]) {
        best -= 1; // never split a surrogate pair
    }
    from_units(&lcp[..best])
}

fn all_followed_by_digit(units: &[Vec<u16>], at: usize) -> bool {
    units.iter().all(|s| s.len() > at && is_digit16(s[at]))
}

/// The Java codec's snapSuffix: the longest common suffix after the prefix, cut so that it starts at a
/// separator ('@company.internal', '/END'), never inside a word or number. pfx_len is in UTF-16 units.
pub(crate) fn snap_suffix(strs: &[&str], pfx_len: usize) -> String {
    if strs.is_empty() {
        return String::new();
    }
    let first = to_units(strs[0]);
    if first.len() <= pfx_len {
        return String::new();
    }
    let s0 = &first[pfx_len..];
    let mut common = s0.len();
    for v in &strs[1..] {
        let u = to_units(v);
        if u.len() <= pfx_len {
            return String::new();
        }
        let cur = &u[pfx_len..];
        let m = common.min(cur.len());
        let mut k = 0;
        while k < m && s0[s0.len() - 1 - k] == cur[cur.len() - 1 - k] {
            k += 1;
        }
        common = k;
        if common == 0 {
            return String::new();
        }
    }
    let tail = &s0[s0.len() - common..];
    for (i, &c) in tail.iter().enumerate() {
        if is_boundary(c) {
            return from_units(&tail[i..]);
        }
    }
    String::new()
}

/// Removes a prefix and suffix (counted in UTF-16 units) from s; None when they overlap.
pub(crate) fn strip_affix(s: &str, pfx: &str, sfx: &str) -> Option<String> {
    let u = to_units(s);
    let start = len16(pfx);
    let end = u.len().checked_sub(len16(sfx))?;
    if start > end {
        return None;
    }
    Some(from_units(&u[start..end]))
}

/// s without its first `pfx` and last `sfx` bytes; "" when they overlap or cut a character.
pub(crate) fn middle(s: &str, pfx: usize, sfx: usize) -> &str {
    s.len()
        .checked_sub(sfx)
        .and_then(|end| s.get(pfx..end))
        .unwrap_or("")
}
