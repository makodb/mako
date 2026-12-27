//! Secondary-index scans retain their catalog identity and the
//! multikey deduplication decision made when the query was planned.
use crate::{
    cursor_batch::Budget,
    error::{Error, Result},
    hint::Hint,
    index_key::MultikeyPaths,
    index_scan::Step,
    merge_slots::Slots,
    projection::Projection,
    query::Query,
    secondary_step::Scan,
    sort::{Sort, Sorted, Sorter},
    storage::DocumentTransaction,
};
use bson::Document;
use bson::FieldPath;

#[path = "secondary_explain.rs"]
mod explain;

#[path = "secondary_competition.rs"]
mod competition;
pub(crate) use competition::Competition;

#[path = "secondary_text_explain.rs"]
mod text_explain;
pub(crate) use text_explain::{needs_score, TextInput};

#[derive(Clone)]
pub(crate) struct Index {
    pub id: [u8; 12],
    pub spec: Document,
    pub paths: Option<MultikeyPaths>,
    pub wildcard: Option<Box<crate::query::WildcardAccess>>,
}

impl Index {
    pub(crate) fn identifier(&self) -> bool {
        self.spec.get_str("name") == Ok("_id_")
    }
    /// The planner exposes dynamic field names, but long tree keys must
    /// always be regenerated using the original catalog definition.
    pub(crate) fn catalog_spec(&self) -> &Document {
        self.wildcard
            .as_ref()
            .map_or(&self.spec, |access| &access.catalog)
    }

    pub(crate) fn dedup(&self) -> bool {
        self.wildcard
            .as_ref()
            .is_some_and(|access| access.broad || !access.alternatives.is_empty())
            || self
                .paths
                .as_ref()
                .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()))
    }

    pub(crate) fn key_document(
        &self,
        document: &Document,
        key: &[u8],
        plan: &crate::secondary_bounds::Plan,
    ) -> Result<Document> {
        if self.identifier() {
            return crate::collation::identifier_key(
                document.get("_id").expect("stored identifier"),
            );
        }
        let pattern = crate::index_key::Pattern::new(self.catalog_spec())?;
        let actual = pattern.document_for_key(document, pattern.logical_key(key)?)?;
        let mut output = Document::new();
        for (field, (_, value)) in plan.components.iter().zip(actual) {
            // A prefix-only wildcard expansion exposes the value under
            // $_path. It has no additional dynamic field in the result.
            let name = if field.name == "$_value" {
                bson::FieldName::from("$_path")
            } else {
                field.name.clone()
            };
            output.insert(
                name,
                if matches!(value, bson::Bson::Undefined) {
                    bson::Bson::Null
                } else {
                    value
                },
            );
        }
        Ok(output)
    }

    pub(crate) fn restore(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        if self.identifier() {
            if tx
                .collection_scan_identity(database, collection)?
                .is_some_and(|(_, id)| id == self.id)
            {
                return Ok(());
            }
            return Err(Error::index_dropped("_id_"));
        }
        tx.validate_secondary_cursor(database, collection, &self.id)
            .map_err(|error| {
                if error.code == 175 {
                    Error::index_dropped(self.spec.get_str("name").expect("normalized index"))
                } else {
                    error.before_execution()
                }
            })
    }
}

pub(crate) struct Cursor {
    index: Option<Index>,
    query: Query,
    projection: Projection,
    sort: Option<Sort>,
    sorted: Option<Sorted>,
    merge: Option<crate::secondary_merge::Merge>,
    merge_query: Option<Query>,
    trial: Option<crate::secondary_trial::Executor>,
    allow_disk: bool,
    reverse: bool,
    dedup: bool,
    scan: Option<Scan>,
    text: Option<Box<crate::text_search::Scan>>,
    return_key: bool,
    positions: Slots,
    bounds: crate::secondary_bounds::Plan,
    pending: Option<Document>,
    sorted_trial: bool,
    plan_eof: bool,
}

impl Cursor {
    pub(crate) fn index_for_stats(&self) -> Option<[u8; 12]> {
        self.index
            .as_ref()
            .filter(|_| !self.plan_eof)
            .map(|index| index.id)
    }

    pub fn diagnostic_query(&self) -> &Query {
        &self.query
    }

