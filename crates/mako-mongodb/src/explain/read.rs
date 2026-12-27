//! Read stages shared by explanations that consume a stream of records or
//! index entries. Planning never opens a cursor or publishes a cache entry.
use crate::{
    clustered::scan::Range,
    error::{Error, Result},
    hint::ScanOrder,
    index_bounds::Bounds,
    index_scan::{self, Step},
    merge_slots::Slots,
    query::Query,
    secondary_bounds,
    secondary_scan::Index,
    storage::{DocumentTransaction, Scan},
};
use bson::{doc, Bson, Document, FieldPath};
use std::time::Instant;

#[path = "read_merge.rs"]
mod merge;

pub(crate) fn number(n: u64) -> Bson {
    i32::try_from(n).map_or_else(|_| Bson::Int64(n as i64), Bson::Int32)
}

#[derive(Clone, Default)]
pub(crate) struct Stats {
    pub branches: Vec<Stats>,
    pub intersection: Option<Box<IntersectionStats>>,
    pub docs: u64,
    pub keys: u64,
    pub matched: u64,
    pub stopped: bool,
    pub visited: u64,
    pub works: u64,
    pub seeks: u64,
    pub point_probes: usize,
    pub checks: u64,
    pub duplicates: u64,
    pub ms: u64,
}

#[derive(Clone)]
pub(crate) struct IntersectionStats {
    pub failed: [u64; 2],
    pub scans: [Stats; 2],
}

