//! Cold identifier-plan trials. Each candidate advances one executor step per
//! round and owns its projected results before the cursor becomes visible.
use crate::{
    branch_rows::{Row, Rows},
    cursor_batch::Budget,
    error::Result,
    expression_value::Value,
    index_branches::{Cursor, Order},
    index_scan::Step,
    pipeline_stage::Transform,
    projection::Projection,
    query::{bounds::IdentifierBranches, Query},
    storage::DocumentTransaction,
};
use bson::{Bson, Document};
use std::collections::VecDeque;

const MAX_RESULTS: usize = 101;
const MIN_WORKS: usize = 10_000;

#[derive(Clone)]
pub(crate) enum Cardinality {
    Skip(u64),
    Limit(u64),
}

pub(crate) enum Output {
    Find {
        query: Box<Query>,
        projection: Box<Projection>,
    },
    Pipeline {
        transform: Option<Box<Transform>>,
        projection: Option<Box<Projection>>,
        empty: bool,
        materialized: bool,
    },
}

impl Output {
    fn apply(&self, document: Document) -> Result<Document> {
        match self {
            Self::Find { query, projection } => projection.apply(document, query),
            Self::Pipeline {
                transform,
                projection,
                empty,
                materialized,
            } => {
                let mut value = Value::from_document(document)?;
                if *materialized {
                    value.enable_cursor_cache();
                }
                if let Some(transform) = transform {
                    value = transform.apply(&value)?;
                }
                if let Some(projection) = projection {
                    value = projection.apply_pipeline(&value)?;
                }
                if *empty {
                    return Ok(Document::new());
                }
                let Bson::Document(document) =
                    value.materialize(crate::expression::MAX_RESULT_BYTES)?
                else {
                    unreachable!("pipeline source produces documents")
                };
                Ok(document)
            }
        }
    }
}

struct Candidate {
    cursor: Cursor,
    cardinality: Vec<Cardinality>,
    works: usize,
    results: VecDeque<Row>,
}

impl Candidate {
    fn exhausted(&self) -> bool {
        self.cardinality
            .iter()
            .any(|stage| matches!(stage, Cardinality::Limit(0)))
            || self.cursor.exhausted()
    }

    fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        output: &Output,
    ) -> Result<Step<Document>> {
        self.works += 1;
        if self.exhausted() {
            return Ok(Step::Eof);
        }
        let mut no_skip = 0;
        let pushed_skip = match self.cardinality.first_mut() {
            Some(Cardinality::Skip(count)) if self.cursor.can_skip_keys() => count,
            _ => &mut no_skip,
        };
        let document = match self
            .cursor
            .work_with_skip(tx, database, collection, pushed_skip)?
        {
            Step::Advanced((_, document)) => document,
            Step::NeedTime => return Ok(Step::NeedTime),
            Step::Eof => return Ok(Step::Eof),
        };
        for stage in &mut self.cardinality {
            match stage {
                Cardinality::Skip(remaining) if *remaining != 0 => {
                    *remaining -= 1;
                    return Ok(Step::NeedTime);
                }
                Cardinality::Skip(_) => (),
                Cardinality::Limit(remaining) => *remaining -= 1,
            }
        }
        output.apply(document).map(Step::Advanced)
    }

    fn score(&self) -> f64 {
        // These candidates all fetch, avoid blocking sorts and use one index.
        // Their no-sort/no-intersection bonuses are therefore equal. Covered
        // and blocking-sort candidates need their own stage-aware scoring.
        let advances = self.results.len();
        let epsilon = (1.0 / (10 * advances.max(1)) as f64).min(0.0001);
        1.0 + advances as f64 / self.works.max(1) as f64
            + 2.0 * epsilon
            + f64::from(self.exhausted())
    }
}

pub(crate) struct Executor {
    candidates: Vec<Candidate>,
    output: Output,
    rows: Rows,
    pending: Option<Document>,
    result_budget: usize,
    prepared: bool,
}

impl Executor {
    pub fn new(
        plans: [IdentifierBranches; 2],
        reverse: Option<bool>,
        query: Query,
        projection: Projection,
        skip: usize,
        limit: usize,
    ) -> Self {
        let mut cardinality = vec![Cardinality::Skip(skip as u64)];
        if limit != 0 {
            cardinality.push(Cardinality::Limit(limit as u64));
        }
        Self::with_output(
            plans,
            reverse,
            Output::Find {
                query: Box::new(query),
                projection: Box::new(projection),
            },
            cardinality,
        )
    }

