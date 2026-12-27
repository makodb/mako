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
use bson::{doc, Bson, Document, FieldName, Uuid};
use std::cmp::Ordering;

#[path = "aggregate_lookup_table.rs"]
mod table;

enum Access {
    Snapshot {
        field: FieldName,
        table: Option<Box<table::Table>>,
    },
    Secondary(Index),
    Identifier,
    Scan,
}

pub(super) struct Plan {
    identity: Option<([u8; 12], Uuid)>,
    access: Access,
    pub(super) seeks: u64,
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
        } else if foreign == "_id"
            && crate::collation::matches_identifier()
            && !tx.record_layout(database, collection)?.1
        {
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
                Access::Snapshot {
                    field: foreign.clone(),
                    table: None,
                }
            } else {
                Access::Scan
            }
        };
        Ok(Self {
            identity,
            access,
            seeks: 0,
        })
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
        if let Access::Snapshot { table, .. } = &mut self.access {
            *table = None;
        }
    }

    pub fn describe(&self) -> Document {
        match &self.access {
            Access::Scan if self.missing() => doc! {"strategy":"NonExistentForeignCollection"},
            Access::Scan => doc! {"strategy":"NestedLoopJoin"},
            Access::Snapshot { .. } => doc! {"strategy":"HashJoin"},
            Access::Identifier => {
                doc! {"strategy":"IndexedLoopJoin","indexName":"_id_","indexKeyPattern":{"_id":1}}
            }
            Access::Secondary(index) => {
                doc! {"strategy":"IndexedLoopJoin","indexName":index.spec.get_str("name").unwrap(),"indexKeyPattern":index.spec.get_document("key").unwrap().clone()}
            }
        }
    }

    pub fn probes(&self, values: &[Bson]) -> Option<Vec<Vec<u8>>> {
        match self.access {
            Access::Snapshot { .. } => table::probes(values),
            _ => None,
        }
    }

    // Open only on execution so an empty initial batch can observe a
    // change to the foreign collection before the first getMore.
    pub fn open(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        if let Access::Snapshot { field, table } = &mut self.access {
            if table.is_none() {
                *table = Some(Box::new(table::Table::build(
                    tx, database, collection, field,
                )?));
            }
        }
        Ok(())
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
        probes: Option<Vec<Vec<u8>>>,
    ) -> Result<Vec<Value>> {
        self.open(tx, database, collection)?;
        let mut matches = Vec::new();
        let mut bytes = 0usize;
        match &mut self.access {
            Access::Snapshot { table, .. } => return table.as_ref().unwrap().probe(probes, query),
            Access::Secondary(index) => {
                let bounds = crate::secondary_bounds::Plan::new(index, query)?;
                let mut visit = |document: Document| -> Result<()> {
                    crate::explain::examined_document(false);
                    if query.matches(&document)? {
                        push(&mut matches, &mut bytes, Value::from_document(document)?)?;
                    }
                    Ok(())
                };
                // Independent probes stop at their own end key. A single
                // multi-interval IXSCAN would also examine keys in gaps.
                if let Some(spans) = bounds.point_seeks().filter(|_| !index.dedup()) {
                    self.seeks += spans.intervals.len() as u64;
                    for interval in spans.intervals {
                        let point = crate::index_bounds::Bounds {
                            intervals: vec![interval],
                        };
                        let mut after = None;
                        while let Some((key, record)) =
                            tx.first_secondary_entry(index, &point, after.as_deref(), false)?
                        {
                            crate::session_cache::check_interrupt()?;
                            crate::explain::examined_key();
                            if let Some(doc) = tx.fetch_reference(&record)? {
                                visit(doc)?;
                            }
                            after = Some(key);
                        }
                    }
                } else {
                    let mut scan = Scan::new(bounds, false, index.dedup(), 0);
                    let mut positions = Slots::new(1);
                    while let Some(document) =
                        crate::secondary_scan::next_document(&mut scan, &mut positions, tx, index)?
                    {
                        visit(document)?;
                    }
                    self.seeks += scan.stats.seeks as u64;
                    crate::explain::examined_keys(scan.stats.keys as i64);
                }
            }
            access @ (Access::Identifier | Access::Scan) => {
                let identifier = matches!(access, Access::Identifier);
                let bounds = if identifier {
                    let bounds = query.identifier_bounds()?;
                    self.seeks += bounds.as_ref().map_or(1, |b| b.intervals.len() as u64);
                    bounds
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
