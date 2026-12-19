//! Exact term-prefix seeks in the durable text index. Each term is read
//! backwards for score order, and the record set spans term and OR branches.
use crate::{
    error::{Error, Result},
    index_bounds::Bounds,
    index_scan::Step,
    merge_slots::Slots,
    query::Query,
    record_set::RecordSet,
    secondary_bounds::Plan,
    secondary_scan::Index,
    secondary_step::Scan as Secondary,
    storage::{DocumentTransaction, RecordRef},
};
use bson::{Bson, Document};
use std::collections::VecDeque;

#[derive(Default)]
pub(crate) struct Options {
    pub strict: bool,
    pub hinted: bool,
    pub natural_sort: bool,
    pub min_max: bool,
}

pub(crate) fn planning(reason: &str) -> Error {
    Error::new(291, "NoQueryExecutionPlans", reason).planning()
}

pub(crate) enum Alternative {
    Primary(crate::index_scan::Scan),
    Secondary(Index, Box<Secondary>),
}

pub(crate) struct Scan {
    terms: std::vec::IntoIter<Bson>,
    bounds: Vec<Bounds>,
    term: usize,
    current: Option<Secondary>,
    slots: Slots,
    alternatives: VecDeque<Alternative>,
    seen: RecordSet,
    profile: Option<Vec<TermStats>>,
    suffix: Option<Box<(Plan, Query)>>,
    duplicates: usize,
}

#[derive(Default)]
pub(crate) struct TermStats {
    pub work: crate::explain_work::Stats,
    pub keys: usize,
    pub seeks: usize,
}

impl Scan {
    pub(crate) fn new(
        query: &Query,
        index: &Index,
        prefix: Vec<Bson>,
        alternatives: VecDeque<Alternative>,
    ) -> Result<Self> {
        let terms = if query.trivially_false() {
            Vec::new()
        } else {
            query
                .text()
                .ok_or_else(|| planning("text query has no search predicate"))?
                .indexed_terms()
                .collect()
        }
        .into_iter();
        let term = prefix.len();
        let mut bounds = prefix
            .into_iter()
            .map(|value| crate::ordered_key::encode(&value).map(Bounds::point))
            .collect::<Result<Vec<_>>>()?;
        bounds.resize_with(index.spec.get_document("key").unwrap().len(), Bounds::all);
        Ok(Self {
            terms,
            suffix: if alternatives.is_empty() {
                query.text_suffix(index)?.map(Box::new)
            } else {
                None
            },
            duplicates: 0,
            bounds,
            term,
            current: None,
            slots: Slots::new(1),
            alternatives,
            seen: RecordSet::new(),
            profile: None,
        })
    }

    pub(crate) fn num_terms(&self) -> usize {
        self.terms.len()
    }

    pub(crate) fn duplicates(&self) -> usize {
        self.duplicates
    }

    pub(crate) fn suffix(&self) -> Option<&(Plan, Query)> {
        self.suffix.as_deref()
    }

    pub(crate) fn begin_profile(&mut self) {
        self.profile = Some(
            (0..self.num_terms())
                .map(|_| TermStats::default())
                .collect(),
        );
    }

    pub(crate) fn profile(&self) -> &[TermStats] {
        self.profile.as_deref().unwrap_or_default()
    }

    pub(crate) fn secondary_ids(&self) -> impl Iterator<Item = [u8; 12]> + '_ {
        self.alternatives.iter().filter_map(|plan| match plan {
            Alternative::Primary(_) => None,
            Alternative::Secondary(index, _) => Some(index.id),
        })
    }

    pub(crate) fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        for id in self.secondary_ids() {
            tx.validate_secondary_cursor(database, collection, &id)?;
        }
        Ok(())
    }

    pub(crate) fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: &Index,
    ) -> Result<Option<(RecordRef, Document)>> {
        loop {
            crate::session_cache::check_interrupt()?;
            if self.current.is_none() {
                if let Some(word) = self.terms.next() {
                    self.bounds[self.term] = Bounds::point(crate::ordered_key::encode(&word)?);
                    let plan = Plan::from_logical(index, self.bounds.clone())?;
                    self.current = Some(Secondary::new(plan, true, false, 0));
                }
            }
            let (step, source) = if let Some(scan) = &mut self.current {
                let start = self.profile.as_ref().map(|_| std::time::Instant::now());
                let step = scan.work(tx, index, &mut self.slots);
                if let (Some(start), Some(profile)) = (start, &mut self.profile) {
                    let pos = profile.len() - self.terms.len() - 1;
                    let stats = &mut profile[pos];
                    stats.work.record(&step, start.elapsed(), scan.exhausted());
                    stats.keys = scan.stats.keys;
                    stats.seeks = scan.stats.seeks;
                }
                (step?, Some(index))
            } else {
                match self.alternatives.front_mut() {
                    None => return Ok(None),
                    Some(Alternative::Primary(scan)) => {
                        (scan.work(tx, database, collection, false)?, None)
                    }
                    Some(Alternative::Secondary(other, scan)) => {
                        (scan.work(tx, other, &mut self.slots)?, Some(&*other))
                    }
                }
            };
            match step {
                Step::NeedTime => continue,
                Step::Eof => {
                    if self.current.take().is_none() {
                        self.alternatives.pop_front();
                    }
                }
                Step::Advanced((key, record)) => {
                    if !self.seen.insert(record.dedup_key())? {
                        self.duplicates += 1;
                        continue;
                    }
                    if let Some(filter) = &self.suffix {
                        if !matches!(
                            filter.0.step_check(&key, false)?,
                            crate::secondary_bounds::Check::Valid
                        ) {
                            continue;
                        }
                    }
                    let document = match source {
                        Some(index) => tx.fetch_secondary_reference(index, &key, &record)?,
                        None => tx.fetch_reference(&record)?,
                    };
                    if let Some(doc) = document {
                        return Ok(Some((record, doc)));
                    }
                }
            }
        }
    }
}
