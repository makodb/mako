//! Identifier branch cursors: sorted merging or sequential OR execution.
use crate::{
    branch_rows::{Row, Rows},
    error::Result,
    query::bounds::IdentifierBranches,
    query::Query,
    record_set::RecordSet,
    storage::{DocumentTransaction, RecordRef},
};
use bson::Document;
use std::collections::HashSet;

struct Branch {
    bounds: crate::index_bounds::Bounds,
    filter: Option<Query>,
    fetched: bool,
    after: Option<Vec<u8>>,
    head: Option<(Vec<u8>, RecordRef, Option<Row>)>,
    exhausted: bool,
}

pub(crate) enum Order {
    Sorted(bool),
    Sequential,
}

enum State {
    Sorted {
        reverse: bool,
        buffered: HashSet<RecordRef>,
    },
    Sequential {
        current: usize,
        seen: RecordSet,
    },
}

pub(crate) struct Cursor {
    branches: Vec<Branch>,
    residual: Box<Query>,
    state: State,
    rows: Rows,
}

impl Cursor {
    pub fn new(plan: IdentifierBranches, order: Order) -> Self {
        Self {
            branches: plan
                .branches
                .into_iter()
                .map(|plan| Branch {
                    bounds: plan.bounds,
                    filter: plan.filter,
                    fetched: plan.fetched,
                    after: None,
                    head: None,
                    exhausted: false,
                })
                .collect(),
            residual: Box::new(plan.residual),
            rows: Rows::new(),
            state: match order {
                Order::Sorted(reverse) => State::Sorted {
                    reverse,
                    buffered: HashSet::new(),
                },
                Order::Sequential => State::Sequential {
                    current: 0,
                    seen: RecordSet::new(),
                },
            },
        }
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<(Vec<u8>, Document)>> {
        while let Some((key, document)) = self.next_branch(tx, database, collection)? {
            // The branch predicate already ran before buffering. In particular,
            // a numeric identifier can change BSON type without changing its
            // index key or record incarnation. Only outer residuals run here.
            if self.residual.matches(&document)? {
                return Ok(Some((key, document)));
            }
        }
        Ok(None)
    }

    fn next_branch(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<(Vec<u8>, Document)>> {
        match &mut self.state {
            State::Sorted { reverse, buffered } => Self::next_sorted(
                &mut self.branches,
                *reverse,
                buffered,
                &mut self.rows,
                tx,
                database,
                collection,
            ),
            State::Sequential { current, seen } => {
                while let Some(branch) = self.branches.get_mut(*current) {
                    let Some((key, record)) = tx.first_identifier_reference(
                        database,
                        collection,
                        &branch.bounds,
                        branch.after.as_deref(),
                        false,
                    )?
                    else {
                        *current += 1;
                        continue;
                    };
                    branch.after = Some(key.clone());
                    let Some(document) = tx.fetch_reference(&record)? else {
                        continue;
                    };
                    if let Some(filter) = &branch.filter {
                        if !filter.matches(&document)? {
                            continue;
                        }
                    }
                    if !seen.insert(record.dedup_key())? {
                        continue;
                    }
                    return Ok(Some((key, document)));
                }
                Ok(None)
            }
        }
    }

    fn next_sorted(
        branches: &mut [Branch],
        reverse: bool,
        buffered: &mut HashSet<RecordRef>,
        rows: &mut Rows,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<(Vec<u8>, Document)>> {
        loop {
            for (slot, branch) in branches.iter_mut().enumerate() {
                while branch.head.is_none() && !branch.exhausted {
                    let Some((key, record)) = tx.first_identifier_reference(
                        database,
                        collection,
                        &branch.bounds,
                        branch.after.as_deref(),
                        reverse,
                    )?
                    else {
                        branch.exhausted = true;
                        break;
                    };
                    branch.after = Some(key.clone());
                    let mut document = None;
                    if let Some(filter) = &branch.filter {
                        let Some(candidate) = tx.fetch_reference(&record)? else {
                            continue;
                        };
                        if !filter.matches(&candidate)? {
                            continue;
                        }
                        if branch.fetched {
                            document = Some(candidate);
                        }
                    }
                    // Each branch applies its own key/FETCH predicate before
                    // OR deduplication. Only FETCH branches retain row values.
                    if !buffered.insert(record.clone()) {
                        continue;
                    }
                    let row = document
                        .as_ref()
                        .map(|document| rows.push(slot, document))
                        .transpose()?;
                    branch.head = Some((key, record, row));
                }
            }
            let next = branches
                .iter()
                .enumerate()
                .filter_map(|(i, branch)| branch.head.as_ref().map(|(key, _, _)| (i, key)))
                .min_by(|a, b| if reverse { b.1.cmp(a.1) } else { a.1.cmp(b.1) })
                .map(|(i, _)| i);
            let Some(index) = next else {
                return Ok(None);
            };
            let (key, record, row) = branches[index].head.take().expect("selected branch head");
            buffered.remove(&record);
            let document = match row {
                Some(row) => rows.take(row)?,
                None => {
                    let Some(document) = tx.fetch_reference(&record)? else {
                        continue;
                    };
                    document
                }
            };
            // Every branch has passed this immutable, unique identifier key.
            // Only buffered references can recur in another branch, so the
            // deduplication set stays bounded by the number of branches.
            return Ok(Some((key, document)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{query::Query, storage::Store};
    use bson::{doc, Bson};

    #[test]
    fn sequential_branches_preserve_live_positions_and_record_incarnations() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in [1, 5, 9] {
            store
                .transaction(&mut worker, |tx| tx.insert("or", "rows", &doc! {"_id": id}))
                .unwrap();
        }
        let query = Query::parse(&doc! {"$or": [
            {"_id": {"$gte": 4, "$lt": 6}},
            {"_id": {"$gt": 6, "$lt": 10}}
        ]})
        .unwrap();
        let mut cursor = Cursor::new(
            query.identifier_branches().unwrap().unwrap(),
            Order::Sequential,
        );
        let first = store
            .transaction(&mut worker, |tx| cursor.next(tx, "or", "rows"))
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(first, doc! {"_id": 9});
        for id in [4, 7, 8, 11] {
            store
                .transaction(&mut worker, |tx| tx.insert("or", "rows", &doc! {"_id": id}))
                .unwrap();
        }
        let mut remaining = Vec::new();
        while let Some((_, row)) = store
            .transaction(&mut worker, |tx| cursor.next(tx, "or", "rows"))
            .unwrap()
        {
            remaining.push(row.get_i32("_id").unwrap());
        }
        assert_eq!(remaining, [4, 5]);

        let query = Query::parse(&doc! {"$or": [
            {"_id": {"$gte": 4, "$lt": 6}},
            {"_id": {"$gte": 4, "$lt": 10}}
        ]})
        .unwrap();
        let mut cursor = Cursor::new(
            query.identifier_branches().unwrap().unwrap(),
            Order::Sequential,
        );
        for expected in [4, 5] {
            let row = store
                .transaction(&mut worker, |tx| cursor.next(tx, "or", "rows"))
                .unwrap()
                .unwrap()
                .1;
            assert_eq!(row, doc! {"_id": expected});
        }
        // The second branch must skip the old 4 but return a newly inserted 5,
        // even though its BSON is identical to the already returned document.
        store
            .transaction(&mut worker, |tx| {
                tx.delete("or", "rows", &Bson::Int32(5))?;
                tx.insert("or", "rows", &doc! {"_id": 5})
            })
            .unwrap();
        let mut remaining = Vec::new();
        while let Some((_, row)) = store
            .transaction(&mut worker, |tx| cursor.next(tx, "or", "rows"))
            .unwrap()
        {
            remaining.push(row.get_i32("_id").unwrap());
        }
        assert_eq!(remaining, [5, 7, 8, 9]);
    }

    #[test]
    fn sorted_branch_filters_keep_fetched_rows_but_refetch_key_filtered_rows() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for fetched in [false, true] {
            let collection = if fetched { "fetched" } else { "keys" };
            for id in [5, 9] {
                store
                    .transaction(&mut worker, |tx| {
                        tx.insert("filters", collection, &doc! {"_id": id, "value": "before"})
                    })
                    .unwrap();
            }
            let predicate = if fetched {
                doc! {"$exists": true}
            } else {
                doc! {"$type": "int"}
            };
            let query = Query::parse(&doc! {"$or": [
                {"$and": [{"_id": {"$gte": 4, "$lt": 6}}, {"_id": predicate.clone()}]},
                {"$and": [{"_id": {"$gt": 6, "$lt": 10}}, {"_id": predicate}]}
            ]})
            .unwrap();
            let mut cursor = Cursor::new(
                query.identifier_branches().unwrap().unwrap(),
                Order::Sorted(false),
            );
            let first = store
                .transaction(&mut worker, |tx| cursor.next(tx, "filters", collection))
                .unwrap()
                .unwrap()
                .1;
            assert_eq!(first, doc! {"_id": 5, "value": "before"});
            store
                .transaction(&mut worker, |tx| {
                    tx.delete("filters", collection, &Bson::Int32(9))?;
                    tx.insert(
                        "filters",
                        collection,
                        &doc! {"_id": 9, "value": "replacement"},
                    )
                })
                .unwrap();
            let next = store
                .transaction(&mut worker, |tx| cursor.next(tx, "filters", collection))
                .unwrap();
            if fetched {
                assert_eq!(next.unwrap().1, doc! {"_id": 9, "value": "before"});
            } else {
                assert!(
                    next.is_none(),
                    "a prefetched key must not alias a replacement record"
                );
            }
            assert!(store
                .transaction(&mut worker, |tx| cursor.next(tx, "filters", collection))
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn key_filters_exhaust_branches_before_deduplication_and_merge_prefetch() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in [5, 9] {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("filters", "rows", &doc! {"_id": id})
                })
                .unwrap();
        }
        let query = Query::parse(&doc! {"$or": [
            {"_id": {"$gte": 4, "$lt": 10, "$mod": [2, 0]}},
            {"_id": {"$gte": 4, "$lt": 10, "$mod": [2, 1]}}
        ]})
        .unwrap();
        let mut cursor = Cursor::new(
            query.identifier_branches().unwrap().unwrap(),
            Order::Sorted(false),
        );
        assert_eq!(
            store
                .transaction(&mut worker, |tx| cursor.next(tx, "filters", "rows"))
                .unwrap()
                .unwrap()
                .1,
            doc! {"_id": 5}
        );
        for id in [4, 7, 8] {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("filters", "rows", &doc! {"_id": id})
                })
                .unwrap();
        }
        let mut remaining = Vec::new();
        while let Some((_, row)) = store
            .transaction(&mut worker, |tx| cursor.next(tx, "filters", "rows"))
            .unwrap()
        {
            remaining.push(row.get_i32("_id").unwrap());
        }
        assert_eq!(remaining, [7, 9]);
    }
}
