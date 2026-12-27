//! Explain the same optimized source prefix that feeds the aggregation
//! pipeline. Both forms of the command run against a read transaction.
use super::{secondary::Choice, sorting::Sorting, *};
use crate::{
    explain::{
        read::{number, stage, Source, Stats},
        Execution, Request, Response, Verbosity,
    },
    index_bounds::Bounds,
    projection::Projection,
};
use bson::doc;
use std::time::Instant;

#[path = "aggregate_explain_clustered_or.rs"]
mod clustered_or;
#[path = "aggregate_explain_native.rs"]
mod native;
#[path = "aggregate_explain_search.rs"]
mod search_find;
#[path = "aggregate_explain_stages.rs"]
mod stages;
#[path = "aggregate_explain_text.rs"]
mod text;
#[path = "aggregate_explain_text_or.rs"]
mod text_or;
pub(crate) use search_find::{SearchConsumer, SearchFind, SearchRead};
#[path = "aggregate_explain_trial.rs"]
mod trial;

enum Access {
    Empty,
    Express { clustered: bool },
    Scan,
    Subplan(Option<clustered_or::Union>),
    Text(Box<crate::secondary_scan::TextInput>),
    TextOr(Box<text_or::Union>),
    Geo(Box<crate::geo::near::Proximity>),
}

struct Project {
    projection: Projection,
    spec: Document,
    kind: &'static str,
    before_sort: bool,
}

/// A computed projection can use just the identifier, for example when
/// adding a constant to the implicit _id field. Its stage is still DEFAULT.
fn projection_kind(
    projection: &mut Projection,
    source: &mut Source,
    query: &Query,
    ordered: bool,
    materialize: bool,
) -> Result<&'static str> {
    let simple = projection.explain_simple();
    if ordered && projection.inclusion() {
        if simple {
            let spec = projection.explain_pipeline()?;
            if source.cover(&spec, materialize, query) {
                return Ok("PROJECTION_COVERED");
            }
        } else if query.express_point_id().is_some() {
            let mut deps = crate::expression::Dependencies::default();
            projection.dependencies(&mut deps);
            if !deps.whole
                && !deps.index_key
                && !deps.sort_key
                && !deps.record_id
                && deps.paths.len() == 1
                && deps.paths.iter().all(|path| path.as_slice() == ["_id"])
            {
                source.cover(&doc! {"_id":true}, true, query);
            }
        }
    }
    Ok(if simple {
        "PROJECTION_SIMPLE"
    } else {
        "PROJECTION_DEFAULT"
    })
}

struct Plan {
    access: Access,
    source: Source,
    query: Query,
    projection: Option<Project>,
    skip: u64,
    skip_keys: u64,
    limit: Option<u64>,
    sort: Option<Box<Sorting>>,
    sort_from_keys: bool,
}

#[derive(Default)]
struct Metrics {
    read: Stats,
    trial_eof: Option<bool>,
    failed: bool,
    sorted: u64,
    bytes: u64,
    spills: i64,
    spilled_bytes: i64,
    returned: u64,
    text_rows: u64,
}