    pub fn new(
        query: Query,
        projection: Projection,
        sort: Option<Sort>,
        allow_disk: bool,
        plan_eof: bool,
    ) -> Self {
        Self {
            index: None,
            query,
            projection,
            sort,
            sorted: None,
            merge: None,
            merge_query: None,
            trial: None,
            allow_disk,
            reverse: false,
            dedup: false,
            scan: None,
            text: None,
            return_key: false,
            positions: Slots::new(1),
            bounds: crate::secondary_bounds::Plan::empty(),
            pending: None,
            sorted_trial: false,
            plan_eof,
        }
    }

    pub fn resolve(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        hint: &Hint,
        api_strict: bool,
        range: Option<&crate::hint::FindRange<'_>>,
    ) -> Result<()> {
        let Hint::Index(value) = hint else {
            unreachable!("secondary hint required")
        };
        let Some(index) =
            tx.resolve_query_hint(database, collection, value, api_strict, &self.query)?
        else {
            return Ok(());
        };
        if let Some(range) = range {
            let pattern = index
                .catalog_spec()
                .get_document("key")
                .expect("catalog key");
            let bounds = range.for_index(pattern)?;
            self.dedup = index.dedup();
            self.query.prepare_secondary_expression_constants(&index)?;
            self.bounds = crate::secondary_bounds::Plan::from_logical(&index, vec![bounds])?;
            // A predicate-derived alternative could visit keys outside the range.
            return self.open_scan(index);
        }
        self.resolve_index(index)
    }

    pub fn resolve_automatic_index(&mut self, index: Index, api_strict: bool) -> Result<()> {
        if index.wildcard.is_some() {
            return self.resolve_index(index);
        }
        self.query.prepare_secondary_expression_constants(&index)?;
        let key = if self.sort.is_some() && index.spec.contains_key("partialFilterExpression")
            || self.query.secondary_read_trial_plans(&index)?.is_some()
            || match &self.sort {
                Some(sort) => {
                    crate::secondary_sort_trial::fallback(&index, &self.query, sort)?.is_some()
                }
                None => false,
            } {
            let key = match &self.sort {
                Some(sort) => crate::plan_cache::Key::sorted(
                    &self.query,
                    self.projection.cache_fields(),
                    sort,
                    api_strict,
                )?,
                None => crate::plan_cache::Key::new(
                    &self.query,
                    self.projection.cache_fields(),
                    None,
                    api_strict,
                )?,
            };
            Some(key.with_secondary(&index))
        } else {
            None
        };
        if let Some(sort) = &self.sort {
            if crate::secondary_sort_trial::fallback(&index, &self.query, sort)?.is_some() {
                self.trial = Some(crate::secondary_sort_trial::executor(
                    &index,
                    &self.query,
                    sort,
                    crate::plan_trial::Output::Find {
                        query: Box::new(self.query.clone()),
                        projection: Box::new(self.projection.clone()),
                    },
                    Vec::new(),
                    self.allow_disk,
                )?);
                self.trial.as_mut().unwrap().set_cache(key);
                self.sort = None;
                self.index = Some(index);
                return Ok(());
            }
        }
        self.resolve_index(index)?;
        if let Some(trial) = &mut self.trial {
            trial.set_cache(key);
        }
        Ok(())
    }

    pub fn resolve_text(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        policy: &crate::plan_cache::filters::Policy,
        options: crate::text_search::Options,
        return_key: bool,
    ) -> Result<()> {
        let (index, mut scan) =
            tx.text_index(database, collection, &mut self.query, policy, options)?;
        if scan.competition.is_some() {
            let mut deps = crate::expression::Dependencies::default();
            self.projection.dependencies(&mut deps);
            let scored = deps.text_score || self.sort.as_ref().is_some_and(Sort::has_text_score);
            scan.prepare_trial(
                tx,
                (database, collection),
                &index,
                &self.projection,
                self.sort.as_ref(),
                scored,
            )?;
        }
        self.query.prepare_expression_constants(true);
        self.index = Some(index);
        self.text = Some(Box::new(scan));
        if return_key {
            self.return_keys();
        }
        Ok(())
    }

