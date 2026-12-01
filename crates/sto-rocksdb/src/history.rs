//! Durable HLC versions in metadata; current user keys and values stay native.
//! No pruning until a distributed retention policy is defined.
use crate::{
    database::*,
    distributed::{self, Row},
    layout::Snapshot,
    Database, Error, Result,
};
use mako_rocksdb_store::Blobs;
use std::{collections::BTreeMap, ops::Bound};
use sto_core::clock::{distributed::CommitTime, MakoTimestamp};

pub(crate) fn stamp(time: MakoTimestamp) -> crate::history_core::Hlc {
    (time.physical_us(), time.logical(), time.origin())
}

pub(crate) fn key(table: u64, raw: &[u8], timestamp: MakoTimestamp) -> Vec<u8> {
    let mut key = prefix(table, raw);
    key.extend_from_slice(&timestamp.to_be_bytes());
    key
}
fn prefix(table: u64, raw: &[u8]) -> Vec<u8> {
    let mut key = vec![0, 15];
    key.extend_from_slice(&table.to_be_bytes());
    for &byte in raw {
        key.push(byte);
        if byte == 0 {
            key.push(255);
        }
    }
    key.extend_from_slice(&[0, 0]);
    key
}
pub(crate) fn encode(time: CommitTime, value: Option<&[u8]>) -> Vec<u8> {
    let mut bytes = time.to_be_bytes().to_vec();
    bytes.push(u8::from(value.is_some()));
    if let Some(value) = value {
        bytes.extend_from_slice(value);
    }
    bytes
}
// A batch can contain several commits to the same key. Validate history against
// both persisted and staged versions without rescanning the whole write batch.
pub(crate) fn stage(
    rocks: &crate::layout::Store,
    staged: &mut BTreeMap<Vec<u8>, Vec<u8>>,
    row: &Row,
) -> Result<()> {
    let key = key(row.table, &row.key, row.commit_time.timestamp());
    let value = encode(row.commit_time, row.value.as_deref());
    let prior = match staged.get(&key) {
        Some(value) => Some(value.clone()),
        None => rocks.get(&key)?,
    };
    if !crate::history_core::compatible_version(
        prior.is_some(),
        prior.as_ref().is_some_and(|prior| prior == &value),
    ) {
        return Err(Error::Corruption("conflicting historical version".into()));
    }
    if prior.is_none() {
        staged.insert(key, value);
    }
    Ok(())
}
fn decode(bytes: &[u8]) -> Result<(CommitTime, Option<Vec<u8>>)> {
    if bytes.len() < 21 {
        return Err(Error::Corruption("short historical version".into()));
    }
    let time = CommitTime::from_be_bytes(bytes[..20].try_into().unwrap())
        .ok_or_else(|| Error::Corruption("historical timestamp".into()))?;
    let value = match bytes[20] {
        0 if bytes.len() == 21 => None,
        1 => Some(bytes[21..].to_vec()),
        _ => return Err(Error::Corruption("historical value tag".into())),
    };
    Ok((time, value))
}
fn read(snapshot: &Snapshot, table: u64, raw: &[u8], at: MakoTimestamp) -> Result<Row> {
    let current = distributed::decode_time(snapshot.get(&distributed::time_key(table, raw))?)?;
    if crate::history_core::at_or_before(stamp(current.timestamp()), stamp(at)) {
        return Ok(Row {
            table,
            key: raw.to_vec(),
            value: snapshot.get(&data_key(table, raw))?,
            commit_time: current,
        });
    }
    let start = prefix(table, raw);
    let mut end = key(table, raw, at);
    end.push(0);
    let mut found = None;
    snapshot.scan(&start, Some(&end), true, 1, &mut |encoded_key, bytes| {
        found = Some(decode(bytes).and_then(|(time, value)| {
            if encoded_key != key(table, raw, time.timestamp())
                || !crate::history_core::at_or_before(stamp(time.timestamp()), stamp(at))
            {
                return Err(Error::Corruption("historical key/time mismatch".into()));
            }
            Ok((time, value))
        }));
        Ok(false)
    })?;
    let (commit_time, value) = found.transpose()?.unwrap_or((CommitTime::ZERO, None));
    Ok(Row {
        table,
        key: raw.to_vec(),
        value,
        commit_time,
    })
}
impl Database {
    pub fn snapshot_get(&self, table: u64, key: &[u8], at: MakoTimestamp) -> Result<Row> {
        self.ensure_distributed()?;
        if !at.is_valid() || key.len() > crate::MAX_KEY_BYTES {
            return Err(Error::InvalidCommand("snapshot bounds"));
        }
        let (snapshot, _, _) = self.snapshot()?;
        if snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        read(&snapshot, table, key, at)
    }
    pub fn snapshot_scan(
        &self,
        table: u64,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
        at: MakoTimestamp,
    ) -> Result<Vec<Row>> {
        self.ensure_distributed()?;
        let oversized = [lower, upper].iter().any(|bound| match bound {
            Bound::Unbounded => false,
            Bound::Included(key) | Bound::Excluded(key) => key.len() > crate::MAX_KEY_BYTES + 1,
        });
        if !at.is_valid() || limit == 0 || limit > 4096 || oversized {
            return Err(Error::InvalidCommand("snapshot bounds"));
        }
        let (snapshot, _, _) = self.snapshot()?;
        if snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        let start = distributed::time_key(
            table,
            match lower {
                Bound::Unbounded => b"",
                Bound::Included(v) | Bound::Excluded(v) => v,
            },
        );
        let end = match upper {
            Bound::Unbounded if table == u64::MAX => vec![0, 10],
            Bound::Unbounded => distributed::time_key(table + 1, b""),
            Bound::Excluded(v) => distributed::time_key(table, v),
            Bound::Included(v) => {
                let mut key = distributed::time_key(table, v);
                key.push(0);
                key
            }
        };
        if start >= end {
            return Ok(Vec::new());
        }
        let mut rows = Vec::new();
        let mut failure = None;
        let mut bytes = 0usize;
        snapshot.scan(&start, Some(&end), reverse, usize::MAX, &mut |key, _| {
            let raw = &key[10..];
            if matches!(lower, Bound::Excluded(k) if raw == k) {
                return Ok(true);
            }
            match read(&snapshot, table, raw, at) {
                Ok(row) => {
                    if let Some(value) = &row.value {
                        bytes = bytes.saturating_add(raw.len()).saturating_add(value.len());
                        if bytes > sto_core::limits::MAX_TRANSACTION_BYTES {
                            failure = Some(Error::TooLarge);
                            return Ok(false);
                        }
                        rows.push(row);
                    }
                }
                Err(error) => {
                    failure = Some(error);
                    return Ok(false);
                }
            }
            Ok(rows.len() < limit)
        })?;
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(rows)
    }
}
