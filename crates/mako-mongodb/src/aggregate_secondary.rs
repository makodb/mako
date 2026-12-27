//! A secondary source retains its index incarnation while aggregation owns
//! projection, cardinality, buffering and output batch state.
use super::*;
use crate::{
    merge_slots::Slots, secondary_merge::Merge, secondary_scan::Index, secondary_step::Scan,
};
use bson::FieldPath;

pub(super) struct Choice {
    pub index: Option<Index>,
    pub competition: Option<crate::secondary_scan::Competition>,
    pub explicit: bool,
    pub filtered: bool,
}

pub(super) struct Secondary {
    index: Index,
    scan: Option<Scan>,
    positions: Slots,
    merge: Option<Merge>,
    trial: Option<crate::secondary_trial::Executor>,
    prefetch_count: bool,
    count_cache: Option<usize>,
    sort_components: Option<Vec<usize>>,
}

impl Secondary {
    #[allow(clippy::too_many_arguments)]
    fn new(
        index: Index,
        query: &Query,
        sort: Option<&crate::sort::Sort>,
        allow_trials: bool,
        automatic: bool,
        allow_disk: bool,
        output: crate::plan_trial::Output,
        cardinality: Vec<crate::plan_trial::Cardinality>,
    ) -> Result<(Self, bool, Option<Query>)> {
        if automatic {
            if let Some(sort) = sort {
                if crate::secondary_sort_trial::fallback(&index, query, sort)?.is_some() {
                    let trial = crate::secondary_sort_trial::executor(
                        &index,
                        query,
                        sort,
                        output,
                        cardinality,
                        allow_disk,
                    )?;
                    return Ok((
                        Self {
                            index,
                            scan: None,
                            positions: Slots::new(1),
                            merge: None,
                            trial: Some(trial),
                            prefetch_count: false,
                            count_cache: None,
                            sort_components: None,
                        },
                        true,
                        None,
                    ));
                }
            }
        }
        let bounds = crate::secondary_bounds::Plan::new(&index, query)?;
        let dedup = index.dedup();
        if allow_trials {
            let plans = query.secondary_read_trial_plans(&index)?;
            if let Some(plans) = plans {
                let mut candidates = Vec::with_capacity(plans.len());
                let mut blocking = Vec::new();
                for (plan, prefix, filter) in plans {
                    let direction = match sort {
                        Some(sort) => crate::secondary_scan::index_order(&index, sort, &plan)?,
                        None => Some(false),
                    };
                    let reverse = match direction {
                        Some(reverse) => reverse,
                        None => {
                            blocking.push(candidates.len());
                            false
                        }
                    };
                    candidates.push((plan, prefix, reverse, filter));
                }
                if !candidates.is_empty() {
                    let mut trial = crate::secondary_trial::Executor::with_output(
                        candidates,
                        dedup,
                        output,
                        cardinality,
                    );
                    for position in blocking {
                        trial =
                            trial.with_blocking_sort(position, sort.unwrap().clone(), allow_disk);
                    }
                    return Ok((
                        Self {
                            index,
                            scan: None,
                            positions: Slots::new(1),
                            merge: None,
                            trial: Some(trial),
                            prefetch_count: false,
                            count_cache: None,
                            sort_components: None,
                        },
                        sort.is_some(),
                        None,
                    ));
                }
            }
        }
        let direction = sort
            .map(|sort| crate::secondary_scan::index_order(&index, sort, &bounds))
            .transpose()?
            .flatten();
        let merge = if direction.is_none() {
            sort.and_then(|sort| Merge::plan(&index, &bounds, sort))
        } else {
            None
        };
        let ordered = direction.is_some() || merge.is_some();
        let residual = merge
            .as_ref()
            .map(|_| query.secondary_residual(&bounds))
            .transpose()?;
        let mut sort_components = None;
        if !ordered && crate::collation::matches_index(&index.spec) {
            if let (Some(sort), Some(paths)) = (sort, index.paths.as_ref()) {
                let mut residual = query.secondary_residual(&bounds)?;
                residual.optimize()?;
                if residual.match_all() {
                    sort_components = sort
                        .fields
                        .iter()
                        .map(|(path, _)| {
                            bounds.components.iter().enumerate().find_map(|(i, field)| {
                                (!field.hashed
                                    && field.name == path.join_names(".")
                                    && paths[i].is_empty())
                                .then_some(i)
                            })
                        })
                        .collect();
                }
            }
        }
        let scan = if merge.is_none() {
            Some(Scan::new(bounds, direction.unwrap_or(false), dedup, 0))
        } else {
            None
        };
        Ok((
            Self {
                index,
                scan,
                positions: Slots::new(1),
                merge,
                trial: None,
                prefetch_count: false,
                count_cache: None,
                sort_components,
            },
            ordered,
            residual,
        ))
    }

