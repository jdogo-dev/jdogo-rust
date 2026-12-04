//! The value model: JSON-like values with ordered objects and exact integers.

use std::collections::HashMap;
use std::fmt;

use crate::error::Error;
use crate::number::es_number;

/// One JDogo / JSON value.
///
/// Integers and floats stay apart, as JSON text writes them: `88` reads as [`Value::Int`] and `88.0` as
/// [`Value::Float`]. Integers beyond 64 bits are kept exactly as their decimal digits in
/// [`Value::BigInt`]. Objects keep their keys in order ([`Map`]).
///
/// `==` compares JSON values: numbers by value (`5` equals `5.0`, as spec 2.1 rule 5.2 says), objects by
/// their keys in order and their values. NaN equals nothing.
#[derive(Clone, Debug, Default)]
pub enum Value {
    /// `null` (`~` in JDogo).
    #[default]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer that fits in 64 bits.
    Int(i64),
    /// An integer beyond 64 bits: its decimal digits, with a leading `-` when negative, no leading zeros.
    /// Every integer has one representation: one that fits in an `i64` is always [`Value::Int`].
    BigInt(String),
    /// Any other number.
    Float(f64),
    /// Text.
    String(String),
    /// A list.
    Array(Vec<Value>),
    /// An object, keys in order.
    Object(Map),
}

impl Value {
    /// Whether the value is `null`.
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The string, if the value is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// The boolean, if the value is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The integer, if the value is an integer that fits in 64 bits.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// The number as a float, if the value is a number (big integers are rounded).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(n) => Some(*n as f64),
            Value::BigInt(s) => s.parse().ok(),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// The list, if the value is one.
    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// The object, if the value is one.
    pub fn as_object(&self) -> Option<&Map> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The value under `key`, if this is an object that has it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object().and_then(|o| o.get(key))
    }

    /// Reads an integer written as decimal digits (`-?[0-9]+`, any size, leading zeros allowed): an
    /// [`Value::Int`] when it fits in 64 bits, otherwise an exact [`Value::BigInt`]. `None` for anything
    /// else.
    pub fn from_integer_digits(digits: &str) -> Option<Value> {
        if !is_integer_token(digits) {
            return None;
        }
        Some(integer_value(digits))
    }

    /// The value as compact JSON, object keys in order, big integers as bare digits. NaN and infinities
    /// are written as `null`, as `JSON.stringify` writes them.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_json(&mut out, self);
        out
    }
}

impl fmt::Display for Value {
    /// Writes the value as compact JSON ([`Value::to_json`]).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json())
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        equal_values(self, other)
    }
}

// ------------------------------------------------------------------ conversions

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

macro_rules! from_small_int {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Value {
                Value::Int(i64::from(n))
            }
        }
    )*};
}
from_small_int!(i8, i16, i32, i64, u8, u16, u32);

impl From<isize> for Value {
    fn from(n: isize) -> Value {
        Value::from(n as i64)
    }
}

impl From<u64> for Value {
    fn from(n: u64) -> Value {
        match i64::try_from(n) {
            Ok(x) => Value::Int(x),
            Err(_) => Value::BigInt(n.to_string()),
        }
    }
}

impl From<usize> for Value {
    fn from(n: usize) -> Value {
        Value::from(n as u64)
    }
}

impl From<i128> for Value {
    fn from(n: i128) -> Value {
        match i64::try_from(n) {
            Ok(x) => Value::Int(x),
            Err(_) => Value::BigInt(n.to_string()),
        }
    }
}

