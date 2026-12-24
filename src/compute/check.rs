//! The independent check: a second, deliberately simple evaluator. It shares only the parser with
//! [`run_compute`](super::run_compute): conditions and aggregates are recomputed with plain loops over
//! plain top-level fields. Anything it cannot recompute exactly (nested paths, list fields, group-by,
//! values of mixed types) is "not checked", never "passed".

use super::ast::{AggName, Cond, Head, Op, Query};
use super::exact::{float_int_digits, fsum, py_float, Dec};
use super::{data_rows, is_num, num_cmp, num_f64, py_repr, resolve_query};
use crate::value::Value;
use std::cmp::Ordering;
use std::collections::HashSet;

/// Why a query is outside the simple evaluator.
struct NotCheckable(String);

type C<T> = Result<T, NotCheckable>;

fn nc<T>(why: &str) -> C<T> {
    Err(NotCheckable(why.to_string()))
}

fn flat<'a>(row: &'a Value, path: &[String]) -> C<&'a Value> {
    let (Value::Object(m), [key]) = (row, path) else {
        return nc("nested path");
    };
    let v = m.get(key).unwrap_or(&super::NULL);
    if matches!(v, Value::Array(_) | Value::Object(_)) {
        return nc("list or object field");
    }
    Ok(v)
}

fn same_kind(a: &Value, b: &Value) -> bool {
    (is_num(a) && is_num(b)) || std::mem::discriminant(a) == std::mem::discriminant(b)
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        _ if is_num(a) && is_num(b) => num_cmp(a, b) == Some(Ordering::Equal),
        _ => false,
    }
}

