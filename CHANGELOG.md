# Changelog

## v2.4.0 (unreleased)

First release, in step with JDogo 2.4.0 for Python, TypeScript, Go, Dart and Swift.

- The codec for JDogo spec 2.3.0: `encode` (compact, with `EncodeOptions::time_deltas` for spec 2.2 time columns), `encode_readable` (with `ReadableOptions` question and dense rows), `encode_typed`, `encode_value`, `decode` and `read` (typed JDogo and the JDogo 1.x reader as the spec requires), with configurable depth and size limits.
- The value model: `Value` with exact big integers and `Map`, an object that keeps its key order; `from_json` / `to_json`; the `jdogo!` macro.
- Optional `serde` feature: `to_string`, `from_str`, `to_value`, `from_value` for any `Serialize` / `Deserialize` type.
- Passes every codec vector in jdogo-spec byte for byte: `conformance_encode_vectors` (206 values, 251 readable variants), `conformance_tests`, `conformance_wire_vectors`, `value_vectors`, `number_vectors`, `read_vectors`, `time_vectors` and `read_edge_cases` (63 cases, plus 17 cases the SDKs read as Python and TypeScript do).
- No dependencies by default, no `unsafe`, Rust 1.75 or newer.
