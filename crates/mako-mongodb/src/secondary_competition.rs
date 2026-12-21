//! Read trials where different indexes can filter or supply the sort order.
//! A buffered result, including known EOF, belongs to the winning cursor.
use super::*;
use crate::{
    index_bounds::Bounds, plan_cache::filters::Policy, secondary_bounds::Plan,
    secondary_trial::Executor,
};

pub(crate) struct Competition {
    indexes: Vec<Index>,
    plans: Vec<(Plan, u64, bool, Query)>,
    positions: Vec<usize>,
    blocking: Vec<usize>,
    strict: bool,
}

impl Competition {
    /// One bounded, scalar scan per candidate. More complex families
    /// can need unions, multikey assignments or distinct cache identities.
    pub(crate) fn supports_unsorted(query: &Query, indexes: &[Index]) -> bool {
        indexes.len() > 1
            && !query.uses_expression()
            && !query.root_disjunction()
            && indexes.iter().all(|index| {
                index.wildcard.is_none()
                    && !index.dedup()
                    && index.spec.get_bool("unique") != Ok(true)
                    && index.spec.get_bool("sparse") != Ok(true)
                    && !index.spec.contains_key("partialFilterExpression")
                    && index.spec.get_document("key").is_ok_and(|key| {
                        key.len() == 1 && key.values().all(|v| !matches!(v, bson::Bson::String(_)))
                    })
            })
    }

    pub(crate) fn two_scans(&self) -> bool {
        self.plans.len() == 2 && self.positions == [0, 1]
    }

    /// An unprojected unique point removes other predicate assignments.
    /// A separate ordered index can still compete as a full scan, with
    /// every predicate checked against the fetched document.
    pub(crate) fn unique_point(mut self, query: &Query, sort: &Sort) -> Result<Option<Self>> {
        if !self.two_scans() || !self.indexes[0].identifier() {
            return Ok(Some(self));
        }
        if sort.sorts_identifier() {
            return Ok(None);
        }
        let index = &self.indexes[1];
        if !self.blocking.contains(&0) || index.spec.get_bool("sparse") == Ok(true) {
            return Ok(None);
        }
        let plan = Plan::new(index, &Query::parse(&Document::new())?)?;
        let Some(reverse) = index_order(index, sort, &plan)? else {
            return Ok(None);
        };
        self.plans[1] = (plan, 0, reverse, query.clone());
        Ok(Some(self))
    }

    pub(crate) fn plan(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        query: &Query,
        sort: &Sort,
        policy: &Policy,
        strict: bool,
    ) -> Result<Option<Self>> {
        // Root OR is planned by branch. It does not run a trial over the
        // complete predicate even when a single interval union is possible.
        if query.match_all()
            || query.uses_expression()
            || query.trivially_false()
            || query.root_disjunction()
        {
            return Ok(None);
        }
        let mut available = tx.read_candidates(database, collection, policy, Some(query))?;
        if available.is_empty() {
            return Ok(None);
        }
        let mut primary = None;
        if policy.identifier()
            && (crate::collation::matches_identifier() || policy.forward_clustered_sort)
        {
            primary = query.identifier_bounds()?;
            if primary.is_some() || sort.sorts_identifier() {
                if query.identifier_branches()?.is_some() {
                    return Ok(None);
                }
                if let Some((_, id)) = tx.collection_scan_identity(database, collection)? {
                    available.insert(
                        0,
                        Index {
                            id,
                            spec: crate::collation::identifier_spec(),
                            paths: Some(vec![Default::default()]),
                            wildcard: None,
                        },
                    );
                }
            }
        }
        if available.len() < 2 {
            return Ok(None);
        }
        let mut indexes = Vec::new();
        let mut plans = Vec::new();
        let mut blocking = Vec::new();
        let mut positions = Vec::new();
        for index in available {
            crate::session_cache::check_interrupt()?;
            let sparse = index.spec.get_bool("sparse") == Ok(true);
            if sparse && strict {
                continue;
            }
            let bounded = if index.identifier() {
                primary.is_some()
            } else {
                query.secondary_index_bounds(&index, 0)?.bounds.is_some()
            };
            if sparse && !bounded {
                continue;
            }
            let alternatives = if index.identifier() {
                let bounds = primary.clone().unwrap_or_else(Bounds::all);
                vec![(Plan::from_logical(&index, vec![bounds])?, 0, query.clone())]
            } else if bounded {
                query.secondary_read_fetch_plans(&index)?
            } else {
                vec![(
                    Plan::new(&index, &Query::parse(&Document::new())?)?,
                    0,
                    query.clone(),
                )]
            };
            let first = plans.len();
            for (plan, prefix, filter) in alternatives {
                let reverse = if index.identifier() && policy.forward_clustered_sort {
                    Some(false)
                } else {
                    index_order(&index, sort, &plan)?
                };
                if reverse.is_none() {
                    if !bounded {
                        continue;
                    }
                    if crate::secondary_merge::Merge::plan(&index, &plan, sort).is_some() {
                        return Ok(None);
                    }
                    blocking.push(plans.len());
                }
                positions.push(indexes.len());
                plans.push((plan, prefix, reverse.unwrap_or(false), filter));
            }
            if first == plans.len() {
                continue;
            }
            if bounded && crate::secondary_sort_trial::fallback(&index, query, sort)?.is_some() {
                return Ok(None);
            }
            indexes.push(index);
            if indexes.len() > 2 {
                return Ok(None);
            }
        }
        // Retain every eligible multikey assignment of the bounded index.
        // A third competing index or a merge needs separate ranking tests.
        if indexes.len() == 2 && !blocking.is_empty() && plans.len() == blocking.len() + 1 {
            Ok(Some(Self {
                indexes,
                plans,
                positions,
                blocking,
                strict,
            }))
        } else {
            Ok(None)
        }
    }
}

