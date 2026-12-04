//! JDogo for Rust: a compact, lossless text format for JSON-like data, aimed at LLM prompts and APIs.
//!
//! This crate implements the JDogo spec 2.3.0 codec and writes the same bytes as the Java, Python,
//! TypeScript, Go, Dart and Swift SDKs on every shared conformance vector.
//!
//! A list of objects becomes a table whose structure appears once, in a header:
//!
//! ```
//! use jdogo::jdogo;
//!
//! let rows = jdogo!([
//!     {"id": 1, "name": "Ana", "city": "Paris"},
//!     {"id": 2, "name": "Bo", "city": "Oslo"}
//! ]);
//! let text = jdogo::encode(&rows)?;
//! assert_eq!(text, "@id,name,city\n1,Ana,Paris\n2,Bo,Oslo");
//! assert_eq!(jdogo::read(&text)?, rows);
//! # Ok::<(), jdogo::Error>(())
//! ```
//!
//! Values use [`Value`]: null, booleans, 64-bit integers, exact big integers, floats, strings, lists and
//! [`Map`] (an object that keeps its key order). With the `serde` feature, [`to_string`] and
//! [`from_str`] encode and decode any `Serialize` / `Deserialize` type.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod decode;
mod encode;
mod error;
mod legacy;
mod number;
mod readable;
#[cfg(feature = "serde")]
mod serde_support;
mod text;
mod timecol;
mod unicode_tables;
mod value;

pub use error::Error;
#[cfg(feature = "serde")]
pub use serde_support::{from_str, from_str_with, from_value, to_string, to_value};
pub use value::{from_json, to_json, Map, Value};

/// The README's examples, compiled and run as doc tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

use legacy::{looks_v1, LegacyReader, TYPED_DOC_MARKER, TYPED_V1_HEADER};

/// The JDogo specification this crate implements.
pub const SPEC_VERSION: &str = "2.3.0";

/// The readers' default depth limit, the same in every SDK: documents nested deeper are refused. The
/// encoders refuse values nested deeper, so they never write text a reader would reject.
pub const MAX_DEPTH: usize = 64;

/// The readers' default size limit, the same in every SDK: one list or table may hold at most this
/// many items.
pub const MAX_COLLECTION: usize = 100_000;

// ------------------------------------------------------------------ writing

/// Options for [`encode_with`] and [`encode_typed_with`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// Write columns of canonical UTC timestamps (`2026-11-01T08:05:51Z`, or with exactly three
    /// fraction digits) as `+t` / `+t3` differences (spec 2.2). Readers that only know spec 2.1 reject
    /// such documents, so turn it on once every reader is on 2.2.
    pub time_deltas: bool,
}

impl EncodeOptions {
    /// The default options: no time columns.
    pub fn new() -> EncodeOptions {
        EncodeOptions::default()
    }

    /// Turns time columns on or off.
    pub fn time_deltas(mut self, on: bool) -> EncodeOptions {
        self.time_deltas = on;
        self
    }
}

/// Returns the compact JDogo document for `v`: the lossless default format, the same bytes the other
/// SDKs write. [`read`] or [`decode`] gives the value back.
///
/// Fails only with [`Error::Limit`] when `v` nests deeper than [`MAX_DEPTH`].
pub fn encode(v: &Value) -> Result<String, Error> {
    encode_with(v, &EncodeOptions::default())
}

/// [`encode`] with options.
pub fn encode_with(v: &Value, opts: &EncodeOptions) -> Result<String, Error> {
    value::check_depth(v, 0, MAX_DEPTH)?;
    Ok(encode::encode_compact(v, opts.time_deltas))
}

/// Returns typed JDogo: the line `!JDOGO/2 @doc` followed by the compact document. Null is written as
/// `!JDOGO/2 @mode TYPED` and a line `null`, as Java writes it.
pub fn encode_typed(v: &Value) -> Result<String, Error> {
    encode_typed_with(v, &EncodeOptions::default())
}

/// [`encode_typed`] with options.
pub fn encode_typed_with(v: &Value, opts: &EncodeOptions) -> Result<String, Error> {
    let text = encode_with(v, opts)?;
    if v.is_null() {
        return Ok(format!("{TYPED_V1_HEADER}\nnull"));
    }
    Ok(format!("{TYPED_DOC_MARKER}\n{text}"))
}

