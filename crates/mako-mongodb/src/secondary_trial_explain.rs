//! Preserve the work done during a secondary scan competition before
//! releasing rejected candidate buffers. Continue the original winner.
use super::*;
use crate::explain::read::{index_fields, index_stage, IntersectionStats, Stats};
use bson::doc;

pub(crate) struct Trial {
    fields: Document,
    right: Option<Document>,
    filter: Document,
    pub stats: Stats,
    pub score: f64,
}

impl Trial {
    pub fn root(&self, stats: Option<&Stats>) -> Document {
        let mut root = doc! {"isCached":false};
        root.extend(self.render(stats));
        root
    }

    pub fn render(&self, stats: Option<&Stats>) -> Document {
        let Some(right) = &self.right else {
            return index_stage(&self.fields, false, Some(&self.filter), stats);
        };
        crate::explain::read::intersection_stage(&self.fields, right, &self.filter, stats)
    }
}

fn scan_stats(scan: &Scan, works: u64) -> Stats {
    Stats {
        works,
        keys: scan.stats.keys as u64,
        visited: (scan.stats.keys - scan.stats.duplicates) as u64,
        seeks: (scan.stats.seeks as u64).max(u64::from(works != 0 && scan.exhausted())),
        checks: scan.stats.duplicate_checks as u64,
        duplicates: scan.stats.duplicates as u64,
        stopped: !scan.exhausted(),
        ..Stats::default()
    }
}

impl Candidate {
    fn measured(&self, consumed: u64) -> Stats {
        let mut s = scan_stats(&self.scan, self.works as u64);
        s.docs = self.fetched as u64;
        s.visited = s.docs;
        s.matched = consumed + self.results.len() as u64;
        s.stopped = !self.exhausted();
        if let Some(rhs) = &self.intersection {
            s.keys += rhs.scan.stats.keys as u64;
            s.intersection = Some(Box::new(IntersectionStats {
                failed: rhs.failed,
                scans: [
                    scan_stats(&self.scan, rhs.works[0]),
                    scan_stats(&rhs.scan, rhs.works[1]),
                ],
            }));
        }
        s
    }
}

impl Executor {
    pub(crate) fn explain_candidates(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        indexes: &[Index],
        query: &Query,
    ) -> Result<Vec<Trial>> {
        debug_assert!(self.cache_key.is_none());
        let indexes: Vec<_> = indexes.iter().collect();
        let best = self.prepare_choice(tx, &indexes, ns.0, ns.1, 0, None)?;
        let mut trials = Vec::with_capacity(self.candidates.len());
        for c in &self.candidates {
            let index = indexes[c.index_position];
            // Tie breakers choose the winner without changing the reported
            // trial productivity score.
            let score = c.score();
            let fields = |scan: &Scan, index: &Index| {
                let bounds = query.explain_secondary_bounds(&scan.plan, scan.reversed())?;
                index_fields(&index.spec, Some(index), false, bounds)
            };
            let (right, filter) = if let Some(rhs) = &c.intersection {
                let mut recheck = query.clone();
                recheck.normalize();
                recheck.order_secondary_explain_filter(Some(&[
                    c.scan.plan.components[0].name.clone(),
                    rhs.scan.plan.components[0].name.clone(),
                ]));
                (
                    Some(fields(&rhs.scan, &rhs.right)?),
                    recheck.explain_ordered_filter()?,
                )
            } else {
                let mut residual = c.filter.clone();
                residual.normalize();
                let mut residual = residual.secondary_residual(&c.scan.plan)?;
                residual.simplify_explain_residual();
                residual.order_secondary_explain_filter(None);
                (None, residual.explain_ordered_filter()?)
            };
            trials.push(Trial {
                fields: fields(&c.scan, index)?,
                right,
                filter,
                stats: c.measured(0),
                score,
            });
        }
        self.keep_winner(best);
        self.prepared = true;
        trials.swap(0, best);
        Ok(trials)
    }

    pub(crate) fn winner_stats(&self, consumed: u64) -> Stats {
        self.candidates[0].measured(consumed)
    }
}