impl Pipeline {
    pub fn explain(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        hint: &Hint,
        request: &Request,
        terminal: Option<Document>,
    ) -> Result<Document> {
        let started = Instant::now();
        let (db, name) = ns;
        let exists = tx.collection_scan_identity(db, name)?.is_some();
        if self.source_prefix.as_ref().is_some_and(|p| p.native_nested) {
            // The join pulls one input at a time. Its parent buffers
            // complete output batches for the remaining pipeline stages.
            let mut prefix = *self.source_prefix.take().unwrap();
            prefix.stages.append(&mut self.stages);
            prefix.native_nested = false;
            prefix.native_query = false;
            prefix.source_batch_count = self.source_batch_count;
            prefix.source_batch = self.source_batch;
            prefix.source_materialized = self.source_materialized;
            self = prefix;
        }
        if matches!(self.search, Some(search::Search::Text { .. })) {
            let plan = self.text_plan(tx, ns, hint, request)?;
            let parsed = plan.query.explain_secondary_parsed()?;
            return self.explain_plan(tx, ns, request, terminal, plan, (parsed, false, started));
        }
        if let Some(search::Search::Proximity(mut source)) = self.search.take() {
            source
                .resolve(tx, db, name, hint, self.api_strict)
                .map_err(Error::before_execution)?;
            let (index, query, allow_disk) = source.explain_input();
            let parsed = query.explain_secondary_parsed()?;
            let geo =
                crate::geo::near::Proximity::new(index, &query, Some(source), allow_disk, None)?;
            let plan = Plan {
                access: Access::Geo(Box::new(geo)),
                source: Source::eof(),
                query,
                projection: None,
                skip: 0,
                skip_keys: 0,
                limit: None,
                sort: None,
                sort_from_keys: false,
            };
            let reply =
                Response::plan(request, ns, Some(parsed), false, started, plan.render(None));
            return self.explain_stages(tx, ns, request, plan, reply, terminal);
        }
        if self.source_prefix.is_some() {
            return Err(Error::unsupported(
                "explain for this aggregation source is not implemented",
            ));
        }
        // The clustered executor can replace a predicate with its physical
        // record limits. Keep the logical filter for the planner response.
        let mut query = match self.stages.first() {
            Some(Stage::Match(q)) if self.source_end != 0 => q.clone(),
            _ => Query::parse(&Document::new())?,
        };
        query.normalize_explain_point();
        self.prepare_explain_projection()?;
        let mut choice = self
            .choose_scan(tx, db, name, hint, exists)
            .map_err(|error| {
                error.with_plan_context(|attempted| {
                    self.hint_diagnostic(Some(tx), attempted, db, name)
                })
            })?;
        self.extend_native_prefix(tx, db)?;
        let filtered = choice.filtered;
        let clustered = tx.record_layout(db, name)?.1;
        if exists {
            if let Some(scan) = self.distinct_scan(tx, ns, &query, &choice, hint)? {
                let scan = self.describe_distinct_scan(scan, &query)?;
                return self.explain_distinct_group(tx, ns, request, scan, query, terminal);
            }
        }
        if exists && !choice.explicit && !choice.filtered {
            if let Some(runs) = self.explain_candidates(tx, ns, &query, clustered, &mut choice)? {
                return self.explain_trial(tx, ns, query, runs, request, terminal);
            }
        }
        let parsed = query.explain_secondary_parsed()?;
        let plan = self.explain_prefix(query, choice, exists, clustered, None)?;
        self.explain_plan(tx, ns, request, terminal, plan, (parsed, filtered, started))
    }

    fn explain_plan(
        self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        terminal: Option<Document>,
        mut plan: Plan,
        (parsed, filtered, started): (Document, bool, Instant),
    ) -> Result<Document> {
        let residual = request.nested || self.source_end < self.stages.len() || terminal.is_some();
        if self.native_stage_count != 0 && !matches!(plan.access, Access::Express { .. }) {
            return self.explain_native(
                tx,
                ns,
                request,
                (plan, None),
                (parsed, filtered),
                terminal,
            );
        }
        let mut reply = Response::plan(
            request,
            ns,
            Some(parsed),
            filtered,
            started,
            plan.render(None),
        );
        if residual {
            return self.explain_stages(tx, ns, request, plan, reply, terminal);
        }
        reply.optimized_pipeline();
        plan.finish(tx, ns, request, reply)
    }

