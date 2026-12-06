//! The compact encoder: the lossless document format, byte for byte the same as the Java, Python,
//! TypeScript, Go, Dart and Swift SDKs write it (spec 2.3).

use std::collections::{HashMap, HashSet};

use crate::number::{compact_float, java_double, whole_under_1e15};
use crate::text::{
    len16, middle, needs_quote_raw, needs_quote_value, push_key, push_quoted, push_raw_string,
    push_string, snap_prefix, snap_suffix, strip_affix, token_estimate, write_affix,
};
use crate::timecol::{parse_timestamp, time_column, UNIT_MILLIS};
use crate::value::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Any,
    /// nested object: name{...} or name?{...} (wrapped)
    Obj,
    /// list of objects: name[]{...} or name[]?{...} (wrapped)
    Arr,
    /// name=value: the same value in every row
    Const,
    /// name@a;b;c: rows hold indexes
    Dict,
    /// name^prefix$suffix, with '+' when the middle is an integer difference
    Affix,
    /// name+: integer differences
    Delta,
    /// name+t / name+t3: timestamp differences (spec 2.2)
    Time,
}

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub name: String,
    pub kind: Kind,
    pub sub: Vec<Field>,
    pub wrapped: bool,
    pub const_val: Value,
    pub dict: Vec<String>,
    pub dict_index: HashMap<String, usize>,
    pub prefix: String,
    pub suffix: String,
    pub delta: bool,
    pub time_unit: u8,
    /// Readable encoder: write whole floats in this column as integers.
    pub trim_integral: bool,
    // Running state while a table is written or read.
    pub prev: i64,
    pub has_prev: bool,
    pub prev_val: Option<Value>,
    // Copy sizes (spec 2.3.2 rule 8.1): the text as written of the constant, each dictionary entry, the
    // prefix plus suffix, and the cell that a '^' repeats.
    pub const_size: usize,
    pub dict_sizes: Vec<usize>,
    pub affix_size: usize,
    pub prev_size: usize,
}

impl Field {
    pub fn new(name: &str) -> Field {
        Field {
            name: name.to_string(),
            kind: Kind::Any,
            sub: Vec::new(),
            wrapped: false,
            const_val: Value::Null,
            dict: Vec::new(),
            dict_index: HashMap::new(),
            prefix: String::new(),
            suffix: String::new(),
            delta: false,
            time_unit: 0,
            trim_integral: false,
            prev: 0,
            has_prev: false,
            prev_val: None,
            const_size: 0,
            dict_sizes: Vec::new(),
            affix_size: 0,
            prev_size: 0,
        }
    }

    fn reset(&mut self) {
        self.prev = 0;
        self.has_prev = false;
        self.prev_val = None;
        self.sub.iter_mut().for_each(Field::reset);
    }

    /// The difference from the previous running value (the value itself on the first row).
    fn next_diff(&mut self, cur: i64) -> i64 {
        let diff = if self.has_prev {
            cur.wrapping_sub(self.prev)
        } else {
            cur
        };
        self.prev = cur;
        self.has_prev = true;
        diff
    }
}

#[derive(Default)]
pub(crate) struct EncodeOpts {
    pub nest: bool,
    pub time_deltas: bool,
    pub saw_nested: bool,
}

// ------------------------------------------------------------------ inline values

pub(crate) fn write_inline(v: &Value, in_wrap: bool, top: bool) -> String {
    let mut out = String::new();
    push_inline(&mut out, v, in_wrap, top);
    out
}

pub(crate) fn push_inline(out: &mut String, v: &Value, in_wrap: bool, top: bool) {
    match v {
        Value::Null => out.push('~'),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::BigInt(s) => out.push_str(s),
        Value::Float(f) => out.push_str(&compact_float(*f)),
        Value::String(s) => push_string(out, s, in_wrap, top),
        Value::Array(a) => {
            out.push('[');
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_inline(out, e, in_wrap, false);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, e)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_key(out, k);
                out.push(':');
                push_inline(out, e, in_wrap, false);
            }
            out.push('}');
        }
    }
}

