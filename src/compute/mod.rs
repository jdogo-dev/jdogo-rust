//! Compute mode: a model writes a small query expression instead of an answer, and this module runs it
//! over the data exactly (spec section 4). Model text is parsed by a fixed grammar, never executed.
//!
//! ```
//! use jdogo::{compute, jdogo};
//!
//! let rows = jdogo!([{"v": 0.1}, {"v": 0.2}, {"v": 5}]);
//! let r = compute::run_compute("sum(v) where v < 1", &rows);
//! assert!(r.ok);
//! assert_eq!(r.value, jdogo::Value::Float(0.3));
//! assert_eq!(compute::verify_result("sum(v) where v < 1", &rows, &r.value), "passed");
//! ```
//!
//! The Rust SDK has no model client, so there is no `ask`: build the prompt with
//! [`format_compute_prompt`] (or [`format_full_compute_prompt`], with the data itself) or
//! [`format_routing_prompt`], send it with any client, read the reply
//! with [`parse_compute_answer`], run it with [`run_compute`] and check it with [`verify_result`].

mod ast;
mod card;
mod check;
mod exact;
mod full;

use crate::value::{Map, Value};
use ast::{Agg, AggName, Cond, GroupBy, Head, Op, Query, Ratio};
use exact::{float_int_digits, py_float, Dec};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub use card::schema_card;
pub use check::verify_result;
pub use full::format_full_compute_prompt;

/// The instruction for a compute prompt: the model answers with one expression.
pub const COMPUTE_INSTRUCTION: &str = concat!(
    "Write a query expression to answer the question: count | count distinct(col) | sum(col) | avg(col) | min(col) | max(col) | [top|bottom] group by col with count|sum(col)|avg(col).\n",
    "Operators: = != < <= > >= in [..] and or not. is null (null or missing) / is not null / is missing (no such field) / is present (field there, even if null)\n",
    "min(col) and max(col) also work on text and timestamps. Nested fields: write customer.city.\n",
    "For lists items[], write items.sku or items.length. Use double quotes for strings.\n",
    "Examples:\n",
    "  count where status = \"SHIPPED\"\n",
    "  count distinct(city)\n",
    "  group by team with sum(points)\n",
    "  count where items.length >= 3\n",
    "Always answer with an expression, even when the schema already shows the number.\n",
    "Answer with one line: the expression only."
);

/// The instruction for a routing prompt: an expression, or `NEED_ROWS` when the grammar cannot answer.
pub const COMPUTE_ROUTING_INSTRUCTION: &str = concat!(
    "Write a query expression to answer the question: count | count distinct(col) | sum(col) | avg(col) | min(col) | max(col).\n",
    "Operators: = != < <= > >= in [..] and or not. is null (null or missing) / is not null / is missing (no such field) / is present (field there, even if null)\n",
    "min(col) and max(col) also work on text and timestamps. Nested fields: write customer.city.\n",
    "For lists items[], write items.sku or items.length. Use double quotes for strings.\n",
    "Examples:\n",
    "  count where status = \"SHIPPED\"\n",
    "  count distinct(city)\n",
    "  count where items.length >= 3\n",
    "If the question asks to list records, retrieve specific fields, look up an entity, or perform operations not supported by the grammar (such as group-by, percentage/ratios, or row arithmetic like price * qty), answer: NEED_ROWS.\n",
    "Always answer with an expression when the grammar can express the question, even when the schema already shows the number.\n",
    "Answer with one line: the expression only, or NEED_ROWS."
);

/// The most rows [`run_compute`] accepts.
pub const MAX_DATASET_ROWS: usize = 1_000_000;

/// The most row references a result carries.
pub const ROW_REFS_CAP: usize = 1000;

/// The result of [`run_compute`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ComputeResult {
    /// Whether the expression parsed and ran.
    pub ok: bool,
    /// The answer: a number, text (min / max of text, or an exact total no float holds, as digits), a
    /// group key, a list of group keys, or null (no values). Null when `ok` is false.
    ///
    /// `sum` adds each value as the decimal it is written as: 0.1 + 0.2 is 0.3, and whole totals past
    /// 2^53 stay exact ([`Value::Int`] or [`Value::BigInt`]). A total no float holds exactly that is
    /// not whole comes back as its digits in a [`Value::String`], such as `"10000000000000000.5"`.
    pub value: Value,
    /// How many rows passed the filter.
    pub matched_rows: usize,
    /// With [`run_compute_with_refs`]: the ID (or else the index) of up to [`ROW_REFS_CAP`] rows that
    /// passed the filter.
    pub row_refs: Vec<Value>,
    /// Whether more rows matched than `row_refs` holds.
    pub row_refs_capped: bool,
    /// Why the expression failed, when `ok` is false.
    pub error: Option<String>,
}

impl ComputeResult {
    fn success(value: Value, matched_rows: usize, row_refs: Vec<Value>, capped: bool) -> Self {
        ComputeResult {
            ok: true,
            value,
            matched_rows,
            row_refs,
            row_refs_capped: capped,
            error: None,
        }
    }