    pub fn resolve_proximity(&mut self, index: Index) -> Result<()> {
        if !self.query.proximity_prefix(&index.spec)? {
            // An explicit hint on an unbounded compound prefix yields a
            // full IXSCAN, with no distance or location metadata.
            self.query = self.query.without_near();
            return self.resolve_index(index);
        }
        self.query.prepare_secondary_expression_constants(&index)?;
        self.bounds = crate::secondary_bounds::Plan::new(&index, &self.query)?;
        self.scan = Some(Scan::new(self.bounds.clone(), false, true, 0));
        self.dedup = true;
        self.index = Some(index);
        Ok(())
    }

    pub fn resolve_geographic(&mut self, index: Index) -> Result<()> {
        // A competing _id scan makes the planner trial the blocking sort.
        // A complete trial already knows EOF on a full last batch.
        self.sorted_trial = self.sort.as_ref().is_some_and(Sort::sorts_identifier);
        self.resolve_index(index)
    }

    pub(crate) fn return_keys(&mut self) {
        self.return_key = true;
        self.projection.only_keys();
    }

    pub fn resolve_index(&mut self, mut index: Index) -> Result<()> {
        if index.dedup() {
            self.dedup = true;
        }
        self.query.prepare_secondary_expression_constants(&index)?;
        self.bounds = crate::secondary_bounds::Plan::new(&index, &self.query)?;
        if !self.plan_eof {
            let plans = if let Some(access) = index.wildcard.as_mut() {
                if access.alternatives.is_empty() {
                    None
                } else {
                    let mut candidates = vec![(self.bounds.clone(), 0, self.query.clone())];
                    for plan in access.alternatives.drain(..) {
                        candidates.push((plan, 0, self.query.clone()));
                    }
                    Some(candidates)
                }
            } else {
                self.query.secondary_read_trial_plans(&index)?
            };
            if let Some(plans) = plans {
                let mut candidates = Vec::with_capacity(plans.len());
                let mut blocking = Vec::new();
                for (plan, prefix, filter) in plans {
                    let reverse = match &self.sort {
                        Some(sort) => index_order(&index, sort, &plan)?,
                        None => Some(false),
                    };
                    let reverse = match reverse {
                        Some(reverse) => reverse,
                        None => {
                            blocking.push(candidates.len());
                            false
                        }
                    };
                    candidates.push((plan, prefix, reverse, filter));
                }
                if !candidates.is_empty() {
                    let mut trial = crate::secondary_trial::Executor::new(
                        candidates,
                        self.dedup,
                        self.query.clone(),
                        self.projection.clone(),
                    );
                    for position in blocking {
                        trial = trial.with_blocking_sort(
                            position,
                            self.sort.as_ref().unwrap().clone(),
                            self.allow_disk,
                        );
                    }
                    self.trial = Some(trial);
                    self.sort = None;
                    self.index = Some(index);
                    return Ok(());
                }
            }
        }
        self.open_scan(index)
    }

