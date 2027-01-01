//! A classic pipeline takes values from the query executor in batches.
//! Its cursor can stop requesting rows while the query has buffered results.
use super::*;
use crate::aggregate::external::Input;

impl Pipeline {
    /// Sources such as $documents do not create a query executor. Pull
    /// their values with the regular streaming pipeline and drop the
    /// output, even if the command ends in $merge or $out.
    pub(crate) fn explain_external(
        mut self,
        request: &Request,
        mut source: Document,
        mut next: impl FnMut() -> Result<Option<Value>>,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
        terminal: Option<Document>,
    ) -> Result<Document> {
        let start = Instant::now();
        let mut descriptions = self.describe_stages(request)?;
        descriptions.extend(terminal);
        if request.verbosity != Verbosity::QueryPlanner {
            self.explain_rows = Some(vec![0; self.stages.len() + 1].into_boxed_slice());
            loop {
                let (_, more) = self.page_external_values(
                    &mut next,
                    storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
                )?;
                if !more {
                    break;
                }
            }
            if self.explain_rows.as_ref().unwrap()[0] != 0 {
                if let Ok(queue) = source.get_array_mut("$queue") {
                    queue.clear();
                }
            }
        }
        self.finish_descriptions(&mut descriptions, request, storage)?;
        let mut rows = self.explain_rows.as_deref();
        // The cache stage includes an adjacent match in its description
        // and reports only the rows surviving that filter.
        if source.contains_key("$planCacheStats") {
            let values = request.command.get_array("pipeline").unwrap();
            let filter = values
                .iter()
                .find_map(|v| v.as_document()?.get_document("$match").ok());
            if let Some(filter) = filter {
                if matches!(self.stages.first(), Some(Stage::Match(_))) {
                    descriptions.remove(0);
                    rows = rows.map(|r| &r[1..]);
                    source = doc! {"$planCacheStats":{"match":filter,"allHosts":false}};
                } else if filter.is_empty()
                    && values
                        .get(1)
                        .is_some_and(|v| v.as_document().is_some_and(|s| s.contains_key("$match")))
                {
                    source = doc! {"$planCacheStats":{"match":filter,"allHosts":false}};
                }
            }
        }
        Ok(Response::source_pipeline(
            request,
            source,
            descriptions,
            rows,
            start.elapsed().as_millis() as i64,
        ))
    }

