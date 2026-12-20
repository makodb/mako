//! Compare candidate scans before releasing rejected buffers.
//! Continue the winner, including rows it buffered during the trial.
use super::*;
use crate::{secondary_scan::Index, secondary_trial::Executor};

pub(super) struct Runs {
    indexes: Vec<Index>,
    executor: Executor,
}

/// A version 2 group can consume the winner of a classic plan trial.
/// Retain both the selected executor and its snapshots so the winning
/// read is resumed once and the alternatives keep their original plans.
pub(super) struct Winner {
    runs: Runs,
    rejected: Vec<Document>,
    attempts: Vec<Document>,
    clustered: bool,
    top: Option<u64>,
}

impl Winner {
    pub(super) fn record(self, reply: &mut Response<'_>) {
        reply.alternatives(self.rejected, self.attempts);
    }

    pub(super) fn drain(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        metrics: &mut Metrics,
        mut output: impl FnMut(&mut DocumentTransaction<'_>, Value) -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        let trace = Execution::new();
        let Runs { indexes, executor } = &mut self.runs;
        let result = (|| {
            while let Some(row) = executor.next_across(tx, indexes)? {
                let more = output(tx, row)?;
                metrics.returned += 1;
                if !more {
                    // The trial has already produced its buffered results,
                    // even if a downstream limit now closes the cursor.
                    metrics.returned += executor.buffered_results();
                    break;
                }
            }
            Ok(())
        })();
        metrics.read = executor.sorted_winner_stats(self.clustered);
        metrics.read.ms = start.elapsed().as_millis() as u64;
        metrics.sorted = metrics.read.matched.min(self.top.unwrap_or(u64::MAX));
        metrics.spills = trace.counters().sort_spills;
        metrics.spilled_bytes = trace.counters().sort_spilled_bytes;
        result
    }
}

impl FindScan<'_> {
    /// Both commands plan the same sequence of matching, ordering and
    /// pagination. Preserve the find projection as a source operation, so
    /// even a computed projection is evaluated inside each candidate.
    pub(crate) fn explain_competition(
        self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        policy: &crate::plan_cache::filters::Policy,
        strict: bool,
    ) -> Result<Option<Document>> {
        let query = self.query;
        if query.match_all()
            || query.express_point_id().is_some()
            || query.uses_expression()
            || query.root_disjunction()
            || !tx.has_secondary_indexes(ns.0, ns.1)?
        {
            return Ok(None);
        }
        let mut stages = vec![Stage::Match(query.clone())];
        if let Some(sort) = request
            .command
            .get("sort")
            .filter(|s| s.as_document().is_some_and(|d| !d.is_empty()))
        {
            stages.push(Stage::Sort(Box::new(Sorting::parse(
                sort,
                self.allow_disk,
            )?)));
        }
        if self.skip > 0 {
            stages.push(Stage::Skip(self.skip as u64));
        }
        if let Some(limit) = self.limit {
            stages.push(Stage::Limit(limit as u64));
        }
        let mut pipeline = Pipeline::from_stages(stages, &Hint::None, true, 0)?;
        pipeline.set_api_strict(strict);
        if request
            .command
            .get_document("projection")
            .is_ok_and(|p| !p.is_empty())
        {
            pipeline.source_projection = Some(Box::new(self.projection.clone()));
        }
        let clustered = tx.record_layout(ns.0, ns.1)?.1;
        let pattern = pipeline.trial_sort().and_then(Sorting::index_pattern);
        let competition = pipeline.scan_competition(tx, ns, query, pattern, policy)?;
        if competition.as_ref().is_some_and(|c| !c.two_scans()) {
            return Ok(None);
        }
        let mut choice = Choice {
            index: None,
            competition,
            explicit: false,
            filtered: false,
        };
        let Some(runs) = pipeline.explain_candidates(tx, ns, query, clustered, &mut choice)? else {
            return Ok(None);
        };
        pipeline
            .explain_trial(tx, ns, query.clone(), runs, request, None)
            .map(Some)
    }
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
                    self.native_stage_count == 0 && !clustered,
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
        let projected = self.projects_source();
        if primary.is_some()
            && (!crate::collation::matches_identifier()
                || primary.as_ref().is_some_and(Bounds::is_point) && !clustered && !projected)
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
                || !index.spec.get_document("key").is_ok_and(|k| {
                    (k.len() == 1 || clustered && crate::timeseries::is_bucket(name))
                        && k.values().all(|v| v.as_str().is_none())
                })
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
        let residual = request.nested || self.source_end < self.stages.len() || terminal.is_some();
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
            let mut plan = self.explain_prefix(query.clone(), choice, true, clustered, input)?;
            if let (Some(project), Ok(fields)) = (
                &mut plan.projection,
                request.command.get_document("projection"),
            ) {
                project.spec = fields.clone();
            }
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
        let mut plans = plans.into_iter();
        let plan = plans.next().expect("the trial selected a plan");
        let mut winner = Winner {
            runs: Runs { indexes, executor },
            rejected: plans.map(|p| p.render(None)).collect(),
            attempts,
            clustered,
            top,
        };
        let parsed = query.explain_secondary_parsed()?;
        if self.native_stage_count != 0 {
            return self.explain_native(
                tx,
                ns,
                request,
                (plan, Some(winner)),
                (parsed, false),
                terminal,
            );
        }
        let mut reply =
            Response::plan(request, ns, Some(parsed), false, started, plan.render(None));
        let mut descriptions = if residual {
            plan.source.cursor_access(tx, ns)?;
            self.prepare_explain_stages(request, terminal)?
        } else {
            if !request.command.contains_key("find") {
                reply.optimized_pipeline();
            }
            Vec::new()
        };
        let mut final_run = Metrics::default();
        let mut failure = None;
        if request.runs_pipeline() {
            // An empty consumer can leave the cursor unopened. Once it
            // requests a batch, count reads even past a downstream limit.
            if !residual || !self.source_done {
                let mut bytes = 0;
                failure = winner
                    .drain(tx, &mut final_run, |tx, row| {
                        if residual {
                            return self.cursor_row(&mut bytes, Some(row), Some((tx, ns.0)));
                        }
                        Ok(true)
                    })
                    .err();
            }
        }
        if request.verbosity != Verbosity::QueryPlanner {
            reply.execution(
                &final_run.read,
                final_run.returned,
                plan.render(Some(&final_run)),
                if residual { None } else { failure.take() },
            );
        }
        winner.record(&mut reply);
        if residual {
            if request.runs_pipeline() {
                if let Some(error) = failure {
                    return Err(error);
                }
                self.flush_cursor(Some((tx, ns.0)))?;
                self.feed_explain(None, Some((tx, ns.0)))?;
            }
            self.finish_descriptions(&mut descriptions, request, Some((tx, ns.0)))?;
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
