//! Identifier branch cursors: sorted merging or sequential OR execution.
use crate::{
    error::Result,
    index_bounds::Bounds,
    record_set::RecordSet,
    storage::{DocumentTransaction, RecordRef},
};
use bson::Document;
use std::collections::HashSet;

struct Branch {
    bounds: Bounds,
    after: Option<Vec<u8>>,
    head: Option<(Vec<u8>, RecordRef)>,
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
    state: State,
}

impl Cursor {
    pub fn new(branches: Vec<Bounds>, order: Order) -> Self {
        Self {
            branches: branches
                .into_iter()
                .map(|bounds| Branch {
                    bounds,
                    after: None,
                    head: None,
                    exhausted: false,
                })
                .collect(),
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
        match &mut self.state {
            State::Sorted { reverse, buffered } => Self::next_sorted(
                &mut self.branches,
                *reverse,
                buffered,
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
                    if !seen.insert(record.dedup_key())? {
                        continue;
                    }
                    if let Some(document) = tx.fetch_reference(&record)? {
                        return Ok(Some((key, document)));
                    }
                }
                Ok(None)
            }
        }
    }

    fn next_sorted(
        branches: &mut [Branch],
        reverse: bool,
        buffered: &mut HashSet<RecordRef>,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<(Vec<u8>, Document)>> {
        loop {
            for branch in &mut *branches {
                while branch.head.is_none() && !branch.exhausted {
                    branch.head = tx.first_identifier_reference(
                        database,
                        collection,
                        &branch.bounds,
                        branch.after.as_deref(),
                        reverse,
                    )?;
                    if let Some((key, record)) = &branch.head {
                        branch.after = Some(key.clone());
                        // Deduplicate before buffering. Advancing this branch
                        // now also determines which later inserts it can see.
                        if !buffered.insert(record.clone()) {
                            branch.head = None;
                        }
                    } else {
                        branch.exhausted = true;
                    }
                }
            }
            let next = branches
                .iter()
                .enumerate()
                .filter_map(|(i, branch)| branch.head.as_ref().map(|(key, _)| (i, key)))
                .min_by(|a, b| if reverse { b.1.cmp(a.1) } else { a.1.cmp(b.1) })
                .map(|(i, _)| i);
            let Some(index) = next else {
                return Ok(None);
            };
            let (key, record) = branches[index].head.take().expect("selected branch head");
            buffered.remove(&record);
            let Some(document) = tx.fetch_reference(&record)? else {
                continue;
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
}
