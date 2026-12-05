//! The `serde` feature: encode and decode any `Serialize` / `Deserialize` type through serde_json.
//!
//! A value is serialized to JSON text by serde_json, so struct fields keep their declared order, then
//! read by this crate's own JSON reader, which keeps that order and every integer exactly. Decoding goes
//! the other way. Map types keep the order they iterate in: use `BTreeMap` (sorted) or an ordered map
//! for stable output, not `HashMap`.

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::Error;
use crate::value::{from_json, Value};
use crate::{decode_with, encode, DecodeOptions};

/// Converts any `Serialize` value to a [`Value`], keeping struct field order.
pub fn to_value<T: Serialize + ?Sized>(v: &T) -> Result<Value, Error> {
    let json = serde_json::to_string(v).map_err(|e| Error::Serde(e.to_string()))?;
    from_json(&json)
}

/// Converts a [`Value`] to any `Deserialize` type.
pub fn from_value<T: DeserializeOwned>(v: &Value) -> Result<T, Error> {
    serde_json::from_str(&v.to_json()).map_err(|e| Error::Serde(e.to_string()))
}

/// Encodes any `Serialize` value as a compact JDogo document ([`encode`](crate::encode)).
pub fn to_string<T: Serialize + ?Sized>(v: &T) -> Result<String, Error> {
    encode(&to_value(v)?)
}

/// Reads JDogo text as [`read`](crate::read) does and converts the result to `T`.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, Error> {
    from_str_with(text, &DecodeOptions::default())
}

/// [`from_str`] with reader limits.
pub fn from_str_with<T: DeserializeOwned>(text: &str, opts: &DecodeOptions) -> Result<T, Error> {
    from_value(&decode_with(text, opts)?)
}
