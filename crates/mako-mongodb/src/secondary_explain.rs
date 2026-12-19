//! Execute secondary scans and merges one work step at a time for explain.
//! The reported stages drive the scan, filters, projection and pagination.
use super::*;
use crate::explain::{Request, Verbosity};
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
            Kind::Skip(_) => Step::Advanced(row),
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
        let mut result = self.specification.clone();
        if execution {
            self.stats.append(&mut result);
            match self.kind {
                Kind::Index => {
                    let stats = &cursor.scan.as_ref().expect("explain scan").stats;
                    result.insert("keysExamined", stats.keys as i64);
                    result.insert("seeks", stats.seeks as i64);
                    result.insert("dupsTested", stats.duplicate_checks as i64);
                    result.insert("dupsDropped", stats.duplicates as i64);
                }
                Kind::Merge => {
                    let (checks, dropped) = cursor
                        .merge
                        .as_ref()
                        .expect("explain merge")
                        .duplicate_counts();
                    result.insert("dupsTested", checks);
                    result.insert("dupsDropped", dropped);
                }
                Kind::Fetch(_) => {
                    result.insert("docsExamined", self.stats.documents);
                    result.insert("alreadyHasObj", 0i64);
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
                    let mut branch = specification.clone();
                    if execution {
                        work.append(&mut branch);
                        branch.insert("keysExamined", scan.stats.keys as i64);
                        branch.insert("seeks", scan.stats.seeks as i64);
                        branch.insert("dupsTested", scan.stats.duplicate_checks as i64);
                        branch.insert("dupsDropped", scan.stats.duplicates as i64);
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
        let multikey_paths = index.paths.as_ref().ok_or_else(|| {
            Error::unsupported("explain requires recorded secondary multikey paths")
        })?;
        let key = index
            .spec
            .get_document("key")
            .expect("normalized index key");
        let mut specification = doc! {
            "stage":"IXSCAN", "keyPattern":key.clone(),
            "indexName":index.spec.get_str("name").expect("normalized index name"),
            "isMultiKey":self.dedup,
            "isUnique":index.spec.get_bool("unique").unwrap_or(false),
            "isSparse":index.spec.get_bool("sparse").unwrap_or(false),
            "isPartial":index.spec.contains_key("partialFilterExpression"),
            "indexVersion":index.spec.get_i32("v").unwrap_or(2),
            "direction":if reverse {"backward"} else {"forward"},
            "indexBounds":self.query.explain_secondary_bounds(bounds, reverse)?,
        };
        if !bounds.components.iter().any(|field| field.hashed) {
            let paths: Document = key
                .keys()
                .zip(multikey_paths)
                .map(|(name, offsets)| {
                    let components: Vec<_> = name.split('.').collect();
                    let paths = offsets
                        .iter()
                        .map(|offset| Bson::from(components[..=*offset].join_names(".")))
                        .collect();
                    (name.clone(), Bson::Array(paths))
                })
                .collect();
            specification.insert("multiKeyPaths", paths);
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
        let mut residual = self.query.secondary_residual(&self.bounds)?;
        if self
            .query
            .secondary_index_bounds(index, 0)?
            .bounds
            .is_some()
        {
            residual = residual.without_partial_guarantees(&index.spec)?;
        }
        residual.simplify_explain_residual();
        residual.order_secondary_explain_filter(bounded.then_some(indexed.as_slice()));
        let filter = residual.explain_ordered_filter()?;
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
                doc! {"stage":"SKIP", "skipAmount":skip as i64},
            );
        }
        let mut fetch = doc! {"stage":"FETCH"};
        if !filter.is_empty() {
            fetch.insert("filter", filter);
        }
        plan = plan.wrap(Kind::Fetch(Box::new(residual)), fetch);
        if skip != 0 && !skip_before_fetch {
            plan = plan.wrap(
                Kind::Skip(skip),
                doc! {"stage":"SKIP", "skipAmount":skip as i64},
            );
        }
        if let Some(projection) = projection {
            let stage = if self.projection.explain_simple() {
                "PROJECTION_SIMPLE"
            } else {
                "PROJECTION_DEFAULT"
            };
            plan = plan.wrap(
                Kind::Project,
                doc! {"stage":stage, "transformBy":projection.clone()},
            );
        }
        if let Some(limit) = limit {
            plan = plan.wrap(
                Kind::Limit(limit),
                doc! {"stage":"LIMIT", "limitAmount":limit as i64},
            );
        }
        Ok(plan)
    }

    pub fn explain(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        request: &Request,
        namespace: &str,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<Document> {
        let started = Instant::now();
        if self.text.is_some() {
            return Err(Error::unsupported(
                "explain for text indexes is not implemented",
            ));
        }
        let projection = request
            .command
            .get_document("projection")
            .ok()
            .filter(|value| !value.is_empty());
        let mut plan = self.explain_plan(skip, limit, projection)?;
        let mut winning = plan.document(self, false);
        winning.insert("isCached", false);
        let mut result = doc! {"explainVersion":"1", "queryPlanner": {
            "namespace":namespace, "parsedQuery":self.query.explain_secondary_parsed()?,
            "indexFilterSet":false, "optimizationTimeMillis":started.elapsed().as_millis() as i64,
            "winningPlan":winning, "rejectedPlans":[]
        }};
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
            let mut stages = plan.document(self, true);
            stages.insert("isCached", false);
            stages.insert(
                "executionTimeMillisEstimate",
                started.elapsed().as_millis() as i64,
            );
            let mut stats = doc! {
                "executionSuccess":failure.is_none(), "nReturned":plan.stats.advanced,
                "executionTimeMillis":started.elapsed().as_millis() as i64,
                "totalKeysExamined":(self.scan.as_ref().map_or(0, |scan| scan.stats.keys) + self.merge.as_ref().map_or(0, |merge| merge.branches().map(|(scan, _)| scan.stats.keys).sum::<usize>())) as i64,
                "totalDocsExamined":execution.counters().documents, "executionStages":stages,
            };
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
