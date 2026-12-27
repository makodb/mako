//! Run the same predicate, update and projection as a write without
//! requesting write access. A private clock isolates replacement timestamps
//! and $currentDate. No document, index, cursor or catalog mutation is needed.
use super::*;
#[path = "find_modify_explain_sorted.rs"]
mod sorted;
use crate::{
    explain::{
        read::{number, stage, Source, Stats},
        Request as Explain, Response, Verbosity,
    },
    index_bounds::Bounds,
    index_catalog::Target,
    storage::DocumentTransaction,
    update_value::Clock,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Mode {
    One,
    Many,
    Modify,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Order {
    Unsorted,
    Limit,
    Blocking,
    SortAll,
}

impl Order {
    fn render(
        self,
        op: &Prepared<'_>,
        input: Document,
        stats: Option<&Stats>,
        effects: &Effects,
    ) -> Document {
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let rows = if effects.loading {
            0
        } else if self == Self::SortAll {
            s.matched
        } else {
            s.matched.min(1)
        };
        let mut parent = match self {
            Self::Unsorted => return input,
            Self::Limit => {
                let mut limit = stage(
                    "LIMIT",
                    &Document::new(),
                    stats,
                    s.works,
                    rows,
                    rows > 0 || !s.stopped,
                );
                limit.insert("limitAmount", 1);
                limit
            }
            Self::Blocking | Self::SortAll => {
                let mut node = stage(
                    "SORT",
                    &Document::new(),
                    stats,
                    s.matched + 1,
                    rows,
                    (self == Self::SortAll || rows == 0) && !effects.loading,
                );
                let sort = op.sort.as_ref().expect("blocking write sort");
                node.extend(doc!{"sortPattern":sort.explain_pattern(),"memLimit":number(crate::sort::MEMORY_LIMIT as u64)});
                if self == Self::Blocking {
                    node.insert("limitAmount", 1);
                }
                node.insert("type", "default");
                if stats.is_some() {
                    node.extend(doc! {"totalDataSizeSorted":number(effects.bytes),
                    "usedDisk":effects.spills>0,"spills":number(effects.spills as u64),
                    "spilledDataStorageSize":effects.spilled_bytes});
                }
                node
            }
        };
        parent.insert("inputStage", input);
        parent
    }
}

enum Plan {
    Missing,
    Express { id: Bson, clustered: bool },
    Read(Box<Source>, Order),
}

#[derive(Default, Clone)]
struct Effects {
    pending: bool,
    loading: bool,
    matched: u64,
    changed: u64,
    inserted: bool,
    returned: u64,
    failed: bool,
    bytes: u64,
    spills: i64,
    spilled_bytes: i64,
}

impl Request<'_> {
    pub(crate) fn explain(
        self,
        tx: &mut DocumentTransaction<'_>,
        context: crate::expression::Context,
        constants: Option<&Document>,
        mode: Mode,
        explain: &Explain,
    ) -> Result<Document> {
        let start = Instant::now();
        let ns = (self.database, self.collection);
        if mode == Mode::Modify && !tx.database_exists(ns.0)? {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("database {} does not exist", ns.0),
            ));
        }
        let _default = tx.namespace_ordering(ns.0, ns.1)?.enter();
        if mode == Mode::Modify {
            if let Some(Bson::Array(stages)) = self.update {
                crate::update_pipeline::Pipeline::validate_envelope(stages)?;
            }
        }
        let clock = Clock::default();
        let mut op = self.prepare_in_context(&clock, context, constants, mode == Mode::Many)?;
        let _ordering = op.ordering.enter();
        let exists = tx
            .resolve_collection_name(ns.0, &Target::Name(ns.1.into()))?
            .is_some();
        if mode == Mode::Modify {
            op.prepare_projection()?;
            if op.sort.is_none() && op.request.fields.is_some_and(|d| !d.is_empty()) {
                op.sort = op.request.sort.map(Sort::parse_find).transpose()?.flatten();
            }
        }
        let (mut plan, parsed, filtered) = if exists {
            if mode != Mode::Many && op.query.near().is_none() && op.query.text().is_none() {
                if let Some(reply) = op.explain_competition(tx, mode, &clock, explain, start)? {
                    return Ok(reply);
                }
            }
            op.explain_plan(tx, mode)
                .map_err(|e| op.plan_error(tx, e))?
        } else {
            if op.query.text().is_some() {
                tx.text_entry(ns.0, ns.1)?;
            }
            (Plan::Missing, None, false)
        };
        let mut effects = Effects::default();
        let winning = plan.render(&op, mode, None, &effects);
        let mut reply = Response::plan(explain, ns, parsed, filtered, start, winning);
        if explain.verbosity != Verbosity::QueryPlanner {
            let start = Instant::now();
            let mut stats = Stats::default();
            let failure = plan
                .execute(tx, &op, mode, &clock, &mut stats, &mut effects)
                .err();
            effects.failed = failure.is_some();
            stats.ms = start.elapsed().as_millis() as u64;
            if op.query.near().is_some() {
                reply.measured_plan(plan.render(&op, mode, None, &effects));
            }
            reply.execution(
                &stats,
                effects.returned,
                plan.render(&op, mode, Some(&stats), &effects),
                failure,
            );
        }
        Ok(op.finish_explain(reply, mode, explain))
    }

    fn explain_command(&self, command: &Document) -> Document {
        let mut out =
            doc! {"findAndModify":self.collection, "query":self.query.cloned().unwrap_or_default()};
        for field in [
            "fields",
            "sort",
            "hint",
            "collation",
            "arrayFilters",
            "remove",
            "update",
            "upsert",
            "new",
            "bypassDocumentValidation",
            "writeConcern",
            "let",
        ] {
            if let Some(value) = command.get(field) {
                match (field, value) {
                    ("hint", Bson::String(name)) => {
                        out.insert("hint", doc! {"$hint":name});
                    }
                    ("remove", _) if !self.remove => (),
                    ("upsert", _) => {
                        out.insert(field, self.upsert);
                    }
                    ("new", _) => {
                        out.insert(field, self.new);
                    }
                    ("remove", _) => {
                        out.insert(field, true);
                    }
                    ("bypassDocumentValidation", _) => {
                        out.insert(field, self.bypass_validation);
                    }
                    (_, Bson::Null | Bson::Undefined) => (),
                    _ => {
                        out.insert(field, value);
                    }
                }
            }
        }
        out
    }
}

