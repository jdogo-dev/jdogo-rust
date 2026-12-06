//! Spec 2.3.2 section 8: the expansion limit (expansion_vectors.json) and the public decode limits.

use std::path::PathBuf;

use jdogo::{decode, decode_with, from_json, DecodeOptions, Error, Value, MAX_EXPANSION};

fn fixture(name: &str) -> Value {
    let dir = std::env::var("JDOGO_SPEC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("spec"));
    let text = std::fs::read_to_string(dir.join("fixtures").join(name)).expect("read the fixture");
    from_json(&text).expect("parse the fixture")
}

fn text_of(c: &Value) -> String {
    let mut text = c.get("text").and_then(Value::as_str).unwrap().to_string();
    if let Some(rep) = c.get("repeat") {
        let line = rep.get("line").and_then(Value::as_str).unwrap();
        let count = rep.get("count").and_then(Value::as_i64).unwrap() as usize;
        text.push_str(&format!("\n{line}").repeat(count));
    }
    text
}

#[test]
fn every_expansion_vector() {
    let v = fixture("expansion_vectors.json");
    let cases = v.get("cases").and_then(Value::as_array).unwrap();
    assert!(cases.len() >= 30);
    for c in cases {
        let name = c.get("name").and_then(Value::as_str).unwrap();
        let limit = c
            .get("options")
            .and_then(|o| o.get("maxExpansion"))
            .and_then(Value::as_i64)
            .map(|n| n as u64)
            .unwrap_or(MAX_EXPANSION);
        let got = decode_with(&text_of(c), &DecodeOptions::new().max_expansion(limit));
        match c.get("expected") {
            Some(expected) => assert_eq!(got.as_ref().ok(), Some(expected), "{name}: {got:?}"),
            None => match got {
                Err(Error::Limit(msg)) => assert!(msg.contains("expansion"), "{name}: {msg}"),
                other => panic!("{name}: want an expansion limit error, got {other:?}"),
            },
        }
    }
}

#[test]
fn the_bomb_no_longer_allocates_gigabytes() {
    // 0.3 MB that copied a 100,000-character string into 99,000 rows: 9.7 GB and 13 s before 3.0.1.
    let doc = format!("@b,a={}\n", "x".repeat(100_000)) + &"1\n".repeat(99_000);
    let start = std::time::Instant::now();
    assert!(matches!(decode(&doc), Err(Error::Limit(_))));
    assert!(start.elapsed().as_secs() < 2);
}

#[test]
fn collection_limit_can_be_raised() {
    let big = String::from("@a") + &"\n1".repeat(150_000);
    assert!(matches!(decode(&big), Err(Error::Limit(_))));
    let rows = decode_with(&big, &DecodeOptions::new().max_collection(200_000)).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 150_000);
}
