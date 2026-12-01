//! Buffer the source query separately from residual aggregation stages. Source
//! EOF releases the collection dependency while buffered rows remain readable.
use super::*;
use std::collections::VecDeque;

const SOURCE_BYTES: usize = 4 * 1024 * 1024;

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

    /// Return the source byte-budget charge. An empty-document source retains
    /// only a count, regardless of the number of documents represented.
    fn push(&mut self, value: Value, materialized: bool) -> Result<usize> {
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
    fn push_source(&mut self, value: Value) -> Result<usize> {
        let value = match &self.source_projection {
            Some(projection) => projection.apply_pipeline(&value)?,
            None => value,
        };
        self.source_batch.push(value, self.source_materialized)
    }

    fn load_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
    ) -> Result<()> {
        if generation.is_none() {
            self.close_source(self.source_end);
            self.cutoff = None;
            return Ok(());
        }
        if tx.collection_generation(database, collection)? != generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        if let Some(index) = self.source_sort {
            self.prepare_sort_source(tx, database, collection, index)?;
            let mut bytes = 0usize;
            loop {
                let Stage::Sort(sort) = &mut self.stages[index] else {
                    unreachable!()
                };
                let Some(row) = sort.next()? else {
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
            Some(Stage::Match(query)) if self.source_end != 0 => query.point_id().cloned(),
            _ => None,
        };
        if let Some(id) = point {
            if let Some(document) = tx.get(database, collection, &id)? {
                if let Some(value) =
                    self.apply_range(Value::from_document(document)?, 0, self.source_end)?
                {
                    self.push_source(value)?;
                }
            }
            self.close_source(self.source_end);
            self.cutoff = None;
            return Ok(());
        }
        let after = self.after.clone();
        let mut bytes = 0usize;
        let exhausted =
            tx.visit_documents_after(database, collection, after.as_deref(), |key, document| {
                let output =
                    self.apply_range(Value::from_document(document)?, 0, self.source_end)?;
                self.after = Some(key.to_vec());
                if let Some(value) = output {
                    bytes = bytes.saturating_add(self.push_source(value)?);
                }
                Ok(self.cutoff.is_none()
                    && bytes <= SOURCE_BYTES
                    && (self.source_batch_count == 0
                        || self.source_batch.len() < self.source_batch_count))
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
        self.source_sort == Some(1)
            && matches!(self.stages.first(), Some(Stage::Match(query)) if query.literal_id && query.point_id().is_some())
            && !self.stages[..self.source_end]
                .iter()
                .any(|stage| matches!(stage, Stage::Skip(_)))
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
        tx.visit_documents_after(database, collection, None, |_, document| {
            if let Some(row) = self.apply_range(Value::from_document(document)?, 0, index)? {
                let Stage::Sort(sort) = &self.stages[index] else {
                    unreachable!()
                };
                let key = if self.point_sort_elided() {
                    Vec::new()
                } else {
                    sort.key(&row)?
                };
                let row = if matches!(self.source_batch, SourceBatch::Empty { .. }) {
                    Value::object(Vec::new())
                } else if let Some(projection) = &self.source_projection {
                    projection.apply_pipeline(&row)?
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
                        transform.apply(&row)?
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
            Ok(true)
        })?;
        let Stage::Sort(sort) = &mut self.stages[index] else {
            unreachable!()
        };
        sort.finish()?;
        self.source_sort_loaded = true;
        Ok(())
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
        self.prepare_sort_source(tx, database, collection, index)?;
        loop {
            let Stage::Sort(sort) = &mut self.stages[index] else {
                unreachable!()
            };
            let Some(row) = sort.next()? else {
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
            let (start, value) = if let Some(expansion) = self.next_expansion()? {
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
            if let Some(output) = self.apply(value, start)? {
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
