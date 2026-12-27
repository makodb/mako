//! Cold identifier-plan trials. Each candidate advances one executor step per
//! round and owns its projected results before the cursor becomes visible.
use crate::{
    cursor_batch::Budget,
    error::{Error, Result},
    expression_value::storage::{Row, Rows},
    expression_value::Value,
    index_branches::{Cursor, Order},
    index_scan::Step,
    pipeline_stage::Transform,
    plan_cache::{Key as CacheKey, Namespace as CacheNamespace, Plan as CachedPlan},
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
        metadata: crate::aggregate::Metadata,
    },
}

impl Output {
    pub(crate) fn raw(empty: bool) -> Self {
        Self::Pipeline {
            transform: None,
            projection: None,
            empty,
            materialized: false,
            metadata: Default::default(),
        }
    }

    pub(crate) fn needs_index_key(&self) -> bool {
        match self {
            Self::Find { projection, .. } => projection.needs_index_key(),
            Self::Pipeline { metadata, .. } => metadata.index_key,
        }
    }

    pub fn cache_fields(&self) -> Vec<bson::FieldName> {
        match self {
            Self::Find { projection, .. } => projection.cache_fields(),
            Self::Pipeline { empty: true, .. } => Vec::new(),
            Self::Pipeline {
                projection: Some(projection),
                ..
            } => projection.cache_fields(),
            Self::Pipeline {
                transform: Some(transform),
                ..
            } => match transform.as_ref() {
                Transform::Project(projection) => projection.cache_fields(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    pub(crate) fn apply_record(
        &self,
        document: Document,
        id: Option<i64>,
        key: Option<Document>,
    ) -> Result<Value> {
        match self {
            Self::Find { query, projection } => {
                projection.apply_shared_record(document, query, id, key)
            }
            Self::Pipeline {
                transform,
                projection,
                empty,
                materialized,
                metadata,
            } => {
                let mut value = metadata.trial_input(document, id, key)?;
                if *materialized {
                    value.enable_cursor_cache();
                }
                if let Some(transform) = transform {
                    value = transform
                        .apply(&value)?
                        .with_metadata(&value.without_record_id());
                }
                if let Some(projection) = projection {
                    value = projection.apply_pipeline(&value)?.with_metadata(&value);
                }
                if *empty {
                    return Ok(Value::object(Vec::new()));
                }
                Ok(value)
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
    fn new(plan: IdentifierBranches, reverse: Option<bool>, cardinality: Vec<Cardinality>) -> Self {
        let order = if plan.branches.len() == 1 {
            Order::Single(reverse.unwrap_or(false))
        } else {
            reverse.map_or(Order::Sequential, Order::Sorted)
        };
        Self {
            cursor: Cursor::new(plan, order),
            cardinality,
            works: 0,
            results: VecDeque::new(),
        }
    }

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
    ) -> Result<Step<Value>> {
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
        output
            .apply_record(document, self.cursor.last_record_id, None)
            .map(Step::Advanced)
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
    pending: Option<Value>,
    result_budget: usize,
    prepared: bool,
    plans: Option<[IdentifierBranches; 2]>,
    reverse: Option<bool>,
    cardinality: Vec<Cardinality>,
    cache_key: Option<CacheKey>,
    replay: bool,
}

impl Executor {
    pub(crate) fn set_source_metadata(&mut self, requested: &crate::aggregate::Metadata) {
        if let Output::Pipeline { metadata, .. } = &mut self.output {
            *metadata = requested.clone();
        }
    }

    pub fn diagnostic_query(&self) -> &Query {
        match &self.output {
            Output::Find { query, .. } => query,
            _ => unreachable!("find diagnostic on a pipeline executor"),
        }
    }

    pub fn with_replay(mut self, replay: bool) -> Self {
        self.replay = replay;
        self
    }

    pub fn with_cache(mut self, key: Option<CacheKey>) -> Self {
        self.cache_key = key;
        self
    }

    pub fn set_api_strict(&mut self, strict: bool) {
        if let Some(key) = &mut self.cache_key {
            key.api_strict = strict;
        }
    }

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
                .iter()
                .cloned()
                .map(|plan| Candidate::new(plan, reverse, cardinality.clone()))
                .collect(),
            plans: Some(plans),
            reverse,
            cardinality,
            cache_key: None,
            replay: false,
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
        self.prepare_inner(tx, database, collection)
            .map_err(Error::before_execution)
    }

    fn prepare_inner(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        if self.prepared {
            return Ok(());
        }
        let namespace = if self.cache_key.is_some() {
            tx.collection_generation(database, collection)?
                .map(|generation| CacheNamespace {
                    database: database.into(),
                    collection: collection.into(),
                    generation,
                })
        } else {
            None
        };
        let cached = if let (Some(namespace), Some(key)) = (&namespace, &self.cache_key) {
            tx.plan_cache()?.get(namespace, key)
        } else {
            None
        };
        let mut selected = None;
        if let Some(plan) = cached {
            if self.work_cached(tx, database, collection, plan)? {
                selected = Some(plan.index);
            } else {
                tx.plan_cache()?.deactivate(
                    namespace.as_ref().unwrap(),
                    self.cache_key.as_ref().unwrap(),
                );
                self.candidates[plan.index] = Candidate::new(
                    self.plans.as_ref().unwrap()[plan.index].clone(),
                    self.reverse,
                    self.cardinality.clone(),
                );
                self.rows = Rows::new();
            }
        }
        let best = if let Some(index) = selected {
            index
        } else {
            let started = std::time::Instant::now();
            let result = self.work_candidates(tx, database, collection);
            crate::server_admin::Metrics::plan_trial(
                started,
                self.candidates.iter().map(|c| c.works),
            );
            result.map_err(|error| {
                error.with_context("error while multiplanner was selecting best plan")
            })?;
            let index = self.best_candidate();
            if let (Some(namespace), Some(key)) = (namespace, &self.cache_key) {
                let top = &self.candidates[index];
                let tied = self
                    .candidates
                    .iter()
                    .filter(|c| (c.score() - top.score()).abs() <= 1e-10)
                    .count()
                    > 1;
                let plans = self
                    .plans
                    .as_ref()
                    .expect("cold trial retains all branches");
                let trials = self
                    .candidates
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let bonus = tied
                            && (c.score() - top.score()).abs() <= 1e-10
                            && c.cursor.documents_fetched() == top.cursor.documents_fetched();
                        (
                            i,
                            crate::plan_cache::stats::Trial {
                                score: c.score() + f64::from(bonus) * 0.0001,
                                works: c.works,
                                returned: c.results.len(),
                                fetched: c.cursor.documents_fetched(),
                                keys: c.cursor.keys_examined(),
                                branches: plans[i].branches.len(),
                                reversed: self.reverse.unwrap_or(false),
                                sorted: self.reverse.is_some(),
                            },
                        )
                    })
                    .collect();
                let info = crate::plan_cache::stats::trial_info(key, |_| None, index, trials);
                tx.plan_cache()?.record_trial(
                    namespace,
                    key.clone(),
                    CachedPlan {
                        index,
                        works: self.candidates[index].works,
                    },
                    info,
                );
            }
            index
        };
        if self.replay {
            self.candidates[best] = Candidate::new(
                self.plans.as_ref().unwrap()[best].clone(),
                self.reverse,
                self.cardinality.clone(),
            );
            self.rows = Rows::new();
            for candidate in &mut self.candidates {
                candidate.results.clear();
            }
        }
        self.plans = None;
        self.cardinality.clear();
        self.candidates.swap(0, best);
        for candidate in self.candidates.drain(1..) {
            for row in candidate.results {
                self.rows.discard(row);
            }
        }
        self.prepared = true;
        Ok(())
    }

    fn work_cached(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        plan: CachedPlan,
    ) -> Result<bool> {
        let candidate = &mut self.candidates[plan.index];
        for _ in 0..plan.works.saturating_mul(10) {
            match candidate.work(tx, database, collection, &self.output)? {
                Step::Advanced(value) => {
                    candidate.results.push_back(self.rows.push(&value)?);
                    if candidate.results.len() >= self.result_budget {
                        return Ok(true);
                    }
                }
                Step::Eof => return Ok(true),
                Step::NeedTime => (),
            }
        }
        Ok(false)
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
            for candidate in &mut self.candidates {
                match candidate.work(tx, database, collection, &self.output)? {
                    Step::Advanced(document) => {
                        candidate.results.push_back(self.rows.push(&document)?);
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
    ) -> Result<Option<Value>> {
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
            let Some(value) = self.next(tx, database, collection)? else {
                break;
            };
            value.check_size(Some(crate::expression::MAX_RESULT_BYTES))?;
            if !budget.accepts(value.bytes()) {
                self.pending = Some(value);
                break;
            }
            budget.push(value.bytes());
            let Bson::Document(document) =
                value.materialize(crate::expression::MAX_RESULT_BYTES)?
            else {
                unreachable!("find projection produces documents")
            };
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
    fn cached_trial_replans_without_retaining_rejected_outputs() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 1..=64 {
                    tx.insert("cache", "rows", &doc! {"_id":id,"value":"before"})?;
                }
                Ok(())
            })
            .unwrap();
        let query = Query::parse(&doc! {"$and":[
            {"$or":[{"_id":{"$gte":1,"$lt":33}},{"_id":{"$gte":34,"$lt":65}}]},
            {"_id":{"$lte":64}}
        ]})
        .unwrap();
        let projection = Projection::parse(&doc! {}).unwrap();
        let key = CacheKey::new(&query, projection.cache_fields(), None, false).unwrap();
        let build = |limit| {
            Executor::new(
                query.identifier_trials().unwrap().unwrap(),
                None,
                query.clone(),
                projection.clone(),
                0,
                limit,
            )
            .with_cache(Some(key.clone()))
        };
        for _ in 0..2 {
            let mut trial = build(1);
            let (rows, more) = store
                .transaction(&mut worker, |tx| {
                    trial.page(tx, "cache", "rows", 1, Budget::find(true))
                })
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert!(!more);
        }
        let namespace = store
            .transaction(&mut worker, |tx| {
                Ok(CacheNamespace {
                    database: "cache".into(),
                    collection: "rows".into(),
                    generation: tx.collection_generation("cache", "rows")?.unwrap(),
                })
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| Ok(tx.plan_cache()?.get(&namespace, &key)))
                .unwrap()
                .unwrap()
                .works,
            1
        );
        let mut trial = build(0);
        store
            .transaction(&mut worker, |tx| trial.prepare(tx, "cache", "rows"))
            .unwrap();
        assert_eq!(trial.candidates[0].results.len(), 63);
        assert!(store
            .transaction(&mut worker, |tx| Ok(tx.plan_cache()?.get(&namespace, &key)))
            .unwrap()
            .is_none());
        store
            .transaction(&mut worker, |tx| {
                for id in 1..=64 {
                    tx.delete("cache", "rows", &Bson::Int32(id))?;
                    tx.insert("cache", "rows", &doc! {"_id":id,"value":"updated"})?;
                }
                Ok(())
            })
            .unwrap();
        let (rows, more) = store
            .transaction(&mut worker, |tx| {
                trial.page(tx, "cache", "rows", 100, Budget::find(false))
            })
            .unwrap();
        assert!(!more);
        let mut ids: Vec<_> = rows
            .iter()
            .map(|row| {
                assert_eq!(row.get_str("value"), Ok("before"));
                row.get_i32("_id").unwrap()
            })
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, (1..=64).filter(|id| *id != 33).collect::<Vec<_>>());
    }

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
