//! Execute secondary scans and merges one work step at a time for explain.
//! The reported stages drive the scan, filters, projection and pagination.
use super::*;
use crate::explain::{read::number, Request, Response, Verbosity};
use crate::explain_work::Stats;
use crate::storage::RecordRef;
use bson::{doc, Bson};
use std::time::Instant;

enum Row {
    Index(Vec<u8>, RecordRef),
    Document(Document),
}

enum Kind {
    Index,
    Merge,
    Fetch(Box<Query>),
    Skip(usize),
    Covered,
    Project,
    Limit(usize),
    Eof,
}

struct Stage {
    kind: Kind,
    specification: Document,
    child: Option<Box<Stage>>,
    stats: Stats,
    branches: Vec<Document>,
}

impl Stage {
    fn new(kind: Kind, specification: Document, child: Option<Self>) -> Self {
        Self {
            kind,
            specification,
            child: child.map(Box::new),
            stats: Stats::default(),
            branches: Vec::new(),
        }
    }

    fn wrap(self, kind: Kind, specification: Document) -> Self {
        Self::new(kind, specification, Some(self))
    }

    fn work(&mut self, cursor: &mut Cursor, tx: &mut DocumentTransaction<'_>) -> Result<Step<Row>> {
        let started = Instant::now();
        let result = self.step(cursor, tx);
        let eof = match self.kind {
            Kind::Index => cursor.scan.as_ref().is_some_and(Scan::exhausted),
            Kind::Merge => cursor
                .merge
                .as_ref()
                .is_some_and(crate::secondary_merge::Merge::exhausted),
            Kind::Limit(0) | Kind::Eof => true,
            _ => self.child.as_ref().is_some_and(|child| child.stats.eof),
        };
        self.stats.record(&result, started.elapsed(), eof);
        result
    }

    fn step(&mut self, cursor: &mut Cursor, tx: &mut DocumentTransaction<'_>) -> Result<Step<Row>> {
        if self.stats.eof && matches!(self.kind, Kind::Fetch(_))
            || matches!(self.kind, Kind::Eof | Kind::Limit(0))
        {
            return Ok(Step::Eof);
        }
        if matches!(self.kind, Kind::Index | Kind::Merge) {
            let index = cursor.index.as_ref().expect("resolved explain index");
            let step = if matches!(self.kind, Kind::Merge) {
                cursor
                    .merge
                    .as_mut()
                    .expect("resolved explain merge")
                    .work(tx, index)?
            } else {
                cursor.scan.as_mut().expect("resolved explain scan").work(
                    tx,
                    index,
                    &mut cursor.positions,
                )?
            };
            return Ok(match step {
                Step::Advanced((key, record)) => Step::Advanced(Row::Index(key, record)),
                Step::NeedTime => Step::NeedTime,
                Step::Eof => Step::Eof,
            });
        }
        let row = match self.child.as_mut().expect("stage input").work(cursor, tx)? {
            Step::Advanced(row) => row,
            Step::NeedTime => return Ok(Step::NeedTime),
            Step::Eof => return Ok(Step::Eof),
        };
        Ok(match &mut self.kind {
            Kind::Fetch(query) => {
                let Row::Index(key, record) = row else {
                    unreachable!("FETCH index input")
                };
                let index = cursor.index.as_ref().expect("resolved explain index");
                let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                    return Ok(Step::NeedTime);
                };
                self.stats.documents += 1;
                crate::explain::examined_document(false);
                if query.matches(&document)? {
                    Step::Advanced(Row::Document(document))
                } else {
                    Step::NeedTime
                }
            }
            Kind::Skip(remaining) if *remaining != 0 => {
                *remaining -= 1;
                Step::NeedTime
            }
            // Explain consumes a count. A covered projection never needs
            // to fetch the document or decode its selected key values.
            Kind::Skip(_) | Kind::Covered => Step::Advanced(row),
            Kind::Project => {
                let Row::Document(document) = row else {
                    unreachable!("projection document input")
                };
                Step::Advanced(Row::Document(
                    cursor.projection.apply(document, &cursor.query)?,
                ))
            }
            Kind::Limit(remaining) => {
                *remaining -= 1;
                Step::Advanced(row)
            }
            Kind::Index | Kind::Merge | Kind::Eof => unreachable!("leaf stage handled above"),
        })
    }

    fn document(&self, cursor: &Cursor, execution: bool) -> Document {
        fn describe(spec: &Document, work: Option<&Stats>) -> Document {
            let mut fields = spec.clone();
            let mut doc = doc! {"stage":fields.remove("stage").unwrap()};
            if let Some(filter) = fields.remove("filter") {
                doc.insert("filter", filter);
            }
            if let Some(work) = work {
                work.append(&mut doc);
            }
            doc.extend(fields);
            doc
        }
        let mut result = describe(&self.specification, execution.then_some(&self.stats));
        if execution {
            match self.kind {
                Kind::Index => {
                    let stats = &cursor.scan.as_ref().expect("explain scan").stats;
                    result.insert("keysExamined", number(stats.keys as u64));
                    result.insert("seeks", number(stats.seeks as u64));
                    result.insert("dupsTested", number(stats.duplicate_checks as u64));
                    result.insert("dupsDropped", number(stats.duplicates as u64));
                }
                Kind::Merge => {
                    let (checks, dropped) = cursor
                        .merge
                        .as_ref()
                        .expect("explain merge")
                        .duplicate_counts();
                    result.insert("dupsTested", number(checks as u64));
                    result.insert("dupsDropped", number(dropped as u64));
                }
                Kind::Fetch(_) => {
                    result.insert("docsExamined", number(self.stats.documents as u64));
                    result.insert("alreadyHasObj", 0);
                }
                _ => (),
            }
        }
        if matches!(self.kind, Kind::Merge) {
            let merge = cursor.merge.as_ref().expect("explain merge");
            let branches: Vec<Bson> = self
                .branches
                .iter()
                .zip(merge.branches())
                .map(|(specification, (scan, work))| {
                    let mut branch = describe(specification, execution.then_some(work));
                    if execution {
                        branch.insert("keysExamined", number(scan.stats.keys as u64));
                        branch.insert("seeks", number(scan.stats.seeks as u64));
                        branch.insert("dupsTested", number(scan.stats.duplicate_checks as u64));
                        branch.insert("dupsDropped", number(scan.stats.duplicates as u64));
                    }
                    Bson::Document(branch)
                })
                .collect();
            result.insert("inputStages", branches);
        }
        if let Some(child) = &self.child {
            result.insert("inputStage", child.document(cursor, execution));
        }
        result
    }
}

