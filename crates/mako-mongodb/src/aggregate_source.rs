//! Buffer the source query separately from residual aggregation stages. Source
//! EOF releases the collection dependency while buffered rows remain readable.
use super::*;
use std::collections::VecDeque;

pub(super) enum LookupScan {
    Identifier(Box<crate::index_scan::Scan>),
    Clustered(Box<crate::clustered::scan::Range>),
}

pub(super) const SOURCE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
enum CacheState {
    #[default]
    Empty,
    Building,
    Ready,
    Abandoned,
}

/// Foreign prefix output retained before a correlated residual stage.
/// Only consumed rows enter the cache, and only observed EOF completes it.
#[derive(Default)]
pub(super) struct LookupInputCache {
    state: CacheState,
    rows: Vec<Value>,
    bytes: usize,
    position: usize,
}

impl LookupInputCache {
    pub fn start(&mut self) {
        match self.state {
            CacheState::Empty => self.state = CacheState::Building,
            CacheState::Building => self.abandon_build(),
            CacheState::Ready => self.position = 0,
            CacheState::Abandoned => (),
        }
    }

    pub fn abandon_build(&mut self) {
        if matches!(self.state, CacheState::Building) {
            self.rows.clear();
            self.state = CacheState::Abandoned;
        }
    }

    pub(super) fn ready(&self) -> bool {
        matches!(self.state, CacheState::Ready)
    }

    pub(super) fn abandoned(&self) -> bool {
        matches!(self.state, CacheState::Abandoned)
    }

    pub(super) fn next(&mut self) -> Option<Value> {
        let value = self.rows.get(self.position).cloned();
        self.position += usize::from(value.is_some());
        value
    }

    pub(super) fn record(&mut self, value: &Value) {
        if matches!(self.state, CacheState::Building) {
            self.bytes = self.bytes.saturating_add(value.cursor_bytes());
            if self.bytes > 100 * 1024 * 1024 {
                self.abandon_build();
            } else {
                self.rows.push(value.clone());
            }
        }
    }

    pub(super) fn complete(&mut self) {
        if matches!(self.state, CacheState::Building) {
            // Completion belongs to this reader's EOF. Replay starts only
            // when another outer document attaches the retained cache.
            self.position = self.rows.len();
            self.state = CacheState::Ready;
        }
    }
}

pub(super) enum SourceBatch {
    Rows(VecDeque<Value>),
    Empty { count: usize, value: Value },
}