/// A storage visitor holds a borrow of the transaction. If an output
/// stage needs the same snapshot for a foreign read, release that borrow
/// between bounded pages. A single large document can occupy its own page.
fn visit_nested(
    tx: &mut DocumentTransaction<'_>,
    (db, name): (&str, &str),
    scan: Scan<'_>,
    mut output: impl FnMut(&mut DocumentTransaction<'_>, &[u8], Document) -> Result<bool>,
) -> Result<()> {
    let mut after = None;
    let mut page = Vec::new();
    loop {
        let scan = Scan {
            order: scan.order,
            bounds: scan.bounds,
            branches: None,
        };
        let mut bytes = 0;
        let done = tx.visit_documents_after(db, name, after.as_deref(), scan, |key, row| {
            let row = Bson::Document(row);
            bytes += key.len() + crate::codec::value_size(&row)?;
            page.push((key.to_vec(), row));
            Ok(page.len() < 101 && bytes < 1024 * 1024)
        })?;
        for (key, row) in page.drain(..) {
            let Bson::Document(row) = row else {
                unreachable!()
            };
            if !output(tx, &key, row)? {
                return Ok(());
            }
            after = Some(key);
        }
        if done {
            return Ok(());
        }
    }
}

#[derive(Default)]
pub(crate) struct Delivery {
    pub skip_keys: u64,
    pub nested: bool,
}

pub(crate) struct Source {
    path: Path,
    filter: Document,
}

enum Path {
    Eof,
    Point(Bson),
    Documents {
        reverse: bool,
        cluster: Option<Box<Range>>,
    },
    Index(Box<Indexed>),
    Search(Box<crate::aggregate::SearchRead>),
    Intersection(Box<Pair>),
}

struct Pair {
    fields: [Document; 2],
    // A missing id represents the primary index on this namespace.
    indexes: [Option<[u8; 12]>; 2],
}

pub(crate) fn intersection_stage(
    fields: &Document,
    right: &Document,
    filter: &Document,
    stats: Option<&Stats>,
) -> Document {
    let empty = Stats::default();
    let s = stats.unwrap_or(&empty);
    let mut node = stage(
        "AND_SORTED",
        &Document::new(),
        stats,
        s.works,
        s.visited,
        !s.stopped,
    );
    let mut fetch = stage("FETCH", filter, stats, s.works, s.matched, !s.stopped);
    let details = s.intersection.as_deref();
    if let Some(data) = details {
        node.extend(
            doc! {"failedAnd_0":number(data.failed[0]),"failedAnd_1":number(data.failed[1])},
        );
        fetch.extend(doc! {"docsExamined":number(s.docs),"alreadyHasObj":0});
    }
    node.insert(
        "inputStages",
        [
            index_stage(fields, false, None, details.map(|d| &d.scans[0])),
            index_stage(right, false, None, details.map(|d| &d.scans[1])),
        ]
        .to_vec(),
    );
    fetch.insert("inputStage", node);
    fetch
}

struct Indexed {
    metadata: Document,
    reverse: bool,
    // A secondary plan carries both logical components and physical spans.
    secondary: Option<(Index, secondary_bounds::Plan)>,
    primary: Bounds,
    point_seeks: Option<Bounds>,
    merge: Option<Box<merge::MergeSource>>,
    fetch: bool,
    // Retain original BSON types for downstream stages. Ordered keys alone
    // cannot reconstruct a covered value's numeric type or representation.
    materialize_key: bool,
    count: bool,
}

pub(crate) fn stage(
    kind: &str,
    filter: &Document,
    stats: Option<&Stats>,
    works: u64,
    returned: u64,
    eof: bool,
) -> Document {
    let mut stage = doc! {"stage":kind};
    if !filter.is_empty() {
        stage.insert("filter", filter);
    }
    if let Some(s) = stats {
        stage.extend(
            doc! {"nReturned":number(returned), "executionTimeMillisEstimate":number(s.ms),
            "works":number(works),"advanced":number(returned),
            "needTime":number(works.saturating_sub(returned + u64::from(eof))),
            "needYield":0,"saveState":0,"restoreState":0,"isEOF":i32::from(eof)},
        );
    }
    stage
}

pub(crate) fn covers_fields(pattern: &Document, fields: &Document) -> bool {
    fields.iter().all(|(key, value)| {
        (key == "_id" && value == &Bson::Boolean(false))
            || (value == &Bson::Boolean(true)
                && pattern
                    .get(key)
                    .is_some_and(|v| !matches!(v, Bson::String(_))))
    })
}

impl Source {
    pub(crate) fn search(input: crate::aggregate::SearchRead) -> Self {
        Self {
            path: Path::Search(Box::new(input)),
            filter: Document::new(),
        }
    }

    pub fn eof() -> Self {
        Self {
            path: Path::Eof,
            filter: Document::new(),
        }
    }
    pub fn point(id: &Bson) -> Self {
        Self {
            path: Path::Point(id.clone()),
            filter: Document::new(),
        }
    }
    pub fn documents(
        query: &Query,
        parsed: &Document,
        reverse: bool,
        clustered: bool,
    ) -> Result<Self> {
        let cluster = if clustered {
            Some(Box::new(Range::from_parsed(parsed)?))
        } else {
            None
        };
        let filter = if let Some(range) = &cluster {
            range.filter.clone()
        } else {
            let mut query = query.clone();
            query.normalize();
            query.order_secondary_explain_filter(None);
            query.explain_ordered_filter()?
        };
        Ok(Self {
            path: Path::Documents { reverse, cluster },
            filter,
        })
    }
    pub fn identifier(query: &Query, bounds: Bounds, count: bool) -> Result<Self> {
        let fetch = !count || !query.count_identifier_exact() && !query.match_all();
        let count = !fetch && bounds.intervals.len() == 1;
        let filter = if fetch {
            query.identifier_residual().explain_filter()?
        } else {
            Document::new()
        };
        let index_bounds = if count {
            query.explain_count_bounds(&bounds, None)?
        } else {
            query
                .explain_identifier_plan(Some(&bounds), false)?
                .get_document("inputStage")
                .unwrap()
                .get_document("indexBounds")
                .unwrap()
                .clone()
        };
        let metadata = index_fields(
            &crate::collation::identifier_spec(),
            None,
            count,
            index_bounds,
        )?;
        Ok(Self {
            path: Path::Index(Box::new(Indexed {
                metadata,
                reverse: false,
                secondary: None,
                primary: bounds,
                point_seeks: None,
                merge: None,
                fetch,
                materialize_key: false,
                count,
            })),
            filter,
        })
    }
    pub fn secondary(query: &Query, index: Index, count: bool) -> Result<Self> {
        let plan = secondary_bounds::Plan::new(&index, query)?;
        Self::secondary_plan(query, index, count, plan)
    }

    pub(crate) fn intersection(query: &Query, indexes: &[Index]) -> Result<Self> {
        let [left, right] = indexes else {
            unreachable!("two equality indexes")
        };
        let fields = |index: &Index| -> Result<Document> {
            let plan = secondary_bounds::Plan::new(index, query)?;
            let bounds = query.explain_secondary_bounds(&plan, false)?;
            index_fields(
                &index.spec,
                (!index.identifier()).then_some(index),
                false,
                bounds,
            )
        };
        let pair = Pair {
            fields: [fields(left)?, fields(right)?],
            indexes: [left, right].map(|index| (!index.identifier()).then_some(index.id)),
        };
        let mut recheck = query.clone();
        recheck.normalize();
        let names = pair.fields.each_ref().map(|fields| {
            fields
                .get_document("keyPattern")
                .unwrap()
                .keys()
                .next()
                .unwrap()
                .clone()
        });
        recheck.order_secondary_explain_filter(Some(&names));
        Ok(Self {
            path: Path::Intersection(Box::new(pair)),
            filter: recheck.explain_ordered_filter()?,
        })
    }

    pub(crate) fn full_index(query: &Query, index: Index) -> Result<Self> {
        let mut source = Self::secondary(&Query::parse(&Document::new())?, index, false)?;
        source.filter = query.explain_secondary_parsed()?;
        Ok(source)
    }

    fn secondary_plan(
        query: &Query,
        index: Index,
        count: bool,
        plan: secondary_bounds::Plan,
    ) -> Result<Self> {
        let counting = count;
        let check = query.secondary_key_check(&plan, &index)?;
        let fetch = !count || (check.is_none() && !query.count_secondary_exact(&plan, &index)?);
        let count = !fetch && check.is_none() && plan.step_single();
        let filter =
            if fetch && check.is_none() && !query.distinct_secondary_exact(&plan, &index)? {
                let mut residual = query.clone();
                residual.normalize();
                let mut residual = residual.secondary_residual(&plan)?;
                residual.simplify_explain_residual();
                residual.order_secondary_explain_filter(None);
                residual.explain_index_filter(&plan, counting)?
            } else {
                Document::new()
            };
        let index_bounds = if count {
            query.explain_count_bounds(&plan.scan, Some(&plan))?
        } else {
            query.explain_secondary_bounds(&plan, false)?
        };
        let mut metadata = index_fields(&index.spec, Some(&index), count, index_bounds)?;
        if let Some(check) = check.filter(|filter| !filter.is_empty()) {
            metadata.insert("filter", check);
        }
        let materialize_key = !fetch && metadata.contains_key("filter");
        Ok(Self {
            path: Path::Index(Box::new(Indexed {
                metadata,
                reverse: false,
                secondary: Some((index, plan)),
                primary: Bounds::empty(),
                point_seeks: None,
                merge: None,
                fetch,
                materialize_key,
                count,
            })),
            filter,
        })
    }

    /// Select the physical direction together with its displayed bounds.
    /// The logical intervals always stay in ascending order.
    pub fn order_index(&mut self, query: &Query, sort: &crate::sort::Sort) -> Result<bool> {
        let Path::Index(index) = &mut self.path else {
            return Ok(false);
        };
        debug_assert!(!index.count);
        let reverse = if let Some((key, plan)) = &index.secondary {
            let Some(reverse) = crate::secondary_scan::index_order(key, sort, plan)? else {
                return Ok(false);
            };
            reverse
        } else if sort.sorts_identifier()
            && (crate::collation::matches_identifier() || index.primary.is_point())
        {
            // A constant needs no reordering. A mismatched collation
            // cannot select an index for the requested sort direction.
            crate::collation::matches_identifier() && !sort.fields[0].1
        } else {
            return Ok(false);
        };
        if reverse {
            let bounds = if let Some((_, plan)) = &index.secondary {
                query.explain_secondary_bounds(plan, true)?
            } else {
                query
                    .explain_identifier_plan(Some(&index.primary), true)?
                    .get_document("inputStage")
                    .unwrap()
                    .get_document("indexBounds")
                    .unwrap()
                    .clone()
            };
            index.reverse = true;
            index.metadata.insert("direction", "backward");
            index.metadata.insert("indexBounds", bounds);
        }
        Ok(true)
    }

    /// Aggregation counts index access when it opens a $cursor stage,
    /// including for a planning-only explain. An optimized query has no
    /// such stage.
    pub(crate) fn cursor_access(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
    ) -> Result<()> {
        match &self.path {
            Path::Point(_) if !tx.record_layout(ns.0, ns.1)?.1 => {
                tx.identifier_access(ns.0, ns.1)?
            }
            Path::Intersection(pair) => {
                for id in &pair.indexes {
                    if let Some(id) = id {
                        tx.index_access(ns.0, *id)
                    } else {
                        tx.identifier_access(ns.0, ns.1)?;
                    }
                }
            }
            Path::Index(index) => match &index.secondary {
                Some((index, _)) => tx.index_access(ns.0, index.id),
                None => tx.identifier_access(ns.0, ns.1)?,
            },
            _ => (),
        }
        Ok(())
    }

    /// Only a scan with no document predicate can push a skip below FETCH.
    pub fn can_skip_keys(&self) -> bool {
        matches!(&self.path, Path::Index(index) if index.fetch) && self.filter.is_empty()
    }

    pub(crate) fn prepare_point_seeks(&mut self) {
        let Path::Index(index) = &mut self.path else {
            return;
        };
        if let Some((key, plan)) = &index.secondary {
            if !key.dedup() {
                index.point_seeks = plan.point_seeks();
            }
        } else if (2..=1000).contains(&index.primary.intervals.len())
            && index.primary.intervals.iter().all(|i| i.lower == i.upper)
        {
            index.point_seeks = Some(index.primary.clone());
        }
    }

    pub fn count_scan(&self) -> bool {
        matches!(&self.path, Path::Index(index) if index.count)
    }

    pub(crate) fn index_only(&self) -> bool {
        matches!(&self.path,Path::Index(index) if !index.fetch && !index.materialize_key)
    }

    /// A pushed skip or limit can still use just the index entries, but
    /// needs the regular IXSCAN with its original order and bounds.
    pub fn count_index_entries(&mut self, query: &Query) -> Result<()> {
        if let Path::Index(index) = &mut self.path {
            let exact = match &index.secondary {
                Some((key, bounds)) => query.count_secondary_exact(bounds, key)?,
                None => query.count_identifier_exact() || query.match_all(),
            };
            if self.filter.is_empty() && (exact || index.metadata.contains_key("filter")) {
                index.fetch = false;
                index.materialize_key = index.metadata.contains_key("filter");
            }
        }
        Ok(())
    }

    pub fn record_scan(&self) -> bool {
        matches!(self.path, Path::Documents { .. })
    }

    pub(crate) fn intersection_scan(&self) -> bool {
        matches!(self.path, Path::Intersection(_))
    }

    /// An inclusion projection over ordinary scalar keys can run on the
    /// index stream. Multikey arrays and collated values need their records.
    pub fn cover(&mut self, fields: &Document, materialize: bool, query: &Query) -> bool {
        let Path::Index(index) = &mut self.path else {
            return false;
        };
        if !self.filter.is_empty()
            || index.count
            || (index.metadata.contains_key("collation")
                && (index.secondary.is_some()
                    || !index.primary.is_point()
                    || !query.collation_independent()))
            || index.metadata.get_bool("isMultiKey") != Ok(false)
        {
            return false;
        }
        let Ok(pattern) = index.metadata.get_document("keyPattern") else {
            return false;
        };
        if !covers_fields(pattern, fields) {
            return false;
        }
        index.fetch = false;
        index.materialize_key = materialize || index.metadata.contains_key("filter");
        true
    }

    pub fn render(&self, stats: Option<&Stats>) -> Document {
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let eof = !s.stopped;
        let node = |kind| stage(kind, &self.filter, stats, s.works, s.matched, eof);
        match &self.path {
            Path::Eof => node("EOF"),
            Path::Search(input) => input.render(stats.is_some()),
            Path::Intersection(pair) => {
                intersection_stage(&pair.fields[0], &pair.fields[1], &self.filter, stats)
            }
            Path::Point(_) => {
                let mut doc = node("IDHACK");
                if stats.is_some() {
                    doc.insert("keysExamined", number(s.keys));
                    doc.insert("docsExamined", number(s.docs));
                }
                doc
            }
            Path::Documents { cluster, reverse } => {
                let mut doc = node(if cluster.as_ref().is_some_and(|r| r.bounded()) {
                    "CLUSTERED_IXSCAN"
                } else {
                    "COLLSCAN"
                });
                doc.insert("direction", if *reverse { "backward" } else { "forward" });
                if let Some(range) = cluster {
                    range.describe(&mut doc);
                }
                if stats.is_some() {
                    doc.insert("docsExamined", number(s.docs));
                }
                doc
            }
            Path::Index(index) if index.merge.is_some() => index
                .merge
                .as_ref()
                .unwrap()
                .render(index.fetch.then_some(&self.filter)),
            Path::Index(index) => index_stage(
                &index.metadata,
                index.count,
                index.fetch.then_some(&self.filter),
                stats,
            ),
        }
    }

    /// False from the visitor stops immediately. Keep the terminal work step
    /// separate from early termination so that limits report accurate isEOF.
    pub fn visit(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: &Query,
        stats: &mut Stats,
        mut visit: impl FnMut(Option<Document>) -> Result<bool>,
    ) -> Result<()> {
        if let Path::Search(input) = &mut self.path {
            return input.visit(tx, ns, stats, visit);
        }
        self.visit_from(tx, ns, query, stats, Delivery::default(), |_, row| {
            visit(row)
        })
    }

    pub fn visit_from(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: &Query,
        stats: &mut Stats,
        Delivery { skip_keys, nested }: Delivery,
        mut visit: impl FnMut(Option<&mut DocumentTransaction<'_>>, Option<Document>) -> Result<bool>,
    ) -> Result<()> {
        debug_assert!(skip_keys == 0 || self.can_skip_keys());
        let covered = matches!(&self.path,Path::Index(index) if index.materialize_key);
        let key_filter =
            matches!(&self.path,Path::Index(index) if index.metadata.contains_key("filter"));
        let start = Instant::now();
        let (db, name) = ns;
        let mut matched = |storage: Option<&mut DocumentTransaction<'_>>,
                           s: &mut Stats,
                           row: Option<Document>|
         -> Result<bool> {
            if let Some(doc) = row.as_ref() {
                if key_filter {
                    // Rehydrate the BSON key before accounting for SKIP or
                    // FETCH. Numeric subtypes share one physical sort key.
                    if !query.matches(doc)? {
                        s.visited -= 1;
                        return Ok(true);
                    }
                    if s.visited <= skip_keys {
                        return Ok(true);
                    }
                }
                s.docs += u64::from(!covered);
                if !self.filter.is_empty() && !query.matches(doc)? {
                    return Ok(true);
                }
            }
            s.matched += 1;
            s.stopped = !visit(storage, row)?;
            Ok(!s.stopped)
        };
        match &self.path {
            Path::Eof => stats.works = 1,
            Path::Search(_) => unreachable!("command searches execute through visit"),
            Path::Intersection(_) => unreachable!("multi-plan executor owns the two input scans"),
            Path::Point(id) => {
                stats.works = 1;
                if let Some(doc) = tx.get(db, name, id)? {
                    stats.keys += 1;
                    matched(Some(tx), stats, Some(doc))?;
                    stats.stopped = false;
                }
            }
            Path::Documents { cluster, reverse } => {
                let bounds = cluster.as_ref().map(|r| r.seek(*reverse));
                let mut crossed = false;
                let scan = Scan {
                    order: if cluster.is_some() {
                        ScanOrder::Identifier(*reverse)
                    } else {
                        ScanOrder::Natural(*reverse)
                    },
                    bounds: bounds.as_ref(),
                    branches: None,
                };
                let mut record =
                    |storage: Option<&mut DocumentTransaction<'_>>, key: &[u8], doc| {
                        crate::session_cache::check_interrupt()?;
                        stats.works += 1;
                        if cluster.as_ref().is_some_and(|r| r.past(key, *reverse)) {
                            stats.docs += 1;
                            crossed = true;
                            return Ok(false);
                        }
                        stats.visited += 1;
                        matched(storage, stats, Some(doc))
                    };
                if nested {
                    visit_nested(tx, ns, scan, |tx, key, doc| record(Some(tx), key, doc))?;
                } else {
                    tx.visit_documents_after(db, name, None, scan, |key, doc| {
                        record(None, key, doc)
                    })?;
                }
                if !stats.stopped && !crossed {
                    stats.works += 1;
                }
            }
            Path::Index(index) => {
                let fetch = index.fetch || index.materialize_key;
                let reverse = index.reverse;
                stats.point_probes = index.point_seeks.as_ref().map_or_else(
                    || {
                        usize::from(index.secondary.as_ref().map_or_else(
                            || index.primary.is_point(),
                            |(_, plan)| {
                                plan.components.iter().all(|field| field.logical.is_point())
                            },
                        ))
                    },
                    |spans| spans.intervals.len(),
                );
                if let Some(merge) = &index.merge {
                    merge.run(tx, index, stats, skip_keys, |tx, s, doc| {
                        matched(Some(tx), s, doc)
                    })?;
                } else if let Some(spans) = &index.point_seeks {
                    // Each native seek has a physical end position. The
                    // next index key in the gap is never examined.
                    'seeks: for n in 0..spans.intervals.len() {
                        let i = if reverse {
                            spans.intervals.len() - 1 - n
                        } else {
                            n
                        };
                        let bounds = Bounds {
                            intervals: vec![spans.intervals[i].clone()],
                        };
                        let mut after = None;
                        stats.seeks += 1;
                        loop {
                            crate::session_cache::check_interrupt()?;
                            stats.works += 1;
                            let entry = match &index.secondary {
                                Some((key, _)) => tx.first_secondary_entry(
                                    key,
                                    &bounds,
                                    after.as_deref(),
                                    reverse,
                                )?,
                                None => tx.first_identifier_reference(
                                    db,
                                    name,
                                    &bounds,
                                    after.as_deref(),
                                    reverse,
                                )?,
                            };
                            let Some((key, record)) = entry else { break };
                            after = Some(key);
                            stats.keys += 1;
                            stats.visited += 1;
                            if !key_filter && stats.visited <= skip_keys {
                                continue;
                            }
                            let row = if fetch {
                                tx.fetch_reference(&record)?
                            } else {
                                None
                            };
                            if !matched(Some(tx), stats, row)? {
                                break 'seeks;
                            }
                        }
                    }
                } else if let Some((index, plan)) = &index.secondary {
                    let mut scan =
                        crate::secondary_step::Scan::new(plan.clone(), reverse, index.dedup(), 0);
                    let mut slots = Slots::new(1);
                    loop {
                        stats.works += 1;
                        match scan.work(tx, index, &mut slots)? {
                            Step::Eof => break,
                            Step::NeedTime => continue,
                            Step::Advanced((key, record)) => {
                                stats.visited += 1;
                                if !key_filter && stats.visited <= skip_keys {
                                    continue;
                                }
                                let row = if fetch {
                                    let Some(row) =
                                        tx.fetch_secondary_reference(index, &key, &record)?
                                    else {
                                        continue;
                                    };
                                    Some(row)
                                } else {
                                    None
                                };
                                if !matched(Some(tx), stats, row)? {
                                    break;
                                }
                            }
                        }
                    }
                    stats.keys = scan.stats.keys as u64;
                    // An empty intersection still opens the index once
                    // before the bounds checker reports EOF.
                    stats.seeks = (scan.stats.seeks as u64).max(1);
                    stats.checks = scan.stats.duplicate_checks as u64;
                    stats.duplicates = scan.stats.duplicates as u64;
                } else {
                    let mut scan = index_scan::Scan::new(index.primary.clone());
                    loop {
                        stats.works += 1;
                        match scan.work(tx, db, name, reverse)? {
                            Step::Eof => break,
                            Step::NeedTime => continue,
                            Step::Advanced((_, record)) => {
                                stats.visited += 1;
                                if stats.visited <= skip_keys {
                                    continue;
                                }
                                let row = if fetch {
                                    let Some(row) = tx.fetch_reference(&record)? else {
                                        continue;
                                    };
                                    Some(row)
                                } else {
                                    None
                                };
                                if !matched(Some(tx), stats, row)? {
                                    break;
                                }
                            }
                        }
                    }
                    stats.keys = scan.keys_examined as u64;
                    stats.seeks = scan.seeks as u64;
                }
                // COUNT_SCAN accounts for the final next() that reached EOF.
                if index.count && !stats.stopped {
                    stats.keys += 1;
                }
            }
        }
        stats.ms = start.elapsed().as_millis() as u64;
        Ok(())
    }
}

