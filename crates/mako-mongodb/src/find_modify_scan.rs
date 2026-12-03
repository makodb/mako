use super::*;
use crate::{
    hint::ScanOrder,
    index_scan::Step,
    secondary_scan::Index,
    storage::{DocumentTransaction, Scan},
};

impl Prepared<'_> {
    pub fn execute(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Applied> {
        self.execute_with_context(tx, "Plan executor error during findAndModify")
    }

    pub fn execute_with_context(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        context: &str,
    ) -> Result<Applied> {
        self.execute_write(tx)
            .map_err(|error| error.with_executor_context(context))
    }

    /// Ordinary write commands return the underlying execution error directly.
    pub fn execute_write(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Applied> {
        self.check_deadline()?;
        let selected = self.select(tx)?;
        self.check_deadline()?;
        tx.find_modify_selected(
            self.request.database,
            self.request.collection,
            selected,
            &self.query,
            self.update.as_ref(),
            self.request.upsert,
            self.request.new,
        )
    }

    pub fn write_cursor(
        &self,
        tx: &mut DocumentTransaction<'_>,
    ) -> Result<crate::write_scan::Cursor> {
        self.check_deadline()?;
        crate::write_scan::Cursor::new(
            tx,
            self.request.database,
            self.request.collection,
            self.query.clone(),
            &self.request.hint,
            self.request.strict,
        )
        .map_err(|error| self.plan_error(error))
    }

    pub fn update_multi(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        cursor: &mut crate::write_scan::Cursor,
        upsert: bool,
    ) -> Result<Option<Applied>> {
        cursor.validate(tx, self.request.database, self.request.collection)?;
        loop {
            self.check_deadline()?;
            match cursor.work(tx, self.request.database, self.request.collection)? {
                Step::Advanced((record, document)) => {
                    // FETCH and its predicate run before the update-stage
                    // duplicate check, including when an earlier key moved.
                    if cursor.already_updated(&record)? {
                        continue;
                    }
                    let (applied, indexes_affected) = tx.update_scanned(
                        self.request.database,
                        self.request.collection,
                        &record,
                        document,
                        &self.query,
                        self.update.as_ref().expect("update"),
                        self.request.upsert,
                    )?;
                    if indexes_affected {
                        cursor.remember_update(&record)?;
                    }
                    return Ok(Some(applied));
                }
                Step::NeedTime => (),
                Step::Eof => {
                    if !upsert {
                        return Ok(None);
                    }
                    return tx
                        .find_modify_selected(
                            self.request.database,
                            self.request.collection,
                            None,
                            &self.query,
                            self.update.as_ref(),
                            true,
                            false,
                        )
                        .map(Some);
                }
            }
        }
    }

    pub fn delete_cursor(
        &self,
        plan: crate::write_scan::Cursor,
        one: bool,
    ) -> Result<crate::storage::DeleteCursor> {
        let mut query = self.query.clone();
        query.optimize()?;
        crate::storage::DeleteCursor::with_plan(query, plan, one)
    }

    fn select(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Option<Document>> {
        let database = self.request.database;
        let collection = self.request.collection;
        if tx.collection_generation(database, collection)?.is_none() {
            return Ok(None);
        }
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
        let natural = natural_sort.or(natural_hint);
        let mut indexes = Vec::new();
        if self.request.hint.secondary() {
            let Hint::Index(value) = &self.request.hint else {
                unreachable!()
            };
            if let Some(index) = tx
                .resolve_secondary_hint(database, collection, value, self.request.strict)
                .map_err(|error| self.plan_error(error))?
            {
                indexes.push(index);
            }
        } else if !self.request.hint.explicit()
            && natural.is_none()
            && self.query.identifier_bounds()?.is_none()
        {
            if let Some(sort) = self.sort.as_ref() {
                if let Some(index) = tx.automatic_sort_index(
                    database,
                    collection,
                    &self.query,
                    sort,
                    self.request.strict,
                )? {
                    indexes.push(index);
                }
            } else {
                for index in tx.ordered_read_indexes(database, collection)? {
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
        let mut sorter = self
            .sort
            .as_ref()
            .filter(|sort| sort.natural_reverse.is_none())
            .map(|sort| crate::sort::Sorter::new(sort.clone(), false, Some(1)));
        let mut selected = None;
        if !indexes.is_empty() {
            self.select_secondary(tx, &indexes, &identity, &mut sorter, &mut selected)?;
        } else {
            self.request
                .hint
                .validate_collection(true)
                .map_err(|error| self.plan_error(error))?;
            let bounds = if natural.is_none() {
                self.query.identifier_bounds()?
            } else {
                None
            };
            let mut branches = if natural.is_none() {
                self.query.identifier_branches()?.map(|plans| {
                    crate::index_branches::Cursor::new(
                        plans,
                        crate::index_branches::Order::Sequential,
                    )
                })
            } else {
                None
            };
            if self.query.uses_expression() {
                self.query.prepare_expression_constants(bounds.is_some());
            }
            let order = if natural.is_none() && (self.request.hint.index() || bounds.is_some()) {
                ScanOrder::Identifier(false)
            } else {
                ScanOrder::Natural(natural.unwrap_or(false))
            };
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
                    if !self.query.matches(&document)? {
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
            let output = crate::plan_trial::Output::Pipeline {
                transform: None,
                projection: None,
                empty: false,
                materialized: false,
            };
            let mut trial =
                crate::secondary_trial::Executor::with_output(plans, true, output, Vec::new())
                    .with_index_positions(&positions);
            trial.prepare_across(tx, indexes, self.request.database, self.request.collection)?;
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
            let mut scan = crate::secondary_step::Scan::new(plan, false, true, 0);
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