    pub fn has_trial(&self) -> bool {
        self.trial.is_some()
    }

    pub fn trial_drained(&self) -> bool {
        self.count_cache.map_or_else(
            || self.trial.as_ref().is_some_and(|trial| trial.drained()),
            |count| count == 0,
        )
    }

    pub fn prepare(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        if let Some(trial) = &mut self.trial {
            trial.prepare(tx, &self.index, database, collection, 0, None)?;
            if self.prefetch_count && self.count_cache.is_none() {
                // A direct count lowers to the reference's blocking GROUP above
                // the selected scan. Its first result is prepared before an
                // empty opening batch. Retain only the count, while preserving
                // the index dependency until the source consumes that result.
                let mut count = 0usize;
                while trial.next(tx, &self.index)?.is_some() {
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| Error::new(15, "Overflow", "source count overflow"))?;
                }
                self.count_cache = Some(count);
            }
        }
        Ok(())
    }

    pub fn next_trial(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Option<Value>> {
        if let Some(count) = &mut self.count_cache {
            if *count == 0 {
                return Ok(None);
            }
            *count -= 1;
            return Ok(Some(Value::object(Vec::new())));
        }
        self.trial.as_mut().unwrap().next(tx, &self.index)
    }

    pub fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        self.index.restore(tx, database, collection)
    }

    pub fn late_fetch(&self) -> bool {
        self.sort_components.is_some()
    }

    pub fn next_sort_input(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
    ) -> Result<Option<(Value, Vec<Value>)>> {
        use crate::index_scan::Step;
        let scan = self.scan.as_mut().unwrap();
        let (key, record) = loop {
            match scan.work(tx, &self.index, &mut self.positions)? {
                Step::Advanced(entry) => break entry,
                Step::NeedTime => (),
                Step::Eof => return Ok(None),
            }
        };
        let binary = |bytes| {
            Value::from_bson(Bson::Binary(bson::Binary {
                subtype: bson::spec::BinarySubtype::Generic,
                bytes,
            }))
        };
        let mut offset = 0;
        let mut components = Vec::with_capacity(scan.plan.components.len());
        for field in &scan.plan.components {
            let length = crate::ordered_key::component_len(&key[offset..], field.descending)?;
            let mask = if field.descending { 255 } else { 0 };
            components.push(binary(
                key[offset..offset + length]
                    .iter()
                    .map(|byte| byte ^ mask)
                    .collect(),
            )?);
            offset += length;
        }
        let keys = self
            .sort_components
            .as_ref()
            .unwrap()
            .iter()
            .map(|position| components[*position].clone())
            .collect();
        let (record, generation) = record.into_parts();
        let row = Value::object(vec![
            ("key".into(), binary(key)?),
            ("record".into(), binary(record)?),
            (
                "generation".into(),
                binary(generation.map_or_else(Vec::new, |generation| generation.to_vec()))?,
            ),
        ]);
        Ok(Some((row, keys)))
    }

    pub fn fetch_sort_row(
        &self,
        tx: &mut DocumentTransaction<'_>,
        row: &Value,
    ) -> Result<Option<Value>> {
        let bytes = |name| -> &[u8] {
            let crate::expression_value::Data::Scalar(Bson::Binary(binary)) =
                row.get(name).unwrap().data()
            else {
                unreachable!("sort record reference")
            };
            &binary.bytes
        };
        let generation = bytes("generation");
        let generation = if generation.is_empty() {
            None
        } else {
            Some(generation.try_into().expect("record generation"))
        };
        let record = crate::storage::RecordRef::from_parts(bytes("record").to_vec(), generation);
        tx.fetch_secondary_reference(&self.index, bytes("key"), &record)?
            .map(Value::from_document)
            .transpose()
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        metadata: &Metadata,
    ) -> Result<Option<Value>> {
        let (document, key, id, plan) = if let Some(merge) = &mut self.merge {
            loop {
                let Some((key, record)) = merge.next(tx, &self.index)? else {
                    return Ok(None);
                };
                crate::explain::examined_key();
                if let Some(document) = tx.fetch_secondary_reference(&self.index, &key, &record)? {
                    let plan = &merge.branches().next().expect("nonempty merge").0.plan;
                    break (document, key, record.record_id(), plan);
                }
            }
        } else {
            let scan = self.scan.as_mut().unwrap();
            let before = scan.stats.keys;
            let entry =
                crate::secondary_scan::next_entry(scan, &mut self.positions, tx, &self.index)?;
            crate::explain::examined_keys((scan.stats.keys - before) as i64);
            let Some((document, key, id)) = entry else {
                return Ok(None);
            };
            (document, key, id, &scan.plan)
        };
        crate::explain::examined_document(false);
        let key = metadata
            .index_key
            .then(|| self.index.key_document(&document, &key, plan))
            .transpose()?;
        metadata.input(document, id, key, false).map(Some)
    }
}

