//! Plan and measure text-index searches. Counts belong to individual term
//! seeks, deduplication, text verification, residual filters and pagination.
//! Explain never advances an application cursor or records index usage.
use super::*;
use crate::explain::{Execution, Request, Verbosity};
use crate::text_search::Scan as TextScan;
use bson::{doc, Bson};
use std::time::Instant;

struct TextPlan<'a> {
    index: &'a Index,
    query: &'a Query,
    prefix: Document,
    residual: Query,
    terms: usize,
    scored: bool,
}

struct Plan<'a> {
    source: TextPlan<'a>,
    projection: &'a Projection,
    fields: Option<&'a Document>,
    sort: Option<&'a Sort>,
    sort_pattern: Document,
    before_sort: bool,
    return_key: bool,
    skip: usize,
    limit: Option<usize>,
}

#[derive(Default)]
struct Run {
    read: usize,
    candidates: usize,
    matched: usize,
    filtered: usize,
    sorted: usize,
    returned: usize,
    sort_bytes: usize,
    spills: i64,
    spilled_bytes: i64,
    exhausted: bool,
    elapsed_ms: i64,
}

fn number(count: usize) -> Bson {
    i32::try_from(count).map_or_else(|_| Bson::Int64(count as i64), Bson::Int32)
}

pub(crate) fn needs_score(value: &Bson) -> bool {
    match value {
        Bson::Document(spec)
            if spec.len() == 1
                && (spec.contains_key("$literal") || spec.contains_key("$const")) =>
        {
            false
        }
        Bson::Document(spec) => {
            spec.get_str("$meta") == Ok("textScore") || spec.values().any(needs_score)
        }
        Bson::Array(values) => values.iter().any(needs_score),
        _ => false,
    }
}