impl Prepared<'_> {
    fn finish_explain(&self, reply: Response<'_>, mode: Mode, explain: &Explain) -> Document {
        if mode == Mode::Modify {
            reply.finish_as(&self.request.explain_command(&explain.command))
        } else {
            reply.finish()
        }
    }

    fn explain_plan(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        mode: Mode,
    ) -> Result<(Plan, Option<Document>, bool)> {
        let req = &self.request;
        let (db, name) = (req.database, req.collection);
        let query = &mut self.query;
        let clustered = tx.record_layout(db, name)?.1;
        let policy = tx.index_filter(db, name, query, self.sort.as_ref(), Vec::new, &req.hint)?;
        let hint = policy.hint(&req.hint);
        let fields = req.fields.is_some_and(|f| !f.is_empty());
        let position = self.update.as_ref().is_some_and(Update::needs_position);
        let literal = query.literal_id && !hint.explicit() && policy.identifier();
        let point = query.fast_point_id().filter(|_| literal);
        if let Some(id) = point {
            if !fields && !position && !req.upsert {
                return Ok((
                    Plan::Express {
                        id: id.clone(),
                        clustered,
                    },
                    None,
                    false,
                ));
            }
            if !clustered && self.sort.as_ref().and_then(|s| s.natural_reverse).is_none() {
                let src = Source::point(id);
                let parsed = if fields || position {
                    Some(query.explain_secondary_parsed()?)
                } else {
                    None
                };
                return Ok((
                    Plan::Read(Box::new(src), Order::Unsorted),
                    parsed,
                    policy.active(),
                ));
            }
        }
        let sort = self.sort.as_ref();
        if let Some(sort) = sort {
            sort.validate_collection()?;
        }
        if query.text().is_some() || query.near().is_some() {
            let search = crate::aggregate::SearchConsumer::Write {
                single: mode != Mode::Many,
                sort,
            };
            let input = search.prepare(tx, (db, name), query, &policy, hint, req.strict)?;
            let parsed = query.explain_secondary_parsed()?;
            return Ok((
                Plan::Read(Box::new(input), Order::Unsorted),
                Some(parsed),
                policy.active(),
            ));
        }
        let parsed = if query.trivially_false() {
            doc! {"$alwaysFalse":1}
        } else {
            query.explain_secondary_parsed()?
        };
        let natural_sort = sort.and_then(|s| s.natural_reverse);
        let natural_hint = hint.natural_direction()?;
        if natural_sort.is_some() && hint.index() {
            return Err(Error::bad_value(
                "index hint not allowed with $natural sort order",
            ));
        }
        if natural_sort.zip(natural_hint).is_some_and(|(x, y)| x != y) {
            return Err(Error::bad_value(
                "$natural hint must be in the same direction as $natural sort order",
            ));
        }
        let natural = natural_sort.or(natural_hint);
        let id_order = sort
            .filter(|s| s.sorts_identifier() && crate::collation::matches_identifier())
            .map(|s| !s.fields[0].1);
        let index = if hint.secondary() {
            let Hint::Index(value) = hint else {
                unreachable!()
            };
            tx.resolve_query_hint(db, name, value, req.strict, query)?
        } else if !hint.explicit() && natural.is_none() {
            if let Some(sort) = sort {
                tx.automatic_sort_index(db, name, query, sort, req.strict, &policy)?
            } else {
                tx.automatic_read_index(db, name, query, req.strict, &policy)?
            }
        } else {
            hint.validate_collection(true)?;
            None
        };
        let mut ordered = natural_sort.is_some();
        let mut source = if query.trivially_false() {
            Source::eof()
        } else if let Some(index) = index {
            query.prepare_secondary_expression_constants(&index)?;
            Source::secondary(query, index, false)?
        } else if clustered {
            if query.needs_record_comparison() {
                query.bind_record_comparisons()?;
            }
            let reverse = natural.or(id_order).unwrap_or(false);
            ordered |= id_order == Some(reverse);
            Source::documents(query, &parsed, reverse, true)?
        } else {
            let bounds = query.identifier_bounds()?;
            if natural.is_none()
                && policy.identifier()
                && (hint.index() || bounds.is_some() || id_order.is_some())
            {
                Source::identifier(query, bounds.unwrap_or_else(Bounds::all), false)?
            } else {
                Source::documents(query, &parsed, natural.unwrap_or(false), false)?
            }
        };
        let order = match sort {
            None => Order::Unsorted,
            Some(pattern) if ordered || source.order_index(query, pattern)? => {
                if mode == Mode::Many {
                    Order::Unsorted
                } else {
                    Order::Limit
                }
            }
            Some(_) if mode == Mode::Many => Order::SortAll,
            _ => Order::Blocking,
        };
        Ok((
            Plan::Read(Box::new(source), order),
            Some(parsed),
            policy.active(),
        ))
    }
}