impl Cursor {
    fn explain_index_specification(
        &self,
        bounds: &crate::secondary_bounds::Plan,
        reverse: bool,
    ) -> Result<Document> {
        let index = self.index.as_ref().expect("resolved explain index");
        let mut specification = doc! {"stage": "IXSCAN"};
        specification.extend(crate::explain::read::index_fields(
            &index.spec,
            Some(index),
            false,
            self.query.explain_secondary_bounds(bounds, reverse)?,
        )?);
        if reverse {
            specification.insert("direction", "backward");
        }
        Ok(specification)
    }

    fn explain_plan(
        &self,
        skip: usize,
        limit: Option<usize>,
        projection: Option<&Document>,
    ) -> Result<Stage> {
        if self.plan_eof {
            return Ok(Stage::new(Kind::Eof, doc! {"stage":"EOF"}, None));
        }
        if self.sort.is_some() || self.trial.is_some() {
            return Err(Error::unsupported(
                "explain for trial or blocking-sort secondary plans is not implemented",
            ));
        }
        let index = self.index.as_ref().expect("resolved explain index");
        let bounded = self
            .query
            .secondary_index_bounds(index, 0)?
            .bounds
            .is_some();
        let mut indexed = Vec::new();
        if bounded {
            for (position, field) in self.bounds.components.iter().enumerate() {
                if self
                    .query
                    .secondary_index_bounds(index, position)?
                    .bounds
                    .is_some()
                {
                    indexed.push(field.name.clone());
                }
            }
        }
        let mut residual = if self.query.distinct_secondary_exact(&self.bounds, index)? {
            Query::parse(&Document::new())?
        } else {
            self.query.secondary_residual(&self.bounds)?
        };
        if bounded {
            residual = residual.without_partial_guarantees(&index.spec)?;
        }
        residual.simplify_explain_residual();
        residual.order_secondary_explain_filter(bounded.then_some(indexed.as_slice()));
        let filter = residual.explain_index_filter(&self.bounds, false)?;
        let skip_before_fetch = residual.match_all();
        let mut plan = if let Some(merge) = &self.merge {
            let mut stage = Stage::new(
                Kind::Merge,
                doc! {"stage":"SORT_MERGE", "sortPattern":merge.sort_pattern().clone()},
                None,
            );
            stage.branches = merge
                .branches()
                .map(|(scan, _)| self.explain_index_specification(&scan.plan, merge.reverse()))
                .collect::<Result<Vec<_>>>()?;
            stage
        } else {
            Stage::new(
                Kind::Index,
                self.explain_index_specification(&self.bounds, self.reverse)?,
                None,
            )
        };
        if skip != 0 && skip_before_fetch {
            plan = plan.wrap(
                Kind::Skip(skip),
                doc! {"stage":"SKIP", "skipAmount":number(skip as u64)},
            );
        }
        let covered = projection.is_some()
            && skip_before_fetch
            && !index.dedup()
            && index.wildcard.is_none()
            && !index.spec.contains_key("collation")
            && self.projection.inclusion()
            && self.projection.explain_simple()
            && crate::explain::read::covers_fields(
                index.spec.get_document("key").expect("index pattern"),
                &self.projection.explain_pipeline()?,
            );
        if !covered {
            let mut fetch = doc! {"stage":"FETCH"};
            if !filter.is_empty() {
                fetch.insert("filter", filter);
            }
            plan = plan.wrap(Kind::Fetch(Box::new(residual)), fetch);
        }
        if skip != 0 && !skip_before_fetch {
            plan = plan.wrap(
                Kind::Skip(skip),
                doc! {"stage":"SKIP", "skipAmount":number(skip as u64)},
            );
        }
        if let Some(projection) = projection {
            let stage = if covered {
                "PROJECTION_COVERED"
            } else if self.projection.explain_simple() {
                "PROJECTION_SIMPLE"
            } else {
                "PROJECTION_DEFAULT"
            };
            plan = plan.wrap(
                if covered {
                    Kind::Covered
                } else {
                    Kind::Project
                },
                doc! {"stage":stage, "transformBy":projection.clone()},
            );
        }
        if let Some(limit) = limit {
            plan = plan.wrap(
                Kind::Limit(limit),
                doc! {"stage":"LIMIT", "limitAmount":number(limit as u64)},
            );
        }
        Ok(plan)
    }

