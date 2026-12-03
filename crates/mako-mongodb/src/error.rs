use bson::{doc, Bson, Document};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Execution,
    Preparation,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub code: i32,
    pub name: &'static str,
    pub message: Vec<u8>,
    phase: Phase,
    planner: bool,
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
            planner: false,
        }
    }

    pub(crate) fn with_code(mut self, code: i32, name: &'static str) -> Self {
        self.code = code;
        self.name = name;
        self
    }

    pub(crate) fn planning(mut self) -> Self {
        self.planner = true;
        self.before_execution()
    }

    pub(crate) fn with_plan_context(self, build: impl FnOnce() -> Result<Vec<u8>>) -> Self {
        if !self.planner {
            return self;
        }
        match build() {
            Ok(mut text) => {
                text.extend_from_slice(b" :: caused by :: ");
                text.extend_from_slice(&self.message);
                Self::from_bytes(self.code, self.name, text).before_execution()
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

    pub(crate) fn with_context(mut self, context: &str) -> Self {
        let mut message = context.as_bytes().to_vec();
        message.extend_from_slice(b" :: caused by :: ");
        message.extend_from_slice(&self.message);
        self.message = message;
        self
    }

    pub(crate) fn before_execution(mut self) -> Self {
        self.phase = Phase::Preparation;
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

    pub fn response(&self) -> Document {
        // The BSON error envelope is constructed after expression fallbacks
        // have run. A large diagnostic must not change what onError catches.
        let size = 55 + self.name.len() + self.message.len();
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
        doc! { "ok": 0.0, "errmsg": Bson::from_string_bytes(self.message.clone()), "code": self.code, "codeName": self.name }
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
            sto_rocksdb::Error::Conflict => Self::new(112, "WriteConflict", "transaction conflict"),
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
            .with_plan_context(|| Ok(b"query".to_vec()))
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
