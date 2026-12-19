//! Compare candidate scans before releasing rejected buffers.
//! Continue the winner, including rows it buffered during the trial.
use super::*;
use crate::{secondary_scan::Index, secondary_trial::Executor};

pub(super) struct Runs {
    indexes: Vec<Index>,
    executor: Executor,
}

impl Pipeline {
    fn trial_sort(&self) -> Option<&Sorting> {
        match self.stages.get(self.source_sort?) {
            Some(Stage::Sort(s)) if s.index_pattern().is_some() => Some(s),
            _ => None,
        }
    }

    pub(super) fn explain_candidates(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: &Query,
        clustered: bool,
        choice: &mut Choice,
    ) -> Result<Option<Runs>> {
        if !query.trivially_false()
            && !query.match_all()
            && !query.uses_expression()
            && !query.root_disjunction()
            && (self.source_sort.is_none() || self.trial_sort().is_some())
        {
            if let Some(indexes) = self.bounded_pair(tx, ns, query, clustered)? {
                let (output, cardinality) = self.trial_output();
                let mut executor = Executor::read_choices_with_limits(
                    query,
                    &indexes,
                    &[0, 1],
                    output,
                    cardinality,
                )?;
                if let Some(sort) = self.trial_sort() {
                    executor.order_choices(
                        &indexes,
                        sort.index_pattern().unwrap(),
                        sort.allows_disk(),
                    )?;
                }
                return Ok(Some(Runs { indexes, executor }));
            }
        }
        let Some(competition) = choice.competition.take() else {
            return Ok(None);
        };
        if !competition.two_scans() {
            return Err(Error::unsupported(
                "explain for multiple aggregate bounds on one index",
            ));
        }
        let sort = self.trial_sort().expect("competing index sort");
        let (output, cardinality) = self.trial_output();
        let (indexes, executor) = competition.trial(
            query,
            sort.index_pattern().unwrap(),
            output,
            cardinality,
            sort.allows_disk(),
        )?;
        Ok(Some(Runs { indexes, executor }))
    }

    /// With a projection the planner can choose between fetching by _id
    /// and fetching by a second constrained field. Without it the unique
    /// point wins before enumeration, except for an alternative sort order.
    fn bounded_pair(
        &self,
        tx: &mut DocumentTransaction<'_>,
        (db, name): (&str, &str),
        query: &Query,
        clustered: bool,
    ) -> Result<Option<Vec<Index>>> {
        let primary = query.identifier_bounds()?;
        let projected = self.source_projection.is_some()
            || self.stages[..self.source_end]
                .iter()
                .any(|s| matches!(s, Stage::Transform(_)));
        if primary.is_some()
            && (clustered
                || !crate::collation::matches_identifier()
                || primary.as_ref().is_some_and(Bounds::is_point) && !projected)
        {
            return Ok(None);
        }
        let mut indexes = Vec::new();
        if primary.is_some() {
            let Some((_, id)) = tx.collection_scan_identity(db, name)? else {
                return Ok(None);
            };
            indexes.push(Index {
                id,
                spec: crate::collation::identifier_spec(),
                paths: Some(vec![Default::default()]),
                wildcard: None,
            });
        }
        for index in tx.ordered_read_indexes(db, name)? {
            if index.dedup()
                || self.api_strict && index.spec.get_bool("sparse") == Ok(true)
                || !index
                    .spec
                    .get_document("key")
                    .is_ok_and(|k| k.len() == 1 && k.values().all(|v| v.as_str().is_none()))
            {
                continue;
            }
            if query.secondary_index_bounds(&index, 0)?.bounds.is_some() {
                indexes.push(index);
            }
        }
        // An unbounded _id order adds a third plan in this case.
        if indexes.len() != 2
            || primary.is_none()
                && self
                    .trial_sort()
                    .is_some_and(|s| s.index_pattern().unwrap().sorts_identifier())
        {
            return Ok(None);
        }
        Ok(Some(indexes))
    }

