//! Cache promotion and bounded validation for secondary sort candidates.
use super::*;
use crate::plan_cache::{Key, Plan as CachedPlan};

impl Executor {
    pub fn set_cache(&mut self, key: Option<Key>) {
        self.cache_key = key;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_choice(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[&Index],
        database: &str,
        collection: &str,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<usize> {
        let namespace = if self.cache_key.is_some() {
            tx.plan_cache_namespace(database, collection)?
        } else {
            None
        };
        let cached = if let (Some(namespace), Some(key)) = (&namespace, &self.cache_key) {
            tx.plan_cache()?.get(namespace, key)
        } else {
            None
        };
        if let Some(plan) = cached {
            if plan.index < self.candidates.len() {
                if self.work_cached(tx, indexes, plan, skip, limit)? {
                    return Ok(plan.index);
                }
                let candidate = &mut self.candidates[plan.index];
                candidate.scan = candidate.scan.restart_at(plan.index);
                if let Some(identifier) = &mut candidate.identifier {
                    identifier.scan = crate::index_scan::Scan::new(
                        candidate.scan.plan.components[0].logical.clone(),
                    );
                }
                candidate.cardinality = self.cache_cardinality.clone();
                candidate.works = 0;
                candidate.fetched = 0;
                candidate.accepted = 0;
                candidate.failed = false;
                candidate.results.clear();
                self.rows = Rows::new();
                self.slots = Slots::new(self.candidates.len());
            }
            tx.plan_cache()?.deactivate(
                namespace.as_ref().unwrap(),
                self.cache_key.as_ref().unwrap(),
            );
        }
        let started = std::time::Instant::now();
        let result = self.run_trials(tx, indexes, database, collection, skip, limit);
        crate::server_admin::Metrics::plan_trial(started, self.candidates.iter().map(|c| c.works));
        result.map_err(|error| {
            error.with_context("error while multiplanner was selecting best plan")
        })?;
        let best = self.best_candidate();
        if let (Some(namespace), Some(key)) = (namespace, &self.cache_key) {
            let ranked = self.ranked_candidates();
            let trials = self
                .candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| !c.failed)
                .map(|(i, c)| {
                    let mut score = c.score();
                    if ranked.len() > 1 {
                        if let Some((_, adjusted)) = ranked.iter().find(|(n, _)| *n == i) {
                            score = *adjusted;
                        }
                    }
                    (
                        i,
                        crate::plan_cache::stats::Trial {
                            score,
                            works: c.works,
                            returned: c.results.len(),
                            fetched: c.fetched,
                            keys: c
                                .identifier
                                .as_ref()
                                .map_or(c.scan.stats.keys, |id| id.scan.keys_examined),
                            branches: 1,
                            reversed: c.scan.reversed(),
                            sorted: c.sort.is_some(),
                        },
                    )
                })
                .collect();
            let info = crate::plan_cache::stats::trial_info(
                key,
                |i| Some(indexes[self.candidates[i].index_position]),
                best,
                trials,
            );
            tx.plan_cache()?.record_trial(
                namespace,
                key.clone(),
                CachedPlan {
                    index: best,
                    works: self.candidates[best].works,
                },
                info,
            );
        }
        Ok(best)
    }

    fn work_cached(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        indexes: &[&Index],
        plan: CachedPlan,
        skip: usize,
        limit: Option<usize>,
    ) -> Result<bool> {
        let budget = limit.unwrap_or(MAX_RESULTS).min(self.result_budget);
        let candidate = &mut self.candidates[plan.index];
        candidate.skip = skip;
        candidate.limit = limit;
        if let Some(sort) = &mut candidate.sort {
            sort.start(skip, limit, &candidate.cardinality);
        }
        for _ in 0..plan.works.saturating_mul(10) {
            match candidate.work(
                tx,
                indexes[candidate.index_position],
                &mut self.slots,
                &self.output,
            )? {
                Step::Advanced(value) => {
                    candidate.results.push_back(self.rows.push(&value)?);
                    if candidate.results.len() >= budget {
                        return Ok(true);
                    }
                }
                Step::Eof => return Ok(true),
                Step::NeedTime => (),
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;
    use bson::doc;

    #[test]
    fn rejected_cached_sort_restarts_its_slot_and_discards_old_buffers() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..128 {
                    tx.insert(
                        "cache",
                        "rows",
                        &doc! {"_id":id,"key":[id,id+1000],"v":"before"},
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let spec = crate::index_spec::normalize(&doc! {"key":{"key":1},"name":"candidate","partialFilterExpression":{"key":{"$exists":true}}}).unwrap();
        store
            .create_indexes(&mut worker, "cache", "rows", &[spec])
            .unwrap();
        let index = store
            .read_transaction(&mut worker, |tx| {
                Ok(tx
                    .resolve_secondary_hint("cache", "rows", &"candidate".into(), false)?
                    .unwrap())
            })
            .unwrap();
        let query = Query::parse(&doc! {"key":{"$gte":0,"$lte":1002}}).unwrap();
        let sort = crate::sort::Sort::parse(&doc! {"key":1}).unwrap().unwrap();
        let projection = Projection::parse(&doc! {"_id":1,"v":1}).unwrap();
        let key = Key::sorted(&query, projection.cache_fields(), &sort, false)
            .unwrap()
            .with_secondary(&index);
        let mut trial = crate::secondary_sort_trial::executor(
            &index,
            &query,
            &sort,
            Output::Find {
                query: Box::new(query.clone()),
                projection: Box::new(projection),
            },
            Vec::new(),
            true,
        )
        .unwrap();
        trial.set_cache(Some(key.clone()));
        assert!(trial.candidates[1].sort.is_some());
        let namespace = store
            .read_transaction(&mut worker, |tx| {
                Ok(tx.plan_cache_namespace("cache", "rows")?.unwrap())
            })
            .unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                for _ in 0..2 {
                    tx.plan_cache()?.record(
                        namespace.clone(),
                        key.clone(),
                        CachedPlan { index: 1, works: 1 },
                    );
                }
                Ok(())
            })
            .unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                trial.prepare(tx, &index, "cache", "rows", 0, None)
            })
            .unwrap();
        assert!(store
            .read_transaction(&mut worker, |tx| Ok(tx.plan_cache()?.get(&namespace, &key)))
            .unwrap()
            .is_none());
        let update =
            crate::update::Update::parse(&doc! {"$set":{"v":"after"}}.into(), false, &[]).unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..128 {
                    tx.update_next(
                        "cache",
                        "rows",
                        None,
                        &Query::parse(&doc! {"_id":id})?,
                        &update,
                        false,
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let (rows, more) = store
            .read_transaction(&mut worker, |tx| {
                trial.page(tx, &index, 200, Budget::find(false))
            })
            .unwrap();
        assert!(!more);
        assert_eq!(rows.len(), 128);
        for (id, document) in rows.iter().enumerate() {
            assert_eq!(document.get_i32("_id").unwrap(), id as i32);
            assert_eq!(
                document.get_str("v").unwrap(),
                if id < 101 { "before" } else { "after" }
            );
        }
    }
}
