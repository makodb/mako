//! Write cursors retain index positions and record incarnations across commits.
//! Planning is read-only; each update and each staged delete batch commits in
//! its own store transaction. Discard a cursor after any transaction failure.
use crate::{
    error::{Error, Result},
    hint::{Hint, ScanOrder},
    index_bounds::Bounds,
    index_scan::Step,
    merge_slots::Slots,
    query::Query,
    record_set::RecordSet,
    secondary_scan::Index,
    storage::{DocumentTransaction, RecordRef, Scan},
};
use bson::Document;

#[cfg(test)]
#[path = "write_scan_tests.rs"]
mod tests;

pub(crate) struct Cursor {
    generation: Option<[u8; 12]>,
    identifier: Option<[u8; 12]>,
    query: Query,
    // Expression constants can be reparsed for the selected access path.
    // A staged delete must re-evaluate the original, bound predicate.
    delete_recheck: Option<Box<Query>>,
    plan: Plan,
    updated: RecordSet,
}

enum Plan {
    Empty,
    Natural {
        reverse: bool,
        after: Option<Vec<u8>>,
        last: Option<Vec<u8>>,
    },
    Identifier(crate::index_scan::Scan),
    Branches(Box<crate::index_branches::Cursor>),
    Secondary(Box<Secondary>),
    Text(Box<(Index, crate::text_search::Scan)>),
    Proximity {
        id: [u8; 12],
        references: Box<crate::sort::Sorted>,
        residual: Box<Query>,
    },
}

pub(crate) struct Secondary {
    pub index: Index,
    pub scan: crate::secondary_step::Scan,
    pub filter: Query,
    pub slots: Slots,
    pub buffered: Slots,
    pub remaining: std::ops::Range<usize>,
}

pub(crate) fn multikey(index: &Index) -> bool {
    index.dedup()
}