// ------------------------------------------------------------------ equality as the Java codec sees it

/// Same type and same value. 0 and 0.0 differ, as do 0.0 and -0.0; NaN equals nothing.
pub(crate) fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Float(x), Value::Float(y)) => {
            x == y && x.is_sign_negative() == y.is_sign_negative()
        }
        (Value::Array(_), _) | (Value::Object(_), _) => false,
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        _ => false,
    }
}

/// same_value for lists and objects too, with keys in the same order.
fn deep_same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| deep_same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && deep_same(va, vb))
        }
        _ => same_value(a, b),
    }
}

// ------------------------------------------------------------------ schema builder

pub(crate) fn cell_count(fields: &[Field]) -> usize {
    fields
        .iter()
        .map(|f| match f.kind {
            Kind::Const => 0,
            Kind::Obj if !f.wrapped => cell_count(&f.sub),
            _ => 1,
        })
        .sum()
}

/// One column order that keeps every row's own key order, as the Java codec does: a topological sort of
/// "a comes before b" taken from each row, ties broken by first appearance. None when rows disagree.
pub(crate) fn column_order<'a>(maps: &[&'a Map]) -> Option<Vec<&'a str>> {
    let mut first_seen: HashMap<&str, usize> = HashMap::new();
    let mut succ: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut indeg: HashMap<&str, usize> = HashMap::new();
    let mut seen: Vec<&str> = Vec::new();
    for m in maps {
        let mut prev: Option<&str> = None;
        for k in m.keys() {
            if !first_seen.contains_key(k) {
                first_seen.insert(k, first_seen.len());
                indeg.insert(k, 0);
                seen.push(k);
            }
            if let Some(p) = prev {
                if succ.entry(p).or_default().insert(k) {
                    *indeg.get_mut(k).expect("known key") += 1;
                }
            }
            prev = Some(k);
        }
    }
    let mut ready: Vec<&str> = seen.iter().copied().filter(|k| indeg[k] == 0).collect();
    let mut order = Vec::with_capacity(seen.len());
    while !ready.is_empty() {
        let mut best = 0;
        for i in 1..ready.len() {
            if first_seen[ready[i]] < first_seen[ready[best]] {
                best = i;
            }
        }
        let k = ready.remove(best);
        order.push(k);
        if let Some(next) = succ.get(k) {
            for nx in &seen {
                // in first-seen order, so the result never depends on hash order
                if next.contains(nx) {
                    let d = indeg.get_mut(nx).expect("known key");
                    *d -= 1;
                    if *d == 0 {
                        ready.push(nx);
                    }
                }
            }
        }
    }
    (order.len() == seen.len()).then_some(order)
}

fn build_fields(maps: &[&Map], o: &mut EncodeOpts) -> Option<Vec<Field>> {
    let keys = column_order(maps)?;
    if keys.is_empty() {
        return None;
    }
    let mut fields = Vec::with_capacity(keys.len());
    for &k in &keys {
        let mut f = Field::new(k);
        let mut present: Vec<&Value> = Vec::with_capacity(maps.len());
        let mut non_null: Vec<&Value> = Vec::with_capacity(maps.len());
        let (mut has_absent, mut has_null) = (false, false);
        for m in maps {
            match m.get(k) {
                None => has_absent = true,
                Some(Value::Null) => {
                    has_null = true;
                    present.push(&Value::Null);
                }
                Some(v) => {
                    present.push(v);
                    non_null.push(v);
                }
            }
        }
        let mut handled = false;
        if o.nest && !non_null.is_empty() {
            handled = build_nested(&mut f, &non_null, has_absent || has_null, o);
        }
        if !handled && !has_absent && maps.len() >= 2 {
            optimize_leaf(&mut f, &present, o);
        }
        fields.push(f);
    }
    collapse_guard(&mut fields, &keys, maps, true);
    Some(fields)
}

