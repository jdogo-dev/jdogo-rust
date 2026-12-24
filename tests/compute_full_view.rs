//! The full-data compute prompt against prompts written by Python's
//! `format_compute_prompt(question, data, view="full")` (tests/data/compute_full_view.json).

use jdogo::compute::{format_compute_prompt, format_full_compute_prompt, COMPUTE_INSTRUCTION};
use jdogo::{from_json, jdogo, Value};

fn s<'a>(c: &'a Value, key: &str) -> &'a str {
    c.get(key).and_then(Value::as_str).unwrap_or("")
}

#[test]
fn full_view_matches_python() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/compute_full_view.json"
    );
    let doc = from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = doc.get("cases").and_then(Value::as_array).unwrap();
    assert!(!cases.is_empty());
    for c in cases {
        let got = format_full_compute_prompt(s(c, "question"), c.get("data").unwrap()).unwrap();
        assert_eq!(got, s(c, "expected"), "case {}", s(c, "name"));
    }
}

#[test]
fn full_view_shows_the_data_not_the_card() {
    let rows = jdogo!([{"id": 1, "status": "SHIPPED"}, {"id": 2, "status": "PENDING"}]);
    let got = format_full_compute_prompt(
        "How many orders shipped? Respond with only the number.",
        &rows,
    )
    .unwrap();
    let want = format!(
        "{COMPUTE_INSTRUCTION}\n\nData is a CSV table of all 2 rows (the complete result; nothing was left out): the first line (after '@') names the columns, then one row per line.\n\nData (2 rows):\n@id,status\n1,SHIPPED\n2,PENDING\n\nQuestion: How many orders shipped?"
    );
    assert_eq!(got, want);
    assert!(!got.contains("Schema:"));
    assert!(format_compute_prompt("q", &rows).contains("Schema:"));
}

#[test]
fn full_view_reports_encoder_errors() {
    let mut v = Value::Int(1);
    for _ in 0..=jdogo::MAX_DEPTH {
        v = Value::Array(vec![v]);
    }
    assert!(format_full_compute_prompt("q", &v).is_err());
}
