//! Explain runs a prepared plan without publishing a cursor or applying a write.
use super::*;
use crate::explain::{Request, Verbosity};
#[path = "document_explain_clustered.rs"]
mod clustered;

#[cfg(test)]
#[path = "explain_tests.rs"]
mod tests;

impl Context {
    pub(super) fn explain(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        let request = Request::parse(command, raw, sequences)?;
        if request.help {
            return Ok(crate::explain::help());
        }
        let name = command::command_name(&request.command)?;
        if !matches!(name, "find" | "aggregate") {
            if let Ok(db) = command.get_str("$db") {
                if crate::router::unregistered(db) {
                    return Err(Error::new(
                        26,
                        "NamespaceNotFound",
                        format!("database {db} not found"),
                    ));
                }
            }
        }
        match name {
            "find" | "count" | "distinct" | "aggregate" | "update" | "delete" | "findAndModify"
            | "findandmodify" | "mapReduce" | "mapreduce" => {
                let mut nested = request.command.clone();
                for key in crate::session::FIELDS.iter().copied().chain([
                    "apiVersion",
                    "apiStrict",
                    "apiDeprecationErrors",
                ]) {
                    nested.remove(key);
                }
                for key in ["apiVersion", "apiStrict", "apiDeprecationErrors", "lsid"] {
                    if let Some(value) = request.metadata.get(key) {
                        nested.insert(key, value.clone());
                    }
                }
                match name {
                    "find" => self.find(&nested, None, Some(&request)),
                    "aggregate" => self.aggregate(&nested, None, Some(&request)),
                    "count" | "distinct" => self.explain_read(nested, &request),
                    "mapReduce" | "mapreduce" => map_reduce::explain(self, nested, &request),
                    _ => self.explain_write(nested, name, &request),
                }
            }
            _ => Err(Error::new(
                20,
                "IllegalOperation",
                format!("Cannot explain cmd: {name}"),
            )),
        }
    }

    fn explain_write(
        &mut self,
        mut command: Document,
        kind: &str,
        request: &Request,
    ) -> Result<Document> {
        use crate::find_modify::{explain::Mode, Request as Modify};
        for field in ["writeConcern", "readConcern", "maxTimeMS"] {
            command.remove(field);
        }
        let (write, constants, mode) = if matches!(kind, "findAndModify" | "findandmodify") {
            (Modify::parse_explain(&command)?, None, Mode::Modify)
        } else {
            let batch = write_request::Request::parse(&command, kind)?;
            let [statement] = batch.statements.as_slice() else {
                return Err(Error::new(
                    16,
                    "InvalidLength",
                    "explained write batches must be of size 1",
                ));
            };
            let w = batch.write(statement);
            (
                w.request()?,
                w.constants,
                if w.multi { Mode::Many } else { Mode::One },
            )
        };
        crate::operation::set_deadline(request.deadline);
        let context = self
            .engine
            .store
            .expression_context()
            .with_database(write.database);
        self.engine.store.read_transaction(&mut self.worker, |tx| {
            write.explain(tx, context, constants, mode, request)
        })
    }

    fn explain_read(&mut self, mut command: Document, request: &Request) -> Result<Document> {
        let distinct = command::command_name(&command)? == "distinct";
        let target = if distinct {
            command.remove("writeConcern");
            crate::distinct::target(&command)?
        } else {
            crate::count::explain_target(&mut command)?
        };
        let db = string(&command, "$db")?;
        let context = self
            .engine
            .store
            .expression_context()
            .with_database(db)
            .with_api_strict(command.get_bool("apiStrict") == Ok(true));
        self.engine.store.read_transaction(&mut self.worker, |tx| {
            if let crate::index_catalog::Target::Name(name) = &target {
                if let Some(view) = tx.view_definition(db, name)? {
                    let _default = view.ordering()?.enter();
                    let (stages, hint, ordering) = if distinct {
                        let parsed =
                            crate::distinct::Request::parse(&command, &context.for_query(), None)?;
                        if parsed.requires_text_index() {
                            tx.text_entry(db, name)?;
                        }
                        parsed.into_view_pipeline(&command)
                    } else {
                        crate::count::Request::parse_view(&command, &context.for_query())?
                            .into_view_pipeline(&command)
                    };
                    let _effective = ordering.enter();
                    let (source, mut prefix) = tx.resolve_view(db, name)?;
                    // The nested count's maxTimeMS is retained in the command
                    // echo. The outer explain owns the actual time budget.
                    let mut aggregate = request.command.clone();
                    aggregate.insert("pipeline", stages.clone());
                    let rewritten = views::expanded_explain(request, &aggregate, &source, &prefix)?;
                    let _physical = tx.source_ordering(db, &source)?.enter();
                    prefix.extend(stages);
                    let mut pipeline =
                        crate::aggregate::Pipeline::parse(&prefix, &context, true, &hint)?;
                    pipeline.set_api_strict(context.api_strict());
                    return pipeline.explain(tx, (db, &source), &hint, &rewritten, None);
                }
            }
            let resolved = tx.resolve_collection_name(db, &target)?;
            let name = match (&target, &resolved) {
                (_, Some(name)) | (crate::index_catalog::Target::Name(name), None) => name.as_str(),
                _ => {
                    return Err(Error::new(
                        26,
                        "NamespaceNotFound",
                        "collection UUID not found",
                    ))
                }
            };
            let _default = tx.namespace_ordering(db, name)?.enter();
            if distinct {
                let parsed = crate::distinct::Request::parse_options(
                    &command,
                    &context.for_query(),
                    None,
                    resolved.is_some(),
                )?;
                parsed.explain(tx, (db, name), resolved.is_some(), request)
            } else {
                let parsed = crate::count::Request::parse(&command, &context.for_count_query())?;
                parsed.explain(tx, (db, name), resolved.is_some(), request)
            }
        })
    }
}