impl SourceBatch {
    pub fn new(empty: bool) -> Self {
        if empty {
            Self::Empty {
                count: 0,
                value: Value::object(Vec::new()),
            }
        } else {
            Self::Rows(VecDeque::new())
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Rows(rows) => rows.len(),
            Self::Empty { count, .. } => *count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn charge(&self, materialized: bool) -> usize {
        match self {
            Self::Rows(rows) => rows.iter().fold(0usize, |bytes, row| {
                bytes.saturating_add(if materialized {
                    row.cursor_bytes()
                } else {
                    112usize.saturating_add(row.bytes())
                })
            }),
            Self::Empty { .. } => 0,
        }
    }

    /// Return the source byte-budget charge. An empty-document source retains
    /// only a count, regardless of the number of documents represented.
    pub(super) fn push(&mut self, value: Value, materialized: bool) -> Result<usize> {
        match self {
            Self::Rows(rows) => {
                let bytes = if materialized {
                    value.cursor_bytes()
                } else {
                    112usize.saturating_add(value.bytes())
                };
                rows.push_back(value);
                Ok(bytes)
            }
            Self::Empty { count, .. } => {
                *count = count
                    .checked_add(1)
                    .ok_or_else(|| Error::new(15, "Overflow", "source row count overflow"))?;
                Ok(0)
            }
        }
    }

    pub fn pop_front(&mut self) -> Option<Value> {
        match self {
            Self::Rows(rows) => rows.pop_front(),
            Self::Empty { count, value } if *count != 0 => {
                *count -= 1;
                Some(value.clone())
            }
            Self::Empty { .. } => None,
        }
    }

    pub fn clear(&mut self) {
        match self {
            Self::Rows(rows) => rows.clear(),
            Self::Empty { count, .. } => *count = 0,
        }
    }

    #[cfg(test)]
    pub fn memory(&self) -> usize {
        match self {
            Self::Rows(rows) => rows.iter().map(Value::memory).sum(),
            Self::Empty { value, .. } => value.memory(),
        }
    }
}

impl Pipeline {
    pub(super) fn collection_row(&self, document: Document, id: Option<i64>) -> Result<Value> {
        let identifier = matches!(self.source_order, ScanOrder::Identifier(_))
            || self.source_branches.is_some()
            || self.source_match_in_branches;
        self.source_metadata.input(document, id, None, identifier)
    }

    fn push_source(&mut self, value: Value) -> Result<usize> {
        let value = match &self.source_projection {
            Some(projection) => projection.apply_pipeline(&value)?.with_metadata(&value),
            None => value,
        };
        self.source_batch.push(value, self.source_materialized)
    }

    // A buffered source and a direct query share the same continuation,
    // including work spent moving across disjoint identifier intervals.
    pub(super) fn visit_source_rows(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        collection: &str,
        mut consume: impl FnMut(&mut Self, &[u8], Document, Option<i64>) -> Result<bool>,
    ) -> Result<bool> {
        let reverse = self.source_order.reverse();
        let mut read = self.lookup_scan.take();
        if let Some(LookupScan::Identifier(scan)) = read.as_mut() {
            use crate::index_scan::Step;
            let before = scan.keys_examined;
            let exhausted = loop {
                match scan.work(tx, db, collection, reverse)? {
                    Step::Eof => break true,
                    Step::NeedTime => continue,
                    Step::Advanced((key, record)) => {
                        if let Some(doc) = tx.fetch_reference(&record)? {
                            crate::explain::examined_document(false);
                            if !consume(self, &key, doc, record.record_id())? {
                                break false;
                            }
                        }
                    }
                }
            };
            crate::explain::examined_keys((scan.keys_examined - before) as i64);
            self.lookup_scan = read;
            return Ok(exhausted);
        }
        let after = self.after.clone();
        let bounds = self.source_bounds.clone();
        let mut branches = self.source_branches.take();
        let mut crossed = false;
        let result=tx.visit_records_after(
            db,
            collection,
            after.as_deref(),
            crate::storage::Scan{
                order:self.source_order,
                bounds:bounds.as_deref(),
                branches:branches.as_mut(),
            },
            |key,doc,id|{
                if matches!(read.as_ref(),Some(LookupScan::Clustered(range)) if range.past(key,reverse)){
                    crossed=true;
                    return Ok(false);
                }
                consume(self,key,doc,id)
            },
        );
        self.lookup_scan = read;
        self.source_branches = if self.source_done { None } else { branches };
        Ok(result? || crossed)
    }

    pub(super) fn load_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
    ) -> Result<()> {
        if self.search.is_some() {
            let mut bytes = self.source_batch.charge(self.source_materialized);
            loop {
                crate::session_cache::check_interrupt()?;
                let Some(row) = self
                    .search
                    .as_mut()
                    .unwrap()
                    .next(tx, database, collection)?
                else {
                    self.close_source(0);
                    break;
                };
                bytes = bytes.saturating_add(self.push_source(row)?);
                if self
                    .search
                    .as_ref()
                    .is_some_and(search::Search::trial_drained)
                    || bytes > SOURCE_BYTES
                    || (self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count)
                {
                    break;
                }
            }
            return Ok(());
        }
        if self.source_prefix.is_some() {
            let mut bytes = self.source_batch.charge(self.source_materialized);
            loop {
                crate::session_cache::check_interrupt()?;
                let (rows, more) = self
                    .source_prefix
                    .as_mut()
                    .unwrap()
                    .page_values(tx, database, collection, generation)?;
                for row in rows {
                    bytes = bytes.saturating_add(self.push_source(row)?);
                }
                if !more {
                    self.close_source(0);
                    break;
                }
                if bytes > SOURCE_BYTES
                    || (self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count)
                {
                    if self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count
                    {
                        self.source_batch_count =
                            self.source_batch_count.checked_mul(2).unwrap_or(0);
                    }
                    break;
                }
            }
            return Ok(());
        }
        if self.native_query {
            self.source_batch_count = 1;
        }
        if generation.is_none() {
            self.close_source(self.source_end);
            self.cutoff = None;
            return Ok(());
        }
        if tx.collection_generation(database, collection)? != generation {
            return Err(self.source_dropped(tx, database, collection)?);
        }
        if let Some(scan) = self.distinct.as_deref() {
            match scan {
                crate::distinct::seek::Cursor::Secondary { index, .. } => {
                    // Restoring a cursor nested in a classic aggregation
                    // happens when the running stage asks for its next batch.
                    index
                        .restore(tx, database, collection)
                        .map_err(Error::during_execution)?
                }
                crate::distinct::seek::Cursor::Identifier { .. } => {
                    if tx
                        .collection_scan_identity(database, collection)?
                        .map(|(_, id)| id)
                        != self.source_identifier
                    {
                        return Err(Error::index_dropped("_id_").during_execution());
                    }
                }
            }
            let mut bytes = self.source_batch.charge(self.source_materialized);
            loop {
                let Some(record) = self
                    .distinct
                    .as_mut()
                    .unwrap()
                    .next(tx, (database, collection))?
                else {
                    self.close_source(self.source_end);
                    break;
                };
                let Some(doc) = tx.fetch_reference(&record)? else {
                    continue;
                };
                bytes = bytes.saturating_add(self.push_source(Value::from_document(doc)?)?);
                if self.source_batch_count != 0
                    && self.source_batch.len() >= self.source_batch_count
                {
                    self.source_batch_count = self.source_batch_count.checked_mul(2).unwrap_or(0);
                    break;
                }
                if bytes > SOURCE_BYTES {
                    break;
                }
            }
            return Ok(());
        }
        if let Some(secondary) = &self.secondary {
            secondary.validate(tx, database, collection)?;
        }
        if let Some((mut rows, eof)) = self.lookup_trial_rows.take() {
            let mut bytes = self.source_batch.charge(self.source_materialized);
            while let Some(row) = rows.pop_front() {
                // The trial already applied source projection and cardinality.
                bytes =
                    bytes.saturating_add(self.source_batch.push(row, self.source_materialized)?);
                if bytes > SOURCE_BYTES
                    || (self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count)
                {
                    self.lookup_trial_rows = Some((rows, eof));
                    if self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count
                    {
                        self.source_batch_count =
                            self.source_batch_count.checked_mul(2).unwrap_or(0);
                    }
                    return Ok(());
                }
            }
            if eof {
                self.close_source(self.source_end);
                return Ok(());
            }
        }
        if self.secondary.is_some() && (self.source_sort.is_none() || self.secondary_sorted) {
            return self.load_secondary_source(tx);
        }
        if self.source_trial.is_some() {
            let mut bytes = self.source_batch.charge(self.source_materialized);
            loop {
                let Some(value) = self
                    .source_trial
                    .as_mut()
                    .unwrap()
                    .next(tx, database, collection)?
                else {
                    self.close_source(self.source_end);
                    break;
                };
                bytes =
                    bytes.saturating_add(self.source_batch.push(value, self.source_materialized)?);
                if self.source_trial.as_ref().unwrap().drained() {
                    self.close_source(self.source_end);
                    break;
                }
                if bytes > SOURCE_BYTES
                    || (self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count)
                {
                    if self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count
                    {
                        self.source_batch_count =
                            self.source_batch_count.checked_mul(2).unwrap_or(0);
                    }
                    break;
                }
            }
            return Ok(());
        }
        if let Some(index) = self.source_sort {
            if let Some(reverse) = self.identifier_direction(index) {
                return self.load_identifier_source(tx, database, collection, index, reverse);
            }
            self.prepare_sort_source(tx, database, collection, index)?;
            let mut bytes = self.source_batch.charge(self.source_materialized);
            loop {
                let Some(row) = self.next_sort_row(tx, index)? else {
                    self.close_source(self.source_end);
                    break;
                };
                if let Some(row) = self.apply_range(row, index + 1, self.source_end)? {
                    bytes = bytes.saturating_add(self.push_source(row)?);
                }
                if self.cutoff.take().is_some() {
                    self.close_source(self.source_end);
                    break;
                }
                if bytes > SOURCE_BYTES
                    || (self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count)
                {
                    if self.source_batch_count != 0
                        && self.source_batch.len() >= self.source_batch_count
                    {
                        self.source_batch_count =
                            self.source_batch_count.checked_mul(2).unwrap_or(0);
                    }
                    break;
                }
            }
            return Ok(());
        }
        let point = match self.stages.first() {
            Some(Stage::Match(query))
                if self.source_end != 0 && !self.hinted && self.lookup_scan.is_none() =>
            {
                query.point_id().cloned()
            }
            _ => None,
        };
        if let Some(id) = point {
            if let Some((document, record)) = tx.get_with_record(database, collection, &id)? {
                if let Some(value) =
                    self.apply_range(self.collection_row(document, record)?, 0, self.source_end)?
                {
                    self.push_source(value)?;
                }
            }
            self.close_source(self.source_end);
            self.cutoff = None;
            return Ok(());
        }
        let mut bytes = self.source_batch.charge(self.source_materialized);
        let exhausted =
            self.visit_source_rows(tx, database, collection, |pipe, key, document, record| {
                if pipe.source_trial_work_limit.is_some() {
                    pipe.source_trial_works += 1;
                }
                let output =
                    pipe.apply_range(pipe.collection_row(document, record)?, 0, pipe.source_end)?;
                pipe.after = Some(key.to_vec());
                if let Some(value) = output {
                    bytes = bytes.saturating_add(pipe.push_source(value)?);
                }
                Ok(pipe.cutoff.is_none()
                    && pipe
                        .source_trial_work_limit
                        .is_none_or(|limit| pipe.source_trial_works < limit)
                    && bytes <= SOURCE_BYTES
                    && (pipe.source_batch_count == 0
                        || pipe.source_batch.len() < pipe.source_batch_count))
            })?;
        if exhausted || self.cutoff.is_some() {
            self.close_source(self.source_end);
            // A source limit has finished loading its buffer. A later limit
            // must still be able to dispose the remaining buffered rows.
            self.cutoff = None;
        } else if self.source_batch_count != 0 && self.source_batch.len() >= self.source_batch_count
        {
            self.source_batch_count = self.source_batch_count.checked_mul(2).unwrap_or(0);
        }
        Ok(())
    }

    pub(super) fn point_sort_elided(&self) -> bool {
        !self.hinted
            && self.source_sort == Some(1)
            && matches!(self.stages.first(), Some(Stage::Match(query)) if query.literal_id && query.fast_point_id().is_some())
            && !self.stages[..self.source_end]
                .iter()
                .any(|stage| matches!(stage, Stage::Skip(_)))
    }

    pub(super) fn identifier_direction(&self, index: usize) -> Option<bool> {
        if let Some(reverse) = self
            .bounded_clustered_direction
            .filter(|_| !self.secondary_hint)
        {
            return Some(reverse);
        }
        if self.natural_hint || self.secondary_hint || self.point_sort_elided() {
            return None;
        }
        match &self.stages[index] {
            Stage::Sort(sort) => sort.identifier_direction(),
            _ => None,
        }
    }

    fn identifier_row(&mut self, document: Document, index: usize) -> Result<Option<Value>> {
        if matches!(&self.stages[index], Stage::Sort(sort) if sort.identifier_limit_exhausted()) {
            self.close_source(self.source_end);
            return Ok(None);
        }
        let value = self.source_metadata.input(document, None, None, true)?;
        let Some(value) = self.apply_range(value, 0, index)? else {
            return Ok(None);
        };
        let Stage::Sort(sort) = &mut self.stages[index] else {
            unreachable!();
        };
        if !sort.accept_identifier() {
            self.close_source(self.source_end);
            return Ok(None);
        }
        Ok(Some(self.source_metadata.ordered(value, sort)?))
    }

    fn load_identifier_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: usize,
        reverse: bool,
    ) -> Result<()> {
        let after = self.after.clone();
        let mut bytes = self.source_batch.charge(self.source_materialized);
        let bounds = self.source_bounds.clone();
        let mut branches = self.source_branches.take();
        let result = tx.visit_identifier_plan(
            database,
            collection,
            crate::storage::IdentifierScan {
                after: after.as_deref(),
                reverse,
                bounds: bounds.as_deref(),
                branches: branches.as_mut(),
            },
            |key, document| {
                self.after = Some(key.to_vec());
                if let Some(row) = self.identifier_row(document, index)? {
                    if let Some(row) = self.apply_range(row, index + 1, self.source_end)? {
                        bytes = bytes.saturating_add(self.push_source(row)?);
                    }
                }
                Ok(!self.source_done
                    && self.cutoff.is_none()
                    && bytes <= SOURCE_BYTES
                    && (self.source_batch_count == 0
                        || self.source_batch.len() < self.source_batch_count))
            },
        );
        self.source_branches = if self.source_done { None } else { branches };
        let exhausted = result?;
        if exhausted || self.cutoff.is_some() || self.source_done {
            self.close_source(self.source_end);
            self.cutoff = None;
        } else if self.source_batch_count != 0 && self.source_batch.len() >= self.source_batch_count
        {
            self.source_batch_count = self.source_batch_count.checked_mul(2).unwrap_or(0);
        }
        Ok(())
    }

