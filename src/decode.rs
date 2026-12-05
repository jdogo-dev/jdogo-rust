//! The document decoder (spec 2.3): inline values, tables, '@=' / '@{}' / '@[]' documents and '@:'
//! record lines. Invalid text returns an error, never a panic, and the decoder never invents a null.

use crate::encode::{Field, Kind};
use crate::error::Error;
use crate::readable::is_number_token;
use crate::text::looks_numeric;
use crate::timecol::{format_timestamp, UNIT_MILLIS, UNIT_SECONDS};
use crate::value::{clip, integer_value, is_integer_token, Map, Value};

type R<T> = Result<T, Error>;

pub(crate) struct Cursor<'a> {
    s: &'a [u8],
    text: &'a str,
    p: usize,
    depth: usize,
    max_depth: usize,
    max_collection: usize,
    max_expansion: u64,
    expansion: u64,
}

/// The length of text[start..end] without the spaces and tabs at its end (rule 8.1: text as written).
fn written_size(s: &[u8], start: usize, mut end: usize) -> usize {
    while end > start && (s[end - 1] == b' ' || s[end - 1] == b'\t') {
        end -= 1;
    }
    end - start
}

fn trim_space_tab(s: &str) -> &str {
    s.trim_end_matches([' ', '\t'])
}

fn ends_value(ch: u8, in_wrap: bool) -> bool {
    match ch {
        b',' | b'\n' | b'\r' | b']' | b'}' | b';' => true,
        b')' => in_wrap,
        _ => false,
    }
}

/// An inline value, or nothing where a cell or element is empty.
type Maybe = Option<Value>;

impl<'a> Cursor<'a> {
    fn eof(&self) -> bool {
        self.p >= self.s.len()
    }

    fn peek(&self) -> u8 {
        self.s[self.p]
    }

    fn at(&self, ch: u8) -> bool {
        self.s.get(self.p) == Some(&ch)
    }