    pub(super) fn explain_trial(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: Query,
        runs: Runs,
        request: &Request,
        terminal: Option<Document>,
    ) -> Result<Document> {
        let started = Instant::now();
        let residual = self.source_end < self.stages.len() || terminal.is_some();
        let shape = self.trial_sort().map(|sort| {
            (
                self.source_sort.unwrap(),
                Bson::Document(sort.index_pattern().unwrap().explain_pattern()),
                sort.top,
                sort.allows_disk(),
            )
        });
        let top = shape.as_ref().and_then(|(_, _, n, _)| *n);
        let clustered = tx.record_layout(ns.0, ns.1)?.1;
        let Runs {
            indexes,
            mut executor,
        } = runs;
        let snapshots = executor.explain_sorted(tx, &indexes, ns, clustered, None)?;
        let mut plans = Vec::new();
        let mut attempts = Vec::new();
        for trial in snapshots {
            let index = &indexes[trial.index];
            if !plans.is_empty() {
                if let Some((pos, pattern, top, disk)) = &shape {
                    // Rebuild the sort description, never the candidate executor.
                    let mut sort = Sorting::parse(pattern, *disk)?;
                    sort.top = *top;
                    self.stages[*pos] = Stage::Sort(Box::new(sort));
                }
            }
            let input = if trial.intersection {
                Some(Source::intersection(&query, &indexes)?)
            } else if trial.whole_index && !index.identifier() {
                Some(Source::full_index(&query, index.clone())?)
            } else {
                None
            };
            let index = (!index.identifier()).then(|| index.clone());
            let choice = Choice {
                index,
                competition: None,
                explicit: false,
                filtered: false,
            };
            let plan = self.explain_prefix(query.clone(), choice, true, clustered, input)?;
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
        let mut descriptions = if residual {
            plans[0].source.cursor_access(tx, ns)?;
            self.prepare_explain_stages(request, terminal)?
        } else {
            reply.optimized_pipeline();
            Vec::new()
        };
        let mut final_run = Metrics::default();
        let mut failure = None;
        if request.verbosity != Verbosity::QueryPlanner {
            let start = Instant::now();
            let trace = Execution::new();
            // An empty consumer can leave the cursor unopened. Once it
            // requests a batch, count reads even past a downstream limit.
            if !residual || !self.source_done {
                loop {
                    match executor.next_across(tx, &indexes) {
                        Ok(None) => break,
                        Ok(Some(row)) => {
                            if residual && self.needs_input() {
                                self.feed_explain(Some(row))?;
                            }
                            final_run.returned += 1;
                        }
                        Err(error) => {
                            failure = Some(error);
                            break;
                        }
                    }
                }
            }
            final_run.read = executor.sorted_winner_stats(clustered);
            final_run.read.ms = start.elapsed().as_millis() as u64;
            final_run.sorted = final_run.read.matched.min(top.unwrap_or(u64::MAX));
            final_run.spills = trace.counters().sort_spills;
            final_run.spilled_bytes = trace.counters().sort_spilled_bytes;
        }
        if request.verbosity != Verbosity::QueryPlanner {
            reply.execution(
                &final_run.read,
                final_run.returned,
                plans[0].render(Some(&final_run)),
                if residual { None } else { failure.take() },
            );
        }
        reply.alternatives(
            plans.iter().skip(1).map(|p| p.render(None)).collect(),
            attempts,
        );
        if residual {
            if request.verbosity != Verbosity::QueryPlanner {
                if let Some(error) = failure {
                    return Err(error);
                }
                self.feed_explain(None)?;
            }
            self.finish_descriptions(&mut descriptions);
            Ok(reply.pipeline(
                descriptions,
                self.explain_rows.as_deref(),
                started.elapsed().as_millis() as i64,
            ))
        } else {
            Ok(reply.finish())
        }
    }
}
