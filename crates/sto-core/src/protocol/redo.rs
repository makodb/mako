//! Owned logical redo with canonical HLC timestamps and separate epochs.
use crate::protocol::wire::{Error, ErrorCode, Result, MAX_KEY, MAX_VALUE};
use crate::clock::distributed::CommitTime;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub table: u16,
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub value: Option<Vec<u8>>,
    pub commit_time: CommitTime,
}
impl Row {
    pub fn validate(&self) -> Result<()> {
        if self.table == 0
            || self.table >= 0x8000
            || self.key.len() > MAX_KEY
            || self
                .value
                .as_ref()
                .is_some_and(|value| value.len() > MAX_VALUE)
            || !self.commit_time.is_valid()
        {
            return Err(invalid("invalid redo row"));
        }
        Ok(())
    }
    /// Same compare/apply rule used by STO's replay datatype.
    pub fn supersedes(&self, prior: CommitTime) -> bool {
        self.commit_time.timestamp() > prior.timestamp()
    }
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
