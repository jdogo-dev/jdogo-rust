//! Every shared vector in jdogo-spec/fixtures that applies to the codec. A case one SDK fails is a bug in
//! that SDK or in the spec, never something to skip. The fixtures come from the `spec` git submodule, or
//! from the directory `JDOGO_SPEC_DIR` names.

use std::path::PathBuf;

use jdogo::{
    decode, encode, encode_readable_with, encode_value, encode_with, from_json, EncodeOptions, Map,
    Mode, ReadableOptions, Value,
};

fn fixture(name: &str) -> Value {
    let dir = std::env::var("JDOGO_SPEC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("spec"));
    let path = dir.join("fixtures").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "read {} (run 'git submodule update --init' or set JDOGO_SPEC_DIR): {e}",
            path.display()
        )
    });
    from_json(&text).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&Value::Null)
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    get(v, key).as_str().unwrap_or("")
}

fn cases<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    let v = if key.is_empty() { v } else { get(v, key) };
    v.as_array().expect("a list of cases")
}

fn must_decode(id: &str, text: &str) -> Value {
    decode(text).unwrap_or_else(|e| panic!("{id}: decode {text:?}: {e}"))
}

#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn check_equal(&mut self, id: &str, want: &Value, got: &Value) {
        if want != got {
            self.0.push(format!(
                "{id}:\n  want {:.300}\n  got  {:.300}",
                want.to_json(),
                got.to_json()
            ));
        }
    }

    fn fail(&mut self, msg: String) {
        self.0.push(msg);
    }

    fn finish(self, what: &str) {
        if !self.0.is_empty() {
            panic!("{what}: {} failures\n{}", self.0.len(), self.0.join("\n"));
        }
    }
}

#[test]
fn encode_vectors() {
    let f = fixture("conformance_encode_vectors.json");
    let vectors = cases(&f, "");
    assert!(
        vectors.len() >= 200,
        "expected 200+ vectors, got {}",
        vectors.len()
    );
    let mut fails = Failures::default();
    let mut variants = 0;
    for vec in vectors {
        let (id, data) = (str_of(vec, "id"), get(vec, "data"));
        let compact = encode(data).unwrap();
        if compact != str_of(vec, "compact") {
            fails.fail(format!(
                "{id}: compact bytes differ\n  want {:?}\n  got  {:?}",
                str_of(vec, "compact"),
                compact
            ));
        }
        fails.check_equal(
            &format!("{id} (decode compact)"),
            data,
            &must_decode(id, str_of(vec, "compact")),
        );
        for variant in cases(vec, "variants") {
            variants += 1;
            let mut opts = ReadableOptions::new();
            if let Some(q) = get(variant, "question").as_str() {
                opts = opts.question(q);
            }
            let readable = encode_readable_with(data, &opts).unwrap();
            if readable != str_of(variant, "legible_keys") {
                fails.fail(format!(
                    "{id}: readable bytes differ (question {:?})\n  want {:?}\n  got  {:?}",
                    opts.question,
                    str_of(variant, "legible_keys"),
                    readable
                ));
            }
            let dense = encode_readable_with(data, &opts.clone().dense_rows(true)).unwrap();
            if dense != str_of(variant, "dense") {
                fails.fail(format!(
                    "{id}: dense bytes differ\n  want {:?}\n  got  {:?}",
                    str_of(variant, "dense"),
                    dense
                ));
            }
            fails.check_equal(
                &format!("{id} (decode readable)"),
                data,
                &must_decode(id, str_of(variant, "legible_keys")),
            );
        }
    }
    assert!(
        variants >= 250,
        "expected 250+ readable variants, got {variants}"
    );
    fails.finish("encode vectors");
}

#[test]
fn conformance_round_trip() {
    let f = fixture("conformance_tests.json");
    let mut fails = Failures::default();
    for vec in cases(&f, "") {
        let (id, data) = (str_of(vec, "id"), get(vec, "data"));
        let text = encode(data).unwrap();
        fails.check_equal(id, data, &must_decode(id, &text));
        let typed = encode_with(data, &EncodeOptions::new().mode(Mode::Typed)).unwrap();
        match decode(&typed) {
            Ok(back) => fails.check_equal(&format!("{id} (typed)"), data, &back),
            Err(e) => fails.fail(format!("{id}: typed: {e}")),
        }
    }
    fails.finish("conformance tests");
}