    pub fn with_output(
        plans: [IdentifierBranches; 2],
        reverse: Option<bool>,
        output: Output,
        cardinality: Vec<Cardinality>,
    ) -> Self {
        let mut maximum: Option<u64> = None;
        for stage in &cardinality {
            maximum = match stage {
                Cardinality::Skip(count) => maximum.map(|old| old.saturating_sub(*count)),
                Cardinality::Limit(count) => Some(maximum.map_or(*count, |old| old.min(*count))),
            };
        }
        Self {
            candidates: plans
                .into_iter()
                .map(|plan| {
                    let order = if plan.branches.len() == 1 {
                        Order::Single(reverse.unwrap_or(false))
                    } else {
                        reverse.map_or(Order::Sequential, Order::Sorted)
                    };
                    Candidate {
                        cursor: Cursor::new(plan, order),
                        cardinality: cardinality.clone(),
                        works: 0,
                        results: VecDeque::new(),
                    }
                })
                .collect(),
            output,
            rows: Rows::new(),
            pending: None,
            result_budget: maximum
                .map_or(MAX_RESULTS, |limit| limit.min(MAX_RESULTS as u64) as usize),
            prepared: false,
        }
    }

    pub fn prepare(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        if self.prepared {
            return Ok(());
        }
        self.work_candidates(tx, database, collection)?;
        let best = self.best_candidate();
        self.candidates.swap(0, best);
        for candidate in self.candidates.drain(1..) {
            for row in candidate.results {
                self.rows.discard(row);
            }
        }
        self.prepared = true;
        Ok(())
    }

    fn work_candidates(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        let mut max_works = MIN_WORKS;
        let mut round = 0;
        loop {
            let mut done = false;
            for (index, candidate) in self.candidates.iter_mut().enumerate() {
                match candidate.work(tx, database, collection, &self.output)? {
                    Step::Advanced(document) => {
                        let slot = index * MAX_RESULTS + candidate.results.len();
                        candidate
                            .results
                            .push_back(self.rows.push(slot, &document)?);
                        done |= candidate.results.len() >= self.result_budget;
                    }
                    Step::Eof => done = true,
                    Step::NeedTime => (),
                }
            }
            round += 1;
            if done {
                break;
            }
            if round == MIN_WORKS {
                max_works = max_works
                    .max((0.3 * tx.identifier_record_count(database, collection)? as f64) as usize);
            }
            if round >= max_works {
                break;
            }
        }
        Ok(())
    }