    fn consume_identifier_query(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: usize,
        reverse: bool,
        batch: &mut Batch,
    ) -> Result<()> {
        if matches!(&self.stages[index], Stage::Sort(sort) if sort.identifier_limit_exhausted()) {
            self.close_source(self.source_end);
            return Ok(());
        }
        let after = self.after.clone();
        let bounds = self.source_bounds.clone();
        let mut branches = self.source_branches.take();
        let result = tx.visit_identifier_plan(
            database,
            collection,
            crate::storage::IdentifierScan {
                after: after.as_deref(),
                reverse,
                bounds: bounds.as_deref(),
                branches: branches.as_mut(),
            },
            |key, document| {
                self.after = Some(key.to_vec());
                if let Some(row) = self.identifier_row(document, index)? {
                    if let Some(row) = self.apply(row, index + 1)? {
                        self.emit(row, batch)?;
                    }
                }
                Ok(!self.source_done
                    && !batch.full()
                    && self.pending.is_none()
                    && self.cutoff.is_none())
            },
        );
        self.source_branches = if self.source_done { None } else { branches };
        let exhausted = result?;
        if !batch.full()
            && self.pending.is_none()
            && (exhausted || self.cutoff.is_some() || self.source_done)
        {
            self.close_source(self.source_end);
        }
        Ok(())
    }

