//! Clustered find explain uses one contiguous record seek. Count records
//! actually visited, including the first out-of-range record, without
//! attributing Mako's private ordering tree to a MongoDB secondary index.
use super::*;
use crate::clustered::scan::Range;
use crate::explain::Execution;

struct Plan<'a> {
    request: &'a Request,
    query: &'a Query,
    projection: &'a Projection,
    fields: Document,
    return_key: bool,
    express: Option<&'a Bson>,
    eof: bool,
    reverse: bool,
    range: Range,
    sort: Option<Sort>,
    before_sort: bool,
    allow_disk: bool,
    skip: usize,
    limit: Option<usize>,
}

#[derive(Default)]
struct Run {
    read: usize,
    matched: usize,
    sorted: usize,
    returned: usize,
    stopped: bool,
    crossed: bool,
    sort_bytes: usize,
    spills: i64,
    spilled_bytes: i64,
    elapsed_ms: i64,
}

fn number(n: usize) -> Bson {
    i32::try_from(n).map_or_else(|_| Bson::Int64(n as i64), Bson::Int32)
}

impl Cursor {
    pub(super) fn explain_clustered(
        &self,
        tx: &mut DocumentTransaction<'_>,
        request: &Request,
    ) -> Result<Document> {
        let started = Instant::now();
        let CursorSource::Data {
            query,
            projection,
            plan_eof,
            allow_disk,
            ..
        } = &self.source
        else {
            unreachable!()
        };
        let parsed = if *plan_eof {
            doc! {"$alwaysFalse":1}
        } else {
            query.explain_secondary_parsed()?
        };
        let range = Range::from_parsed(&parsed)?;
        let mut bound = query.needs_record_comparison().then(|| query.clone());
        if let Some(q) = &mut bound {
            q.bind_record_comparisons()?;
        }
        let command = &request.command;
        let mut fields = command
            .get_document("projection")
            .cloned()
            .unwrap_or_default();
        if command.get_bool("showRecordId") == Ok(true) {
            fields.insert("$recordId", doc! {"$meta":"recordId"});
        }
        let return_key = command.get_bool("returnKey") == Ok(true);
        let hint = Hint::parse(command.get("hint"))?;
        let mut sort = command
            .get_document("sort")
            .ok()
            .map(Sort::parse_find)
            .transpose()?
            .flatten();
        if let Some(s) = &sort {
            s.validate_collection()?;
        }
        let natural = sort
            .as_ref()
            .and_then(|s| s.natural_reverse)
            .or(hint.natural_direction()?);
        let express = query.fast_point_id().filter(|_| {
            query.literal_id
                && self.skip == 0
                && !command.contains_key("batchSize")
                && !hint.explicit()
                && natural.is_none()
                && !return_key
                && projection.explain_simple()
        });
        let mut reverse = natural.unwrap_or(false);
        if let Some(s) = &sort {
            if s.natural_reverse.is_some() || express.is_some() {
                sort = None;
            } else if s.sorts_identifier() {
                let descending = !s.fields[0].1;
                let same = crate::collation::matches_identifier();
                if (same || query.has_clustered_range()) && natural.is_none_or(|v| v == descending)
                {
                    reverse = natural.unwrap_or(same && descending);
                    sort = None;
                }
            }
        }
        let before_sort = self.remaining.is_none()
            && !return_key
            && sort
                .as_ref()
                .is_some_and(|s| projection.can_project_before_sort(&s.fields));
        let plan = Plan {
            request,
            query: bound.as_ref().unwrap_or(query),
            projection,
            fields,
            return_key,
            express,
            eof: *plan_eof,
            reverse,
            range,
            sort,
            before_sort,
            allow_disk: *allow_disk,
            skip: self.skip,
            limit: self.remaining,
        };
        let mut planner = doc! {"namespace":format!("{}.{}",self.database,self.collection),"parsedQuery":parsed,
        "indexFilterSet":false,"optimizationTimeMillis":started.elapsed().as_millis() as i64,
        "winningPlan":plan.render(None),"rejectedPlans":[]};
        if let Some(collation) = crate::collation::current().spec() {
            planner.insert("collation", collation.clone());
        }
        let mut result = doc! {"explainVersion":"1","queryPlanner":planner};
        if request.verbosity != Verbosity::QueryPlanner {
            let mut run = Run::default();
            let execution = Execution::new();
            let start = Instant::now();
            let failure = plan
                .execute(tx, &self.database, &self.collection, &mut run)
                .err();
            run.elapsed_ms = start.elapsed().as_millis() as i64;
            run.spills = execution.counters().sort_spills;
            run.spilled_bytes = execution.counters().sort_spilled_bytes;
            let mut stats = doc! {"executionSuccess":failure.is_none(),"nReturned":number(run.returned),
            "executionTimeMillis":run.elapsed_ms,"totalKeysExamined":0,"totalDocsExamined":number(run.read),
            "executionStages":plan.render(Some(&run))};
            if let Some(err) = failure {
                stats.insert("errorMessage", err.response().remove("errmsg").unwrap());
                stats.insert("errorCode", err.code);
                stats.insert("failed", true);
            }
            if request.verbosity == Verbosity::AllPlansExecution {
                stats.insert("allPlansExecution", Bson::Array(vec![]));
            }
            result.insert("executionStats", stats);
        }
        result.insert("command", command.clone());
        result.insert("ok", 1.0);
        Ok(result)
    }
}

