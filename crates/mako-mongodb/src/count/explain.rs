//! Explain count uses the same query, hints and catalog as a regular count.
//! A count consumer can stop before its input stage observes end of stream.
use super::*;
use crate::{
    ddl_request::wrong_types,
    explain::{
        read::{number, stage, Source, Stats},
        Request as Explain, Response, Verbosity,
    },
};
use bson::doc;
use std::time::Instant;

pub(crate) fn explain_target(command: &mut Document) -> Result<Target> {
    let value = command.get("count").expect("nested count");
    let target = match value {
        Bson::String(name) | Bson::Symbol(name) => {
            if name.is_empty() {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!(
                        "Invalid namespace specified '{}'",
                        command.get_str("$db").unwrap()
                    ),
                ));
            }
            if name.starts_with('.') {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!("Collection names cannot start with '.': {name}"),
                ));
            }
            if name.contains('\0') {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "collection name cannot contain null bytes",
                ));
            }
            Target::Name(name.clone())
        }
        Bson::Binary(_) => target(command)?,
        other => {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!(
                    "collection name has invalid type {}",
                    crate::command::bson_type_name(other)
                ),
            ))
        }
    };
    // Only the outer explain carries an effective deadline and write concern.
    // The inner command still performs type validation.
    for (key, value) in &*command {
        match key.as_str() {
            Some("skip" | "maxTimeMS") if !matches!(value, Bson::Null | Bson::Undefined) => {
                let n = crate::key::numeric_truncated_integer(value)?.ok_or_else(|| {
                    wrong_types(&format!("count.{key}"), value, "double, decimal, int, long")
                })?;
                if n < 0 {
                    return Err(Error::bad_value(format!(
                        "BSON field '{key}' value must be >= 0, actual value '{n}'"
                    )));
                }
            }
            Some("limit") => {
                if !matches!(
                    value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                ) {
                    return Err(Error::bad_value("limit value is not a valid number"));
                }
                if crate::key::numeric_integer(value)?.is_none() {
                    let mut message = b"Expected an integer: limit: ".to_vec();
                    crate::bson_diagnostic::value(&mut message, value)?;
                    return Err(Error::from_bytes(9, "FailedToParse", message));
                }
            }
            Some("hint") if !matches!(value, Bson::Document(_) | Bson::String(_)) => {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "Hint must be a string or an object",
                ));
            }
            Some("readConcern") => {
                object(value, "readConcern")?;
            }
            Some("mirrored") if !matches!(value, Bson::Boolean(_)) => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "Field 'mirrored' should be a boolean value, but found: {}",
                        crate::command::bson_type_name(value)
                    ),
                ))
            }
            _ => (),
        }
    }
    command.remove("writeConcern");
    command.remove("maxTimeMS");
    Ok(target)
}

#[derive(Default)]
struct Counts {
    counted: u64,
    skipped: u64,
}

fn render(input: Option<Document>, stats: Option<&Stats>, counts: &Counts) -> Document {
    let mut plan = doc! {"isCached":false};
    let kind = if input.is_some() {
        "COUNT"
    } else {
        "RECORD_STORE_FAST_COUNT"
    };
    let works = stats.map_or(0, |s| s.works + u64::from(s.stopped));
    plan.extend(stage(kind, &Document::new(), stats, works, 0, true));
    if stats.is_some() {
        plan.insert("nCounted", number(counts.counted));
        plan.insert("nSkipped", number(counts.skipped));
    }
    if let Some(source) = input {
        plan.insert("inputStage", source);
    }
    plan
}

enum Plan {
    Scan(Box<Source>),
    Trials(
        Box<crate::secondary_trial::Executor>,
        Vec<crate::secondary_scan::Index>,
    ),
}

