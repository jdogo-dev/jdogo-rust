<p align="center"><a href="https://jdogo.dev"><img src="https://jdogo.dev/assets/readme/hero.svg" alt="The same five records cost 121 tokens as JSON, 83 as TOON and 67 as JDogo" width="100%"></a></p>

# JDogo for Rust

[![crates.io](https://img.shields.io/crates/v/jdogo.svg)](https://crates.io/crates/jdogo)
[![docs.rs](https://img.shields.io/docsrs/jdogo)](https://docs.rs/jdogo)
[![License](https://img.shields.io/badge/license-Apache--2.0-green.svg)](https://www.apache.org/licenses/LICENSE-2.0)
[![Spec](https://img.shields.io/badge/spec-2.3.2-2e44d6.svg)](https://github.com/jdogo-dev/jdogo-spec)
[![Docs](https://img.shields.io/badge/docs-jdogo.dev-orange.svg)](https://jdogo.dev/docs/sdks)

JDogo is a compact, lossless text format for JSON-like data, made for LLM prompts and APIs. A list of objects becomes a table whose structure appears once, in a header, and the rows hold only values:

```text
@id+,customer,status,total
1001,Customer 0,shipped,20
1,Customer 1,pending,25
1,Customer 2,shipped,30
```

`id+` stores each id as the difference from the one above.

This crate implements **JDogo spec 2.3.2**. It writes the same bytes as the [Java](https://github.com/jdogo-dev/jdogo-java), [Python](https://github.com/jdogo-dev/jdogo-python), [TypeScript](https://github.com/jdogo-dev/jdogo-js), [Go](https://github.com/jdogo-dev/jdogo-go), [C#](https://github.com/jdogo-dev/jdogo-csharp), [Dart](https://github.com/jdogo-dev/jdogo-dart), [Swift](https://github.com/jdogo-dev/jdogo-swift), [PHP](https://github.com/jdogo-dev/jdogo-php) and [Ruby](https://github.com/jdogo-dev/jdogo-ruby) SDKs on every shared vector in [jdogo-spec](https://github.com/jdogo-dev/jdogo-spec), and reads everything they write.

**[Try it on your own data in the playground →](https://jdogo.dev/playground)** · [Docs for Rust](https://jdogo.dev/docs/sdk/rust) · [Benchmarks](https://jdogo.dev/benchmarks) · [Every SDK](https://jdogo.dev/docs/sdks)

## Why JDogo

| | Measured |
|---|---|
| **Fewer tokens** | −53% prompt tokens against JSON, −30% against TOON 4.4, on 60 production payloads (o200k) |
| **Smaller on the wire** | 66% fewer bytes than minified JSON on 200 test payloads, 31% fewer after gzip and 21% smaller than Avro after gzip |
| **Lossless** | 200 of 200 round trips exact: key order, integers beyond 64 bits, every decimal digit, `null` kept apart from a missing value |
| **No schema to share** | Each document carries its own header, so a new field is a new column; Avro with an inferred schema kept 161 of the same 200 |
| **Same accuracy for models** | Five current models answered table questions about as well from JDogo as from JSON (364 vs 369 of 370, not a significant difference), with 40% fewer input tokens |
| **One format, eleven languages** | Every SDK writes the same bytes and reads every other's output, checked by shared vectors and cross-language fuzzing on every build |
| **Safe to adopt** | Any JSON is valid JDogo, so a reader accepts both and you can switch one service at a time |

## Where it fits

- **LLM prompts and agent tool results.** Encode rows before they go into a prompt: the model reads them as accurately as JSON, for about half the tokens.
- **APIs between services.** Send the body as `Content-Type: application/jdogo` to clients that ask for it with `Accept: application/jdogo`, and keep JSON for the rest. A Rust service can talk to Python, TypeScript, Java or any other JDogo SDK.
- **Queues, logs and files.** Event batches, telemetry and exports shrink the most: in the benchmark, a Kafka batch is 88% smaller than JSON and a 500-point time series 85% smaller, still 50% and 59% smaller after gzip.

## Install

```toml
[dependencies]
jdogo = "3.0"
# or, to encode and decode your own Serialize / Deserialize types:
jdogo = { version = "3.0", features = ["serde"] }
```

Rust 1.75 or newer. No dependencies by default; the `serde` feature adds `serde` and `serde_json`.

## Quick start

```rust
use jdogo::{jdogo, Value};

let orders = jdogo!([
    {"id": 1001, "status": "shipped", "total": 20},
    {"id": 1002, "status": "pending", "total": 25.5}
]);
let text = jdogo::encode(&orders)?;
assert_eq!(text, "@id,status,total\n1001,shipped,20\n1002,pending,25.5");

let back = jdogo::decode(&text)?;
assert_eq!(back, orders);
let first = &back.as_array().unwrap()[0];
assert_eq!(first.get("id"), Some(&Value::Int(1001)));
# Ok::<(), jdogo::Error>(())
```

With the `serde` feature, any `Serialize` / `Deserialize` type works; struct fields keep their declared order:

```rust,ignore
#[derive(serde::Serialize, serde::Deserialize)]
struct Order { id: u64, status: String, total: f64 }

let text = jdogo::to_string(&vec![Order { id: 1001, status: "shipped".into(), total: 20.0 }])?;
let back: Vec<Order> = jdogo::from_str(&text)?;
```

## Modes

| Function | Writes | Spec |
|---|---|---|
| `encode(&v)` | The compact document: column differences (`id+`), dictionaries (`status@a;b`), shared prefixes and suffixes (`email$@example.com`), constants (`n=42`), ditto marks (`^`). The default, lossless format. | 2.0, 2.3 |
| `encode_with(&v, &EncodeOptions::new().time_deltas(true))` | The same, with columns of UTC timestamps stored as differences (`ts+t`, `ts+t3`). Readers on spec 2.1 reject them, so turn it on once every reader is on 2.2. | 2.2 |
| `encode_readable(&v)` | Readable JDogo: full keys and values, no differences or dictionaries; wide sparse rows as `@:` record lines. Larger, but easy to read in logs and prompts. `encode_readable_with` takes `ReadableOptions::new().question(q).dense_rows(true)`, matching the other SDKs' prompt encoder. | 2.3 §3 |
| `encode_with(&v, &EncodeOptions::new().mode(Mode::Typed))` | Typed JDogo: a line `!JDOGO/2 @doc`, then the compact document. | 2.0 §8 |
| `encode_value(&v)` | One value on one line, readable on its own (a context value, a tool payload). | 2.1 §2 |
| `to_string(&t)` (`serde`) | `encode` for any `Serialize` type. | |

| Function | Reads |
|---|---|
| `decode(text)` | Everything, as in every JDogo SDK (spec 2.1 §10): ignores a byte-order mark, reads compact, readable and typed JDogo and any JSON, and falls back to the JDogo 1.x reader only when the text is not a valid document and carries a 1.x marker. |

The 3.0 names are the same in every JDogo SDK: `encode` (with `encode_with` and a `Mode`) and `decode`. `read`, `read_with`, `encode_typed` and `encode_typed_with` still work but are deprecated until 3.1 (`read` is now `decode`). In 2.x `decode` read documents and JSON only; it now also reads typed and 1.x text, and `decode_with(text, &DecodeOptions::new().document_only(true))` keeps the 2.x behaviour. `time_deltas` with a mode other than `Mode::Compact` returns `Error::InvalidArgument`.
| `from_str::<T>(text)` (`serde`) | `read`, then converts the result to `T`. |

Malformed text returns `Error::Syntax` with the byte offset; readers never invent values such as nulls for missing cells, and invalid input never panics. Documents nested deeper than 64 levels or with more than 100,000 items in one list return `Error::Limit` (change the limits with `read_with` / `decode_with` and `DecodeOptions::new().max_depth(n).max_collection(n)`). The encoders refuse values nested deeper than 64 levels, so they never write text a reader would reject.

## Values

Values use `jdogo::Value`:

| JSON | Rust |
|---|---|
| null | `Value::Null` |
| true, false | `Value::Bool(bool)` |
| string | `Value::String(String)` |
| integer | `Value::Int(i64)`, or `Value::BigInt(String)` beyond 64 bits (its exact decimal digits) |
| other number | `Value::Float(f64)` |
| list | `Value::Array(Vec<Value>)` |
| object | `Value::Object(Map)`, which keeps its keys in order |

`Value` converts from the Rust integer and float types (`u64` and `i128` beyond 64 bits become `BigInt`; an `f32` keeps its own shortest digits), strings, `Vec`, `Option` and `Map`, and the `jdogo!` macro builds values from JSON-like syntax. `from_json` and `to_json` convert between JSON text and `Value` with key order and big integers kept. `==` compares JSON values: 5 and 5.0 are equal (spec 2.1 rule 5.2), objects compare by their keys in order.

Numbers follow the spec: a whole float below 10^15 is written as an integer, other floats with the shortest digits in ECMAScript layout (`.5`, `1e-7`, `1e+21`), NaN and infinities as `null`, and a number too large for a 64-bit float (`1e999`) is a parse error. JDogo text is UTF-8; lengths and character classes in column choices follow UTF-16, as Java and JavaScript strings do, so every SDK picks the same columns.

## Not in this release

This crate is the codec. The AI helpers of the other SDKs (`ask()` and compute, the prompt builder and its instructions, the optimizer, MCP, context sync), the streaming reader and writer, and writing JDogo 1.x text are not included.

## Learn more

- [Rust on jdogo.dev](https://jdogo.dev/docs/sdk/rust): install, types, options, limits and errors
- [Service-to-service transfer](https://jdogo.dev/docs/use-transfer): measurements, setup and rollout
- [Format guide](https://jdogo.dev/docs/format) and the [specification](https://github.com/jdogo-dev/jdogo-spec)
- [Benchmarks](https://jdogo.dev/benchmarks): every payload, format and model, from recorded runs
- [Playground](https://jdogo.dev/playground): paste your own data and compare formats

## Development

```bash
git submodule update --init           # the shared fixtures, in spec/
cargo test --all-features             # every codec vector in spec/fixtures, byte for byte
JDOGO_RANDOM_ITERATIONS=200000 cargo test --release --test random   # longer property tests
cargo fmt --check && cargo clippy --all-targets --all-features -- -D warnings
```

`JDOGO_SPEC_DIR` points the tests at another checkout of jdogo-spec. `examples/bench.rs` and `examples/fuzzbridge.rs` are the Rust sides of the cross-language benchmark (`scripts/bench_codecs.py`) and of the cross-language fuzzers in the jdogo hub (`scripts/fuzz_codecs.py`); build them with `cargo build --release --examples`. They are not part of the published API. `scripts/gen_unicode_tables.go` regenerates the Unicode tables the column choices use.

## License

Apache 2.0