/// Makes f a nested object or list-of-objects column when every non-null value allows it.
fn build_nested(
    f: &mut Field,
    non_null: &[&Value],
    absent_or_null: bool,
    o: &mut EncodeOpts,
) -> bool {
    if let Some(objs) = all_objects(non_null.iter().copied()) {
        if let Some(sub) = build_fields(&objs, o) {
            if cell_count(&sub) > 0 {
                f.kind = Kind::Obj;
                f.sub = sub;
                f.wrapped = absent_or_null;
                o.saw_nested = true;
                return true;
            }
        }
        return false;
    }
    let Some((items, null_item)) = object_items(non_null) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let Some(sub) = build_fields(&items, o) else {
        return false;
    };
    if cell_count(&sub) == 0 {
        return false;
    }
    // Items with one cell or less are wrapped as (..), or an empty object would vanish.
    f.wrapped = null_item || cell_count(&sub) <= 1;
    f.kind = Kind::Arr;
    f.sub = sub;
    o.saw_nested = true;
    true
}

/// The objects of lists whose items are all objects or null, and whether a null item was seen.
pub(crate) fn object_items<'a>(vals: &[&'a Value]) -> Option<(Vec<&'a Map>, bool)> {
    let mut items = Vec::new();
    let mut null_item = false;
    for v in vals {
        let Value::Array(list) = v else { return None };
        for e in list {
            match e {
                Value::Null => null_item = true,
                Value::Object(x) => items.push(x),
                _ => return None,
            }
        }
    }
    Some((items, null_item))
}

pub(crate) fn all_objects<'a>(vals: impl Iterator<Item = &'a Value>) -> Option<Vec<&'a Map>> {
    vals.map(|v| match v {
        Value::Object(o) => Some(o),
        _ => None,
    })
    .collect()
}

// ------------------------------------------------------------------ column forms (the Java codec's optimizeLeaf)

fn digit_cost(x: i64) -> usize {
    x.to_string().len().div_ceil(3)
}

fn string_cost(s: &str) -> usize {
    if s.is_empty() {
        return 1;
    }
    let mut cost = token_estimate(s);
    if needs_quote_raw(s, false, false) {
        cost += 2;
    }
    cost
}

fn canonical_int(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 17
        && !(b.len() > 1 && b[0] == b'0')
        && b.iter().all(u8::is_ascii_digit)
}

/// The running differences of i64 values, or None if one overflows.
fn integer_diffs(vals: &[i64]) -> Option<Vec<i64>> {
    let mut prev = 0i64;
    vals.iter()
        .map(|&x| {
            let d = x.checked_sub(prev)?;
            prev = x;
            Some(d)
        })
        .collect()
}

enum Ints {
    No,
    /// Every value is an integer; None when one is beyond 64 bits.
    Yes(Option<Vec<i64>>),
}

fn integer_values(vals: &[&Value]) -> Ints {
    let mut ints = Some(Vec::with_capacity(vals.len()));
    for v in vals {
        match v {
            Value::Int(x) => {
                if let Some(list) = &mut ints {
                    list.push(*x);
                }
            }
            Value::BigInt(_) => ints = None,
            _ => return Ints::No,
        }
    }
    Ints::Yes(ints)
}

pub(crate) fn string_values<'a>(vals: &[&'a Value]) -> Option<Vec<&'a str>> {
    vals.iter()
        .map(|v| match v {
            Value::String(s) => Some(s.as_str()),
            _ => None,
        })
        .collect()
}