    fn fail(error: impl Into<String>) -> Self {
        ComputeResult {
            ok: false,
            value: Value::Null,
            matched_rows: 0,
            row_refs: Vec::new(),
            row_refs_capped: false,
            error: Some(error.into()),
        }
    }
}

type R<T> = Result<T, String>;

static NULL: Value = Value::Null;

// ------------------------------------------------------------------ value helpers

pub(crate) fn is_num(v: &Value) -> bool {
    matches!(v, Value::Int(_) | Value::BigInt(_) | Value::Float(_))
}

pub(crate) fn num_f64(v: &Value) -> f64 {
    match v {
        Value::Int(i) => *i as f64,
        Value::BigInt(s) => s.parse().unwrap_or(f64::NAN),
        Value::Float(f) => *f,
        _ => f64::NAN,
    }
}

fn int_float_cmp(i: i64, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f >= 9.223_372_036_854_776e18 {
        return Some(Ordering::Less);
    }
    if f < -9.223_372_036_854_776e18 {
        return Some(Ordering::Greater);
    }
    let t = f.trunc();
    match i.cmp(&(t as i64)) {
        Ordering::Equal => 0.0f64.partial_cmp(&(f - t)),
        o => Some(o),
    }
}

fn bigint_cmp(a: &str, b: &str) -> Ordering {
    let (an, ad) = a.strip_prefix('-').map_or((false, a), |d| (true, d));
    let (bn, bd) = b.strip_prefix('-').map_or((false, b), |d| (true, d));
    match (an, bn) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        _ => {
            let m = ad.len().cmp(&bd.len()).then_with(|| ad.cmp(bd));
            if an {
                m.reverse()
            } else {
                m
            }
        }
    }
}

/// Compares two numbers (exactly for integers).
pub(crate) fn num_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Value::Int(i), Value::Float(f)) => int_float_cmp(*i, *f),
        (Value::Float(f), Value::Int(i)) => int_float_cmp(*i, *f).map(Ordering::reverse),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y),
        (Value::BigInt(x), Value::BigInt(y)) => Some(bigint_cmp(x, y)),
        (Value::BigInt(x), Value::Int(y)) => Some(bigint_cmp(x, &y.to_string())),
        (Value::Int(x), Value::BigInt(y)) => Some(bigint_cmp(&x.to_string(), y)),
        _ => num_f64(a).partial_cmp(&num_f64(b)),
    }
}

/// The Python type name of a value, for error messages shared with the other SDKs.
pub(crate) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Int(_) | Value::BigInt(_) => "int",
        Value::Float(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        other => py_str(other),
    }
}

