//! Read trials where different indexes can filter and supply the sort order.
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
        let (mut indexes, mut trial) =
            competition.trial(&self.query, &sort, output, Vec::new(), self.allow_disk)?;
        let selected = trial.prepare_sorted(tx, &indexes, namespace, skip, limit)?;
        self.index = Some(indexes.swap_remove(selected));
        self.trial = Some(trial);
        Ok(())
    }
}
