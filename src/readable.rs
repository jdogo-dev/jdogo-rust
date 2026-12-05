//! The readable encoder (Java DocCodec.encodeLegibleKeys, Python encode_readable, TypeScript
//! encodeReadable): full key names and values, no differences, dictionaries or ditto marks. Columns may
//! still hoist a shared prefix or suffix, and wide sparse rows use '@:' record lines (spec 2.3 rule 3.2).
//! Every reader decodes it.

use std::collections::{HashMap, HashSet};

use crate::encode::{
    all_objects, cell_count, collapse_guard, column_order, object_items, push_inline,
    string_values, Field, Kind,
};
use crate::number::{java_double, whole_under_1e15};
use crate::text::{
    len16, letter_or_digit_char, middle, needs_quote_raw, push_key, push_quoted, push_raw_string,
    snap_prefix, snap_suffix, token_estimate, write_affix,
};
use crate::value::{Map, Value};

const SPARSE_MIN_COLUMNS: usize = 8;
const SPARSE_MAX_FILL: f64 = 0.5;
const PROMPT_MISSING_SHARE: f64 = 0.2;
const PROMPT_HYBRID_MAX_GROWTH: f64 = 1.5;
const UNIFORM_SAMPLE_ROWS: usize = 64;

struct ReadableOpts<'q> {
    nest: bool,
    question: &'q str,
    saw_nested: bool,
}

// ------------------------------------------------------------------ values

fn readable_inline(v: &Value, in_wrap: bool, top: bool) -> String {
    let mut out = String::new();
    push_readable(&mut out, v, in_wrap, top);
    out
}

fn push_readable(out: &mut String, v: &Value, in_wrap: bool, top: bool) {
    match v {
        Value::Float(x) => out.push_str(&java_double(*x)),
        Value::Array(a) => {
            out.push('[');
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_readable(out, e, in_wrap, false);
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
                push_readable(out, e, in_wrap, false);
            }
            out.push('}');
        }
        // null, booleans, integers and strings are written as in compact documents
        _ => push_inline(out, v, in_wrap, top),
    }
}

/// java.util.Objects.equals for parsed JSON: 1 and 1.0 differ, NaN equals NaN, 0.0 and -0.0 differ, and
/// objects compare by keys regardless of order.
fn java_equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => {
            if x.is_nan() {
                y.is_nan()
            } else {
                x == y && x.is_sign_negative() == y.is_sign_negative()
            }
        }
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::Int(_), Value::BigInt(_)) | (Value::BigInt(_), Value::Int(_)) => false,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| java_equals(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| java_equals(v, w)))
        }
        _ => false,
    }
}

// ------------------------------------------------------------------ shape

/// The column order and whether every row has exactly those keys in that order.
fn key_shape<'a>(maps: &[&'a Map]) -> Option<(Vec<&'a str>, bool)> {
    let Some(first) = maps.first() else {
        return Some((Vec::new(), true));
    };
    let uniform = maps[1..].iter().all(|m| m.keys().eq(first.keys()));
    if uniform {
        return Some((first.keys().collect(), true));
    }
    column_order(maps).map(|k| (k, false))
}

fn readable_fields(maps: &[&Map], o: &mut ReadableOpts) -> Option<Vec<Field>> {
    let (keys, uniform) = key_shape(maps)?;
    readable_fields_shape(maps, o, &keys, uniform)
}

fn readable_fields_shape(
    maps: &[&Map],
    o: &mut ReadableOpts,
    keys: &[&str],
    uniform: bool,
) -> Option<Vec<Field>> {
    if keys.is_empty() {
        return None;
    }
    let n = maps.len();
    let rows = if uniform && n > UNIFORM_SAMPLE_ROWS {
        &maps[..UNIFORM_SAMPLE_ROWS] // uniform rows: column forms come from a sample, then are checked
    } else {
        maps
    };
    let mut out = Vec::with_capacity(keys.len());
    for (i, &k) in keys.iter().enumerate() {
        let col: Vec<Option<&Value>> = rows.iter().map(|m| m.get(k)).collect();
        let mut f = readable_field(k, &col, o, i == 0);
        for m in &maps[rows.len()..] {
            let v = m.get(k);
            if f.kind == Kind::Const && !java_equals(&f.const_val, v.unwrap_or(&Value::Null)) {
                f.kind = Kind::Any;
                f.const_val = Value::Null;
                break;
            }
            if f.kind == Kind::Affix {
                let fits = matches!(v, Some(Value::String(s)) if s.starts_with(&f.prefix) && s.ends_with(&f.suffix));
                if !fits {
                    f.kind = Kind::Any;
                    f.prefix.clear();
                    f.suffix.clear();
                    break;
                }
            }
        }
        out.push(f);
    }
    collapse_guard(&mut out, keys, maps, false);
    Some(out)
}