/// Keep the scan counters separate from the number of rows produced by
/// the LIMIT or blocking sort above it, including partial trial results.
pub(crate) struct SortedTrial {
    pub index: usize,
    pub intersection: bool,
    pub whole_index: bool,
    pub stats: Stats,
    pub score: f64,
    pub blocking: bool,
    pub loading: bool,
    pub returned: u64,
    pub sorted: u64,
    pub exhausted: bool,
}

impl Candidate {
    fn sort_input(&self, clustered: bool) -> Stats {
        let mut stats = self.measured(0);
        stats.matched = self.accepted as u64;
        if let Some(both) = &mut stats.intersection {
            if let Some(id) = &self.identifier {
                let left = &mut both.scans[0];
                left.visited = id.scan.keys_examined as u64;
                left.keys = left.visited;
                left.seeks = id.scan.seeks as u64;
                left.stopped = !id.scan.exhausted();
                stats.keys += left.keys;
            }
            stats.stopped = both.scans.iter().all(|input| input.stopped);
        } else if let Some(id) = &self.identifier {
            stats.stopped = !id.scan.exhausted();
            if clustered {
                // A classic scan can read one record past its endpoint.
                // Keep the in-range visits for a slot-based group plan.
                stats.docs = id.scan.keys_examined as u64;
            } else {
                stats.keys = id.scan.keys_examined as u64;
                stats.seeks = id.scan.seeks as u64;
            }
        } else {
            stats.stopped = !self.scan.exhausted();
        }
        stats
    }
}

impl Executor {
    /// When an OR trial reaches a competing branch, the common text
    /// prefix has consumed part of its work budget. Step the other scans
    /// only for the remaining rounds and keep their partial counters.
    pub(crate) fn text_branches(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[Index],
        ns: (&str, &str),
        text: &Query,
        rounds: u64,
    ) -> Result<Vec<(Stats, u64)>> {
        self.configure_sorted(indexes, ns, false);
        let mut snapshots = Vec::new();
        // The identifier winner already ran as part of the full query.
        for candidate in self.candidates.iter_mut().skip(1) {
            let index = &indexes[candidate.index_position];
            let mut duplicates = 0;
            for _ in 0..rounds {
                crate::session_cache::check_interrupt()?;
                candidate.works += 1;
                match candidate.fetch(tx, index, &mut self.slots)? {
                    Step::Eof => break,
                    Step::Advanced((row, ..)) => {
                        duplicates += u64::from(text.matches(&row)?);
                    }
                    Step::NeedTime => (),
                }
            }
            snapshots.push((candidate.sort_input(false), duplicates));
        }
        Ok(snapshots)
    }

    pub(crate) fn explain_sorted(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[Index],
        ns: (&str, &str),
        clustered: bool,
        limit: Option<usize>,
    ) -> Result<Vec<SortedTrial>> {
        self.set_cache(None);
        self.configure_sorted(indexes, ns, clustered);
        let refs: Vec<_> = indexes.iter().collect();
        let best = self.prepare_choice(tx, &refs, ns.0, ns.1, 0, limit)?;
        let mut snapshots: Vec<_> = self
            .candidates
            .iter()
            .map(|c| SortedTrial {
                index: c.index_position,
                intersection: c.intersection.is_some(),
                whole_index: c
                    .scan
                    .plan
                    .components
                    .iter()
                    .all(|field| field.logical == crate::index_bounds::Bounds::all()),
                stats: c.sort_input(clustered),
                score: c.score(),
                blocking: c.sort.is_some(),
                loading: c.sort.is_some() && !c.exhausted() && c.results.is_empty(),
                returned: c.results.len() as u64,
                sorted: c.sort.as_ref().map_or(0, |sort| sort.returned),
                exhausted: c.exhausted(),
            })
            .collect();
        snapshots.swap(0, best);
        self.keep_winner(best);
        self.prepared = true;
        Ok(snapshots)
    }

    pub(crate) fn sorted_winner_stats(&self, clustered: bool) -> Stats {
        self.candidates[0].sort_input(clustered)
    }

    pub(crate) fn buffered_results(&self) -> u64 {
        self.candidates[0].results.len() as u64
    }
}
