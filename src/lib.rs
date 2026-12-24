//! JDogo for Rust: a compact, lossless text format for JSON-like data, aimed at LLM prompts and APIs.
//!
//! This crate implements the JDogo spec 2.3.2 codec and writes the same bytes as the Java, Python,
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
//! assert_eq!(jdogo::decode(&text)?, rows);
//! # Ok::<(), jdogo::Error>(())
//! ```
//!
//! Values use [`Value`]: null, booleans, 64-bit integers, exact big integers, floats, strings, lists and
//! [`Map`] (an object that keeps its key order). With the `serde` feature, [`to_string`] and
//! [`from_str`] encode and decode any `Serialize` / `Deserialize` type.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod compute;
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
pub const SPEC_VERSION: &str = "2.3.2";

/// The readers' default depth limit, the same in every SDK: documents nested deeper are refused. The
/// encoders refuse values nested deeper, so they never write text a reader would reject.
pub const MAX_DEPTH: usize = 64;

/// The readers' default size limit, the same in every SDK: one list or table may hold at most this
/// many items.
pub const MAX_COLLECTION: usize = 100_000;

/// The default number of characters a document may copy through column constants, dictionaries,
/// prefixes, suffixes and `^` cells (spec 2.3.2 section 8).
pub const MAX_EXPANSION: u64 = 50_000_000;

// ------------------------------------------------------------------ writing

/// The form [`encode_with`] writes, the same three in every JDogo SDK.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The smallest lossless text (the default).
    #[default]
    Compact,
    /// Full key names and values, for logs and prompts ([`encode_readable`] without its options).
    Readable,
    /// The compact text after a `!JDOGO/2 @doc` line.
    Typed,
}

/// Options for [`encode_with`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// The form to write (default [`Mode::Compact`]).
    pub mode: Mode,
    /// Write columns of canonical UTC timestamps (`2026-11-01T08:05:51Z`, or with exactly three
    /// fraction digits) as `+t` / `+t3` differences (spec 2.2). Readers that only know spec 2.1 reject
    /// such documents, so turn it on once every reader is on 2.2. Works with [`Mode::Compact`] only.
    pub time_deltas: bool,
}

impl EncodeOptions {
    /// The default options: no time columns.
    pub fn new() -> EncodeOptions {
        EncodeOptions::default()
    }

    /// Sets the form to write.
    pub fn mode(mut self, mode: Mode) -> EncodeOptions {
        self.mode = mode;
        self
    }

    /// Turns time columns on or off.
    pub fn time_deltas(mut self, on: bool) -> EncodeOptions {
        self.time_deltas = on;
        self
    }
}

/// Returns the compact JDogo document for `v`: the lossless default format, the same bytes the other
/// SDKs write. [`decode`] gives the value back. [`encode_with`] picks another [`Mode`].
///
/// Fails only with [`Error::Limit`] when `v` nests deeper than [`MAX_DEPTH`].
pub fn encode(v: &Value) -> Result<String, Error> {
    encode_with(v, &EncodeOptions::default())
}

/// [`encode`] with options: `encode_with(&v, &EncodeOptions::new().mode(Mode::Readable))`.
///
/// Fails with [`Error::InvalidArgument`] for `time_deltas` with a mode other than [`Mode::Compact`].
pub fn encode_with(v: &Value, opts: &EncodeOptions) -> Result<String, Error> {
    if opts.time_deltas && opts.mode != Mode::Compact {
        return Err(Error::InvalidArgument(
            "time_deltas works with Mode::Compact only".into(),
        ));
    }
    value::check_depth(v, 0, MAX_DEPTH)?;
    Ok(match opts.mode {
        Mode::Compact => encode::encode_compact(v, opts.time_deltas),
        Mode::Readable => readable::encode_readable(v, "", false),
        Mode::Typed if v.is_null() => format!("{TYPED_V1_HEADER}\nnull"),
        Mode::Typed => format!("{TYPED_DOC_MARKER}\n{}", encode::encode_compact(v, false)),
    })
}