fn readable_field(
    name: &str,
    vals: &[Option<&Value>],
    o: &mut ReadableOpts,
    is_first: bool,
) -> Field {
    let (mut has_absent, mut has_null, mut complex, mut seen) = (false, false, false, false);
    let mut present: Vec<&Value> = Vec::new();
    let mut non_null: Vec<&Value> = Vec::new();
    for v in vals {
        let Some(v) = v else {
            has_absent = true;
            continue;
        };
        if v.is_null() {
            has_null = true;
        } else if !seen {
            seen = true;
            complex = matches!(v, Value::Array(_) | Value::Object(_));
        }
        present.push(v);
        if !v.is_null() {
            non_null.push(v);
        }
    }
    let mut f = Field::new(name);
    if !complex && o.nest {
        if !has_absent && vals.len() >= 2 {
            optimize_readable(&mut f, &present, o, is_first);
        }
        return f;
    }
    if o.nest && !non_null.is_empty() {
        if let Some(objs) = all_objects(non_null.iter().copied()) {
            if let Some(sub) = readable_fields(&objs, o) {
                if !sub.is_empty() {
                    f.kind = Kind::Obj;
                    f.sub = sub;
                    f.wrapped = has_absent || has_null;
                    o.saw_nested = true;
                    return f;
                }
            }
        } else if let Some((items, null_item)) = object_items(&non_null) {
            if !items.is_empty() {
                if let Some(sub) = readable_fields(&items, o) {
                    if !sub.is_empty() {
                        f.wrapped = null_item || cell_count(&sub) <= 1;
                        f.kind = Kind::Arr;
                        f.sub = sub;
                        o.saw_nested = true;
                        return f;
                    }
                }
            }
        }
    }
    if !has_absent && present.len() >= 2 {
        optimize_readable(&mut f, &present, o, is_first);
    }
    f
}

// ------------------------------------------------------------------ prefixes and suffixes

fn readable_tokens(s: &str) -> usize {
    if s.is_empty() {
        0
    } else {
        token_estimate(s).max(1)
    }
}

fn readable_string_cost(s: &str) -> usize {
    if s.is_empty() {
        return 1;
    }
    let mut cost = readable_tokens(s);
    if needs_quote_raw(s, false, false) {
        cost += 2;
    }
    cost
}

fn is_identifier_column(name: &str, vals: &[&str], is_first: bool) -> bool {
    let lower = name.to_lowercase();
    if matches!(lower.as_str(), "id" | "key" | "uuid" | "ref" | "sku") {
        return true;
    }
    if ["_id", "_key", "_uuid", "_ref"]
        .iter()
        .any(|s| lower.ends_with(s))
    {
        return true;
    }
    if !is_first || vals.is_empty() {
        return false;
    }
    let mut seen = HashSet::with_capacity(vals.len());
    vals.iter().all(|v| seen.insert(*v))
}

