//! Byte-preserving legacy values used by MongoDB's server BSON codec.
use crate::{oid::ObjectId, spec::ElementType, Document};

/// Legacy payloads that cannot be represented by the UTF-8 client model.
/// The original BSON type is retained; these are not string or binary aliases.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "hashable", derive(Eq, Hash))]
pub enum RawLegacy {
    /// JavaScript source bytes.
    JavaScriptCode(Vec<u8>),
    /// Deprecated symbol bytes.
    Symbol(Vec<u8>),
    /// Regex pattern and options, without their terminating NUL bytes.
    RegularExpression { pattern: Vec<u8>, options: Vec<u8> },
    /// JavaScript source and its scope document.
    JavaScriptCodeWithScope { code: Vec<u8>, scope: Document },
    /// Deprecated namespace and object identifier.
    DbPointer { namespace: Vec<u8>, id: ObjectId },
    /// The complete outer payload of subtype 2, including any encoded inner
    /// length. MongoDB retains even noncanonical inner lengths verbatim.
    BinaryOld(Vec<u8>),
}

impl RawLegacy {
    /// The on-wire type, independent of UTF-8 validity.
    pub fn element_type(&self) -> ElementType {
        match self {
            Self::JavaScriptCode(_) => ElementType::JavaScriptCode,
            Self::Symbol(_) => ElementType::Symbol,
            Self::RegularExpression { .. } => ElementType::RegularExpression,
            Self::JavaScriptCodeWithScope { .. } => ElementType::JavaScriptCodeWithScope,
            Self::DbPointer { .. } => ElementType::DbPointer,
            Self::BinaryOld(_) => ElementType::Binary,
        }
    }
}