impl Pipeline {
    /// An exact foreign count can consume index entries without fetching
    /// their documents. The downstream $count still owns empty-input rules
    /// and chooses the result's BSON number type.
    pub(super) fn count_lookup_keys(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
    ) -> Result<Option<u64>> {
        use crate::explain::read::{Source, Stats};
        if self.source_end != 1
            || self.source_done
            || self.source_trial.is_some()
            || self.source_branches.is_some()
        {
            return Ok(None);
        }
        let primary = self.lookup_access() == Some("_id_");
        let [Stage::Match(query), Stage::Count { count, .. }, ..] = self.stages.as_mut_slice()
        else {
            return Ok(None);
        };
        let mut source = if let Some(secondary) = &self.secondary {
            if secondary.has_trial() {
                return Ok(None);
            }
            Source::secondary(query, secondary.index.clone(), true)?
        } else if primary
            && !tx.record_layout(ns.0, ns.1)?.1
            && query.fast_point_id().is_none()
            && query.canonical_point_id().is_none()
        {
            let Some(bounds) = query.identifier_bounds()? else {
                return Ok(None);
            };
            Source::identifier(query, bounds, true)?
        } else {
            return Ok(None);
        };
        if !source.index_only() {
            return Ok(None);
        }
        let mut stats = Stats::default();
        source.visit(tx, ns, query, &mut stats, |_| Ok(true))?;
        *count = stats.matched;
        self.close_source(self.source_end);
        Ok(Some(stats.keys))
    }

