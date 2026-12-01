//! Streaming aggregation over a bounded native storage visitor. Stage state and
//! the one unreturned output survive between cursor batches.
use crate::{
    error::{Error, Result},
    expression_value::Value,
    storage::DocumentTransaction,
    MAX_BSON_BYTES,
};
use bson::{Bson, Document};

pub(crate) struct Pipeline {
    stages: Vec<Stage>,
    after: Option<Vec<u8>>,
    pending: Option<Value>,
    cutoff: Option<usize>,
    source_done: bool,
    finish: usize,
    done: bool,
    first: bool,
    pub bytes: usize,
}

enum Stage {
    Skip(u64),
    Limit(u64),
    Count { field: String, count: u64 },
}

struct Batch {
    rows: Vec<Document>,
    bytes: usize,
    limit: usize,
    reserve: usize,
}

impl Batch {
    fn full(&self) -> bool {
        self.rows.len() == self.limit
    }
}

impl Pipeline {
    pub fn parse(values: &[Bson]) -> Result<Self> {
        crate::pipeline_stage::validate_envelope(values)?;
        if values.len() > 1000 {
            return Err(Error::new(
                7749501,
                "Location7749501",
                "pipeline exceeds the 1000 stage limit",
            ));
        }
        let mut stages = Vec::new();
        let mut bytes = 0;
        for value in values {
            let (name, operand) = value.as_document().unwrap().iter().next().unwrap();
            let stage = match name.as_str() {
                "$skip" | "$limit" => {
                    let count = crate::key::numeric_integer(operand)?
                        .filter(|value| *value >= 0)
                        .ok_or_else(|| {
                            if name == "$skip" {
                                Error::new(
                                    5107200,
                                    "Location5107200",
                                    "$skip requires a nonnegative 64-bit integer",
                                )
                            } else {
                                Error::new(
                                    5107201,
                                    "Location5107201",
                                    "$limit requires a nonnegative 64-bit integer",
                                )
                            }
                        })? as u64;
                    if name == "$skip" {
                        Stage::Skip(count)
                    } else {
                        if count == 0 {
                            return Err(Error::new(
                                15958,
                                "Location15958",
                                "$limit must be positive",
                            ));
                        }
                        Stage::Limit(count)
                    }
                }
                "$count" => {
                    let field = operand.as_str().ok_or_else(|| {
                        Error::new(40156, "Location40156", "$count requires a string")
                    })?;
                    if field.is_empty() {
                        return Err(Error::new(
                            40157,
                            "Location40157",
                            "$count field must not be empty",
                        ));
                    }
                    if field.starts_with('$') {
                        return Err(Error::new(
                            40158,
                            "Location40158",
                            "$count field must not start with '$'",
                        ));
                    }
                    if field.contains('\0') {
                        return Err(Error::new(
                            40159,
                            "Location40159",
                            "$count field must not contain NUL",
                        ));
                    }
                    if field.contains('.') {
                        return Err(Error::new(
                            40160,
                            "Location40160",
                            "$count field must not contain '.'",
                        ));
                    }
                    if field == "_id" {
                        return Err(Error::new(
                            15948,
                            "Location15948",
                            "$count field must not be '_id'",
                        ));
                    }
                    bytes += field.len();
                    Stage::Count {
                        field: field.into(),
                        count: 0,
                    }
                }
                _ => {
                    return Err(Error::unsupported(format!(
                        "aggregation stage {name} is not implemented"
                    )))
                }
            };
            stages.push(stage);
        }
        bytes += stages.capacity() * std::mem::size_of::<Stage>();
        Ok(Self {
            stages,
            after: None,
            pending: None,
            cutoff: None,
            source_done: false,
            finish: 0,
            done: false,
            first: true,
            bytes,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        self.after
            .as_ref()
            .map_or(0, Vec::len)
            .saturating_add(self.pending.as_ref().map_or(0, Value::memory))
    }

    fn apply(&mut self, value: Value, start: usize) -> Result<Option<Value>> {
        for (index, stage) in self.stages.iter_mut().enumerate().skip(start) {
            match stage {
                Stage::Skip(remaining) if *remaining != 0 => {
                    *remaining -= 1;
                    return Ok(None);
                }
                Stage::Skip(_) => (),
                Stage::Limit(remaining) => {
                    if *remaining == 0 {
                        return Ok(None);
                    }
                    *remaining -= 1;
                    if *remaining == 0 {
                        self.cutoff = Some(self.cutoff.map_or(index, |old| old.min(index)));
                    }
                }
                Stage::Count { count, .. } => {
                    *count = count
                        .checked_add(1)
                        .ok_or_else(|| Error::new(15, "Overflow", "aggregation count overflow"))?;
                    return Ok(None);
                }
            }
        }
        Ok(Some(value))
    }

    fn emit(&mut self, value: Value, batch: &mut Batch) -> Result<()> {
        value.check_size(Some(crate::expression::MAX_RESULT_BYTES))?;
        if !batch.rows.is_empty() && batch.bytes + value.bytes() + batch.reserve > MAX_BSON_BYTES {
            self.pending = Some(value);
        } else {
            batch.bytes += value.bytes() + batch.rows.len().to_string().len() + 2;
            let Bson::Document(document) =
                value.materialize(crate::expression::MAX_RESULT_BYTES)?
            else {
                unreachable!("aggregation stages emit documents");
            };
            batch.rows.push(document);
        }
        Ok(())
    }

    fn close_source(&mut self, finish: usize) {
        self.source_done = true;
        self.finish = finish;
        self.after = None;
    }

    fn full_batch(&mut self, batch: Batch, first: bool) -> (Vec<Document>, bool) {
        // Pure skip/limit pipelines run as a source query on the reference.
        // getMore can observe that query's exhausted limit without reading
        // another row. The initial aggregate batch does not make this check.
        if !first
            && self.pending.is_none()
            && self.cutoff.is_some()
            && self
                .stages
                .iter()
                .all(|stage| matches!(stage, Stage::Skip(_) | Stage::Limit(_)))
        {
            self.close_source(self.stages.len());
            self.done = true;
        }
        (batch.rows, !self.done)
    }

    pub fn page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        limit: usize,
    ) -> Result<(Vec<Document>, bool)> {
        let first = std::mem::replace(&mut self.first, false);
        // A source missing at cursor creation remains empty after later creates.
        // A drained source no longer depends on the collection's incarnation.
        if !self.source_done
            && generation.is_some()
            && tx.collection_generation(database, collection)? != generation
        {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        if limit == 0 {
            return Ok((Vec::new(), !self.done));
        }
        let mut batch = Batch {
            rows: Vec::new(),
            // The reference's append budget includes the OP_MSG header and
            // partially built cursor/array envelope. getMore also reserves
            // five bytes for its empty resume-token BSON. Namespace/id fields
            // are appended later and do not affect this boundary.
            bytes: if first { 53 } else { 52 },
            limit,
            reserve: if first { 0 } else { 5 },
        };
        if let Some(value) = self.pending.take() {
            self.emit(value, &mut batch)?;
        }
        if batch.full() {
            return Ok(self.full_batch(batch, first));
        }
        if !self.source_done {
            if let Some(cutoff) = self.cutoff {
                self.close_source(cutoff + 1);
            } else if generation.is_none() {
                self.close_source(0);
            } else {
                let after = self.after.clone();
                let exhausted = tx.visit_documents_after(
                    database,
                    collection,
                    after.as_deref(),
                    |key, document| {
                        let output = self.apply(Value::from_document(document)?, 0)?;
                        self.after = Some(key.to_vec());
                        if let Some(value) = output {
                            self.emit(value, &mut batch)?;
                        }
                        Ok(!batch.full() && self.pending.is_none() && self.cutoff.is_none())
                    },
                )?;
                // Do not ask for EOF after satisfying a batch. The reference
                // keeps that cursor and its collection dependency until getMore.
                if batch.full() || self.pending.is_some() {
                    return Ok(self.full_batch(batch, first));
                }
                if exhausted {
                    self.close_source(0);
                } else if let Some(cutoff) = self.cutoff {
                    self.close_source(cutoff + 1);
                }
            }
        }
        while self.finish < self.stages.len() {
            let index = self.finish;
            self.finish += 1;
            if let Stage::Count { field, count } = &self.stages[index] {
                if *count != 0 {
                    let count = if let Ok(value) = i32::try_from(*count) {
                        Bson::Int32(value)
                    } else if let Ok(value) = i64::try_from(*count) {
                        Bson::Int64(value)
                    } else {
                        Bson::Double(*count as f64)
                    };
                    let value = Value::object(vec![(field.clone(), Value::from_bson(count)?)]);
                    if let Some(value) = self.apply(value, index + 1)? {
                        self.emit(value, &mut batch)?;
                    }
                    if batch.full() || self.pending.is_some() {
                        return Ok(self.full_batch(batch, first));
                    }
                }
            }
        }
        self.done = true;
        Ok((batch.rows, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn count_results_promote_at_integer_boundaries_and_finish_once() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for (count, expected) in [
            (i32::MAX as u64, Bson::Int32(i32::MAX)),
            (i32::MAX as u64 + 1, Bson::Int64(i64::from(i32::MAX) + 1)),
            (i64::MAX as u64, Bson::Int64(i64::MAX)),
            (
                i64::MAX as u64 + 1,
                Bson::Double((i64::MAX as u64 + 1) as f64),
            ),
        ] {
            let mut pipeline = Pipeline::parse(&[Bson::Document(doc! { "$count": "n" })]).unwrap();
            let Stage::Count {
                count: accumulated, ..
            } = &mut pipeline.stages[0]
            else {
                unreachable!()
            };
            *accumulated = count;
            let (rows, more) = store
                .transaction(&mut worker, |tx| pipeline.page(tx, "test", "rows", None, 1))
                .unwrap();
            assert_eq!(rows, [doc! { "n": expected }]);
            assert!(more);
            let (rows, more) = store
                .transaction(&mut worker, |tx| pipeline.page(tx, "test", "rows", None, 1))
                .unwrap();
            assert!(rows.is_empty());
            assert!(!more);
        }
    }
}