/// Chooses a column form exactly as the Java codec does; vals holds every row's value.
fn optimize_leaf(f: &mut Field, vals: &[&Value], o: &EncodeOpts) {
    let first = vals[0];
    if vals[1..].iter().all(|v| deep_same(v, first)) {
        f.kind = Kind::Const;
        f.const_val = first.clone();
        return;
    }
    if o.time_deltas {
        if let Some(unit) = time_column(vals) {
            f.kind = Kind::Time;
            f.time_unit = unit;
            f.delta = true;
            return;
        }
    }
    let n = vals.len();
    match integer_values(vals) {
        Ints::Yes(ints) => {
            let Some(ints) = ints else { return };
            if n < 4 {
                return;
            }
            let Some(diffs) = integer_diffs(&ints) else {
                return;
            };
            let plain: usize = ints.iter().map(|&x| digit_cost(x)).sum();
            let dc: usize = diffs.iter().map(|&x| digit_cost(x)).sum();
            if dc as f64 <= plain as f64 * 0.85 {
                f.kind = Kind::Delta;
                f.delta = true;
            }
        }
        Ints::No => {
            if let Some(strs) = string_values(vals) {
                optimize_strings(f, &strs);
            }
        }
    }
}

fn optimize_strings(f: &mut Field, strs: &[&str]) {
    let n = strs.len();
    let mut distinct: Vec<&str> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for &s in strs {
        if !index.contains_key(s) {
            index.insert(s, distinct.len());
            distinct.push(s);
        }
    }
    let pfx = snap_prefix(strs);
    let sfx = snap_suffix(strs, len16(&pfx));
    let can_dict = n >= 4 && distinct.len() <= 99 && distinct.len() * 2 <= n;
    let can_affix = n >= 3 && (len16(&pfx) >= 2 || len16(&sfx) >= 2);
    if !can_dict && !can_affix {
        return;
    }
    let plain: usize = strs.iter().map(|s| string_cost(s)).sum();
    let mut best_cost = plain as f64 * 0.95;
    let mut best = "";
    if can_dict {
        let dc = n + distinct.iter().map(|k| string_cost(k) + 1).sum::<usize>();
        if (dc as f64) < best_cost {
            best_cost = dc as f64;
            best = "dict";
        }
    }
    let mut prefix_delta = false;
    if can_affix {
        let mut pc = 0;
        if !pfx.is_empty() {
            pc += token_estimate(&write_affix(&pfx)) + 1;
        }
        if !sfx.is_empty() {
            pc += token_estimate(&write_affix(&sfx)) + 1;
        }
        let mut all_ints = !pfx.is_empty() && sfx.is_empty();
        let inner: Vec<&str> = strs
            .iter()
            .map(|s| middle(s, pfx.len(), sfx.len()))
            .collect();
        for x in &inner {
            pc += string_cost(x);
            all_ints = all_ints && canonical_int(x);
        }
        let mut pd = f64::INFINITY;
        if all_ints {
            let mut cost = token_estimate(&write_affix(&pfx)) + 2;
            let mut prev = 0i64;
            for x in &inner {
                let cur: i64 = x.parse().unwrap_or(0);
                cost += digit_cost(cur - prev);
                prev = cur;
            }
            pd = cost as f64;
        }
        if pd < pc as f64 && pd < best_cost {
            best = "affix";
            prefix_delta = true;
        } else if (pc as f64) < best_cost {
            best = "affix";
        }
    }
    match best {
        "dict" => {
            f.kind = Kind::Dict;
            f.dict_index = index.iter().map(|(k, &i)| (k.to_string(), i)).collect();
            f.dict = distinct.iter().map(|s| s.to_string()).collect();
        }
        "affix" => {
            f.kind = Kind::Affix;
            f.prefix = pfx;
            f.suffix = sfx;
            f.delta = prefix_delta;
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ collapse guard

const COLLAPSE_THRESHOLD: f64 = 0.5;
const COLLAPSE_SAMPLE_ROWS: usize = 256;

/// A value's text as Java's String.valueOf writes it; None for null, absent, lists and objects.
fn scalar_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Int(n) => Some(n.to_string()),
        Value::BigInt(s) => Some(s.clone()),
        Value::Float(f) => Some(java_double(*f)),
        _ => None,
    }
}

/// Java applyCollapseGuard (spec 2.3 rule 2.2): a hoisted prefix or suffix must not leave a column
/// printing the same cells as another column in half the rows or more (user_77 -> 77 next to id 77);
/// models misread such columns. It tries prefix and suffix, then suffix only, then prefix only, and
/// otherwise writes the values plainly. The compact encoder skips difference columns.
pub(crate) fn collapse_guard(fields: &mut [Field], keys: &[&str], maps: &[&Map], compact: bool) {
    let n_rows = maps.len().min(COLLAPSE_SAMPLE_ROWS);
    if n_rows < 2 || fields.len() < 2 {
        return;
    }
    if !fields
        .iter()
        .any(|f| f.kind == Kind::Affix && !(compact && f.delta))
    {
        return;
    }
    let raw: Vec<Vec<Option<String>>> = keys
        .iter()
        .map(|k| {
            maps[..n_rows]
                .iter()
                .map(|m| scalar_text(m.get(k)))
                .collect()
        })
        .collect();
    let limit = (n_rows as f64 * COLLAPSE_THRESHOLD).ceil() as usize;
    let strip = |c: &Option<String>, pfx: &str, sfx: &str| -> Option<String> {
        strip_affix(c.as_deref()?, pfx, sfx)
    };
    let compared = |g: &Field| -> bool {
        if compact && g.kind == Kind::Affix && g.delta {
            return false;
        }
        g.kind == Kind::Any || g.kind == Kind::Affix
    };
    let collides = |fields: &[Field], k: usize, pfx: &str, sfx: &str| -> bool {
        for (j, g) in fields.iter().enumerate() {
            if j == k || !compared(g) {
                continue;
            }
            let mut hits = 0;
            for (mine, other) in raw[k].iter().zip(&raw[j]) {
                let Some(mine) = strip(mine, pfx, sfx) else {
                    continue;
                };
                let theirs = if g.kind == Kind::Affix {
                    strip(other, &g.prefix, &g.suffix)
                } else {
                    other.clone()
                };
                if theirs.as_deref() == Some(mine.as_str()) {
                    hits += 1;
                    if hits >= limit {
                        return true;
                    }
                }
            }
        }
        false
    };
    for k in 0..fields.len() {
        let f = &fields[k];
        if f.kind != Kind::Affix || (compact && f.delta) {
            continue;
        }
        let mut candidates = vec![(f.prefix.clone(), f.suffix.clone())];
        if !f.prefix.is_empty() && !f.suffix.is_empty() {
            candidates.push((String::new(), f.suffix.clone()));
            candidates.push((f.prefix.clone(), String::new()));
        }
        let chosen = candidates
            .into_iter()
            .find(|(p, s)| !collides(fields, k, p, s));
        let f = &mut fields[k];
        match chosen {
            Some((p, s)) => {
                f.prefix = p;
                f.suffix = s;
            }
            None => {
                f.kind = Kind::Any;
                f.prefix.clear();
                f.suffix.clear();
            }
        }
    }
}

// ------------------------------------------------------------------ table writer

fn write_header_specs(out: &mut String, fields: &[Field]) {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_key(out, &f.name);
        match f.kind {
            Kind::Const => {
                out.push('=');
                push_inline(out, &f.const_val, false, false);
            }
            Kind::Obj => {
                if f.wrapped {
                    out.push('?');
                }
                out.push('{');
                write_header_specs(out, &f.sub);
                out.push('}');
            }
            Kind::Arr => {
                out.push_str("[]");
                if f.wrapped {
                    out.push('?');
                }
                out.push('{');
                write_header_specs(out, &f.sub);
                out.push('}');
            }
            Kind::Dict => {
                out.push('@');
                for (j, d) in f.dict.iter().enumerate() {
                    if j > 0 {
                        out.push(';');
                    }
                    push_raw_string(out, d, false);
                }
            }
            Kind::Affix => {
                if !f.prefix.is_empty() {
                    out.push('^');
                    out.push_str(&write_affix(&f.prefix));
                }
                if !f.suffix.is_empty() {
                    out.push('$');
                    out.push_str(&write_affix(&f.suffix));
                }
                if f.delta {
                    out.push('+');
                }
            }
            Kind::Delta => out.push('+'),
            Kind::Time => out.push_str(if f.time_unit == UNIT_MILLIS {
                "+t3"
            } else {
                "+t"
            }),
            Kind::Any => {}
        }
    }
}