    fn explain_distinct_group(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        mut plan: crate::distinct::seek::Distinct,
        query: Query,
        terminal: Option<Document>,
    ) -> Result<Document> {
        let start = Instant::now();
        let mut root = doc! {"isCached":false};
        root.extend(plan.render(None));
        let mut reply = Response::plan(
            request,
            ns,
            Some(query.explain_secondary_parsed()?),
            false,
            start,
            root,
        );
        let Stage::Group(mut group) = self.stages.remove(self.source_end) else {
            unreachable!()
        };
        self.finish = self.finish.saturating_sub(1);
        group.set_classic(true);
        let description = group.distinct_description()?;
        let mut tail = self.prepare_explain_stages(request, terminal)?;
        plan.scan.access(tx, ns)?;
        if request.verbosity != Verbosity::QueryPlanner {
            let mut stats = Stats::default();
            if self.source_done {
                stats.stopped = true;
            } else {
                let mut bytes = 0;
                plan.run(
                    tx,
                    ns,
                    &mut stats,
                    Some(&mut |tx, document| {
                        let value = group.distinct_row(Value::from_document(document)?)?;
                        self.cursor_row(&mut bytes, Some(value), Some((tx, ns.0)))
                    }),
                )?;
                self.flush_cursor(Some((tx, ns.0)))?;
            }
            self.feed_explain(None, Some((tx, ns.0)))?;
            stats.ms = start.elapsed().as_millis() as u64;
            let mut root = doc! {"isCached":false};
            root.extend(plan.render(Some(&stats)));
            reply.execution(&stats, stats.matched, root, None);
        }
        self.finish_descriptions(&mut tail, request, Some((tx, ns.0)))?;
        // Distinct is a one-to-one projection of the cursor output. A
        // downstream limit may consume less than the query's first batch.
        tail.insert(0, description);
        let rows = self.explain_rows.take().map(|r| {
            let mut rows = Vec::from(r);
            rows.insert(0, rows[0]);
            rows
        });
        Ok(reply.pipeline(tail, rows.as_deref(), start.elapsed().as_millis() as i64))
    }

    // A sort field needed inside the query executor is not itself a
    // dependency of the stages after the cursor. Remove it before
    // enumerating competing plans, especially for a unique point lookup.
    fn prepare_explain_projection(&mut self) -> Result<()> {
        if self.source_projection.is_some() && self.source_sort.is_some() {
            let mut dependencies = crate::expression::Dependencies::default();
            super::plan::residual_dependencies(
                &mut self.stages[self.source_end..],
                &mut dependencies,
            );
            if !dependencies.whole && !dependencies.paths.is_empty() {
                self.source_projection =
                    Some(Box::new(Projection::from_dependencies(dependencies)?));
            } else if !dependencies.whole
                && !dependencies.sort_key
                && !dependencies.index_key
                && !dependencies.record_id
            {
                // The sort consumes its own keys. A later count or a set
                // of count-only facet branches needs just a stream of rows.
                self.source_projection = None;
                self.source_batch = source::SourceBatch::new(true);
            }
        }
        Ok(())
    }

    fn take_operations(&mut self) -> (Option<Projection>, Option<Box<Sorting>>) {
        let mut projection = self.source_projection.as_deref().cloned();
        let mut sort = None;
        for stage in &mut self.stages[..self.source_end] {
            match stage {
                Stage::Transform(transform) => {
                    if let Transform::Project(p) = transform.as_ref() {
                        projection = Some(p.clone());
                    }
                }
                Stage::Sort(_) => {
                    let Stage::Sort(s) = std::mem::replace(stage, Stage::Skip(0)) else {
                        unreachable!()
                    };
                    sort = Some(s);
                }
                _ => (),
            }
        }
        (projection, sort)
    }

    fn cursor_projection(
        &self,
        projection: Option<Projection>,
        source: &mut Source,
        query: &Query,
        ordered: bool,
        before_sort: Option<&Sorting>,
    ) -> Result<Option<Project>> {
        let projection = if let Some(mut projection) = projection {
            let mut spec = projection.explain_pipeline()?;
            let kind = projection_kind(
                &mut projection,
                source,
                query,
                ordered,
                self.source_end < self.stages.len(),
            )?;
            if self.source_projection.is_some() {
                spec = projection
                    .cache_fields()
                    .into_iter()
                    .map(|name| (name, Bson::Int32(1)))
                    .collect();
                if !spec.contains_key("_id") {
                    spec.insert("_id", 0);
                }
            }
            let before_sort = before_sort
                .and_then(|s| s.index_pattern())
                .is_some_and(|s| projection.can_project_before_sort(&s.fields));
            Some(Project {
                projection,
                spec,
                kind,
                before_sort,
            })
        } else {
            None
        };
        Ok(projection)
    }

