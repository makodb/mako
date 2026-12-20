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

type Hit = (RecordRef, Document, Option<Document>);

struct Trial {
    register: Option<(crate::plan_cache::Namespace, crate::plan_cache::Key)>,
    pending: VecDeque<Hit>,
    prepared: bool,
    exhausted: bool,
}

pub(crate) struct Scan {
    terms: std::vec::IntoIter<Bson>,
    bounds: Vec<Bounds>,
    term: usize,
    current: Option<Secondary>,
    slots: Slots,
    alternatives: VecDeque<(Alternative, Query)>,
    pub(crate) competition: Option<Box<[Index; 2]>>,
    trial: Option<Box<Trial>>,
    verify: Option<Box<Query>>,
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
            verify: (!alternatives.is_empty()).then(|| Box::new(query.clone())),
            alternatives: if alternatives.is_empty() {
                VecDeque::new()
            } else {
                alternatives
                    .into_iter()
                    .zip(query.text_alternatives())
                    .collect()
            },
            competition: None,
            trial: None,
            seen: RecordSet::new(),
            profile: None,
        })
    }

    pub(crate) fn num_terms(&self) -> usize {
        self.terms.len()
    }

    // A text score is metadata and contributes no document field to
    // the shape. A later projection of the same fields can consequently
    // reuse the scored query's whole-plan trial.
    pub(crate) fn prepare_trial(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        index: &Index,
        projection: &crate::projection::Projection,
        sort: Option<&crate::sort::Sort>,
        scored: bool,
    ) -> Result<()> {
        let Some(pair) = &self.competition else {
            return Ok(());
        };
        let Some(namespace) = tx.plan_cache_namespace(ns.0, ns.1)? else {
            return Ok(());
        };
        let predicate = self.verify.as_deref().expect("text disjunction");
        let fields = projection.cache_fields();
        let key = match sort {
            Some(s) => crate::plan_cache::Key::sorted(predicate, fields, s, false)?,
            None => crate::plan_cache::Key::new(predicate, fields, None, false)?,
        }
        .with_secondary(index)
        .with_secondary(&pair[1]);
        let cached = tx.plan_cache()?.get(&namespace, &key).is_some();
        if scored || cached {
            self.trial = Some(Box::new(Trial {
                register: (!cached).then_some((namespace, key)),
                pending: VecDeque::new(),
                prepared: false,
                exhausted: false,
            }));
        }
        Ok(())
    }

    pub(crate) fn trial_drained(&self) -> bool {
        self.trial
            .as_ref()
            .is_some_and(|t| t.exhausted && t.pending.is_empty())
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

    pub(crate) fn into_alternatives(self) -> VecDeque<Alternative> {
        self.alternatives
            .into_iter()
            .map(|(plan, _)| plan)
            .collect()
    }

    pub(crate) fn secondary_ids(&self) -> impl Iterator<Item = [u8; 12]> + '_ {
        self.alternatives.iter().filter_map(|(plan, _)| match plan {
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
        Ok(self
            .next_keyed(tx, database, collection, index, false)?
            .map(|(record, doc, _)| (record, doc)))
    }

    pub(crate) fn next_keyed(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: &Index,
        return_key: bool,
    ) -> Result<Option<Hit>> {
        if let Some(mut trial) = self.trial.take() {
            if !trial.prepared {
                // Keep a bounded prefix, including an observed EOF. A
                // full batch can close only if the winner saw that EOF.
                let mut bytes = 0;
                while trial.pending.len() < 101 && bytes < 1024 * 1024 {
                    let Some(hit) = self.advance(tx, database, collection, index, return_key)?
                    else {
                        trial.exhausted = true;
                        break;
                    };
                    bytes += crate::codec::encode(&hit.1)?.len();
                    trial.pending.push_back(hit);
                }
                if let Some((namespace, key)) = trial.register.take() {
                    tx.plan_cache()?.record(
                        namespace,
                        key,
                        crate::plan_cache::Plan {
                            index: 0,
                            works: trial.pending.len()
                                + self.duplicates
                                + usize::from(trial.exhausted),
                        },
                    );
                }
                trial.prepared = true;
            }
            let next = trial.pending.pop_front();
            if next.is_some() || trial.exhausted {
                self.trial = Some(trial);
                return Ok(next);
            }
        }
        self.advance(tx, database, collection, index, return_key)
    }

    fn advance(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: &Index,
        return_key: bool,
    ) -> Result<Option<Hit>> {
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
                match self.alternatives.front_mut().map(|(plan, _)| plan) {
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
                    let identity = record.dedup_key();
                    let duplicate = if self.verify.is_some() {
                        self.seen.contains(&identity)?
                    } else {
                        !self.seen.insert(identity)?
                    };
                    if duplicate {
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
                        // Do not consume an identity for the union until this
                        // branch has verified the document. A phrase can
                        // reject a record returned later by the _id index.
                        let mut entry = None;
                        if let Some(query) = &self.verify {
                            if self.current.is_some() {
                                if query.text_score(&doc)?.is_none() {
                                    continue;
                                }
                            } else if let Some((plan, branch)) = self.alternatives.front() {
                                if !branch.matches(&doc)? {
                                    continue;
                                }
                                if return_key {
                                    entry = Some(match plan {
                                        Alternative::Primary(_) => {
                                            crate::collation::identifier_key(
                                                doc.get("_id").unwrap(),
                                            )?
                                        }
                                        Alternative::Secondary(other, scan) => {
                                            other.key_document(&doc, &key, &scan.plan)?
                                        }
                                    });
                                }
                            }
                            self.seen.insert(record.dedup_key())?;
                        }
                        return Ok(Some((record, doc, entry)));
                    }
                }
            }
        }
    }
}