fn as_map(v: Option<&Value>) -> Option<&Map> {
    match v {
        Some(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// Writes one row's cells; started says whether a cell has been written on this line.
fn write_fields(
    out: &mut String,
    fields: &mut [Field],
    m: Option<&Map>,
    started: &mut bool,
    in_wrap: bool,
) {
    for f in fields.iter_mut() {
        if f.kind == Kind::Const {
            continue;
        }
        let v = m.and_then(|m| m.get(&f.name));
        if f.kind == Kind::Obj && !f.wrapped {
            write_fields(out, &mut f.sub, as_map(v), started, in_wrap);
            continue;
        }
        if *started {
            out.push(',');
        }
        *started = true;
        let Some(v) = v else { continue };
        match f.kind {
            Kind::Obj => {
                if v.is_null() {
                    out.push('~');
                    continue;
                }
                out.push('(');
                write_fields(out, &mut f.sub, as_map(Some(v)), &mut false, true);
                out.push(')');
            }
            Kind::Arr => {
                let Value::Array(items) = v else {
                    out.push('~');
                    continue;
                };
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(';');
                    }
                    let obj = as_map(Some(item));
                    if !f.wrapped {
                        write_fields(out, &mut f.sub, obj, &mut false, in_wrap);
                    } else if obj.is_none() {
                        out.push('~');
                    } else {
                        out.push('(');
                        write_fields(out, &mut f.sub, obj, &mut false, true);
                        out.push(')');
                    }
                }
                out.push(']');
            }
            _ => {
                let ditto = !in_wrap
                    && f.kind == Kind::Any
                    && f.prev_val.as_ref().is_some_and(|p| same_value(v, p))
                    && ditto_is_shorter(v);
                if ditto {
                    out.push('^');
                } else {
                    write_leaf(out, f, v, in_wrap);
                    f.prev_val = match v {
                        Value::Null | Value::Array(_) | Value::Object(_) => None,
                        _ => Some(v.clone()),
                    };
                }
            }
        }
    }
}

/// Whether the ditto mark '^' is worth writing for a repeated value. Never for booleans (tokenizers
/// merge ",true" into one token while ",^," splits). Integers, and whole floats written as integers,
/// from two digits (spec 2.3 rule 2.5); other numbers always.
fn ditto_is_shorter(v: &Value) -> bool {
    match v {
        Value::String(s) => len16(s) > 1 || needs_quote_value(s, false, false),
        Value::Int(x) => *x <= -10 || *x >= 10,
        Value::BigInt(_) => true,
        Value::Float(x) => {
            if !x.is_finite() {
                false
            } else if whole_under_1e15(*x) {
                *x <= -10.0 || *x >= 10.0
            } else {
                true
            }
        }
        _ => false,
    }
}

fn write_leaf(out: &mut String, f: &mut Field, v: &Value, in_wrap: bool) {
    match (f.kind, v) {
        (Kind::Dict, Value::String(s)) => {
            out.push_str(
                &f.dict_index
                    .get(s.as_str())
                    .copied()
                    .unwrap_or(0)
                    .to_string(),
            );
        }
        (Kind::Affix, Value::String(s)) => {
            let mid = middle(s, f.prefix.len(), f.suffix.len());
            if f.delta {
                let cur: i64 = mid.parse().unwrap_or(0);
                let d = f.next_diff(cur);
                out.push_str(&d.to_string());
            } else if mid.starts_with('~') || mid.starts_with('^') {
                push_quoted(out, mid); // readers take a leading '~' as null and a lone '^' as a ditto
            } else {
                push_raw_string(out, mid, in_wrap);
            }
        }
        (Kind::Delta, Value::Int(x)) => {
            let d = f.next_diff(*x);
            out.push_str(&d.to_string());
        }
        (Kind::Time, Value::String(s)) => {
            // checked when the column form was chosen
            let t = parse_timestamp(s).map_or(0, |(_, t)| t);
            let d = f.next_diff(t);
            out.push_str(&d.to_string());
        }
        _ => push_inline(out, v, in_wrap, false),
    }
}

fn encode_table(
    lead: &str,
    fields: &mut [Field],
    maps: &[&Map],
    keys: Option<&[&str]>,
) -> Option<String> {
    fields.iter_mut().for_each(Field::reset);
    let mut out = String::new();
    out.push_str(lead);
    write_header_specs(&mut out, fields);
    for (i, m) in maps.iter().enumerate() {
        out.push('\n');
        let mark = out.len();
        let mut started = false;
        if let Some(keys) = keys {
            push_raw_string(&mut out, keys[i], false);
            started = true;
        }
        write_fields(&mut out, fields, Some(m), &mut started, false);
        if out.len() == mark {
            return None; // a blank row would be ambiguous, as in Java
        }
    }
    Some(out)
}

fn encode_matrix(rows: &[&Vec<Value>]) -> Option<String> {
    // Every row non-empty and scalar only, or the matrix form would lose data.
    for row in rows {
        if row.is_empty()
            || row
                .iter()
                .any(|x| matches!(x, Value::Array(_) | Value::Object(_)))
        {
            return None;
        }
    }
    let mut out = String::from("@[]");
    for row in rows {
        out.push('\n');
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_inline(&mut out, cell, false, false);
        }
    }
    Some(out)
}

