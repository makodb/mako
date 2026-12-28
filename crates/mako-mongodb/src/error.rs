use bson::{doc, Bson, Document};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Execution,
    Preparation,
    ExpressionValidation,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub code: i32,
    pub name: &'static str,
    pub message: Vec<u8>,
    phase: Phase,
    // Paths whose membership bounds were evaluated before planning failed.
    // None means the message requires no further planner context.
    planner: Option<Box<[bson::FieldName]>>,
    duplicate_value: Option<Box<Document>>,
    extra: Option<Box<Document>>,
}

// Top-level string components are comparison bytes and may contain invalid
// UTF-8. MongoDB distinguishes their diagnostic spelling from keyValue.
fn collated_duplicate(
    mut key: Document,
    collation: &Document,
    message: &mut Vec<u8>,
    extra: &mut Document,
) -> Result<()> {
    message.extend_from_slice(b" collation: ");
    crate::bson_diagnostic::document(message, collation)?;
    message.extend_from_slice(b" dup key: ");
    let mut printable = Document::new();
    let mut flags = Vec::with_capacity(key.len());
    for (name, value) in key.iter_mut() {
        let encoded = matches!(value, Bson::String(_) | Bson::RawString(_));
        flags.push(encoded);
        if encoded {
            let bytes = crate::legacy_value::text(value).expect("string comparison key");
            let hex = crate::collation::key_hex(bytes);
            printable.insert(name, format!("CollationKey(0x{hex})"));
            *value = Bson::String(hex);
        } else {
            printable.insert(name, value.clone());
        }
    }
    crate::bson_diagnostic::document(message, &printable)?;
    extra.insert("keyValue", key);
    if flags.contains(&true) {
        extra.insert("hexEncoded", flags);
    }
    extra.insert("collation", collation);
    Ok(())
}

impl Error {
    pub fn new(code: i32, name: &'static str, message: impl Into<String>) -> Self {
        Self::from_bytes(code, name, message.into().into_bytes())
    }

    pub(crate) fn from_bytes(code: i32, name: &'static str, message: Vec<u8>) -> Self {
        Self {
            code,
            name,
            message,
            phase: Phase::Execution,
            planner: None,
            duplicate_value: None,
            extra: None,
        }
    }