    fn open_scan(&mut self, index: Index) -> Result<()> {
        if let Some(sort) = &self.sort {
            if let Some(reverse) = index_order(&index, sort, &self.bounds)? {
                self.reverse = reverse;
                self.sort = None;
            } else if let Some(merge) =
                crate::secondary_merge::Merge::plan(&index, &self.bounds, sort)
                    .filter(|_| !self.return_key)
            {
                self.merge_query = Some(self.query.secondary_residual(&self.bounds)?);
                self.merge = Some(merge);
                self.sort = None;
            }
        }
        if self.merge.is_none() {
            self.scan = Some(Scan::new(self.bounds.clone(), self.reverse, self.dedup, 0));
        }
        self.index = Some(index);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        batch_size: usize,
        first: bool,
        skip: &mut usize,
        remaining: &mut Option<usize>,
    ) -> Result<(Vec<Document>, bool)> {
        let index = self.index.as_ref().expect("resolved existing collection");
        index.restore(tx, database, collection)?;
        if self.plan_eof {
            return Ok((Vec::new(), false));
        }
        if let Some(sort) = &self.sort {
            sort.validate_collection()
                .map_err(Error::before_execution)?;
        }
        let size = remaining.map_or(batch_size, |remaining| remaining.min(batch_size));
        if let Some(trial) = &mut self.trial {
            trial.prepare(tx, index, database, collection, *skip, *remaining)?;
            *skip = 0;
            let (batch, more) = trial.page(tx, index, size, Budget::find(first))?;
            if let Some(remaining) = remaining {
                *remaining -= batch.len();
            }
            // A blocking winner needs another pull only when it filled the
            // requested batch. A smaller limit closes this cursor now.
            let more = more && (*remaining != Some(0) || batch.len() == batch_size);
            return Ok((batch, more));
        }
        if size == 0 {
            return Ok((Vec::new(), *remaining != Some(0)));
        }
        if let Some(merge) = &mut self.merge {
            let residual = self.merge_query.as_ref().expect("merge residual");
            let mut batch = Vec::new();
            let mut budget = Budget::find(first);
            let mut exhausted = false;
            if let Some(document) = self.pending.take() {
                budget.push(crate::codec::encode(&document)?.len());
                batch.push(document);
            }
            while batch.len() < size {
                let Some((key, record)) = merge.next(tx, index)? else {
                    exhausted = true;
                    break;
                };
                let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                    continue;
                };
                if !residual.matches(&document)? {
                    continue;
                }
                if *skip != 0 {
                    *skip -= 1;
                    continue;
                }
                let entry = self
                    .projection
                    .needs_index_key()
                    .then(|| index.key_document(&document, &key, &self.bounds))
                    .transpose()?;
                let document = self.projection.apply_indexed(
                    document,
                    &self.query,
                    record.record_id(),
                    entry,
                )?;
                let bytes = crate::codec::encode(&document)?.len();
                if !budget.accepts(bytes) {
                    self.pending = Some(document);
                    break;
                }
                budget.push(bytes);
                batch.push(document);
            }
            if let Some(remaining) = remaining {
                *remaining -= batch.len();
            }
            return Ok((batch, !exhausted && *remaining != Some(0)));
        }
        if let Some(scan) = &self.text {
            scan.validate(tx, database, collection)?;
        }
        let return_index_key = self.projection.needs_index_key();
        let exact =
            index.wildcard.is_some() && self.query.count_secondary_exact(&self.bounds, index)?;
        let mut next = |tx: &mut DocumentTransaction<'_>| -> Result<Option<Fetched>> {
            if let Some(scan) = &mut self.text {
                return Ok(scan
                    .next_keyed(tx, database, collection, index, return_index_key)?
                    .map(|(record, doc, key)| (doc, key, record.record_id())));
            }
            let scan = self.scan.as_mut().expect("resolved secondary scan");
            let Some((document, key, id)) = next_entry(scan, &mut self.positions, tx, index)?
            else {
                return Ok(None);
            };
            let projected = return_index_key
                .then(|| index.key_document(&document, &key, &scan.plan))
                .transpose()?;
            Ok(Some((document, projected, id)))
        };
        let proximity = self.query.near().is_some();
        if proximity && self.sorted.is_none() {
            let top = remaining.and_then(|limit| limit.checked_add(*skip));
            let mut distances = crate::geo::near::ordered(
                tx,
                index,
                &self.query,
                self.allow_disk,
                if self.sort.is_some() { None } else { top },
            )?;
            self.sorted = Some(if let Some(sort) = self.sort.take() {
                let mut sorter = Sorter::new(sort, self.allow_disk, top);
                while let Some(doc) = distances.next()? {
                    sorter.push_proximity(doc, &self.query)?;
                }
                sorter.finish()?
            } else {
                distances
            });
        } else if let Some(sort) = self.sort.take() {
            let top = remaining.and_then(|limit| limit.checked_add(*skip));
            let mut sorter = Sorter::new(sort, self.allow_disk, top);
            while let Some((document, key, id)) = next(tx)? {
                if exact || self.query.matches(&document)? {
                    if let Some(key) = key {
                        sorter.push_indexed(document, key, id, &self.projection)?;
                    } else if self.query.text().is_some() {
                        let score = self.query.text_score(&document)?;
                        sorter.push_text_record(
                            document,
                            score,
                            id.filter(|_| self.projection.needs_record_id()),
                        )?;
                    } else {
                        sorter.push_record_id(document, &self.projection, id)?;
                    }
                }
            }
            self.sorted = Some(sorter.finish()?);
        }
        if let Some(sorted) = &mut self.sorted {
            let (mut batch, more) = sorted.page_filtered(
                size,
                skip,
                &self.projection,
                &self.query,
                false,
                Budget::find(first),
            )?;
            if self.return_key && !return_index_key {
                batch.fill(Document::new());
            }
            if let Some(remaining) = remaining {
                *remaining -= batch.len();
            }
            let more = more
                && (!self.sorted_trial || sorted.has_more())
                && (*remaining == Some(0)
                    || sorted.has_more()
                    || !self.text.as_ref().is_some_and(|scan| scan.trial_drained()))
                && (*remaining != Some(0) || (!proximity && batch.len() == batch_size));
            return Ok((batch, more));
        }
        let mut budget = Budget::find(first);
        let mut batch = Vec::new();
        if let Some(document) = self.pending.take() {
            budget.push(crate::codec::encode(&document)?.len());
            batch.push(document);
        }
        let mut exhausted = false;
        while batch.len() < size {
            let Some((document, key, id)) = next(tx)? else {
                exhausted = true;
                break;
            };
            if !exact && !self.query.matches(&document)? {
                continue;
            }
            if *skip != 0 {
                *skip -= 1;
                continue;
            }
            let document = if self.return_key && !return_index_key {
                key.unwrap_or_default()
            } else {
                self.projection
                    .apply_indexed(document, &self.query, id, key)?
            };
            let bytes = crate::codec::encode(&document)?.len();
            if !budget.accepts(bytes) {
                self.pending = Some(document);
                break;
            }
            budget.push(bytes);
            batch.push(document);
        }
        if let Some(remaining) = remaining {
            *remaining -= batch.len();
        }
        let exhausted = exhausted
            || self.pending.is_none()
                && self.text.as_ref().is_some_and(|scan| scan.trial_drained());
        let more = !exhausted && *remaining != Some(0);
        Ok((batch, more))
    }
}