/// Whether the question quotes one of the values as a whole word; such columns stay verbatim so a
/// model can match them.
fn quoted_by_question(vals: &[&str], question: &str) -> bool {
    if question.is_empty() {
        return false;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for &s in vals {
        if len16(s) < 2 || seen.contains(s) {
            continue;
        }
        seen.insert(s);
        let mut from = 0;
        while from <= question.len() {
            let Some(rel) = question[from..].find(s) else {
                break;
            };
            let at = from + rel;
            let end = at + s.len();
            let left_ok = at == 0
                || !question[..at]
                    .chars()
                    .next_back()
                    .is_some_and(letter_or_digit_char);
            let right_ok = end == question.len()
                || !question[end..]
                    .chars()
                    .next()
                    .is_some_and(letter_or_digit_char);
            if left_ok && right_ok {
                return true;
            }
            from = at + question[at..].chars().next().map_or(1, char::len_utf8);
        }
        if seen.len() > 2000 {
            break;
        }
    }
    false
}

fn is_bare_number(s: &str) -> bool {
    let mut digit = false;
    for c in s.bytes() {
        if c.is_ascii_digit() {
            digit = true;
        } else if c != b'.' && c != b'-' && c != b'+' {
            return false;
        }
    }
    digit
}

/// Whether removing the affixes leaves a bare number in at least half the values. Models then read the
/// column as numbers, so the affix is not hoisted.
fn stripping_leaves_bare_numbers(vals: &[&str], pfx: &str, sfx: &str) -> bool {
    let need = len16(pfx) + len16(sfx);
    let numeric = vals
        .iter()
        .filter(|s| len16(s) >= need && is_bare_number(middle(s, pfx.len(), sfx.len())))
        .count();
    !vals.is_empty() && numeric * 2 >= vals.len()
}

fn optimize_readable(f: &mut Field, vals: &[&Value], o: &ReadableOpts, is_first: bool) {
    f.trim_integral = true;
    let first = vals[0];
    if vals[1..].iter().all(|v| java_equals(first, v)) {
        f.kind = Kind::Const;
        f.const_val = first.clone();
        return;
    }
    let Some(strs) = string_values(vals) else {
        return;
    };
    let ident = is_identifier_column(&f.name, &strs, is_first)
        || quoted_by_question(&strs, o.question)
        || all_iso_dates(&strs);
    if ident || strs.len() < 3 {
        return;
    }
    let mut pfx = snap_prefix(&strs);
    let mut sfx = snap_suffix(&strs, len16(&pfx));
    if (!pfx.is_empty() || !sfx.is_empty()) && stripping_leaves_bare_numbers(&strs, &pfx, &sfx) {
        if !sfx.is_empty() && !stripping_leaves_bare_numbers(&strs, "", &sfx) {
            pfx.clear();
        } else if !pfx.is_empty()
            && !sfx.is_empty()
            && !stripping_leaves_bare_numbers(&strs, &pfx, "")
        {
            sfx.clear();
        } else {
            pfx.clear();
            sfx.clear();
        }
    }
    if len16(&pfx) < 2 && len16(&sfx) < 2 {
        return;
    }
    let mut cost = 0;
    if !pfx.is_empty() {
        cost += readable_tokens(&write_affix(&pfx)) + 1;
    }
    if !sfx.is_empty() {
        cost += readable_tokens(&write_affix(&sfx)) + 1;
    }
    let mut plain = 0;
    for s in &strs {
        plain += readable_string_cost(s);
        cost += readable_string_cost(middle(s, pfx.len(), sfx.len()));
    }
    if (cost as f64) < plain as f64 * 0.95 {
        f.kind = Kind::Affix;
        f.prefix = pfx;
        f.suffix = sfx;
    }
}

fn digits(b: &[u8], from: usize, n: usize) -> bool {
    b.len() >= from + n && b[from..from + n].iter().all(u8::is_ascii_digit)
}

/// `^\d{4}-\d{2}-\d{2}(T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})?)?$`
fn is_iso_date_time(s: &str) -> bool {
    let b = s.as_bytes();
    if !(digits(b, 0, 4)
        && b.get(4) == Some(&b'-')
        && digits(b, 5, 2)
        && b.get(7) == Some(&b'-')
        && digits(b, 8, 2))
    {
        return false;
    }
    let mut i = 10;
    if i == b.len() {
        return true;
    }
    if b[i] != b'T' || !digits(b, i + 1, 2) || b.get(i + 3) != Some(&b':') || !digits(b, i + 4, 2) {
        return false;
    }
    i += 6;
    if b.get(i) == Some(&b':') {
        if !digits(b, i + 1, 2) {
            return false;
        }
        i += 3;
        if b.get(i) == Some(&b'.') {
            let start = i + 1;
            i = start;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i == start {
                return false;
            }
        }
    }
    match b.get(i) {
        None => true,
        Some(b'Z') => i + 1 == b.len(),
        Some(b'+' | b'-') => {
            digits(b, i + 1, 2)
                && b.get(i + 3) == Some(&b':')
                && digits(b, i + 4, 2)
                && i + 6 == b.len()
        }
        _ => false,
    }
}

/// Dates and timestamps stay whole, so a model can compare them with the times a question names (spec
/// 2.3 rule 3.1).
fn all_iso_dates(strs: &[&str]) -> bool {
    strs.iter().all(|s| is_iso_date_time(s))
}

// ------------------------------------------------------------------ writers

fn write_readable_specs(out: &mut String, fields: &[Field]) {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_key(out, &f.name);
        match f.kind {
            Kind::Obj | Kind::Arr => {
                if f.kind == Kind::Arr {
                    out.push_str("[]");
                }
                if f.wrapped {
                    out.push('?');
                }
                out.push('{');
                write_readable_specs(out, &f.sub);
                out.push('}');
            }
            Kind::Const => {
                out.push('=');
                push_readable(out, &f.const_val, false, false);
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
            }
            _ => {}
        }
    }
}