/// A value as Python's `str()` prints it (the text the shared vectors expect).
pub(crate) fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(s) => s.clone(),
        Value::Float(f) => py_float(*f),
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            let items: Vec<String> = a.iter().map(py_repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(m) => {
            let items: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("'{k}': {}", py_repr(v)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

fn is_len_word(s: &str) -> bool {
    let l = s.to_lowercase();
    l == "length" || l == "size"
}

// ------------------------------------------------------------------ paths

/// Completes a leaf name that is not a top-level column but sits under exactly one nested object or
/// list (`city` for `customer.city`).
fn resolve_path(path: &mut Vec<String>, rows: &[Value]) {
    if path.is_empty() || rows.is_empty() {
        return;
    }
    let head = path[0].clone();
    let sample: Vec<&Map> = rows.iter().take(200).filter_map(Value::as_object).collect();
    if sample.iter().any(|r| r.contains_key(&head)) || is_len_word(&head) {
        return;
    }
    let mut parents: Vec<&str> = Vec::new();
    for r in &sample {
        for (k, v) in r.iter() {
            let has = match v {
                Value::Object(m) => m.contains_key(&head),
                Value::Array(items) => items
                    .iter()
                    .any(|i| i.as_object().is_some_and(|m| m.contains_key(&head))),
                _ => false,
            };
            if has && !parents.contains(&k) {
                parents.push(k);
            }
        }
    }
    if parents.len() == 1 {
        path.insert(0, parents[0].to_string());
    }
}

fn resolve_query(q: &mut Query, rows: &[Value]) {
    match &mut q.head {
        Head::Agg(a) => resolve_agg(a, rows),
        Head::GroupBy(g) => {
            resolve_path(&mut g.group_path, rows);
            resolve_agg(&mut g.agg, rows);
        }
        Head::Ratio(r) => {
            resolve_query(&mut r.num, rows);
            if let Some(d) = &mut r.den {
                resolve_query(d, rows);
            }
        }
    }
    if let Some(c) = &mut q.cond {
        for p in c.paths_mut() {
            resolve_path(p, rows);
        }
    }
}

fn resolve_agg(a: &mut Agg, rows: &[Value]) {
    if let Some(p) = &mut a.path {
        resolve_path(p, rows);
    }
}

fn validate_path(path: &[String], rows: &[Value]) -> R<()> {
    if path.is_empty() || rows.is_empty() {
        return Ok(());
    }
    let mut level: Vec<&Value> = rows.iter().collect();
    for curr in path {
        let mut next = Vec::new();
        let mut found = false;
        for obj in level {
            match obj {
                Value::Object(m) => {
                    if let Some(v) = m.get(curr) {
                        found = true;
                        next.push(v);
                    }
                }
                Value::Array(items) => {
                    if is_len_word(curr) {
                        found = true;
                    }
                    for item in items {
                        if let Some(v) = item.as_object().and_then(|m| m.get(curr)) {
                            found = true;
                            next.push(v);
                        }
                    }
                }
                _ => {}
            }
        }
        if !found {
            return Err(format!("Unknown column '{curr}'"));
        }
        level = next;
    }
    Ok(())
}

/// The leaf values a path leads to; a missing key is one null.
fn path_values<'a>(obj: &'a Value, path: &[String]) -> R<Vec<Cow<'a, Value>>> {
    if obj.is_null() {
        return Ok(vec![Cow::Borrowed(&NULL)]);
    }
    let Some((curr, rest)) = path.split_first() else {
        return Ok(vec![Cow::Borrowed(obj)]);
    };
    match obj {
        Value::Object(m) => match m.get(curr) {
            None => Ok(vec![Cow::Borrowed(&NULL)]),
            Some(v) if rest.is_empty() => Ok(vec![Cow::Borrowed(v)]),
            Some(v) => path_values(v, rest),
        },
        Value::Array(items) => {
            let first_has = items
                .first()
                .and_then(Value::as_object)
                .is_some_and(|m| m.contains_key(curr));
            if rest.is_empty() && is_len_word(curr) && !first_has {
                return Ok(vec![Cow::Owned(Value::Int(items.len() as i64))]);
            }
            let mut out = Vec::new();
            for item in items {
                out.extend(path_values(item, path)?);
            }
            Ok(out)
        }
        other => Err(format!(
            "Cannot traverse path '{curr}' on non-object {}",
            type_name(other)
        )),
    }
}

/// For each place the path leads to, whether its last field is there (null counts as there).
pub(crate) fn field_present(obj: &Value, path: &[String]) -> Vec<bool> {
    let Some((first, rest)) = path.split_first() else {
        return vec![true];
    };
    match obj {
        Value::Array(items) => items.iter().flat_map(|i| field_present(i, path)).collect(),
        Value::Object(m) => match m.get(first) {
            None => vec![false],
            Some(_) if rest.is_empty() => vec![true],
            Some(Value::Null) => vec![false],
            Some(next) => field_present(next, rest),
        },
        _ => vec![false],
    }
}

// ------------------------------------------------------------------ conditions

fn compare_values(a: &Value, op: Op, b: &Value) -> R<bool> {
    if a.is_null() || b.is_null() {
        return Ok(match op {
            Op::Eq => a.is_null() && b.is_null(),
            Op::Ne => !(a.is_null() && b.is_null()),
            _ => false,
        });
    }
    let (an, bn) = (is_num(a), is_num(b));
    if an != bn {
        return Err(format!(
            "Type mismatch: cannot compare {} with {}",
            type_name(a),
            type_name(b)
        ));
    }
    if let (Value::Bool(x), Value::Bool(y)) = (a, b) {
        return match op {
            Op::Eq => Ok(x == y),
            Op::Ne => Ok(x != y),
            _ => Err(format!(
                "Unsupported operator '{}' for booleans",
                op.as_str()
            )),
        };
    }
    if matches!(a, Value::Bool(_)) || matches!(b, Value::Bool(_)) {
        return Err(format!(
            "Type mismatch: cannot compare boolean with {}",
            type_name(b)
        ));
    }
    let ord = match (a, b) {
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        _ if an && bn => num_cmp(a, b),
        _ => {
            return Err(format!(
                "Unsupported comparison between {} and {}",
                type_name(a),
                type_name(b)
            ))
        }
    };
    Ok(match ord {
        None => op == Op::Ne,
        Some(o) => match op {
            Op::Eq => o == Ordering::Equal,
            Op::Ne => o != Ordering::Equal,
            Op::Lt => o == Ordering::Less,
            Op::Le => o != Ordering::Greater,
            Op::Gt => o == Ordering::Greater,
            Op::Ge => o != Ordering::Less,
        },
    })
}

fn flatten_and<'a>(c: &'a Cond, out: &mut Vec<&'a Cond>) {
    if let Cond::And(a, b) = c {
        flatten_and(a, out);
        flatten_and(b, out);
    } else {
        out.push(c);
    }
}

fn is_item_cond(c: &Cond, list_name: &str) -> bool {
    let paths = c.paths();
    !paths.is_empty()
        && paths.iter().all(|p| {
            p[0] == list_name
                && p.len() >= 2
                && !(p.len() == 2 && (p[1] == "length" || p[1] == "size"))
        })
}

fn sub_env(key: &str, item: &Value) -> Value {
    let mut m = Map::new();
    m.insert(key, Value::Array(vec![item.clone()]));
    Value::Object(m)
}