impl Effects {
    fn project(&mut self, op: &Prepared<'_>, image: Document) -> Result<()> {
        if let Some(fields) = &op.projection {
            fields.apply(image, &op.query)?;
            self.returned = 1;
        }
        Ok(())
    }

    fn matched(
        &mut self,
        op: &Prepared<'_>,
        doc: Document,
        express: bool,
        clock: &Clock,
    ) -> Result<()> {
        op.check_deadline()?;
        let image = if let Some(update) = &op.update {
            let result = update.apply(&doc, &op.query, false, op.request.upsert, clock)?;
            // The general UPDATE explain stage counts every successful
            // simulation. EXPRESS_UPDATE distinguishes an unchanged image.
            self.changed += u64::from(!express || result.modified);
            if op.request.new {
                result.document
            } else {
                doc
            }
        } else {
            doc
        };
        self.matched += 1;
        self.project(op, image)
    }

    fn upsert(&mut self, op: &Prepared<'_>, clock: &Clock) -> Result<()> {
        if self.matched == 0 && op.request.upsert {
            let update = op.update.as_ref().expect("upsert update");
            let seed = update.seed(&op.query)?;
            let result = update.apply(&seed, &op.query, true, true, clock)?;
            self.inserted = true;
            if op.request.new {
                self.project(op, result.document)?;
            }
        }
        Ok(())
    }
}

