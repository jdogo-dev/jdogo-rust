//! Errors.

use std::fmt;

/// What can go wrong while reading or writing JDogo.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Text that is not a valid JDogo document.
    Syntax {
        /// Byte offset in the text, after a byte-order mark and trailing line endings are removed.
        offset: usize,
        /// What was wrong.
        msg: String,
    },
    /// A document (or a value to encode) nests deeper, or holds more items, than the limits allow.
    Limit(String),
    /// Invalid JSON given to [`from_json`](crate::from_json).
    Json(String),
    /// A serde conversion failed (the `serde` feature).
    Serde(String),
    /// An invalid option, such as `time_deltas` with a mode other than `Mode::Compact`.
    InvalidArgument(String),
}

impl Error {
    /// The error's kind as the other SDKs name it: `SyntaxError`, `LimitError`, `JsonError`,
    /// `SerdeError` or `InvalidArgument`.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Error::Syntax { .. } => "SyntaxError",
            Error::Limit(_) => "LimitError",
            Error::Json(_) => "JsonError",
            Error::Serde(_) => "SerdeError",
            Error::InvalidArgument(_) => "InvalidArgument",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax { offset, msg } => {
                write!(f, "Invalid JDogo document at offset {offset}: {msg}")
            }
            Error::Limit(msg) => f.write_str(msg),
            Error::Json(msg) => write!(f, "invalid JSON: {msg}"),
            Error::Serde(msg) => write!(f, "serde: {msg}"),
            Error::InvalidArgument(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for Error {}
