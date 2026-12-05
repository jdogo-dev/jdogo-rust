//! The Rust side of the cross-language fuzzers in the jdogo hub (scripts/fuzz_codecs.py,
//! scripts/fuzz_malformed.py). It speaks the same protocol as the other bridges:
//!
//! ```text
//! fuzzbridge encode in.json out.json      in: JSON array of JSON texts;          out: [{ok, text | error}]
//! fuzzbridge timeencode                   the same, with spec 2.2 time columns turned on
//! fuzzbridge reencode                     in: documents; decode each and encode it again
//! fuzzbridge decode in.json out.json      in: JSON array of documents (or null); out: [{ok, json | error}]
//! fuzzbridge typedencode / typeddecode    the same, for typed JDogo
//! fuzzbridge legacydecode                 decode with the default reader (1.x fallback)
//! ```
//!
//! Each result also carries "ms", the time the call took. Build it with
//! `cargo build --release --example fuzzbridge` (target/release/examples/fuzzbridge).

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::exit;
use std::time::Instant;

use jdogo::{Error, Map, Value};

enum Outcome {
    Text(String),
    Json(String),
    Failed(String, String),
}

fn failure(e: &Error) -> Outcome {
    let msg = e.to_string();
    let first = msg.lines().next().unwrap_or("");
    Outcome::Failed(
        format!("{}: {first}", e.kind_name()),
        e.kind_name().to_string(),
    )
}

fn run(mode: &str, item: &Value) -> Outcome {
    let Some(input) = item.as_str() else {
        return Outcome::Failed("Error: no input".into(), "Error".into());
    };
    match mode {
        "encode" | "timeencode" | "typedencode" | "reencode" => {
            let v = if mode == "reencode" {
                jdogo::decode_with(input, &jdogo::DecodeOptions::new().document_only(true))
            } else {
                jdogo::from_json(input)
            };
            let v = match v {
                Ok(v) => v,
                Err(e) => return failure(&e),
            };
            let time = jdogo::EncodeOptions::new().time_deltas(true);
            let text = match mode {
                "timeencode" => jdogo::encode_with(&v, &time),
                "typedencode" => {
                    jdogo::encode_with(&v, &jdogo::EncodeOptions::new().mode(jdogo::Mode::Typed))
                }
                _ => jdogo::encode(&v),
            };
            match text {
                Ok(t) => Outcome::Text(t),
                Err(e) => failure(&e),
            }
        }
        "decode" | "typeddecode" | "legacydecode" => {
            // "decode" is the document reader the other SDKs' bridges use; the others read everything.
            let opts = jdogo::DecodeOptions::new().document_only(mode == "decode");
            match jdogo::decode_with(input, &opts) {
                Ok(v) => Outcome::Json(v.to_json()),
                Err(e) => failure(&e),
            }
        }
        _ => Outcome::Failed(format!("Error: unknown mode {mode:?}"), "Error".into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 4 {
        eprintln!("usage: fuzzbridge <mode> in.json out.json");
        exit(2);
    }
    let (mode, in_file, out_file) = (&args[1], &args[2], &args[3]);
    let data = std::fs::read_to_string(in_file).unwrap_or_else(|e| {
        eprintln!("{in_file}: {e}");
        exit(1)
    });
    let items = match jdogo::from_json(&data) {
        Ok(Value::Array(items)) => items,
        Ok(_) => {
            eprintln!("{in_file}: expected a JSON array");
            exit(1)
        }
        Err(e) => {
            eprintln!("{in_file}: {e}");
            exit(1)
        }
    };
    // A panic is a finding, reported like any other failure (without the default hook's noise).
    std::panic::set_hook(Box::new(|_| {}));
    let mut out = Vec::with_capacity(items.len());
    for item in &items {
        let start = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| run(mode, item))).unwrap_or_else(|p| {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown".into());
            Outcome::Failed(format!("panic: {msg}"), "panic".into())
        });
        let ms = start.elapsed().as_micros() as f64 / 1000.0;
        let mut r = Map::new();
        match outcome {
            Outcome::Text(t) => {
                r.insert("ok", true);
                r.insert("text", t);
            }
            Outcome::Json(j) => {
                r.insert("ok", true);
                r.insert("json", j);
            }
            Outcome::Failed(error, kind) => {
                r.insert("ok", false);
                r.insert("error", error);
                r.insert("errorType", kind);
            }
        }
        r.insert("ms", ms);
        out.push(Value::Object(r));
    }
    if let Err(e) = std::fs::write(out_file, Value::Array(out).to_json()) {
        eprintln!("{out_file}: {e}");
        exit(1);
    }
}