pub(crate) type Fetched = (Document, Option<Document>, Option<i64>);
type Entry = (Document, Vec<u8>, Option<i64>);

pub(crate) fn next_document(
    scan: &mut Scan,
    positions: &mut Slots,
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
) -> Result<Option<Document>> {
    Ok(next_entry(scan, positions, tx, index)?.map(|(doc, _, _)| doc))
}

pub(crate) fn next_entry(
    scan: &mut Scan,
    positions: &mut Slots,
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
) -> Result<Option<Entry>> {
    loop {
        match scan.work(tx, index, positions)? {
            Step::Eof => return Ok(None),
            Step::NeedTime => (),
            Step::Advanced((key, record)) => {
                if let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? {
                    return Ok(Some((document, key, record.record_id())));
                }
            }
        }
    }
}

pub(crate) fn index_order(
    index: &Index,
    sort: &Sort,
    plan: &crate::secondary_bounds::Plan,
) -> Result<Option<bool>> {
    if crate::geo::index::geographic(&index.spec)
        || crate::text_search::catalog::is_text(&index.spec)
    {
        return Ok(None);
    }
    let Some(paths) = &index.paths else {
        return Ok(None);
    };
    let point = |i: usize| {
        let bounds = &plan.components[i].logical;
        bounds.intervals.len() == 1 && bounds.intervals[0].lower == bounds.intervals[0].upper
    };
    let same_order = crate::collation::matches_index(&index.spec);
    let mut reverse = None;
    let mut position = 0;
    for (path, ascending) in &sort.fields {
        // A selected empty array sorts as an array, but its positional
        // index key is undefined. Use document sort keys for this case.
        if path.len() > 1 && crate::sort::array_offset(path.last().unwrap().as_bytes()).is_some() {
            return Ok(None);
        }
        let name = path.join_names(".");
        // A scalar equality field is constant in the output documents. A
        // multikey point can be skipped in the index prefix, but is not a
        // constant document sort key (the array may contain other values).
        if plan
            .components
            .iter()
            .enumerate()
            .any(|(i, field)| field.name == name && paths[i].is_empty() && point(i))
        {
            continue;
        }
        // A constant scalar key does not affect order. All other
        // sort components need the operation's collation.
        if !same_order {
            return Ok(None);
        }
        while position < plan.components.len()
            && plan.components[position].name != name
            && point(position)
        {
            position += 1;
        }
        let Some(field) = plan
            .components
            .get(position)
            .filter(|field| field.name == name)
        else {
            return Ok(None);
        };
        if field.hashed {
            return Ok(None);
        }
        if !paths[position].is_empty() {
            for (bounded, multikey) in plan.components.iter().zip(paths) {
                if !multikey.is_empty() && bounded.name.split('.').next() == name.split('.').next()
                {
                    let intervals = &bounded.logical.intervals;
                    if intervals.len() != 1
                        || intervals[0].lower.key.as_ref() != [1]
                        || intervals[0].upper.key.as_ref() != [129]
                    {
                        return Ok(None);
                    }
                }
            }
        }
        let backwards = *ascending == field.descending;
        if reverse.is_some_and(|previous| previous != backwards) {
            return Ok(None);
        }
        reverse = Some(backwards);
        position += 1;
    }
    Ok(Some(reverse.unwrap_or(false)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, Bson};

    #[test]
    fn reopened_compound_scans_keep_element_scope_and_merge_continuations() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let arrays = [
            vec![doc! {"x":0,"y":9}, doc! {"x":4,"y":1}],
            vec![doc! {"x":4,"y":9}],
            vec![doc! {"x":2,"y":3}, doc! {"x":6,"y":0}],
            vec![doc! {"x":1,"y":8}, doc! {"x":5,"y":2}],
            vec![doc! {"x":7,"y":7}],
        ];
        for (id, array) in arrays.into_iter().enumerate() {
            let id = id as i32;
            store
                .transaction(&mut worker, |tx| {
                    tx.insert(
                        "compound",
                        "rows",
                        &doc! {"_id":id,"a":array,"b":[id % 2,9],"c":id},
                    )
                })
                .unwrap();
        }
        let definitions = [
            doc! {"key":{"a.x":1,"a.y":-1},"name":"elements"},
            doc! {"key":{"b":1,"c":1},"name":"merge"},
        ]
        .iter()
        .map(crate::index_spec::normalize)
        .collect::<Result<Vec<_>>>()
        .unwrap();
        store
            .create_indexes(&mut worker, "compound", "rows", &definitions)
            .unwrap();
        drop(worker);
        drop(store);
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut scoped = Cursor::new(
            Query::parse(&doc! {"a":{"$elemMatch":{"x":{"$gte":4},"y":{"$gte":8}}}}).unwrap(),
            Projection::parse(&doc! {"_id":1}).unwrap(),
            None,
            false,
            false,
        );
        store
            .transaction(&mut worker, |tx| {
                scoped.resolve(
                    tx,
                    "compound",
                    "rows",
                    &Hint::Index(Bson::String("elements".into())),
                    false,
                    None,
                )?;
                let (rows, more) =
                    scoped.page(tx, "compound", "rows", 10, true, &mut 0, &mut None)?;
                assert_eq!(rows, vec![doc! {"_id":1}]);
                assert!(!more);
                Ok(())
            })
            .unwrap();
        let mut merged = Cursor::new(
            Query::parse(&doc! {"b":{"$in":[0,1]}}).unwrap(),
            Projection::parse(&doc! {"_id":1}).unwrap(),
            Sort::parse(&doc! {"c":1}).unwrap(),
            false,
            false,
        );
        store
            .transaction(&mut worker, |tx| {
                merged.resolve(
                    tx,
                    "compound",
                    "rows",
                    &Hint::Index(Bson::String("merge".into())),
                    false,
                    None,
                )?;
                assert!(merged.merge.is_some());
                let (rows, more) =
                    merged.page(tx, "compound", "rows", 1, true, &mut 0, &mut None)?;
                assert_eq!(rows, vec![doc! {"_id":0}]);
                assert!(more);
                let update = crate::update::Update::parse(
                    &Bson::Document(doc! {"$set":{"c":20}}),
                    false,
                    &[],
                )?;
                tx.update_next(
                    "compound",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":1})?,
                    &update,
                    false,
                )?;
                Ok(())
            })
            .unwrap();
        let mut ids = Vec::new();
        loop {
            let (rows, more) = store
                .transaction(&mut worker, |tx| {
                    merged.page(tx, "compound", "rows", 1, false, &mut 0, &mut None)
                })
                .unwrap();
            ids.extend(rows.iter().map(|row| row.get_i32("_id").unwrap()));
            if !more {
                break;
            }
        }
        // The prefetched record's old key was removed. Its multikey dedup
        // history survives invalidation, so its later key is not returned.
        assert_eq!(ids, vec![2, 3, 4]);
    }

    #[test]
    fn ranges_visit_qualifying_array_keys_and_keep_separate_element_matches() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for document in [
            doc! {"_id":0,"a":[1,10],"b":0},
            doc! {"_id":1,"a":[5],"b":1},
            doc! {"_id":2,"a":[3,8],"b":2},
        ] {
            store
                .transaction(&mut worker, |tx| tx.insert("ranges", "rows", &document))
                .unwrap();
        }
        let definition =
            crate::index_spec::normalize(&doc! {"key":{"a":1,"b":-1},"name":"a"}).unwrap();
        store
            .create_indexes(&mut worker, "ranges", "rows", &[definition])
            .unwrap();
        let hint = Hint::Index(Bson::String("a".into()));
        // MongoDB 8.0.38 visits keys 5,8,10 for the first query. Intersecting
        // the second query's independent array predicates would lose record 0.
        for (filter, expected) in [
            (doc! {"a":{"$gt":4}}, vec![1, 2, 0]),
            (doc! {"a":{"$gt":8,"$lt":2}}, vec![0]),
            (doc! {"a":{"$elemMatch":{"$gt":8,"$lt":2}}}, vec![]),
        ] {
            let mut cursor = Cursor::new(
                Query::parse(&filter).unwrap(),
                Projection::parse(&doc! {"_id":1}).unwrap(),
                None,
                false,
                false,
            );
            let mut skip = 0;
            let mut remaining = None;
            store
                .transaction(&mut worker, |tx| {
                    cursor.resolve(tx, "ranges", "rows", &hint, false, None)
                })
                .unwrap();
            let mut ids = Vec::new();
            loop {
                let (rows, more) = store
                    .transaction(&mut worker, |tx| {
                        cursor.page(tx, "ranges", "rows", 1, false, &mut skip, &mut remaining)
                    })
                    .unwrap();
                ids.extend(rows.iter().map(|row| row.get_i32("_id").unwrap()));
                if !more {
                    break;
                }
            }
            assert_eq!(ids, expected);
        }
    }

    #[test]
    fn reopened_secondary_scan_preserves_history_and_rejects_replaced_index_identity() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in [3, 1, 2] {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("secondary", "rows", &doc! {"_id":id,"a":[id,id+4]})
                })
                .unwrap();
        }
        let definition = crate::index_spec::normalize(&doc! {"key":{"a":1},"name":"a"}).unwrap();
        store
            .create_indexes(
                &mut worker,
                "secondary",
                "rows",
                std::slice::from_ref(&definition),
            )
            .unwrap();
        drop(worker);
        drop(store);
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let hint = Hint::parse(Some(&Bson::String("a".into()))).unwrap();
        let mut cursor = Cursor::new(
            Query::parse(&doc! {}).unwrap(),
            Projection::parse(&doc! {"_id":1}).unwrap(),
            None,
            false,
            false,
        );
        let mut remaining = None;
        let mut skip = 0;
        store
            .transaction(&mut worker, |tx| {
                cursor.resolve(tx, "secondary", "rows", &hint, false, None)?;
                let (rows, more) =
                    cursor.page(tx, "secondary", "rows", 2, true, &mut skip, &mut remaining)?;
                assert_eq!(rows, vec![doc! {"_id":1}, doc! {"_id":2}]);
                assert!(more);
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                let (rows, more) =
                    cursor.page(tx, "secondary", "rows", 2, false, &mut skip, &mut remaining)?;
                assert_eq!(rows, vec![doc! {"_id":3}]);
                assert!(!more);
                Ok(())
            })
            .unwrap();
        let mut active = Cursor::new(
            Query::parse(&doc! {}).unwrap(),
            Projection::parse(&doc! {}).unwrap(),
            None,
            false,
            false,
        );
        store
            .transaction(&mut worker, |tx| {
                active.resolve(tx, "secondary", "rows", &hint, false, None)
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.drop_indexes(
                    "secondary",
                    "rows",
                    &crate::index_command::Selection::Name("a".into()),
                )
            })
            .unwrap()
            .unwrap();
        store
            .create_indexes(&mut worker, "secondary", "rows", &[definition])
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| active.page(
                    tx,
                    "secondary",
                    "rows",
                    1,
                    false,
                    &mut skip,
                    &mut remaining
                ))
                .unwrap_err()
                .code,
            175
        );
    }
}