    fn explain_prefix(
        &mut self,
        mut query: Query,
        choice: Choice,
        exists: bool,
        clustered: bool,
        trial_source: Option<Source>,
    ) -> Result<Plan> {
        let no_payload = matches!(self.source_batch, source::SourceBatch::Empty { .. });
        let (skip, end) = self.source_cardinality();
        let direction = self.source_sort.and_then(|i| self.identifier_direction(i));
        let count_scan = skip == 0
            && end.is_none()
            && (self.source_sort.is_none() || direction.is_some())
            && no_payload
            && trial_source.is_none();
        let (projection, mut sort) = self.take_operations();
        let empty = !exists || query.trivially_false();
        let point = !choice.explicit
            && !choice.filtered
            && skip == 0
            && ((query.literal_id && crate::collation::matches_identifier())
                || (!clustered && projection.is_none() && sort.is_none()))
            && query.express_point_id().is_some();
        let mut ordered = false;
        let access;
        let mut source = if empty {
            access = Access::Empty;
            Source::eof()
        } else if point && projection.as_ref().is_none_or(Projection::explain_simple) {
            access = Access::Express { clustered };
            ordered = true;
            Source::point(query.express_point_id().unwrap())
        } else if point && !clustered {
            // A computed projection needs its own stage. The ordinary
            // identifier lookup can still supply its single input row.
            access = Access::Scan;
            ordered = true;
            Source::point(query.express_point_id().unwrap())
        } else {
            // Classic planning tries both sides of a root disjunction
            // before falling back to one scan when a branch lacks an index.
            access = if !choice.explicit
                && !choice.filtered
                && choice.index.is_none()
                && trial_source.is_none()
                && self.native_stage_count == 0
                && (clustered || !self.source_order.identifier())
                && query.root_disjunction()
            {
                Access::Subplan(if clustered && self.source_sort.is_none() {
                    clustered_or::Union::plan(&query)?
                } else {
                    None
                })
            } else {
                Access::Scan
            };
            if let Some(source) = trial_source {
                source
            } else if let Some(index) = choice.index {
                query.prepare_secondary_expression_constants(&index)?;
                Source::secondary(&query, index, count_scan)?
            } else if clustered {
                let parsed = query.explain_secondary_parsed()?;
                if query.needs_record_comparison() {
                    query.bind_record_comparisons()?;
                }
                let clustered_direction = if point {
                    sort.as_ref().and_then(|sort| sort.identifier_direction())
                } else {
                    direction
                };
                let reverse = clustered_direction.unwrap_or_else(|| self.source_order.reverse());
                ordered = clustered_direction.is_some()
                    && sort.as_ref().is_some_and(|s| {
                        s.identifier_direction() == Some(reverse)
                            || self.bounded_clustered_direction.is_some()
                                && s.index_pattern().is_some_and(|p| p.sorts_identifier())
                    });
                Source::documents(&query, &parsed, reverse, true)?
            } else if self.source_order.identifier() || direction.is_some() {
                let bounds = self
                    .source_bounds
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(Bounds::all);
                ordered = direction.is_some() && bounds.is_point();
                Source::identifier(&query, bounds, count_scan)?
            } else {
                Source::documents(
                    &query,
                    &query.explain_document()?,
                    self.source_order.reverse(),
                    false,
                )?
            }
        };
        let mut sort_from_keys = false;
        if let Some(pattern) = sort.as_ref().and_then(|s| s.index_pattern()) {
            ordered = ordered || source.count_scan() || source.order_index(&query, pattern)?;
            if !ordered && self.native_stage_count != 0 && !matches!(access, Access::Express { .. })
            {
                ordered = source.merge_order(&query, pattern)?;
                sort_from_keys = !ordered && source.sort_from_keys(pattern);
            }
        }
        if ordered || empty {
            sort = None;
        }
        if no_payload && projection.is_none() && sort.is_none() && !count_scan {
            source.count_index_entries(&query)?;
        }
        let projection = self.cursor_projection(
            projection,
            &mut source,
            &query,
            sort.is_none() || sort_from_keys,
            sort.as_deref().filter(|_| end.is_none()),
        )?;
        let skip_keys = if sort.is_none() && source.can_skip_keys() {
            skip
        } else {
            0
        };
        let limit = if sort.is_some() || (point && !clustered) {
            None
        } else {
            end.map(|n| n - skip)
        };
        Ok(Plan {
            access,
            source,
            query,
            projection,
            skip,
            skip_keys,
            limit,
            sort,
            sort_from_keys,
        })
    }
}