    // Clustered record scans read the interval between membership
    // endpoints, stopping at the first record past the last match.
    pub(super) fn prepare_lookup_scan(&mut self, clustered: bool) -> Result<()> {
        let Some(Stage::Match(query)) = self.stages.first() else {
            return Ok(());
        };
        if self.source_end == 0
            || self.source_branches.is_some()
            || self.source_sort.is_some()
            || self.hinted
            || self.secondary.is_some()
            || self.source_trial.is_some()
        {
            return Ok(());
        }
        if !clustered {
            if self.source_order.identifier() {
                if let Some(bounds) = self
                    .source_bounds
                    .as_ref()
                    .filter(|b| b.intervals.len() > 1)
                {
                    self.lookup_scan = Some(source::LookupScan::Identifier(Box::new(
                        crate::index_scan::Scan::new(bounds.as_ref().clone()),
                    )));
                }
            }
            return Ok(());
        }
        let range = crate::clustered::scan::Range::from_parsed(&query.explain_document()?)?;
        if range.bounded() {
            let reverse = self.source_order.reverse();
            self.source_order = ScanOrder::Identifier(reverse);
            self.source_bounds = Some(Arc::new(range.seek(reverse)));
            self.lookup_scan = Some(source::LookupScan::Clustered(Box::new(range)));
        }
        Ok(())
    }

    pub(super) fn lookup_access(&self) -> Option<&str> {
        if let Some(prefix) = &self.source_prefix {
            return prefix.lookup_access();
        }
        if let Some(secondary) = &self.secondary {
            return secondary.index.spec.get_str("name").ok();
        }
        if let Some(crate::distinct::seek::Cursor::Secondary { index, .. }) =
            self.distinct.as_deref()
        {
            return index.spec.get_str("name").ok();
        }
        if self.index_for_stats([0; 12]).is_some()
            || (self.source_end != 0
                && !self.hinted
                && matches!(self.stages.first(),Some(Stage::Match(q)) if q.point_id().is_some()))
        {
            return Some("_id_");
        }
        None
    }

    pub(crate) fn record_scan(
        &self,
        tx: &DocumentTransaction<'_>,
        database: &str,
        identifier: [u8; 12],
    ) {
        if let Some(index) = self.index_for_stats(identifier) {
            tx.index_access(database, index);
        } else if !self.source_done {
            tx.scanned_collection(database, identifier, false);
        }
    }

    pub(crate) fn index_for_stats(&self, identifier: [u8; 12]) -> Option<[u8; 12]> {
        if let Some(source) = &self.search {
            return source.index_id();
        }
        if let Some(prefix) = &self.source_prefix {
            return prefix.index_for_stats(identifier);
        }
        if let Some(scan) = self.distinct.as_deref() {
            return Some(match scan {
                crate::distinct::seek::Cursor::Secondary { index, .. } => index.id,
                crate::distinct::seek::Cursor::Identifier { .. } => identifier,
            });
        }
        if let Some(secondary) = &self.secondary {
            return Some(secondary.index.id);
        }
        (matches!(self.source_order, ScanOrder::Identifier(_))
            || self.source_trial.is_some()
            || self
                .source_sort
                .and_then(|s| self.identifier_direction(s))
                .is_some()
            || self.source_branches.is_some())
        .then_some(identifier)
    }