impl Competition {
    pub(crate) fn trial(
        self,
        query: &Query,
        sort: &Sort,
        output: crate::plan_trial::Output,
        cardinality: Vec<crate::plan_trial::Cardinality>,
        allow_disk: bool,
    ) -> Result<(Vec<Index>, Executor)> {
        let Competition {
            indexes,
            positions,
            plans,
            blocking,
            strict,
        } = self;
        sort.validate_collection()
            .map_err(Error::before_execution)?;
        let mut key = crate::plan_cache::Key::sorted(query, output.cache_fields(), sort, strict)?;
        for index in &indexes {
            key = key.with_secondary(index);
        }
        let mut trial = Executor::with_output(plans, false, output, cardinality)
            .with_index_positions(&positions);
        for plan in blocking {
            trial = trial.with_blocking_sort(plan, sort.clone(), allow_disk);
        }
        trial.set_cache(Some(key));
        Ok((indexes, trial))
    }
}

impl Cursor {
    pub(crate) fn resolve_unsorted(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        namespace: (&str, &str),
        indexes: Vec<Index>,
        strict: bool,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<()> {
        debug_assert!(self.sort.is_none());
        let output = crate::plan_trial::Output::Find {
            query: Box::new(self.query.clone()),
            projection: Box::new(self.projection.clone()),
        };
        let mut key =
            crate::plan_cache::Key::new(&self.query, output.cache_fields(), None, strict)?;
        for index in &indexes {
            key = key.with_secondary(index);
        }
        // A cached ordinal selects one scan. Never retain a partial
        // intersection or carry its second scan across cursor batches.
        let positions: Vec<_> = (0..indexes.len()).collect();
        let mut trial = Executor::read_choices_with_limits(
            &self.query,
            &indexes,
            &positions,
            output,
            Vec::new(),
            false,
        )?;
        trial.set_cache(Some(key));
        self.select_scan(tx, namespace, indexes, trial, skip, limit)
    }

    pub(crate) fn resolve_competition(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        namespace: (&str, &str),
        competition: Competition,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<()> {
        let sort = self.sort.take().expect("competing sort");
        let output = crate::plan_trial::Output::Find {
            query: Box::new(self.query.clone()),
            projection: Box::new(self.projection.clone()),
        };
        let (indexes, trial) =
            competition.trial(&self.query, &sort, output, Vec::new(), self.allow_disk)?;
        self.select_scan(tx, namespace, indexes, trial, skip, limit)
    }

    fn select_scan(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        namespace: (&str, &str),
        mut indexes: Vec<Index>,
        mut trial: Executor,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<()> {
        let selected = trial.prepare_sorted(tx, &indexes, namespace, skip, limit)?;
        self.index = Some(indexes.swap_remove(selected));
        self.trial = Some(trial);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn unsorted_winner_rebuilds_bounds_and_keeps_trial_rows_across_batches() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..260 {
                    tx.insert("trial", "items", &doc! {"_id": id, "a": id % 2, "b": id})?;
                }
                Ok(())
            })
            .unwrap();
        let definitions = [
            doc! {"key": {"a": 1}, "name": "by_a"},
            doc! {"key": {"b": 1}, "name": "by_b"},
        ]
        .iter()
        .map(crate::index_spec::normalize)
        .collect::<Result<Vec<_>>>()
        .unwrap();
        store
            .create_indexes(&mut worker, "trial", "items", &definitions)
            .unwrap();
        for (parity, floor, skip, limit) in [
            (0, 0, 0, None),
            (0, 0, 0, None),
            (1, 27, 0, None),
            (1, 27, 5, Some(19)),
        ] {
            let query = Query::parse(&doc! {"a": parity, "b": {"$gt": floor}}).unwrap();
            let projection = Projection::parse(&doc! {"_id": 1}).unwrap();
            let mut cursor = Cursor::new(query, projection, None, false, false);
            let mut ids = Vec::new();
            let mut pending = skip;
            let mut remaining = limit;
            store
                .read_transaction(&mut worker, |tx| {
                    let indexes = tx.bounded_read_indexes(
                        "trial",
                        "items",
                        &cursor.query,
                        false,
                        &Policy::default(),
                        usize::MAX,
                    )?;
                    assert!(Competition::supports_unsorted(&cursor.query, &indexes));
                    cursor.resolve_unsorted(tx, ("trial", "items"), indexes, false, skip, limit)
                })
                .unwrap();
            loop {
                let (rows, more) = store
                    .read_transaction(&mut worker, |tx| {
                        cursor.page(
                            tx,
                            "trial",
                            "items",
                            7,
                            ids.is_empty(),
                            &mut pending,
                            &mut remaining,
                        )
                    })
                    .unwrap();
                ids.extend(rows.iter().map(|row| row.get_i32("_id").unwrap()));
                if !more {
                    break;
                }
                assert!(!rows.is_empty() && ids.len() <= 130);
            }
            ids.sort_unstable();
            let all: Vec<_> = (0..260)
                .filter(|id| id % 2 == parity && *id > floor)
                .collect();
            if let Some(count) = limit {
                assert_eq!(ids.len(), count);
                assert!(ids.iter().all(|id| all.contains(id)));
                assert!(ids.windows(2).all(|w| w[0] != w[1]));
            } else {
                assert_eq!(ids, all);
            }
        }
    }
}