fn holds(c: &Cond, row: &Value) -> C<bool> {
    Ok(match c {
        Cond::And(a, b) => holds(a, row)? && holds(b, row)?,
        Cond::Or(a, b) => holds(a, row)? || holds(b, row)?,
        Cond::Not(a) => !holds(a, row)?,
        Cond::IsNull(p) => flat(row, p)?.is_null(),
        Cond::IsNotNull(p) => !flat(row, p)?.is_null(),
        Cond::IsMissing(p) | Cond::IsPresent(p) => {
            let (Value::Object(m), [key]) = (row, p.as_slice()) else {
                return nc("nested path");
            };
            m.contains_key(key) == matches!(c, Cond::IsPresent(_))
        }
        Cond::In(p, targets) => {
            let v = flat(row, p)?;
            if v.is_null() {
                return Ok(false);
            }
            for t in targets {
                if !t.is_null() && !same_kind(v, t) {
                    return nc("mixed types");
                }
                if equal(v, t) {
                    return Ok(true);
                }
            }
            false
        }
        Cond::Compare(p, op, t) => {
            let v = flat(row, p)?;
            if v.is_null() || t.is_null() {
                let both = v.is_null() && t.is_null();
                return Ok(match op {
                    Op::Eq => both,
                    Op::Ne => !both,
                    _ => false,
                });
            }
            if !same_kind(v, t) || (matches!(v, Value::Bool(_)) && !matches!(op, Op::Eq | Op::Ne)) {
                return nc("mixed types");
            }
            let ord = match (v, t) {
                (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
                (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
                _ => num_cmp(v, t),
            };
            match ord {
                None => *op == Op::Ne,
                Some(o) => match op {
                    Op::Eq => o == Ordering::Equal,
                    Op::Ne => o != Ordering::Equal,
                    Op::Lt => o == Ordering::Less,
                    Op::Le => o != Ordering::Greater,
                    Op::Gt => o == Ordering::Greater,
                    Op::Ge => o != Ordering::Less,
                },
            }
        }
    })
}

fn is_whole(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::BigInt(_) => true,
        Value::Float(f) => f.fract() == 0.0,
        _ => false,
    }
}

fn recompute(q: &Query, data: &[Value]) -> C<Value> {
    let agg = match &q.head {
        Head::Ratio(r) => {
            let num = recompute(&r.num, data)?;
            let den = match &r.den {
                Some(d) => recompute(d, data)?,
                None => Value::Int(data.len() as i64),
            };
            if !is_num(&num) || !is_num(&den) || num_f64(&den) == 0.0 {
                return nc("ratio part is not a number");
            }
            let scale = if r.percent { 100.0 } else { 1.0 };
            return Ok(Value::Float(num_f64(&num) / num_f64(&den) * scale));
        }
        Head::GroupBy(_) => return nc("group-by"),
        Head::Agg(a) => a,
    };
    let mut rows = Vec::new();
    for r in data {
        if q.cond.as_ref().map_or(Ok(true), |c| holds(c, r))? {
            rows.push(r);
        }
    }
    if agg.name == AggName::Count {
        return Ok(Value::Int(rows.len() as i64));
    }
    let path = agg.path.as_deref().unwrap_or(&[]);
    let mut values = Vec::new();
    for r in rows {
        let v = flat(r, path)?;
        if !v.is_null() {
            values.push(v);
        }
    }
    if agg.name == AggName::CountDistinct {
        if values.iter().any(|v| matches!(v, Value::Bool(_))) && values.iter().any(|v| is_num(v)) {
            return nc("mixed types");
        }
        let keys: HashSet<String> = values
            .iter()
            .map(|v| match v {
                _ if is_num(v) => {
                    let f = num_f64(v);
                    format!("n:{}", py_float(if f == 0.0 { 0.0 } else { f }))
                }
                Value::Bool(b) => format!("bool:{b}"),
                Value::String(s) => format!("str:{s}"),
                _ => String::new(),
            })
            .collect();
        return Ok(Value::Int(keys.len() as i64));
    }
    let min_max = matches!(agg.name, AggName::Min | AggName::Max);
    if min_max && !values.is_empty() && values.iter().all(|v| matches!(v, Value::String(_))) {
        let mut best = values[0];
        for v in &values[1..] {
            let (Value::String(a), Value::String(b)) = (v, best) else {
                continue;
            };
            if (agg.name == AggName::Min && a < b) || (agg.name == AggName::Max && a > b) {
                best = v;
            }
        }
        return Ok(best.clone());
    }
    if values.iter().any(|v| !is_num(v)) {
        return nc("non-numeric values");
    }
    if values
        .iter()
        .any(|v| !num_f64(v).is_finite() && matches!(v, Value::Float(_)))
    {
        return nc("value out of range");
    }
    if agg.name == AggName::Sum {
        if values.iter().all(|v| is_whole(v)) {
            // whole numbers are recounted exactly (a float as the integer it prints as), so a total
            // past 2^53 cannot agree with a rounded one
            let mut total = Dec::default();
            for v in &values {
                if let Some(d) = Dec::from_value(v) {
                    total.add(&d);
                }
            }
            return Ok(super::exact::int_value(&total.plain()));
        }
        return Ok(match decimal_total_as_written(&values) {
            Some((total, scale)) => decimal_text(total, scale),
            None => Value::Float(fsum(values.iter().map(|v| num_f64(v)))),
        });
    }
    if values.is_empty() {
        return Ok(Value::Null);
    }
    let n = values.len() as f64;
    Ok(match agg.name {
        AggName::Avg => {
            let exact = decimal_total_as_written(&values)
                .map(|(total, scale)| num_f64(&decimal_text(total, scale)))
                .filter(|t| t.is_finite());
            match exact {
                Some(t) => Value::Float(t / n),
                None => Value::Float(fsum(values.iter().map(|v| num_f64(v) / n))), // divide first: no overflow
            }
        }
        AggName::Min | AggName::Max => {
            let want = if agg.name == AggName::Min {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            let mut best = values[0];
            for v in &values[1..] {
                if num_cmp(v, best) == Some(want) {
                    best = v;
                }
            }
            best.clone()
        }
        AggName::Median => {
            let mut s = values.clone();
            s.sort_by(|a, b| num_cmp(a, b).unwrap_or(Ordering::Equal));
            let m = s.len() / 2;
            if s.len() % 2 == 1 {
                s[m].clone()
            } else {
                Value::Float((num_f64(s[m - 1]) + num_f64(s[m])) / 2.0)
            }
        }
        _ => return nc(agg.name.as_str()),
    })
}

/// The decimal total of numbers as written (1e14 + 0.001 - 1e14 is 0.001), as digits and a scale.
/// `None` when a value is too small (scale past 40) or the total leaves the i128 range.
fn decimal_total_as_written(values: &[&Value]) -> Option<(i128, u32)> {
    let (mut total, mut scale) = (0i128, 0u32);
    for v in values {
        let text = match v {
            Value::Float(f) => format!("{f:e}"),
            Value::Int(i) => i.to_string(),
            Value::BigInt(s) => s.clone(),
            _ => return None,
        };
        let (mantissa, exp) = text.split_once('e').unwrap_or((&text, "0"));
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let s = frac.len() as i64 - exp.parse::<i64>().ok()?;
        if s > 40 {
            return None;
        }
        let mut digits: i128 = format!("{int}{frac}").parse().ok()?;
        let s = if s < 0 {
            digits = digits.checked_mul(10i128.checked_pow((-s) as u32)?)?;
            0
        } else {
            s as u32
        };
        if s > scale {
            total = total.checked_mul(10i128.checked_pow(s - scale)?)?;
            scale = s;
        }
        total = total.checked_add(digits.checked_mul(10i128.checked_pow(scale - s)?)?)?;
    }
    Some((total, scale))
}

/// digits × 10^-scale as a number: a float when one holds it exactly, else its decimal text.
fn decimal_text(total: i128, scale: u32) -> Value {
    let digits = format!(
        "{:0>width$}",
        total.unsigned_abs(),
        width = scale as usize + 1
    );
    let (int, frac) = digits.split_at(digits.len() - scale as usize);
    let frac = frac.trim_end_matches('0');
    let sign = if total < 0 { "-" } else { "" };
    let text = if frac.is_empty() {
        format!("{sign}{int}")
    } else {
        format!("{sign}{int}.{frac}")
    };
    match text.parse::<f64>() {
        Ok(f) if py_float(f) == text || format!("{f}") == text => Value::Float(f),
        _ => Value::String(text),
    }
}

fn int_text(v: &Value) -> Option<String> {
    match v {
        Value::Int(i) => Some(i.to_string()),
        Value::BigInt(s) => Some(s.clone()),
        _ => None,
    }
}

fn normalize_int(text: &str) -> String {
    let (neg, d) = text.strip_prefix('-').map_or((false, text), |d| (true, d));
    let d = d.trim_start_matches('0');
    match (neg, d.is_empty()) {
        (_, true) => "0".to_string(),
        (true, false) => format!("-{d}"),
        (false, false) => d.to_string(),
    }
}

fn is_whole_text(t: &str) -> bool {
    let d = t.strip_prefix('-').unwrap_or(t);
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
}

fn is_decimal_text(t: &str) -> bool {
    let d = t.strip_prefix('-').unwrap_or(t);
    match d.split_once('.') {
        Some((a, b)) => is_whole_text(a) && is_whole_text(b),
        None => is_whole_text(d),
    }
}

/// The exact integer a whole number holds.
fn whole_text(v: &Value) -> Option<String> {
    match v {
        Value::Float(f) if f.is_finite() && f.fract() == 0.0 => Some(float_int_digits(*f)),
        other => int_text(other),
    }
}

const TWO_53: f64 = 9_007_199_254_740_992.0;

fn close(a: &Value, b: &Value) -> bool {
    if a.is_null() || b.is_null() {
        return a.is_null() && b.is_null();
    }
    let (fa, fb);
    match (a, b) {
        (Value::String(x), Value::String(y)) => return x == y,
        (Value::String(text), num) | (num, Value::String(text)) => {
            // an exact total given as digits against a number: whole numbers must match exactly
            if is_whole_text(text) {
                return whole_text(num).is_some_and(|w| w == normalize_int(text));
            }
            if !is_decimal_text(text) {
                return false;
            }
            fa = text.parse::<f64>().unwrap_or(f64::NAN);
            fb = num_f64(num);
            return (fa - fb).abs() <= 1e-9 * 1f64.max(fa.abs()).max(fb.abs());
        }
        _ => {}
    }
    if let (Some(x), Some(y)) = (int_text(a), int_text(b)) {
        return x == y; // whole numbers: exact, so a rounded total is a mismatch
    }
    fa = num_f64(a);
    fb = num_f64(b);
    let a_int = int_text(a).is_some();
    let b_int = int_text(b).is_some();
    if a_int != b_int && (fa.abs() > TWO_53 || fb.abs() > TWO_53) {
        let (x, y) = if a_int { (a, b) } else { (b, a) };
        return whole_text(y).is_some_and(|w| Some(w) == int_text(x));
    }
    (fa - fb).abs() <= 1e-9 * 1f64.max(fa.abs()).max(fb.abs())
}

/// Recomputes `expr` over `data` independently of [`run_compute`](super::run_compute) and compares
/// the result with `value`.
///
/// Returns `"passed"`, `"mismatch: ..."` or `"not checked: <reason>"` (for queries outside the simple
/// evaluator: nested paths, list fields, group-by, mixed types). Sums are recounted exactly (decimals
/// as written), so a rounded total is a mismatch.
pub fn verify_result(expr: &str, data: &Value, value: &Value) -> String {
    let Some(rows) = data_rows(data) else {
        return "not checked: data is not a list of records".to_string();
    };
    let mut q = match super::ast::parse_expression(expr) {
        Ok(q) => q,
        Err(_) => return "not checked: ParseError".to_string(),
    };
    resolve_query(&mut q, rows);
    let expected = match recompute(&q, rows) {
        Ok(v) => v,
        Err(NotCheckable(why)) => return format!("not checked: {why}"),
    };
    if matches!(value, Value::Bool(_) | Value::Array(_) | Value::Object(_)) {
        return "not checked: non-numeric result".to_string();
    }
    if close(value, &expected) {
        "passed".to_string()
    } else {
        format!(
            "mismatch: compute={}, recount={}",
            py_repr(value),
            py_repr(&expected)
        )
    }
}
