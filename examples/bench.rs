//! The Rust side of the cross-language codec benchmark in the jdogo hub (scripts/bench_codecs.py).
//! Every SDK's bench program does the same:
//!
//! ```text
//! bench <conformance_encode_vectors.json> <out.json>
//! ```
//!
//! It reads the 206 shared values, checks that its compact output equals the shared bytes, then times
//! one pass over all values for each operation: compact encode, decode of the compact documents,
//! readable encode, and serde_json encode and decode as the baseline (Rust has no JSON in std). Each
//! time is the median of 11 batches of at least 200 ms, after 1 s of warm-up. It writes nanoseconds per
//! pass. Build it with `cargo build --release --example bench`.

use std::hint::black_box;
use std::process::exit;
use std::time::{Duration, Instant};

use jdogo::{Map, Value};

fn median(mut op: impl FnMut()) -> f64 {
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        op();
    }
    let start = Instant::now();
    op();
    let once = start.elapsed().max(Duration::from_micros(1));
    let per = (Duration::from_millis(200).as_nanos() / once.as_nanos()).max(1) as usize;
    let mut batches: Vec<f64> = (0..11)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..per {
                op();
            }
            start.elapsed().as_nanos() as f64 / per as f64
        })
        .collect();
    batches.sort_by(f64::total_cmp);
    batches[5]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: bench <conformance_encode_vectors.json> <out.json>");
        exit(2);
    }
    let raw = std::fs::read_to_string(&args[1]).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args[1]);
        exit(1)
    });
    let parsed = jdogo::from_json(&raw).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args[1]);
        exit(1)
    });
    // The same values as serde_json reads them, for the baseline.
    let plain: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
    let vectors = parsed.as_array().expect("a list of vectors");
    let values: Vec<&Value> = vectors
        .iter()
        .map(|v| v.get("data").unwrap_or(&Value::Null))
        .collect();
    let compact: Vec<&str> = vectors
        .iter()
        .map(|v| v.get("compact").and_then(Value::as_str).unwrap_or(""))
        .collect();
    let plain_values: Vec<&serde_json::Value> = plain
        .as_array()
        .expect("a list of vectors")
        .iter()
        .map(|v| &v["data"])
        .collect();
    let json_texts: Vec<String> = plain_values
        .iter()
        .map(|v| serde_json::to_string(v).expect("encodable"))
        .collect();
    let mismatches = values
        .iter()
        .zip(&compact)
        .filter(|(v, c)| jdogo::encode(v).ok().as_deref() != Some(**c))
        .count();

    let mut ns = Map::new();
    ns.insert(
        "encode",
        median(|| {
            for v in &values {
                black_box(jdogo::encode(black_box(v)).ok());
            }
        }),
    );
    ns.insert(
        "decode",
        median(|| {
            for c in &compact {
                black_box(jdogo::decode(black_box(c)).ok());
            }
        }),
    );
    ns.insert(
        "readable",
        median(|| {
            for v in &values {
                black_box(jdogo::encode_readable(black_box(v)).ok());
            }
        }),
    );
    ns.insert(
        "json_encode",
        median(|| {
            for v in &plain_values {
                black_box(serde_json::to_string(black_box(v)).ok());
            }
        }),
    );
    ns.insert(
        "json_decode",
        median(|| {
            for t in &json_texts {
                black_box(serde_json::from_str::<serde_json::Value>(black_box(t)).ok());
            }
        }),
    );
    let mut out = Map::new();
    out.insert("sdk", "rust");
    out.insert("values", values.len());
    out.insert("mismatches", mismatches);
    out.insert("ns", ns);
    if let Err(e) = std::fs::write(&args[2], Value::Object(out).to_json()) {
        eprintln!("{}: {e}", args[2]);
        exit(1);
    }
}
