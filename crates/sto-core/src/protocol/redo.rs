//! Owned logical redo with canonical HLC timestamps and separate epochs.
use crate::clock::distributed::CommitTime;
use crate::protocol::wire::{Error, ErrorCode, Result, MAX_KEY, MAX_VALUE};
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
        check_payload(self.table, &self.key, self.value.as_deref())?;
        if !self.commit_time.is_valid() {
            return Err(invalid("invalid redo row"));
        }
        Ok(())
    }
    fn position(&self) -> (u16, &[u8]) {
        (self.table, &self.key)
    }
    /// Same compare/apply rule used by STO's replay datatype.
    pub fn supersedes(&self, prior: CommitTime) -> bool {
        self.commit_time.timestamp() > prior.timestamp()
    }
}
/// Logical table and size limits of one row, with or without a journal record.
pub fn check_payload(table: u16, key: &[u8], value: Option<&[u8]>) -> Result<()> {
    if table == 0
        || table >= 0x8000
        || key.len() > MAX_KEY
        || value.is_some_and(|value| value.len() > MAX_VALUE)
    {
        return Err(invalid("invalid redo row"));
    }
    Ok(())
}
/// The one row order of a vote: by table, then key. Engines collect writes in
/// different orders. A saved Prepare must not depend on which engine made it,
/// because another one may have to rebuild it after a restart or an election.
pub fn sort(rows: &mut [Row]) {
    rows.sort_unstable_by(|a, b| a.position().cmp(&b.position()));
}
/// Whether rows are in the order of `sort`, each at most once.
pub fn is_sorted(rows: &[Row]) -> bool {
    rows.is_sorted_by(|a, b| a.position() < b.position())
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