impl Cursor {
    pub fn new(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        mut query: Query,
        hint: &Hint,
        strict: bool,
        collation: Option<&Document>,
    ) -> Result<Self> {
        let identity = tx.collection_scan_identity(database, collection)?;
        let generation = identity.map(|(generation, _)| generation);
        if generation.is_none() && query.text().is_some() {
            tx.text_entry(database, collection)
                .map_err(Error::before_execution)?;
        }
        let mut plan = Plan::Empty;
        let mut delete_recheck = None;
        if let Some((_, id)) = identity {
            query.optimize().map_err(Error::before_execution)?;
            // Optimizing a cloned query can rebuild private set/lookup caches.
            // Query execution reparses these operators without those caches.
            query.clear_expression_caches();
            let policy = tx.index_filter(database, collection, &query, None, Vec::new, hint)?;
            let hint = policy.hint(hint);
            let natural = hint.natural_direction()?;
            if query.text().is_some() {
                let options = crate::text_search::Options {
                    strict,
                    hinted: hint.explicit(),
                    ..Default::default()
                };
                let cursor = tx
                    .text_index(database, collection, &mut query, &policy, options)
                    .map_err(|error| {
                        error
                            .with_plan_context(|attempted| {
                                crate::query::PlanContext {
                                    collation: collation.filter(|spec| !spec.is_empty()),
                                    ..crate::query::PlanContext::new(database, collection, &query)
                                }
                                .format_indexed(tx, attempted)
                            })
                            .before_execution()
                    })?;
                if query.uses_expression() {
                    delete_recheck = Some(Box::new(query.clone()));
                }
                query.prepare_expression_constants(true);
                tx.index_access(database, cursor.0.id);
                return Ok(Self {
                    generation,
                    identifier: None,
                    query,
                    delete_recheck,
                    plan: Plan::Text(Box::new(cursor)),
                    updated: RecordSet::new(),
                });
            }
            if query.near().is_some() {
                let index = tx
                    .proximity_index(database, collection, &query, hint, strict, &policy)?
                    .expect("existing collection");
                if query.uses_expression() {
                    delete_recheck = Some(Box::new(query.clone()));
                }
                query.prepare_secondary_expression_constants(&index)?;
                tx.index_access(database, index.id);
                let rows = crate::geo::near::ordered_references(tx, &index, &query)?;
                let residual = Box::new(query.without_near());
                return Ok(Self {
                    generation,
                    identifier: None,
                    query,
                    delete_recheck,
                    plan: Plan::Proximity {
                        id: index.id,
                        references: Box::new(rows),
                        residual,
                    },
                    updated: RecordSet::new(),
                });
            }
            let mut indexes = Vec::new();
            if let Hint::Index(value) = hint {
                if hint.secondary() {
                    if let Some(index) =
                        tx.resolve_query_hint(database, collection, value, strict, &query)?
                    {
                        indexes.push(index);
                    }
                }
            } else if !hint.explicit()
                && (!policy.identifier() || query.identifier_bounds()?.is_none())
            {
                if let Some(index) =
                    tx.geographic_read_index(database, collection, &query, strict, &policy)?
                {
                    indexes.push(index);
                }
                for index in tx.filtered_read_indexes(database, collection, &policy)? {
                    if !(strict && crate::index_spec::excluded_by_strict_api(&index.spec))
                        && query.secondary_index_bounds(&index, 0)?.bounds.is_some()
                    {
                        indexes.push(index);
                    }
                }
            }
            plan = if indexes.is_empty() {
                hint.validate_collection(true)?;
                if let Some(bound) = tx.clustered_predicate(database, collection, &query)? {
                    query = bound;
                }
                let bounds = if policy.identifier() && natural.is_none() {
                    query.identifier_bounds()?
                } else {
                    None
                };
                let branches = if policy.identifier() && natural.is_none() {
                    query.identifier_branches()?
                } else {
                    None
                };
                if query.uses_expression() {
                    delete_recheck = Some(Box::new(query.clone()));
                    query.prepare_expression_constants(bounds.is_some());
                }
                if let Some(branches) = branches {
                    Plan::Branches(Box::new(crate::index_branches::Cursor::new(
                        branches,
                        crate::index_branches::Order::Sequential,
                    )))
                } else if natural.is_none() && (hint.index() || bounds.is_some()) {
                    Plan::Identifier(crate::index_scan::Scan::new(
                        bounds.unwrap_or_else(Bounds::all),
                    ))
                } else {
                    Plan::Natural {
                        reverse: natural.unwrap_or(false),
                        after: None,
                        last: tx.natural_write_end(database, collection)?,
                    }
                }
            } else {
                let mut plans = Vec::new();
                let mut positions = Vec::new();
                for (position, index) in indexes.iter().enumerate() {
                    let mut filter = query.clone();
                    filter.prepare_secondary_expression_constants(index)?;
                    for (plan, prefix, filter) in filter.secondary_fetch_plans(index)? {
                        plans.push((plan, prefix, false, filter));
                        positions.push(position);
                    }
                }
                let secondary = if plans.len() == 1 {
                    let (plan, _, _, filter) = plans.pop().unwrap();
                    let index = indexes.swap_remove(positions[0]);
                    Secondary {
                        scan: crate::secondary_step::Scan::new(plan, false, multikey(&index), 0),
                        index,
                        filter,
                        slots: Slots::new(1),
                        buffered: Slots::new(0),
                        remaining: 0..0,
                    }
                } else {
                    let output = crate::plan_trial::Output::raw(false);
                    crate::secondary_trial::Executor::with_output(plans, false, output, Vec::new())
                        .with_index_positions(&positions)
                        .prepare_write(tx, indexes, database, collection)?
                };
                Plan::Secondary(Box::new(secondary))
            };
            if !query.trivially_false() {
                match &plan {
                    Plan::Secondary(scan) => tx.index_access(database, scan.index.id),
                    Plan::Identifier(_) | Plan::Branches(_) => tx.index_access(database, id),
                    Plan::Natural { .. } => tx.scanned_collection(database, id, false),
                    _ => (),
                }
            }
        }
        Ok(Self {
            generation,
            identifier: identity
                .filter(|_| matches!(&plan, Plan::Identifier(_) | Plan::Branches(_)))
                .map(|(_, id)| id),
            query,
            delete_recheck,
            plan,
            updated: RecordSet::new(),
        })
    }

    pub fn generation(&self) -> Option<[u8; 12]> {
        self.generation
    }

    pub(crate) fn take_delete_predicate(&mut self) -> Query {
        self.delete_recheck
            .take()
            .map_or_else(|| self.query.clone(), |bound| *bound)
    }

    pub(crate) fn text_query(&self) -> Option<&Query> {
        matches!(self.plan, Plan::Text(_)).then_some(&self.query)
    }