    pub fn resolve_hint(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        hint: &Hint,
        exists: bool,
    ) -> Result<()> {
        if let Some(source) = &mut self.search {
            return source.resolve(
                tx,
                database,
                collection,
                hint,
                self.api_strict,
                &self.stages,
            );
        }
        if let Some(prefix) = &mut self.source_prefix {
            return prefix.resolve_hint(tx, database, collection, hint, exists);
        }
        let choice = self.choose_scan(tx, database, collection, hint, exists)?;
        if exists
            && !self.source_done
            && matches!(self.stages.get(self.source_end), Some(Stage::Group(_)))
        {
            let query = match self.stages.first() {
                Some(Stage::Match(query)) if self.source_end != 0 => query.clone(),
                _ => Query::parse(&Document::new())?,
            };
            if let Some(scan) =
                self.distinct_scan(tx, (database, collection), &query, &choice, hint)?
            {
                if matches!(scan, crate::distinct::seek::Cursor::Identifier { .. }) {
                    self.source_identifier = tx
                        .collection_scan_identity(database, collection)?
                        .map(|(_, id)| id);
                }
                let Stage::Group(group) = &mut self.stages[self.source_end] else {
                    unreachable!()
                };
                group.set_classic(true);
                self.source_trial = None;
                self.source_branches = None;
                self.distinct = Some(Box::new(scan));
                return Ok(());
            }
        }
        let Choice {
            index,
            competition,
            explicit,
            ..
        } = choice;
        if index.is_none() && competition.is_none() {
            return Ok(());
        }
        let query = match self.stages.first() {
            Some(Stage::Match(query)) if self.source_end != 0 => query.clone(),
            _ => Query::parse(&Document::new())?,
        };
        let sort = self
            .source_sort
            .and_then(|position| match &self.stages[position] {
                Stage::Sort(sort) => sort.index_pattern(),
                _ => unreachable!(),
            });
        let (output, cardinality) = self.trial_output();
        let allow_disk = self
            .source_sort
            .is_none_or(|position| match &self.stages[position] {
                Stage::Sort(sort) => sort.allows_disk(),
                _ => unreachable!(),
            });
        if let Some(competition) = competition {
            let (mut indexes, mut trial) = competition.trial(
                &query,
                sort.expect("competing sort"),
                output,
                cardinality,
                allow_disk,
            )?;
            if self.group_replay {
                trial.replay_after_selection();
            }
            let selected = trial.prepare_sorted(tx, &indexes, (database, collection), 0, None)?;
            self.secondary_sorted = true;
            self.secondary = Some(Secondary {
                index: indexes.swap_remove(selected),
                scan: None,
                positions: Slots::new(1),
                merge: None,
                trial: Some(trial),
                prefetch_count: matches!(
                    self.stages.get(self.source_end),
                    Some(Stage::Count { .. })
                ),
                count_cache: None,
                sort_components: None,
            });
            return Ok(());
        }
        let index = index.expect("resolved secondary index");
        let key = if !explicit
            && (sort.is_some() && index.spec.contains_key("partialFilterExpression")
                || query.secondary_read_trial_plans(&index)?.is_some()
                || match sort {
                    Some(sort) => {
                        crate::secondary_sort_trial::fallback(&index, &query, sort)?.is_some()
                    }
                    None => false,
                }) {
            let key = match sort {
                Some(sort) => crate::plan_cache::Key::sorted(
                    &query,
                    output.cache_fields(),
                    sort,
                    self.api_strict,
                )?,
                None => crate::plan_cache::Key::new(
                    &query,
                    output.cache_fields(),
                    None,
                    self.api_strict,
                )?,
            };
            Some(key.with_secondary(&index))
        } else {
            None
        };
        let (mut source, ordered, residual) = Secondary::new(
            index,
            &query,
            sort,
            self.source_sort.is_none() || sort.is_some(),
            !explicit,
            allow_disk,
            output,
            cardinality,
        )?;
        if self.source_metadata.requested() {
            source.sort_components = None;
        }
        if let Some(trial) = &mut source.trial {
            trial.set_cache(key);
        }
        if let Some(query) = residual {
            if let Some(Stage::Match(original)) = self.stages.first_mut() {
                *original = query;
            }
        }
        if self.group_replay {
            if let Some(trial) = &mut source.trial {
                trial.replay_after_selection();
            }
        }
        source.prefetch_count = source.has_trial()
            && matches!(self.stages.get(self.source_end), Some(Stage::Count { .. }));
        self.secondary_sorted = ordered;
        self.secondary = Some(source);
        Ok(())
    }

