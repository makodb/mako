//! Preserve the work done during a secondary scan competition before
//! releasing rejected candidate buffers. Continue the original winner.
use super::*;
use crate::explain::read::{index_fields, index_stage, number, stage, IntersectionStats, Stats};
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
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let mut node = stage(
            "AND_SORTED",
            &Document::new(),
            stats,
            s.works,
            s.visited,
            !s.stopped,
        );
        let mut fetch = stage("FETCH", &self.filter, stats, s.works, s.matched, !s.stopped);
        let details = s.intersection.as_deref();
        if let Some(data) = details {
            node.extend(
                doc! {"failedAnd_0":number(data.failed[0]),"failedAnd_1":number(data.failed[1])},
            );
            fetch.extend(doc! {"docsExamined":number(s.docs),"alreadyHasObj":0});
        }
        node.insert(
            "inputStages",
            [
                index_stage(&self.fields, false, None, details.map(|d| &d.scans[0])),
                index_stage(right, false, None, details.map(|d| &d.scans[1])),
            ]
            .to_vec(),
        );
        fetch.insert("inputStage", node);
        fetch
    }
}

fn scan_stats(scan: &Scan, works: u64) -> Stats {
    Stats {
        works,
        keys: scan.stats.keys as u64,
        visited: (scan.stats.keys - scan.stats.duplicates) as u64,
        seeks: scan.stats.seeks as u64,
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
