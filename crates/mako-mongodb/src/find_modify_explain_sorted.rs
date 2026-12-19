//! Capture sorted write candidates at the end of the trial. The first
//! available winning document is still in its buffer at that point.
use super::*;
use crate::secondary_scan::Index;

impl Prepared<'_> {
    pub(super) fn explain_competition(
        &self,
        tx: &mut DocumentTransaction<'_>,
        mode: Mode,
        clock: &Clock,
        explain: &Explain,
        start: Instant,
    ) -> Result<Option<Document>> {
        let Some(sort) = &self.sort else {
            return Ok(None);
        };
        let ns = (self.request.database, self.request.collection);
        let query = &self.query;
        let policy = tx.index_filter(
            ns.0,
            ns.1,
            query,
            Some(sort),
            || {
                self.projection
                    .as_ref()
                    .map_or_else(Vec::new, Projection::cache_fields)
            },
            &self.request.hint,
        )?;
        let Some((indexes, mut executor)) = self.selection_trial(tx, &policy)? else {
            return Ok(None);
        };
        let clustered = tx.record_layout(ns.0, ns.1)?.1;
        let parsed = query.explain_secondary_parsed()?;
        let snapshots = executor.explain_sorted(tx, &indexes, ns, clustered, Some(1))?;
        let mut effects = Effects::default();
        let mut failure = None;
        let mut final_stats = Stats::default();
        if explain.verbosity != Verbosity::QueryPlanner {
            let started = Instant::now();
            let mut run = || -> Result<()> {
                if let Some(value) = executor.next_across(tx, &indexes)? {
                    let Bson::Document(doc) = value.materialize(crate::insert::MAX_STORED_BYTES)?
                    else {
                        unreachable!("write selection returns documents")
                    };
                    effects.matched(self, doc, false, clock)?;
                }
                effects.upsert(self, clock)
            };
            failure = run().err();
            effects.failed = failure.is_some();
            final_stats = executor.sorted_winner_stats(clustered);
            final_stats.ms = started.elapsed().as_millis() as u64;
        }
        let mut indexes: Vec<_> = indexes.into_iter().map(Some).collect();
        let mut plans = Vec::new();
        for trial in &snapshots {
            let index = indexes[trial.index]
                .take()
                .expect("two distinct scan indexes");
            let source = self.ordered_source(index, clustered, sort, trial.blocking, &parsed)?;
            let order = if trial.blocking {
                Order::Blocking
            } else {
                Order::Limit
            };
            plans.push(Plan::Read(Box::new(source), order));
        }
        let mut reply = Response::plan(
            explain,
            ns,
            Some(parsed),
            policy.active(),
            start,
            plans[0].render(self, mode, None, &effects),
        );
        let rejected = plans
            .iter()
            .skip(1)
            .map(|p| p.render(self, mode, None, &effects))
            .collect();
        if explain.verbosity != Verbosity::QueryPlanner {
            reply.execution(
                &final_stats,
                effects.returned,
                plans[0].render(self, mode, Some(&final_stats), &effects),
                failure,
            );
        }
        let mut attempts = Vec::new();
        if explain.verbosity == Verbosity::AllPlansExecution {
            for (i, (plan, trial)) in plans.iter().zip(snapshots).enumerate() {
                let s = &trial.stats;
                let mut counters = if i == 0 {
                    Effects {
                        pending: s.stopped || s.matched > 0,
                        ..Default::default()
                    }
                } else {
                    effects.clone()
                };
                counters.loading = trial.loading;
                let tree = plan.render(self, mode, Some(s), &counters);
                attempts.push(doc!{"nReturned":number(counters.returned),"executionTimeMillisEstimate":number(s.ms),
                    "totalKeysExamined":number(s.keys),"totalDocsExamined":number(s.docs),
                    "score":trial.score,"executionStages":tree});
            }
        }
        reply.alternatives(rejected, attempts);
        Ok(Some(self.finish_explain(reply, mode, explain)))
    }

    fn ordered_source(
        &self,
        index: Index,
        clustered: bool,
        sort: &Sort,
        blocking: bool,
        parsed: &Document,
    ) -> Result<Source> {
        let q = &self.query;
        let mut source = if index.identifier() {
            if clustered {
                return Source::documents(q, parsed, !blocking && !sort.fields[0].1, true);
            }
            Source::identifier(q, q.identifier_bounds()?.unwrap_or_else(Bounds::all), false)?
        } else {
            Source::secondary(q, index, false)?
        };
        if !blocking {
            source.order_index(q, sort)?;
        }
        Ok(source)
    }
}
