//! A covered distinct plan advances by key prefix. A fallback plan reports
//! its stream of matching documents before the distinct set is assembled.
use super::{scan::Selection, seek, *};
use crate::{
    explain::{
        read::{index_fields, number, stage, Source, Stats},
        Request as Explain, Response, Verbosity,
    },
    index_bounds::Bounds,
    secondary_bounds,
    secondary_scan::Index,
    storage::DocumentTransaction,
};
use bson::{doc, FieldPath};

enum Prepared {
    Simple(Box<Plan>),
    Trials(Box<crate::secondary_trial::Executor>, Vec<Index>),
}

fn simple(plan: Plan) -> Prepared {
    Prepared::Simple(Box::new(plan))
}

enum Plan {
    Read(Source),
    Express { id: Bson, clustered: bool },
    Distinct(Box<Distinct>),
}

struct Distinct {
    transform: Document,
    fields: Document,
    scan: Keys,
    fetch: bool,
}

enum Keys {
    Identifier(Bounds),
    Secondary {
        index: Box<Index>,
        plan: secondary_bounds::Plan,
        field: usize,
    },
}

impl Request<'_> {
    pub(crate) fn explain(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        exists: bool,
        request: &Explain,
    ) -> Result<Document> {
        let _locale = self.ordering.enter();
        let start = Instant::now();
        let (db, name) = ns;
        let policy = tx.index_filter(db, name, &self.query, None, Vec::new, &self.hint)?;
        let mut query = self.query.clone();
        let parsed = if query.trivially_false() {
            doc! {"$alwaysFalse":1}
        } else {
            query.explain_secondary_parsed()?
        };
        let plan = if !exists || query.trivially_false() {
            simple(Plan::Read(Source::eof()))
        } else {
            self.prepare(tx, ns, &policy, &mut query, &parsed)
                .map_err(|e| self.plan_error(tx, e, db, name))?
        };
        let plan = match plan {
            Prepared::Simple(plan) => plan,
            Prepared::Trials(mut executor, indexes) => {
                let trials = executor.explain_candidates(tx, ns, &indexes, &query)?;
                let winner = &trials[0];
                let mut reply = Response::plan(
                    request,
                    ns,
                    Some(parsed),
                    policy.active(),
                    start,
                    winner.root(None),
                );
                let rejected = trials.iter().skip(1).map(|t| t.root(None)).collect();
                if request.verbosity != Verbosity::QueryPlanner {
                    let started = Instant::now();
                    let mut consumed = 0;
                    let failure = loop {
                        match executor.next_across(tx, &indexes) {
                            Ok(Some(_)) => consumed += 1,
                            Ok(None) => break None,
                            Err(error) => break Some(error),
                        }
                    };
                    let mut stats = executor.winner_stats(consumed);
                    stats.ms = started.elapsed().as_millis() as u64;
                    reply.execution(&stats, consumed, winner.root(Some(&stats)), failure);
                }
                let mut attempts = Vec::new();
                if request.verbosity == Verbosity::AllPlansExecution {
                    for trial in trials {
                        let s = &trial.stats;
                        attempts.push(doc!{"nReturned":number(s.matched),
                            "executionTimeMillisEstimate":number(s.ms),"totalKeysExamined":number(s.keys),
                            "totalDocsExamined":number(s.docs),"score":trial.score,"executionStages":trial.root(Some(s))});
                    }
                }
                reply.alternatives(rejected, attempts);
                return Ok(reply.finish());
            }
        };
        let mut reply = Response::plan(
            request,
            ns,
            Some(parsed),
            policy.active(),
            start,
            plan.render(None),
        );
        if request.verbosity != Verbosity::QueryPlanner {
            let start = Instant::now();
            let mut stats = Stats::default();
            let failure = plan.execute(tx, ns, &query, &mut stats).err();
            stats.ms = start.elapsed().as_millis() as u64;
            reply.execution(&stats, stats.matched, plan.render(Some(&stats)), failure);
        }
        Ok(reply.finish())
    }

    fn prepare(
        &self,
        tx: &mut DocumentTransaction<'_>,
        (db, name): (&str, &str),
        policy: &crate::plan_cache::filters::Policy,
        query: &mut Query,
        parsed: &Document,
    ) -> Result<Prepared> {
        if self.requires_text_index() || query.near().is_some() {
            return Err(Error::unsupported("specialized distinct explain plan"));
        }
        let hint = policy.hint(&self.hint);
        let index = match self.select(tx, db, name, policy, hint)? {
            Selection::Competing(indexes, positions) => {
                let trial = crate::secondary_trial::Executor::read_choices(
                    query,
                    &indexes,
                    &positions,
                    crate::plan_trial::Output::raw(false),
                )?;
                return Ok(Prepared::Trials(Box::new(trial), indexes));
            }
            Selection::Single(index) => index,
            Selection::Remaining(_) => None,
        };
        let mut transform = doc! {"_id":i32::from(self.key==b"_id")};
        if self.key != b"_id" {
            transform.insert(self.path.join_names("."), 1);
        }
        let fetch = self.empty_query && !crate::collation::simple();
        if let Some(index) = index {
            query.prepare_secondary_expression_constants(&index)?;
            let plan = secondary_bounds::Plan::new(&index, query)?;
            if let Some(field) = self.distinct_field(query, &index, &plan)? {
                let bounds = query.explain_secondary_bounds(&plan, false)?;
                let fields = index_fields(&index.spec, Some(&index), false, bounds)?;
                return Ok(simple(Plan::Distinct(Box::new(Distinct {
                    transform,
                    fields,
                    fetch,
                    scan: Keys::Secondary { index, plan, field },
                }))));
            }
            if let Some(plans) = query.secondary_trial_plans(&index)? {
                let plans = plans
                    .into_iter()
                    .map(|(p, prefix, filter)| (p, prefix, false, filter))
                    .collect();
                let trial = crate::secondary_trial::Executor::with_output(
                    plans,
                    index.dedup(),
                    crate::plan_trial::Output::raw(false),
                    Vec::new(),
                );
                return Ok(Prepared::Trials(Box::new(trial), vec![*index]));
            }
            return Ok(simple(Plan::Read(Source::secondary(query, *index, false)?)));
        }
        hint.validate_collection(true)?;
        let natural = hint.natural_direction()?;
        let clustered = tx.record_layout(db, name)?.1;
        let identifier = self.key == b"_id" && (self.empty_query || query.count_identifier_exact());
        if !hint.explicit()
            && if clustered {
                query.literal_id
            } else {
                !identifier
            }
        {
            let point = if crate::collation::matches_identifier() {
                query.canonical_point_id()
            } else if !clustered {
                query.express_point_id()
            } else {
                None
            };
            if let Some(id) = point {
                return Ok(simple(Plan::Express {
                    id: id.clone(),
                    clustered,
                }));
            }
        }
        if !clustered && natural.is_none() && policy.identifier() {
            let bounds = query.identifier_bounds()?;
            if identifier
                && (hint.index()
                    || bounds.is_some()
                    || self.empty_query && crate::collation::matches_identifier())
            {
                let intervals = query
                    .explain_identifier_plan(bounds.as_ref(), false)?
                    .get_document("inputStage")
                    .unwrap()
                    .get_document("indexBounds")
                    .unwrap()
                    .clone();
                let fields =
                    index_fields(&crate::collation::identifier_spec(), None, false, intervals)?;
                return Ok(simple(Plan::Distinct(Box::new(Distinct {
                    transform,
                    fields,
                    fetch,
                    scan: Keys::Identifier(bounds.unwrap_or_else(Bounds::all)),
                }))));
            }
            if hint.index() || bounds.is_some() {
                return Ok(simple(Plan::Read(Source::identifier(
                    query,
                    bounds.unwrap_or_else(Bounds::all),
                    false,
                )?)));
            }
        }
        if clustered && query.needs_record_comparison() {
            query.bind_record_comparisons()?;
        }
        Ok(simple(Plan::Read(Source::documents(
            query,
            parsed,
            natural.unwrap_or(false),
            clustered,
        )?)))
    }
}

