//! The shared 3.0 API vectors (spec fixtures/api_vectors.json): the same encode and decode results in
//! every JDogo SDK.

use jdogo::{
    decode, decode_with, encode_with, from_json, DecodeOptions, EncodeOptions, Error, Mode, Value,
};
use std::path::PathBuf;

fn vectors() -> Value {
    let dir = std::env::var("JDOGO_SPEC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("spec"));
    let path = dir.join("fixtures").join("api_vectors.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "read {} (run 'git submodule update --init'): {e}",
            path.display()
        )
    });
    from_json(&text).expect("api_vectors.json is JSON")
}

fn section<'a>(v: &'a Value, name: &str) -> &'a Vec<Value> {
    let cases = v.get(name).and_then(Value::as_array).expect(name);
    assert!(!cases.is_empty(), "{name} is empty");
    cases
}

fn s<'a>(c: &'a Value, key: &str) -> &'a str {
    c.get(key).and_then(Value::as_str).unwrap_or("")
}

fn mode(name: &str) -> Option<Mode> {
    match name {
        "compact" => Some(Mode::Compact),
        "readable" => Some(Mode::Readable),
        "typed" => Some(Mode::Typed),
        _ => None,
    }
}

fn options(c: &Value, m: Mode) -> EncodeOptions {
    EncodeOptions::new()
        .mode(m)
        .time_deltas(c.get("timeDeltas").and_then(Value::as_bool) == Some(true))
}

fn is_kind(e: &Error, kind: &str) -> bool {
    matches!(
        (e, kind),
        (Error::Syntax { .. }, "decode")
            | (Error::Limit(_), "limit")
            | (Error::InvalidArgument(_), "argument")
    )
}

#[test]
fn encode() {
    let v = vectors();
    for c in section(&v, "encode") {
        let name = s(c, "name");
        let value = c.get("value").expect("value");
        let text = encode_with(value, &options(c, mode(s(c, "mode")).expect("mode")))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(text, s(c, "expected"), "{name}");
        assert_eq!(&decode(&text).unwrap(), value, "{name}: decode");
    }
}

#[test]
fn encode_errors() {
    let v = vectors();
    for c in section(&v, "encodeErrors") {
        let name = s(c, "name");
        let Some(m) = mode(s(c, "mode")) else {
            // Mode is an enum: an unknown mode such as "v1" cannot be written, so the compiler refuses it.
            assert_eq!(s(c, "error"), "argument", "{name}");
            continue;
        };
        let value = match c.get("nest").and_then(Value::as_i64) {
            Some(n) => (0..n).fold(Value::Int(1), |x, _| Value::Array(vec![x])),
            None => c.get("value").cloned().unwrap_or(Value::Null),
        };
        match encode_with(&value, &options(c, m)) {
            Err(e) => assert!(
                is_kind(&e, s(c, "error")),
                "{name}: want a {} error, got {e:?}",
                s(c, "error")
            ),
            Ok(t) => panic!("{name}: want an error, got {t:?}"),
        }
    }
}

#[test]
fn decode_cases() {
    let v = vectors();
    for c in section(&v, "decode") {
        let name = s(c, "name");
        assert_eq!(
            &decode(s(c, "text")).unwrap_or_else(|e| panic!("{name}: {e}")),
            c.get("expected").unwrap(),
            "{name}"
        );
    }
}

#[test]
fn decode_errors() {
    let v = vectors();
    for c in section(&v, "decodeErrors") {
        let name = s(c, "name");
        match decode(s(c, "text")) {
            Err(e) => assert!(
                is_kind(&e, s(c, "error")),
                "{name}: want a {} error, got {e:?}",
                s(c, "error")
            ),
            Ok(v) => panic!("{name}: want an error, got {v:?}"),
        }
    }
}

#[test]
fn document_only_keeps_the_2x_decode() {
    let typed = encode_with(
        &from_json(r#"{"a":1}"#).unwrap(),
        &EncodeOptions::new().mode(Mode::Typed),
    )
    .unwrap();
    let strict = DecodeOptions::new().document_only(true);
    for text in [typed.as_str(), "@id,name\n1|Ana", "@"] {
        assert!(decode(text).is_ok(), "{text:?}");
        assert!(
            matches!(decode_with(text, &strict), Err(Error::Syntax { .. })),
            "{text:?}"
        );
    }
    assert_eq!(
        decode_with("@id\n1", &strict).unwrap(),
        from_json(r#"[{"id":1}]"#).unwrap()
    );
}