    pub fn explain(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        request: &Request,
        namespace: (&str, &str),
        skip: usize,
        limit: Option<usize>,
    ) -> Result<Document> {
        let started = Instant::now();
        if self.query.near().is_some()
            || self.text.is_some() && !self.query.text_alternatives().is_empty()
        {
            return crate::aggregate::SearchFind {
                index: self.index.as_ref().unwrap().clone(),
                text: self.text.take(),
                query: self.query.clone(),
                projection: self.projection.clone(),
                allow_disk: self.allow_disk,
                return_key: self.return_key,
                skip: skip as u64,
                limit: limit.map(|n| n as u64),
            }
            .explain(tx, namespace, request);
        }
        if self.text.is_some() {
            return self.explain_text(
                tx,
                request,
                &format!("{}.{}", namespace.0, namespace.1),
                skip,
                limit,
            );
        }
        let projection = request
            .command
            .get_document("projection")
            .ok()
            .filter(|value| !value.is_empty());
        if !self.plan_eof
            && self.trial.is_none()
            && self.merge.is_none()
            && crate::aggregate::FindScan::supports(&request.command, &self.projection)
        {
            let index = self.index.as_ref().expect("resolved explain index");
            if index.wildcard.is_none()
                && !index.spec.contains_key("partialFilterExpression")
                && (self.sort.is_some()
                    || (!self.reverse
                        && self
                            .query
                            .secondary_key_check(&self.bounds, index)?
                            .is_some()))
            {
                return crate::aggregate::FindScan {
                    query: &self.query,
                    projection: &self.projection,
                    path: crate::aggregate::FindPath::Secondary(index),
                    filtered: false,
                    allow_disk: self.allow_disk,
                    skip,
                    limit,
                }
                .explain(tx, namespace, request);
            }
        }
        let mut plan = self.explain_plan(skip, limit, projection)?;
        let mut winning = doc! {"isCached":false};
        winning.extend(plan.document(self, false));
        let mut reply = Response::plan(
            request,
            namespace,
            Some(self.query.explain_secondary_parsed()?),
            false,
            started,
            winning,
        );
        if request.verbosity != Verbosity::QueryPlanner {
            let execution = crate::explain::Execution::new();
            let started = Instant::now();
            let mut failure = None;
            loop {
                crate::read_metadata::check_deadline(request.deadline)?;
                match plan.work(self, tx) {
                    Ok(Step::Eof) => break,
                    Ok(_) => (),
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            let mut stages = doc! {"isCached":false};
            stages.extend(plan.document(self, true));
            let reads = crate::explain::read::Stats {
                ms: started.elapsed().as_millis() as u64,
                keys: (self.scan.as_ref().map_or(0, |scan| scan.stats.keys)
                    + self.merge.as_ref().map_or(0, |merge| {
                        merge
                            .branches()
                            .map(|(scan, _)| scan.stats.keys)
                            .sum::<usize>()
                    })) as u64,
                docs: execution.counters().documents as u64,
                ..Default::default()
            };
            reply.execution(&reads, plan.stats.advanced as u64, stages, failure);
        }
        Ok(reply.finish())
    }
}
