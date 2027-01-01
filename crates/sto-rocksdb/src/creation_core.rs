//! Read-only decisions made under the controller lease, before a writable
//! RocksDB open. The caller checks the bytes of the chosen record.
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordName { Absent, Adopting, Created, Conflict }

/// ADOPTING, if present, has already passed the regular-file check.
/// For CREATED distinguish absence from a directory or a symlink.
pub open spec fn record_name(pending: bool, created: Option<bool>) -> RecordName {
    if created is Some {
        if pending || !created.unwrap() { RecordName::Conflict } else { RecordName::Created }
    } else if pending { RecordName::Adopting } else { RecordName::Absent }
}

pub fn choose_record(pending: bool, created: Option<bool>) -> (name: RecordName)
    ensures name == record_name(pending, created),
{
    match created {
        Some(true) if !pending => RecordName::Created,
        Some(_) => RecordName::Conflict,
        None if pending => RecordName::Adopting,
        None => RecordName::Absent,
    }
}

pub open spec fn clean_history(logged: bool, index: u64) -> bool {
    !logged && index == 0
}

/// A private generation may hold seed rows, but no replicated metadata,
/// even a history command which changes settings without raising the cutoff.
pub fn private_history(logged: bool, history_index: u64) -> (ok: bool)
    ensures ok <==> clean_history(logged, history_index),
{
    !logged && history_index == 0
}

} // verus!
