//! Listener-local candidate plan work. The classic counters cover the
//! row-based executors. This engine runs no slot-based candidate trials.

use super::*;

#[derive(Clone)]
struct Bins<const N: usize>([i64; N]);

impl<const N: usize> Default for Bins<N> {
    fn default() -> Self {
        Self([0; N])
    }
}

impl<const N: usize> Bins<N> {
    fn add(&mut self, value: i64) {
        // The first bucket covers zero. Subsequent lower bounds
        // double through the published last bucket, which is open-ended.
        let bits = (u64::BITS - (value as u64).leading_zeros()) as usize;
        let slot = &mut self.0[bits.min(N - 1)];
        *slot = slot.saturating_add(1);
    }

    fn rows(&self) -> Vec<Document> {
        self.0
            .iter()
            .enumerate()
            .map(|(i, count)| {
                let lower = if i == 0 { 0 } else { 1_i64 << (i - 1) };
                doc! {"lowerBound":lower, "count": *count}
            })
            .collect()
    }
}

#[derive(Default, Clone)]
pub(super) struct Trials {
    count: i64,
    micros: i64,
    works: i64,
    elapsed: Bins<32>,
    work: Bins<17>,
    plans: Bins<7>,
}

impl Trials {
    fn observe(&mut self, elapsed: Duration, plans: usize, works: usize) {
        let micros = elapsed.as_micros().min(i64::MAX as u128) as i64;
        let works = i64::try_from(works).unwrap_or(i64::MAX);
        self.count = self.count.saturating_add(1);
        self.micros = self.micros.saturating_add(micros);
        self.works = self.works.saturating_add(works);
        self.elapsed.add(micros);
        self.work.add(works);
        self.plans.add(i64::try_from(plans).unwrap_or(i64::MAX));
    }

    pub(super) fn document(&self) -> Document {
        let sbe = Self::default();
        doc! {
            "classicCount":self.count, "classicMicros":self.micros, "classicWorks":self.works,
            "sbeCount":sbe.count, "sbeMicros":sbe.micros, "sbeNumReads":sbe.works,
            "histograms":{
                "classicMicros":self.elapsed.rows(), "classicWorks":self.work.rows(),
                "classicNumPlans":self.plans.rows(), "sbeMicros":sbe.elapsed.rows(),
                "sbeNumReads":sbe.work.rows(), "sbeNumPlans":sbe.plans.rows()
            }
        }
    }
}

impl Metrics {
    pub(crate) fn plan_trial(start: Instant, candidates: impl ExactSizeIterator<Item = usize>) {
        if candidates.len() < 2 {
            return;
        }
        let elapsed = start.elapsed();
        let Ok(registry) = operation::registry() else {
            return;
        };
        let n = candidates.len();
        let works = candidates.fold(0, usize::saturating_add);
        registry
            .metrics
            .data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .planner
            .observe(elapsed, n, works);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planner_status_boundaries_and_excess_values() {
        let mut bins = Bins::<5>::default();
        for value in [0, 1, 2, 3, 4, 8, 9, i64::MAX] {
            bins.add(value);
        }
        assert_eq!(bins.0, [1, 1, 2, 1, 3]);
        let lower = bins
            .rows()
            .iter()
            .map(|d| d.get_i64("lowerBound").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(lower, [0, 1, 2, 4, 8]);
    }

    #[test]
    fn planner_status_tracks_real_competing_indexes_and_keeps_filtered_data() {
        use crate::{
            document::{Context, Engine},
            storage::Store,
        };
        let mut context = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let mut run = |command: Document| {
            let result = context.execute(&command, 1);
            assert_eq!(result.get_f64("ok"), Ok(1.0), "{result:?}");
            result
        };
        let planner = |status: Document| {
            status
                .get_document("metrics")
                .unwrap()
                .get_document("query")
                .unwrap()
                .get_document("multiPlanner")
                .unwrap()
                .clone()
        };
        let all = doc! {"serverStatus":1, "$db":"admin"};
        run(doc! {"insert":"rows", "documents":[{"_id":1, "a":1, "b":2},
        {"_id":2, "a":2, "b":2}], "$db":"plans"});
        run(
            doc! {"createIndexes":"rows", "indexes":[{"name":"a_1","key":{"a":1}},
            {"name":"b_1","key":{"b":1}}], "$db":"plans"},
        );
        assert_eq!(planner(run(all.clone())).get_i64("classicCount"), Ok(0));
        run(doc! {"find":"rows", "filter":{"a":1, "b":2}, "$db":"plans"});
        let filtered = planner(run(doc! {"serverStatus":1,
        "metrics":{"query":{"multiPlanner":{"histograms":false}}}, "$db":"admin"}));
        assert_eq!(filtered.get_i64("classicCount"), Ok(1));
        assert!(filtered.get_i64("classicWorks").unwrap() > 0);
        assert!(!filtered.contains_key("histograms"));
        let restored = planner(run(all));
        let histogram = restored
            .get_document("histograms")
            .unwrap()
            .get_array("classicNumPlans")
            .unwrap();
        assert_eq!(histogram[2].as_document().unwrap().get_i64("count"), Ok(1));
        assert_eq!(
            restored.get_i64("classicWorks"),
            filtered.get_i64("classicWorks")
        );
    }

    #[test]
    fn planner_status_counts_one_trial_per_competition_on_its_listener() {
        let _scope = operation::Scope::ensure(&doc! {"find":"rows"}, 1).unwrap();
        let registry = operation::registry().unwrap();
        let other = Metrics::new(10);
        Metrics::plan_trial(Instant::now(), [42].into_iter());
        Metrics::plan_trial(Instant::now(), [3, 4].into_iter());
        Metrics::plan_trial(Instant::now(), [1, 2, 3].into_iter());
        let metrics = registry.metrics.snapshot().planner.document();
        assert_eq!(metrics.get_i64("classicCount"), Ok(2));
        assert_eq!(metrics.get_i64("classicWorks"), Ok(13));
        assert_eq!(metrics.get_i64("sbeCount"), Ok(0));
        for (key, array) in metrics.get_document("histograms").unwrap() {
            let sum: i64 = array
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row.as_document().unwrap().get_i64("count").unwrap())
                .sum();
            assert_eq!(sum, if key.starts_with("classic") { 2 } else { 0 });
        }
        assert_eq!(other.snapshot().planner.count, 0);
    }
}
