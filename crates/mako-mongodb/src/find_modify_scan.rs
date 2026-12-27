use super::*;
use crate::storage::Worker;
use crate::{
    hint::ScanOrder,
    index_scan::Step,
    secondary_scan::Index,
    storage::{DocumentTransaction, Scan},
};

impl Prepared<'_> {
    pub fn execute(&mut self, store: &Store, worker: &mut Worker) -> Result<Applied> {
        self.execute_with_context(store, worker, "Plan executor error during findAndModify")
    }

    pub fn execute_with_context(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        context: &str,
    ) -> Result<Applied> {
        self.execute_write(store, worker)
            .map_err(|error| error.with_executor_context(context))
    }

    /// Ordinary write commands return the underlying execution error directly.
    pub fn execute_write(&mut self, store: &Store, worker: &mut Worker) -> Result<Applied> {
        let _collation = self.ordering.enter();
        loop {
            self.check_deadline()?;
            let (selected, guard, change) = store.read_transaction(worker, |tx| {
                let selected = self.select(tx)?;
                // A post-image projection still refers to the original match.
                // An upsert has no text metadata, even if it inserts matching terms.
                self.selected_text_score = match &selected {
                    Some(row) if self.query.text().is_some() => self.query.text_score(row)?,
                    _ => None,
                };
                let guard = tx.write_guard(
                    self.request.database,
                    self.request.collection,
                    selected.as_ref(),
                    None,
                )?;
                let change = self.prepare_change(tx, selected.as_ref(), self.request.upsert)?;
                Ok((selected, guard, change))
            })?;
            self.check_deadline()?;
            if selected.is_none() && !self.request.upsert {
                return Ok(Applied {
                    image: None,
                    matched: false,
                    inserted: None,
                    modified: false,
                });
            }
            let result = store.transaction(worker, |tx| {
                tx.bypass_document_validation(self.request.bypass_validation);
                self.check_deadline()?;
                for index in &self.selection_indexes {
                    tx.validate_secondary_cursor(
                        self.request.database,
                        self.request.collection,
                        index,
                    )?;
                }
                if !tx.matches_write_guard(
                    self.request.database,
                    self.request.collection,
                    &guard,
                )? {
                    return Ok(None);
                }
                tx.find_modify_selected(
                    self.request.database,
                    self.request.collection,
                    selected,
                    change,
                    self.request.upsert,
                    self.request.new,
                )
                .map(Some)
            })?;
            if let Some(applied) = result {
                return Ok(applied);
            }
            // Only immutable selection results are retried. No write has
            // committed, and this selector owns no persistent scan progress.
        }
    }

    fn prepare_change(
        &self,
        tx: &DocumentTransaction<'_>,
        selected: Option<&Document>,
        upsert: bool,
    ) -> Result<Option<crate::update::Applied>> {
        let Some(update) = &self.update else {
            return Ok(None);
        };
        if let Some(old) = selected {
            tx.evaluate_update(old, &self.query, update, false, self.request.upsert)
                .map(Some)
        } else if upsert {
            let seed = update.seed(&self.query)?;
            tx.evaluate_update(&seed, &self.query, update, true, true)
                .map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn write_cursor(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
    ) -> Result<crate::write_scan::Cursor> {
        let _collation = self.ordering.enter();
        self.check_deadline()?;
        let cursor = crate::write_scan::Cursor::new(
            tx,
            self.request.database,
            self.request.collection,
            self.query.clone(),
            &self.request.hint,
            self.request.strict,
            self.request.collation,
        )
        .map_err(|error| self.plan_error(tx, error))?;
        if let Some(bound) = cursor.text_query() {
            // Rechecks after a concurrent change and positional updates need
            // the language, fields and weights of the selected text index.
            self.query = bound.clone();
        }
        Ok(cursor)
    }

    pub fn update_multi(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        cursor: &mut crate::write_scan::Cursor,
        upsert: bool,
    ) -> Result<Option<Applied>> {
        self.update_counted(store, worker, cursor, upsert, |_| Ok(()))
    }

    pub(super) fn update_counted(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        cursor: &mut crate::write_scan::Cursor,
        upsert: bool,
        mut count: impl FnMut(&Document) -> Result<()>,
    ) -> Result<Option<Applied>> {
        let _collation = self.ordering.enter();
        loop {
            self.check_deadline()?;
            let selected = store.read_transaction(worker, |tx| {
                cursor.validate(tx, self.request.database, self.request.collection)?;
                loop {
                    self.check_deadline()?;
                    match cursor.work(tx, self.request.database, self.request.collection)? {
                        Step::Advanced((record, document)) => {
                            if cursor.already_updated(&record)? {
                                continue;
                            }
                            let guard = tx.write_guard(
                                self.request.database,
                                self.request.collection,
                                Some(&document),
                                Some(record.clone()),
                            )?;
                            let change = self
                                .prepare_change(tx, Some(&document), false)?
                                .expect("update");
                            return Ok(Some((Some((record, document)), guard, change)));
                        }
                        Step::NeedTime => (),
                        Step::Eof if !upsert => return Ok(None),
                        Step::Eof => {
                            let guard = tx.write_guard(
                                self.request.database,
                                self.request.collection,
                                None,
                                None,
                            )?;
                            let change = self.prepare_change(tx, None, true)?.expect("upsert");
                            return Ok(Some((None, guard, change)));
                        }
                    }
                }
            })?;
            let Some((mut selected, mut guard, mut change)) = selected else {
                return Ok(None);
            };
            loop {
                let retry_record = selected.as_ref().map(|(record, _)| record.clone());
                let result = store.transaction(worker, |tx| {
                    tx.bypass_document_validation(self.request.bypass_validation);
                    tx.multi_update = true;
                    self.check_deadline()?;
                    cursor.validate(tx, self.request.database, self.request.collection)?;
                    if !tx.matches_write_guard(
                        self.request.database,
                        self.request.collection,
                        &guard,
                    )? {
                        return Ok(None);
                    }
                    if let Some((record, document)) = selected {
                        count(&document)?;
                        let (applied, indexes_affected) = tx.update_scanned(
                            self.request.database,
                            self.request.collection,
                            &record,
                            document,
                            change,
                        )?;
                        if indexes_affected {
                            cursor.remember_update(&record)?;
                        }
                        Ok(Some(applied))
                    } else {
                        tx.find_modify_selected(
                            self.request.database,
                            self.request.collection,
                            None,
                            Some(change),
                            true,
                            false,
                        )
                        .map(Some)
                    }
                })?;
                if let Some(applied) = result {
                    return Ok(Some(applied));
                }
                let Some(record) = retry_record else {
                    // EOF before an upsert must be rechecked if a concurrent
                    // commit could have inserted a match. No row was updated.
                    *cursor = store.read_transaction(worker, |tx| self.write_cursor(tx))?;
                    break;
                };
                let refreshed = store.read_transaction(worker, |tx| {
                    cursor.validate(tx, self.request.database, self.request.collection)?;
                    let Some(document) = cursor.refetch(tx, &record)? else {
                        return Ok(None);
                    };
                    let guard = tx.write_guard(
                        self.request.database,
                        self.request.collection,
                        Some(&document),
                        Some(record.clone()),
                    )?;
                    let change = self
                        .prepare_change(tx, Some(&document), false)?
                        .expect("update");
                    Ok(Some((document, guard, change)))
                })?;
                let Some((document, next_guard, next_change)) = refreshed else {
                    break;
                };
                selected = Some((record, document));
                guard = next_guard;
                change = next_change;
            }
        }
    }

    pub fn delete_cursor(
        &self,
        plan: crate::write_scan::Cursor,
        one: bool,
    ) -> Result<crate::storage::DeleteCursor> {
        let _collation = self.ordering.enter();
        crate::storage::DeleteCursor::with_plan(plan, one)
    }

    pub(super) fn selection_trial(
        &self,
        tx: &mut DocumentTransaction<'_>,
        policy: &crate::plan_cache::filters::Policy,
    ) -> Result<
        Option<(
            Vec<crate::secondary_scan::Index>,
            crate::secondary_trial::Executor,
        )>,
    > {
        let Some(sort) = &self.sort else {
            return Ok(None);
        };
        if policy.hint(&self.request.hint).explicit()
            || sort.natural_reverse.is_some()
            || self.query.near().is_some()
            || self.query.text().is_some()
            || self.query.literal_id && self.query.fast_point_id().is_some()
        {
            return Ok(None);
        }
        let Some(competition) = crate::secondary_scan::Competition::plan(
            tx,
            self.request.database,
            self.request.collection,
            &self.query,
            sort,
            policy,
            self.request.strict,
        )?
        .filter(|c| c.two_scans()) else {
            return Ok(None);
        };
        let (indexes, mut trial) = competition.trial(
            &self.query,
            sort,
            crate::plan_trial::Output::raw(false),
            Vec::new(),
            false,
        )?;
        // Single-document writes do not reuse a read cursor's cached plan.
        trial.set_cache(None);
        Ok(Some((indexes, trial)))
    }

    fn select(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Option<Document>> {
        self.selection_indexes.clear();
        let database = self.request.database;
        let collection = self.request.collection;
        let Some((_, identifier)) = tx.collection_scan_identity(database, collection)? else {
            if self.query.text().is_some() {
                tx.text_entry(database, collection)
                    .map_err(Error::before_execution)?;
            }
            return Ok(None);
        };
        self.prepare_projection().map_err(Error::before_execution)?;
        if let Some(sort) = &self.sort {
            sort.validate_collection()
                .map_err(Error::before_execution)?;
        }
        let natural_sort = self.sort.as_ref().and_then(|sort| sort.natural_reverse);
        let natural_hint = self.request.hint.natural_direction()?;
        if natural_sort.is_some() && self.request.hint.index() {
            return Err(
                Error::bad_value("index hint not allowed with $natural sort order")
                    .before_execution(),
            );
        }
        if natural_sort.zip(natural_hint).is_some_and(|(a, b)| a != b) {
            return Err(Error::bad_value(
                "$natural hint must be in the same direction as $natural sort order",
            )
            .before_execution());
        }
        let policy = tx.index_filter(
            database,
            collection,
            &self.query,
            self.sort.as_ref(),
            || {
                self.projection
                    .as_ref()
                    .map_or_else(Vec::new, Projection::cache_fields)
            },
            &self.request.hint,
        )?;
        let hint = policy.hint(&self.request.hint);
        let natural = natural_sort.or(hint.natural_direction()?);
        if self.query.text().is_some() {
            let options = crate::text_search::Options {
                strict: self.request.strict,
                natural_sort: natural_sort.is_some(),
                hinted: hint.explicit(),
                ..Default::default()
            };
            let (index, mut scan) = tx
                .text_index(database, collection, &mut self.query, &policy, options)
                .map_err(|error| self.plan_error(tx, error).before_execution())?;
            self.selection_indexes.push(index.id);
            self.selection_indexes.extend(scan.secondary_ids());
            self.query.prepare_expression_constants(true);
            tx.index_access(database, index.id);
            let mut sorter = self
                .sort
                .as_ref()
                .map(|sort| crate::sort::Sorter::new(sort.clone(), false, Some(1)));
            while let Some((_, document)) = scan.next(tx, database, collection, &index)? {
                if !self.query.matches(&document)? {
                    continue;
                }
                let Some(sorter) = &mut sorter else {
                    return Ok(Some(document));
                };
                let score = self.query.text_score(&document)?;
                sorter.push_text(document, score)?;
            }
            return match sorter {
                Some(sorter) => sorter.finish()?.next(),
                None => Ok(None),
            };
        }
        if self.query.near().is_some() {
            if natural_sort.is_some() {
                return Err(Error::bad_value(
                    "geoNear expression not allowed with $natural sort order",
                )
                .before_execution());
            }
            let index = tx
                .proximity_index(
                    database,
                    collection,
                    &self.query,
                    hint,
                    self.request.strict,
                    &policy,
                )
                .map_err(|error| self.plan_error(tx, error))?
                .expect("existing collection");
            self.selection_indexes.push(index.id);
            tx.index_access(database, index.id);
            let mut rows = crate::geo::near::ordered(
                tx,
                &index,
                &self.query,
                false,
                self.sort.is_none().then_some(1),
            )?;
            if let Some(sort) = &self.sort {
                let mut sorted = crate::sort::Sorter::new(sort.clone(), false, Some(1));
                while let Some(row) = rows.next()? {
                    sorted.push_proximity(row, &self.query)?;
                }
                rows = sorted.finish()?;
            }
            return rows.next();
        }
        if let Some((indexes, mut trial)) = self.selection_trial(tx, &policy)? {
            let pos = trial.prepare_sorted(tx, &indexes, (database, collection), 0, Some(1))?;
            let selected = &indexes[pos];
            if !selected.identifier() {
                self.selection_indexes.push(selected.id);
            }
            tx.index_access(database, selected.id);
            return trial
                .next(tx, selected)?
                .map(|value| {
                    let Bson::Document(row) = value.materialize(crate::insert::MAX_STORED_BYTES)?
                    else {
                        unreachable!("write selection returns documents")
                    };
                    Ok(row)
                })
                .transpose();
        }
        let mut indexes = Vec::new();
        if hint.secondary() {
            let Hint::Index(value) = hint else {
                unreachable!()
            };
            if let Some(index) = tx
                .resolve_query_hint(
                    database,
                    collection,
                    value,
                    self.request.strict,
                    &self.query,
                )
                .map_err(|error| self.plan_error(tx, error))?
            {
                indexes.push(index);
            }
        } else if !hint.explicit()
            && natural.is_none()
            && (!policy.identifier() || self.query.identifier_bounds()?.is_none())
        {
            if let Some(sort) = self.sort.as_ref() {
                if let Some(index) = tx.automatic_sort_index(
                    database,
                    collection,
                    &self.query,
                    sort,
                    self.request.strict,
                    &policy,
                )? {
                    indexes.push(index);
                }
            } else {
                for index in tx.filtered_read_indexes(database, collection, &policy)? {
                    if self
                        .query
                        .secondary_index_bounds(&index, 0)?
                        .bounds
                        .is_some()
                    {
                        indexes.push(index);
                    }
                }
            }
        }
        let identity = Projection::parse(&Document::new())?;
        self.selection_indexes = indexes.iter().map(|index| index.id).collect();
        let mut sorter = self
            .sort
            .as_ref()
            .filter(|sort| sort.natural_reverse.is_none())
            .map(|sort| crate::sort::Sorter::new(sort.clone(), false, Some(1)));
        let mut selected = None;
        if !indexes.is_empty() {
            self.select_secondary(tx, &indexes, &identity, &mut sorter, &mut selected)?;
        } else {
            hint.validate_collection(true)
                .map_err(|error| self.plan_error(tx, error))?;
            if policy.forward_clustered_sort
                && policy.identifier()
                && natural.is_none_or(|rev| rev != self.sort.as_ref().unwrap().fields[0].1)
            {
                sorter = None;
            }
            let mut bound = tx.clustered_predicate(database, collection, &self.query)?;
            let query = bound.as_mut().unwrap_or(&mut self.query);
            let bounds = if policy.identifier() && natural.is_none() {
                query.identifier_bounds()?
            } else {
                None
            };
            let mut branches = if policy.identifier() && natural.is_none() {
                query.identifier_branches()?.map(|plans| {
                    crate::index_branches::Cursor::new(
                        plans,
                        crate::index_branches::Order::Sequential,
                    )
                })
            } else {
                None
            };
            if query.uses_expression() {
                query.prepare_expression_constants(bounds.is_some());
            }
            let order = if natural.is_none() && (hint.index() || bounds.is_some()) {
                ScanOrder::Identifier(false)
            } else {
                ScanOrder::Natural(natural.unwrap_or(false))
            };
            if !query.trivially_false()
                && (matches!(order, ScanOrder::Identifier(_)) || branches.is_some())
            {
                tx.index_access(database, identifier);
            }
            let query = bound.as_ref().unwrap_or(&self.query);
            tx.visit_documents_after(
                database,
                collection,
                None,
                Scan {
                    order,
                    bounds: bounds.as_ref(),
                    branches: branches.as_mut(),
                },
                |_, document| {
                    self.check_deadline()?;
                    if !query.matches(&document)? {
                        return Ok(true);
                    }
                    accept(document, &identity, &mut sorter, &mut selected)
                },
            )?;
        }
        if let Some(sorter) = sorter {
            return sorter.finish()?.next();
        }
        Ok(selected)
    }

    fn select_secondary(
        &self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[Index],
        identity: &Projection,
        sorter: &mut Option<crate::sort::Sorter>,
        selected: &mut Option<Document>,
    ) -> Result<()> {
        let mut plans = Vec::new();
        let mut positions = Vec::new();
        for (position, index) in indexes.iter().enumerate() {
            let mut query = self.query.clone();
            query.prepare_secondary_expression_constants(index)?;
            for (plan, prefix, filter) in query.secondary_fetch_plans(index)? {
                plans.push((plan, prefix, false, filter));
                positions.push(position);
            }
        }
        if plans.len() > 1 {
            let output = crate::plan_trial::Output::raw(false);
            let mut trial =
                crate::secondary_trial::Executor::with_output(plans, true, output, Vec::new())
                    .with_index_positions(&positions);
            trial.prepare_across(tx, indexes, self.request.database, self.request.collection)?;
            tx.index_access(self.request.database, trial.selected_index(indexes).id);
            while let Some(value) = trial.next_across(tx, indexes)? {
                self.check_deadline()?;
                let Bson::Document(document) =
                    value.materialize(crate::insert::MAX_STORED_BYTES)?
                else {
                    unreachable!("document scan")
                };
                if !accept(document, identity, sorter, selected)? {
                    break;
                }
            }
        } else {
            let (plan, _, _, query) = plans.pop().expect("one bounded plan");
            let index = &indexes[positions[0]];
            if !query.trivially_false() {
                tx.index_access(self.request.database, index.id);
            }
            // A reverse index walk reverses the record-address tie break,
            // too. A forward walk with a stable sort would pick a different
            // document when several entries have the same key.
            let order = self
                .sort
                .as_ref()
                .map(|sort| crate::secondary_scan::index_order(index, sort, &plan))
                .transpose()?
                .flatten();
            if order.is_some() {
                *sorter = None;
            }
            let mut scan =
                crate::secondary_step::Scan::new(plan, order.unwrap_or(false), index.dedup(), 0);
            let mut slots = crate::merge_slots::Slots::new(1);
            loop {
                self.check_deadline()?;
                match scan.work(tx, index, &mut slots)? {
                    Step::Advanced((key, record)) => {
                        let Some(document) = tx.fetch_secondary_reference(index, &key, &record)?
                        else {
                            continue;
                        };
                        if query.matches(&document)?
                            && !accept(document, identity, sorter, selected)?
                        {
                            break;
                        }
                    }
                    Step::NeedTime => (),
                    Step::Eof => break,
                }
            }
        }
        Ok(())
    }
}

fn accept(
    document: Document,
    projection: &Projection,
    sorter: &mut Option<crate::sort::Sorter>,
    selected: &mut Option<Document>,
) -> Result<bool> {
    if let Some(sorter) = sorter {
        sorter.push(document, projection)?;
        Ok(true)
    } else {
        *selected = Some(document);
        Ok(false)
    }
}