impl From<u128> for Value {
    fn from(n: u128) -> Value {
        match i64::try_from(n) {
            Ok(x) => Value::Int(x),
            Err(_) => Value::BigInt(n.to_string()),
        }
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Value {
        Value::Float(f)
    }
}

impl From<f32> for Value {
    /// The float32's own shortest digits, as JSON writers spell it (`0.1f32` is `0.1`, not
    /// `0.10000000149011612`).
    fn from(f: f32) -> Value {
        if !f.is_finite() {
            return Value::Float(f64::from(f));
        }
        Value::Float(f.to_string().parse().unwrap_or(f64::from(f)))
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::String(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::String(s)
    }
}

impl From<Map> for Value {
    fn from(m: Map) -> Value {
        Value::Object(m)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Value {
        Value::Array(v.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Value {
        v.map_or(Value::Null, Into::into)
    }
}

impl<T: Into<Value>> FromIterator<T> for Value {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Value {
        Value::Array(iter.into_iter().map(Into::into).collect())
    }
}

/// Builds a [`Value`] from JSON-like syntax: `jdogo!({"id": 1, "tags": ["a", null], "n": -2.5})`.
///
/// Keys are string literals; values are `null`, nested `[...]` / `{...}`, or any expression that
/// converts into a [`Value`] (`true`, `-1`, `name`, `format!("x{i}")`).
#[macro_export]
macro_rules! jdogo {
    (null) => { $crate::Value::Null };
    ([]) => { $crate::Value::Array(::std::vec::Vec::new()) };
    ([ $($tt:tt)+ ]) => {{
        let mut list = ::std::vec::Vec::new();
        $crate::__jdogo_array!(list; $($tt)+);
        $crate::Value::Array(list)
    }};
    ({}) => { $crate::Value::Object($crate::Map::new()) };
    ({ $($tt:tt)+ }) => {{
        let mut map = $crate::Map::new();
        $crate::__jdogo_object!(map; $($tt)+);
        $crate::Value::Object(map)
    }};
    ($other:expr) => { $crate::Value::from($other) };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __jdogo_array {
    ($v:ident;) => {};
    ($v:ident; null $(, $($rest:tt)*)?) => {
        $v.push($crate::Value::Null);
        $( $crate::__jdogo_array!($v; $($rest)*); )?
    };
    ($v:ident; [ $($x:tt)* ] $(, $($rest:tt)*)?) => {
        $v.push($crate::jdogo!([ $($x)* ]));
        $( $crate::__jdogo_array!($v; $($rest)*); )?
    };
    ($v:ident; { $($x:tt)* } $(, $($rest:tt)*)?) => {
        $v.push($crate::jdogo!({ $($x)* }));
        $( $crate::__jdogo_array!($v; $($rest)*); )?
    };
    ($v:ident; $x:expr $(, $($rest:tt)*)?) => {
        $v.push($crate::Value::from($x));
        $( $crate::__jdogo_array!($v; $($rest)*); )?
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __jdogo_object {
    ($m:ident;) => {};
    ($m:ident; $k:literal : null $(, $($rest:tt)*)?) => {
        $m.insert($k, $crate::Value::Null);
        $( $crate::__jdogo_object!($m; $($rest)*); )?
    };
    ($m:ident; $k:literal : [ $($x:tt)* ] $(, $($rest:tt)*)?) => {
        $m.insert($k, $crate::jdogo!([ $($x)* ]));
        $( $crate::__jdogo_object!($m; $($rest)*); )?
    };
    ($m:ident; $k:literal : { $($x:tt)* } $(, $($rest:tt)*)?) => {
        $m.insert($k, $crate::jdogo!({ $($x)* }));
        $( $crate::__jdogo_object!($m; $($rest)*); )?
    };
    ($m:ident; $k:literal : $x:expr $(, $($rest:tt)*)?) => {
        $m.insert($k, $crate::Value::from($x));
        $( $crate::__jdogo_object!($m; $($rest)*); )?
    };
}

// ------------------------------------------------------------------ Map

/// A JSON object that keeps its keys in insertion order. JDogo is lossless, so a decoded object comes
/// back with its keys in the order they were written.
#[derive(Clone, Debug, Default)]
pub struct Map {
    entries: Vec<(String, Value)>,
    index: Option<HashMap<String, usize>>,
}

/// Objects with more keys than this get a hash index; smaller ones are searched in order.
const INDEX_FROM: usize = 12;

impl Map {
    /// An empty object.
    pub fn new() -> Map {
        Map::default()
    }

    /// An empty object with room for `n` keys.
    pub fn with_capacity(n: usize) -> Map {
        Map {
            entries: Vec::with_capacity(n),
            index: None,
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(ix) => ix.get(key).copied(),
            None => self.entries.iter().position(|(k, _)| k == key),
        }
    }

    /// Stores `value` under `key`. A new key goes last; an existing key keeps its position. Returns the
    /// value it replaced.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) -> Option<Value> {
        let key = key.into();
        let value = value.into();
        if let Some(i) = self.position(&key) {
            return Some(std::mem::replace(&mut self.entries[i].1, value));
        }
        if let Some(ix) = &mut self.index {
            ix.insert(key.clone(), self.entries.len());
        } else if self.entries.len() >= INDEX_FROM {
            let mut ix: HashMap<String, usize> = self
                .entries
                .iter()
                .enumerate()
                .map(|(i, (k, _))| (k.clone(), i))
                .collect();
            ix.insert(key.clone(), self.entries.len());
            self.index = Some(ix);
        }
        self.entries.push((key, value));
        None
    }

    /// The value stored under `key`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.position(key).map(|i| &self.entries[i].1)
    }

    /// The value stored under `key`, to change it.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.position(key).map(move |i| &mut self.entries[i].1)
    }

    /// Whether `key` is present (its value may be null).
    pub fn contains_key(&self, key: &str) -> bool {
        self.position(key).is_some()
    }

    /// Removes `key`, keeping the order of the others, and returns its value.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let i = self.position(key)?;
        let (_, v) = self.entries.remove(i);
        if self.index.is_some() {
            self.index = None;
            if self.entries.len() > INDEX_FROM {
                self.index = Some(
                    self.entries
                        .iter()
                        .enumerate()
                        .map(|(i, (k, _))| (k.clone(), i))
                        .collect(),
                );
            }
        }
        Some(v)
    }

    /// The number of keys.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the object has no keys.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    /// The values, in key order.
    pub fn values(&self) -> impl Iterator<Item = &Value> + '_ {
        self.entries.iter().map(|(_, v)| v)
    }

    /// The key and value pairs, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> + '_ {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub(crate) fn entries(&self) -> &[(String, Value)] {
        &self.entries
    }
}

impl PartialEq for Map {
    fn eq(&self, other: &Map) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .zip(&other.entries)
                .all(|((ka, va), (kb, vb))| ka == kb && equal_values(va, vb))
    }
}

impl<K: Into<String>, V: Into<Value>> FromIterator<(K, V)> for Map {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Map {
        let mut m = Map::new();
        for (k, v) in iter {
            m.insert(k, v);
        }
        m
    }
}

impl IntoIterator for Map {
    type Item = (String, Value);
    type IntoIter = std::vec::IntoIter<(String, Value)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a str, &'a Value);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (String, Value)>,
        fn(&'a (String, Value)) -> (&'a str, &'a Value),
    >;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }
}

// ------------------------------------------------------------------ numbers

pub(crate) fn is_integer_token(s: &str) -> bool {
    let b = s.as_bytes();
    let i = usize::from(b.first() == Some(&b'-'));
    i < b.len() && b[i..].iter().all(u8::is_ascii_digit)
}

/// Reads `-?[0-9]+` (already checked) as an i64, or exactly as a big integer when it does not fit.
pub(crate) fn integer_value(tok: &str) -> Value {
    if let Ok(n) = tok.parse::<i64>() {
        return Value::Int(n);
    }
    let (neg, digits) = match tok.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, tok),
    };
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Value::Int(0);
    }
    let text = if neg {
        format!("-{digits}")
    } else {
        digits.to_string()
    };
    match text.parse::<i64>() {
        Ok(n) => Value::Int(n),
        Err(_) => Value::BigInt(text),
    }
}

