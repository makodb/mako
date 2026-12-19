//! Explain consumes a prepared find cursor without registering a client cursor.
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
        match name {
            "find" => {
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
                self.find(&nested, None, Some(&request))
            }
            "aggregate" | "count" | "distinct" | "update" | "delete" | "findAndModify"
            | "findandmodify" | "mapReduce" | "mapreduce" => Err(Error::unsupported(format!(
                "explain for {name} is not implemented"
            ))),
            _ => Err(Error::new(
                20,
                "IllegalOperation",
                format!("Cannot explain cmd: {name}"),
            )),
        }
    }
}

impl Cursor {
    pub(super) fn explain(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        request: &Request,
    ) -> Result<Document> {
        if self.generation.is_some() {
            if matches!(self.source, CursorSource::Data { .. })
                && tx.record_layout(&self.database, &self.collection)?.1
            {
                return self.explain_clustered(tx, request);
            }
            if let CursorSource::Secondary(source) = &mut self.source {
                return source.explain(
                    tx,
                    request,
                    &format!("{}.{}", self.database, self.collection),
                    self.skip,
                    self.remaining,
                );
            }
        }
        let started = Instant::now();
        let mut blocking_sort = None;
        let mut projection_before_sort = false;
        let mut plan = if self.generation.is_none()
            || matches!(self.source, CursorSource::Data { plan_eof: true, .. })
        {
            doc! {"stage":"EOF"}
        } else {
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
        if base_stage != "EOF" && base_stage != "EXPRESS_IXSCAN" {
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
