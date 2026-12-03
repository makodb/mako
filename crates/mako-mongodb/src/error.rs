use bson::{doc, Document};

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
    pub message: String,
    phase: Phase,
}

impl Error {
    pub fn new(code: i32, name: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            name,
            message: message.into(),
            phase: Phase::Execution,
        }
    }

    pub fn bad_value(message: impl Into<String>) -> Self {
        Self::new(2, "BadValue", message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(115, "CommandNotSupported", message)
    }

    pub(crate) fn with_context(mut self, context: &str) -> Self {
        self.message = format!("{context} :: caused by :: {}", self.message);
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
        doc! { "ok": 0.0, "errmsg": &self.message, "code": self.code, "codeName": self.name }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.name, self.code, self.message)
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