/// Reads a JSON number: an integer of any size, or a float.
pub(crate) fn number_value(tok: &str) -> Result<Value, String> {
    if is_integer_token(tok) {
        return Ok(integer_value(tok));
    }
    match tok.parse::<f64>() {
        Ok(f) if f.is_finite() => Ok(Value::Float(f)),
        _ => Err(format!("number out of range: {}", clip(tok, 40))),
    }
}

/// The first `n` bytes of `s`, cut at a character boundary.
pub(crate) fn clip(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ------------------------------------------------------------------ equality

pub(crate) fn equal_values(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equal_values(p, q))
        }
        (Value::Object(x), Value::Object(y)) => x == y,
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        _ => numbers_equal(a, b),
    }
}

/// Whether two numbers have the same value, exactly; false when either is not a number or is NaN.
pub(crate) fn numbers_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Int(_), Value::BigInt(_)) | (Value::BigInt(_), Value::Int(_)) => false,
        (Value::Int(i), Value::Float(f)) | (Value::Float(f), Value::Int(i)) => {
            int_equals_float(*i, *f)
        }
        (Value::BigInt(s), Value::Float(f)) | (Value::Float(f), Value::BigInt(s)) => {
            f.is_finite() && f.fract() == 0.0 && format!("{f:.0}") == *s
        }
        _ => false,
    }
}

