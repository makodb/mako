use super::{values::Values, Request};
use crate::{
    error::Result,
    hint::{Hint, ScanOrder},
    index_scan::Step,
    secondary_scan::Index,
    storage::{DocumentTransaction, Scan},
};
use bson::Bson;

impl Request<'_> {
    pub fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: Option<&str>,
    ) -> Result<Vec<Bson>> {
        let mut values = Values::default();
        if let Some(collection) = collection {
            self.scan(tx, database, collection, &mut values)
                .map_err(|error| {
                    error.with_executor_context("Executor error during distinct command")
                })?;
        }
        values.finish()
    }

    fn scan(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        values: &mut Values,
    ) -> Result<()> {
        let index = if self.hint.secondary() {
            let Hint::Index(value) = &self.hint else {
                unreachable!()
            };
            tx.resolve_secondary_hint(database, collection, value, false)
                .map_err(|error| self.plan_error(error, database, collection))?
        } else if !self.hint.explicit() {
            let mut indexes = tx.distinct_indexes(database, collection, self.key)?;
            if self.empty_query {
                indexes.retain(|index| {
                    index
                        .spec
                        .get_document("key")
                        .expect("normalized index")
                        .keys()
                        .next()
                        .is_some_and(|key| key == self.key)
                });
                indexes.into_iter().min_by_key(|index| {
                    index
                        .spec
                        .get_document("key")
                        .expect("normalized index")
                        .len()
                })
            } else {
                let mut selected = None;
                for index in indexes {
                    let bounded = self
                        .query
                        .secondary_index_bounds(&index, 0)?
                        .bounds
                        .is_some();
                    if bounded {
                        selected = Some(index);
                        break;
                    }
                }
                selected
            }
        } else {
            None
        };
        if let Some(index) = index {
            return self.secondary(tx, &index, values);
        }
        self.hint
            .validate_collection(true)
            .map_err(|error| self.plan_error(error, database, collection))?;
        let natural = self.hint.natural_direction()?;
        let bounds = if natural.is_none() {
            self.query.identifier_bounds()?
        } else {
            None
        };
        let mut branches = if natural.is_none() {
            self.query.identifier_branches()?.map(|plans| {
                crate::index_branches::Cursor::new(plans, crate::index_branches::Order::Sequential)
            })
        } else {
            None
        };
        let order = if self.hint.index() || bounds.is_some() {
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
                if self.query.matches(&document)? {
                    values.document(&document, &self.path)?;
                }
                Ok(true)
            },
        )?;
        Ok(())
    }

    fn secondary(
        &self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
        values: &mut Values,
    ) -> Result<()> {
        let mut query = self.query.clone();
        query.prepare_secondary_expression_constants(index)?;
        let plan = crate::secondary_bounds::Plan::new(index, &query)?;
        let pattern = crate::index_key::Pattern::new(&index.spec)?;
        let field = index
            .spec
            .get_document("key")
            .expect("normalized index")
            .keys()
            .position(|field| field == self.key);
        let exact = query.count_secondary_exact(&plan, index)?;
        let covered = field.is_some_and(|field| {
            if self.empty_query {
                field == 0
            } else {
                exact
                    && index
                        .paths
                        .as_ref()
                        .is_some_and(|paths| paths[field].is_empty())
            }
        });
        let mut scan = crate::secondary_step::Scan::new(plan, false, !covered, 0);
        let mut positions = crate::merge_slots::Slots::new(1);
        loop {
            self.check_deadline()?;
            match scan.work(tx, index, &mut positions)? {
                Step::Advanced((key, record)) => {
                    let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                        continue;
                    };
                    if covered {
                        let value = pattern.value_for_key(
                            &document,
                            &key,
                            field.expect("covered field"),
                        )?;
                        values.terminal(self.path.last().expect("nonempty path"), &value)?;
                    } else if query.matches(&document)? {
                        values.document(&document, &self.path)?;
                    }
                }
                Step::NeedTime => (),
                Step::Eof => return Ok(()),
            }
        }
    }
}