impl Plan {
    fn execute(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        op: &Prepared<'_>,
        mode: Mode,
        clock: &Clock,
        stats: &mut Stats,
        effects: &mut Effects,
    ) -> Result<()> {
        let ns = (op.request.database, op.request.collection);
        match self {
            Self::Missing => {
                stats.works = 1;
                return Ok(());
            }
            Self::Express { id, clustered } => {
                if let Some(row) = tx.get(ns.0, ns.1, id)? {
                    stats.docs = 1;
                    stats.keys = u64::from(!*clustered);
                    effects.matched(op, row, true, clock)?;
                }
            }
            Self::Read(source, Order::Blocking | Order::SortAll) => {
                let sort = op.sort.clone().expect("blocking write sort");
                let mut sorter =
                    crate::sort::Sorter::new(sort, false, (mode != Mode::Many).then_some(1));
                let projection = Projection::parse(&Document::new())?;
                let trace = crate::explain::Execution::new();
                source.visit(tx, ns, &op.query, stats, |row| {
                    let doc = row.expect("write plans fetch documents");
                    effects.bytes += crate::codec::encode(&doc)?.len() as u64;
                    sorter.push(doc, &projection)?;
                    Ok(true)
                })?;
                let mut rows = sorter.finish()?;
                effects.spills = trace.counters().sort_spills;
                effects.spilled_bytes = trace.counters().sort_spilled_bytes;
                while let Some(row) = rows.next()? {
                    effects.matched(op, row, false, clock)?;
                }
            }
            Self::Read(source, _) => {
                let mut failure = None;
                source.visit(tx, ns, &op.query, stats, |row| {
                    failure = effects
                        .matched(op, row.expect("write plans fetch documents"), false, clock)
                        .err();
                    Ok(failure.is_none() && mode == Mode::Many)
                })?;
                if let Some(error) = failure {
                    return Err(error);
                }
            }
        }
        effects.upsert(op, clock)
    }

    fn render(
        &self,
        op: &Prepared<'_>,
        mode: Mode,
        stats: Option<&Stats>,
        effects: &Effects,
    ) -> Document {
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let mut root = doc! {"isCached":false};
        let remove = op.request.remove;
        match self {
            Self::Missing => root.extend(Source::eof().render(stats)),
            Self::Express { clustered, .. } => {
                root.insert(
                    "stage",
                    if remove {
                        "EXPRESS_DELETE"
                    } else {
                        "EXPRESS_UPDATE"
                    },
                );
                if !clustered {
                    root.extend(doc! {"keyPattern":"{ _id: 1 }","indexName":"_id_"});
                }
                if stats.is_some() {
                    root.extend(doc!{"keysExamined":number(s.keys),"docsExamined":number(s.docs),
                    "nReturned":number(effects.returned),"nWouldModify":number(effects.changed),"nWouldUpsert":0,
                    "nWouldDelete":number(if remove{effects.matched}else{0})});
                }
            }
            Self::Read(source, order) => {
                let kind = match (remove, mode) {
                    (false, _) => "UPDATE",
                    (true, Mode::Many) => "BATCHED_DELETE",
                    _ => "DELETE",
                };
                let parent = |kind| {
                    stage(
                        kind,
                        &Document::new(),
                        stats,
                        s.works,
                        effects.returned,
                        !effects.failed && !effects.pending,
                    )
                };
                let mut write = parent(kind);
                if stats.is_some() {
                    if effects.failed {
                        write.remove("isEOF");
                        write.insert("failed", true);
                        // A point lookup may already be exhausted. An upsert
                        // remains unfinished until it has a match or an insert.
                        write.insert("isEOF", i32::from(!s.stopped && !op.request.upsert));
                    }
                    if remove {
                        write.insert("nWouldDelete", number(effects.matched));
                    } else {
                        write.extend(doc!{"nMatched":number(effects.matched),
                        "nWouldModify":number(effects.changed),"nWouldUpsert":i32::from(effects.inserted)});
                    }
                }
                write.insert(
                    "inputStage",
                    order.render(op, source.render(stats), stats, effects),
                );
                if let Some(fields) = op.request.fields.filter(|p| !p.is_empty()) {
                    root.extend(parent("PROJECTION_DEFAULT"));
                    root.insert("transformBy", fields);
                    root.insert("inputStage", write);
                } else {
                    root.extend(write);
                }
            }
        }
        root
    }
}
