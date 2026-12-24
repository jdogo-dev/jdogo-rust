//! The schema card: a short description of a table's columns that a model writes expressions from,
//! byte for byte the same in every SDK.

use super::exact::float_int_digits;
use super::{field_present, is_num, num_cmp, py_str};
use crate::value::Value;
use std::cmp::Ordering;
use std::collections::HashSet;

/// A string as Python's `json.dumps` writes it (ASCII only, `\uXXXX` escapes).
pub(crate) fn py_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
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
            c if (c as u32) < 0x20 || (c as u32) > 0x7f => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn py_json_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| py_json_str(s)).collect();
    format!("[{}]", parts.join(", "))
}

/// `^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$`
fn is_iso_ts(s: &str) -> bool {
    let s = s.strip_suffix('\n').unwrap_or(s);
    let b = s.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| r.clone().all(|i| b.get(i).is_some_and(u8::is_ascii_digit));
    if b.len() < 20
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || b[10] != b'T'
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return false;
    }
    let mut i = 19;
    if b[i] == b'.' {
        let start = i + 1;
        i = start;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    let tz = &b[i..];
    tz == b"Z"
        || (tz.len() == 6
            && (tz[0] == b'+' || tz[0] == b'-')
            && tz[1].is_ascii_digit()
            && tz[2].is_ascii_digit()
            && tz[3] == b':'
            && tz[4].is_ascii_digit()
            && tz[5].is_ascii_digit())
}

fn explore(obj: &Value, prefix: &str, out: &mut Vec<String>) {
    let Value::Object(m) = obj else { return };
    for (k, v) in m.iter() {
        let p = if prefix.is_empty() {
            k.to_string()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            Value::Object(_) => explore(v, &p, out),
            Value::Array(items) => {
                let list_col = format!("{p}[]");
                out.push(list_col.clone());
                if let Some(first @ Value::Object(_)) = items.first() {
                    explore(first, &list_col, out);
                }
            }
            _ => out.push(p),
        }
    }
}

fn get_single<'a>(r: &'a Value, parts: &[&str]) -> Option<&'a Value> {
    if r.is_null() {
        return None;
    }
    let Some((first, rest)) = parts.split_first() else {
        return Some(r);
    };
    let key = first.strip_suffix("[]").unwrap_or(first);
    match r {
        Value::Object(m) => get_single(m.get(key).unwrap_or(&super::NULL), rest),
        _ => None,
    }
}

fn get_values<'a>(r: &'a Value, parts: &[&str], out: &mut Vec<&'a Value>) {
    let Some((first, rest)) = parts.split_first() else {
        return;
    };
    if r.is_null() {
        return;
    }
    let Value::Object(m) = r else { return };
    if let Some(base) = first.strip_suffix("[]") {
        if let Some(Value::Array(items)) = m.get(base) {
            for item in items {
                if rest.is_empty() {
                    out.push(item);
                } else {
                    get_values(item, rest, out);
                }
            }
        }
        return;
    }
    let val = m.get(first).unwrap_or(&super::NULL);
    if rest.is_empty() {
        if !val.is_null() {
            out.push(val);
        }
    } else {
        get_values(val, rest, out);
    }
}

fn values_of<'a>(r: &'a Value, parts: &[&str]) -> Vec<&'a Value> {
    let mut out = Vec::new();
    get_values(r, parts, &mut out);
    out
}

/// A number as the card prints it: whole numbers without a fraction, others as Python prints them.
fn fmt_num(v: &Value) -> String {
    match v {
        Value::Float(f) if f.is_finite() && f.fract() == 0.0 => float_int_digits(*f),
        other => py_str(other),
    }
}