impl Cursor {
    pub(super) fn explain_text(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        request: &Request,
        namespace: &str,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<Document> {
        let started = Instant::now();
        if !self.query.text_alternatives().is_empty() {
            return crate::aggregate::TextFind {
                index: self.index.as_ref().unwrap().clone(),
                scan: *self.text.take().unwrap(),
                query: self.query.clone(),
                projection: self.projection.clone(),
                allow_disk: self.allow_disk,
                return_key: self.return_key,
                skip: skip as u64,
                limit: limit.map(|n| n as u64),
            }
            .explain(tx, namespace.split_once('.').unwrap(), request);
        }
        let index = self.index.as_ref().expect("resolved text index");
        let scan = self.text.as_deref_mut().expect("text scan");
        let fields = request
            .command
            .get_document("projection")
            .ok()
            .filter(|p| !p.is_empty());
        let sort = self.sort.as_ref();
        let scored = fields.is_some_and(|p| p.values().any(needs_score))
            || sort.is_some_and(Sort::has_text_score);
        let before_sort = fields.is_some()
            && !self.return_key
            && limit.is_none()
            && !scored
            && sort.is_some_and(|sort| self.projection.can_project_before_sort(&sort.fields));
        let mut sort_pattern = Document::new();
        if let Ok(spec) = request.command.get_document("sort") {
            for (i, (key, value)) in spec.iter().enumerate() {
                if needs_score(value) {
                    sort_pattern.insert(format!("$computed{i}"), value.clone());
                } else {
                    sort_pattern.insert(
                        key,
                        if crate::sort::ascending(key, value)? {
                            1
                        } else {
                            -1
                        },
                    );
                }
            }
        }
        let plan = Plan {
            source: TextPlan::new(index, &self.query, scan, scored)?,
            projection: &self.projection,
            fields,
            sort,
            sort_pattern,
            before_sort,
            return_key: self.return_key,
            skip,
            limit,
        };
        let mut result = doc! {"explainVersion":"1", "queryPlanner": {
            "namespace":namespace, "parsedQuery":if self.query.trivially_false() { doc! {"$alwaysFalse":1} } else { self.query.explain_secondary_parsed()? },
            "indexFilterSet":false, "optimizationTimeMillis":started.elapsed().as_millis() as i64,
            "winningPlan":plan.tree(scan, None)?, "rejectedPlans":[]
        }};
        if request.verbosity != Verbosity::QueryPlanner {
            let (database, collection) = namespace.split_once('.').expect("qualified namespace");
            let mut run = Run::default();
            let execution = Execution::new();
            scan.begin_profile();
            let start = Instant::now();
            let failure = plan
                .execute(
                    tx,
                    (database, collection),
                    scan,
                    &mut run,
                    request,
                    self.allow_disk,
                )
                .err();
            run.elapsed_ms = start.elapsed().as_millis() as i64;
            run.spills = execution.counters().sort_spills;
            run.spilled_bytes = execution.counters().sort_spilled_bytes;
            let mut stats = doc! {
                "executionSuccess":failure.is_none(),
                "nReturned":number(run.returned),
                "executionTimeMillis":run.elapsed_ms,
                "totalKeysExamined":number(scan.profile().iter().map(|s| s.keys).sum()),
                "totalDocsExamined":number(plan.source.documents(&run)),
                "executionStages":plan.tree(scan, Some(&run))?,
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

fn stage_builder(
    run: Option<&Run>,
) -> impl Fn(&str, Option<Document>, usize, usize, bool) -> Document + '_ {
    let execution = run.is_some();
    let elapsed_ms = run.map_or(0, |r| r.elapsed_ms);
    move |name: &str, filter: Option<Document>, input: usize, returned: usize, eof: bool| {
        let mut stage = doc! {"stage":name};
        if let Some(filter) = filter {
            stage.insert("filter", filter);
        }
        if execution {
            stage.extend(doc! {
                "nReturned":number(returned), "executionTimeMillisEstimate":elapsed_ms,
                "works":number(input + usize::from(eof)), "advanced":number(returned),
                "needTime":number(input.saturating_sub(returned)),
                "needYield":0, "saveState":0, "restoreState":0, "isEOF":i32::from(eof),
            });
        }
        stage
    }
}

impl<'a> TextPlan<'a> {
    fn new(index: &'a Index, query: &'a Query, scan: &TextScan, scored: bool) -> Result<Self> {
        if !query.text_alternatives().is_empty() {
            return Err(Error::unsupported(
                "explain for alternate text branches is not implemented",
            ));
        }
        let pattern = index.spec.get_document("key").expect("text index key");
        let prefix: Document = pattern
            .keys()
            .cloned()
            .zip(query.text_prefix(&index.spec)?.unwrap_or_default())
            .collect();
        let mut residual = query.text_residual(&prefix);
        if let Some((bounds, _)) = scan.suffix() {
            residual = residual.secondary_residual(bounds)?;
        }
        residual = residual.without_partial_guarantees(&index.spec)?;
        residual.simplify_explain_residual();
        residual.order_secondary_explain_filter(Some(&[]));
        Ok(Self {
            index,
            query,
            prefix,
            residual,
            scored,
            terms: scan.num_terms(),
        })
    }

    fn documents(&self, run: &Run) -> usize {
        run.read
            + if self.residual.match_all() {
                0
            } else {
                run.matched
            }
    }

    fn visit(
        &self,
        tx: &mut DocumentTransaction<'_>,
        namespace: (&str, &str),
        scan: &mut TextScan,
        run: &mut Run,
        deadline: Option<Instant>,
        mut output: impl FnMut(&mut DocumentTransaction<'_>, Document, f64, &mut Run) -> Result<bool>,
    ) -> Result<()> {
        let mut full = false;
        loop {
            crate::read_metadata::check_deadline(deadline)?;
            let Some((_, document)) = scan.next(tx, namespace.0, namespace.1, self.index)? else {
                run.exhausted = !full;
                break;
            };
            run.read += 1;
            // TEXT_OR reads the union of all term postings before releasing
            // its first score. A limit above that stage only stops verification.
            if full {
                continue;
            }
            run.candidates += 1;
            let Some(score) = self.query.text_score(&document)? else {
                continue;
            };
            run.matched += 1;
            if !self.residual.matches(&document)? {
                continue;
            }
            run.filtered += 1;
            if !output(tx, document, score, run)? {
                if !self.scored {
                    break;
                }
                full = true;
            }
        }
        Ok(())
    }

    fn tree(&self, scan: &TextScan, run: Option<&Run>) -> Result<Document> {
        let stats = Run::default();
        let r = run.unwrap_or(&stats);
        let execution = run.is_some();
        let key_filter = scan
            .suffix()
            .map(|(_, q)| q.explain_ordered_filter())
            .transpose()?;
        let at_leaf = self.terms == 1 && !self.scored;
        let spec = &self.index.spec;
        let name = spec.get_str("name").expect("text index name");
        let multikey = crate::write_scan::multikey(self.index);
        let mut probes = Vec::new();
        let mut entries = 0;
        for pos in 0..self.terms {
            let mut stage = doc! {"stage":"IXSCAN"};
            if let Some(filter) = key_filter.as_ref().filter(|_| at_leaf) {
                stage.insert("filter", filter.clone());
            }
            if let Some(read) = scan.profile().get(pos) {
                entries += read.work.advanced as usize;
                read.work.append(&mut stage);
                let n = if at_leaf {
                    r.read
                } else {
                    read.work.advanced as usize
                };
                stage.insert("nReturned", number(n));
                stage.insert("advanced", number(n));
                stage.insert(
                    "needTime",
                    number(read.work.need_time as usize + read.work.advanced as usize - n),
                );
            }
            stage.extend(doc! {
                "keyPattern":spec.get_document("key").expect("text index key").clone(),
                "indexName":name, "isMultiKey":multikey,
                "isUnique":spec.get_bool("unique").unwrap_or(false),
                "isSparse":spec.get_bool("sparse").unwrap_or(false),
                "isPartial":spec.contains_key("partialFilterExpression"),
                "indexVersion":spec.get_i32("v").unwrap_or(2),
                "direction":"backward", "indexBounds":{},
            });
            if let Some(read) = scan.profile().get(pos) {
                stage.extend(doc! {
                    "keysExamined": number(read.keys), "seeks":number(read.seeks),
                    "dupsTested": number(if multikey {read.keys} else {0}), "dupsDropped":0,
                });
            }
            if pos == 0 {
                // Each term repeats the same IXSCAN description. Bound the
                // expansion before allocating a copy for every search term.
                let bytes = crate::codec::encode_reply(&stage)?.len();
                if bytes.saturating_mul(self.terms) > crate::MAX_BSON_BYTES + 32 * 1024 {
                    return Err(Error::new(
                        10334,
                        "BSONObjectTooLarge",
                        "text explain plan exceeds the BSON reply size limit",
                    ));
                }
            }
            probes.push(stage);
        }
        let stage = stage_builder(run);
        if probes.is_empty() {
            probes.push(stage("EOF", None, 0, 0, true));
        }
        let mut child = if self.scored || probes.len() > 1 {
            let mut source = if self.scored {
                let mut source = stage(
                    "TEXT_OR",
                    key_filter,
                    entries + r.candidates,
                    r.candidates,
                    r.exhausted,
                );
                if execution {
                    source.insert("docsExamined", number(r.read));
                }
                source
            } else {
                let mut source = stage("OR", key_filter, entries, r.candidates, r.exhausted);
                if execution {
                    source.insert("dupsTested", number(entries));
                    source.insert("dupsDropped", number(scan.duplicates()));
                }
                source
            };
            if probes.len() == 1 {
                source.insert("inputStage", probes.remove(0));
            } else {
                source.insert("inputStages", probes);
            }
            source
        } else {
            probes.remove(0)
        };
        if !self.scored {
            let mut fetch = stage("FETCH", None, r.candidates, r.candidates, r.exhausted);
            if execution {
                fetch.insert("docsExamined", number(r.read));
                fetch.insert("alreadyHasObj", 0);
            }
            fetch.insert("inputStage", child);
            child = fetch;
        }
        let mut text = stage("TEXT_MATCH", None, r.candidates, r.matched, r.exhausted);
        text.extend(doc! {
            "indexPrefix":self.prefix.clone(), "indexName":name,
            "parsedTextQuery":self.query.text().expect("text query").parsed_terms()?,
            "textIndexVersion":spec.get_i32("textIndexVersion").unwrap_or(3),
        });
        if execution {
            text.insert("docsRejected", number(r.candidates - r.matched));
        }
        text.insert("inputStage", child);
        child = text;
        if !self.residual.match_all() {
            let mut fetch = stage(
                "FETCH",
                Some(self.residual.explain_ordered_filter()?),
                r.matched,
                r.filtered,
                r.exhausted,
            );
            if execution {
                fetch.insert("docsExamined", number(r.matched));
                fetch.insert("alreadyHasObj", number(r.matched));
            }
            fetch.insert("inputStage", child);
            child = fetch;
        }

        Ok(child)
    }
}

impl Plan<'_> {
    fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        namespace: (&str, &str),
        scan: &mut TextScan,
        run: &mut Run,
        request: &Request,
        allow_disk: bool,
    ) -> Result<()> {
        let top = self.limit.and_then(|limit| limit.checked_add(self.skip));
        let mut sorter = self
            .sort
            .map(|sort| Sorter::new(sort.clone(), allow_disk, top));
        let mut skip = self.skip;
        self.source.visit(
            tx,
            namespace,
            scan,
            run,
            request.deadline,
            |_, document, score, run| {
                if let Some(sorter) = &mut sorter {
                    let doc = if self.before_sort {
                        self.projection.apply_with_score(
                            document,
                            self.source.query,
                            Some(score),
                        )?
                    } else {
                        document
                    };
                    run.sort_bytes = run
                        .sort_bytes
                        .saturating_add(crate::codec::encode(&doc)?.len());
                    sorter.push_text(doc, Some(score))?;
                    return Ok(true);
                }
                if skip > 0 {
                    skip -= 1;
                    return Ok(true);
                }
                if !self.return_key {
                    self.projection
                        .apply_with_score(document, self.source.query, Some(score))?;
                }
                run.returned += 1;
                Ok(self.limit != Some(run.returned))
            },
        )?;
        if let Some(sorter) = sorter {
            let mut rows = sorter.finish()?;
            while let Some(doc) = rows.next()? {
                crate::read_metadata::check_deadline(request.deadline)?;
                run.sorted += 1;
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if !self.before_sort && !self.return_key {
                    self.projection.apply(doc, self.source.query)?;
                }
                run.returned += 1;
            }
        }
        Ok(())
    }

    fn tree(&self, scan: &TextScan, run: Option<&Run>) -> Result<Document> {
        let stats = Run::default();
        let r = run.unwrap_or(&stats);
        let execution = run.is_some();
        if self.source.query.trivially_false() {
            let mut stage = doc! {"isCached":false, "stage":"EOF"};
            if execution {
                stage.extend(doc! {"nReturned":0, "executionTimeMillisEstimate":r.elapsed_ms,
                    "works":1,"advanced":0,"needTime":0,"needYield":0,"saveState":0,"restoreState":0,"isEOF":1});
            }
            return Ok(stage);
        }
        let stage = stage_builder(run);
        let mut child = self.source.tree(scan, run)?;
        let project = |child: Document, n: usize| {
            if self.return_key {
                let mut output = stage("RETURN_KEY", None, n, n, r.exhausted);
                output.insert("inputStage", child);
                return output;
            }
            let Some(fields) = self.fields else {
                return child;
            };
            let kind = if self.projection.explain_simple() {
                "PROJECTION_SIMPLE"
            } else {
                "PROJECTION_DEFAULT"
            };
            let mut projection = stage(kind, None, n, n, r.exhausted);
            projection.insert("transformBy", fields.clone());
            projection.insert("inputStage", child);
            projection
        };
        if self.before_sort {
            child = project(child, r.filtered);
        }
        if self.sort.is_some() {
            let mut sort = stage("SORT", None, r.filtered + r.sorted, r.sorted, r.exhausted);
            sort.insert("sortPattern", self.sort_pattern.clone());
            sort.insert("memLimit", number(crate::sort::MEMORY_LIMIT));
            if let Some(top) = self.limit.and_then(|v| v.checked_add(self.skip)) {
                sort.insert("limitAmount", number(top));
            }
            sort.insert(
                "type",
                if self.source.scored || self.return_key {
                    "default"
                } else {
                    "simple"
                },
            );
            if execution {
                sort.insert("totalDataSizeSorted", number(r.sort_bytes));
                sort.insert("usedDisk", r.spills > 0);
                sort.insert("spills", number(r.spills as usize));
                sort.insert("spilledDataStorageSize", r.spilled_bytes);
            }
            sort.insert("inputStage", child);
            child = sort;
        }
        if self.skip > 0 {
            let input = if self.sort.is_some() {
                r.sorted
            } else {
                r.filtered
            };
            let mut skip = stage("SKIP", None, input, r.returned, r.exhausted);
            skip.insert("skipAmount", number(self.skip));
            skip.insert("inputStage", child);
            child = skip;
        }
        if !self.before_sort {
            child = project(child, r.returned);
        }
        if let Some(count) = self.limit.filter(|_| self.sort.is_none()) {
            let mut limit = stage(
                "LIMIT",
                None,
                r.returned,
                r.returned,
                r.exhausted || r.returned == count,
            );
            limit.insert("limitAmount", number(count));
            limit.insert("inputStage", child);
            child = limit;
        }
        let mut root = doc! {"isCached":false};
        root.extend(child);
        Ok(root)
    }
}

/// The aggregation cursor owns the index and seeks until its consumer stops.
/// Keep the measured plan separate from the logical plan used for planning.
pub(crate) struct TextInput {
    index: Index,
    scan: TextScan,
    pub(crate) scored: bool,
    native: bool,
    deadline: Option<Instant>,
    logical: Document,
    execution: Option<Document>,
}

impl TextInput {
    pub(crate) fn new(
        index: Index,
        scan: TextScan,
        query: &Query,
        scored: bool,
        native: bool,
        deadline: Option<Instant>,
    ) -> Result<Self> {
        let logical = TextPlan::new(&index, query, &scan, scored)?.tree(&scan, None)?;
        Ok(Self {
            index,
            scan,
            scored,
            native,
            deadline,
            logical,
            execution: None,
        })
    }

    pub(crate) fn access(&self, tx: &mut DocumentTransaction<'_>, database: &str) {
        tx.index_access(database, self.index.id)
    }

    pub(crate) fn render(&self, execution: bool) -> Document {
        if execution {
            if let Some(tree) = &self.execution {
                return tree.clone();
            }
        }
        self.logical.clone()
    }

    pub(crate) fn visit(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: &Query,
        stats: &mut crate::explain::read::Stats,
        mut output: impl FnMut(&mut DocumentTransaction<'_>, Document, f64) -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        let plan = TextPlan::new(&self.index, query, &self.scan, self.scored)?;
        self.scan.begin_profile();
        let mut run = Run::default();
        let result = plan.visit(
            tx,
            ns,
            &mut self.scan,
            &mut run,
            self.deadline,
            |storage, doc, score, _| output(storage, doc, score),
        );
        stats.ms = start.elapsed().as_millis() as u64;
        run.elapsed_ms = stats.ms as i64;
        stats.stopped = !run.exhausted;
        // Native predicates reuse the fetched document. The classic
        // executor counts the additional FETCH above TEXT_MATCH too.
        stats.docs = if self.native {
            run.read
        } else {
            plan.documents(&run)
        } as u64;
        stats.matched = run.filtered as u64;
        stats.checks = run.matched as u64;
        stats.visited = run.candidates as u64;
        stats.duplicates = self.scan.duplicates() as u64;
        for entry in self.scan.profile() {
            stats.keys += entry.keys as u64;
            stats.seeks += entry.seeks as u64;
            stats.branches.push(crate::explain::read::Stats {
                keys: entry.keys as u64,
                seeks: entry.seeks as u64,
                visited: entry.work.advanced as u64,
                stopped: !entry.work.eof,
                ..Default::default()
            });
        }
        stats.works = stats.keys + stats.visited;
        self.execution = Some(plan.tree(&self.scan, Some(&run))?);
        result
    }
}
