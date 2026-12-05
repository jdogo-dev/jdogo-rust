//! Readers for older layouts. JDogo 1.x text ('|'-separated rows) and the old typed layout
//! ('!JDOGO/2 @mode TYPED') must still load (spec 2.1 rule 10.3). This crate reads them and never
//! writes them.

use crate::decode::decode_document;
use crate::error::Error;
use crate::value::{clip, integer_value, is_integer_token, Map, Value};

pub(crate) const TYPED_DOC_MARKER: &str = "!JDOGO/2 @doc";
pub(crate) const TYPED_V1_HEADER: &str = "!JDOGO/2 @mode TYPED";

type R<T> = Result<T, Error>;

/// `\{[^{}:"]*=`: a 1.x object literal ({key=value}) anywhere in s.
fn has_v1_object(s: &str) -> bool {
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c != b'{' {
            continue;
        }
        for &d in &b[i + 1..] {
            match d {
                b'=' => return true,
                b'{' | b'}' | b':' | b'"' => break,
                _ => {}
            }
        }
    }
    false
}

/// `^-?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?$`
fn is_v1_number(s: &str) -> bool {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let start = i;
    while i < n && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return false;
    }
    if i < n && b[i] == b'.' {
        let fs = i + 1;
        i = fs;
        while i < n && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == fs {
            return false;
        }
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

/// Whether the text carries a marker only the 1.x format writes: a '@' header with '|'-separated rows,
/// a {key=value} object, or the headers '@', '@empty[]' and '@nulls[n]'.
pub(crate) fn looks_v1(text: &str) -> bool {
    let s = text.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    if !s.starts_with('@') {
        return false;
    }
    let (first, rest) = s.split_once('\n').unwrap_or((s, ""));
    let first = first.strip_suffix('\r').unwrap_or(first);
    if first == "@" || first.starts_with("@empty[]") || first.starts_with("@nulls[") {
        return true;
    }
    rest.contains('|') || has_v1_object(rest)
}

pub(crate) struct LegacyReader {
    pub max_depth: usize,
    pub max_collection: usize,
    pub max_expansion: u64,
}

/// Splits on line endings ('\n' or '\r\n') and drops empty lines, as the 1.x readers do.
fn non_empty_lines(s: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split('\n').collect();
    let last = parts.len() - 1;
    for p in &mut parts[..last] {
        *p = p.strip_suffix('\r').unwrap_or(p); // only a '\r' before a '\n' is part of the line end
    }
    parts.retain(|l| !l.is_empty());
    parts
}

/// Splits on delim outside brackets and braces, keeping backslash escapes in the parts.
fn split_escaped(s: &str, delim: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let mut parts = Vec::new();
    let (mut start, mut bracket, mut brace) = (0usize, 0usize, 0usize);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            c if c == delim && bracket == 0 && brace == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(s.get(start..).unwrap_or(""));
    parts
}

impl LegacyReader {
    fn check_size(&self, n: usize) -> R<()> {
        if n > self.max_collection {
            return Err(Error::Limit(format!(
                "Collection size {n} exceeds the maximum of {}",
                self.max_collection
            )));
        }
        Ok(())
    }

    /// Reads JDogo 1.x compact text.
    pub fn decode_v1(&self, text: &str) -> R<Value> {
        let s = text.trim();
        if s.is_empty() || s == "null" || s == "~" {
            return Ok(Value::Null);
        }
        if s == "@empty[]" {
            return Ok(Value::Array(Vec::new()));
        }
        if s.starts_with("@nulls[") && s.ends_with(']') && s.len() >= "@nulls[]".len() {
            return self.nulls(&s["@nulls[".len()..s.len() - 1]);
        }
        if !s.starts_with('@') {
            return self.scalar_or_list(s);
        }
        let lines = non_empty_lines(s);
        let pipes = lines[1..].iter().any(|l| l.contains('|'));
        if !pipes {
            if let Ok(v) =
                decode_document(s, self.max_depth, self.max_collection, self.max_expansion)
            {
                return Ok(v);
            }
        }
        let names: Vec<&str> = split_escaped(&lines[0][1..], b',')
            .into_iter()
            .map(str::trim)
            .collect();
        self.rows(&names, &lines[1..])
    }

    fn nulls(&self, count: &str) -> R<Value> {
        let Ok(n) = count.trim().parse::<i64>() else {
            return Ok(Value::Array(Vec::new()));
        };
        let Ok(n) = usize::try_from(n) else {
            return Ok(Value::Array(Vec::new()));
        };
        self.check_size(n)?;
        Ok(Value::Array(vec![Value::Null; n]))
    }

    fn scalar_or_list(&self, s: &str) -> R<Value> {
        if s.len() >= 2 && s.starts_with('[') && s.ends_with(']') {
            let inner = s[1..s.len() - 1].trim();
            if inner.is_empty() {
                return Ok(Value::Array(Vec::new()));
            }
            let parts = split_escaped(inner, b',');
            self.check_size(parts.len())?;
            let out = parts
                .iter()
                .map(|p| self.unescape(p.trim(), 1))
                .collect::<R<Vec<_>>>()?;
            return Ok(Value::Array(out));
        }
        self.unescape(s, 1)
    }

    /// Reads '|'-separated rows under the given field names: one row is an object, several a list.
    fn rows(&self, names: &[&str], lines: &[&str]) -> R<Value> {
        self.check_size(lines.len())?;
        let mut out = Vec::with_capacity(lines.len());
        for line in lines {
            if *line == "null" {
                out.push(Value::Null);
                continue;
            }
            let cells = split_escaped(line, b'|');
            let mut item = Map::new();
            for (i, name) in names.iter().enumerate() {
                let cell = cells.get(i).copied().unwrap_or("~");
                let v = self.unescape(cell, 1)?;
                item.insert(*name, v);
            }
            out.push(Value::Object(item));
        }
        Ok(match out.len() {
            0 => Value::Array(Vec::new()),
            1 => out.pop().unwrap_or_default(),
            _ => Value::Array(out),
        })
    }

    /// Reads one 1.x cell.
    fn unescape(&self, tok: &str, depth: usize) -> R<Value> {
        if depth > self.max_depth {
            return Err(Error::Limit(format!(
                "Maximum recursion depth exceeded: {depth} > {}",
                self.max_depth
            )));
        }
        match tok {
            "" | "~" | "null" => return Ok(Value::Null),
            "\"\"" => return Ok(Value::String(String::new())),
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            _ => {}
        }
        if is_v1_number(tok) {
            if is_integer_token(tok) {
                return Ok(integer_value(tok));
            }
            return match tok.parse::<f64>() {
                Ok(f) if f.is_finite() => Ok(Value::Float(f)),
                _ => Err(Error::Syntax {
                    offset: 0,
                    msg: format!("number out of range: {}", clip(tok, 40)),
                }),
            };
        }
        if tok.len() >= 2 && tok.starts_with('[') && tok.ends_with(']') {
            let inner = tok[1..tok.len() - 1].trim();
            if inner.is_empty() {
                return Ok(Value::Array(Vec::new()));
            }
            let out = split_escaped(inner, b',')
                .iter()
                .map(|p| self.unescape(p.trim(), depth + 1))
                .collect::<R<Vec<_>>>()?;
            return Ok(Value::Array(out));
        }
        if tok.len() >= 2 && tok.starts_with('{') && tok.ends_with('}') {
            let inner = tok[1..tok.len() - 1].trim();
            let mut out = Map::new();
            if inner.is_empty() {
                return Ok(Value::Object(out));
            }
            for p in split_escaped(inner, b',') {
                match p.split_once('=') {
                    None => {
                        out.insert(p.trim(), Value::Null);
                    }
                    Some((k, val)) => {
                        let v = self.unescape(val.trim(), depth + 1)?;
                        out.insert(k.trim(), v);
                    }
                }
            }
            return Ok(Value::Object(out));
        }
        let mut out = String::with_capacity(tok.len());
        let mut chars = tok.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    // '\|', '\\', '\,' and any other escaped character stand for themselves
                    Some(other) => out.push(other),
                    None => out.push('\\'),
                }
                continue;
            }
            out.push(c);
        }
        Ok(Value::String(out))
    }

    /// Reads typed JDogo: '!JDOGO/2 @doc' and a document, as every SDK writes it, or the older
    /// '!JDOGO/2 @mode TYPED' layout.
    pub fn decode_typed(&self, text: &str) -> R<Value> {
        for marker in ["!JDOGO/2 @doc\n", "!JDOGO/2 @doc\r\n"] {
            if let Some(rest) = text.strip_prefix(marker) {
                return decode_document(
                    rest,
                    self.max_depth,
                    self.max_collection,
                    self.max_expansion,
                );
            }
        }
        let mut s = text.trim();
        if let Some(rest) = s.strip_prefix(TYPED_V1_HEADER) {
            s = rest.trim();
        }
        if s.is_empty() || s == "null" || s == "~" {
            return Ok(Value::Null);
        }
        if s.starts_with("@list empty") {
            return Ok(Value::Array(Vec::new()));
        }
        if s.starts_with("@list nulls") {
            let count = s.split_once("count=").map_or("", |(_, c)| c);
            return match count.split_whitespace().next() {
                Some(w) => self.nulls(w),
                None => Ok(Value::Array(Vec::new())),
            };
        }
        let lines = non_empty_lines(s);
        if lines[0].starts_with("@type ") {
            return self.scalar_or_list(lines[1..].join("\n").trim());
        }
        let Some(spec_line) = lines[0].strip_prefix("@fields ") else {
            return self.unescape(s, 1);
        };
        let names: Vec<&str> = split_escaped(spec_line.trim(), b',')
            .into_iter()
            .map(|spec| {
                let spec = spec.trim();
                spec.split_once(':').map_or(spec, |(n, _)| n).trim()
            })
            .collect();
        self.rows(&names, &lines[1..])
    }
}