    fn fail<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(Error::Syntax {
            offset: self.p,
            msg: msg.into(),
        })
    }

    fn expect(&mut self, ch: u8) -> R<()> {
        if ch == b'\n' && self.s[self.p..].starts_with(b"\r\n") {
            self.p += 1; // Windows line endings, as Java accepts them
        }
        if !self.at(ch) {
            return self.fail(format!("expected '{}'", ch as char));
        }
        self.p += 1;
        Ok(())
    }

    fn enter(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(Error::Limit(format!(
                "Maximum deserialization depth exceeded: {} > {}",
                self.depth, self.max_depth
            )));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    /// Counts a copied value (spec 2.3.2 rule 8.1) and fails past the expansion limit (rule 8.2).
    fn copy(&mut self, size: usize) -> R<()> {
        self.expansion += size as u64;
        if self.expansion > self.max_expansion {
            return Err(Error::Limit(format!(
                "Maximum expansion exceeded: more than {} characters copied by constants, dictionaries, prefixes, suffixes and '^' cells",
                self.max_expansion
            )));
        }
        Ok(())
    }

    fn check_size(&self, n: usize) -> R<()> {
        if n >= self.max_collection {
            return Err(Error::Limit("Maximum collection size exceeded".to_string()));
        }
        Ok(())
    }

    /// Skips spaces and tabs, and line breaks too when newlines (inside brackets), as JSON does.
    fn skip_ws(&mut self, newlines: bool) {
        while let Some(&ch) = self.s.get(self.p) {
            if ch == b' ' || ch == b'\t' || (newlines && (ch == b'\n' || ch == b'\r')) {
                self.p += 1;
            } else {
                return;
            }
        }
    }

    // -------------------------------------------------------------- tokens

    fn parse_quoted(&mut self) -> R<String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let start = self.p;
            while self.p < self.s.len() && !matches!(self.s[self.p], b'"' | b'\\') {
                self.p += 1;
            }
            out.push_str(&self.text[start..self.p]); // raw control characters are allowed, as in Java
            if self.eof() {
                return self.fail("unterminated quoted string");
            }
            let ch = self.peek();
            self.p += 1;
            if ch == b'"' {
                return Ok(out);
            }
            if self.eof() {
                return self.fail("unterminated string escape");
            }
            let esc = self.peek();
            self.p += 1;
            match esc {
                b'"' | b'\\' | b'/' => out.push(esc as char),
                b'b' => out.push('\u{8}'),
                b'f' => out.push('\u{c}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let c = self.unicode_escape()?;
                    out.push(c);
                }
                _ => {
                    // only JSON escapes, as Java and Python
                    let c = self.text[self.p - 1..].chars().next().unwrap_or('?');
                    return self.fail(format!("invalid escape \\{c}"));
                }
            }
        }
    }

    /// Reads the 4 hex digits after '\u', joining a surrogate pair. A lone surrogate, which a Rust
    /// string cannot hold, becomes U+FFFD.
    fn unicode_escape(&mut self) -> R<char> {
        let r = self.hex4()?;
        if (0xD800..0xDC00).contains(&r) && self.s[self.p..].starts_with(b"\\u") {
            let save = self.p;
            self.p += 2;
            let lo = self.hex4()?;
            if (0xDC00..=0xDFFF).contains(&lo) {
                let c = 0x10000 + ((r - 0xD800) << 10) + (lo - 0xDC00);
                return Ok(char::from_u32(c).unwrap_or('\u{FFFD}'));
            }
            self.p = save;
        }
        Ok(char::from_u32(r).unwrap_or('\u{FFFD}'))
    }

    fn hex4(&mut self) -> R<u32> {
        let Some(h) = self.s.get(self.p..self.p + 4) else {
            return self.fail("invalid unicode escape");
        };
        let mut n = 0;
        for &c in h {
            match (c as char).to_digit(16) {
                Some(d) => n = n * 16 + d,
                None => return self.fail("invalid unicode escape"),
            }
        }
        self.p += 4;
        Ok(n)
    }

    /// Reads up to a structural character (a dictionary index or difference cell).
    fn parse_token(&mut self, in_wrap: bool) -> &'a str {
        let start = self.p;
        while self.p < self.s.len() {
            match self.s[self.p] {
                b',' | b'\n' | b'\r' | b'[' | b']' | b'{' | b'}' | b':' | b';' => break,
                b'(' | b')' if in_wrap => break,
                _ => self.p += 1,
            }
        }
        trim_space_tab(&self.text[start..self.p])
    }

    /// Reads a bare value: it runs to the next ',', ']', '}', ';' or line end (and ')' inside a wrap),
    /// as in Java; ':' and brackets inside it are text (timestamps, URLs).
    fn parse_value_token(&mut self, in_wrap: bool) -> &'a str {
        let start = self.p;
        while self.p < self.s.len() && !ends_value(self.s[self.p], in_wrap) {
            self.p += 1;
        }
        trim_space_tab(&self.text[start..self.p])
    }

    // -------------------------------------------------------------- inline values

    /// Reads one value with the whitespace around it skipped (line breaks too when newlines).
    fn parse_value(&mut self, in_wrap: bool, newlines: bool) -> R<Maybe> {
        self.skip_ws(newlines);
        let v = self.parse_value_raw(in_wrap)?;
        if v.is_some() {
            self.skip_ws(newlines);
        }
        Ok(v)
    }

    fn parse_value_raw(&mut self, in_wrap: bool) -> R<Maybe> {
        if self.eof() || ends_value(self.peek(), in_wrap) {
            return Ok(None);
        }
        match self.peek() {
            b'"' => Ok(Some(Value::String(self.parse_quoted()?))),
            b'[' => Ok(Some(self.parse_list(in_wrap)?)),
            b'{' => Ok(Some(self.parse_object(in_wrap)?)),
            _ => {
                let tok = self.parse_value_token(in_wrap);
                self.scalar(tok).map(Some)
            }
        }
    }

    fn parse_list(&mut self, in_wrap: bool) -> R<Value> {
        self.enter()?;
        self.p += 1;
        let mut list = Vec::new();
        self.skip_ws(true);
        while !self.eof() && self.peek() != b']' {
            self.check_size(list.len())?;
            let Some(v) = self.parse_value_raw(in_wrap)? else {
                return self.fail("empty array element"); // as Java: never invent a null
            };
            list.push(v);
            self.skip_ws(true);
            if self.at(b';') || self.at(b',') {
                self.p += 1;
                self.skip_ws(true);
                if self.at(b']') {
                    return self.fail("empty array element"); // a trailing comma, as Java rejects it
                }
                continue;
            }
            break;
        }
        self.expect(b']')?;
        self.leave();
        Ok(Value::Array(list))
    }

    fn parse_object(&mut self, in_wrap: bool) -> R<Value> {
        self.enter()?;
        self.p += 1;
        let mut obj = Map::new();
        self.skip_ws(true);
        while !self.eof() && self.peek() != b'}' {
            let key = if self.peek() == b'"' {
                let k = self.parse_quoted()?;
                self.skip_ws(true);
                k
            } else {
                let start = self.p; // as Java: an unquoted key runs to the ':'
                while !self.eof() && self.peek() != b':' {
                    self.p += 1;
                }
                self.text[start..self.p]
                    .trim_end_matches([' ', '\t', '\r', '\n'])
                    .to_string()
            };
            self.expect(b':')?;
            self.skip_ws(true);
            let Some(v) = self.parse_value_raw(in_wrap)? else {
                return self.fail("empty object value"); // as Java: never invent a null
            };
            obj.insert(key, v);
            self.skip_ws(true);
            if self.at(b',') {
                self.p += 1;
                self.skip_ws(true);
                if self.at(b'}') {
                    return self.fail("trailing comma in object");
                }
                continue;
            }
            break;
        }
        self.expect(b'}')?;
        self.leave();
        Ok(Value::Object(obj))
    }

    /// Reads a bare token: '~' and 'null' are null, 'true' and 'false' booleans, a number (spec 2.1
    /// rule 5) an integer or float, and anything else text.
    fn scalar(&self, tok: &str) -> R<Value> {
        match tok {
            "~" | "null" => Ok(Value::Null),
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ if looks_numeric(tok) => self.number(tok),
            _ => Ok(Value::String(tok.to_string())),
        }
    }

    fn number(&self, tok: &str) -> R<Value> {
        if is_integer_token(tok) {
            return Ok(integer_value(tok));
        }
        match tok.parse::<f64>() {
            // too large for a 64-bit float: an error, not Infinity (spec 2.1 rule 5.5)
            Ok(f) if f.is_infinite() => {
                self.fail(format!("number out of range: {}", clip(tok, 40)))
            }
            Ok(f) => Ok(Value::Float(f)),
            Err(_) => self.fail(format!("invalid number: {}", clip(tok, 40))),
        }
    }

    // -------------------------------------------------------------- the header

    fn parse_specs(&mut self) -> R<Vec<Field>> {
        self.enter()?;
        let mut fields = Vec::new();
        loop {
            fields.push(self.parse_spec()?);
            if !self.at(b',') {
                break;
            }
            self.p += 1;
        }
        self.leave();
        Ok(fields)
    }

    fn parse_spec(&mut self) -> R<Field> {
        self.skip_ws(false);
        let name = if self.at(b'"') {
            let n = self.parse_quoted()?;
            self.skip_ws(false);
            n
        } else {
            let start = self.p;
            while !self.eof() && !b"{[?=@+^$,}\n\r".contains(&self.peek()) {
                self.p += 1;
            }
            let n = trim_space_tab(&self.text[start..self.p]);
            if n.is_empty() {
                return self.fail("expected a field name"); // an empty name is written as ""
            }
            n.to_string()
        };
        let mut f = Field::new(&name);
        if self.eof() {
            return Ok(f);
        }
        match self.peek() {
            b'{' => {
                self.p += 1;
                f.kind = Kind::Obj;
                f.sub = self.parse_specs()?;
                self.expect(b'}')?;
            }
            b'?' => {
                self.p += 1;
                self.expect(b'{')?;
                f.kind = Kind::Obj;
                f.wrapped = true;
                f.sub = self.parse_specs()?;
                self.expect(b'}')?;
            }
            b'[' => {
                self.p += 1;
                self.expect(b']')?;
                if self.at(b'?') {
                    self.p += 1;
                    f.wrapped = true;
                }
                self.expect(b'{')?;
                f.kind = Kind::Arr;
                f.sub = self.parse_specs()?;
                self.expect(b'}')?;
            }
            b'=' => {
                self.p += 1;
                self.skip_ws(false);
                let start = self.p;
                let Some(v) = self.parse_value_raw(false)? else {
                    return self.fail("empty constant");
                };
                f.const_size = written_size(self.s, start, self.p);
                self.skip_ws(false);
                f.kind = Kind::Const;
                f.const_val = v;
            }
            b'@' => {
                self.p += 1;
                f.kind = Kind::Dict;
                loop {
                    // Read like Java's readRaw: up to , ] } ; or the line end; ':' and brackets are text.
                    let start = self.p;
                    if self.at(b'"') {
                        let q = self.parse_quoted()?;
                        f.dict.push(q);
                    } else {
                        let t = self.parse_value_token(false);
                        f.dict.push(t.to_string());
                    }
                    f.dict_sizes.push(written_size(self.s, start, self.p));
                    if !self.at(b';') {
                        break;
                    }
                    self.p += 1;
                }
            }
            b'^' | b'$' | b'+' => self.parse_modifiers(&mut f)?,
            _ => {}
        }
        Ok(f)
    }

    /// Reads ^prefix, $suffix and + (differences) in any order, or '+t' / '+t3' alone.
    fn parse_modifiers(&mut self, f: &mut Field) -> R<()> {
        while !self.eof() && b"^$+".contains(&self.peek()) {
            let m = self.peek();
            self.p += 1;
            if m == b'+' {
                if self.at(b't') {
                    if f.kind == Kind::Affix {
                        return self.fail("'+t' cannot follow a prefix or suffix");
                    }
                    self.p += 1;
                    f.time_unit = UNIT_SECONDS;
                    if self.at(b'3') {
                        self.p += 1;
                        f.time_unit = UNIT_MILLIS;
                    }
                    f.kind = Kind::Time;
                    f.delta = true;
                    if !self.eof() && b"^$+".contains(&self.peek()) {
                        return self.fail("'+t' takes no other modifier");
                    }
                    return Ok(());
                }
                if f.kind != Kind::Affix {
                    f.kind = Kind::Delta;
                }
                f.delta = true;
                continue;
            }
            f.kind = Kind::Affix;
            let start = self.p;
            let val = if self.at(b'"') {
                self.parse_quoted()?
            } else {
                let stop: &[u8] = if m == b'^' {
                    b"+,}\n\r;$"
                } else {
                    b"+,}\n\r;^"
                };
                let start = self.p;
                while !self.eof() && !stop.contains(&self.peek()) {
                    self.p += 1;
                }
                trim_space_tab(&self.text[start..self.p]).to_string()
            };
            f.affix_size += written_size(self.s, start, self.p);
            if m == b'^' {
                f.prefix = val;
            } else {
                f.suffix = val;
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------- rows

    fn at_cell_end(&self) -> bool {
        self.eof() || matches!(self.peek(), b',' | b'\n' | b'\r')
    }

    /// Reads one row's cells into target; started says whether a cell came before on this line.
    fn parse_fields(
        &mut self,
        fields: &mut [Field],
        target: &mut Map,
        started: &mut bool,
        in_wrap: bool,
    ) -> R<()> {
        for f in fields.iter_mut() {
            if f.kind == Kind::Const {
                self.copy(f.const_size)?;
                target.insert(f.name.clone(), f.const_val.clone()); // each row gets its own copy
                continue;
            }
            if f.kind == Kind::Obj && !f.wrapped {
                // An unwrapped object writes no separator of its own: its fields are cells of this row.
                let mut sub = Map::new();
                self.parse_fields(&mut f.sub, &mut sub, started, in_wrap)?;
                target.insert(f.name.clone(), Value::Object(sub));
                continue;
            }
            if *started {
                self.skip_ws(false);
                self.expect(b',')?; // every cell after the first needs its ',', so a cut-off row is an error
            }
            *started = true;
            self.skip_ws(false);
            match f.kind {
                Kind::Obj => {
                    if self.at_cell_end() {
                    } else if self.peek() == b'~' {
                        self.p += 1;
                        target.insert(f.name.clone(), Value::Null);
                    } else if self.peek() == b'(' {
                        self.p += 1;
                        let mut sub = Map::new();
                        self.parse_fields(&mut f.sub, &mut sub, &mut false, true)?;
                        self.expect(b')')?;
                        target.insert(f.name.clone(), Value::Object(sub));
                    }
                }
                Kind::Arr => {
                    if self.at_cell_end() {
                    } else if self.peek() == b'~' {
                        self.p += 1;
                        target.insert(f.name.clone(), Value::Null);
                    } else if self.peek() == b'[' {
                        self.p += 1;
                        let items = self.parse_items(f, in_wrap)?;
                        target.insert(f.name.clone(), items);
                    }
                }
                _ => {
                    // An empty cell (field absent) ends at ',' or the line, or at ';' / ']' inside a
                    // list item and ')' inside a wrap.
                    if self.at_cell_end()
                        || self.peek() == b';'
                        || self.peek() == b']'
                        || (in_wrap && self.peek() == b')')
                    {
                        continue;
                    }
                    if let Some(v) = self.parse_leaf(f, in_wrap)? {
                        target.insert(f.name.clone(), v);
                    }
                }
            }
        }
        self.skip_ws(false);
        Ok(())
    }

    /// Reads a list-of-objects cell after its '[': '[]' is empty; otherwise one item per ';'. A wrapped
    /// item is '(...)' or '~'; an unwrapped item may be empty.
    fn parse_items(&mut self, f: &mut Field, in_wrap: bool) -> R<Value> {
        let mut list = Vec::new();
        if self.at(b']') {
            self.p += 1;
            return Ok(Value::Array(list));
        }
        loop {
            self.check_size(list.len())?;
            if f.wrapped && self.at(b'~') {
                self.p += 1;
                list.push(Value::Null);
            } else if f.wrapped {
                self.expect(b'(')?;
                let mut sub = Map::new();
                self.parse_fields(&mut f.sub, &mut sub, &mut false, true)?;
                self.expect(b')')?;
                list.push(Value::Object(sub));
            } else {
                let mut sub = Map::new();
                self.parse_fields(&mut f.sub, &mut sub, &mut false, in_wrap)?;
                list.push(Value::Object(sub));
            }
            if self.at(b';') {
                self.p += 1;
                continue;
            }
            self.expect(b']')?;
            return Ok(Value::Array(list));
        }
    }

    fn parse_leaf(&mut self, f: &mut Field, in_wrap: bool) -> R<Maybe> {
        match f.kind {
            Kind::Dict => {
                let tok = self.parse_token(in_wrap);
                let idx = if tok.bytes().all(|c| c.is_ascii_digit()) {
                    tok.parse::<usize>().ok()
                } else {
                    None
                };
                match idx.and_then(|i| f.dict.get(i).map(|s| (s, f.dict_sizes[i]))) {
                    Some((s, size)) => {
                        let s = s.clone();
                        self.copy(size)?;
                        return Ok(Some(Value::String(s)));
                    }
                    // an error, not a value, as in Java
                    None => return self.fail(format!("dictionary index out of range: {tok:?}")),
                }
            }
            Kind::Affix => {
                if self.at(b'~') {
                    self.p += 1;
                    return Ok(Some(Value::Null));
                }
                self.copy(f.affix_size)?;
                let mid = if f.delta {
                    self.running_value(f, in_wrap)?.to_string()
                } else if self.at(b'"') {
                    self.parse_quoted()?
                } else {
                    self.parse_value_token(in_wrap).to_string()
                };
                return Ok(Some(Value::String(format!(
                    "{}{mid}{}",
                    f.prefix, f.suffix
                ))));
            }
            Kind::Delta => return Ok(Some(Value::Int(self.running_value(f, in_wrap)?))),
            Kind::Time => {
                let cur = self.delta_sum(f, in_wrap)?;
                let Some(text) = format_timestamp(f.time_unit, cur) else {
                    return self.fail("timestamp out of range");
                };
                f.prev = cur;
                f.has_prev = true;
                return Ok(Some(Value::String(text)));
            }
            _ => {}
        }
        if !in_wrap && self.peek() == b'^' {
            let mut q = self.p + 1;
            while q < self.s.len() && (self.s[q] == b' ' || self.s[q] == b'\t') {
                q += 1;
            }
            if q >= self.s.len() || b",]};\n\r".contains(&self.s[q]) {
                self.p += 1;
                self.copy(f.prev_size)?;
                return Ok(Some(f.prev_val.clone().unwrap_or(Value::Null)));
            }
        }
        let start = self.p;
        let v = self.parse_value_raw(in_wrap)?; // parse_fields has skipped the spaces before the cell
        if let Some(v) = &v {
            f.prev_val = Some(v.clone());
            f.prev_size = written_size(self.s, start, self.p);
            self.skip_ws(false);
        }
        Ok(v)
    }

    /// Reads a difference cell and returns the new running value.
    fn running_value(&mut self, f: &mut Field, in_wrap: bool) -> R<i64> {
        let cur = self.delta_sum(f, in_wrap)?;
        f.prev = cur;
        f.has_prev = true;
        Ok(cur)
    }

    /// Reads a difference ('-'? and ASCII digits, as Java reads it) and adds it to the running value;
    /// outside 64 bits is an error.
    fn delta_sum(&mut self, f: &Field, in_wrap: bool) -> R<i64> {
        let tok = self.parse_token(in_wrap);
        let digits = tok.strip_prefix('-').unwrap_or(tok);
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return self.fail(format!("expected integer, got {tok:?}"));
        }
        let Ok(diff) = tok.parse::<i64>() else {
            return self.fail("integer out of range");
        };
        if !f.has_prev {
            return Ok(diff);
        }
        match f.prev.checked_add(diff) {
            Some(cur) => Ok(cur),
            None => self.fail("integer out of range"),
        }
    }

    // -------------------------------------------------------------- record lines ('@:')

    fn read_hybrid_scalar(&mut self, dense_cell: bool) -> R<Value> {
        if self.eof() {
            return self.fail("missing value");
        }
        let ch = self.peek();
        if ch == b'"' {
            return Ok(Value::String(self.parse_quoted()?));
        }
        if !dense_cell && (ch == b'{' || ch == b'[') {
            // Ends at the bracket: the space after it separates the next field (spec 2.3 rule 7.1). A '{'
            // or '[' always yields a value.
            return Ok(self.parse_value_raw(false)?.unwrap_or(Value::Null));
        }
        let start = self.p;
        while !self.eof() {
            let x = self.peek();
            if x == b' ' || x == b'\n' || (dense_cell && x == b',') {
                break;
            }
            self.p += 1;
        }
        let tok = &self.text[start..self.p];
        match tok {
            "" => self.fail("empty value"),
            "~" => Ok(Value::Null),
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ if is_number_token(tok) => self.number(tok),
            _ => Ok(Value::String(tok.to_string())),
        }
    }

    fn decode_hybrid(&mut self) -> R<Value> {
        self.p = 2;
        let mut dense: Vec<&str> = Vec::new();
        while !self.eof() && self.peek() != b'\n' {
            let start = self.p;
            while !self.eof() && self.peek() != b',' && self.peek() != b'\n' {
                self.p += 1;
            }
            dense.push(&self.text[start..self.p]);
            if self.at(b',') {
                self.p += 1;
            }
        }
        let mut rows = Vec::new();
        while !self.eof() {
            self.expect(b'\n')?;
            self.check_size(rows.len())?;
            let mut row = Map::new();
            for (i, name) in dense.iter().enumerate() {
                if i > 0 {
                    self.expect(b',')?;
                }
                let v = self.read_hybrid_scalar(true)?;
                row.insert(*name, v);
            }
            let mut first = dense.is_empty();
            while !self.eof() && self.peek() != b'\n' {
                if !first {
                    self.expect(b' ')?;
                }
                first = false;
                let start = self.p;
                while !self.eof() && !matches!(self.peek(), b'=' | b' ' | b'\n') {
                    self.p += 1;
                }
                let key = &self.text[start..self.p];
                if key.is_empty() {
                    return self.fail("empty field name");
                }
                self.expect(b'=')?;
                let v = self.read_hybrid_scalar(false)?;
                row.insert(key, v);
            }
            rows.push(Value::Object(row));
        }
        Ok(Value::Array(rows))
    }

    fn decode_matrix(&mut self) -> R<Value> {
        self.p = 3;
        let mut rows = Vec::new();
        while !self.eof() {
            self.expect(b'\n')?;
            self.check_size(rows.len())?;
            let mut row = Vec::new();
            loop {
                let Some(v) = self.parse_value(false, false)? else {
                    return self.fail("empty matrix cell");
                };
                row.push(v);
                if !self.at(b',') {
                    break;
                }
                self.p += 1;
            }
            rows.push(Value::Array(row));
        }
        Ok(Value::Array(rows))
    }

    fn document(&mut self) -> R<Value> {
        let s = self.text;
        if !starts_with_header(s) {
            let Some(v) = self.parse_value(false, true)? else {
                return self.fail("empty value");
            };
            if !self.eof() {
                return self.fail("unexpected trailing data");
            }
            return Ok(v);
        }
        self.p = 1;
        let rest = &s[1..];
        if rest.starts_with(':') {
            return self.decode_hybrid();
        }
        if rest.starts_with("[]") {
            return self.decode_matrix();
        }
        if rest.starts_with('=') {
            self.p = 2;
            let mut fields = self.parse_specs()?;
            if self.eof() {
                return self.fail("a single-object document ('@=') needs its row");
                // '{}' is written inline
            }
            self.expect(b'\n')?;
            let mut obj = Map::new();
            self.parse_fields(&mut fields, &mut obj, &mut false, false)?;
            if !self.eof() {
                return self.fail("unexpected trailing data"); // nothing may follow the one row
            }
            return Ok(Value::Object(obj));
        }
        if rest.starts_with("{}") {
            self.p = 3;
            let mut fields = self.parse_specs()?;
            let mut out = Map::new();
            while !self.eof() {
                self.expect(b'\n')?;
                self.check_size(out.len())?;
                self.skip_ws(false);
                let key = if self.at(b'"') {
                    self.parse_quoted()?
                } else {
                    self.parse_value_token(false).to_string() // like Java readRaw: ':' is text
                };
                let mut row = Map::new();
                self.parse_fields(&mut fields, &mut row, &mut true, false)?;
                out.insert(key, Value::Object(row));
            }
            return Ok(Value::Object(out));
        }
        let mut fields = self.parse_specs()?;
        let mut rows = Vec::new();
        while !self.eof() {
            self.expect(b'\n')?;
            self.check_size(rows.len())?;
            let mut row = Map::new();
            self.parse_fields(&mut fields, &mut row, &mut false, false)?;
            rows.push(Value::Object(row));
        }
        Ok(Value::Array(rows))
    }
}

/// Whether the first character that is not whitespace is '@'.
fn starts_with_header(s: &str) -> bool {
    s.bytes()
        .find(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r'))
        == Some(b'@')
}

pub(crate) fn decode_document(
    text: &str,
    max_depth: usize,
    max_collection: usize,
    max_expansion: u64,
) -> R<Value> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text); // a byte-order mark is not part of the document
    let s = text.trim_end_matches(['\r', '\n']);
    if s.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        return Ok(Value::Null); // empty or whitespace-only text reads as null
    }
    let mut c = Cursor {
        s: s.as_bytes(),
        text: s,
        p: 0,
        depth: 0,
        max_depth,
        max_collection,
        max_expansion,
        expansion: 0,
    };
    c.document()
}
