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
    if index.wildcard.is_some() || index.spec.get_bool("sparse").unwrap_or(false) {
        return Ok(None);
    }
    // Aggregating incompatible multikey assignments produces unbounded
    // intervals. Inspect the candidate family before treating that aggregate
    // as an ordered plan: bounded alternatives may still require a sort.
    let mut blocking_alternative = false;
    for (plan, _, _) in query.secondary_read_fetch_plans(index)? {
        crate::session_cache::check_interrupt()?;
        if index_order(index, sort, &plan)?.is_none()
            && crate::secondary_merge::Merge::plan(index, &plan, sort).is_none()
        {
            blocking_alternative = true;
            break;
        }
    }
    let bounded = Plan::new(index, query)?;
    if !blocking_alternative
        && (index_order(index, sort, &bounded)?.is_some()
            || crate::secondary_merge::Merge::plan(index, &bounded, sort).is_some())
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
    let plans = query.secondary_read_fetch_plans(index)?;
    let dedup = index
        .paths
        .as_ref()
        .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()));
    let mut candidates = Vec::with_capacity(plans.len() + 1);
    let mut blocking = Vec::new();
    let mut has_whole = false;
    for (plan, prefix, filter) in plans {
        crate::session_cache::check_interrupt()?;
        has_whole |= plan
            .components
            .iter()
            .zip(&whole.components)
            .all(|(left, right)| left.logical == right.logical);
        let direction = index_order(index, sort, &plan)?;
        if direction.is_none() {
            blocking.push(candidates.len());
        }
        candidates.push((plan, prefix, direction.unwrap_or(false), filter));
    }
    if !has_whole {
        candidates.push((whole, 0, reverse, query.clone()));
    }
    let mut executor = Executor::with_output(candidates, dedup, output, cardinality);
    for position in blocking {
        executor = executor.with_blocking_sort(position, sort.clone(), allow_disk);
    }
    Ok(executor)
}

pub(crate) struct Blocking {
    pattern: Sort,
    allow_disk: bool,
    projection: Projection,
    sorter: Option<Sorter>,
    sorted: Option<Sorted>,
    done: bool,
    pub returned: u64,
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
            returned: 0,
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
        self.returned = 0;
    }

    pub fn loading(&self) -> bool {
        self.sorter.is_some()
    }

    pub fn load(&mut self, step: Step<crate::secondary_scan::Fetched>) -> Result<()> {
        match step {
            Step::Advanced((document, Some(output), id)) => self
                .sorter
                .as_mut()
                .unwrap()
                .push_indexed(document, output, id, &self.projection)?,
            Step::Advanced((document, None, id)) => {
                self.sorter
                    .as_mut()
                    .unwrap()
                    .push_record_id(document, &self.projection, id)?
            }
            Step::NeedTime => (),
            Step::Eof => self.sorted = Some(self.sorter.take().unwrap().finish()?),
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<crate::secondary_scan::Fetched>> {
        let document = self.sorted.as_mut().expect("loaded sort").next_record()?;
        self.done = document.is_none();
        self.returned += u64::from(document.is_some());
        Ok(document)
    }

    pub fn exhausted(&self) -> bool {
        self.done
    }
}
