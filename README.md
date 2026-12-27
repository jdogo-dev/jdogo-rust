<p align="center">
  <a href="https://jdogo.dev">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://jdogo.dev/assets/readme/hero-dark.svg">
      <source media="(prefers-color-scheme: light)" srcset="https://jdogo.dev/assets/readme/hero-light.svg">
      <img alt="JDogo: 67 tokens vs TOON 83 and JSON 121 for the same five records" src="https://jdogo.dev/assets/readme/hero.svg" width="100%">
    </picture>
  </a>
</p>

<p align="center">
  <a href="https://crates.io/crates/jdogo"><img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/badges/crates.svg" alt="crates.io v3.1.1"></a>
  <a href="https://docs.rs/jdogo"><img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/badges/docsrs.svg" alt="docs.rs"></a>
  <a href="https://www.rust-lang.org"><img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/badges/rust-ver.svg" alt="Rust 1.75+"></a>
  <a href="https://github.com/jdogo-dev/jdogo-spec"><img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/badges/spec.svg" alt="Spec 2.3.2"></a>
  <a href="https://www.apache.org/licenses/LICENSE-2.0"><img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/badges/license.svg" alt="Apache-2.0"></a>
  <a href="https://youtu.be/r4_eN3yPzdk"><img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/badges/youtube.svg" alt="Watch Official Film"></a>
</p>

<p align="center">
  <strong>JDogo for Rust</strong> — Fastest JDogo encoder (27.7 MB/s), zero dependencies by default, optional <code>serde</code>.<br>
  Half the LLM tokens, smaller than gzipped Avro, 100% lossless · Byte-identical across 11 languages · Rust 1.75+.
</p>

<p align="center">
  <a href="https://jdogo.dev/playground"><strong>Playground</strong></a> ·
  <a href="https://jdogo.dev/docs/sdk/rust">Rust Docs</a> ·
  <a href="https://jdogo.dev/benchmarks">Benchmarks</a> ·
  <a href="https://jdogo.dev/docs/sdks">All 11 Languages</a>
</p>


<p align="center">
  <a href="https://youtu.be/r4_eN3yPzdk">
    <img src="https://raw.githubusercontent.com/jdogo-dev/jdogo/main/docs/images/readme/launch-film-thumb.jpg" alt="Watch JDogo 3.0 Official Launch Film on YouTube (−53.6% tokens, smaller than Avro, zero code changes)" width="85%">
  </a><br>
  <sub><a href="https://youtu.be/r4_eN3yPzdk">▶ Watch the official JDogo 3.0 launch film on YouTube (1:47)</a></sub>
</p>

---

## Install & Quick Start

```toml
[dependencies]
jdogo = "3.0"
# Or with serde support for your own Serialize / Deserialize structs:
jdogo = { version = "3.0", features = ["serde"] }
```

```rust
use jdogo::{jdogo, Value};

let orders = jdogo!([
    {"id": 1001, "status": "shipped", "total": 20},
    {"id": 1002, "status": "pending", "total": 25.5}
]);
let text = jdogo::encode(&orders)?;
// "@id,status,total\n1001,shipped,20\n1002,pending,25.5"

let back = jdogo::decode(&text)?;
assert_eq!(back, orders);
# Ok::<(), jdogo::Error>(())
```

With `features = ["serde"]`:
```rust,ignore
#[derive(serde::Serialize, serde::Deserialize)]
struct Order { id: u64, status: String, total: f64 }

let text = jdogo::to_string(&orders)?;
let back: Vec<Order> = jdogo::from_str(&text)?;
```

---

## Why Rust services use JDogo

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://jdogo.dev/assets/readme/wire-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://jdogo.dev/assets/readme/wire-light.svg">
    <img alt="Wire size after gzip across 200 payloads: JDogo 332 KB vs Avro 417 KB vs JSON 480 KB" src="https://jdogo.dev/assets/readme/wire.svg" width="100%">
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://jdogo.dev/assets/readme/sdk-speed-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://jdogo.dev/assets/readme/sdk-speed-light.svg">
    <img alt="JDogo 3.0.1 codec throughput across all 10 SDKs" src="https://jdogo.dev/assets/readme/sdk-speed.svg" width="100%">
  </picture>
</p>

