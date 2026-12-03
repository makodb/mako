//! Cold trials for nonblocking FETCH/IXSCAN alternatives on one hinted index.
use crate::{
    cursor_batch::Budget,
    error::{Error, Result},
    expression_value::{
        storage::{Row, Rows},
        Value,
    },
    index_scan::Step,
    merge_slots::Slots,
    plan_trial::{Cardinality, Output},
    projection::Projection,
    query::Query,
    secondary_bounds::Plan,
    secondary_scan::Index,
    secondary_step::Scan,
    storage::DocumentTransaction,
};
use bson::{Bson, Document};
use std::collections::VecDeque;

const MIN_WORKS: usize = 10_000;
const MAX_RESULTS: usize = 101;

struct Candidate {
    index_position: usize,
    scan: Scan,
    filter: Query,
    prefix: u64,
    works: usize,
    fetched: usize,
    skip: usize,
    limit: Option<usize>,
    cardinality: Vec<Cardinality>,
    results: VecDeque<Row>,
    failed: bool,
}

impl Candidate {
    fn exhausted(&self) -> bool {
        self.limit == Some(0)
            || self
                .cardinality
                .iter()
                .any(|stage| matches!(stage, Cardinality::Limit(0)))
            || self.scan.exhausted()
    }

    fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
        slots: &mut Slots,
        output: &Output,
    ) -> Result<Step<Value>> {
        self.works += 1;
        if self.exhausted() {
            return Ok(Step::Eof);
        }
        let (key, record) = match self.scan.work(tx, index, slots)? {
            Step::Advanced(entry) => entry,
            Step::NeedTime => return Ok(Step::NeedTime),
            Step::Eof => return Ok(Step::Eof),
        };
        let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
            return Ok(Step::NeedTime);
        };
        self.fetched += 1;
        // Multikey eligibility keeps inexact covered predicates on FETCH.
        // Assigned exact predicates may be rechecked against the fetched row.
        if !self.filter.matches(&document)? {
            return Ok(Step::NeedTime);
        }
        if self.skip != 0 {
            self.skip -= 1;
            return Ok(Step::NeedTime);
        }
        if let Some(limit) = &mut self.limit {
            *limit -= 1;
        }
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
        let advanced = self.results.len();
        let epsilon = (1.0 / (10 * advanced.max(1)) as f64).min(0.0001);
        1.0 + advanced as f64 / self.works.max(1) as f64
            + 2.0 * epsilon
            + f64::from(self.exhausted())
    }
}

pub(crate) struct Executor {
    candidates: Vec<Candidate>,
    slots: Slots,
    rows: Rows,
    output: Output,
    result_budget: usize,
    pending: Option<Value>,
    prepared: bool,
    replay: Option<Vec<Cardinality>>,
}

impl Executor {
    pub fn new(
        plans: Vec<(Plan, u64, bool, Query)>,
        dedup: bool,
        query: Query,
        projection: Projection,
    ) -> Self {
        Self::with_output(
            plans,
            dedup,
            Output::Find {
                query: Box::new(query),
                projection: Box::new(projection),
            },
            Vec::new(),
        )
    }

