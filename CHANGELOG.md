# Changelog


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