/// The schema card of a list of records: row count, then each column (first 50 rows) with its type,
/// null and missing counts, and its range or values. The same bytes in every SDK.
pub fn schema_card(data: &Value) -> String {
    let rows = match data {
        Value::Array(a) if !a.is_empty() => a,
        _ => return "Table: 0 rows\nColumns:".to_string(),
    };
    let mut lines = vec![
        format!("Table: {} rows", rows.len()),
        "Columns:".to_string(),
    ];
    let mut cols: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for r in rows.iter().take(50) {
        let mut found = Vec::new();
        explore(r, "", &mut found);
        for p in found {
            if seen.insert(p.clone()) {
                cols.push(p);
            }
        }
    }

    for col in &cols {
        if let Some(base) = col.strip_suffix("[]") {
            let base_parts: Vec<&str> = base.split('.').collect();
            let mut lens = Vec::new();
            let mut nulls = 0;
            for r in rows {
                match get_single(r, &base_parts) {
                    Some(Value::Array(items)) => lens.push(items.len()),
                    _ => nulls += 1,
                }
            }
            let mut t = format!(
                "list of {}..{}",
                lens.iter().min().copied().unwrap_or(0),
                lens.iter().max().copied().unwrap_or(0)
            );
            if nulls > 0 {
                t.push_str(&format!(", nulls: {nulls}"));
            }
            lines.push(format!("- {col} ({t})"));
            continue;
        }

        let parts: Vec<&str> = col.split('.').collect();
        let mut vals: Vec<&Value> = Vec::new();
        for r in rows {
            get_values(r, &parts, &mut vals);
        }
        let mut nulls = 0;
        let mut missing = 0;
        let in_list = col.contains("[]");
        if let Some(idx) = col.find("[]") {
            let list_parts: Vec<&str> = col[..idx].split('.').collect();
            let sub_parts: Vec<&str> = if idx + 3 < col.len() {
                col[idx + 3..].split('.').collect()
            } else {
                Vec::new()
            };
            for r in rows {
                let mut objs: Vec<&Value> = vec![r];
                for p in &list_parts {
                    objs = objs
                        .into_iter()
                        .filter_map(|o| o.as_object().and_then(|m| m.get(p)))
                        .collect();
                }
                for obj in objs {
                    if let Value::Array(items) = obj {
                        for item in items {
                            let iv = values_of(item, &sub_parts);
                            if iv.is_empty() || iv.iter().any(|v| v.is_null()) {
                                nulls += 1;
                            }
                        }
                    }
                }
            }
        } else {
            let owned: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
            for r in rows {
                if !field_present(r, &owned).into_iter().any(|b| b) {
                    missing += 1;
                    continue;
                }
                let rv = values_of(r, &parts);
                if rv.is_empty() || rv.iter().any(|v| v.is_null()) {
                    nulls += 1;
                }
            }
        }

        let non_null: Vec<&Value> = vals.into_iter().filter(|v| !v.is_null()).collect();
        let (col_type, desc) = if non_null.is_empty() {
            ("null", "null [all null]".to_string())
        } else if non_null.iter().all(|v| matches!(v, Value::Bool(_))) {
            let has_false = non_null.iter().any(|v| matches!(v, Value::Bool(false)));
            let has_true = non_null.iter().any(|v| matches!(v, Value::Bool(true)));
            let mut d = Vec::new();
            if has_false {
                d.push("false");
            }
            if has_true {
                d.push("true");
            }
            ("boolean", format!("[{}]", d.join(", ")))
        } else if non_null.iter().all(|v| is_num(v)) {
            let mut min = non_null[0];
            let mut max = non_null[0];
            for v in &non_null[1..] {
                if num_cmp(v, min) == Some(Ordering::Less) {
                    min = v;
                }
                if num_cmp(v, max) == Some(Ordering::Greater) {
                    max = v;
                }
            }
            let mut seen_ex = HashSet::new();
            let mut examples = Vec::new();
            for v in &non_null {
                let f = fmt_num(v);
                if seen_ex.insert(f.clone()) {
                    examples.push(f);
                    if examples.len() == 3 {
                        break;
                    }
                }
            }
            (
                "number",
                format!(
                    "{}..{} [e.g. {}]",
                    fmt_num(min),
                    fmt_num(max),
                    examples.join(", ")
                ),
            )
        } else {
            let mut seen_ex = HashSet::new();
            let mut distinct: Vec<String> = Vec::new();
            for v in &non_null {
                let s = py_str(v);
                if seen_ex.insert(s.clone()) {
                    distinct.push(s);
                }
            }
            let desc = if distinct.len() <= 30 {
                let mut sorted = distinct.clone();
                sorted.sort();
                py_json_list(&sorted)
            } else if distinct.iter().all(|s| is_iso_ts(s)) {
                let min = distinct.iter().min().cloned().unwrap_or_default();
                let max = distinct.iter().max().cloned().unwrap_or_default();
                format!("{} timestamps, {min}..{max}", distinct.len())
            } else {
                let ex: Vec<String> = distinct.iter().take(3).map(|s| py_json_str(s)).collect();
                format!("{} values [e.g. {}]", distinct.len(), ex.join(", "))
            };
            ("string", desc)
        };
        let mut type_desc = col_type.to_string();
        if nulls > 0 {
            type_desc.push_str(&format!(", nulls: {nulls}"));
        }
        if !in_list && missing > 0 {
            type_desc.push_str(&format!(", missing: {missing}"));
        }
        lines.push(format!("- {col} ({type_desc}): {desc}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_like_python() {
        assert_eq!(py_json_str("a\"b"), "\"a\\\"b\"");
        assert_eq!(py_json_str("é😀"), "\"\\u00e9\\ud83d\\ude00\"");
        assert!(is_iso_ts("2026-11-01T08:00:00Z"));
        assert!(is_iso_ts("2026-11-01T08:00:00.123+02:00"));
        assert!(!is_iso_ts("2026-11-01 08:00:00Z"));
    }
}