    fn load_secondary_source(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<()> {
        let mut bytes = self.source_batch.charge(self.source_materialized);
        loop {
            if self.cutoff.is_some() || self.secondary_limit_exhausted() {
                self.close_source(self.source_end);
                self.cutoff = None;
                break;
            }
            if self.secondary.as_ref().unwrap().has_trial() {
                let Some(row) = self.secondary.as_mut().unwrap().next_trial(tx)? else {
                    self.close_source(self.source_end);
                    break;
                };
                bytes =
                    bytes.saturating_add(self.source_batch.push(row, self.source_materialized)?);
                if self.secondary.as_ref().unwrap().trial_drained() {
                    self.close_source(self.source_end);
                    break;
                }
            } else {
                let Some(document) = self
                    .secondary
                    .as_mut()
                    .unwrap()
                    .next(tx, &self.source_metadata)?
                else {
                    self.close_source(self.source_end);
                    break;
                };
                if let Some(row) = self.secondary_row(document)? {
                    bytes = bytes.saturating_add(self.push_source(row)?);
                }
            }
            if self.cutoff.is_some() || self.secondary_limit_exhausted() {
                self.close_source(self.source_end);
                self.cutoff = None;
                break;
            }
            if bytes > SOURCE_BYTES
                || (self.source_batch_count != 0
                    && self.source_batch.len() >= self.source_batch_count)
            {
                if self.source_batch_count != 0
                    && self.source_batch.len() >= self.source_batch_count
                {
                    self.source_batch_count = self.source_batch_count.checked_mul(2).unwrap_or(0);
                }
                break;
            }
        }
        Ok(())
    }

    fn push_sort_source(&mut self, value: Value, index: usize) -> Result<()> {
        if let Some(row) = self.apply_range(value, 0, index)? {
            let Stage::Sort(sort) = &self.stages[index] else {
                unreachable!()
            };
            let key = if self.point_sort_elided() {
                Vec::new()
            } else {
                sort.key(&row)?
            };
            let row = self.source_metadata.sorted(row, &key)?;
            let row = if matches!(self.source_batch, SourceBatch::Empty { .. }) {
                Value::object(Vec::new())
            } else if let Some(projection) = &self.source_projection {
                projection.apply_pipeline(&row)?.with_metadata(&row)
            } else if let Some(Stage::Transform(transform)) =
                self.stages.get(self.source_end.saturating_sub(1))
            {
                let Stage::Sort(sort) = &self.stages[index] else {
                    unreachable!()
                };
                if transform.source_projection(false)
                    && sort
                        .paths()
                        .all(|path| transform.input_path(path).as_deref() == Some(path))
                {
                    transform.apply(&row)?.with_metadata(&row)
                } else {
                    row
                }
            } else {
                row
            };
            let Stage::Sort(sort) = &mut self.stages[index] else {
                unreachable!()
            };
            sort.push_keyed(row, key)?;
        }
        Ok(())
    }

    fn prepare_sort_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        index: usize,
    ) -> Result<()> {
        if self.source_sort_loaded {
            return Ok(());
        }
        if self
            .secondary
            .as_ref()
            .is_some_and(|source| source.late_fetch())
        {
            let Stage::Sort(sort) = &mut self.stages[index] else {
                unreachable!()
            };
            sort.use_encoded_keys();
            while let Some((row, key)) = self.secondary.as_mut().unwrap().next_sort_input(tx)? {
                sort.push_keyed(row, key)?;
            }
        } else if self.secondary.is_some() {
            while let Some(document) = self
                .secondary
                .as_mut()
                .unwrap()
                .next(tx, &self.source_metadata)?
            {
                self.push_sort_source(document, index)?;
            }
        } else {
            let bounds = self.source_bounds.clone();
            let mut branches = self.source_branches.take();
            tx.visit_documents_after(
                database,
                collection,
                None,
                crate::storage::Scan {
                    order: self.source_order,
                    bounds: bounds.as_deref(),
                    branches: branches.as_mut(),
                },
                |_, document| {
                    self.push_sort_source(self.collection_row(document, None)?, index)?;
                    Ok(true)
                },
            )?;
        }
        let Stage::Sort(sort) = &mut self.stages[index] else {
            unreachable!()
        };
        sort.finish()?;
        self.source_sort_loaded = true;
        Ok(())
    }

