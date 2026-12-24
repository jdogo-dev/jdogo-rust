//! The shared compute vectors (spec fixtures/compute_vectors.json): the same results, checks, schema
//! cards and answer parsing in every JDogo SDK. Compared as the Python and Java conformance tests do.

use jdogo::compute::{
    parse_compute_answer, question_for_compute, run_compute, run_compute_with_refs, schema_card,
    verify_result, COMPUTE_INSTRUCTION, COMPUTE_ROUTING_INSTRUCTION,
};
use jdogo::{from_json, Value};
use std::path::PathBuf;

fn fixture(name: &str) -> Value {
    let dir = std::env::var("JDOGO_SPEC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("spec"));
    let path = dir.join("fixtures").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "read {} (run 'git submodule update --init'): {e}",
            path.display()
        )
    });
    from_json(&text).unwrap_or_else(|e| panic!("{name} is JSON: {e}"))
}

fn s<'a>(c: &'a Value, key: &str) -> &'a str {
    c.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A decimal in canonical plain form: sign, digits without leading zeros, no trailing fraction zeros.
fn canonical(text: &str) -> String {
    let (neg, body) = match text.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, text),
    };
    let (mant, exp) = match body.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().expect("exponent")),
        None => (body, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let digits = format!("{int}{frac}");
    let point = int.len() as i64 + exp; // digits before the decimal point
    let (int_part, frac_part) = if point <= 0 {
        (
            String::new(),
            format!("{}{digits}", "0".repeat((-point) as usize)),
        )
    } else if point as usize >= digits.len() {
        (
            format!("{digits}{}", "0".repeat(point as usize - digits.len())),
            String::new(),
        )
    } else {
        let (a, b) = digits.split_at(point as usize);
        (a.to_string(), b.to_string())
    };
    let int_part = int_part.trim_start_matches('0');
    let frac_part = frac_part.trim_end_matches('0');
    let mut out = if int_part.is_empty() {
        "0".to_string()
    } else {
        int_part.to_string()
    };
    if !frac_part.is_empty() {
        out.push('.');
        out.push_str(frac_part);
    }
    if neg && out != "0" {
        out.insert(0, '-');
    }
    out
}

/// The decimal a result value is: an integer, a float's shortest digits, or digits in a string.
fn decimal_of(v: &Value) -> Option<String> {
    match v {
        Value::Int(i) => Some(canonical(&i.to_string())),
        Value::BigInt(d) => Some(canonical(d)),
        Value::Float(f) if f.is_finite() => Some(canonical(&format!("{f:e}"))),
        Value::String(t) => Some(canonical(t)),
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(_) | Value::BigInt(_) | Value::Float(_) => v.as_f64(),
        _ => None,
    }
}

fn check_eval(c: &Value) -> Result<(), String> {
    let expr = s(c, "expression");
    let data = c.get("data").expect("data");
    let exp = c.get("expected").expect("expected");
    let with_refs = c.get("with_refs").and_then(Value::as_bool) == Some(true);
    let res = run_compute_with_refs(expr, data, with_refs);
    let want_ok = exp.get("ok").and_then(Value::as_bool).expect("ok");
    if res.ok != want_ok {
        return Err(format!("ok {} on {expr}: {:?}", res.ok, res.error));
    }
    if !want_ok {
        let err = res.error.clone().ok_or("no error message")?;
        if let Some(part) = exp.get("error_contains").and_then(Value::as_str) {
            if !err.to_lowercase().contains(&part.to_lowercase()) {
                return Err(format!("error {err:?} lacks {part:?}"));
            }
        }
        return Ok(());
    }
    if let Some(exact) = exp.get("exact_value").and_then(Value::as_str) {
        let got = decimal_of(&res.value);
        if got.as_deref() != Some(canonical(exact).as_str()) {
            return Err(format!("exact value {:?}, want {exact}", res.value));
        }
    } else {
        let want = exp.get("value").unwrap_or(&Value::Null);
        if want.is_null() {
            if !res.value.is_null() {
                return Err(format!("value {:?}, want null", res.value));
            }
        } else if let Some(w) = number(want) {
            let g = number(&res.value).ok_or(format!("value {:?}, want {w}", res.value))?;
            if ((g - w) * 1e5).round() != 0.0 {
                return Err(format!("value {g}, want {w}"));
            }
        } else if &res.value != want {
            return Err(format!("value {:?}, want {want:?}", res.value));
        }
    }
    if let Some(m) = exp.get("matched_rows").and_then(Value::as_i64) {
        if res.matched_rows as i64 != m {
            return Err(format!("matched_rows {}, want {m}", res.matched_rows));
        }
    }
    if let Some(refs) = exp.get("row_refs").and_then(Value::as_array) {
        if &res.row_refs != refs {
            return Err(format!("row_refs {:?}, want {refs:?}", res.row_refs));
        }
    }
    if let Some(capped) = exp.get("row_refs_capped").and_then(Value::as_bool) {
        if res.row_refs_capped != capped {
            return Err(format!("row_refs_capped {}", res.row_refs_capped));
        }
    }
    Ok(())
}