- **−53.6% LLM prompt tokens** vs. minified JSON and **−30.9%** vs. TOON 4.4 (`o200k`).
- **30.8% smaller than gzipped JSON** and **20.5% smaller than gzipped Avro**, with **no schema registry**.
- **200/200 lossless round trips** (`Value::BigInt` for arbitrary-size integers, exact key order, JSON-compatible).
- **27.7 MB/s encode · 62.0 MB/s decode** across the 206-value conformance suite.

---

## Modes, timestamps & security limits

```rust,ignore
use jdogo::{EncodeOptions, DecodeOptions, Mode};

// Readable mode or delta-encoded UTC timestamps (+t / +t3):
let text = jdogo::encode_with(&events, &EncodeOptions::new().time_deltas(true))?;
let readable = jdogo::encode_readable(&events)?;

// Safe by default (Spec 2.3.2): depth <= 64, collection <= 100k, expansion <= 50M chars
let val = jdogo::decode_with(&untrusted, &DecodeOptions::new().max_expansion(50_000_000))?;
```

Full API & examples: **[jdogo.dev/docs/sdk/rust](https://jdogo.dev/docs/sdk/rust)** · **[docs.rs/jdogo](https://docs.rs/jdogo)**.

---

## Compute: exact answers from a model's expression

A model writes a short query (`sum(amount) where status = "PAID"`) instead of the number, and `jdogo::compute` runs it over the data exactly: sums add each value as the decimal it is written as (0.1 + 0.2 is 0.3; whole totals past 2^53 stay exact), and `verify_result` recounts the answer with a second, simpler evaluator. The same grammar, results and schema card as the Python, TypeScript and Java SDKs (spec `fixtures/compute_vectors.json`).

```rust
use jdogo::{compute, jdogo, Value};

let rows = jdogo!([{"status": "PAID", "amount": 0.1}, {"status": "PAID", "amount": 0.2}, {"status": "DUE", "amount": 5}]);
let prompt = compute::format_compute_prompt("What is the paid total?", &rows); // send with any client
let expr = compute::parse_compute_answer("sum(amount) where status = \"PAID\"").unwrap(); // the model's reply
let r = compute::run_compute(&expr, &rows);
assert_eq!(r.value, Value::Float(0.3));
assert_eq!(compute::verify_result(&expr, &rows, &r.value), "passed");
# let _ = prompt;
```

`compute::format_full_compute_prompt(question, &rows)` puts the data itself in the prompt, as readable JDogo, instead of the schema card (the `full` view of the other SDKs): more input tokens, but the model sees the values.

There is no `ask()`: this crate has no model client, so you send the prompt yourself.

---

## Not in this release

This crate is the codec plus compute. The other AI helpers of the other SDKs (`ask()`, the prompt builder, the optimizer, MCP, context sync), the streaming reader and writer, and writing JDogo 1.x text are not included.

<details>
<summary><strong>Values and type mapping</strong></summary>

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

</details>

<details>
<summary><strong>Development & testing</strong></summary>

```bash
git clone --recurse-submodules https://github.com/jdogo-dev/jdogo-rust
cd jdogo-rust
cargo test --all-features
```

</details>

## More from JDogo

This package is one part of JDogo. Around the same format:

- **MCP proxy, no code changes.** [`@jdogo/mcp-proxy`](https://github.com/jdogo-dev/jdogo-mcp-proxy) sits in front of any MCP server in Claude Code, Cursor or Codex: smaller tool results, big tables kept as handles the agent asks exact questions of, only the changes on later calls, exported files as handles (`lens`), and opt-in fresh answers in long sessions. Start with `npx -y @jdogo/mcp-proxy init --client codex` (or `claude`, `cursor`).
- **Exact answers.** The compute in this SDK is the same computation and check the proxy's `jdogo_ctx` and `lens` use: the model writes a query, JDogo computes it over every row and checks the result. See [grounded compute](https://jdogo.dev/docs/grounded-compute). Known issue in proxy 4.4.0: arithmetic between columns (`price * qty`) is done in floating point and can be off while the answer says checked; the fix is [in review](https://github.com/jdogo-dev/jdogo-mcp-proxy/pull/34).
- **Measured in long agent sessions.** With data that changed every turn, agents using the proxy's handles and refresh policy answered 316 of 432 questions correctly against 182 with raw JSON (Claude Haiku) and 90 of 96 against 76 (Codex); simulated workloads, limits on the [benchmarks page](https://jdogo.dev/benchmarks#lsTitle).
- **Try it** in the [playground](https://jdogo.dev/playground), or read the [docs](https://jdogo.dev/docs).

## License

[Apache-2.0](LICENSE)