    pub(super) fn trial_output(
        &self,
    ) -> (
        crate::plan_trial::Output,
        Vec<crate::plan_trial::Cardinality>,
    ) {
        use crate::plan_trial::{Cardinality, Output};
        let mut cardinality = Vec::new();
        let mut transform = None;
        for stage in &self.stages[..self.source_end] {
            match stage {
                Stage::Skip(count) => cardinality.push(Cardinality::Skip(*count)),
                Stage::Limit(count) => cardinality.push(Cardinality::Limit(*count)),
                Stage::Sort(sort) => {
                    if let Some(count) = sort.top {
                        cardinality.push(Cardinality::Limit(count));
                    }
                }
                Stage::Transform(value) => transform = Some(value.clone()),
                _ => (),
            }
        }
        let output = Output::Pipeline {
            transform,
            projection: self.source_projection.clone(),
            empty: matches!(self.source_batch, source::SourceBatch::Empty { .. }),
            materialized: self.source_materialized,
            metadata: self.source_metadata.clone(),
        };
        (output, cardinality)
    }

    pub(super) fn projects_source(&self) -> bool {
        self.source_projection.is_some()
            || self.stages[..self.source_end]
                .iter()
                .any(|s| matches!(s, Stage::Transform(_)))
    }

    pub(super) fn scan_competition(
        &self,
        tx: &mut DocumentTransaction<'_>,
        (database, collection): (&str, &str),
        query: &Query,
        sort: Option<&crate::sort::Sort>,
        policy: &crate::plan_cache::filters::Policy,
    ) -> Result<Option<crate::secondary_scan::Competition>> {
        let Some(sort) = sort else { return Ok(None) };
        if self.point_sort_elided() || self.source_branches.is_some() || self.source_trial.is_some()
        {
            return Ok(None);
        }
        let Some(plans) = crate::secondary_scan::Competition::plan(
            tx,
            database,
            collection,
            query,
            sort,
            policy,
            self.api_strict,
        )?
        else {
            return Ok(None);
        };
        if !self.projects_source()
            && self.source_bounds.as_ref().is_some_and(|b| b.is_point())
            && !tx.record_layout(database, collection)?.1
        {
            plans.unique_point(query, sort)
        } else {
            Ok(Some(plans))
        }
    }