    pub(in super::super) fn finish_descriptions(
        &mut self,
        descriptions: &mut Vec<Document>,
        request: &Request,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        // The executor keeps a single counter for $count. The explain
        // format describes the group and its one-to-one projection.
        let mut extra = 0;
        let mut rows = self.explain_rows.take().map(Vec::from);
        for (index, stage) in self.stages.iter_mut().enumerate() {
            let pos = index + extra;
            let desc = &mut descriptions[pos];
            match stage {
                Stage::Facet(facet) => {
                    *desc = facet.explain_result(
                        request,
                        storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
                    )?
                }
                Stage::Union(union) => {
                    *desc =
                        union.explain(request, storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))?
                }
                Stage::Sort(sort) if rows.is_some() => {
                    desc.extend(doc! {"totalDataSizeSortedBytesEstimate":sort.input_bytes,
                    "usedDisk":sort.spills>0,"spills":sort.spills,
                    "spilledDataStorageSize":sort.spilled_bytes});
                }
                Stage::Group(group) => group.describe_stats(desc),
                Stage::Window(window) => window.describe_stats(desc),
                Stage::Lookup(lookup) => lookup.describe_stats(desc),
                Stage::Count { field, count } => {
                    *desc =
                        grouping::Grouping::describe_count(field, rows.as_ref().map(|_| *count));
                    Self::count_projection(descriptions, &mut rows, pos + 1, field);
                    extra += 1;
                }
                _ => (),
            }
        }
        // An unwind on the traversal's output is part of the graph
        // stage in explain. Keep its output count, including empty arrays.
        for pos in (1..descriptions.len()).rev() {
            let (previous, current) = descriptions.split_at_mut(pos);
            let (Ok(graph), Ok(unwind)) = (
                previous[pos - 1].get_document_mut("$graphLookup"),
                current[0].get_document("$unwind"),
            ) else {
                continue;
            };
            if graph.contains_key("unwinding")
                || unwind
                    .get("path")
                    .and_then(Bson::as_string_bytes)
                    .and_then(|p| p.strip_prefix(b"$"))
                    != graph.get("as").and_then(Bson::as_string_bytes)
            {
                continue;
            }
            let mut options = doc! {"preserveNullAndEmptyArrays":false};
            options.extend(
                unwind
                    .iter()
                    .filter(|(name, _)| *name != "path")
                    .map(|(name, value)| (name.clone(), value.clone())),
            );
            graph.insert("unwinding", options);
            descriptions.remove(pos);
            if let Some(rows) = &mut rows {
                rows.remove(pos);
            }
        }
        self.explain_rows = rows.map(Vec::into_boxed_slice);
        Ok(())
    }

    pub(super) fn count_projection(
        descriptions: &mut Vec<Document>,
        rows: &mut Option<Vec<i64>>,
        pos: usize,
        field: &bson::FieldName,
    ) {
        let mut fields = Document::new();
        fields.insert(field, true);
        fields.insert("_id", false);
        // A skip commutes with the generated projection.
        let projection = pos
            + usize::from(
                descriptions
                    .get(pos)
                    .is_some_and(|d| d.contains_key("$skip")),
            );
        descriptions.insert(projection, doc! {"$project":fields});
        if let Some(rows) = rows {
            rows.insert(projection + 1, rows[projection]);
        }
    }

    pub(super) fn prepare_explain_stages(
        &mut self,
        request: &Request,
        terminal: Option<Document>,
    ) -> Result<Vec<Document>> {
        // The prefix is owned by Plan. Remaining stages can use the
        // existing incremental external producer, including blocking sorts,
        // early limits and one-to-many expansions.
        self.stages.drain(..self.source_end);
        self.finish = self.finish.saturating_sub(self.source_end);
        self.source_end = 0;
        self.source_sort = None;
        self.source_match_in_branches = false;
        self.query_plan = false;
        self.native_query = false;
        let mut descriptions = self.describe_stages(request)?;
        descriptions.extend(terminal);
        if request.verbosity != Verbosity::QueryPlanner {
            self.explain_rows = Some(vec![0; self.stages.len() + 1].into_boxed_slice());
        }
        Ok(descriptions)
    }

    pub(super) fn explain_stages(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        mut plan: Plan,
        mut reply: Response<'_>,
        terminal: Option<Document>,
    ) -> Result<Document> {
        let mut descriptions = self.prepare_explain_stages(request, terminal)?;
        plan.cursor_access(tx, ns)?;
        let start = Instant::now();
        let mut m = Metrics::default();
        if request.runs_pipeline() {
            // A zero-sized sample never asks for the first cursor batch.
            if self.source_done {
                m.read.stopped = !matches!(plan.access, Access::Empty);
                m.trial_eof = Some(false);
            } else {
                let mut bytes = 0;
                plan.run(tx, ns, &mut m, self.reads_foreign(), |storage, value| {
                    self.cursor_row(&mut bytes, value, storage.map(|tx| (tx, ns.0)))
                })?;
                self.flush_cursor(Some((tx, ns.0)))?;
            }
            self.feed_explain(None, Some((tx, ns.0)))?;
            if request.verbosity != Verbosity::QueryPlanner {
                if matches!(plan.access, Access::Geo(_)) {
                    reply.measured_plan(plan.render(None));
                }
                reply.execution(&m.read, m.returned, plan.render(Some(&m)), None);
            }
        }
        plan.text_trials(tx, ns, request, &m, &mut reply)?;
        self.finish_descriptions(&mut descriptions, request, Some((tx, ns.0)))?;
        Ok(reply.pipeline(
            descriptions,
            self.explain_rows.as_deref(),
            start.elapsed().as_millis() as i64,
        ))
    }

    pub(in super::super) fn reads_foreign(&self) -> bool {
        self.stages.iter().any(|stage| match stage {
            Stage::GraphLookup(_) | Stage::Lookup(_) | Stage::Union(_) => true,
            Stage::Facet(facet) => facet.reads_foreign(),
            _ => false,
        })
    }

    /// The query executor fills one batch before any of its consumers
    /// run. A consumer can stop partway through that batch, leaving the
    /// query's nReturned greater than the cursor stage's own count.
    pub(super) fn cursor_row(
        &mut self,
        bytes: &mut usize,
        value: Option<Value>,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<bool> {
        let row = value.unwrap_or_else(|| Value::object(Vec::new()));
        *bytes = bytes.saturating_add(self.source_batch.push(row, self.source_materialized)?);
        if self.source_batch_count != 0 && self.source_batch.len() >= self.source_batch_count {
            self.source_batch_count = self.source_batch_count.checked_mul(2).unwrap_or(0);
        } else if *bytes <= source::SOURCE_BYTES {
            return Ok(true);
        }
        *bytes = 0;
        self.flush_cursor(storage)?;
        Ok(self.needs_input())
    }

    pub(super) fn flush_cursor(
        &mut self,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        while self.needs_input() {
            let Some(row) = self.source_batch.pop_front() else {
                break;
            };
            self.feed_explain(Some(row), storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))?;
        }
        self.source_batch.clear();
        Ok(())
    }

    pub(super) fn feed_explain(
        &mut self,
        mut value: Option<Value>,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        let eof = value.is_none();
        while !self.done {
            let (_, more, paused) = self.page_facet_values(
                || {
                    Ok(match value.take() {
                        Some(row) => Input::Value(row),
                        None if eof => Input::End,
                        None => Input::Pause,
                    })
                },
                storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
            )?;
            if !more || paused {
                break;
            }
        }
        Ok(())
    }

    fn describe_stages(&mut self, request: &Request) -> Result<Vec<Document>> {
        let pipeline = request
            .command
            .get_array("pipeline")
            .map_or(&[][..], |v| v.as_slice());
        self.describe_pipeline(request, pipeline)
    }

    pub(in super::super) fn describe_pipeline(
        &mut self,
        request: &Request,
        pipeline: &[Bson],
    ) -> Result<Vec<Document>> {
        let mut facets = pipeline
            .iter()
            .filter_map(|s| s.as_document()?.get_document("$facet").ok());
        let mut unions = pipeline
            .iter()
            .filter_map(|s| s.as_document()?.get("$unionWith"));
        self.stages.iter_mut().map(|s| Ok(match s {
            Stage::Facet(facet)=>{
                facet.prepare_explain(request,facets.next())?;
                Document::new()
            }
            Stage::GraphLookup(graph)=>graph.describe()?,
            Stage::RankFusion(fusion)=>fusion.describe(),
            Stage::Lookup(join)=>join.describe(request.verbosity!=Verbosity::QueryPlanner)?,
            Stage::Union(union)=>{
                union.prepare_explain(unions.next())?;
                Document::new()
            }
            Stage::Count{..} => Document::new(), // expanded in finish_descriptions
            Stage::Group(group) => group.describe(request.verbosity != Verbosity::QueryPlanner)?,
            Stage::BucketAuto(bucket)=>bucket.describe()?,
            Stage::Window(window)=>window.describe(request.verbosity != Verbosity::QueryPlanner)?,
            Stage::Densify(densify)=>densify.describe(),
            Stage::Redact(redact)=>doc!{"$redact":redact.describe()?},
            Stage::Match(q)=>doc!{"$match":q.explain_pipeline_match()?},
            Stage::Transform(t)=>match t.as_ref(){
                Transform::Project(p)=>{
                    let name=if p.pipeline_project() {"$project"}else if p.set_alias{"$set"}else{"$addFields"};
                    let mut stage=Document::new();
                    stage.insert(name,p.explain_pipeline()?);
                    stage
                }
                Transform::Replace{expression,..}=>doc!{"$replaceRoot":{"newRoot":expression.serialize_for_plan()?.materialize(crate::expression::MAX_RESULT_BYTES)?}},
                Transform::DocumentsArray(projection)=>doc!{"$project":projection.explain_pipeline()?},
                Transform::DocumentsRoot=>doc!{"$replaceRoot":{"newRoot":"$_tempDocumentsField"}},
            },
            Stage::Unpack(u)=>u.explain()?,
            Stage::MeasurementDistance(d)=>d.explain(),
            Stage::Unwind(u)=>u.explain(),
            Stage::Sample(sort)=>doc!{"$sample":{"size":sort.as_ref().and_then(|s| s.top).unwrap_or(0) as i64}},
            Stage::Skip(n)=>doc!{"$skip":*n as i64},
            Stage::Limit(n)=>doc!{"$limit":*n as i64},
            Stage::Sort(sort)=>{
                let mut spec = doc!{"sortKey":sort.diagnostic_pattern()};
                if let Some(top)=sort.top {spec.insert("limit",top as i64);}
                doc!{"$sort":spec}
            }
            Stage::LookupCache|Stage::GeoNear(_)=>return Err(Error::unsupported("explain for this aggregation source is not implemented")),
        })).collect()
    }
}