    fn next_sort_row(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: usize,
    ) -> Result<Option<Value>> {
        loop {
            let Stage::Sort(sort) = &mut self.stages[index] else {
                unreachable!()
            };
            let Some(row) = sort.next()? else {
                return Ok(None);
            };
            if let Some(source) = self.secondary.as_ref().filter(|source| source.late_fetch()) {
                if let Some(row) = source.fetch_sort_row(tx, &row)? {
                    return Ok(Some(row));
                }
            } else {
                return Ok(Some(row));
            }
        }
    }

    pub(super) fn consume_query_sort(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        batch: &mut Batch,
    ) -> Result<()> {
        if generation.is_none() {
            self.close_source(self.source_end);
            return Ok(());
        }
        let index = self.source_sort.unwrap();
        if let Some(reverse) = self.identifier_direction(index) {
            return self.consume_identifier_query(tx, database, collection, index, reverse, batch);
        }
        self.prepare_sort_source(tx, database, collection, index)?;
        loop {
            let Some(row) = self.next_sort_row(tx, index)? else {
                self.close_source(self.source_end);
                return Ok(());
            };
            if let Some(row) = self.apply(row, index + 1)? {
                self.emit(row, batch)?;
            }
            if batch.full() || self.pending.is_some() {
                return Ok(());
            }
            if let Some(cutoff) = self.cutoff {
                self.close_source(cutoff + 1);
                return Ok(());
            }
        }
    }