impl Plan<'_> {
    fn top(&self) -> Option<usize> {
        self.limit.and_then(|v| v.checked_add(self.skip))
    }

    fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        run: &mut Run,
    ) -> Result<()> {
        if self.eof {
            return Ok(());
        }
        let mut skip = self.skip;
        if let Some(id) = self.express {
            if let Some(document) = tx.get(database, collection, id)? {
                run.read += 1;
                run.matched += 1;
                self.projection.apply_record(document, self.query, None)?;
                run.returned += 1;
            }
            return Ok(());
        }
        let mut sorter = self
            .sort
            .as_ref()
            .map(|s| Sorter::new(s.clone(), self.allow_disk, self.top()));
        let bounds = self.range.seek(self.reverse);
        tx.visit_identifier_bounds(
            database,
            collection,
            None,
            self.reverse,
            Some(&bounds),
            |key, document| {
                crate::read_metadata::check_deadline(self.request.deadline)?;
                run.read += 1;
                if self.range.past(key, self.reverse) {
                    run.crossed = true;
                    return Ok(false);
                }
                if !self.range.filter.is_empty() && !self.query.matches(&document)? {
                    return Ok(true);
                }
                run.matched += 1;
                if let Some(sorter) = &mut sorter {
                    let input = if self.before_sort {
                        self.projection.apply_record(document, self.query, None)?
                    } else {
                        document
                    };
                    run.sort_bytes = run
                        .sort_bytes
                        .saturating_add(crate::codec::encode(&input)?.len());
                    sorter.push(input, self.projection)?;
                } else if skip != 0 {
                    skip -= 1;
                } else {
                    self.projection.apply_record(document, self.query, None)?;
                    run.returned += 1;
                    if self.limit == Some(run.returned) {
                        run.stopped = true;
                        return Ok(false);
                    }
                }
                Ok(true)
            },
        )?;
        if let Some(sorter) = sorter {
            let mut rows = sorter.finish()?;
            while let Some(document) = rows.next()? {
                crate::read_metadata::check_deadline(self.request.deadline)?;
                run.sorted += 1;
                if skip != 0 {
                    skip -= 1;
                    continue;
                }
                if !self.before_sort {
                    self.projection.apply_record(document, self.query, None)?;
                }
                run.returned += 1;
            }
        }
        Ok(())
    }

    fn render(&self, run: Option<&Run>) -> Document {
        let execution = run.is_some();
        let empty = Run::default();
        let r = run.unwrap_or(&empty);
        let stage =
            |name: &str, filter: Option<&Document>, input: usize, returned: usize, eof: bool| {
                let mut stage = doc! {"stage":name};
                if let Some(predicate) = filter.filter(|f| !f.is_empty()) {
                    stage.insert("filter", predicate.clone());
                }
                if execution {
                    stage.extend(
                    doc! {"nReturned":number(returned),"executionTimeMillisEstimate":r.elapsed_ms,
                    "works":number(input.saturating_add(usize::from(eof))),
                    "advanced":number(returned),"needTime":number(input.saturating_sub(returned)),
                    "needYield":0,"saveState":0,"restoreState":0,"isEOF":i32::from(eof)},
                );
                }
                stage
            };
        let mut root = doc! {"isCached":false};
        if self.eof {
            root.extend(stage("EOF", None, 0, 0, true));
            return root;
        }
        if self.express.is_some() {
            root.insert("stage", "EXPRESS_CLUSTERED_IXSCAN");
            if execution {
                root.extend(doc!{"keysExamined":0,"docsExamined":number(r.read),"nReturned":number(r.returned)});
            }
            return root;
        }
        let kind = if self.range.bounded() {
            "CLUSTERED_IXSCAN"
        } else {
            "COLLSCAN"
        };
        let exhausted = !r.stopped;
        let mut child = stage(
            kind,
            Some(&self.range.filter),
            r.read.saturating_sub(usize::from(r.crossed)),
            r.matched,
            exhausted,
        );
        child.insert(
            "direction",
            if self.reverse { "backward" } else { "forward" },
        );
        self.range.describe(&mut child);
        if execution {
            child.insert("docsExamined", number(r.read));
        }
        let project = |child: Document, count| {
            let mut output = if self.return_key {
                stage("RETURN_KEY", None, count, count, exhausted)
            } else if self.fields.is_empty() {
                return child;
            } else {
                let kind = if self.projection.explain_simple() {
                    "PROJECTION_SIMPLE"
                } else {
                    "PROJECTION_DEFAULT"
                };
                let mut output = stage(kind, None, count, count, exhausted);
                output.insert("transformBy", self.fields.clone());
                output
            };
            output.insert("inputStage", child);
            output
        };
        if self.before_sort {
            child = project(child, r.matched);
        }
        if let Some(sort) = &self.sort {
            let mut output = stage("SORT", None, r.matched + r.sorted, r.sorted, true);
            output.insert("sortPattern", sort.explain_pattern());
            output.insert("memLimit", number(crate::sort::MEMORY_LIMIT));
            if let Some(top) = self.top() {
                output.insert("limitAmount", number(top));
            }
            output.insert(
                "type",
                if self.return_key
                    || self.projection.needs_record_id()
                    || self.projection.needs_index_key()
                {
                    "default"
                } else {
                    "simple"
                },
            );
            if execution {
                output.extend(
                    doc! {"totalDataSizeSorted":number(r.sort_bytes),"usedDisk":r.spills!=0,
                    "spills":number(r.spills as usize),"spilledDataStorageSize":r.spilled_bytes},
                );
            }
            output.insert("inputStage", child);
            child = output;
        }
        if self.skip != 0 {
            let input = if self.sort.is_some() {
                r.sorted
            } else {
                r.matched
            };
            let mut skip = stage("SKIP", None, input, r.returned, exhausted);
            skip.insert("skipAmount", number(self.skip));
            skip.insert("inputStage", child);
            child = skip;
        }
        if !self.before_sort {
            child = project(child, r.returned);
        }
        if let Some(count) = self.limit.filter(|_| self.sort.is_none()) {
            let mut limit = stage("LIMIT", None, r.returned, r.returned, true);
            limit.insert("limitAmount", number(count));
            limit.insert("inputStage", child);
            child = limit;
        }
        root.extend(child);
        root
    }
}