impl Cursor {
    pub(super) fn find_scan(
        &self,
        request: &Request,
        filtered: bool,
    ) -> Option<crate::aggregate::FindScan<'_>> {
        let CursorSource::Data {
            query,
            projection,
            allow_disk,
            order,
            bounds,
            plan_eof: false,
            branches: None,
            tail: None,
            ..
        } = &self.source
        else {
            return None;
        };
        crate::aggregate::FindScan::supports(&request.command, projection).then_some(
            crate::aggregate::FindScan {
                query,
                projection,
                allow_disk: *allow_disk,
                filtered,
                path: crate::aggregate::FindPath::Records(*order, bounds.as_deref()),
                skip: self.skip,
                limit: self.remaining,
            },
        )
    }

    pub(super) fn explain(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        request: &Request,
        filtered: bool,
    ) -> Result<Document> {
        let ns = (self.database.as_str(), self.collection.as_str());
        let impossible = self.diagnostic_query().trivially_false();
        if self.generation.is_none() || impossible {
            let started = Instant::now();
            let parsed = if impossible {
                doc! {"$alwaysFalse":1}
            } else {
                self.diagnostic_query().explain_secondary_parsed()?
            };
            let source = crate::explain::read::Source::eof();
            let render = |stats| {
                let mut root = doc! {"isCached":false};
                root.extend(source.render(stats));
                root
            };
            let mut reply = crate::explain::Response::plan(
                request,
                ns,
                Some(parsed),
                filtered,
                started,
                render(None),
            );
            if request.verbosity != Verbosity::QueryPlanner {
                let stats = crate::explain::read::Stats {
                    works: 1,
                    ..Default::default()
                };
                reply.execution(&stats, 0, render(Some(&stats)), None);
            }
            return Ok(reply.finish());
        }
        if matches!(self.source, CursorSource::Data { .. })
            && tx.record_layout(&self.database, &self.collection)?.1
        {
            return self.explain_clustered(tx, request);
        }
        if let Some(scan) = self.find_scan(request, filtered) {
            return scan.explain(tx, ns, request);
        }
        if let CursorSource::Secondary(source) = &mut self.source {
            return source.explain(tx, request, ns, self.skip, self.remaining);
        }
        let started = Instant::now();
        let mut blocking_sort = None;
        let mut projection_before_sort = false;
        let mut plan = {
            if let CursorSource::Data {
                projection,
                sort: Some(sort),
                ..
            } = &self.source
            {
                sort.validate_collection()?;
                projection_before_sort =
                    self.remaining.is_none() && projection.can_project_before_sort(&sort.fields);
                blocking_sort = Some(sort.explain_pattern());
            }
            match &self.source {
                CursorSource::Data {
                    query,
                    sort: None,
                    branches: None,
                    disable_point: false,
                    ..
                } if query.fast_point_id().is_some()
                    && self.skip == 0
                    && (query.literal_id
                        || !request
                            .command
                            .get_document("sort")
                            .is_ok_and(|sort| !sort.is_empty())) =>
                {
                    if !query.literal_id
                        && request
                            .command
                            .get_document("projection")
                            .is_ok_and(|projection| !projection.is_empty())
                    {
                        crate::explain::point_fetch(query.fast_point_id().unwrap())?
                    } else {
                        doc! {"stage":"EXPRESS_IXSCAN", "keyPattern":"{ _id: 1 }", "indexName":"_id_"}
                    }
                }
                CursorSource::Data {
                    query,
                    branches: None,
                    order: ScanOrder::Natural(reverse),
                    ..
                } => {
                    let mut plan = doc! {"stage":"COLLSCAN"};
                    if !query.match_all() {
                        plan.insert("filter", query.explain_filter()?);
                    }
                    plan.insert("direction", if *reverse { "backward" } else { "forward" });
                    plan
                }
                CursorSource::Data {
                    query,
                    bounds,
                    branches: None,
                    order: ScanOrder::Identifier(reverse),
                    ..
                } => query.explain_identifier_plan(bounds.as_deref(), *reverse)?,
                _ => {
                    return Err(Error::unsupported(
                        "explain for this index, trial, or blocking-sort plan is not implemented",
                    ))
                }
            }
        };
        let parsed = self.diagnostic_query().explain_document()?;
        let base_stage = plan.get_str("stage").unwrap().to_owned();
        let skip_before_fetch = base_stage == "FETCH"
            && blocking_sort.is_none()
            && matches!(&self.source, CursorSource::Data { query, branches: None, .. }
                if query.count_identifier_exact());
        if skip_before_fetch && self.skip != 0 {
            let input = plan.remove("inputStage").expect("fetch input stage");
            plan.insert(
                "inputStage",
                doc! {"stage":"SKIP","skipAmount":self.skip as i64,"inputStage":input},
            );
        }
        let projection = request
            .command
            .get_document("projection")
            .ok()
            .filter(|value| !value.is_empty());
        if base_stage != "EXPRESS_IXSCAN" {
            if let Some(pattern) = blocking_sort.as_ref() {
                if projection_before_sort {
                    if let Some(projection) = projection {
                        plan = doc! {"stage":"PROJECTION_DEFAULT", "transformBy":projection.clone(), "inputStage":plan};
                    }
                }
                plan = doc! {"stage":"SORT", "sortPattern":pattern.clone(),
                "memLimit": crate::sort::MEMORY_LIMIT as i64, "type":"simple", "inputStage":plan};
                if let Some(top) = self
                    .remaining
                    .and_then(|limit| limit.checked_add(self.skip))
                {
                    plan.insert("limitAmount", top as i64);
                }
            }
            if self.skip != 0 && !skip_before_fetch {
                plan = doc! {"stage":"SKIP", "skipAmount": self.skip as i64, "inputStage":plan};
            }
            if let Some(projection) = projection.filter(|_| !projection_before_sort) {
                plan = doc! {"stage":"PROJECTION_DEFAULT", "transformBy":projection.clone(), "inputStage":plan};
            }
            if let Some(limit) = self.remaining.filter(|_| blocking_sort.is_none()) {
                plan = doc! {"stage":"LIMIT", "limitAmount":limit as i64, "inputStage":plan};
            }
        }
        plan.insert("isCached", false);
        let planner = doc! {"namespace":format!("{}.{}", self.database, self.collection), "parsedQuery":parsed,
        "indexFilterSet":false, "optimizationTimeMillis":started.elapsed().as_millis() as i64,
        "winningPlan":plan.clone(), "rejectedPlans":[]};
        let mut result = doc! {"explainVersion":"1", "queryPlanner":planner};
        if request.verbosity != Verbosity::QueryPlanner {
            let execution = crate::explain::Execution::new();
            let started = Instant::now();
            let mut returned = 0i64;
            let mut failure = None;
            while self.generation.is_some() {
                crate::read_metadata::check_deadline(request.deadline)?;
                // One result per pull preserves the count before a later row
                // fails. Explain has no client batch or cursor to discard.
                let (batch, more) = match self.find_page(tx, 1, true) {
                    Ok(page) => page,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                };
                returned += batch.len() as i64;
                if !more {
                    break;
                }
            }
            let counters = execution.counters();
            crate::explain::execution_stages(&mut plan, counters, false);
            plan.insert("nReturned", returned);
            plan.insert(
                "executionTimeMillisEstimate",
                started.elapsed().as_millis() as i64,
            );
            if failure.is_some() {
                plan.insert("failed", true);
            }
            let mut stats = doc! {"executionSuccess":failure.is_none(), "nReturned":returned,
            "executionTimeMillis":started.elapsed().as_millis() as i64,
            "totalKeysExamined":counters.keys, "totalDocsExamined":counters.documents, "executionStages":plan};
            if let Some(error) = failure {
                stats.insert("errorCode", error.code);
                stats.insert("errorMessage", error.response().remove("errmsg").unwrap());
                stats.insert("failed", true);
            }
            if request.verbosity == Verbosity::AllPlansExecution {
                stats.insert("allPlansExecution", Bson::Array(Vec::new()));
            }
            result.insert("executionStats", stats);
        }
        result.insert("command", request.command.clone());
        result.insert("ok", 1.0);
        Ok(result)
    }
}
