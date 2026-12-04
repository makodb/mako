//! BSON field names are NUL-terminated byte strings on the server wire path.
//!
//! UTF-8 conversion is explicit. Hashing and ordering use the original bytes,
//! including for names that are not representable by a Rust string.
use std::{borrow::Borrow, cmp::Ordering, fmt, str::FromStr};

#[derive(Clone, Default, Hash, Eq)]
pub struct FieldName(Vec<u8>);

impl FieldName {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
    pub fn into_string(self) -> Result<String, std::string::FromUtf8Error> {
        String::from_utf8(self.0)
    }
    pub fn capacity(&self) -> usize {
        self.0.capacity()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn bytes(&self) -> impl Iterator<Item = u8> + '_ {
        self.0.iter().copied()
    }
    pub fn starts_with(&self, prefix: impl FieldPattern) -> bool {
        self.0.starts_with(prefix.bytes().as_ref())
    }
    pub fn ends_with(&self, suffix: impl FieldPattern) -> bool {
        self.0.ends_with(suffix.bytes().as_ref())
    }
    pub fn contains(&self, pattern: impl FieldPattern) -> bool {
        let pattern = pattern.bytes();
        pattern.is_empty()
            || self
                .0
                .windows(pattern.len())
                .any(|window| window == pattern.as_ref())
    }
    pub fn split(&self, separator: char) -> impl Iterator<Item = Self> + '_ {
        assert!(separator.is_ascii(), "field path separators must be ASCII");
        self.0
            .split(move |byte| *byte == separator as u8)
            .map(|part| Self(part.to_vec()))
    }
    pub fn parse<T: FromStr>(&self) -> Result<T, InvalidFieldNumber> {
        self.as_str()
            .and_then(|value| value.parse().ok())
            .ok_or(InvalidFieldNumber)
    }
}

#[derive(Debug)]
pub struct InvalidFieldNumber;
impl fmt::Display for InvalidFieldNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("field name is not a valid number")
    }
}
impl std::error::Error for InvalidFieldNumber {}

pub trait FieldPattern {
    fn bytes(&self) -> std::borrow::Cow<'_, [u8]>;
}
impl FieldPattern for char {
    fn bytes(&self) -> std::borrow::Cow<'_, [u8]> {
        let mut bytes = [0; 4];
        self.encode_utf8(&mut bytes).as_bytes().to_vec().into()
    }
}
impl FieldPattern for &str {
    fn bytes(&self) -> std::borrow::Cow<'_, [u8]> {
        self.as_bytes().into()
    }
}
impl FieldPattern for &FieldName {
    fn bytes(&self) -> std::borrow::Cow<'_, [u8]> {
        self.as_bytes().into()
    }
}

impl AsRef<[u8]> for FieldName {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl Borrow<[u8]> for FieldName {
    fn borrow(&self) -> &[u8] {
        &self.0
    }
}
impl<T: AsRef<[u8]> + ?Sized> PartialEq<T> for FieldName {
    fn eq(&self, other: &T) -> bool {
        self.0.as_slice() == other.as_ref()
    }
}
impl<T: AsRef<[u8]> + ?Sized> PartialOrd<T> for FieldName {
    fn partial_cmp(&self, other: &T) -> Option<Ordering> {
        Some(self.0.as_slice().cmp(other.as_ref()))
    }
}
impl Ord for FieldName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}
impl PartialEq<FieldName> for str {
    fn eq(&self, other: &FieldName) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}
impl PartialEq<FieldName> for &str {
    fn eq(&self, other: &FieldName) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}
impl PartialEq<FieldName> for String {
    fn eq(&self, other: &FieldName) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}
impl From<String> for FieldName {
    fn from(value: String) -> Self {
        Self(value.into_bytes())
    }
}
impl From<&str> for FieldName {
    fn from(value: &str) -> Self {
        Self(value.as_bytes().to_vec())
    }
}
impl From<&String> for FieldName {
    fn from(value: &String) -> Self {
        Self(value.as_bytes().to_vec())
    }
}
impl From<&FieldName> for FieldName {
    fn from(value: &FieldName) -> Self {
        value.clone()
    }
}
impl From<Vec<u8>> for FieldName {
    fn from(value: Vec<u8>) -> Self {
        Self(value)
    }
}
impl From<&[u8]> for FieldName {
    fn from(value: &[u8]) -> Self {
        Self(value.to_vec())
    }
}
impl From<FieldName> for crate::Bson {
    fn from(value: FieldName) -> Self {
        Self::from_string_bytes(value.into_bytes())
    }
}
impl fmt::Display for FieldName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(text) = self.as_str() {
            return formatter.write_str(text);
        }
        // Display is diagnostic only. The codec writes as_bytes() verbatim.
        for byte in &self.0 {
            if byte.is_ascii_graphic() || *byte == b' ' {
                write!(formatter, "{}", char::from(*byte))?;
            } else {
                write!(formatter, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}
impl fmt::Debug for FieldName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.as_str() {
            Some(text) => text.fmt(formatter),
            None => formatter
                .debug_tuple("FieldNameBytes")
                .field(&self.0)
                .finish(),
        }
    }
}
impl serde::Serialize for FieldName {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = self.as_str().ok_or_else(|| {
            serde::ser::Error::custom("non-UTF-8 field name requires the server BSON codec")
        })?;
        serializer.serialize_str(text)
    }
}
impl<'de> serde::Deserialize<'de> for FieldName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Into::into)
    }
}

pub trait FieldPath {
    fn join_names(&self, separator: &str) -> FieldName;
}
impl FieldPath for [FieldName] {
    fn join_names(&self, separator: &str) -> FieldName {
        let mut bytes = Vec::new();
        for (index, part) in self.iter().enumerate() {
            if index != 0 {
                bytes.extend_from_slice(separator.as_bytes());
            }
            bytes.extend_from_slice(part.as_bytes());
        }
        FieldName(bytes)
    }
}