    pub(crate) fn with_details(mut self, details: Document) -> Self {
        self.extra = Some(Box::new(details));
        self
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn from_primary(mut reply: Document) -> Self {
        let invalid = || Self::new(1, "InternalError", "invalid response to secondary output");
        let Ok(code) = reply.get_i32("code") else {
            return invalid();
        };
        let Some(message) = reply.remove("errmsg") else {
            return invalid();
        };
        let Some(bytes) = message.as_string_bytes() else {
            return invalid();
        };
        reply.remove("ok");
        reply.remove("code");
        // Keep the peer's codeName in the details. The local error's
        // fallback name has a static lifetime and must never be interned
        // from an arbitrary remote string.
        Self::from_bytes(code, "CommandFailed", bytes.to_vec()).with_details(reply)
    }

    pub(crate) fn with_code(mut self, code: i32, name: &'static str) -> Self {
        self.code = code;
        self.name = name;
        self
    }

    pub(crate) fn planning(self) -> Self {
        self.planned_paths(Box::default())
    }

    pub(crate) fn planned_paths(mut self, paths: Box<[bson::FieldName]>) -> Self {
        self.planner = Some(paths);
        self.before_execution()
    }

    pub(crate) fn with_plan_context(
        mut self,
        build: impl FnOnce(Box<[bson::FieldName]>) -> Result<Vec<u8>>,
    ) -> Self {
        let Some(paths) = self.planner.take() else {
            return self;
        };
        match build(paths) {
            Ok(mut text) => {
                text.extend_from_slice(b" :: caused by :: ");
                text.extend_from_slice(&self.message);
                self.message = text;
                self.before_execution()
            }
            Err(error) => error.before_execution(),
        }
    }

    pub fn bad_value(message: impl Into<String>) -> Self {
        Self::new(2, "BadValue", message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(115, "CommandNotSupported", message)
    }

    pub(crate) fn duplicate(value: Document) -> Self {
        let mut error = Self::new(11000, "DuplicateKey", "duplicate secondary index key");
        error.duplicate_value = Some(Box::new(value));
        error
    }

    pub(crate) fn with_duplicate_context(
        mut self,
        database: &str,
        collection: &str,
        spec: &Document,
    ) -> Self {
        let Some(value) = self.duplicate_value.take() else {
            return self;
        };
        let name = spec.get_str("name").expect("validated index name");
        let pattern = spec.get_document("key").expect("validated index pattern");
        let clustered = spec.get_bool("clustered") == Ok(true);
        let mut message =
            format!("E11000 duplicate key error collection: {database}.{collection}").into_bytes();
        if !clustered {
            message.extend_from_slice(format!(" index: {name}").as_bytes());
        }
        let mut extra = doc! {"keyPattern": pattern};
        if let Ok(locale) = spec.get_document("collation") {
            if let Err(error) = collated_duplicate(*value, locale, &mut message, &mut extra) {
                return error;
            }
        } else {
            message.extend_from_slice(b" dup key: ");
            if let Err(error) = crate::bson_diagnostic::document(&mut message, &value) {
                return error;
            }
            extra.insert("keyValue", *value);
        }
        if clustered {
            message.extend_from_slice(b" found value: {}");
            extra.insert("foundValue", Document::new());
        }
        self.message = message;
        self.extra = Some(Box::new(extra));
        self
    }

    pub(crate) fn with_context(self, context: &str) -> Self {
        self.with_context_bytes(context.as_bytes())
    }

    pub(crate) fn with_context_bytes(mut self, context: &[u8]) -> Self {
        let mut message = context.to_vec();
        message.extend_from_slice(b" :: caused by :: ");
        message.extend_from_slice(&self.message);
        self.message = message;
        self
    }

    pub(crate) fn before_execution(mut self) -> Self {
        self.phase = Phase::Preparation;
        self
    }

    pub(crate) fn expression_validation(mut self) -> Self {
        self.phase = Phase::ExpressionValidation;
        self
    }

    pub(crate) fn with_projection_context(self, name: &str) -> Self {
        // $set and $addFields finish parsing before a constant path is
        // validated. $project validates it while building the projection.
        if self.code == 40218 || (name != "$project" && self.phase == Phase::ExpressionValidation) {
            self
        } else {
            self.with_context(&format!("Invalid {name}"))
        }
    }

    pub(crate) fn during_execution(mut self) -> Self {
        self.phase = Phase::Execution;
        self
    }

    pub(crate) fn with_executor_context(self, context: &str) -> Self {
        // Plan selection and cursor restoration precede the command's executor
        // wrapper, even when a shared page method performs both phases.
        if self.phase == Phase::Preparation {
            self
        } else {
            self.with_context(context)
        }
    }

    pub(crate) fn index_dropped(name: &str) -> Self {
        Self::new(
            175,
            "QueryPlanKilled",
            format!("query plan killed :: index '{name}' dropped"),
        )
        .before_execution()
    }

    pub fn response(&self) -> Document {
        // The BSON error envelope is constructed after expression fallbacks
        // have run. A large diagnostic must not change what onError catches.
        let extra_size = match self
            .extra
            .as_ref()
            .map(|extra| crate::codec::encode(extra))
            .transpose()
        {
            Ok(extra) => extra.map_or(0, |bytes| bytes.len() - 5),
            Err(error) => return error.response(),
        };
        let size = 55 + self.name.len() + self.message.len() + extra_size;
        let limit = crate::MAX_BSON_BYTES + 16 * 1024;
        if size > limit {
            return Self::new(
                10334,
                "BSONObjectTooLarge",
                format!(
                    "BSONObj size: {size} (0x{size:X}) is invalid. Size must be between 0 and {limit}(16MB) First element: ok: 0.0"
                ),
            )
            .response();
        }
        let mut response = doc! { "ok": 0.0, "errmsg": Bson::from_string_bytes(self.message.clone()), "code": self.code, "codeName": self.name };
        if let Some(extra) = &self.extra {
            response.extend(extra.as_ref().clone());
        }
        response
    }

    pub(crate) fn write_result(self, index: usize, preceding_errors: usize) -> Document {
        let message = if preceding_errors >= 2 && self.message.len() > 1024 * 1024 {
            Vec::new()
        } else {
            self.message
        };
        let mut result = doc! {"index": index as i32, "code": self.code,
        "errmsg": Bson::from_string_bytes(message)};
        if let Some(extra) = self.extra {
            result.extend(*extra);
        }
        result
    }

    pub(crate) fn bulk_write_result(
        &self,
        index: usize,
        update: bool,
        preceding_errors: usize,
    ) -> Document {
        let message = if preceding_errors >= 2 && self.message.len() > 1024 * 1024 {
            Vec::new()
        } else {
            self.message.clone()
        };
        let mut result = doc! {"ok": 0.0, "idx": index as i32, "code": self.code, "errmsg": Bson::from_string_bytes(message)};
        if let Some(extra) = &self.extra {
            result.extend(extra.as_ref().clone());
        }
        result.insert("n", 0);
        if update {
            result.insert("nModified", 0);
        }
        result
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({}): {}",
            self.name,
            self.code,
            String::from_utf8_lossy(&self.message)
        )
    }
}

impl std::error::Error for Error {}

impl From<sto_rocksdb::Error> for Error {
    fn from(error: sto_rocksdb::Error) -> Self {
        match error {
            sto_rocksdb::Error::InvalidState(crate::storage::backend::raft::LOST) => Self::new(
                189,
                "PrimarySteppedDown",
                "primary stepped down during operation",
            ),
            sto_rocksdb::Error::InvalidState(crate::storage::backend::raft::UNKNOWN) => Self::new(
                11602,
                "InterruptedDueToReplStateChange",
                "replication interrupted while confirming write outcome",
            ),
            sto_rocksdb::Error::Conflict => Self::new(112, "WriteConflict", "transaction conflict"),
            sto_rocksdb::Error::Busy(reason) => Self::new(24, "LockTimeout", reason),
            sto_rocksdb::Error::Corruption(reason) => {
                Self::new(301, "DataCorruptionDetected", reason)
            }
            sto_rocksdb::Error::AlreadyExists => Self::new(11000, "DuplicateKey", "duplicate key"),
            sto_rocksdb::Error::TooLarge => Self::new(
                10334,
                "BSONObjectTooLarge",
                "storage transaction exceeds the current size limit",
            ),
            other => Self::new(1, "InternalError", format!("Mako storage: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_bytes_survive_context_and_wire_serialization() {
        let error = Error::from_bytes(2, "BadValue", b"a\xff\0z".to_vec())
            .planning()
            .with_plan_context(|_| Ok(b"query".to_vec()))
            .with_plan_context(|_| panic!("an attached plan context must not be rebuilt"))
            .with_executor_context("must not wrap preparation");
        let encoded = crate::codec::encode(&error.response()).unwrap();
        let decoded = crate::codec::decode(&encoded).unwrap();
        assert_eq!(
            decoded["errmsg"].as_string_bytes(),
            Some(b"query :: caused by :: a\xff\0z".as_slice())
        );
        assert_eq!(decoded.get_i32("code"), Ok(2));
    }
}
