use crate::kv::Failure;
use mako_sql_storage::{Error, Result};
use std::cmp::Ordering;
use turso_core::types::{compare_record, ImmutableRecord, IndexInfo};

/// Retain Turso's exact numeric, NULL, collation and descending-column rules.
/// Long record bytes never become physical Mako keys.
pub(crate) fn compare(
    left: &[u8],
    right: &[u8],
    info: Option<&IndexInfo>,
) -> Result<Ordering, Failure> {
    match info {
        None => {
            mako_sql_storage::decode_rowid(left)?;
            mako_sql_storage::decode_rowid(right)?;
            Ok(left.cmp(right))
        }
        Some(info) => {
            let record = ImmutableRecord::from_bin_record(right.to_vec());
            let values = record
                .get_values()
                .map_err(|e| Error::Backend(Failure::Sql(e)))?;
            compare_record(left, values.into_iter(), info, Ordering::Equal)
                .map_err(|e| Error::Backend(Failure::Sql(e)))
        }
    }
}