    // Explain stops after catalog resolution. Opening an ordinary executor
    // can run a trial and update shared plan cache state.
    pub(super) fn choose_scan(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        hint: &Hint,
        exists: bool,
    ) -> Result<Choice> {
        // A key pattern on a time-series view names measurement fields.
        // Named indexes and natural directions already refer to the source.
        let mapped;
        let bucket_hint = self.bucket_hint.take();
        let hint = bucket_hint.as_deref().unwrap_or(hint);
        let hint = match (self.stages.first(), hint) {
            (Some(Stage::Unpack(unpack)), Hint::Index(Bson::Document(pattern)))
                if crate::timeseries::is_bucket(collection) =>
            {
                mapped = unpack.physical_hint(pattern);
                self.secondary_hint = true;
                &mapped
            }
            _ => hint,
        };
        // Add a coarse candidate predicate only for the physical bucket
        // source. Retain the measurement match after unpacking for accuracy.
        if self.source_end == 0 && crate::timeseries::is_bucket(collection) {
            let buckets = match self.stages.as_slice() {
                [Stage::Unpack(unpack), Stage::Match(events), Stage::MeasurementDistance(metric), ..] =>
                {
                    let mut buckets = metric.buckets.clone();
                    if let Some(meta) = unpack.metadata_match(events) {
                        buckets = meta.and(buckets);
                        buckets.optimize()?;
                    }
                    Some(buckets)
                }
                [Stage::Unpack(unpack), Stage::Match(events), ..] => unpack.bucket_match(events),
                [Stage::Unpack(_), Stage::MeasurementDistance(metric), ..] => {
                    Some(metric.buckets.clone())
                }
                _ => None,
            };
            if let Some(buckets) = buckets {
                self.stages.insert(0, Stage::Match(buckets));
                self.source_end = 1;
            }
        }
        let query = match self.stages.first() {
            Some(Stage::Match(query)) if self.source_end != 0 => query.clone(),
            _ => Query::parse(&Document::new())?,
        };
        if self.source_metadata.record_id || self.source_metadata.index_key {
            let (sequenced, clustered) = tx.record_layout(database, collection)?;
            self.source_metadata.record_id &= sequenced || clustered;
            self.source_metadata.clustered = clustered;
        }
        if !self.hinted
            && query.literal_id
            && query.fast_point_id().is_some()
            && !self.stages[..self.source_end]
                .iter()
                .any(|s| matches!(s, Stage::Skip(_)))
        {
            // The direct _id lookup bypasses index and sort key generation.
            self.source_metadata.index_key = false;
            self.source_metadata.sort_key = false;
        }
        if let Some(trial) = &mut self.source_trial {
            trial.set_source_metadata(&self.source_metadata);
        }
        let sort = self
            .source_sort
            .and_then(|position| match &self.stages[position] {
                Stage::Sort(sort) => sort.index_pattern(),
                _ => unreachable!(),
            });
        let policy = tx.index_filter(
            database,
            collection,
            &query,
            sort,
            || {
                let transform = self.stages[..self.source_end]
                    .iter()
                    .rev()
                    .find_map(|stage| {
                        if let Stage::Transform(value) = stage {
                            Some(value.clone())
                        } else {
                            None
                        }
                    });
                crate::plan_trial::Output::Pipeline {
                    transform,
                    projection: self.source_projection.clone(),
                    empty: matches!(self.source_batch, source::SourceBatch::Empty { .. }),
                    materialized: self.source_materialized,
                    metadata: self.source_metadata.clone(),
                }
                .cache_fields()
            },
            hint,
        )?;
        if policy.active() {
            // The initial pipeline parse precedes view and collection resolution.
            // Replace its hinted scan before opening any executor or trial.
            self.secondary_hint = false;
            self.natural_hint = !policy.identifier();
            self.hinted = hint.explicit() || !policy.identifier();
            if !policy.identifier() {
                self.source_bounds = None;
                self.source_branches = None;
                self.source_match_in_branches = false;
                self.source_trial = None;
                self.source_order = ScanOrder::Natural(false);
            } else if hint.explicit() {
                self.source_bounds = query.identifier_bounds()?.map(Arc::new);
                self.source_order = if self.source_bounds.is_some() {
                    ScanOrder::Identifier(false)
                } else {
                    ScanOrder::Natural(false)
                };
            }
        }
        let hint = policy.hint(hint);
        if policy.forward_clustered_sort && policy.identifier() {
            let direction = hint.natural_direction()?;
            if direction.is_none_or(|rev| rev != sort.unwrap().fields[0].1) {
                self.bounded_clustered_direction = Some(direction.unwrap_or(false));
            }
        }
        // Custom clustered names are resolved only after opening the catalog.
        if self.secondary_hint && !hint.secondary() && !policy.active() {
            self.source_bounds = query.identifier_bounds()?.map(Arc::new);
            self.source_order = ScanOrder::Identifier(false);
        }
        self.secondary_hint &= hint.secondary();
        let geographic = if exists
            && !hint.explicit()
            && !self.point_sort_elided()
            && sort.is_none()
            && query.geographic_predicate().is_some()
        {
            tx.geographic_read_index(database, collection, &query, self.api_strict, &policy)?
        } else {
            None
        };
        let competition = if exists && !hint.explicit() && geographic.is_none() {
            self.scan_competition(tx, (database, collection), &query, sort, &policy)?
        } else {
            None
        };
        let index = if geographic.is_some() {
            geographic
        } else if competition.is_some() {
            None
        } else if self.secondary_hint {
            let Hint::Index(value) = hint else {
                unreachable!()
            };
            tx.resolve_query_hint(database, collection, value, self.api_strict, &query)?
        } else if exists
            && !hint.explicit()
            && !self.point_sort_elided()
            && self.source_bounds.is_none()
            && !query.trivially_false()
        {
            match sort {
                Some(sort) => tx.automatic_sort_index(
                    database,
                    collection,
                    &query,
                    sort,
                    self.api_strict,
                    &policy,
                )?,
                None => {
                    tx.automatic_read_index(database, collection, &query, self.api_strict, &policy)?
                }
            }
        } else {
            None
        };
        if index.is_none() {
            hint.validate_collection(exists)?;
        }
        // An absent namespace or an EOF plan does not construct native slots.
        // A real, empty collection still validates them during preparation.
        if exists && self.native_source_expressions && !query.trivially_false() {
            for stage in &mut self.stages[..self.source_end] {
                if let Stage::Match(query) = stage {
                    query.validate_native_builtins()?;
                }
            }
        }
        // Group slots are prepared even when the source predicate yields an
        // EOF plan. A missing namespace still bypasses native preparation.
        if exists {
            for stage in &mut self.stages {
                if let Stage::Group(group) = stage {
                    group.validate_native_builtins()?;
                }
            }
        }
        if self.source_uuid.is_none() {
            self.source_uuid = tx
                .collection_read_identity(database, collection)?
                .map(|(_, uuid)| uuid);
        }
        for stage in &mut self.stages {
            if let Stage::Lookup(lookup) = stage {
                lookup.prepare(tx, database)?;
            }
        }
        if competition.is_none() && index.is_none() {
            if self.source_end != 0 && self.source_trial.is_none() && self.source_branches.is_none()
            {
                if let Some(Stage::Match(first)) = self.stages.first_mut() {
                    if let Some(bound) = tx.clustered_predicate(database, collection, first)? {
                        if self.source_order.identifier() {
                            self.source_bounds = bound.identifier_bounds()?.map(Arc::new);
                        }
                        *first = bound;
                    }
                }
            }
            hint.validate_collection(exists)?;
        }
        if let Some(index) = &index {
            for stage in &mut self.stages[..self.source_end] {
                if let Stage::Match(query) = stage {
                    query.prepare_secondary_expression_constants(index)?;
                }
            }
        }
        Ok(Choice {
            index,
            competition,
            explicit: hint.explicit(),
            filtered: policy.active(),
        })
    }