impl Plan {
    fn render(&self, stats: Option<&Stats>) -> Document {
        let mut root = doc! {"isCached":false};
        match self {
            Self::Read(source) => root.extend(source.render(stats)),
            Self::Express { clustered, .. } => {
                if *clustered {
                    root.insert("stage", "EXPRESS_CLUSTERED_IXSCAN");
                } else {
                    root.extend(doc!{"stage":"EXPRESS_IXSCAN","keyPattern":"{ _id: 1 }","indexName":"_id_"});
                }
                if let Some(s) = stats {
                    root.extend(doc!{"keysExamined":number(s.keys),"docsExamined":number(s.docs),"nReturned":number(s.matched)});
                }
            }
            Self::Distinct(plan) => {
                let empty = Stats::default();
                let s = stats.unwrap_or(&empty);
                let node = |kind| stage(kind, &Document::new(), stats, s.works, s.matched, true);
                let mut child = node("DISTINCT_SCAN");
                child.extend(plan.fields.clone());
                if stats.is_some() {
                    child.insert("keysExamined", number(s.keys));
                }
                if plan.fetch {
                    let mut fetch = node("FETCH");
                    if stats.is_some() {
                        fetch.extend(doc! {"docsExamined":number(s.docs),"alreadyHasObj":0});
                    }
                    fetch.insert("inputStage", child);
                    child = fetch;
                }
                root.extend(node(if plan.fetch {
                    "PROJECTION_SIMPLE"
                } else {
                    "PROJECTION_COVERED"
                }));
                root.insert("transformBy", &plan.transform);
                root.insert("inputStage", child);
            }
        }
        root
    }

    fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: &Query,
        stats: &mut Stats,
    ) -> Result<()> {
        match self {
            Self::Read(source) => source.visit(tx, ns, query, stats, |_| Ok(true)),
            Self::Express { id, clustered } => {
                if tx.get(ns.0, ns.1, id)?.is_some() {
                    stats.keys = u64::from(!clustered);
                    stats.docs = 1;
                    stats.matched = 1;
                }
                Ok(())
            }
            Self::Distinct(distinct) => match &distinct.scan {
                Keys::Identifier(bounds) => {
                    seek::identifiers(tx, ns, bounds, stats, distinct.fetch)
                }
                Keys::Secondary { index, plan, field } => {
                    let mut cursor = seek::Secondary::new(plan, *field);
                    while let Some((key, record)) = cursor.next(tx, index)? {
                        if distinct.fetch {
                            tx.fetch_secondary_reference(index, &key, &record)?;
                            stats.docs += 1;
                        }
                        stats.matched += 1;
                    }
                    stats.keys = cursor.keys;
                    stats.works = cursor.keys + 1;
                    Ok(())
                }
            },
        }
    }
}