/// Returns typed JDogo: the line `!JDOGO/2 @doc` followed by the compact document. Null is written as
/// `!JDOGO/2 @mode TYPED` and a line `null`, as Java writes it.
#[deprecated(
    since = "3.0.0",
    note = "use encode_with(v, &EncodeOptions::new().mode(Mode::Typed)); kept until 3.1"
)]
pub fn encode_typed(v: &Value) -> Result<String, Error> {
    encode_with(v, &EncodeOptions::new().mode(Mode::Typed))
}

/// [`encode_typed`] with options.
#[deprecated(
    since = "3.0.0",
    note = "use encode_with with Mode::Typed; kept until 3.1"
)]
pub fn encode_typed_with(v: &Value, opts: &EncodeOptions) -> Result<String, Error> {
    value::check_depth(v, 0, MAX_DEPTH)?;
    let text = encode::encode_compact(v, opts.time_deltas);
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
    /// How many characters a document may copy through column constants, dictionaries, prefixes, suffixes
    /// and `^` cells (default [`MAX_EXPANSION`], spec 2.3.2 section 8).
    pub max_expansion: u64,
    /// Read compact and readable documents and JSON only, as [`decode`] did in 2.x: typed and 1.x text
    /// return [`Error::Syntax`]. For input that must be a document (default `false`).
    pub document_only: bool,
}

impl Default for DecodeOptions {
    fn default() -> DecodeOptions {
        DecodeOptions {
            max_depth: MAX_DEPTH,
            max_collection: MAX_COLLECTION,
            max_expansion: MAX_EXPANSION,
            document_only: false,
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

    /// Reads documents and JSON only, as 2.x `decode` did.
    pub fn document_only(mut self, on: bool) -> DecodeOptions {
        self.document_only = on;
        self
    }

    /// Sets the size limit.
    pub fn max_collection(mut self, n: usize) -> DecodeOptions {
        self.max_collection = n;
        self
    }

    /// Sets the expansion limit.
    pub fn max_expansion(mut self, n: u64) -> DecodeOptions {
        self.max_expansion = n;
        self
    }
}

/// Reads JDogo text, the same in every JDogo SDK: compact, readable and typed (`!JDOGO/2`) text, any
/// JSON, and text written by JDogo 1.x when it is not a valid document and carries a 1.x marker (spec
/// 2.1 section 10). A byte-order mark is ignored and empty or whitespace-only text reads as null.
/// Invalid text returns [`Error::Syntax`], a limit [`Error::Limit`]; `decode` never makes up values.
pub fn decode(text: &str) -> Result<Value, Error> {
    decode_with(text, &DecodeOptions::default())
}

/// [`decode`] with limits.
pub fn decode_with(text: &str, opts: &DecodeOptions) -> Result<Value, Error> {
    if opts.document_only {
        return decode::decode_document(
            text,
            opts.max_depth,
            opts.max_collection,
            opts.max_expansion,
        );
    }
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let legacy = LegacyReader {
        max_depth: opts.max_depth,
        max_collection: opts.max_collection,
        max_expansion: opts.max_expansion,
    };
    if text.trim().starts_with("!JDOGO/2") {
        return legacy.decode_typed(text);
    }
    match decode::decode_document(
        text,
        opts.max_depth,
        opts.max_collection,
        opts.max_expansion,
    ) {
        // a limit is the answer, not a sign of 1.x text
        Err(Error::Syntax { .. }) if looks_v1(text) => legacy.decode_v1(text),
        r => r,
    }
}

/// [`decode`], under its 2.x name.
#[deprecated(
    since = "3.0.0",
    note = "use decode, which reads the same text since 3.0; kept until 3.1"
)]
pub fn read(text: &str) -> Result<Value, Error> {
    decode(text)
}

/// [`decode_with`], under its 2.x name.
#[deprecated(since = "3.0.0", note = "use decode_with; kept until 3.1")]
pub fn read_with(text: &str, opts: &DecodeOptions) -> Result<Value, Error> {
    decode_with(text, opts)
}
