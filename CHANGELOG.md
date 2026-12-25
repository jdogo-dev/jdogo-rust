# Changelog

## Unreleased

- `Cargo.lock`: serde 1.0.229 (yanked) -> 1.0.230. Only the repository's own builds and tests use the lock file; users of the crate are not affected.

## v3.1.1 (2026-12-25)

All 11 JDogo SDKs are released together as 3.1.1, on jdogo-spec `471a217`. The only code change is in jdogo-js (TypeScript / JavaScript).

- No changes in this SDK; it is released so every SDK keeps one version.

## v3.1.0 (2026-12-24)

All 11 JDogo SDKs are released together as 3.1.0, on jdogo-spec `471a217` (218 shared compute cases).

- **Compute (`jdogo::compute`), ported from the Python, TypeScript and Java SDKs.** `run_compute` parses a model's query expression (count, count distinct, sum, avg, min, max, median, group by with top / bottom / rank / having, ratio, percent; filters with `= != < <= > >= in and or not is null / is missing / is present`, nested fields and list items) and runs it over a list of records; model text is never executed. `run_compute_with_refs` also returns the ID (or index) of up to 1,000 matching rows. `verify_result` recounts the answer with a second, simpler evaluator (`passed`, `mismatch: ...` or `not checked: ...`). Also `schema_card`, `format_compute_prompt`, `format_routing_prompt`, `parse_compute_answer`, `question_for_compute`, `is_need_rows`, `is_group_by_query`, `find_id_column` and the `COMPUTE_INSTRUCTION` / `COMPUTE_ROUTING_INSTRUCTION` text. There is no `ask()`: the crate has no model client.
- **Exact sums**, as in jdogo-js 3.0.3 and the Python and Java SDKs: `sum` adds each value as the decimal it is written as (0.1 + 0.2 is 0.3, whole totals past 2^53 are exact, a total no float holds comes back as `Value::BigInt` or its digits in a `Value::String`); `avg` divides the exact total; `median` takes the midpoint without overflow; an infinite or NaN value in an aggregate is an "out of range" error; `verify_result` recounts whole sums exactly, so a rounded total is a mismatch. No new dependency: a small decimal type in the crate does the arithmetic.
- **Group-by and the check use exact totals.** `top` / `bottom` / `rank` group scores for `sum` and `avg` come from the exact total, so 1e14 + 0.001 - 1e14 ranks as 0.001 (it ranked as 0 before), and equal scores tie exactly instead of within 1e-9; `verify_result` recounts decimal sums as written and takes `avg` from the exact total, so a correct 0.001 is no longer reported as a mismatch.
- **Full-data compute prompt:** `compute::format_full_compute_prompt(question, data)` builds the compute prompt with the data itself, as readable JDogo with its row count and the instruction that explains it (rows numbered from 20 rows), instead of the schema card. The text is byte for byte the `full` view of Python's `format_compute_prompt` and of TypeScript's and Java's `formatComputePrompt`; tests compare it with 19 prompts written by Python.
- Tests run all 218 shared compute vectors of spec commit `471a217` and both instruction texts.
- The crates.io page links to https://jdogo.dev (`homepage`).

## v3.0.2 (2026-12-08)

Spec 2.3.2. No output changes: every document is written with the same bytes as 3.0.1.

- **serde_json 1.0.157 or later** for the `serde` feature (RUSTSEC-2026-0649, RUSTSEC-2026-0650; was 1.0.120).
- The README examples compile again as doc tests.
- Tests run the shared vectors of spec commit `89e5317` (6 new API cases).

## v3.0.1 (2026-12-06)

Spec 2.3.2. No output changes: every document is written with the same bytes as 3.0.0.

- **Security: expansion limit (spec 2.3.2 section 8).** Column constants, dictionary entries, prefixes, suffixes and `^` cells let a short document stand for far more data, and the decoder cloned each copy: a 0.3 MB document took 13 s and 9.7 GB of memory to decode. `decode` now counts what these copy and returns `Error::Limit` past 50,000,000 characters (`DecodeOptions::max_expansion`, `MAX_EXPANSION`); that document now fails at once.
- A limit error is no longer retried as 1.x text.
## v3.0.0 (2026-12-05)

The first release, with the 3.0 names that every JDogo SDK shares. It implements spec 2.3.1 and writes the same bytes as the Java, Python, TypeScript, Go, Dart and Swift SDKs.

- **`encode_with` takes a mode:** `EncodeOptions::new().mode(Mode::Readable)` or `Mode::Typed`; `Mode::Compact` is the default. `time_deltas` with another mode returns the new `Error::InvalidArgument`.
- **`decode` reads everything** (typed JDogo, documents, any JSON, and JDogo 1.x when the text carries a 1.x marker), as `decode` does in every SDK; `from_str` uses it. `read`, `read_with`, `encode_typed` and `encode_typed_with` remain as deprecated aliases until 3.1. `DecodeOptions::new().document_only(true)` keeps 2.x `decode`: documents and JSON only.
- `SPEC_VERSION` is `2.3.1` (it said 2.3.0). Tests run the shared 3.0 API vectors (`spec/fixtures/api_vectors.json`, 56 cases).
- CI reads the private `jdogo-spec` with the `SUBMODULES_TOKEN` secret.

Spec 2.3.1 (round trips), in step with Java, Python, TypeScript, Go, Dart and Swift:
- Record lines (`@:`) read a list or object followed by another field (`a=[1] b=2` failed), and write a fraction with its leading zero (`b=-0.25`; `-.25` read back as text).
- The readable encoder quotes a prefix/suffix middle that starts with `~` or `^` (it read back as null or a ditto mark).
- A top-level string that starts with U+FEFF or `!JDOGO/` is quoted (the BOM was dropped; `"!JDOGO/2 @mode TYPED"` read back as null).
- Tests: the shared `round_trip_vectors.json`; the property tests no longer skip these cases.

The codec, built as v2.4.0 and never published:

- The codec for JDogo spec 2.3.0: `encode` (compact, with `EncodeOptions::time_deltas` for spec 2.2 time columns), `encode_readable` (with `ReadableOptions` question and dense rows), `encode_typed`, `encode_value`, `decode` and `read` (typed JDogo and the JDogo 1.x reader as the spec requires), with configurable depth and size limits.
- The value model: `Value` with exact big integers and `Map`, an object that keeps its key order; `from_json` / `to_json`; the `jdogo!` macro.
- Optional `serde` feature: `to_string`, `from_str`, `to_value`, `from_value` for any `Serialize` / `Deserialize` type.
- Passes every codec vector in jdogo-spec byte for byte: `conformance_encode_vectors` (206 values, 251 readable variants), `conformance_tests`, `conformance_wire_vectors`, `value_vectors`, `number_vectors`, `read_vectors`, `time_vectors` and `read_edge_cases` (63 cases, plus 17 cases the SDKs read as Python and TypeScript do).
- No dependencies by default, no `unsafe`, Rust 1.75 or newer.
