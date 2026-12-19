//! Identifier branch cursors: sorted merging or sequential OR execution.
use crate::{
    branch_rows::{Row, Rows},
    error::Result,
    index_scan::{Scan, Step},
    query::bounds::IdentifierBranches,
    query::Query,
    record_set::RecordSet,
    storage::{DocumentTransaction, RecordRef},
};
use bson::Document;
use std::collections::HashSet;

struct Branch {
    scan: Scan,
    filter: Option<Query>,
    fetched: bool,
    head: Option<(Vec<u8>, RecordRef, Option<Row>)>,
}

pub(crate) enum Order {
    Sorted(bool),
    Sequential,
    Single(bool),
}

enum State {
    Single(bool),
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
    pub(crate) last_record_id: Option<i64>,
    branches: Vec<Branch>,
    residual: Box<Query>,
    state: State,
    rows: Rows,
    fetched: usize,
}

impl Cursor {
    pub fn new(plan: IdentifierBranches, order: Order) -> Self {
        if matches!(order, Order::Single(_)) {
            assert_eq!(plan.branches.len(), 1);
        }
        Self {
            last_record_id: None,
            branches: plan
                .branches
                .into_iter()
                .map(|plan| Branch {
                    scan: Scan::new(plan.bounds),
                    filter: plan.filter,
                    fetched: plan.fetched,
                    head: None,
                })
                .collect(),
            residual: Box::new(plan.residual),
            rows: Rows::new(),
            fetched: 0,
            state: match order {
                Order::Single(reverse) => State::Single(reverse),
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
        loop {
            match self.work(tx, database, collection)? {
                Step::Advanced(row) => return Ok(Some(row)),
                Step::NeedTime => (),
                Step::Eof => return Ok(None),
            }
        }
    }

    pub fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Step<(Vec<u8>, Document)>> {
        self.work_with_skip(tx, database, collection, &mut 0)
    }

    pub fn can_skip_keys(&self) -> bool {
        self.residual.match_all() && self.branches.iter().all(|branch| !branch.fetched)
    }

    pub fn work_with_skip(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        skip: &mut u64,
    ) -> Result<Step<(Vec<u8>, Document)>> {
        match self.work_branch(tx, database, collection, skip)? {
            Step::Eof => Ok(Step::Eof),
            Step::NeedTime => Ok(Step::NeedTime),
            Step::Advanced((key, document, id)) => {
                // Branch predicates ran before buffering. Numeric identifier type
                // replacement can preserve the index key and record incarnation;
                // only outer residuals are evaluated after fetching that record.
                Ok(if self.residual.matches(&document)? {
                    self.last_record_id = id;
                    Step::Advanced((key, document))
                } else {
                    Step::NeedTime
                })
            }
        }
    }

    pub fn exhausted(&self) -> bool {
        match &self.state {
            State::Single(_) => self.branches[0].scan.exhausted(),
            State::Sequential { current, .. } => *current == self.branches.len(),
            State::Sorted { .. } => self
                .branches
                .iter()
                .all(|branch| branch.scan.exhausted() && branch.head.is_none()),
        }
    }

    pub fn keys_examined(&self) -> usize {
        self.branches
            .iter()
            .map(|branch| branch.scan.keys_examined)
            .sum()
    }

    pub fn documents_fetched(&self) -> usize {
        self.fetched
    }

    fn work_branch(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        skip: &mut u64,
    ) -> Result<Step<BranchRow>> {
        if self.exhausted() {
            return Ok(Step::Eof);
        }
        match &mut self.state {
            State::Single(reverse) => {
                let branch = &mut self.branches[0];
                let (key, record) = match branch.scan.work(tx, database, collection, *reverse)? {
                    Step::Advanced(row) => row,
                    Step::NeedTime => return Ok(Step::NeedTime),
                    Step::Eof => return Ok(Step::Eof),
                };
                if branch.filter.is_none() && *skip != 0 {
                    *skip -= 1;
                    return Ok(Step::NeedTime);
                }
                let Some(document) = tx.fetch_reference(&record)? else {
                    return Ok(Step::NeedTime);
                };
                if branch.fetched {
                    self.fetched += 1;
                }
                if let Some(filter) = &branch.filter {
                    if !filter.matches(&document)? {
                        return Ok(Step::NeedTime);
                    }
                }
                if !branch.fetched {
                    if *skip != 0 {
                        *skip -= 1;
                        return Ok(Step::NeedTime);
                    }
                    self.fetched += 1;
                }
                Ok(Step::Advanced((key, document, record.record_id())))
            }
            State::Sorted { reverse, buffered } => Self::work_sorted(
                &mut self.branches,
                *reverse,
                buffered,
                (&mut self.rows, &mut self.fetched, skip),
                tx,
                database,
                collection,
            ),
            State::Sequential { current, seen } => {
                let Some(branch) = self.branches.get_mut(*current) else {
                    return Ok(Step::Eof);
                };
                let (key, record) = match branch.scan.work(tx, database, collection, false)? {
                    Step::Advanced(row) => row,
                    Step::NeedTime => return Ok(Step::NeedTime),
                    Step::Eof => {
                        *current += 1;
                        return Ok(if *current == self.branches.len() {
                            Step::Eof
                        } else {
                            Step::NeedTime
                        });
                    }
                };
                let Some(document) = tx.fetch_reference(&record)? else {
                    return Ok(Step::NeedTime);
                };
                if branch.fetched {
                    self.fetched += 1;
                }
                if let Some(filter) = &branch.filter {
                    if !filter.matches(&document)? {
                        return Ok(Step::NeedTime);
                    }
                }
                if !seen.insert(record.dedup_key())? {
                    return Ok(Step::NeedTime);
                }
                if !branch.fetched {
                    if *skip != 0 {
                        *skip -= 1;
                        return Ok(Step::NeedTime);
                    }
                    self.fetched += 1;
                }
                Ok(Step::Advanced((key, document, record.record_id())))
            }
        }
    }

    fn work_sorted(
        branches: &mut [Branch],
        reverse: bool,
        buffered: &mut HashSet<RecordRef>,
        owned: (&mut Rows, &mut usize, &mut u64),
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Step<BranchRow>> {
        let (rows, fetched, skip) = owned;
        if let Some((slot, branch)) = branches
            .iter_mut()
            .enumerate()
            .find(|(_, branch)| branch.head.is_none() && !branch.scan.exhausted())
        {
            let (key, record) = match branch.scan.work(tx, database, collection, reverse)? {
                Step::Advanced(row) => row,
                Step::NeedTime | Step::Eof => return Ok(Step::NeedTime),
            };
            let mut document = None;
            if let Some(filter) = &branch.filter {
                let Some(candidate) = tx.fetch_reference(&record)? else {
                    return Ok(Step::NeedTime);
                };
                if branch.fetched {
                    *fetched += 1;
                }
                if !filter.matches(&candidate)? {
                    return Ok(Step::NeedTime);
                }
                if branch.fetched {
                    document = Some(candidate);
                }
            }
            // Filters precede deduplication. Only FETCH branches own row values.
            if !buffered.insert(record.clone()) {
                return Ok(Step::NeedTime);
            }
            let row = document
                .as_ref()
                .map(|document| rows.push(slot, document))
                .transpose()?;
            branch.head = Some((key, record, row));
            return Ok(Step::NeedTime);
        }
        let next = branches
            .iter()
            .enumerate()
            .filter_map(|(i, branch)| branch.head.as_ref().map(|(key, _, _)| (i, key)))
            .min_by(|a, b| if reverse { b.1.cmp(a.1) } else { a.1.cmp(b.1) })
            .map(|(i, _)| i);
        let Some(index) = next else {
            return Ok(Step::Eof);
        };
        let (key, record, row) = branches[index].head.take().expect("selected branch head");
        buffered.remove(&record);
        if *skip != 0 {
            *skip -= 1;
            return Ok(Step::NeedTime);
        }
        let document = match row {
            Some(row) => rows.take(row)?,
            None => {
                let Some(document) = tx.fetch_reference(&record)? else {
                    return Ok(Step::NeedTime);
                };
                *fetched += 1;
                document
            }
        };
        // Each branch has passed this immutable key. Only buffered references
        // can recur, so deduplication remains bounded by branch count.
        Ok(Step::Advanced((key, document, record.record_id())))
    }
}

type BranchRow = (Vec<u8>, Document, Option<i64>);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{query::Query, storage::Store};
    use bson::{doc, Bson};

    #[test]
    fn branch_work_counts_and_result_steps_match_pinned_reference() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let samples = [
            vec![],
            vec![1],
            vec![5],
            vec![9],
            vec![1, 5, 9],
            (0..13).collect(),
            vec![4, 7, 8, 11],
            vec![0, 2, 4, 6, 8, 10, 12],
        ];
        let left = doc! {"_id": {"$gte": 4, "$lt": 6}};
        let right = doc! {"_id": {"$gt": 6, "$lt": 10}};
        let queries = [
            doc! {"$or": [left.clone(), right.clone()]},
            doc! {"$or": [{"_id": {"$gte": 4, "$lt": 8}}, right.clone()]},
            doc! {"$or": [{"_id": {"$gte": 1, "$lt": 8}},
            {"_id": {"$gt": 3, "$lt": 10, "$type": "int"}}]},
            doc! {"$or": [{"_id": {"$gte": 1, "$lt": 8, "$mod": [2, 0]}},
            {"_id": {"$gt": 3, "$lt": 10, "$mod": [2, 1]}}]},
            doc! {"$or": [{"_id": {"$gte": 4, "$lt": 6}, "flag": 1},
            {"_id": {"$gt": 6, "$lt": 10}, "flag": 0}]},
            doc! {"$or": [left, right.clone()], "flag": 1},
            doc! {"$or": [{"_id": {"$in": [1, 5, 9], "$gte": 4}}, right]},
            doc! {"$or": [{"_id": {"$gt": 3}, "flag": 1},
            {"_id": {"$lt": 10}, "flag": 0}]},
        ];
        for (sample, identifiers) in samples.iter().enumerate() {
            store
                .transaction(&mut worker, |tx| {
                    let collection = sample.to_string();
                    tx.create_collection("steps", &collection)?;
                    for id in identifiers {
                        tx.insert("steps", &collection, &doc! {"_id": *id, "flag": id % 2})?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        let mut cases = 0;
        for line in include_str!("../tests/fixtures/branch_work.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let fields: Vec<_> = line.split('\t').collect();
            let query: usize = fields[1].parse().unwrap();
            let order = match fields[2] {
                "0" => Order::Sequential,
                "1" => Order::Sorted(false),
                "-1" => Order::Sorted(true),
                _ => unreachable!(),
            };
            let plan = Query::parse(&queries[query])
                .unwrap()
                .identifier_branches()
                .unwrap()
                .unwrap_or_else(|| panic!("expected branch plan: {line}"));
            let mut cursor = Cursor::new(plan, order);
            let mut works = 0;
            let mut waits = 0;
            let mut rows = Vec::new();
            let mut positions = Vec::new();
            loop {
                works += 1;
                assert!(works < 100, "nonterminating cursor: {line}");
                match store
                    .transaction(&mut worker, |tx| cursor.work(tx, "steps", fields[0]))
                    .unwrap()
                {
                    Step::Advanced((_, document)) => {
                        rows.push(document.get_i32("_id").unwrap());
                        positions.push(works);
                    }
                    Step::NeedTime => waits += 1,
                    Step::Eof => break,
                }
            }
            let expected_works: usize = fields[3].parse().unwrap();
            let expected_waits: usize = fields[4].parse().unwrap();
            let expected_rows: Vec<i32> = fields[5]
                .split(',')
                .filter(|v| *v != "-")
                .map(|v| v.parse().unwrap())
                .collect();
            let expected_positions: Vec<usize> = fields[6]
                .split(',')
                .filter(|v| *v != "-")
                .map(|v| v.parse().unwrap())
                .collect();
            assert_eq!(
                (works, waits, rows, positions),
                (
                    expected_works,
                    expected_waits,
                    expected_rows,
                    expected_positions
                ),
                "{line}"
            );
            assert!(cursor.exhausted(), "{line}");
            cases += 1;
        }
        assert_eq!(cases, 192);
    }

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