fn int_equals_float(i: i64, f: f64) -> bool {
    // -2^63 <= f < 2^63 holds every i64 and casts exactly when f is whole.
    f.fract() == 0.0 && (i64::MIN as f64..-(i64::MIN as f64)).contains(&f) && f as i64 == i
}

// ------------------------------------------------------------------ JSON bridge

/// How deeply [`from_json`] lets JSON nest.
pub(crate) const MAX_JSON_DEPTH: usize = 1000;

/// Reads JSON text into a [`Value`], keeping object keys in order and integers of any size exactly.
/// The text must be one JSON value (whitespace around it is allowed).
pub fn from_json(text: &str) -> Result<Value, Error> {
    let mut p = JsonParser {
        s: text.as_bytes(),
        text,
        p: 0,
    };
    let v = p.value()?;
    p.ws();
    if p.p != p.s.len() {
        return Err(p.err("unexpected data after the JSON value"));
    }
    Ok(v)
}

struct JsonParser<'a> {
    s: &'a [u8],
    text: &'a str,
    p: usize,
}

impl JsonParser<'_> {
    fn err(&self, msg: &str) -> Error {
        Error::Json(format!("{msg} at offset {}", self.p))
    }

    fn ws(&mut self) {
        while self.p < self.s.len() && matches!(self.s[self.p], b' ' | b'\t' | b'\n' | b'\r') {
            self.p += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.s.get(self.p) == Some(&c) {
            self.p += 1;
            true
        } else {
            false
        }
    }

    fn lit(&mut self, word: &str, v: Value) -> Result<Value, Error> {
        if self.s[self.p..].starts_with(word.as_bytes()) {
            self.p += word.len();
            Ok(v)
        } else {
            Err(self.err("invalid JSON literal"))
        }
    }

    /// An object key and its ':', with the whitespace around them.
    fn key(&mut self) -> Result<String, Error> {
        self.ws();
        if self.s.get(self.p) != Some(&b'"') {
            return Err(self.err("expected a string key"));
        }
        let k = self.string()?;
        self.ws();
        if !self.eat(b':') {
            return Err(self.err("expected ':'"));
        }
        Ok(k)
    }

    /// One JSON value. Iterative, with an explicit stack of open containers, so deep nesting can never
    /// overflow the thread's stack.
    fn value(&mut self) -> Result<Value, Error> {
        enum Open {
            List(Vec<Value>),
            Object(Map, String),
        }
        let mut stack: Vec<Open> = Vec::new();
        loop {
            self.ws();
            if stack.len() > MAX_JSON_DEPTH {
                return Err(self.err(&format!("JSON nested deeper than {MAX_JSON_DEPTH} levels")));
            }
            let mut v = match self.s.get(self.p) {
                None => return Err(self.err("unexpected end of JSON")),
                Some(b'n') => self.lit("null", Value::Null)?,
                Some(b't') => self.lit("true", Value::Bool(true))?,
                Some(b'f') => self.lit("false", Value::Bool(false))?,
                Some(b'"') => Value::String(self.string()?),
                Some(b'[') => {
                    self.p += 1;
                    self.ws();
                    if !self.eat(b']') {
                        stack.push(Open::List(Vec::new()));
                        continue;
                    }
                    Value::Array(Vec::new())
                }
                Some(b'{') => {
                    self.p += 1;
                    self.ws();
                    if !self.eat(b'}') {
                        let k = self.key()?;
                        stack.push(Open::Object(Map::new(), k));
                        continue;
                    }
                    Value::Object(Map::new())
                }
                Some(_) => self.number()?,
            };
            // v is complete: hand it to the open containers, closing those that end here.
            loop {
                match stack.last_mut() {
                    None => return Ok(v),
                    Some(Open::List(list)) => {
                        list.push(v);
                        self.ws();
                        if self.eat(b',') {
                            break;
                        }
                        if !self.eat(b']') {
                            return Err(self.err("expected ',' or ']'"));
                        }
                        let Some(Open::List(list)) = stack.pop() else {
                            unreachable!("the top is a list")
                        };
                        v = Value::Array(list);
                    }
                    Some(Open::Object(map, key)) => {
                        map.insert(std::mem::take(key), v);
                        self.ws();
                        if self.eat(b',') {
                            *key = self.key()?;
                            break;
                        }
                        if !self.eat(b'}') {
                            return Err(self.err("expected ',' or '}'"));
                        }
                        let Some(Open::Object(map, _)) = stack.pop() else {
                            unreachable!("the top is an object")
                        };
                        v = Value::Object(map);
                    }
                }
            }
        }
    }

    fn number(&mut self) -> Result<Value, Error> {
        let start = self.p;
        let s = self.s;
        let mut i = self.p;
        if s.get(i) == Some(&b'-') {
            i += 1;
        }
        match s.get(i) {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => {
                while i < s.len() && s[i].is_ascii_digit() {
                    i += 1;
                }
            }
            _ => return Err(self.err("invalid JSON value")),
        }
        if s.get(i) == Some(&b'.') {
            i += 1;
            let fs = i;
            while i < s.len() && s[i].is_ascii_digit() {
                i += 1;
            }
            if i == fs {
                return Err(self.err("invalid number"));
            }
        }
        if matches!(s.get(i), Some(b'e' | b'E')) {
            i += 1;
            if matches!(s.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            let es = i;
            while i < s.len() && s[i].is_ascii_digit() {
                i += 1;
            }
            if i == es {
                return Err(self.err("invalid number"));
            }
        }
        self.p = i;
        number_value(&self.text[start..i]).map_err(|m| self.err(&m))
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let h = self
            .s
            .get(self.p..self.p + 4)
            .ok_or_else(|| self.err("invalid unicode escape"))?;
        let mut n = 0u32;
        for &c in h {
            let d = (c as char)
                .to_digit(16)
                .ok_or_else(|| self.err("invalid unicode escape"))?;
            n = n * 16 + d;
        }
        self.p += 4;
        Ok(n)
    }

    fn string(&mut self) -> Result<String, Error> {
        self.p += 1;
        let mut out = String::new();
        loop {
            let start = self.p;
            while self.p < self.s.len() && !matches!(self.s[self.p], b'"' | b'\\' | 0..=0x1F) {
                self.p += 1;
            }
            out.push_str(&self.text[start..self.p]);
            match self.s.get(self.p) {
                Some(b'"') => {
                    self.p += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.p += 1;
                    let esc = *self
                        .s
                        .get(self.p)
                        .ok_or_else(|| self.err("unterminated string"))?;
                    self.p += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            out.push(self.surrogates(hi)?);
                        }
                        _ => return Err(self.err("invalid escape")),
                    }
                }
                Some(_) => return Err(self.err("control character in string")),
                None => return Err(self.err("unterminated string")),
            }
        }
    }

    /// Joins a surrogate pair; a lone surrogate becomes U+FFFD.
    fn surrogates(&mut self, hi: u32) -> Result<char, Error> {
        if (0xD800..0xDC00).contains(&hi) && self.s[self.p..].starts_with(b"\\u") {
            let save = self.p;
            self.p += 2;
            let lo = self.hex4()?;
            if (0xDC00..0xE000).contains(&lo) {
                let c = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                return Ok(char::from_u32(c).unwrap_or('\u{FFFD}'));
            }
            self.p = save;
        }
        Ok(char::from_u32(hi).unwrap_or('\u{FFFD}'))
    }
}

