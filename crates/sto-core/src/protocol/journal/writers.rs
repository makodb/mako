//! Per-catalog ownership frozen with one transaction's prepared rows.
use crate::protocol::{
    scope_set::ScopeSet,
    wire::{Error, ErrorCode, Result},
    write_reservations::{Claim, Mode, Scope},
};
use serde::{Deserialize, Serialize};

/// Exclusion flags describe granted, frozen protection, never pending requests.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "WireWriter")]
pub struct Writer {
    claim: Claim,
    reader_exclusion: bool,
    connection_exclusion: bool,
}

#[derive(Deserialize)]
struct WireWriter {
    claim: Claim,
    reader_exclusion: bool,
    connection_exclusion: bool,
}

impl Writer {
    pub fn new(claim: Claim, reader_exclusion: bool, connection_exclusion: bool) -> Result<Self> {
        if (connection_exclusion && !reader_exclusion)
            || (reader_exclusion && claim.mode != Mode::Reserved)
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "catalog exclusion requires a Reserved writer and reader exclusion",
            ));
        }
        Ok(Self {
            claim,
            reader_exclusion,
            connection_exclusion,
        })
    }
    pub fn claim(&self) -> &Claim {
        &self.claim
    }
    pub fn excludes_readers(&self) -> bool {
        self.reader_exclusion
    }
    pub fn excludes_connections(&self) -> bool {
        self.connection_exclusion
    }
}

impl TryFrom<WireWriter> for Writer {
    type Error = Error;
    fn try_from(writer: WireWriter) -> Result<Self> {
        Self::new(
            writer.claim,
            writer.reader_exclusion,
            writer.connection_exclusion,
        )
    }
}

/// Nonempty, disjoint scopes in canonical order, with independent writer modes.
/// The same count and prefix-byte limits apply to live scopes and saved claims.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Writer>")]
pub struct Writers(Vec<Writer>);

impl Writers {
    pub fn new(mut writers: Vec<Writer>) -> Result<Self> {
        ScopeSet::new(
            writers
                .iter()
                .map(|writer| writer.claim.scope.clone())
                .collect(),
        )?;
        writers.sort_unstable_by(|left, right| {
            let left = &left.claim.scope;
            let right = &right.claim.scope;
            (left.table(), left.prefix()).cmp(&(right.table(), right.prefix()))
        });
        Ok(Self(writers))
    }
    pub fn as_slice(&self) -> &[Writer] {
        &self.0
    }
    pub fn get(&self, scope: &Scope) -> Option<&Writer> {
        self.0
            .binary_search_by(|writer| {
                let entry = &writer.claim.scope;
                (entry.table(), entry.prefix()).cmp(&(scope.table(), scope.prefix()))
            })
            .ok()
            .map(|index| &self.0[index])
    }
    pub fn contains_key(&self, table: u64, key: &[u8]) -> bool {
        self.0.iter().any(|writer| {
            writer.claim.scope.table() == table && key.starts_with(writer.claim.scope.prefix())
        })
    }
}

impl TryFrom<Vec<Writer>> for Writers {
    type Error = Error;
    fn try_from(writers: Vec<Writer>) -> Result<Self> {
        Self::new(writers)
    }
}
