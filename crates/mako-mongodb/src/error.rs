use bson::{doc, Document};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Error {
    pub code: i32,
    pub name: &'static str,
    pub message: String,
}

impl Error {
    pub fn new(code: i32, name: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            name,
            message: message.into(),
        }
    }

    pub fn bad_value(message: impl Into<String>) -> Self {
        Self::new(2, "BadValue", message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(115, "CommandNotSupported", message)
    }

    pub fn response(&self) -> Document {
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