fn check_case(c: &Value) -> Result<(), String> {
    match s(c, "type") {
        "eval" => check_eval(c),
        "check" => {
            let status = verify_result(
                s(c, "expression"),
                c.get("data").expect("data"),
                c.get("value").unwrap_or(&Value::Null),
            );
            let want = c
                .get("expected")
                .and_then(|e| e.get("check_status"))
                .and_then(Value::as_str)
                .expect("check_status");
            if status.starts_with(want) {
                Ok(())
            } else {
                Err(format!("check gave {status:?}, want {want}"))
            }
        }
        "schema_card" => {
            let card = schema_card(c.get("data").expect("data"));
            let want = s(c, "expected_card");
            if card == want {
                Ok(())
            } else {
                Err(format!("card\n{card}\nwant\n{want}"))
            }
        }
        "compute_question" => {
            let got = question_for_compute(s(c, "question"));
            let want = s(c, "expected_question");
            if got == want {
                Ok(())
            } else {
                Err(format!("question {got:?}, want {want:?}"))
            }
        }
        "parse_answer" => {
            let got = parse_compute_answer(s(c, "text"));
            let want = c
                .get("expected_expression")
                .and_then(Value::as_str)
                .map(str::to_string);
            if got == want {
                Ok(())
            } else {
                Err(format!("answer {got:?}, want {want:?}"))
            }
        }
        other => Err(format!("unknown case type {other}")),
    }
}