    pub fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        let identity = tx.collection_scan_identity(database, collection)?;
        if identity.map(|(generation, _)| generation) != self.generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        if self.identifier.is_some() && self.identifier != identity.map(|(_, id)| id) {
            return Err(Error::index_dropped("_id_"));
        }
        match &self.plan {
            Plan::Secondary(plan) => {
                tx.validate_secondary_cursor(database, collection, &plan.index.id)?
            }
            Plan::Proximity { id, .. } => tx.validate_secondary_cursor(database, collection, id)?,
            Plan::Text(cursor) => {
                tx.validate_secondary_cursor(database, collection, &cursor.0.id)?;
                cursor.1.validate(tx, database, collection)?;
            }
            _ => (),
        }
        Ok(())
    }

    pub fn already_updated(&mut self, record: &RecordRef) -> Result<bool> {
        self.updated.contains(&record.dedup_key())
    }

    pub fn remember_update(&mut self, record: &RecordRef) -> Result<()> {
        self.updated.insert(record.dedup_key()).map(|_| ())
    }

    /// Retry a changed candidate without consuming another scan position.
    pub fn refetch(
        &self,
        tx: &mut DocumentTransaction<'_>,
        record: &RecordRef,
    ) -> Result<Option<Document>> {
        let Some(document) = tx.fetch_reference(record)? else {
            return Ok(None);
        };
        Ok(self.query.recheck_selected(&document)?.then_some(document))
    }

    pub fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Step<(RecordRef, Document)>> {
        let candidate = match &mut self.plan {
            Plan::Empty => return Ok(Step::Eof),
            Plan::Text(cursor) => {
                let (index, scan) = cursor.as_mut();
                let Some(row) = scan.next(tx, database, collection, index)? else {
                    return Ok(Step::Eof);
                };
                row
            }
            Plan::Proximity {
                references,
                residual,
                ..
            } => {
                let Some(row) = references.next()? else {
                    return Ok(Step::Eof);
                };
                let bytes = row.get_binary_generic("ref").map_err(|_| {
                    Error::new(1, "InternalError", "invalid proximity write record")
                })?;
                let record = RecordRef::from_dedup_key(bytes)?;
                let Some(document) = tx.fetch_reference(&record)? else {
                    return Ok(Step::NeedTime);
                };
                let (path, near) = self.query.near().expect("proximity selector");
                return Ok(
                    if residual.matches(&document)? && near.closest(&document, path)?.is_some() {
                        Step::Advanced((record, document))
                    } else {
                        Step::NeedTime
                    },
                );
            }
            Plan::Natural {
                reverse,
                after,
                last,
            } => {
                let mut selected = None;
                tx.visit_documents_after(
                    database,
                    collection,
                    after.as_deref(),
                    Scan {
                        order: ScanOrder::Natural(*reverse),
                        bounds: None,
                        branches: None,
                    },
                    |key, document| {
                        if last.as_deref().is_none_or(|end| key <= end) {
                            selected = Some((key.to_vec(), document));
                        }
                        Ok(false)
                    },
                )?;
                let Some((key, document)) = selected else {
                    return Ok(Step::Eof);
                };
                *after = Some(key.clone());
                (
                    tx.natural_reference(database, collection, key, &document)?,
                    document,
                )
            }
            Plan::Identifier(scan) => {
                let record = match scan.work(tx, database, collection, false)? {
                    Step::Advanced((_, record)) => record,
                    Step::NeedTime => return Ok(Step::NeedTime),
                    Step::Eof => return Ok(Step::Eof),
                };
                let Some(document) = tx.fetch_reference(&record)? else {
                    return Ok(Step::NeedTime);
                };
                (record, document)
            }
            Plan::Branches(branches) => match branches.work(tx, database, collection)? {
                Step::Advanced((key, document)) => (tx.record_reference(key)?, document),
                Step::NeedTime => return Ok(Step::NeedTime),
                Step::Eof => return Ok(Step::Eof),
            },
            Plan::Secondary(plan) => {
                if let Some(slot) = plan.remaining.next() {
                    let bytes = plan.buffered.get(slot)?.expect("buffered trial identity");
                    plan.buffered.remove(slot);
                    let record = RecordRef::from_dedup_key(&bytes)?;
                    let Some(document) = tx.fetch_reference(&record)? else {
                        return Ok(Step::NeedTime);
                    };
                    // Trials ran in an earlier transaction; the index key may
                    // have moved. Recheck the full query against the live row.
                    (record, document)
                } else {
                    let (key, record) = match plan.scan.work(tx, &plan.index, &mut plan.slots)? {
                        Step::Advanced(value) => value,
                        Step::NeedTime => return Ok(Step::NeedTime),
                        Step::Eof => return Ok(Step::Eof),
                    };
                    let Some(document) =
                        tx.fetch_secondary_reference(&plan.index, &key, &record)?
                    else {
                        return Ok(Step::NeedTime);
                    };
                    return Ok(if plan.filter.matches(&document)? {
                        Step::Advanced((record, document))
                    } else {
                        Step::NeedTime
                    });
                }
            }
        };
        Ok(if self.query.matches(&candidate.1)? {
            Step::Advanced(candidate)
        } else {
            Step::NeedTime
        })
    }
}