impl Request<'_> {
    pub(crate) fn explain(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        exists: bool,
        request: &Explain,
    ) -> Result<Document> {
        let _scope = self.ordering.enter();
        let start = Instant::now();
        let (db, name) = ns;
        let policy = tx.index_filter(db, name, &self.query, None, Vec::new, &self.hint)?;
        let hint = policy.hint(&self.hint);
        let fast = exists && self.query.match_all() && !hint.explicit();
        let mut parsed = None;
        let mut query = self.query.clone();
        let input = if !exists {
            if query.text().is_some() && hint.explicit() {
                return Err(Error::bad_value("text and hint not allowed in same query"));
            }
            Some(Plan::Scan(Box::new(Source::eof())))
        } else if fast {
            None
        } else {
            let predicate = if query.trivially_false() {
                doc! {"$alwaysFalse":1}
            } else {
                query.explain_secondary_parsed()?
            };
            let source = self
                .input(tx, ns, &policy, hint, &mut query, &predicate)
                .map_err(|e| {
                    e.with_plan_context(|attempted| {
                        crate::query::PlanContext {
                            collation: self.collation,
                            ..crate::query::PlanContext::new(db, name, &self.query)
                        }
                        .format_count(tx, attempted)
                    })
                })?;
            parsed = Some(if query.text().is_some() {
                query.explain_secondary_parsed()?
            } else {
                predicate
            });
            Some(source)
        };
        let mut input = match input {
            Some(Plan::Trials(mut executor, indexes)) => {
                let trials = executor.explain_candidates(tx, ns, &indexes, &query)?;
                let winner = &trials[0];
                let mut counts = Counts::default();
                let mut reply = Response::plan(
                    request,
                    ns,
                    parsed,
                    policy.active(),
                    start,
                    render(Some(winner.render(None)), None, &counts),
                );
                let rejected = trials
                    .iter()
                    .skip(1)
                    .map(|t| render(Some(t.render(None)), None, &counts))
                    .collect();
                if request.verbosity != Verbosity::QueryPlanner {
                    let started = Instant::now();
                    let failure = loop {
                        match executor.next_across(tx, &indexes) {
                            Ok(Some(_)) => {
                                if !self.accept(&mut counts) {
                                    break None;
                                }
                            }
                            Ok(None) => break None,
                            Err(error) => break Some(error),
                        }
                    };
                    let mut stats = executor.winner_stats(counts.counted + counts.skipped);
                    stats.ms = started.elapsed().as_millis() as u64;
                    let tree = render(
                        Some(winner.render(Some(&stats))),
                        Some(&Stats {
                            works: counts.counted + counts.skipped + 1,
                            ms: stats.ms,
                            ..Stats::default()
                        }),
                        &counts,
                    );
                    reply.execution(&stats, 0, tree, failure);
                }
                let mut attempts = Vec::new();
                if request.verbosity == Verbosity::AllPlansExecution {
                    // The winning candidate's snapshot precedes COUNT.
                    // Rejected candidates share COUNT's completed parent
                    // and retain their own trial-only child counters.
                    for (i, trial) in trials.iter().enumerate() {
                        let stats = &trial.stats;
                        let mut tree = if i == 0 {
                            render(
                                Some(trial.render(Some(stats))),
                                Some(&Stats::default()),
                                &Counts::default(),
                            )
                        } else {
                            render(
                                Some(trial.render(Some(stats))),
                                Some(&Stats {
                                    works: counts.counted + counts.skipped + 1,
                                    ..Stats::default()
                                }),
                                &counts,
                            )
                        };
                        if i == 0 {
                            // A completed winner can still have buffered rows.
                            tree.insert("isEOF", i32::from(!stats.stopped && stats.matched == 0));
                        }
                        attempts.push(doc!{"nReturned":0,"executionTimeMillisEstimate":number(stats.ms),
                            "totalKeysExamined":number(stats.keys),"totalDocsExamined":number(stats.docs),
                            "score":trial.score,"executionStages":tree});
                    }
                }
                reply.alternatives(rejected, attempts);
                return Ok(reply.finish());
            }
            Some(Plan::Scan(source)) => Some(source),
            None => None,
        };
        let mut counts = Counts::default();
        let mut reply = Response::plan(
            request,
            ns,
            parsed,
            policy.active(),
            start,
            render(input.as_ref().map(|s| s.render(None)), None, &counts),
        );
        if request.verbosity != Verbosity::QueryPlanner {
            let mut stats = Stats::default();
            let executed = Instant::now();
            let failure = if let Some(source) = &mut input {
                source
                    .visit(tx, ns, &query, &mut stats, |_| Ok(self.accept(&mut counts)))
                    .err()
            } else {
                let count = tx.identifier_record_count(db, name)? as u64;
                counts.skipped = self.skip;
                counts.counted = count
                    .saturating_sub(self.skip)
                    .min(self.limit.unwrap_or(u64::MAX));
                stats.works = 1;
                None
            };
            stats.ms = executed.elapsed().as_millis() as u64;
            if query.near().is_some() {
                reply.measured_plan(render(
                    input.as_ref().map(|s| s.render(None)),
                    None,
                    &counts,
                ));
            }
            reply.execution(
                &stats,
                0,
                render(
                    input.as_ref().map(|s| s.render(Some(&stats))),
                    Some(&stats),
                    &counts,
                ),
                failure,
            );
        }
        Ok(reply.finish())
    }

    fn accept(&self, counts: &mut Counts) -> bool {
        if counts.skipped < self.skip {
            counts.skipped += 1;
        } else {
            counts.counted += 1;
        }
        self.limit != Some(counts.counted)
    }

    fn input(
        &self,
        tx: &mut DocumentTransaction<'_>,
        (db, name): (&str, &str),
        policy: &crate::plan_cache::filters::Policy,
        hint: &Hint,
        query: &mut Query,
        parsed: &Document,
    ) -> Result<Plan> {
        if query.text().is_some() || query.near().is_some() {
            let top = self.limit.and_then(|limit| limit.checked_add(self.skip));
            let search = crate::aggregate::SearchConsumer::Count { top };
            let source = search.prepare(tx, (db, name), query, policy, hint, self.api_strict)?;
            return Ok(Plan::Scan(Box::new(source)));
        }
        let mut indexes = self.indexes(tx, (db, name), policy, hint)?;
        if !hint.secondary() {
            hint.validate_collection(true)?;
        }
        if query.trivially_false() {
            return Ok(Plan::Scan(Box::new(Source::eof())));
        }
        if indexes.len() > 1 {
            let trial = crate::secondary_trial::Executor::read_choices(
                query,
                &indexes,
                &(0..indexes.len()).collect::<Vec<_>>(),
                output(),
            )?;
            return Ok(Plan::Trials(Box::new(trial), indexes));
        }
        if let Some(index) = indexes.pop() {
            query.prepare_secondary_expression_constants(&index)?;
            if let Some(plans) = query.count_secondary_trials(&index)? {
                let plans = plans
                    .into_iter()
                    .map(|(p, prefix, filter)| (p, prefix, false, filter))
                    .collect();
                let executor = crate::secondary_trial::Executor::with_output(
                    plans,
                    index.dedup(),
                    output(),
                    Vec::new(),
                );
                return Ok(Plan::Trials(Box::new(executor), vec![index]));
            }
            return Ok(Plan::Scan(Box::new(Source::secondary(query, index, true)?)));
        }
        let scan = Self::unindexed(tx, (db, name), policy, hint, query, parsed)?;
        Ok(Plan::Scan(Box::new(scan)))
    }

    fn unindexed(
        tx: &mut DocumentTransaction<'_>,
        (db, name): (&str, &str),
        policy: &crate::plan_cache::filters::Policy,
        hint: &Hint,
        query: &mut Query,
        parsed: &Document,
    ) -> Result<Source> {
        let reverse = hint.natural_direction()?;
        if tx.record_layout(db, name)?.1 {
            if query.needs_record_comparison() {
                query.bind_record_comparisons()?;
            }
            return Source::documents(query, parsed, reverse.unwrap_or(false), true);
        }
        if reverse.is_none() && policy.identifier() {
            if !hint.explicit() && query.literal_id {
                if let Some(id) = query.fast_point_id() {
                    return Ok(Source::point(id));
                }
            }
            let bounds = query.identifier_bounds()?;
            if hint.index() || bounds.is_some() {
                return Source::identifier(query, bounds.unwrap_or_else(Bounds::all), true);
            }
        }
        Source::documents(query, parsed, reverse.unwrap_or(false), false)
    }
}
