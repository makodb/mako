//! Explicit secondary-index scans retain their catalog identity and the
//! multikey deduplication decision made when the query was planned.
use crate::{
    cursor_batch::Budget,
    error::{Error, Result},
    hint::Hint,
    index_key::MultikeyPaths,
    projection::Projection,
    query::Query,
    record_set::RecordSet,
    sort::{Sort, Sorted, Sorter},
    storage::DocumentTransaction,
};
use bson::{Bson, Document};

pub(crate) struct Index {
    pub id: [u8; 12],
    pub spec: Document,
    pub paths: Option<MultikeyPaths>,
}

pub(crate) struct Cursor {
    index: Option<Index>,
    query: Query,
    projection: Projection,
    sort: Option<Sort>,
    sorted: Option<Sorted>,
    allow_disk: bool,
    reverse: bool,
    seen: Option<RecordSet>,
    after: Option<Vec<u8>>,
    bounds: crate::index_bounds::Bounds,
    pending: Option<Document>,
    plan_eof: bool,
}

impl Cursor {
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
            allow_disk,
            reverse: false,
            seen: None,
            after: None,
            bounds: crate::index_bounds::Bounds::empty(),
            pending: None,
            plan_eof,
        }
    }

    pub fn resolve(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        hint: &Hint,
    ) -> Result<()> {
        let Hint::Index(value) = hint else {
            unreachable!("secondary hint required")
        };
        let Some(index) = tx.resolve_secondary_hint(database, collection, value)? else {
            return Ok(());
        };
        if index
            .paths
            .as_ref()
            .is_none_or(|paths| paths.iter().any(|field| !field.is_empty()))
        {
            self.seen = Some(RecordSet::new());
        }
        self.bounds = crate::secondary_bounds::leading(&index, &self.query)?;
        if let Some(sort) = &self.sort {
            if let Some(reverse) = index_order(&index, sort, &self.query)? {
                self.reverse = reverse;
                self.sort = None;
            }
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
        tx.validate_secondary_cursor(database, collection, &index.id)?;
        if self.plan_eof {
            return Ok((Vec::new(), false));
        }
        if let Some(sort) = &self.sort {
            sort.validate_collection()?;
        }
        let size = remaining.map_or(batch_size, |remaining| remaining.min(batch_size));
        if size == 0 {
            return Ok((Vec::new(), *remaining != Some(0)));
        }
        if let Some(sort) = self.sort.take() {
            let top = remaining.and_then(|limit| limit.checked_add(*skip));
            let mut sorter = Sorter::new(sort, self.allow_disk, top);
            let seen = &mut self.seen;
            let query = &self.query;
            let projection = &self.projection;
            tx.visit_secondary_cursor(index, &self.bounds, None, false, |key, document| {
                if first_record(seen, key)? && query.matches(&document)? {
                    sorter.push(document, projection)?;
                }
                Ok(true)
            })?;
            self.sorted = Some(sorter.finish()?);
        }
        if let Some(sorted) = &mut self.sorted {
            let (batch, more) = sorted.page_filtered(
                size,
                skip,
                &self.projection,
                &self.query,
                false,
                Budget::find(first),
            )?;
            if let Some(remaining) = remaining {
                *remaining -= batch.len();
            }
            let more = more && (*remaining != Some(0) || batch.len() == batch_size);
            return Ok((batch, more));
        }
        let mut budget = Budget::find(first);
        let mut batch = Vec::new();
        if let Some(document) = self.pending.take() {
            budget.push(crate::codec::encode(&document)?.len());
            batch.push(document);
        }
        let mut exhausted = false;
        if batch.len() < size {
            let start = self.after.clone();
            let after = &mut self.after;
            let pending = &mut self.pending;
            let seen = &mut self.seen;
            let query = &self.query;
            let projection = &self.projection;
            exhausted = tx.visit_secondary_cursor(
                index,
                &self.bounds,
                start.as_deref(),
                self.reverse,
                |key, document| {
                    *after = Some(key.to_vec());
                    if !first_record(seen, key)? || !query.matches(&document)? {
                        return Ok(true);
                    }
                    if *skip != 0 {
                        *skip -= 1;
                        return Ok(true);
                    }
                    let document = projection.apply(document, query)?;
                    let bytes = crate::codec::encode(&document)?.len();
                    if !budget.accepts(bytes) {
                        *pending = Some(document);
                        return Ok(false);
                    }
                    budget.push(bytes);
                    batch.push(document);
                    Ok(batch.len() < size)
                },
            )?;
        }
        if let Some(remaining) = remaining {
            *remaining -= batch.len();
        }
        let more = !exhausted && *remaining != Some(0);
        Ok((batch, more))
    }
}

fn first_record(seen: &mut Option<RecordSet>, key: &[u8]) -> Result<bool> {
    let Some(seen) = seen else { return Ok(true) };
    let start = key
        .len()
        .checked_sub(12)
        .ok_or_else(|| Error::new(1, "InternalError", "invalid secondary continuation"))?;
    seen.insert(key[start..].to_vec())
}

fn index_order(index: &Index, sort: &Sort, query: &Query) -> Result<Option<bool>> {
    let key = index.spec.get_document("key").expect("normalized index");
    if sort.fields.len() > key.len() || index.paths.is_none() {
        return Ok(None);
    }
    let mut reverse = None;
    for (field, ((path, ascending), (name, direction))) in sort.fields.iter().zip(key).enumerate() {
        if path.join(".") != *name {
            return Ok(None);
        }
        let paths = index.paths.as_ref().expect("known multikey paths");
        if !paths[field].is_empty() {
            for ((bounded_name, _), multikey) in key.iter().zip(paths) {
                if !multikey.is_empty()
                    && bounded_name.split('.').next() == name.split('.').next()
                    && query
                        .secondary_scan_bounds(bounded_name, true)?
                        .is_some_and(|bounds| {
                            // isMinToMax in the reference checks the endpoint
                            // values, including ranges open at MinKey/MaxKey.
                            bounds.intervals.len() != 1
                                || bounds.intervals[0].lower.key.as_ref() != [1]
                                || bounds.intervals[0].upper.key.as_ref() != [129]
                        })
                {
                    return Ok(None);
                }
            }
        }
        if paths[field].is_empty()
            && query
                .secondary_scan_bounds(name, false)?
                .is_some_and(|bounds| {
                    bounds.intervals.len() == 1
                        && bounds.intervals[0].lower == bounds.intervals[0].upper
                })
        {
            // A scalar equality supplies either sort direction. It does not
            // reverse the remaining key components or record-id tie order.
            continue;
        }
        let indexed_ascending =
            crate::compare::compare(direction, &Bson::Int32(0))? == std::cmp::Ordering::Greater;
        let backwards = *ascending != indexed_ascending;
        if reverse.is_some_and(|previous| previous != backwards) {
            return Ok(None);
        }
        reverse = Some(backwards);
    }
    Ok(Some(reverse.unwrap_or(false)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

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
                    cursor.resolve(tx, "ranges", "rows", &hint)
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
                cursor.resolve(tx, "secondary", "rows", &hint)?;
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
                active.resolve(tx, "secondary", "rows", &hint)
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