fn encode_with(v: &Value, o: &mut EncodeOpts) -> Option<String> {
    match v {
        Value::Array(x) => {
            if x.is_empty() {
                return None;
            }
            if let Some(maps) = all_objects(x.iter()) {
                let mut fields = build_fields(&maps, o)?;
                if cell_count(&fields) == 0 {
                    return None;
                }
                return encode_table("@", &mut fields, &maps, None);
            }
            if x.len() >= 2 {
                let rows: Option<Vec<&Vec<Value>>> = x
                    .iter()
                    .map(|e| match e {
                        Value::Array(r) => Some(r),
                        _ => None,
                    })
                    .collect();
                return encode_matrix(&rows?);
            }
            None
        }
        Value::Object(x) => {
            if x.is_empty() {
                return None;
            }
            if x.len() >= 2 {
                if let Some(maps) = all_objects(x.values()) {
                    if let Some(mut fields) = build_fields(&maps, o) {
                        if cell_count(&fields) > 0 {
                            let keys: Vec<&str> = x.keys().collect();
                            return encode_table("@{}", &mut fields, &maps, Some(&keys));
                        }
                    }
                }
            }
            let one = [x];
            let mut fields = build_fields(&one, o)?;
            if cell_count(&fields) == 0 {
                return None;
            }
            encode_table("@=", &mut fields, &one, None)
        }
        _ => None,
    }
}

/// Picks the shortest of the nested table, the flat table and the inline value, as every SDK does
/// (lengths in UTF-16 units).
pub(crate) fn encode_compact(v: &Value, time_deltas: bool) -> String {
    let mut o = EncodeOpts {
        nest: true,
        time_deltas,
        saw_nested: false,
    };
    let mut best = encode_with(v, &mut o);
    if let Some(b) = &best {
        if o.saw_nested {
            let mut flat_opts = EncodeOpts {
                time_deltas,
                ..EncodeOpts::default()
            };
            if let Some(flat) = encode_with(v, &mut flat_opts) {
                if len16(&flat) < len16(b) {
                    best = Some(flat);
                }
            }
        }
    }
    match best {
        None => write_inline(v, false, true),
        Some(b) => {
            if len16(&b) < 256 {
                let inline = write_inline(v, false, true);
                if len16(&inline) <= len16(&b) {
                    return inline;
                }
            }
            b
        }
    }
}