/// Writes a value as compact JSON (see [`Value::to_json`]).
pub fn to_json(v: &Value) -> String {
    v.to_json()
}

pub(crate) fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_json(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::BigInt(s) => out.push_str(s),
        Value::Float(f) => {
            if f.is_finite() {
                out.push_str(&es_number(*f));
            } else {
                out.push_str("null");
            }
        }
        Value::String(s) => write_json_string(out, s),
        Value::Array(a) => {
            out.push('[');
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(out, e);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, e)) in o.entries().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(out, k);
                out.push(':');
                write_json(out, e);
            }
            out.push('}');
        }
    }
}

/// The nesting depth limit check the encoders apply, so they never write text a reader would reject.
pub(crate) fn check_depth(v: &Value, depth: usize, limit: usize) -> Result<(), Error> {
    match v {
        Value::Array(a) => {
            if depth >= limit {
                return Err(depth_error(depth, limit));
            }
            a.iter().try_for_each(|e| check_depth(e, depth + 1, limit))
        }
        Value::Object(o) => {
            if depth >= limit {
                return Err(depth_error(depth, limit));
            }
            o.values()
                .try_for_each(|e| check_depth(e, depth + 1, limit))
        }
        _ => Ok(()),
    }
}

fn depth_error(depth: usize, limit: usize) -> Error {
    Error::Limit(format!(
        "Maximum recursion depth exceeded: {} > {}",
        depth + 1,
        limit
    ))
}
