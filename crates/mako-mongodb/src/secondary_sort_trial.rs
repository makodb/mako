//! A bounded scan with a blocking sort can compete with an ordered whole-index scan.
use crate::{
    error::Result,
    index_scan::Step,
    plan_trial::{Cardinality, Output},
    projection::Projection,
    query::Query,
    secondary_bounds::Plan,
    secondary_scan::{index_order, Index},
    secondary_trial::Executor,
    sort::{Sort, Sorted, Sorter},
};
use bson::Document;

pub(crate) fn fallback(index: &Index, query: &Query, sort: &Sort) -> Result<Option<(Plan, bool)>> {
    if index.spec.get_bool("sparse").unwrap_or(false) {
        return Ok(None);
    }
    let bounded = Plan::new(index, query)?;
    if index_order(index, sort, &bounded)?.is_some()
        || crate::secondary_merge::Merge::plan(index, &bounded, sort).is_some()
    {
        return Ok(None);
    }
    let whole = Plan::new(index, &Query::parse(&Document::new())?)?;
    Ok(index_order(index, sort, &whole)?.map(|reverse| (whole, reverse)))
}

pub(crate) fn executor(
    index: &Index,
    query: &Query,
    sort: &Sort,
    output: Output,
    cardinality: Vec<Cardinality>,
    allow_disk: bool,
) -> Result<Executor> {
    let (whole, reverse) = fallback(index, query, sort)?.expect("eligible ordered fallback");
    let mut plans = query.secondary_fetch_plans(index)?;
    assert_eq!(
        plans.len(),
        1,
        "automatic selection excludes competing bounds"
    );
    let (bounded, prefix, filter) = plans.pop().unwrap();
    let dedup = index
        .paths
        .as_ref()
        .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()));
    Ok(Executor::with_output(
        vec![
            (bounded, prefix, false, filter),
            (whole, 0, reverse, query.clone()),
        ],
        dedup,
        output,
        cardinality,
    )
    .with_blocking_sort(0, sort.clone(), allow_disk))
}

pub(crate) struct Blocking {
    pattern: Sort,
    allow_disk: bool,
    projection: Projection,
    sorter: Option<Sorter>,
    sorted: Option<Sorted>,
    done: bool,
}

impl Blocking {
    pub fn new(pattern: Sort, allow_disk: bool) -> Self {
        Self {
            pattern,
            allow_disk,
            projection: Projection::parse(&Document::new()).expect("empty projection"),
            sorter: None,
            sorted: None,
            done: false,
        }
    }

    pub fn start(&mut self, skip: usize, limit: Option<usize>, cardinality: &[Cardinality]) {
        let mut offset = skip;
        let mut top = limit.and_then(|count| offset.checked_add(count));
        for stage in cardinality {
            match stage {
                Cardinality::Skip(count) => offset = offset.saturating_add(*count as usize),
                Cardinality::Limit(count) => {
                    if let Some(count) = offset.checked_add(*count as usize) {
                        top = Some(top.map_or(count, |old| old.min(count)));
                    }
                }
            }
        }
        self.sorter = Some(Sorter::new(self.pattern.clone(), self.allow_disk, top));
        self.sorted = None;
        self.done = false;
    }

    pub fn loading(&self) -> bool {
        self.sorter.is_some()
    }

    pub fn load(&mut self, step: Step<Document>) -> Result<()> {
        match step {
            Step::Advanced(document) => self
                .sorter
                .as_mut()
                .unwrap()
                .push(document, &self.projection)?,
            Step::NeedTime => (),
            Step::Eof => self.sorted = Some(self.sorter.take().unwrap().finish()?),
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<Document>> {
        let document = self.sorted.as_mut().expect("loaded sort").next()?;
        self.done = document.is_none();
        Ok(document)
    }

    pub fn exhausted(&self) -> bool {
        self.done
    }
}
