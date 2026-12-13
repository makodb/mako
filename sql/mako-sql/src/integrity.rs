use crate::kv::Failure;
use crate::{record, session::Session};
use mako_sql_storage::{Error, Kind, Record};
use std::collections::BTreeMap;
use turso_core::storage::logical::Tree;
use turso_core::types::ValueIterator;
use turso_core::{LimboError, Result};

impl Session {
    pub(crate) fn check_integrity(
        &self,
        roots: &[(i64, Tree)],
        selected: bool,
    ) -> Result<Option<String>> {
        let kinds: Vec<_> = roots
            .iter()
            .map(|(id, tree)| {
                (
                    *id,
                    match tree {
                        Tree::Table { .. } => Kind::Table,
                        Tree::Index { .. } | Tree::WithoutRowid { .. } => Kind::Index,
                    },
                )
            })
            .collect();
        let descriptors: BTreeMap<_, _> = roots.iter().map(|(id, tree)| (*id, tree)).collect();
        self.read(|store, database| {
            let compare = |id: i64, left: &[u8], right: &[u8]| {
                record::compare(
                    left,
                    right,
                    match descriptors[&id] {
                        Tree::Table { .. } => None,
                        Tree::Index { info } | Tree::WithoutRowid { info, .. } => Some(info),
                    },
                )
            };
            let validate_record = |id: i64, record: &Record| {
                validate(record, descriptors[&id])
                    .map_err(|error| Error::Backend(Failure::Sql(error)))
            };
            let result = if selected {
                database.integrity_check_selected(store, &kinds, compare, validate_record)
            } else {
                database.integrity_check(store, &kinds, compare, validate_record)
            };
            match result {
                Ok(()) => Ok(None),
                Err(Error::Corrupt(message)) => Ok(Some(message.into())),
                Err(Error::Backend(Failure::Sql(LimboError::Corrupt(message)))) => {
                    Ok(Some(message))
                }
                Err(error) => Err(error),
            }
        })
    }
}

pub(crate) fn validate(record: &Record, tree: &Tree) -> Result<()> {
    let payload = match tree {
        Tree::Table { .. } => {
            mako_sql_storage::decode_rowid::<Failure>(&record.key).map_err(crate::kv::sql_error)?;
            &record.value
        }
        Tree::Index { .. } | Tree::WithoutRowid { .. } => {
            if !record.value.is_empty() {
                return Err(LimboError::Corrupt("index has separate row payload".into()));
            }
            &record.key
        }
    };
    let mut iter = ValueIterator::new(payload)?;
    let mut columns = 0;
    let mut integer_rowid = false;
    for value in iter.by_ref() {
        integer_rowid = value?.as_int().is_some();
        columns += 1;
    }
    if !iter.data_section_ref().is_empty() {
        return Err(LimboError::Corrupt("trailing record data".into()));
    }
    let valid = match tree {
        // ALTER ADD COLUMN leaves old records short. The frontend supplies
        // column defaults when it checks these records against the schema.
        Tree::Table { columns: expected } => columns > 0 && columns <= *expected,
        Tree::Index { info } => columns == info.num_cols && (!info.has_rowid || integer_rowid),
        Tree::WithoutRowid {
            info,
            columns: expected,
        } => columns >= info.num_cols && columns <= *expected,
    };
    if !valid {
        return Err(LimboError::Corrupt(
            "record columns do not match tree".into(),
        ));
    }
    Ok(())
}