    pub fn with_output(
        plans: Vec<(Plan, u64, bool, Query)>,
        dedup: bool,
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
            slots: Slots::new(plans.len()),
            candidates: plans
                .into_iter()
                .enumerate()
                .map(|(slot, (plan, prefix, reverse, filter))| Candidate {
                    index_position: 0,
                    scan: Scan::new(plan, reverse, dedup, slot),
                    filter,
                    prefix,
                    works: 0,
                    fetched: 0,
                    skip: 0,
                    limit: None,
                    cardinality: cardinality.clone(),
                    results: VecDeque::new(),
                    failed: false,
                })
                .collect(),
            rows: Rows::new(),
            output,
            result_budget: maximum
                .map_or(MAX_RESULTS, |limit| limit.min(MAX_RESULTS as u64) as usize),
            pending: None,
            prepared: false,
            replay: None,
        }
    }

    pub fn replay_after_selection(&mut self) {
        self.replay = Some(self.candidates[0].cardinality.clone());
    }

    pub fn with_index_positions(mut self, positions: &[usize]) -> Self {
        assert_eq!(positions.len(), self.candidates.len());
        for (candidate, position) in self.candidates.iter_mut().zip(positions) {
            candidate.index_position = *position;
        }
        self
    }

    pub fn prepare_across(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[Index],
        database: &str,
        collection: &str,
    ) -> Result<()> {
        let indexes: Vec<_> = indexes.iter().collect();
        self.prepare_inner(tx, &indexes, database, collection, 0, None)
            .map_err(Error::before_execution)
    }

    pub fn next_across(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[Index],
    ) -> Result<Option<Value>> {
        self.next(tx, &indexes[self.candidates[0].index_position])
    }

    pub fn prepare_write(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        mut indexes: Vec<Index>,
        database: &str,
        collection: &str,
    ) -> Result<crate::write_scan::Secondary> {
        for candidate in &mut self.candidates {
            candidate
                .scan
                .set_dedup_before_start(crate::write_scan::multikey(
                    &indexes[candidate.index_position],
                ));
        }
        self.prepare_across(tx, &indexes, database, collection)?;
        let candidate = self.candidates.pop().expect("winning write plan");
        let mut buffered = Slots::new(candidate.results.len());
        let count = candidate.results.len();
        // Resolve identities while still holding the trial's store transaction.
        // Later writes refetch these incarnations and recheck the full predicate.
        for (slot, row) in candidate.results.into_iter().enumerate() {
            let Bson::Document(document) = self
                .rows
                .take(row)?
                .materialize(crate::insert::MAX_STORED_BYTES)?
            else {
                unreachable!("write trial returns complete documents")
            };
            let record = tx.document_reference(database, collection, &document)?;
            buffered.set(slot, record.dedup_key())?;
        }
        Ok(crate::write_scan::Secondary {
            index: indexes.swap_remove(candidate.index_position),
            scan: candidate.scan,
            filter: candidate.filter,
            slots: self.slots,
            buffered,
            remaining: 0..count,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
        database: &str,
        collection: &str,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<()> {
        self.prepare_inner(tx, &[index], database, collection, skip, limit)
            .map_err(Error::before_execution)
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_inner(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[&Index],
        database: &str,
        collection: &str,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<()> {
        if self.prepared {
            return Ok(());
        }
        self.run_trials(tx, indexes, database, collection, skip, limit)
            .map_err(|error| {
                error.with_context("error while multiplanner was selecting best plan")
            })?;
        let best = self.best_candidate();
        // Slots retain original candidate identities even after ranking.
        for i in 0..self.candidates.len() {
            if i != best {
                self.slots.remove(i);
            }
        }
        self.candidates.swap(0, best);
        for candidate in self.candidates.drain(1..) {
            for row in candidate.results {
                self.rows.discard(row);
            }
        }
        if let Some(cardinality) = self.replay.take() {
            let candidate = &mut self.candidates[0];
            candidate.scan = candidate.scan.restart();
            candidate.cardinality = cardinality;
            candidate.skip = skip;
            candidate.limit = limit;
            candidate.results.clear();
            self.rows = Rows::new();
            self.slots = Slots::new(1);
        }
        self.prepared = true;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_trials(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[&Index],
        database: &str,
        collection: &str,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<()> {
        for candidate in &mut self.candidates {
            candidate.skip = skip;
            candidate.limit = limit;
        }
        let result_budget = limit.unwrap_or(MAX_RESULTS).min(self.result_budget);
        let mut max_works = MIN_WORKS;
        let mut round = 0;
        loop {
            let mut done = false;
            let mut failure = None;
            // Finish the entire round even after one candidate reaches EOF or
            // the result budget. Candidate order must not shorten its peers' trial.
            for candidate in &mut self.candidates {
                if candidate.failed {
                    continue;
                }
                match candidate.work(
                    tx,
                    indexes[candidate.index_position],
                    &mut self.slots,
                    &self.output,
                ) {
                    Ok(Step::Advanced(value)) => {
                        candidate.results.push_back(self.rows.push(&value)?);
                        done |= candidate.results.len() >= result_budget;
                    }
                    Ok(Step::NeedTime) => (),
                    Ok(Step::Eof) => done = true,
                    Err(error) if error.name == "QueryExceededMemoryLimitNoDiskUseAllowed" => {
                        candidate.failed = true;
                        for row in candidate.results.drain(..) {
                            self.rows.discard(row);
                        }
                        failure = Some(error);
                    }
                    Err(error) => return Err(error),
                }
            }
            if self.candidates.iter().all(|candidate| candidate.failed) {
                return Err(failure.unwrap_or_else(|| {
                    Error::new(1, "InternalError", "no viable secondary plan")
                }));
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
        let ranked = self.ranked_candidates();
        let mut best = ranked[0];
        for candidate in ranked.into_iter().skip(1) {
            if candidate.1 > best.1 + 1e-10 {
                best = candidate;
            }
        }
        best.0
    }

    fn ranked_candidates(&self) -> Vec<(usize, f64)> {
        let top = self
            .candidates
            .iter()
            .filter(|c| !c.failed)
            .map(Candidate::score)
            .fold(f64::NEG_INFINITY, f64::max);
        let tied: Vec<_> = self
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.failed && (c.score() - top).abs() <= 1e-10)
            .collect();
        let fetched = tied.iter().map(|(_, c)| c.fetched).min().unwrap();
        let prefix = tied.iter().map(|(_, c)| c.prefix).max().unwrap();
        tied.into_iter()
            .map(|(index, candidate)| {
                let score = candidate.score()
                    + f64::from(candidate.fetched == fetched) * 0.0001
                    + f64::from(candidate.prefix == prefix) * 0.0002;
                (index, score)
            })
            .collect()
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
    ) -> Result<Option<Value>> {
        if let Some(value) = self.pending.take() {
            return Ok(Some(value));
        }
        let candidate = &mut self.candidates[0];
        if let Some(row) = candidate.results.pop_front() {
            return self.rows.take(row).map(Some);
        }
        loop {
            match candidate.work(tx, index, &mut self.slots, &self.output)? {
                Step::Advanced(value) => return Ok(Some(value)),
                Step::NeedTime => (),
                Step::Eof => return Ok(None),
            }
        }
    }

    pub fn drained(&self) -> bool {
        self.prepared
            && self.pending.is_none()
            && self.candidates[0].results.is_empty()
            && self.candidates[0].exhausted()
    }

    pub fn page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
        size: usize,
        mut budget: Budget,
    ) -> Result<(Vec<Document>, bool)> {
        debug_assert!(self.prepared);
        let mut batch = Vec::new();
        while batch.len() < size {
            let Some(value) = self.next(tx, index)? else {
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
        let winner = &self.candidates[0];
        Ok((
            batch,
            self.pending.is_some() || !winner.results.is_empty() || !winner.exhausted(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        index_bounds::{Bounds, Endpoint},
        storage::Store,
    };
    use bson::doc;

    fn canonical(bounds: &Bounds) -> Bounds {
        crate::secondary_type_bounds::normalize(bounds.clone()).unwrap()
    }

    fn fields(value: &Bson) -> Vec<Bounds> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|field| {
                field
                    .as_array()
                    .unwrap()
                    .iter()
                    .fold(Bounds::empty(), |bounds, interval| {
                        let interval = interval.as_array().unwrap();
                        let endpoint = |i: usize| {
                            let value = interval[i].as_document().unwrap();
                            Endpoint::new(
                                crate::ordered_key::encode(
                                    if value.get_str("kind") == Ok("undefined") {
                                        &Bson::Undefined
                                    } else {
                                        value.get("value").unwrap()
                                    },
                                )
                                .unwrap(),
                                value.get_bool("inclusive").unwrap(),
                            )
                        };
                        bounds.union(Bounds::range(endpoint(0), endpoint(1)))
                    })
            })
            .collect()
    }

    #[test]
    fn secondary_trials_match_reference_work_and_winners() {
        run_fixture(include_str!("../tests/fixtures/secondary_trials.hex"));
    }

    #[test]
    fn secondary_predicate_trials_match_reference_work_and_winners() {
        run_fixture(include_str!("../tests/fixtures/secondary_predicates.hex"));
    }

    fn run_fixture(fixture: &str) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut previous = None;
        for (number, line) in fixture
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let bytes: Vec<_> = (0..line.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let group = case.get_i32("group").unwrap();
            let collection = format!("group{group}");
            if previous != Some(group) {
                for document in case.get_array("documents").unwrap() {
                    store
                        .transaction(&mut worker, |tx| {
                            tx.insert("trials", &collection, document.as_document().unwrap())
                        })
                        .unwrap();
                }
                let definition = crate::index_spec::normalize(&doc! {
                    "key":case.get_document("pattern").unwrap().clone(), "name":"candidate"
                })
                .unwrap();
                store
                    .create_indexes(&mut worker, "trials", &collection, &[definition])
                    .unwrap();
                previous = Some(group);
            }
            store
                .transaction(&mut worker, |tx| {
                    let index = tx
                        .resolve_secondary_hint("trials", &collection, &"candidate".into(), false)?
                        .unwrap();
                    let query = Query::parse(case.get_document("query").unwrap())?;
                    let plans = query
                        .secondary_trial_plans(&index)?
                        .unwrap_or_else(|| panic!("ineligible case {number}: {case:?}"));
                    let mut executor = Executor::new(
                        plans
                            .into_iter()
                            .map(|(plan, score, filter)| (plan, score, false, filter))
                            .collect(),
                        true,
                        query,
                        Projection::parse(&doc! {"_id":1})?,
                    );
                    executor.run_trials(tx, &[&index], "trials", &collection, 0, None)?;
                    let actual: Vec<_> = executor
                        .candidates
                        .iter()
                        .map(|candidate| {
                            (
                                candidate
                                    .scan
                                    .plan
                                    .components
                                    .iter()
                                    .map(|field| canonical(&field.logical))
                                    .collect::<Vec<_>>(),
                                (
                                    candidate.works,
                                    candidate.results.len(),
                                    candidate.exhausted(),
                                    candidate.fetched,
                                    candidate.scan.stats.keys,
                                    candidate.scan.stats.seeks,
                                    candidate.scan.stats.duplicates,
                                ),
                            )
                        })
                        .collect();
                    assert_eq!(
                        actual.len(),
                        case.get_array("candidates").unwrap().len(),
                        "case {number}"
                    );
                    for expected in case.get_array("candidates").unwrap() {
                        let expected = expected.as_document().unwrap();
                        let bounds = fields(expected.get("fields").unwrap());
                        let candidate = actual
                            .iter()
                            .find(|(plan, _)| *plan == bounds)
                            .unwrap_or_else(|| {
                                panic!("missing candidate case {number}: {bounds:?}")
                            });
                        let count = |name| expected.get_i32(name).unwrap() as usize;
                        assert_eq!(
                            candidate.1,
                            (
                                count("works"),
                                count("advanced"),
                                expected.get_bool("eof").unwrap(),
                                count("fetched"),
                                count("keys"),
                                count("seeks"),
                                count("duplicates")
                            ),
                            "case {number}: {:?}",
                            case.get_document("query")
                        );
                    }
                    let best = executor.best_candidate();
                    let expected = fields(case.get("winning").unwrap());
                    let expected_index = actual
                        .iter()
                        .position(|(plan, _)| *plan == expected)
                        .unwrap();
                    let ranked = executor.ranked_candidates();
                    let actual_score = ranked.iter().find(|(i, _)| *i == best).unwrap().1;
                    let expected_score = ranked
                        .iter()
                        .find(|(i, _)| *i == expected_index)
                        .unwrap_or_else(|| panic!("reference winner excluded in case {number}"))
                        .1;
                    // The reference groups object elemMatch scopes in a map
                    // ordered by expression addresses. Equally ranked scoped
                    // plans can consequently swap order between server runs.
                    assert!(
                        (actual_score - expected_score).abs() < 1e-10,
                        "winner score case {number}: {:?}",
                        case.get_document("query")
                    );
                    Ok(())
                })
                .unwrap();
        }
    }
}
