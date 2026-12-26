use super::{values::Values, Request};
use crate::{
    error::Result,
    hint::{Hint, ScanOrder},
    index_scan::Step,
    secondary_scan::Index,
    storage::{DocumentTransaction, Scan},
};
use bson::Bson;

pub(super) enum Selection {
    Single(Option<Box<Index>>),
    Competing(Vec<Index>, Vec<usize>),
    Remaining(Vec<Index>),
}

impl Request<'_> {
    pub(super) fn select(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        policy: &crate::plan_cache::filters::Policy,
        hint: &Hint,
    ) -> Result<Selection> {
        let index = if hint.secondary() {
            let Hint::Index(value) = hint else {
                unreachable!()
            };
            tx.resolve_query_hint(database, collection, value, false, &self.query)
                .map_err(|error| self.plan_error(tx, error, database, collection))?
        } else if !hint.explicit() {
            let mut indexes = tx.filtered_read_indexes(database, collection, policy)?;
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
                let mut fallback = Vec::new();
                let mut covered = None;
                for (position, index) in indexes.iter().enumerate() {
                    let bounded = self
                        .query
                        .secondary_index_bounds(index, 0)?
                        .bounds
                        .is_some();
                    if bounded {
                        fallback.push(position);
                        let pattern = index.spec.get_document("key").expect("normalized index");
                        let field = pattern.keys().position(|name| name == self.key);
                        if field.is_some_and(|field| {
                            index
                                .paths
                                .as_ref()
                                .is_some_and(|paths| paths[field].is_empty())
                        }) {
                            let plan = crate::secondary_bounds::Plan::new(index, &self.query)?;
                            if self.query.distinct_secondary_exact(&plan, index)? {
                                covered = Some(position);
                                break;
                            }
                        }
                    }
                }
                if covered.is_none() && fallback.len() > 1 {
                    return Ok(Selection::Competing(indexes, fallback));
                }
                if let Some(position) = covered.or_else(|| fallback.first().copied()) {
                    Some(indexes.swap_remove(position))
                } else {
                    return Ok(Selection::Remaining(indexes));
                }
            }
        } else {
            None
        };
        Ok(Selection::Single(index.map(Box::new)))
    }

    pub(crate) fn requires_text_index(&self) -> bool {
        self.query.text().is_some()
    }

    pub fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: Option<&str>,
    ) -> Result<Vec<Bson>> {
        let _collation = self.ordering.enter();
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
        let policy = tx.index_filter(
            database,
            collection,
            &self.query,
            None,
            Vec::new,
            &self.hint,
        )?;
        let hint = policy.hint(&self.hint);
        if self.requires_text_index() {
            let mut query = self.query.clone();
            let options = crate::text_search::Options {
                hinted: hint.explicit(),
                ..Default::default()
            };
            let (index, mut scan) = tx
                .text_index(database, collection, &mut query, &policy, options)
                .map_err(|error| {
                    error
                        .with_plan_context(|attempted| {
                            crate::query::PlanContext {
                                collation: self.collation,
                                ..crate::query::PlanContext::new(database, collection, &query)
                            }
                            .format_indexed(tx, attempted)
                        })
                        .before_execution()
                })?;
            tx.index_access(database, index.id);
            while let Some((_, document)) = scan.next(tx, database, collection, &index)? {
                if query.matches(&document)? {
                    values.document(&document, &self.path)?;
                }
            }
            return Ok(());
        }
        if self.query.near().is_some() {
            let Some(index) = tx
                .proximity_index(database, collection, &self.query, hint, false, &policy)
                .map_err(|error| self.plan_error(tx, error, database, collection))?
            else {
                return Ok(());
            };
            tx.index_access(database, index.id);
            return crate::geo::near::visit(tx, &index, &self.query, |document| {
                values.document(document, &self.path)?;
                Ok(true)
            });
        }
        let index = match self.select(tx, database, collection, &policy, hint)? {
            Selection::Competing(indexes, positions) => {
                return self
                    .competing_indexes(tx, database, collection, &indexes, &positions, values)
            }
            Selection::Remaining(indexes) => {
                if self.indexed_disjunction(tx, database, &indexes, values)? {
                    return Ok(());
                }
                None
            }
            Selection::Single(index) => index,
        };
        if let Some(index) = index {
            if !self.query.trivially_false() {
                tx.index_access(database, index.id);
            }
            return self.secondary(tx, database, collection, &index, values);
        }
        hint.validate_collection(true)
            .map_err(|error| self.plan_error(tx, error, database, collection))?;
        let bound = tx.clustered_predicate(database, collection, &self.query)?;
        let query = bound.as_ref().unwrap_or(&self.query);
        let natural = if policy.identifier() {
            hint.natural_direction()?
        } else {
            Some(false)
        };
        let bounds = if natural.is_none() {
            query.identifier_bounds()?
        } else {
            None
        };
        let mut branches = if natural.is_none() {
            query.identifier_branches()?.map(|plans| {
                crate::index_branches::Cursor::new(plans, crate::index_branches::Order::Sequential)
            })
        } else {
            None
        };
        let order = if hint.index()
            || bounds.is_some()
            || (policy.identifier() && !hint.explicit() && self.empty_query && self.key == b"_id")
        {
            ScanOrder::Identifier(false)
        } else {
            ScanOrder::Natural(natural.unwrap_or(false))
        };
        if !query.trivially_false()
            && (matches!(order, ScanOrder::Identifier(_)) || branches.is_some())
        {
            tx.identifier_access(database, collection)?;
        } else if !query.trivially_false() {
            tx.natural_access(database, collection)?;
        }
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
                if query.matches(&document)? {
                    values.document(&document, &self.path)?;
                }
                Ok(true)
            },
        )?;
        Ok(())
    }

    fn indexed_disjunction(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        indexes: &[Index],
        values: &mut Values,
    ) -> Result<bool> {
        let Some(branches) = self.query.distinct_disjuncts()? else {
            return Ok(false);
        };
        let mut assignments = Vec::new();
        for mut branch in branches {
            let mut selected = None;
            for (position, index) in indexes.iter().enumerate() {
                if branch.secondary_index_bounds(index, 0)?.bounds.is_some() {
                    selected = Some(position);
                    break;
                }
            }
            let Some(position) = selected else {
                return Ok(false);
            };
            branch.prepare_secondary_expression_constants(&indexes[position])?;
            assignments.push((position, branch));
        }
        // Indexed OR children are emitted in catalog tag order. A later
        // branch must not revisit a record already accepted by an earlier one.
        assignments.sort_by_key(|(position, _)| *position);
        for group in assignments.chunk_by(|(left, _), (right, _)| left == right) {
            tx.index_access(database, indexes[group[0].0].id);
        }
        let mut seen = crate::record_set::RecordSet::new();
        for (position, branch) in assignments {
            let index = &indexes[position];
            let plan = crate::secondary_bounds::Plan::new(index, &branch)?;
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
                        if branch.matches(&document)?
                            && seen.insert(key[key.len() - 12..].to_vec())?
                        {
                            values.document(&document, &self.path)?;
                        }
                    }
                    Step::NeedTime => (),
                    Step::Eof => break,
                }
            }
        }
        Ok(true)
    }

    fn competing_indexes(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        indexes: &[Index],
        positions: &[usize],
        values: &mut Values,
    ) -> Result<()> {
        let mut trial = crate::secondary_trial::Executor::read_choices(
            &self.query,
            indexes,
            positions,
            crate::plan_trial::Output::raw(false),
        )?;
        trial.prepare_across(tx, indexes, database, collection)?;
        trial.register_access(tx, database, indexes);
        while let Some(value) = trial.next_across(tx, indexes)? {
            self.check_deadline()?;
            let Bson::Document(document) = value.materialize(crate::insert::MAX_STORED_BYTES)?
            else {
                unreachable!("document scan")
            };
            values.document(&document, &self.path)?;
        }
        Ok(())
    }

    pub(super) fn distinct_field(
        &self,
        query: &crate::query::Query,
        index: &Index,
        plan: &crate::secondary_bounds::Plan,
    ) -> Result<Option<usize>> {
        // Distinct expands the selected terminal array. An empty array
        // contributes no values, while its positional key is undefined.
        if crate::index_key::positional_path(self.key) {
            return Ok(None);
        }
        let field = index
            .spec
            .get_document("key")
            .expect("normalized index")
            .keys()
            .position(|field| field == self.key);
        let exact = query.distinct_secondary_exact(plan, index)?;
        let covered = field.is_some_and(|field| {
            if plan.components[field].hashed
                || crate::geo::index::geographic(&index.spec)
                || index.wildcard.is_some()
                || crate::text_search::catalog::is_text(&index.spec)
            {
                return false;
            }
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
        Ok(field.filter(|_| covered))
    }

    fn secondary(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: &Index,
        values: &mut Values,
    ) -> Result<()> {
        let mut query = self.query.clone();
        query.prepare_secondary_expression_constants(index)?;
        let plan = crate::secondary_bounds::Plan::new(index, &query)?;
        let pattern = crate::index_key::Pattern::new(index.catalog_spec())?;
        let field = self.distinct_field(&query, index, &plan)?;
        let covered = field.is_some();
        if !covered {
            if let Some(plans) = query.secondary_trial_plans(index)? {
                let plans = plans
                    .into_iter()
                    .map(|(plan, prefix, filter)| (plan, prefix, false, filter))
                    .collect();
                let output = crate::plan_trial::Output::raw(false);
                let mut trial =
                    crate::secondary_trial::Executor::with_output(plans, true, output, Vec::new());
                trial.prepare(tx, index, database, collection, 0, None)?;
                while let Some(value) = trial.next(tx, index)? {
                    self.check_deadline()?;
                    let Bson::Document(document) =
                        value.materialize(crate::insert::MAX_STORED_BYTES)?
                    else {
                        unreachable!("document scan")
                    };
                    values.document(&document, &self.path)?;
                }
                return Ok(());
            }
        }
        // A collated DISTINCT_SCAN must fetch the original spelling. For an
        // unfiltered leading key it visits the first record in each class
        // and contributes every value from that record's distinct path.
        if let Some(field) = field {
            let fetch_prefix = self.empty_query && !crate::collation::simple();
            let mut cursor = super::seek::Secondary::new(plan, field, false);
            while let Some((key, record)) = cursor.next(tx, index)? {
                self.check_deadline()?;
                let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                    continue;
                };
                if fetch_prefix {
                    values.document(&document, &self.path)?;
                } else {
                    let value = pattern.value_for_key(&document, &key, field)?;
                    values.terminal(self.path.last().expect("nonempty path"), &value)?;
                }
            }
            return Ok(());
        }
        let mut scan = crate::secondary_step::Scan::new(plan, false, true, 0);
        let mut positions = crate::merge_slots::Slots::new(1);
        loop {
            self.check_deadline()?;
            match scan.work(tx, index, &mut positions)? {
                Step::Advanced((key, record)) => {
                    let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                        continue;
                    };
                    if query.matches(&document)? {
                        values.document(&document, &self.path)?;
                    }
                }
                Step::NeedTime => (),
                Step::Eof => return Ok(()),
            }
        }
    }
}