#[test]
fn wire_vectors() {
    let f = fixture("conformance_wire_vectors.json");
    let mut fails = Failures::default();
    for vec in cases(&f, "") {
        let id = str_of(vec, "id");
        fails.check_equal(id, get(vec, "data"), &must_decode(id, str_of(vec, "wire")));
    }
    fails.finish("wire vectors");
}

#[test]
fn value_vectors() {
    let f = fixture("value_vectors.json");
    let mut fails = Failures::default();
    for c in cases(&f, "standalone") {
        let name = str_of(c, "name");
        let got = encode_value(get(c, "value")).unwrap();
        if got != str_of(c, "standalone") {
            fails.fail(format!(
                "{name}: want {:?}, got {got:?}",
                str_of(c, "standalone")
            ));
        }
        fails.check_equal(
            &format!("{name} (read back)"),
            get(c, "value"),
            &must_decode(name, &got),
        );
    }
    for c in cases(&f, "decode") {
        let name = str_of(c, "name");
        fails.check_equal(
            name,
            get(c, "expected"),
            &must_decode(name, str_of(c, "text")),
        );
    }
    fails.finish("value vectors");
}

/// Turns {"$num": "NaN"} and the like into the float JSON cannot hold.
fn special(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(special).collect()),
        Value::Object(o) => {
            if o.len() == 1 {
                match o.get("$num").and_then(Value::as_str) {
                    Some("NaN") => return Value::Float(f64::NAN),
                    Some("Infinity") => return Value::Float(f64::INFINITY),
                    Some("-Infinity") => return Value::Float(f64::NEG_INFINITY),
                    _ => {}
                }
            }
            Value::Object(o.iter().map(|(k, v)| (k, special(v))).collect::<Map>())
        }
        _ => v.clone(),
    }
}

#[test]
fn number_vectors() {
    let f = fixture("number_vectors.json");
    let mut fails = Failures::default();
    for c in cases(&f, "encode") {
        let name = str_of(c, "name");
        let got = encode(&special(get(c, "value"))).unwrap();
        if got != str_of(c, "expected") {
            fails.fail(format!(
                "{name}: want {:?}, got {got:?}",
                str_of(c, "expected")
            ));
        }
    }
    for c in cases(&f, "decode") {
        let (name, text) = (str_of(c, "name"), str_of(c, "text"));
        let got = decode(text);
        if !get(c, "error").is_null() {
            match got {
                Err(e) if e.to_string().contains(str_of(c, "error")) => {}
                other => fails.fail(format!(
                    "{name}: want error {:?}, got {other:?}",
                    str_of(c, "error")
                )),
            }
        } else if !get(c, "exact").is_null() {
            match got {
                Ok(Value::BigInt(s)) if s == str_of(c, "exact") => {}
                other => fails.fail(format!(
                    "{name}: want exactly {}, got {other:?}",
                    str_of(c, "exact")
                )),
            }
        } else {
            match got {
                Ok(v) => fails.check_equal(name, get(c, "equals"), &v),
                Err(e) => fails.fail(format!("{name}: {e}")),
            }
        }
    }
    fails.finish("number vectors");
}

#[test]
fn read_vectors() {
    let f = fixture("read_vectors.json");
    let mut fails = Failures::default();
    for c in cases(&f, "cases") {
        let name = str_of(c, "name");
        let got = decode(str_of(c, "text"));
        if get(c, "expected").as_str() == Some("error") {
            if let Ok(v) = got {
                fails.fail(format!("{name}: want an error, got {v}"));
            }
            continue;
        }
        match got {
            Ok(v) => fails.check_equal(name, get(c, "expected"), &v),
            Err(e) => fails.fail(format!("{name}: {e}")),
        }
    }
    fails.finish("read vectors");
}