pub(crate) fn index_stage(
    fields: &Document,
    count: bool,
    filter: Option<&Document>,
    stats: Option<&Stats>,
) -> Document {
    let empty = Stats::default();
    let s = stats.unwrap_or(&empty);
    let eof = !s.stopped;

    let mut scan = stage(
        if count { "COUNT_SCAN" } else { "IXSCAN" },
        fields.get_document("filter").unwrap_or(&Document::new()),
        stats,
        s.works,
        s.visited,
        eof,
    );
    if count && stats.is_some() {
        scan.insert("keysExamined", number(s.keys));
    }
    scan.extend(fields.clone());
    if !count && stats.is_some() {
        scan.extend(doc! {"keysExamined":number(s.keys),"seeks":number(s.seeks),
        "dupsTested":number(s.checks),"dupsDropped":number(s.duplicates)});
    }
    if let Some(filter) = filter {
        let mut fetched = stage("FETCH", filter, stats, s.works, s.matched, eof);
        if stats.is_some() {
            fetched.insert("docsExamined", number(s.docs));
            fetched.insert("alreadyHasObj", 0);
        }
        fetched.insert("inputStage", scan);
        fetched
    } else {
        scan
    }
}

pub(crate) fn index_fields(
    spec: &Document,
    index: Option<&Index>,
    count: bool,
    bounds: Document,
) -> Result<Document> {
    let key = spec.get_document("key").expect("catalog key pattern");
    let mut out = doc! {"keyPattern":key,"indexName":spec.get_str("name").expect("catalog name")};
    if let Ok(locale) = spec.get_document("collation") {
        out.insert("collation", locale);
    }
    out.insert("isMultiKey", index.is_some_and(Index::dedup));
    if let Some(index) = index {
        let multikey = index
            .paths
            .as_ref()
            .ok_or_else(|| Error::unsupported("missing index multikey paths"))?;
        if !key.values().any(|v| v.as_str() == Some("hashed")) {
            let mut paths = Document::new();
            for (name, offsets) in key.keys().zip(multikey) {
                let parts: Vec<_> = name.split('.').collect();
                let names: Vec<_> = offsets
                    .iter()
                    .map(|i| Bson::from(parts[..=*i].join_names(".")))
                    .collect();
                paths.insert(name, names);
            }
            out.insert("multiKeyPaths", paths);
        }
    }
    out.insert(
        "isUnique",
        index.is_none() || spec.get_bool("unique") == Ok(true),
    );
    out.insert("isSparse", spec.get_bool("sparse") == Ok(true));
    out.insert("isPartial", spec.contains_key("partialFilterExpression"));
    out.insert("indexVersion", spec.get_i32("v").unwrap_or(2));
    if !count {
        out.insert("direction", "forward");
    }
    out.insert("indexBounds", bounds);
    Ok(out)
}