fn push_readable_leaf(out: &mut String, f: &Field, v: Option<&Value>, in_wrap: bool) {
    let v = v.unwrap_or(&Value::Null);
    if f.kind == Kind::Affix {
        let Value::String(s) = v else {
            out.push('~');
            return;
        };
        if f.prefix.len() + f.suffix.len() > s.len() {
            push_raw_string(out, s, in_wrap);
        } else {
            let mid = middle(s, f.prefix.len(), f.suffix.len());
            if mid.starts_with('~') || mid.starts_with('^') {
                // a bare leading '~' or '^' reads as null or ditto (spec 2.3 rule 7.2)
                push_quoted(out, mid);
            } else {
                push_raw_string(out, mid, in_wrap);
            }
        }
        return;
    }
    if let Value::Float(x) = v {
        if f.trim_integral
            && x.is_finite()
            && whole_under_1e15(*x)
            && !(*x == 0.0 && x.is_sign_negative())
        {
            out.push_str(&(*x as i64).to_string());
            return;
        }
    }
    push_readable(out, v, in_wrap, false);
}

fn as_map(v: Option<&Value>) -> Option<&Map> {
    match v {
        Some(Value::Object(m)) => Some(m),
        _ => None,
    }
}

fn write_readable_fields(
    out: &mut String,
    fields: &[Field],
    m: Option<&Map>,
    mut started: bool,
    in_wrap: bool,
) -> bool {
    for f in fields {
        if f.kind == Kind::Const {
            continue;
        }
        let v = m.and_then(|m| m.get(&f.name));
        if f.kind == Kind::Obj && !f.wrapped {
            started = write_readable_fields(out, &f.sub, as_map(v), started, in_wrap);
            continue;
        }
        if started {
            out.push(',');
        }
        started = true;
        let Some(v) = v else { continue };
        match f.kind {
            Kind::Obj => {
                if v.is_null() {
                    out.push('~');
                    continue;
                }
                out.push('(');
                write_readable_fields(out, &f.sub, as_map(Some(v)), false, true);
                out.push(')');
            }
            Kind::Arr => {
                let Value::Array(items) = v else {
                    out.push('~');
                    continue;
                };
                out.push('[');
                for (i, e) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(';');
                    }
                    let obj = as_map(Some(e));
                    if !f.wrapped {
                        write_readable_fields(out, &f.sub, obj, false, in_wrap);
                    } else if obj.is_none() {
                        out.push('~');
                    } else {
                        out.push('(');
                        write_readable_fields(out, &f.sub, obj, false, true);
                        out.push(')');
                    }
                }
                out.push(']');
            }
            _ => push_readable_leaf(out, f, Some(v), in_wrap),
        }
    }
    started
}

