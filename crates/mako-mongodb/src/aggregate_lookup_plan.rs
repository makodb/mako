//! Foreign access choices and dependencies owned by a basic lookup prefix.
use crate::{
    error::{Error, Result},
    expression_value::Value,
    hint::ScanOrder,
    merge_slots::Slots,
    query::Query,
    secondary_scan::Index,
    secondary_step::Scan,
    storage::DocumentTransaction,
};
use bson::{FieldName, Uuid};
use std::cmp::Ordering;

enum Access {
    Snapshot(Option<Vec<Value>>),
    Secondary(Index),
    Identifier,
    Scan,
}

pub(super) struct Plan {
    identity: Option<([u8; 12], Uuid)>,
    access: Access,
}

impl Plan {
    pub fn prepare(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        foreign: &FieldName,
        allow_disk: bool,
    ) -> Result<Self> {
        let identity = tx.collection_read_identity(database, collection)?;
        let access = if identity.is_none() {
            Access::Scan
        } else if foreign == "_id" && crate::collation::matches_identifier() {
            Access::Identifier
        } else {
            let mut selected: Option<Index> = None;
            for index in tx.ordered_read_indexes(database, collection)? {
                let key = index.spec.get_document("key").expect("normalized index");
                if index.spec.get_bool("sparse").unwrap_or(false)
                    || !crate::collation::matches_index(&index.spec)
                    || index.spec.contains_key("partialFilterExpression")
                    || !key.iter().next().is_some_and(|(name, _)| name == foreign)
                {
                    continue;
                }
                let preferred = match &selected {
                    None => true,
                    Some(previous) => {
                        let previous_key = previous.spec.get_document("key").unwrap();
                        key.len() < previous_key.len()
                            || (key.len() == previous_key.len()
                                && crate::compare::compare(
                                    index.spec.get("key").unwrap(),
                                    previous.spec.get("key").unwrap(),
                                )? == Ordering::Less)
                    }
                };
                if preferred {
                    selected = Some(index);
                }
            }
            if let Some(index) = selected {
                Access::Secondary(index)
            } else if allow_disk && tx.lookup_snapshot_eligible(database, collection)? {
                Access::Snapshot(None)
            } else {
                Access::Scan
            }
        };
        Ok(Self { identity, access })
    }

    pub fn missing(&self) -> bool {
        self.identity.is_none()
    }

    pub fn selected_hint(&self) -> crate::hint::Hint {
        match &self.access {
            Access::Secondary(index) => {
                crate::hint::Hint::Index(index.spec.get("name").expect("normalized index").clone())
            }
            _ => crate::hint::Hint::None,
        }
    }

    pub fn clear(&mut self) {
        if let Access::Snapshot(rows) = &mut self.access {
            *rows = None;
        }
    }

    pub fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        let Some((generation, uuid)) = &self.identity else {
            return Ok(());
        };
        if tx.collection_generation(database, collection)? != Some(*generation) {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                format!("collection dropped. UUID {uuid}"),
            ));
        }
        if let Access::Secondary(index) = &self.access {
            tx.validate_secondary_cursor(database, collection, &index.id)
                .map_err(|error| {
                    if error.code == 175 {
                        Error::new(
                            175,
                            "QueryPlanKilled",
                            format!(
                                "query plan killed :: index '{}' dropped",
                                index.spec.get_str("name").expect("normalized index")
                            ),
                        )
                    } else {
                        error
                    }
                })?;
        }
        Ok(())
    }

    pub fn execute(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        query: &Query,
    ) -> Result<Vec<Value>> {
        let mut matches = Vec::new();
        let mut bytes = 0usize;
        match &mut self.access {
            Access::Snapshot(rows) => {
                if rows.is_none() {
                    // Planning captures the choice, but execution captures rows.
                    // A mutation after an empty first batch is therefore visible.
                    let mut snapshot = Vec::new();
                    tx.visit_documents_after(
                        database,
                        collection,
                        None,
                        ScanOrder::Natural(false).into(),
                        |_, document| {
                            snapshot.push(Value::from_document(document)?);
                            Ok(true)
                        },
                    )?;
                    *rows = Some(snapshot);
                }
                for row in rows.as_ref().unwrap() {
                    crate::session_cache::check_interrupt()?;
                    if query.matches(row)? {
                        // Retained-snapshot joins assemble an uncapped array.
                        // Scan and indexed joins use a separate capped builder.
                        matches.push(row.clone());
                    }
                }
            }
            Access::Secondary(index) => {
                let bounds = crate::secondary_bounds::Plan::new(index, query)?;
                let dedup = index
                    .paths
                    .as_ref()
                    .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()));
                let mut scan = Scan::new(bounds, false, dedup, 0);
                let mut positions = Slots::new(1);
                while let Some(document) =
                    crate::secondary_scan::next_document(&mut scan, &mut positions, tx, index)?
                {
                    if query.matches(&document)? {
                        push(&mut matches, &mut bytes, Value::from_document(document)?)?;
                    }
                }
            }
            access @ (Access::Identifier | Access::Scan) => {
                let identifier = matches!(access, Access::Identifier);
                let bounds = if identifier {
                    query.identifier_bounds()?
                } else {
                    None
                };
                tx.visit_documents_after(
                    database,
                    collection,
                    None,
                    crate::storage::Scan {
                        order: if identifier {
                            ScanOrder::Identifier(false)
                        } else {
                            ScanOrder::Natural(false)
                        },
                        bounds: bounds.as_ref(),
                        branches: None,
                    },
                    |_, document| {
                        if query.matches(&document)? {
                            push(&mut matches, &mut bytes, Value::from_document(document)?)?;
                        }
                        Ok(true)
                    },
                )?;
            }
        }
        Ok(matches)
    }
}

fn push(matches: &mut Vec<Value>, bytes: &mut usize, value: Value) -> Result<()> {
    // Each raw foreign BSON object includes its native tag and value slot.
    let size = value.bytes().saturating_add(9);
    if bytes.saturating_add(size) >= 100 * 1024 * 1024 {
        return Err(Error::new(146, "ExceededMemoryLimit", format!(
            "Used too much memory for a single array. Memory limit: 104857600 bytes. The array contains {} elements and is of size {bytes} bytes. The element being added has size {size} bytes.",
            matches.len(),
        )));
    }
    *bytes = bytes.saturating_add(size);
    matches.push(value);
    Ok(())
}
