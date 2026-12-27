//! Trials for a text OR whose other branch can use both a unique
//! identifier and an ordinary equality index. Share the expensive term
//! pass, then allow each alternative the same number of work cycles.
use super::*;

impl Plan {
    pub(in super::super) fn text_trials(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        metrics: &Metrics,
        reply: &mut Response<'_>,
    ) -> Result<()> {
        let Access::TextOr(union) = &self.access else {
            return Ok(());
        };
        let Some(pair) = union.competition.as_deref().filter(|_| union.subplan) else {
            return Ok(());
        };
        // If a branch has a clear winner, the subplanner normally
        // combines the winners directly. Scores require enumerating the
        // full OR. An empty, ordered alternative can also tie.
        let cursor_score = self
            .projection
            .as_ref()
            .is_some_and(|p| p.spec.values().any(needs_score))
            || self
                .sort
                .as_deref()
                .is_some_and(|sort| sort.diagnostic_pattern().values().any(needs_score));
        if !cursor_score {
            let ordered = self.sort.as_deref().is_some_and(|sort| {
                pair[1]
                    .spec
                    .get_document("key")
                    .is_ok_and(|k| k.keys().eq(sort.diagnostic_pattern().keys()))
            });
            if !ordered || tx.identifier_record_count(ns.0, ns.1)? != 0 {
                return Ok(());
            }
        }
        let query = &union.branches[0].query;
        let paths = [
            Source::secondary(query, pair[1].clone(), false)?,
            Source::intersection(query, pair)?,
        ];
        let rejected = paths
            .iter()
            .map(|path| self.render_with_branch(None, Some(path.render(None))))
            .collect();
        let mut attempts = Vec::new();
        if request.verbosity == Verbosity::AllPlansExecution && !metrics.failed {
            if let [first, primary] = metrics.read.branches.as_slice() {
                let text_work = if union.text.scored {
                    // One EOF per posting list, a transition from
                    // accumulation to returning scores, then final EOF.
                    first.keys + first.visited + first.branches.len() as u64 + 2
                } else {
                    first.keys + 1
                };
                let available = primary.keys
                    + u64::from(!primary.stopped)
                    + self.sort.as_ref().map_or(0, |sort| {
                        metrics.sorted + u64::from(sort.top != Some(metrics.sorted))
                    });
                let mut executor = crate::secondary_trial::Executor::read_choices(
                    query,
                    pair,
                    &[0, 1],
                    crate::plan_trial::Output::raw(false),
                )?;
                let branches = executor.text_branches(tx, pair, ns, &union.predicate, available)?;
                let budget = TrialBudget {
                    prefix: first,
                    text_work,
                    available,
                    delivered: metrics.returned,
                };
                attempts.push(budget.attempt(self, primary, metrics.read.duplicates, None));
                for (path, (stats, duplicates)) in paths.iter().zip(branches) {
                    attempts.push(budget.attempt(self, &stats, duplicates, Some(path)));
                }
            }
        }
        reply.alternatives(rejected, attempts);
        Ok(())
    }
}

struct TrialBudget<'a> {
    prefix: &'a Stats,
    text_work: u64,
    available: u64,
    delivered: u64,
}

impl TrialBudget<'_> {
    fn attempt(
        &self,
        plan: &Plan,
        branch: &Stats,
        duplicates: u64,
        alternate: Option<&Source>,
    ) -> Document {
        let visited = (self.prefix.matched + branch.matched).saturating_sub(duplicates);
        let scan_work = if alternate.is_none() {
            branch.keys + u64::from(!branch.stopped)
        } else {
            branch.works
        };
        let mut m = Metrics {
            read: Stats {
                keys: self.prefix.keys + branch.keys,
                docs: self.prefix.docs + branch.docs,
                works: self.text_work + scan_work,
                visited,
                matched: visited,
                stopped: branch.stopped,
                duplicates,
                ..Stats::default()
            },
            ..Metrics::default()
        };
        let mut exhausted = !branch.stopped;
        let mut rounds = m.read.works;
        let output = if let Some(sort) = &plan.sort {
            let remaining = self.available.saturating_sub(scan_work);
            m.sorted = remaining.min(visited).min(sort.top.unwrap_or(u64::MAX));
            exhausted &= remaining > m.sorted;
            rounds += m.sorted + u64::from(exhausted);
            m.sorted
        } else {
            visited
        };
        m.trial_eof = Some(exhausted);
        m.returned = output
            .saturating_sub(plan.skip)
            .min(plan.limit.unwrap_or(u64::MAX));
        let bonus = f64::from(branch.intersection.is_none()) + f64::from(plan.sort.is_none());
        let epsilon = (1.0 / (10 * m.returned.max(1)) as f64).min(0.0001);
        let score =
            1.0 + m.returned as f64 / rounds.max(1) as f64 + bonus * epsilon + f64::from(exhausted);
        let child = alternate.map_or_else(
            || {
                let Access::TextOr(union) = &plan.access else {
                    unreachable!()
                };
                union.branches[0].source.render(Some(branch))
            },
            |path| path.render(Some(branch)),
        );
        let mut tree = plan.render_with_branch(Some(&m), Some(child));
        // The winner snapshot is taken before the parent starts pulling
        // its buffered results. Rejected children share the final parent.
        let returned = if alternate.is_none() {
            0
        } else {
            self.delivered
        };
        let eof = alternate.is_some() || self.delivered == 0 && exhausted;
        tree.insert("nReturned", number(returned));
        tree.insert("advanced", number(returned));
        tree.insert("works", number(returned + u64::from(eof)));
        tree.insert("needTime", 0);
        tree.insert("isEOF", i32::from(eof));
        doc! {
            "nReturned":number(returned), "executionTimeMillisEstimate":number(m.read.ms),
            "totalKeysExamined":number(m.read.keys), "totalDocsExamined":number(m.read.docs),
            "score":score, "executionStages":tree
        }
    }
}