    pub(super) fn secondary_limit_exhausted(&self) -> bool {
        self.secondary_sorted && self.source_sort.is_some_and(|index| matches!(&self.stages[index], Stage::Sort(sort) if sort.ordered_limit_exhausted()))
    }

    pub(super) fn secondary_row(&mut self, value: Value) -> Result<Option<Value>> {
        if self.secondary_sorted {
            let index = self.source_sort.unwrap();
            let Some(row) = self.apply_range(value, 0, index)? else {
                return Ok(None);
            };
            let Stage::Sort(sort) = &mut self.stages[index] else {
                unreachable!()
            };
            if !sort.accept_ordered() {
                return Ok(None);
            }
            let row = self.source_metadata.ordered(row, sort)?;
            self.apply_range(row, index + 1, self.source_end)
        } else {
            self.apply_range(value, 0, self.source_end)
        }
    }

    pub(super) fn consume_secondary_query(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        batch: &mut Batch,
    ) -> Result<()> {
        loop {
            if self.cutoff.is_some() || self.secondary_limit_exhausted() {
                self.close_source(self.source_end);
                return Ok(());
            }
            let trial = self.secondary.as_ref().unwrap().has_trial();
            if trial {
                let Some(row) = self.secondary.as_mut().unwrap().next_trial(tx)? else {
                    self.close_source(self.source_end);
                    return Ok(());
                };
                self.emit(row, batch)?;
            } else {
                let Some(document) = self
                    .secondary
                    .as_mut()
                    .unwrap()
                    .next(tx, &self.source_metadata)?
                else {
                    self.close_source(self.source_end);
                    return Ok(());
                };
                if let Some(row) = self.secondary_row(document)? {
                    self.emit(row, batch)?;
                }
            }
            if batch.full() || self.pending.is_some() {
                return Ok(());
            }
        }
    }
}