fn eval_cond(cond: &Cond, row: &Value) -> R<bool> {
    match cond {
        Cond::Or(a, b) => Ok(eval_cond(a, row)? || eval_cond(b, row)?),
        Cond::And(_, _) => {
            let mut conjuncts = Vec::new();
            flatten_and(cond, &mut conjuncts);
            let mut handled = vec![false; conjuncts.len()];
            if let Value::Object(m) = row {
                for (lk, v) in m.iter() {
                    let Value::Array(items) = v else { continue };
                    let idx: Vec<usize> = (0..conjuncts.len())
                        .filter(|&i| is_item_cond(conjuncts[i], lk))
                        .collect();
                    if idx.len() > 1 {
                        let mut matched = false;
                        for item in items {
                            let env = sub_env(lk, item);
                            let mut all = true;
                            for &i in &idx {
                                if !eval_cond(conjuncts[i], &env)? {
                                    all = false;
                                    break;
                                }
                            }
                            if all {
                                matched = true;
                                break;
                            }
                        }
                        if !matched {
                            return Ok(false);
                        }
                        for i in idx {
                            handled[i] = true;
                        }
                    }
                }
            }
            for (i, c) in conjuncts.iter().enumerate() {
                if !handled[i] && !eval_cond(c, row)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Cond::Not(c) => Ok(!eval_cond(c, row)?),
        Cond::Compare(p, op, value) => {
            for v in path_values(row, p)? {
                if compare_values(&v, *op, value)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Cond::In(p, targets) => {
            for v in path_values(row, p)? {
                if v.is_null() {
                    continue;
                }
                for t in targets {
                    if compare_values(&v, Op::Eq, t)? {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        }
        Cond::IsNull(p) => Ok(path_values(row, p)?.iter().any(|v| v.is_null())),
        Cond::IsNotNull(p) => Ok(path_values(row, p)?.iter().any(|v| !v.is_null())),
        Cond::IsMissing(p) => Ok(!field_present(row, p).into_iter().any(|b| b)),
        Cond::IsPresent(p) => Ok(field_present(row, p).into_iter().any(|b| b)),
    }
}

/// The values of an aggregate in one row. When the path starts with a list field, only the list items
/// that pass the item-level conditions count.
fn aggregate_values<'a>(
    row: &'a Value,
    path: &[String],
    cond: Option<&Cond>,
) -> R<Vec<Cow<'a, Value>>> {
    let top = &path[0];
    if let Some(Value::Array(items)) = row.as_object().and_then(|m| m.get(top)) {
        let mut out = Vec::new();
        for item in items {
            let matches = match cond {
                Some(c) => eval_cond(c, &sub_env(top, item)).unwrap_or(true),
                None => true,
            };
            if matches {
                out.extend(path_values(item, &path[1..])?);
            }
        }
        return Ok(out);
    }
    path_values(row, path)
}

// ------------------------------------------------------------------ ids

/// The top-level column whose values identify each row: named `id`, `*_id` or `*Id`, never empty, all
/// different. `None` when there is none.
pub fn find_id_column(data: &Value) -> Option<String> {
    find_id_column_rows(data.as_array()?)
}

// ------------------------------------------------------------------ exact sums

/// The sum of numbers, each added as the decimal it is written as.
fn exact_sum(values: &[Cow<'_, Value>]) -> Value {
    if values.iter().all(|v| matches!(**v, Value::Int(_))) {
        let mut total: i128 = 0;
        let mut fits = true;
        for v in values {
            if let Value::Int(i) = **v {
                match total.checked_add(i128::from(i)) {
                    Some(t) => total = t,
                    None => {
                        fits = false;
                        break;
                    }
                }
            }
        }
        if fits {
            return exact::int_value(&total.to_string());
        }
    }
    let total = dec_total(values);
    if values
        .iter()
        .all(|v| matches!(**v, Value::Int(_) | Value::BigInt(_)))
    {
        return exact::int_value(&total.plain());
    }
    let f = total.to_f64();
    if total.equals_f64(f) {
        return Value::Float(f);
    }
    if total.is_whole() {
        return exact::int_value(&total.plain());
    }
    Value::String(total.plain())
}

fn dec_total(values: &[Cow<'_, Value>]) -> Dec {
    let mut total = Dec::default();
    for v in values {
        if let Some(d) = Dec::from_value(v) {
            total.add(&d);
        }
    }
    total
}

// ------------------------------------------------------------------ running

fn data_rows(data: &Value) -> Option<&[Value]> {
    match data {
        Value::Array(a) => Some(a),
        Value::Object(_) => Some(std::slice::from_ref(data)),
        _ => None,
    }
}

/// Parses `expr` and runs it over `data` (a list of records, or one record). Never panics on model
/// text: a bad expression gives `ok: false` and an error.
pub fn run_compute(expr: &str, data: &Value) -> ComputeResult {
    run_compute_with_refs(expr, data, false)
}

/// [`run_compute`], also filling `row_refs` when `with_refs` is true. Finding the ID column costs a
/// pass over the data, so plain [`run_compute`] skips it.
pub fn run_compute_with_refs(expr: &str, data: &Value, with_refs: bool) -> ComputeResult {
    let Some(rows) = data_rows(data) else {
        return ComputeResult::fail("Data must be a list of records");
    };
    if rows.len() > MAX_DATASET_ROWS {
        return ComputeResult::fail("Dataset exceeds maximum limit of 1,000,000 rows");
    }
    if expr.chars().count() > ast::MAX_EXPRESSION {
        return ComputeResult::fail("Expression too long");
    }
    let mut query = match ast::parse_expression(expr) {
        Ok(q) => q,
        Err(e) if e == "Expression too long" || e == "Expression nested too deeply" => {
            return ComputeResult::fail(e)
        }
        Err(e) => return ComputeResult::fail(format!("Parse error: {e}")),
    };
    resolve_query(&mut query, rows);
    evaluate(&query, rows, with_refs)
}

fn evaluate(query: &Query, data: &[Value], with_refs: bool) -> ComputeResult {
    if let Head::Ratio(r) = &query.head {
        return evaluate_ratio(r, data, with_refs);
    }
    match evaluate_inner(query, data, with_refs) {
        Ok(r) => r,
        Err(e) => ComputeResult::fail(e),
    }
}

fn evaluate_inner(query: &Query, data: &[Value], with_refs: bool) -> R<ComputeResult> {
    let cond = query.cond.as_ref();
    if data.is_empty() {
        return Ok(match &query.head {
            Head::Agg(a) => match a.name {
                AggName::Count | AggName::CountDistinct | AggName::Sum => {
                    ComputeResult::success(Value::Int(0), 0, Vec::new(), false)
                }
                _ => ComputeResult::success(Value::Null, 0, Vec::new(), false),
            },
            Head::GroupBy(g) => {
                let many = g.rank_all || g.having.is_some() || g.limit.unwrap_or(1) > 1;
                let v = if many {
                    Value::Array(Vec::new())
                } else {
                    Value::Null
                };
                ComputeResult::success(v, 0, Vec::new(), false)
            }
            Head::Ratio(_) => unreachable!("ratio is evaluated separately"),
        });
    }

    let mut paths: Vec<&Vec<String>> = Vec::new();
    match &query.head {
        Head::GroupBy(g) => {
            paths.push(&g.group_path);
            if let Some(p) = &g.agg.path {
                paths.push(p);
            }
        }
        Head::Agg(a) => {
            if let Some(p) = &a.path {
                paths.push(p);
            }
        }
        Head::Ratio(_) => {}
    }
    if let Some(c) = cond {
        paths.extend(c.paths());
    }
    for p in paths {
        validate_path(p, data)?;
    }

    let matching: Vec<&Value> = match cond {
        None => data.iter().collect(),
        Some(c) => {
            let mut out = Vec::new();
            for row in data {
                if eval_cond(c, row)? {
                    out.push(row);
                }
            }
            out
        }
    };
    let matched = matching.len();
    let mut refs = Vec::new();
    if with_refs {
        let id_col = find_id_column_rows(data);
        for (idx, row) in data.iter().enumerate() {
            if refs.len() >= ROW_REFS_CAP {
                break;
            }
            let passes = match cond {
                None => true,
                Some(c) => eval_cond(c, row)?,
            };
            if passes {
                let id = id_col
                    .as_deref()
                    .and_then(|c| row.as_object().and_then(|m| m.get(c)));
                refs.push(match id {
                    Some(v) => v.clone(),
                    None => Value::Int(idx as i64),
                });
            }
        }
    }
    let capped = with_refs && matched > ROW_REFS_CAP;
    let done = |v: Value| Ok(ComputeResult::success(v, matched, refs.clone(), capped));

    let agg = match &query.head {
        Head::GroupBy(g) => return evaluate_group(g, cond, &matching, matched, refs, capped),
        Head::Agg(a) => a,
        Head::Ratio(_) => unreachable!("ratio is evaluated separately"),
    };
    let name = agg.name.as_str();
    if agg.name == AggName::Count {
        return done(Value::Int(matched as i64));
    }
    let Some(path) = &agg.path else {
        return Ok(ComputeResult::fail(format!(
            "Aggregate '{name}' requires path"
        )));
    };
    if agg.name == AggName::CountDistinct {
        let mut unique = HashSet::new();
        for r in &matching {
            for v in aggregate_values(r, path, cond)? {
                if !v.is_null() {
                    unique.insert(distinct_key(&v)?);
                }
            }
        }
        return done(Value::Int(unique.len() as i64));
    }

    let min_max = matches!(agg.name, AggName::Min | AggName::Max);
    let mut values: Vec<Cow<'_, Value>> = Vec::new();
    for r in &matching {
        for v in aggregate_values(r, path, cond)? {
            if v.is_null() {
                continue;
            }
            if matches!(*v, Value::String(_)) && min_max {
                values.push(v);
                continue;
            }
            if !is_num(&v) {
                return Ok(ComputeResult::fail(format!(
                    "Non-numeric value in {name}: {}",
                    py_str(&v)
                )));
            }
            values.push(v);
        }
    }
    let n_text = values
        .iter()
        .filter(|v| matches!(***v, Value::String(_)))
        .count();
    if min_max && n_text > 0 && n_text < values.len() {
        return Ok(ComputeResult::fail(format!(
            "Mixed text and numbers in {name}"
        )));
    }
    if values
        .iter()
        .any(|v| matches!(**v, Value::Float(f) if !f.is_finite()))
    {
        return Ok(ComputeResult::fail(format!(
            "Value out of range in {name}: a value is not a finite number"
        )));
    }
    if agg.name == AggName::Sum {
        let v = if values.is_empty() {
            Value::Int(0)
        } else {
            exact_sum(&values)
        };
        return done(v);
    }
    if values.is_empty() {
        return done(Value::Null);
    }
    match agg.name {
        AggName::Avg => {
            let avg = dec_total(&values).div_to_f64(values.len() as u64);
            if !avg.is_finite() {
                return Ok(ComputeResult::fail(
                    "Value out of range in avg: the result is not a finite number",
                ));
            }
            done(Value::Float(avg))
        }
        AggName::Min | AggName::Max => {
            let want = if agg.name == AggName::Min {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            let mut best = &values[0];
            for v in &values[1..] {
                if value_cmp(v, best) == Some(want) {
                    best = v;
                }
            }
            done(best.clone().into_owned())
        }
        AggName::Median => {
            let mut ordered: Vec<&Value> = values.iter().map(|v| &**v).collect();
            ordered.sort_by(|a, b| num_cmp(a, b).unwrap_or(Ordering::Equal));
            let mid = ordered.len() / 2;
            if ordered.len() % 2 == 1 {
                done(ordered[mid].clone())
            } else {
                done(Value::Float(
                    num_f64(ordered[mid - 1]) / 2.0 + num_f64(ordered[mid]) / 2.0,
                ))
            }
        }
        _ => Ok(ComputeResult::fail(format!("Unknown aggregate {name}"))),
    }
}

fn find_id_column_rows(rows: &[Value]) -> Option<String> {
    let first = rows.first()?.as_object()?;
    for c in first.keys() {
        let lower = c.to_lowercase();
        if !(lower == "id" || lower.ends_with("_id") || c.ends_with("Id")) {
            continue;
        }
        let mut seen = HashSet::new();
        let mut usable = true;
        for row in rows {
            match row.get(c) {
                None | Some(Value::Null) => usable = false,
                Some(Value::String(s)) if s.is_empty() => usable = false,
                Some(Value::Float(f)) if f.is_nan() => usable = false,
                Some(v) => {
                    seen.insert(py_str(v));
                }
            }
            if !usable {
                break;
            }
        }
        if usable && seen.len() == rows.len() {
            return Some(c.to_string());
        }
    }
    None
}

fn value_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        _ => num_cmp(a, b),
    }
}

fn whole_digits(v: &Value) -> Option<String> {
    match v {
        Value::Int(i) => Some(i.to_string()),
        Value::BigInt(s) => Some(s.clone()),
        Value::Float(f) if f.is_finite() && f.fract() == 0.0 => Some(float_int_digits(*f)),
        _ => None,
    }
}

fn unhashable(v: &Value) -> String {
    format!("Evaluation error: unhashable type: '{}'", type_name(v))
}

/// The set key of a count distinct value: 1 and 1.0 are one value, "1" and true are others.
fn distinct_key(v: &Value) -> R<String> {
    if let Some(d) = whole_digits(v) {
        return Ok(format!("i:{d}"));
    }
    Ok(match v {
        Value::Float(f) => format!("f:{}", py_float(*f)),
        Value::Bool(b) => format!("b:{b}"),
        Value::String(s) => format!("s:{s}"),
        other => return Err(unhashable(other)),
    })
}

/// The key of a group: equal numbers (and true / 1) share a group, as in the Python SDK.
fn group_key(v: &Value) -> R<String> {
    match v {
        Value::Bool(b) => Ok(format!("n:{}", u8::from(*b))),
        Value::String(s) => Ok(format!("s:{s}")),
        Value::Float(f) if whole_digits(v).is_none() => Ok(format!("f:{}", py_float(*f))),
        Value::Array(_) | Value::Object(_) => Err(unhashable(v)),
        _ => Ok(format!("n:{}", whole_digits(v).unwrap_or_default())),
    }
}

fn evaluate_group(
    g: &GroupBy,
    cond: Option<&Cond>,
    matching: &[&Value],
    matched: usize,
    refs: Vec<Value>,
    capped: bool,
) -> R<ComputeResult> {
    let done = |v: Value| Ok(ComputeResult::success(v, matched, refs.clone(), capped));
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<(Value, Vec<&Value>)> = Vec::new();
    for r in matching {
        for gv in path_values(r, &g.group_path)? {
            if gv.is_null() {
                continue;
            }
            let key = group_key(&gv)?;
            let i = *index.entry(key).or_insert_with(|| {
                groups.push((gv.clone().into_owned(), Vec::new()));
                groups.len() - 1
            });
            groups[i].1.push(r);
        }
    }
    if groups.is_empty() {
        return done(Value::Null);
    }
    let sub = g.agg.name;
    let mut scores: Vec<(f64, usize, &Value)> = Vec::new();
    for (gi, (key, rows)) in groups.iter().enumerate() {
        let score = if sub == AggName::Count {
            Some(rows.len() as f64)
        } else {
            let path = g.agg.path.as_deref().unwrap_or(&[]);
            let mut vals = Vec::new();
            for r in rows {
                for v in aggregate_values(r, path, cond)? {
                    if v.is_null() {
                        continue;
                    }
                    if !is_num(&v) {
                        return Ok(ComputeResult::fail(format!(
                            "Non-numeric value in {}: {}",
                            sub.as_str(),
                            py_str(&v)
                        )));
                    }
                    vals.push(v);
                }
            }
            if vals.is_empty() {
                (sub == AggName::Sum).then_some(0.0)
            } else if vals.iter().any(|v| !num_f64(v).is_finite()) {
                let s: f64 = vals.iter().map(|v| num_f64(v)).sum();
                Some(if sub == AggName::Sum {
                    s
                } else {
                    s / vals.len() as f64
                })
            } else {
                // the exact total, rounded once: groups rank by the totals they report
                let total = dec_total(&vals);
                Some(if sub == AggName::Sum {
                    total.to_f64()
                } else {
                    total.div_to_f64(vals.len() as u64)
                })
            }
        };
        if let Some(s) = score {
            scores.push((s, gi, key));
        }
    }
    let keys = |items: &[(f64, usize, &Value)]| {
        Value::Array(items.iter().map(|(_, _, k)| (*k).clone()).collect())
    };
    if let Some((op, bound)) = &g.having {
        let mut kept = Vec::new();
        for item in &scores {
            if compare_values(&Value::Float(item.0), *op, bound)? {
                kept.push(*item);
            }
        }
        return done(keys(&kept));
    }
    if g.rank_all {
        let mut ordered = scores.clone();
        ordered.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(Ordering::Equal)
                .then(a.1.cmp(&b.1))
        });
        return done(keys(&ordered));
    }
    let sign = if g.top { -1.0 } else { 1.0 };
    let limit = g.limit.unwrap_or(1).max(1) as usize;
    if limit > 1 {
        let mut ordered = scores.clone();
        ordered.sort_by(|a, b| {
            (sign * a.0)
                .partial_cmp(&(sign * b.0))
                .unwrap_or(Ordering::Equal)
                .then(a.1.cmp(&b.1))
        });
        if ordered.len() > limit && ordered[limit - 1].0 == ordered[limit].0 {
            let cut = ordered[limit - 1].0;
            let tied: Vec<String> = ordered
                .iter()
                .filter(|(s, _, _)| *s == cut)
                .map(|(_, _, k)| py_str(k))
                .collect();
            return Ok(ComputeResult::fail(format!(
                "Tie at position {limit} between groups: {}",
                tied.join(", ")
            )));
        }
        ordered.truncate(limit);
        return done(keys(&ordered));
    }
    if scores.is_empty() {
        return done(Value::Null);
    }
    let mut ordered = scores.clone();
    ordered.sort_by(|a, b| {
        (sign * a.0)
            .partial_cmp(&(sign * b.0))
            .unwrap_or(Ordering::Equal)
    });
    let win = ordered[0].0;
    let mut tied: Vec<&(f64, usize, &Value)> =
        ordered.iter().filter(|(s, _, _)| *s == win).collect();
    if tied.len() > 1 {
        tied.sort_by_key(|t| t.1);
        let names: Vec<String> = tied.iter().map(|(_, _, k)| py_str(k)).collect();
        return Ok(ComputeResult::fail(format!(
            "Tie between groups: {}",
            names.join(", ")
        )));
    }
    done(ordered[0].2.clone())
}

fn evaluate_ratio(r: &Ratio, data: &[Value], with_refs: bool) -> ComputeResult {
    let name = if r.percent { "percent" } else { "ratio" };
    let num_is_count = matches!(&r.num.head, Head::Agg(a) if a.name == AggName::Count);
    if r.den.is_none() && !num_is_count {
        return ComputeResult::fail(format!(
            "{name} of {} needs a denominator, for example {name}({}, {})",
            r.num.head, r.num, r.num.head
        ));
    }
    let num = evaluate(&r.num, data, with_refs);
    if !num.ok {
        return num;
    }
    let den_value = match &r.den {
        Some(d) => {
            let den = evaluate(d, data, false);
            if !den.ok {
                return den;
            }
            den.value
        }
        None => Value::Int(data.len() as i64),
    };
    for v in [&num.value, &den_value] {
        if !is_num(v) {
            return ComputeResult::fail(format!("{name} needs numeric parts, got {}", py_repr(v)));
        }
    }
    let d = num_f64(&den_value);
    if d == 0.0 {
        return ComputeResult::fail(format!("{name}: the denominator is 0"));
    }
    let value = num_f64(&num.value) / d;
    ComputeResult::success(
        Value::Float(if r.percent { value * 100.0 } else { value }),
        num.matched_rows,
        num.row_refs,
        num.row_refs_capped,
    )
}

/// Whether an expression is a group-by, ratio, percent or median query (forms the other SDKs' `ask`
/// accepts only when group-by is allowed).
pub fn is_group_by_query(expr: &str) -> bool {
    match ast::parse_expression(expr) {
        Ok(q) => match q.head {
            Head::GroupBy(_) | Head::Ratio(_) => true,
            Head::Agg(a) => a.name == AggName::Median,
        },
        Err(_) => false,
    }
}

// ------------------------------------------------------------------ model text

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether a reply says `NEED_ROWS` (any case, as a whole word): the routing prompt's answer for a
/// question compute cannot express.
pub fn is_need_rows(text: &str) -> bool {
    const WORD: &str = "need_rows";
    let chars: Vec<char> = text.chars().collect();
    let w: Vec<char> = WORD.chars().collect();
    if chars.len() < w.len() {
        return false;
    }
    for i in 0..=chars.len() - w.len() {
        let hit = chars[i..i + w.len()]
            .iter()
            .zip(&w)
            .all(|(a, b)| a.to_ascii_lowercase() == *b);
        if hit
            && (i == 0 || !is_word_char(chars[i - 1]))
            && chars.get(i + w.len()).map_or(true, |c| !is_word_char(*c))
        {
            return true;
        }
    }
    false
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Whether `rest` (just after the word "only") finishes an answer-format sentence: no sentence end,
/// except one at the very end, then only spaces.
fn finishes_format_sentence(rest: &str) -> bool {
    let r = rest.trim_end();
    let body = match r.chars().last() {
        Some(c @ ('.' | '?' | '!')) => &r[..r.len() - c.len_utf8()],
        _ => r,
    };
    !body.contains(['.', '?', '!'])
}

/// The question without a trailing answer-format sentence ("Respond with only the number."): the
/// compute prompt asks for an expression, and models obey the last instruction they read.
pub fn question_for_compute(question: &str) -> String {
    let q = question.trim();
    for (i, _) in q.char_indices() {
        let at = &q[i..];
        let Some(word) = ["respond", "reply", "answer"]
            .iter()
            .find(|w| starts_with_ci(at, w))
        else {
            continue;
        };
        let Some(after) = at[word.len()..].strip_prefix(' ') else {
            continue;
        };
        let mut tails = Vec::new();
        if starts_with_ci(after, "with ") {
            tails.push(&after[5..]);
        }
        tails.push(after);
        if tails
            .iter()
            .any(|t| starts_with_ci(t, "only") && finishes_format_sentence(&t[4..]))
        {
            let stripped = q[..i].trim();
            return if stripped.is_empty() { q } else { stripped }.to_string();
        }
    }
    q.to_string()
}

/// The schema-card prompt: [`COMPUTE_INSTRUCTION`], the [`schema_card`] of `data`, then the question.
/// [`format_full_compute_prompt`] puts the data itself in the prompt instead (the `full` view).
pub fn format_compute_prompt(question: &str, data: &Value) -> String {
    format!(
        "{COMPUTE_INSTRUCTION}\n\nSchema:\n{}\n\nQuestion: {}",
        schema_card(data),
        question_for_compute(question)
    )
}

/// The routing prompt: [`COMPUTE_ROUTING_INSTRUCTION`], the schema card, then the question.
pub fn format_routing_prompt(question: &str, data: &Value) -> String {
    format!(
        "{COMPUTE_ROUTING_INSTRUCTION}\n\n{}\n\nQuestion: {}",
        schema_card(data),
        question_for_compute(question)
    )
}

fn fenced_block(text: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(off) = text[from..].find("```") {
        let start = from + off + 3;
        let rest = &text[start..];
        let lang = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if rest[lang..].starts_with('\n') {
            let body = &rest[lang + 1..];
            if let Some(end) = body.find("```") {
                return Some(&body[..end]);
            }
        }
        if let Some(end) = rest.find("```") {
            return Some(&rest[..end]);
        }
        from = from + off + 1;
    }
    None
}

fn strip_label(line: &str) -> &str {
    for label in ["expression", "query", "answer", "compute"] {
        if starts_with_ci(line, label) {
            let rest = line[label.len()..].trim_start();
            if let Some(after) = rest.strip_prefix(':') {
                return after.trim_start();
            }
        }
    }
    line
}

fn strip_ticks(line: &str) -> &str {
    if line.len() >= 2 && line.starts_with('`') && line.ends_with('`') {
        line[1..line.len() - 1].trim()
    } else {
        line
    }
}

/// The expression in a model reply: the first whole line that parses, after code fences, a leading
/// label (`Expression:`, `Query:`, `Answer:`, `Compute:`), surrounding backticks and a trailing period
/// are removed. `None` when the reply says `NEED_ROWS` or has no valid expression.
pub fn parse_compute_answer(text: &str) -> Option<String> {
    if text.is_empty() || is_need_rows(text) {
        return None;
    }
    let mut cleaned = text.trim();
    if let Some(block) = fenced_block(cleaned) {
        cleaned = block.trim();
    }
    let breaks = [
        '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
        '\u{2029}',
    ];
    for line in cleaned.split(breaks) {
        let mut line = strip_label(line.trim()).trim();
        line = strip_ticks(line);
        if let Some(l) = line.strip_suffix('.') {
            line = l.trim();
        }
        line = strip_ticks(line);
        if line.is_empty() {
            continue;
        }
        if ast::parse_expression(line).is_ok() {
            return Some(line.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn need_rows() {
        assert!(is_need_rows("NEED_ROWS"));
        assert!(is_need_rows("NEED_ROWS."));
        assert!(is_need_rows("`NEED_ROWS`"));
        assert!(is_need_rows("The answer is NEED_ROWS for this dataset"));
        assert!(is_need_rows("need_rows"));
        assert!(!is_need_rows("count where status = 'ACTIVE'"));
        assert!(!is_need_rows("XNEED_ROWS"));
        assert!(!is_need_rows(""));
    }
}