    fn best_candidate(&self) -> usize {
        let mut best = 0;
        for index in 1..self.candidates.len() {
            let candidate = &self.candidates[index];
            let winner = &self.candidates[best];
            let difference = candidate.score() - winner.score();
            if difference > 1e-10
                || (difference.abs() <= 1e-10
                    && candidate.cursor.documents_fetched() < winner.cursor.documents_fetched())
            {
                best = index;
            }
        }
        best
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<Document>> {
        if let Some(document) = self.pending.take() {
            return Ok(Some(document));
        }
        let candidate = &mut self.candidates[0];
        if let Some(row) = candidate.results.pop_front() {
            return self.rows.take(row).map(Some);
        }
        loop {
            match candidate.work(tx, database, collection, &self.output)? {
                Step::Advanced(document) => return Ok(Some(document)),
                Step::NeedTime => (),
                Step::Eof => return Ok(None),
            }
        }
    }

    pub fn drained(&self) -> bool {
        let candidate = &self.candidates[0];
        self.pending.is_none() && candidate.results.is_empty() && candidate.exhausted()
    }

    pub fn page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        size: usize,
        mut budget: Budget,
    ) -> Result<(Vec<Document>, bool)> {
        self.prepare(tx, database, collection)?;
        let mut batch = Vec::new();
        while batch.len() < size {
            let Some(document) = self.next(tx, database, collection)? else {
                break;
            };
            let bytes = crate::codec::encode(&document)?.len();
            if !budget.accepts(bytes) {
                self.pending = Some(document);
                break;
            }
            budget.push(bytes);
            batch.push(document);
        }
        let candidate = &self.candidates[0];
        let more =
            self.pending.is_some() || !candidate.results.is_empty() || !candidate.exhausted();
        Ok((batch, more))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;
    use bson::doc;

    #[test]
    fn trial_work_and_selection_match_pinned_reference() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 1..=300 {
                    tx.insert("trials", "rows", &doc! {"_id": id, "value": "before"})?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx
                    .identifier_record_count("trials", "rows"))
                .unwrap(),
            300
        );
        let mut count = 0;
        for line in include_str!("../tests/fixtures/trial_work.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let columns: Vec<_> = line.split('\t').collect();
            let intervals = match columns[0] {
                "dense" => [(1, 151), (152, 301)],
                "sparse" => [(250, 280), (290, 300)],
                "empty" => [(350, 380), (390, 400)],
                _ => unreachable!(),
            };
            let branches: Vec<_> = intervals
                .into_iter()
                .map(|(a, b)| doc! {"_id": {"$gte": a, "$lt": b}})
                .collect();
            let query = Query::parse(&doc! {"$and": [
                {"$or": branches}, {"_id": {"$lte": 300}}
            ]})
            .unwrap();
            let direction = match columns[1] {
                "0" => None,
                "1" => Some(false),
                "-1" => Some(true),
                _ => unreachable!(),
            };
            let mut executor = Executor::new(
                query.identifier_trials().unwrap().unwrap(),
                direction,
                query,
                Projection::parse(&doc! {}).unwrap(),
                columns[2].parse().unwrap(),
                columns[3].parse().unwrap(),
            );
            store
                .transaction(&mut worker, |tx| {
                    executor.work_candidates(tx, "trials", "rows")
                })
                .unwrap();
            for (index, candidate) in executor.candidates.iter().enumerate() {
                let expected: Vec<usize> = columns[5 + index * 5..9 + index * 5]
                    .iter()
                    .map(|value| value.parse().unwrap())
                    .collect();
                assert_eq!(
                    [
                        candidate.works,
                        candidate.results.len(),
                        candidate.cursor.documents_fetched(),
                        usize::from(candidate.exhausted())
                    ],
                    expected.as_slice(),
                    "candidate {index}: {line}"
                );
                let score: f64 = columns[9 + index * 5].parse().unwrap();
                assert!(
                    (candidate.score() - score).abs() < 1e-10,
                    "candidate {index} score {} != {score}: {line}",
                    candidate.score()
                );
            }
            assert_eq!(
                executor.best_candidate(),
                columns[4].parse::<usize>().unwrap(),
                "{line}"
            );
            count += 1;
        }
        assert_eq!(count, 72);
    }

    #[test]
    fn spilled_projected_results_survive_replacements_and_response_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let old = "x".repeat(9 * 1024 * 1024);
        for id in [1, 5, 9] {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("owned", "rows", &doc! {"_id": id, "value": &old})?;
                    Ok(())
                })
                .unwrap();
        }
        let query = Query::parse(&doc! {"$and": [
            {"$or": [{"_id": {"$gte": 4, "$lt": 6}}, {"_id": {"$gt": 6, "$lt": 10}}]},
            {"_id": {"$lt": 10}}
        ]})
        .unwrap();
        let mut executor = Executor::new(
            query.identifier_trials().unwrap().unwrap(),
            Some(false),
            query,
            Projection::parse(&doc! {"_id": 0, "value": 1}).unwrap(),
            0,
            0,
        );
        assert_eq!(
            store
                .transaction(&mut worker, |tx| executor.page(
                    tx,
                    "owned",
                    "rows",
                    0,
                    Budget::find(true)
                ))
                .unwrap(),
            (vec![], true)
        );
        assert!(executor.candidates[0]
            .results
            .iter()
            .all(|row| matches!(row, Row::Disk { .. })));
        for id in [5, 9] {
            store
                .transaction(&mut worker, |tx| {
                    tx.delete("owned", "rows", &Bson::Int32(id))?;
                    tx.insert("owned", "rows", &doc! {"_id": id, "value": "replacement"})?;
                    Ok(())
                })
                .unwrap();
        }
        for more in [true, false] {
            let (batch, actual_more) = store
                .transaction(&mut worker, |tx| {
                    executor.page(tx, "owned", "rows", 100, Budget::find(false))
                })
                .unwrap();
            assert_eq!(batch, vec![doc! {"value": &old}]);
            assert_eq!(actual_more, more);
        }
        assert!(executor.drained());
    }
}