fn readable_table(
    lead: &str,
    fields: &[Field],
    rows: &[&Map],
    keys: Option<&[&str]>,
    uniform: bool,
) -> Option<String> {
    let mut out = String::from(lead);
    write_readable_specs(&mut out, fields);
    let flat = !fields
        .iter()
        .any(|f| f.kind == Kind::Obj || f.kind == Kind::Arr);
    if flat && keys.is_none() && uniform {
        for m in rows {
            out.push('\n');
            let mut first = true;
            for f in fields {
                if f.kind == Kind::Const {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                push_readable_leaf(&mut out, f, m.get(&f.name), false);
            }
        }
        return Some(out);
    }
    for (r, m) in rows.iter().enumerate() {
        out.push('\n');
        let mark = out.len();
        let mut started = false;
        if let Some(keys) = keys {
            push_raw_string(&mut out, keys[r], false);
            started = true;
        }
        write_readable_fields(&mut out, fields, Some(m), started, false);
        if out.len() == mark {
            return None;
        }
    }
    Some(out)
}

fn readable_matrix(rows: &[Value]) -> Option<String> {
    let mut out = String::from("@[]");
    for r in rows {
        let Value::Array(row) = r else { return None };
        if row.is_empty() {
            return None;
        }
        out.push('\n');
        for (i, x) in row.iter().enumerate() {
            if matches!(x, Value::Array(_) | Value::Object(_)) {
                return None;
            }
            if i > 0 {
                out.push(',');
            }
            push_readable(&mut out, x, false, false);
        }
    }
    Some(out)
}

fn readable_with(v: &Value, o: &mut ReadableOpts) -> Option<String> {
    match v {
        Value::Array(x) => {
            if x.is_empty() {
                return None;
            }
            if let Some(maps) = all_objects(x.iter()) {
                let (keys, uniform) = key_shape(&maps)?;
                if keys.is_empty() {
                    return None;
                }
                let fields = readable_fields_shape(&maps, o, &keys, uniform)?;
                if cell_count(&fields) == 0 {
                    return None;
                }
                return readable_table("@", &fields, &maps, None, uniform);
            }
            if x.len() >= 2 {
                if !x.iter().all(|e| matches!(e, Value::Array(_))) {
                    return None;
                }
                return readable_matrix(x);
            }
            None
        }
        Value::Object(x) => {
            if x.is_empty() {
                return None;
            }
            if x.len() >= 2 {
                if let Some(maps) = all_objects(x.values()) {
                    if let Some((keys, uniform)) = key_shape(&maps) {
                        if !keys.is_empty() {
                            if let Some(fields) = readable_fields_shape(&maps, o, &keys, uniform) {
                                if cell_count(&fields) > 0 {
                                    let row_keys: Vec<&str> = x.keys().collect();
                                    return readable_table(
                                        "@{}",
                                        &fields,
                                        &maps,
                                        Some(&row_keys),
                                        uniform,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            let one = [x];
            let (keys, uniform) = key_shape(&one)?;
            if keys.is_empty() {
                return None;
            }
            let fields = readable_fields_shape(&one, o, &keys, uniform)?;
            if cell_count(&fields) == 0 {
                return None;
            }
            readable_table("@=", &fields, &one, None, uniform)
        }
        _ => None,
    }
}

// ------------------------------------------------------------------ record lines ('@:')

fn is_hybrid_scalar(v: &Value) -> bool {
    !matches!(v, Value::Array(_) | Value::Object(_))
}

/// `^[A-Za-z_][A-Za-z0-9_.\-]*$`
fn is_hybrid_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// `^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?$`
pub(crate) fn is_number_token(s: &str) -> bool {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = usize::from(b.first() == Some(&b'-'));
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while i < n && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        _ => return false,
    }
    if i < n && b[i] == b'.' {
        let start = i + 1;
        i = start;
        while i < n && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if i < n && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < n && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < n && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == n
}

fn push_hybrid_scalar(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push('~'),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::BigInt(s) => out.push_str(s),
        Value::Float(x) => {
            if !x.is_finite() {
                out.push_str("null");
            } else if whole_under_1e15(*x) {
                out.push_str(&(*x as i64).to_string());
            } else {
                // a fraction keeps its leading zero: 0.5 reads as a number (spec 2.3 rule 7.4)
                out.push_str(&java_double(*x));
            }
        }
        Value::String(s) => {
            let bare = !s.is_empty()
                && !matches!(s.as_str(), "~" | "true" | "false")
                && !is_number_token(s)
                && !s.starts_with('{')
                && !s.starts_with('[')
                && !s
                    .chars()
                    .any(|c| c <= ' ' || matches!(c, ',' | '=' | '"' | '\\'));
            if bare {
                out.push_str(s);
            } else {
                push_quoted(out, s);
            }
        }
        _ => {}
    }
}

/// A list of objects whose union of keys is wide (8 or more) and mostly (over 50%) absent.
fn is_wide_sparse(rows: &[&Map]) -> bool {
    if rows.len() < 2 {
        return false;
    }
    let mut keys: HashSet<&str> = HashSet::new();
    let mut present = 0;
    for r in rows {
        keys.extend(r.keys());
        present += r.len();
    }
    if keys.len() < SPARSE_MIN_COLUMNS {
        return false;
    }
    (present as f64) < SPARSE_MAX_FILL * keys.len() as f64 * rows.len() as f64
}

/// 5 or more objects, 3 or more field names, one missing from at least 20% of the rows.
fn has_missing_column(rows: &[&Map]) -> bool {
    if rows.len() < 5 {
        return false;
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for r in rows {
        for k in r.keys() {
            *counts.entry(k).or_default() += 1;
        }
    }
    if counts.len() < 3 {
        return false;
    }
    counts
        .values()
        .any(|&c| (rows.len() - c) as f64 >= PROMPT_MISSING_SHARE * rows.len() as f64)
}

/// Writes '@:' and the leading fields every row has, then one row per line: those as CSV, every other
/// field as ' name=value'.
fn encode_hybrid(rows: &[&Map]) -> Option<String> {
    let mut dense: Option<Vec<&str>> = None;
    for m in rows {
        let mut prefix: Vec<&str> = Vec::new();
        for (k, v) in m.iter() {
            if !is_hybrid_name(k) {
                return None;
            }
            if let Some(d) = &dense {
                if prefix.len() >= d.len() {
                    continue;
                }
                if d[prefix.len()] != k {
                    break;
                }
            }
            if !is_hybrid_scalar(v) {
                break;
            }
            prefix.push(k);
        }
        match &mut dense {
            None => dense = Some(prefix),
            Some(d) => {
                if prefix.len() < d.len() {
                    d.truncate(prefix.len());
                }
            }
        }
    }
    let dense = dense.unwrap_or_default();
    for m in rows {
        if dense.is_empty() && m.is_empty() {
            return None;
        }
        if !m.keys().all(is_hybrid_name) {
            return None;
        }
    }
    let mut out = String::from("@:");
    out.push_str(&dense.join(","));
    for m in rows {
        out.push('\n');
        for (i, (k, val)) in m.iter().enumerate() {
            if i < dense.len() {
                if i > 0 {
                    out.push(',');
                }
                push_hybrid_scalar(&mut out, val);
                continue;
            }
            if i > 0 {
                out.push(' ');
            }
            out.push_str(k);
            out.push('=');
            if is_hybrid_scalar(val) {
                push_hybrid_scalar(&mut out, val);
            } else {
                push_readable(&mut out, val, false, false);
            }
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ entry point

pub(crate) fn encode_readable(v: &Value, question: &str, dense_sparse: bool) -> String {
    let mut nested = ReadableOpts {
        nest: true,
        question,
        saw_nested: false,
    };
    let mut res = readable_with(v, &mut nested);
    if res.is_none() || nested.saw_nested {
        let mut flat_opts = ReadableOpts {
            nest: false,
            question,
            saw_nested: false,
        };
        if let Some(flat) = readable_with(v, &mut flat_opts) {
            if res.as_ref().map_or(true, |r| len16(&flat) <= len16(r)) {
                res = Some(flat);
            }
        }
    }
    let rows: Option<Vec<&Map>> = match v {
        Value::Array(list) if list.len() >= 2 => all_objects(list.iter()),
        _ => None,
    };
    if let Some(rows) = &rows {
        let wide = match &res {
            None => true,
            Some(r) => !dense_sparse && r.starts_with('@') && is_wide_sparse(rows),
        };
        if wide {
            if let Some(h) = encode_hybrid(rows) {
                return h;
            }
        }
    }
    // has_missing_column holds only for 5+ rows, so rows of a shorter list never matter here.
    let all_rows: Option<Vec<&Map>> = match v {
        Value::Array(list) => all_objects(list.iter()),
        _ => None,
    };
    if let (false, Some(r), Some(rows)) = (dense_sparse, &res, &all_rows) {
        if r.starts_with('@') && !r.starts_with("@:") && has_missing_column(rows) {
            if let Some(h) = encode_hybrid(rows) {
                if len16(&h) as f64 <= PROMPT_HYBRID_MAX_GROWTH * len16(r) as f64 {
                    return h;
                }
            }
        }
    }
    match res {
        Some(r) => r,
        None => readable_inline(v, false, true),
    }
}