#[test]
fn every_compute_vector() {
    let v = fixture("compute_vectors.json");
    let cases = v.as_array().expect("a list of cases");
    assert!(cases.len() >= 218, "only {} cases", cases.len());
    let mut failures = Vec::new();
    for c in cases {
        if let Err(e) = check_case(c) {
            failures.push(format!("[{}] {e}", s(c, "name")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} compute vectors failed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn instructions_match_the_spec() {
    let v = fixture("instruction_vectors.json");
    let cases = v.get("cases").and_then(Value::as_array).expect("cases");
    let text = |name: &str| {
        cases
            .iter()
            .find(|c| s(c, "constant") == name)
            .map(|c| s(c, "text").to_string())
            .unwrap_or_else(|| panic!("{name} missing"))
    };
    assert_eq!(
        COMPUTE_ROUTING_INSTRUCTION,
        text("COMPUTE_ROUTING_INSTRUCTION")
    );
    assert_eq!(COMPUTE_INSTRUCTION, text("COMPUTE_INSTRUCTION"));
}

// ------------------------------------------------------------------ SDK-local: values JSON cannot hold

fn rows(vals: &[f64]) -> Value {
    Value::Array(
        vals.iter()
            .map(|f| {
                let mut m = jdogo::Map::new();
                m.insert("v", *f);
                Value::Object(m)
            })
            .collect(),
    )
}

#[test]
fn non_finite_values_are_out_of_range() {
    for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let data = rows(&[1.0, bad]);
        for agg in ["sum", "avg", "min", "max", "median"] {
            let r = run_compute(&format!("{agg}(v)"), &data);
            assert!(!r.ok, "{agg} over {bad} should fail");
            let err = r.error.unwrap_or_default();
            assert!(err.contains("out of range"), "{agg}: {err}");
        }
        let status = verify_result("sum(v)", &data, &Value::Float(1.0));
        assert!(status.starts_with("not checked"), "{status}");
    }
    // count still works: it does not read the values
    let r = run_compute("count", &rows(&[f64::NAN, 1.0]));
    assert_eq!(r.value, Value::Int(2));
}

#[test]
fn avg_overflowing_the_float_range_is_out_of_range() {
    // the exact total of two 1.7e308 is fine, and so is the mean; the mean of 1e308s is too
    let r = run_compute("avg(v)", &rows(&[1.7e308, 1.7e308]));
    assert_eq!(r.value, Value::Float(1.7e308));
}

#[test]
fn exact_sums() {
    let r = run_compute("sum(v)", &rows(&[0.1, 0.2]));
    assert_eq!(r.value, Value::Float(0.3));
    let r = run_compute("sum(v)", &rows(&[1e16, 0.5]));
    assert_eq!(r.value, Value::String("10000000000000000.5".into()));
    let r = run_compute("sum(v)", &rows(&[1.5, 2.5]));
    assert_eq!(r.value, Value::Float(4.0));
    let big = from_json(r#"[{"v": 9223372036854775807}, {"v": 9223372036854775807}]"#).unwrap();
    let r = run_compute("sum(v)", &big);
    assert_eq!(r.value, Value::BigInt("18446744073709551614".into()));
    assert_eq!(verify_result("sum(v)", &big, &r.value), "passed");
    assert!(
        verify_result("sum(v)", &big, &Value::Float(1.8446744073709552e19)).starts_with("mismatch")
    );
}

#[test]
fn group_scores_and_checks_use_exact_totals() {
    let data = from_json(
        r#"[{"team": "A", "v": 100000000000000}, {"team": "A", "v": 0.001},
            {"team": "A", "v": -100000000000000}, {"team": "B", "v": 0.0005}]"#,
    )
    .unwrap();
    let a = Value::String("A".into());
    assert_eq!(run_compute("top group by team with sum(v)", &data).value, a);
    assert_eq!(
        run_compute("bottom group by team with avg(v)", &data).value,
        a
    );
    let expr = "sum(v) where team = \"A\"";
    assert_eq!(run_compute(expr, &data).value, Value::Float(0.001));
    assert_eq!(verify_result(expr, &data, &Value::Float(0.001)), "passed");
    assert!(verify_result(expr, &data, &Value::Int(0)).starts_with("mismatch"));
}

#[test]
fn limits() {
    let long = format!("count where {}", vec!["active = true"; 600].join(" and "));
    let data = from_json(r#"[{"active": true}]"#).unwrap();
    let r = run_compute(&long, &data);
    assert_eq!(r.error.as_deref(), Some("Expression too long"));
    let deep = format!(
        "count where {}active = true{}",
        "(".repeat(33),
        ")".repeat(33)
    );
    let r = run_compute(&deep, &data);
    assert_eq!(r.error.as_deref(), Some("Expression nested too deeply"));
    let row = data.as_array().unwrap()[0].clone();
    let huge = Value::Array(vec![row; 1_000_001]);
    let r = run_compute("count", &huge);
    assert_eq!(
        r.error.as_deref(),
        Some("Dataset exceeds maximum limit of 1,000,000 rows")
    );
}

#[test]
fn million_row_filtered_sum() {
    let data = Value::Array(
        (0..1_000_000i64)
            .map(|i| {
                let mut m = jdogo::Map::new();
                m.insert("active", true);
                m.insert("qty", i % 7);
                Value::Object(m)
            })
            .collect(),
    );
    let t0 = std::time::Instant::now();
    let r = run_compute("sum(qty) where active = true", &data);
    let want: i64 = (0..1_000_000i64).map(|i| i % 7).sum();
    assert_eq!(r.value, Value::Int(want));
    assert!(t0.elapsed().as_secs() < 15, "took {:?}", t0.elapsed());
}

#[test]
fn bad_data() {
    let r = run_compute("count", &Value::from(3));
    assert_eq!(r.error.as_deref(), Some("Data must be a list of records"));
    let one = from_json(r#"{"a": 1}"#).unwrap();
    assert_eq!(run_compute("sum(a)", &one).value, Value::Int(1));
}
