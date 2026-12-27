//! A foreign collection scan participates in planning even with one solution.
//! Keep trial rows in the ordinary source buffer so projection is evaluated once.
use super::{Pipeline, Stage, Transform};
use crate::{
    error::Result,
    plan_cache::{Key, Namespace, Plan},
    query::Query,
    storage::DocumentTransaction,
};
use bson::Document;

impl Pipeline {
    pub(super) fn prepare_lookup_trial(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
    ) -> Result<bool> {
        let Some(generation) = generation else {
            return Ok(false);
        };
        // Existing multi-plan executors own their trials. Sorted, indexed and
        // nested sources retain their existing planner paths for now.
        if self.source_done
            || self.source_prefix.is_some()
            || self.source_trial.is_some()
            || self.secondary.is_some()
            || self.source_sort.is_some()
            || self.hinted
        {
            return Ok(false);
        }
        let query = match self.stages.first() {
            Some(Stage::Match(query)) if self.source_end != 0 => query.clone(),
            _ => Query::parse(&Document::new())?,
        };
        if query.fast_point_id().is_some() || query.trivially_false() {
            return Ok(false);
        }
        let fields = self.stages[..self.source_end]
            .iter()
            .rev()
            .find_map(|stage| {
                if let Stage::Transform(transform) = stage {
                    if let Transform::Project(projection) = transform.as_ref() {
                        return Some(projection.cache_fields());
                    }
                }
                None
            })
            .unwrap_or_else(|| {
                self.source_projection
                    .as_ref()
                    .map_or_else(Vec::new, |projection| projection.cache_fields())
            });
        let namespace = Namespace {
            database: database.into(),
            collection: collection.into(),
            generation,
        };
        let key = if query.match_all() {
            None
        } else {
            Some(Key::new(&query, fields, None, self.api_strict)?)
        };
        let cached = match &key {
            Some(key) => tx.plan_cache()?.get(&namespace, key).is_some(),
            None => false,
        };
        let old_finish = self.finish;
        let empty = matches!(&self.source_batch, super::source::SourceBatch::Empty { .. });
        let old_count = self.source_batch_count;
        self.source_batch_count = 101;
        self.source_trial_work_limit = Some(
            10_000usize
                .max((0.3 * tx.identifier_record_count(database, collection)? as f64) as usize),
        );
        self.source_trial_works = 0;
        let result = self.load_source(tx, database, collection, Some(generation));
        self.source_batch_count = old_count;
        self.source_trial_work_limit = None;
        result.map_err(|error| {
            if cached {
                error
            } else {
                error.with_context("error while multiplanner was selecting best plan")
            }
        })?;
        let eof = self.source_done;
        self.source_done = false;
        self.finish = old_finish;
        let rows = std::mem::replace(
            &mut self.source_batch,
            super::source::SourceBatch::new(empty),
        );
        self.lookup_trial_rows = Some((rows, eof));
        if let Some(key) = key.filter(|_| !cached) {
            tx.plan_cache()?.record(
                namespace,
                key,
                Plan {
                    index: 0,
                    works: self.source_trial_works + usize::from(eof),
                },
            );
        }
        Ok(true)
    }
}