/// Writes one value on one line, readable on its own (spec 2.1 section 2): a context value or a tool
/// payload. A string that would start a document, or read as another type, is quoted.
pub fn encode_value(v: &Value) -> Result<String, Error> {
    value::check_depth(v, 0, MAX_DEPTH)?;
    Ok(encode::write_inline(v, false, true))
}

/// Options for [`encode_readable_with`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ReadableOptions {
    /// Keep columns verbatim when the question quotes one of their values, so a model can match the
    /// text it was asked about.
    pub question: Option<String>,
    /// Keep wide sparse rows as one table instead of `@:` record lines.
    pub dense_rows: bool,
}

impl ReadableOptions {
    /// The default options.
    pub fn new() -> ReadableOptions {
        ReadableOptions::default()
    }

    /// Sets the question the document will be asked with.
    pub fn question(mut self, q: impl Into<String>) -> ReadableOptions {
        self.question = Some(q.into());
        self
    }

    /// Keeps wide sparse rows as one table.
    pub fn dense_rows(mut self, on: bool) -> ReadableOptions {
        self.dense_rows = on;
        self
    }
}

/// Returns readable JDogo: full key names and values, with no differences, dictionaries or ditto
/// marks. It is larger than [`encode`]'s output but easy to read in logs and prompts, and every reader
/// decodes it. The output is the same as Java's `DocCodec.encodeLegibleKeys`, Python's
/// `encode_readable` and TypeScript's `encodeReadable`.
pub fn encode_readable(v: &Value) -> Result<String, Error> {
    encode_readable_with(v, &ReadableOptions::default())
}

/// [`encode_readable`] with options.
pub fn encode_readable_with(v: &Value, opts: &ReadableOptions) -> Result<String, Error> {
    value::check_depth(v, 0, MAX_DEPTH)?;
    Ok(readable::encode_readable(
        v,
        opts.question.as_deref().unwrap_or(""),
        opts.dense_rows,
    ))
}

// ------------------------------------------------------------------ reading

/// Limits for [`decode_with`] and [`read_with`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DecodeOptions {
    /// How deeply a document may nest (default [`MAX_DEPTH`]).
    pub max_depth: usize,
    /// How many items one list or table may hold (default [`MAX_COLLECTION`]).
    pub max_collection: usize,
}

impl Default for DecodeOptions {
    fn default() -> DecodeOptions {
        DecodeOptions {
            max_depth: MAX_DEPTH,
            max_collection: MAX_COLLECTION,
        }
    }
}

impl DecodeOptions {
    /// The default limits.
    pub fn new() -> DecodeOptions {
        DecodeOptions::default()
    }

    /// Sets the depth limit.
    pub fn max_depth(mut self, n: usize) -> DecodeOptions {
        self.max_depth = n;
        self
    }

    /// Sets the size limit.
    pub fn max_collection(mut self, n: usize) -> DecodeOptions {
        self.max_collection = n;
        self
    }
}

/// Reads a JDogo document, which includes any JSON text. Empty or whitespace-only text reads as null.
/// Text that is not a valid document returns [`Error::Syntax`]; `decode` never falls back to a looser
/// reading. Use [`read`] to also accept typed JDogo and text written by JDogo 1.x.
pub fn decode(text: &str) -> Result<Value, Error> {
    decode_with(text, &DecodeOptions::default())
}

/// [`decode`] with limits.
pub fn decode_with(text: &str, opts: &DecodeOptions) -> Result<Value, Error> {
    decode::decode_document(text, opts.max_depth, opts.max_collection)
}

/// The default reader (spec 2.1 section 10): it ignores a byte-order mark, reads typed JDogo
/// (`!JDOGO/2`) and documents, and reads text as JDogo 1.x only when it is not a valid document and
/// carries a 1.x marker. Anything else that does not parse returns the document reader's error.
pub fn read(text: &str) -> Result<Value, Error> {
    read_with(text, &DecodeOptions::default())
}

/// [`read`] with limits.
pub fn read_with(text: &str, opts: &DecodeOptions) -> Result<Value, Error> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let legacy = LegacyReader {
        max_depth: opts.max_depth,
        max_collection: opts.max_collection,
    };
    if text.trim().starts_with("!JDOGO/2") {
        return legacy.decode_typed(text);
    }
    match decode::decode_document(text, opts.max_depth, opts.max_collection) {
        Err(_) if looks_v1(text) => legacy.decode_v1(text),
        r => r,
    }
}