#[test]
fn time_vectors() {
    let f = fixture("time_vectors.json");
    let mut fails = Failures::default();
    let on = EncodeOptions::new().time_deltas(true);
    for c in cases(&f, "encode") {
        let name = str_of(c, "name");
        let got = encode_with(get(c, "value"), &on).unwrap();
        if got != str_of(c, "expected") {
            fails.fail(format!(
                "{name}: want {:?}, got {got:?}",
                str_of(c, "expected")
            ));
        }
        fails.check_equal(
            &format!("{name} (decode)"),
            get(c, "value"),
            &must_decode(name, &got),
        );
        let plain = encode(get(c, "value")).unwrap();
        if plain.contains("+t") {
            fails.fail(format!(
                "{name}: time columns written without the option: {plain:?}"
            ));
        }
    }
    for c in cases(&f, "decode") {
        let name = str_of(c, "name");
        fails.check_equal(
            name,
            get(c, "expected"),
            &must_decode(name, str_of(c, "text")),
        );
    }
    for c in cases(&f, "invalid") {
        let name = str_of(c, "name");
        match decode(str_of(c, "text")) {
            Ok(v) => fails.fail(format!("{name}: want an error, got {v}")),
            Err(e) => {
                let want = str_of(c, "error");
                if !want.is_empty() && !e.to_string().contains(want) {
                    fails.fail(format!("{name}: want error containing {want:?}, got {e}"));
                }
            }
        }
    }
    fails.finish("time vectors");
}

/// The shared reader edge cases (spec fixtures/read_edge_cases.json: 1.x text, escapes, every document
/// kind, CRLF, malformed input), then tests/data/read_edge_cases_extra.json: cases where the spec leaves
/// the result open and this SDK reads as Python, TypeScript and Go do (typed text, 1.x details, 1e-400).
#[test]
fn read_edge_cases() {
    let shared = fixture("read_edge_cases.json");
    let extra_text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/read_edge_cases_extra.json"),
    )
    .unwrap();
    let extra = from_json(&extra_text).unwrap();
    let shared_cases = cases(&shared, "cases");
    let extra_cases = cases(&extra, "cases");
    assert_eq!(shared_cases.len(), 63, "shared read edge cases");
    assert_eq!(extra_cases.len(), 17, "extra read edge cases");
    let mut fails = Failures::default();
    for c in shared_cases.iter().chain(extra_cases) {
        let name = str_of(c, "name");
        let got = decode(str_of(c, "text"));
        if get(c, "error") == &Value::Bool(true) {
            if let Ok(v) = got {
                fails.fail(format!("{name}: want an error, got {v}"));
            }
            continue;
        }
        match got {
            Ok(v) => fails.check_equal(name, get(c, "expected"), &v),
            Err(e) => fails.fail(format!("{name}: {e}")),
        }
    }
    fails.finish("read edge cases");
}

/// Spec 2.3 section 7 (round_trip_vectors.json): every SDK writes each value byte for byte and reads
/// it back.
#[test]
fn round_trip_vectors() {
    let f = fixture("round_trip_vectors.json");
    let mut fails = Failures::default();
    let encodes = cases(&f, "encode");
    let decodes = cases(&f, "decode");
    assert!(!encodes.is_empty() && !decodes.is_empty());
    for c in encodes {
        let (name, value) = (str_of(c, "name"), get(c, "value"));
        let text = match str_of(c, "mode") {
            "compact" => encode(value),
            "readable" => jdogo::encode_readable(value),
            "value" => encode_value(value),
            other => panic!("{name}: unknown mode {other:?}"),
        }
        .unwrap();
        if text != str_of(c, "expected") {
            fails.fail(format!(
                "{name}: want {:?}, got {text:?}",
                str_of(c, "expected")
            ));
            continue;
        }
        match decode(&text) {
            Ok(back) => fails.check_equal(&format!("{name} (read back)"), value, &back),
            Err(e) => fails.fail(format!("{name}: read back: {e}")),
        }
    }
    for c in decodes {
        let name = str_of(c, "name");
        match decode(str_of(c, "text")) {
            Ok(v) => fails.check_equal(name, get(c, "expected"), &v),
            Err(e) => fails.fail(format!("{name}: {e}")),
        }
    }
    fails.finish("round trip vectors");
}
