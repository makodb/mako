//! Compare competing source orders before discarding the losing scan.
//! Continue the winner, including rows it buffered during the trial.
use super::*;
use crate::secondary_scan::Competition;

impl Pipeline {
    pub(super) fn explain_trial(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: Query,
        competition: Competition,
        request: &Request,
        started: Instant,
    ) -> Result<Document> {
        if !competition.two_scans() {
            return Err(Error::unsupported(
                "explain for multiple aggregate bounds on one index",
            ));
        }
        let pos = self.source_sort.expect("sort competition");
        let Stage::Sort(sort) = &self.stages[pos] else {
            unreachable!()
        };
        let order = sort.index_pattern().expect("indexable sort");
        let pattern = Bson::Document(order.explain_pattern());
        let (top, disk) = (sort.top, sort.allows_disk());
        let clustered = tx.record_layout(ns.0, ns.1)?.1;
        let (output, cardinality) = self.trial_output();
        let (indexes, mut executor) =
            competition.trial(&query, order, output, cardinality, disk)?;
        let snapshots = executor.explain_sorted(tx, &indexes, ns, clustered, None)?;
        let mut final_run = Metrics::default();
        let mut failure = None;
        if request.verbosity != Verbosity::QueryPlanner {
            let start = Instant::now();
            let trace = Execution::new();
            loop {
                match executor.next_across(tx, &indexes) {
                    Ok(None) => break,
                    Ok(Some(_)) => final_run.returned += 1,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            final_run.read = executor.sorted_winner_stats(clustered);
            final_run.read.ms = start.elapsed().as_millis() as u64;
            final_run.sorted = final_run.read.matched.min(top.unwrap_or(u64::MAX));
            final_run.spills = trace.counters().sort_spills;
            final_run.spilled_bytes = trace.counters().sort_spilled_bytes;
        }
        let mut indexes: Vec<_> = indexes.into_iter().map(Some).collect();
        let mut plans = Vec::new();
        let mut attempts = Vec::new();
        for trial in snapshots {
            let index = indexes[trial.index]
                .take()
                .expect("separate candidate indexes");
            if !plans.is_empty() {
                // Rebuild the sort description, never the candidate executor.
                let mut sort = Sorting::parse(&pattern, disk)?;
                sort.top = top;
                self.stages[pos] = Stage::Sort(Box::new(sort));
            }
            let index = (!index.identifier()).then_some(index);
            let choice = Choice {
                index,
                competition: None,
                explicit: false,
                filtered: false,
            };
            let plan = self.explain_prefix(query.clone(), choice, true, clustered)?;
            if request.verbosity == Verbosity::AllPlansExecution {
                let m = Metrics {
                    read: trial.stats,
                    returned: trial.returned,
                    sorted: trial.sorted,
                    trial_eof: Some(trial.exhausted),
                    ..Default::default()
                };
                attempts.push(doc! {
                    "nReturned":number(m.returned),"executionTimeMillisEstimate":number(m.read.ms),
                    "totalKeysExamined":number(m.read.keys),"totalDocsExamined":number(m.read.docs),
                    "score":trial.score,"executionStages":plan.render(Some(&m))
                });
            }
            plans.push(plan);
        }
        let mut reply = Response::plan(
            request,
            ns,
            Some(query.explain_secondary_parsed()?),
            false,
            started,
            plans[0].render(None),
        );
        reply.optimized_pipeline();
        if request.verbosity != Verbosity::QueryPlanner {
            reply.execution(
                &final_run.read,
                final_run.returned,
                plans[0].render(Some(&final_run)),
                failure,
            );
        }
        reply.alternatives(
            plans.iter().skip(1).map(|p| p.render(None)).collect(),
            attempts,
        );
        Ok(reply.finish())
    }
}