/// Find and aggregation share collection and identifier scans. Find
/// preserves the original projection syntax and the selected scan order.
pub(crate) enum FindPath<'a> {
    Records(crate::hint::ScanOrder, Option<&'a Bounds>),
    Secondary(&'a crate::secondary_scan::Index),
}

pub(crate) struct FindScan<'a> {
    pub query: &'a Query,
    pub projection: &'a Projection,
    pub path: FindPath<'a>,
    pub filtered: bool,
    pub allow_disk: bool,
    pub skip: usize,
    pub limit: Option<usize>,
}

impl FindScan<'_> {
    pub(crate) fn supports(command: &Document, projection: &Projection) -> bool {
        projection.ordinary_projection()
            && command.get_bool("returnKey") != Ok(true)
            && command.get_bool("showRecordId") != Ok(true)
            && !command.contains_key("min")
            && !command.contains_key("max")
            && command
                .get_document("sort")
                .ok()
                .is_none_or(|sort| sort.values().all(|v| v.as_document().is_none()))
    }

    pub fn explain(
        self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
    ) -> Result<Document> {
        let started = Instant::now();
        let mut normalized = self.query.clone();
        normalized.normalize_explain_point();
        let query = &normalized;
        let parsed = query.explain_secondary_parsed()?;
        let fields = request
            .command
            .get_document("projection")
            .ok()
            .filter(|p| !p.is_empty());
        let order = request
            .command
            .get_document("sort")
            .ok()
            .filter(|p| !p.is_empty());
        let natural = order.is_some_and(|s| s.contains_key("$natural"));
        let express = !request.command.contains_key("batchSize");
        let point = query.express_point_id().filter(|_| {
            matches!(self.path, FindPath::Records(..))
                && !natural
                && !self.filtered
                && !request.command.contains_key("hint")
                && self.skip == 0
                && (query.literal_id && crate::collation::matches_identifier()
                    || express && fields.is_none() && order.is_none())
        });
        let fixed_id = matches!(self.path, FindPath::Records(ScanOrder::Identifier(_), Some(bounds)) if bounds.is_point());
        let (access, mut source) = if let Some(value) = point {
            let access = if express && self.projection.explain_simple() {
                Access::Express { clustered: false }
            } else {
                Access::Scan
            };
            (access, Source::point(value))
        } else {
            let source = match self.path {
                FindPath::Records(ScanOrder::Identifier(_), bounds) => {
                    Source::identifier(query, bounds.cloned().unwrap_or_else(Bounds::all), false)?
                }
                FindPath::Records(ScanOrder::Natural(reverse), _) => {
                    Source::documents(query, &parsed, reverse, false)?
                }
                FindPath::Secondary(index) => Source::secondary(query, index.clone(), false)?,
            };
            (Access::Scan, source)
        };
        let mut sort = None;
        if let Some(order) = order.filter(|_| point.is_none() && !natural) {
            let pattern = crate::sort::Sort::parse_find(order)?.expect("nonempty sort");
            pattern.validate_collection()?;
            if !(pattern.sorts_identifier() && fixed_id) && !source.order_index(query, &pattern)? {
                let mut blocking = Sorting::parse(&Bson::Document(order.clone()), self.allow_disk)?;
                blocking.top = self
                    .limit
                    .and_then(|limit| limit.checked_add(self.skip))
                    .map(|n| n as u64);
                sort = Some(Box::new(blocking));
            }
        }
        let projection = if let Some(fields) = fields {
            let mut projection = self.projection.clone();
            // A covered find explain has no consumer for the projected
            // records. Only count the matching index entries.
            let kind = projection_kind(&mut projection, &mut source, query, sort.is_none(), false)?;
            Some(Project {
                projection,
                spec: fields.clone(),
                kind,
                before_sort: self.limit.is_none()
                    && sort
                        .as_ref()
                        .and_then(|s| s.index_pattern())
                        .is_some_and(|s| self.projection.can_project_before_sort(&s.fields)),
            })
        } else {
            None
        };
        let skip = self.skip as u64;
        let skip_keys = if sort.is_none() && source.can_skip_keys() {
            skip
        } else {
            0
        };
        let limit = if sort.is_some() || point.is_some() {
            None
        } else {
            self.limit.map(|n| n as u64)
        };
        let mut plan = Plan {
            access,
            source,
            query: normalized,
            projection,
            skip,
            skip_keys,
            limit,
            sort,
            sort_from_keys: false,
        };
        let reply = Response::plan(
            request,
            ns,
            Some(parsed),
            self.filtered,
            started,
            plan.render(None),
        );
        plan.finish(tx, ns, request, reply)
    }
}