    pub(super) fn consume_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        batch: &mut Batch,
    ) -> Result<()> {
        loop {
            if self.native_query {
                if let Some(cutoff) = self.cutoff.take() {
                    self.close_source(cutoff + 1);
                }
            }
            let (start, value) =
                if let Some(expansion) = self.next_expansion(Some((tx, database)))? {
                    expansion
                } else {
                    if self.source_batch.is_empty() && !self.source_done {
                        self.load_source(tx, database, collection, generation)?;
                    }
                    let Some(value) = self.source_batch.pop_front() else {
                        return Ok(());
                    };
                    (self.source_end, value)
                };
            if let Some(output) = self.apply_with_storage(value, start, Some((tx, database)))? {
                self.emit(output, batch)?;
            }
            if batch.full() || self.pending.is_some() {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_cache_replays_only_after_eof_and_abandons_oversized_inputs() {
        let row = Value::from_document(bson::doc! {"x":1}).unwrap();
        let mut cache = LookupInputCache::default();
        cache.start();
        cache.record(&row);
        cache.complete();
        assert!(
            cache.next().is_none(),
            "the building reader already consumed this row"
        );
        cache.start();
        assert_eq!(cache.next().unwrap().identity(), row.identity());
        assert!(cache.next().is_none());

        let payload = Value::from_bson(Bson::String("x".repeat(1024 * 1024))).unwrap();
        let row = Value::object(vec![("payload".into(), payload)]);
        let mut cache = LookupInputCache::default();
        cache.start();
        for _ in 0..101 {
            cache.record(&row);
        }
        cache.complete();
        assert!(!cache.ready());
        assert!(cache.rows.is_empty());
        cache.start();
        cache.record(&Value::object(Vec::new()));
        cache.complete();
        assert!(
            !cache.ready(),
            "an abandoned cache must not restart after input shrinks"
        );
    }

    #[test]
    fn empty_source_retains_one_value_and_a_count() {
        let mut batch = SourceBatch::new(true);
        let memory = batch.memory();
        let input = Value::from_bson(Bson::String("x".repeat(1024 * 1024))).unwrap();
        for _ in 0..100_000 {
            assert_eq!(batch.push(input.clone(), false).unwrap(), 0);
        }
        assert_eq!(batch.len(), 100_000);
        assert_eq!(batch.memory(), memory);
        let first = batch.pop_front().unwrap();
        let second = batch.pop_front().unwrap();
        assert_eq!(first.identity(), second.identity());
        assert!(first.fields().unwrap().is_empty());
        assert_eq!(batch.len(), 99_998);
        batch.clear();
        assert!(batch.pop_front().is_none());
    }
}