impl Plan {
    fn cursor_access(&self, tx: &mut DocumentTransaction<'_>, ns: (&str, &str)) -> Result<()> {
        if let Access::TextOr(union) = &self.access {
            return union.cursor_access(tx, ns);
        }
        if let Access::Geo(geo) = &self.access {
            geo.access(tx, ns.0);
            return Ok(());
        }
        if let Access::Text(text) = &self.access {
            text.access(tx, ns.0);
            Ok(())
        } else {
            self.source.cursor_access(tx, ns)
        }
    }

    fn finish(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        mut reply: Response<'_>,
    ) -> Result<Document> {
        let mut metrics = Metrics::default();
        if request.verbosity != Verbosity::QueryPlanner {
            let failure = self.run(tx, ns, &mut metrics, false, |_, _| Ok(true)).err();
            if failure.is_some() {
                metrics.failed = true;
                metrics.read.stopped = true;
            }
            if matches!(self.access, Access::Geo(_)) {
                reply.measured_plan(self.render(None));
            }
            reply.execution(
                &metrics.read,
                metrics.returned,
                self.render(Some(&metrics)),
                failure,
            );
        }
        self.text_trials(tx, ns, request, &metrics, &mut reply)?;
        Ok(reply.finish())
    }

    fn run(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        metrics: &mut Metrics,
        nested: bool,
        mut output: impl FnMut(Option<&mut DocumentTransaction<'_>>, Option<Value>) -> Result<bool>,
    ) -> Result<()> {
        if self.limit == Some(0) && !matches!(self.access, Access::Empty) {
            metrics.read.stopped = true;
            return Ok(());
        }
        let trace = Execution::new();
        let mut skip = self.skip - self.skip_keys;
        let project = |row: Value| match &self.projection {
            Some(p) => p
                .projection
                .apply_pipeline(&row)
                .map(|v| v.with_metadata(&row)),
            None => Ok(row),
        };
        let before = self.projection.as_ref().is_some_and(|p| p.before_sort);
        let mut deliver =
            |storage: Option<&mut DocumentTransaction<'_>>, row: Option<Value>| -> Result<bool> {
                if skip > 0 {
                    skip -= 1;
                    return Ok(true);
                }
                if row.as_ref().is_some_and(|row| row.text_score().is_some()) {
                    metrics.text_rows += 1;
                }
                let more = output(
                    storage,
                    if before {
                        row
                    } else {
                        row.map(project).transpose()?
                    },
                )?;
                metrics.returned += 1;
                if !more {
                    metrics.trial_eof = Some(false);
                }
                Ok(more && self.limit != Some(metrics.returned))
            };
        let buffered = nested && self.sort.is_none();
        let mut accept = |storage: Option<&mut DocumentTransaction<'_>>, value: Option<Value>| {
            if let Some(sort) = &mut self.sort {
                let row = value.expect("a blocking sort fetches its input");
                let row = if before { project(row)? } else { row };
                metrics.bytes = metrics.bytes.saturating_add(row.memory() as u64);
                sort.push(row)?;
                Ok(true)
            } else {
                deliver(storage, value)
            }
        };
        if let Access::Text(text) = &mut self.access {
            text.visit(tx, ns, &self.query, &mut metrics.read, |tx, doc, score| {
                accept(
                    Some(tx),
                    Some(Value::from_document(doc)?.with_text_score(Some(score))),
                )
            })?;
        } else if let Access::Subplan(Some(union)) = &self.access {
            union.visit(tx, ns, &mut metrics.read, buffered, accept)?;
        } else if let Access::TextOr(union) = &mut self.access {
            union.visit(tx, ns, &mut metrics.read, buffered, accept)?;
        } else if let Access::Geo(geo) = &mut self.access {
            geo.visit(tx, &self.query, &mut metrics.read, accept)?;
        } else {
            self.source.visit_from(
                tx,
                ns,
                &self.query,
                &mut metrics.read,
                crate::explain::read::Delivery {
                    skip_keys: self.skip_keys,
                    nested: buffered,
                },
                |storage, doc| accept(storage, doc.map(Value::from_document).transpose()?),
            )?;
        }
        if let Some(sort) = &mut self.sort {
            sort.finish()?;
            while let Some(row) = sort.next()? {
                metrics.sorted += 1;
                if !deliver(Some(tx), Some(row))? {
                    break;
                }
            }
            metrics.spills = trace.counters().sort_spills;
            metrics.spilled_bytes = trace.counters().sort_spilled_bytes;
        }
        if matches!(self.access, Access::Express { clustered: true }) {
            metrics.read.keys = 0;
        }
        if let Access::TextOr(union) = &self.access {
            union.finish(metrics);
        }
        Ok(())
    }

    fn render(&self, metrics: Option<&Metrics>) -> Document {
        self.render_with_branch(metrics, None)
    }

    fn render_with_branch(&self, metrics: Option<&Metrics>, branch: Option<Document>) -> Document {
        self.render_tree(metrics, branch, false)
    }

    fn render_tree(
        &self,
        metrics: Option<&Metrics>,
        branch: Option<Document>,
        preserve_record: bool,
    ) -> Document {
        let empty = Metrics::default();
        let m = metrics.unwrap_or(&empty);
        let s = &m.read;
        let stats = metrics.map(|m| &m.read);
        let mut root = doc! {"isCached":false};
        let mut input = match &self.access {
            Access::Empty => {
                root.extend(self.source.render(stats));
                return root;
            }
            Access::Express { clustered } => {
                if *clustered {
                    root.insert("stage", "EXPRESS_CLUSTERED_IXSCAN");
                } else {
                    root.extend(doc!{"stage":"EXPRESS_IXSCAN","keyPattern":"{ _id: 1 }","indexName":"_id_"});
                }
                if metrics.is_some() {
                    root.extend(doc!{"keysExamined":number(s.keys),"docsExamined":number(s.docs),"nReturned":number(m.returned)});
                }
                return root;
            }
            Access::Scan | Access::Subplan(None) => self.source.render(stats),
            Access::Subplan(Some(union)) => union.render(stats),
            Access::Text(text) => text.render(metrics.is_some()),
            Access::TextOr(union) => union.render(metrics, branch),
            Access::Geo(geo) => geo.render(stats),
        };
        let late_fetch = matches!(&self.access,Access::TextOr(u) if u.fetch_late);
        let cursor_eof = if self.sort.is_some() {
            m.trial_eof.unwrap_or(!s.stopped)
        } else {
            !s.stopped
        };
        let node =
            |kind, returned| stage(kind, &Document::new(), stats, s.works, returned, cursor_eof);
        let project = |p: &Project, count, child: Document| {
            let mut result = node(p.kind, count);
            if m.failed {
                result.remove("isEOF");
                result.insert("failed", true);
                result.insert("isEOF", 0);
            }
            if p.kind != "RETURN_KEY" {
                result.insert("transformBy", p.spec.clone());
            }
            result.insert("inputStage", child);
            result
        };
        if let Some(sort) = &self.sort {
            if let Some(p) = self.projection.as_ref().filter(|p| p.before_sort) {
                input = project(p, s.matched, input);
                if metrics.is_some() {
                    input.insert("isEOF", i32::from(!s.stopped));
                }
            }
            let mut sorted = stage(
                "SORT",
                &Document::new(),
                stats,
                s.works,
                m.sorted,
                m.trial_eof.unwrap_or(!s.stopped),
            );
            sorted.extend(doc!{"sortPattern":sort.diagnostic_pattern(),"memLimit":number(crate::sort::MEMORY_LIMIT as u64)});
            if let Some(top) = sort.top {
                sorted.insert("limitAmount", number(top));
            }
            sorted.insert(
                "type",
                if preserve_record
                    || self.sort_from_keys
                    || matches!(&self.access, Access::Text(text) if text.scored)
                    || matches!(&self.access, Access::TextOr(u) if u.sort_default)
                    || matches!(&self.access, Access::Geo(_) if sort.index_pattern().is_none())
                {
                    "default"
                } else {
                    "simple"
                },
            );
            if metrics.is_some() {
                sorted.extend(
                    doc! {"totalDataSizeSorted":number(m.bytes),"usedDisk":m.spills>0,
                    "spills":number(m.spills as u64),"spilledDataStorageSize":m.spilled_bytes},
                );
            }
            if (self.sort_from_keys || late_fetch) && input.get_str("stage") == Ok("FETCH") {
                let child = input.remove("inputStage").unwrap();
                // A write can stop at the first sorted row. A FETCH
                // above that sort has not exhausted its own input.
                if preserve_record && m.trial_eof == Some(false) {
                    input.insert("isEOF", 0);
                }
                sorted.insert("inputStage", child);
                input.insert("inputStage", sorted);
            } else {
                sorted.insert("inputStage", input);
                input = sorted;
            }
        }
        if self.skip > 0 {
            let mut skip = node("SKIP", m.returned);
            skip.insert("skipAmount", number(self.skip));
            if self.skip_keys > 0 || late_fetch {
                skip.insert(
                    "inputStage",
                    input.remove("inputStage").expect("skip below FETCH"),
                );
                input.insert("inputStage", skip);
            } else {
                skip.insert("inputStage", input);
                input = skip;
            }
        }
        if let Some(p) = self.projection.as_ref().filter(|p| !p.before_sort) {
            input = project(p, m.returned, input);
        }
        if let Some(n) = self.limit {
            let mut limit = stage(
                "LIMIT",
                &Document::new(),
                stats,
                s.works,
                m.returned,
                m.trial_eof.unwrap_or(true),
            );
            limit.insert("limitAmount", number(n));
            limit.insert("inputStage", input);
            input = limit;
        }
        if matches!(&self.access, Access::Subplan(_))
            || matches!(&self.access,Access::TextOr(u) if u.subplan)
        {
            let mut wrapper = stage(
                "SUBPLAN",
                &Document::new(),
                stats,
                s.works,
                m.returned,
                input.get_i32("isEOF").unwrap_or(1) == 1,
            );
            wrapper.insert("inputStage", input);
            input = wrapper;
        }
        root.extend(input);
        root
    }
}
