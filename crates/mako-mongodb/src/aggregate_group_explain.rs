//! Execution counters are opt-in. Keep high water marks after a spill,
//! an early downstream limit, or the last group leaving the hash table.
use super::{Bson, Grouping, Result, Value};
use bson::{doc, Document};

#[derive(Default)]
pub(super) struct Metrics {
    memory: Vec<Usage>,
    output: i64,
    spills: i64,
    disk: i64,
    spilled_bytes: i64,
    records: i64,
}

#[derive(Clone, Default)]
struct Usage {
    current: usize,
    peak: usize,
}

impl Metrics {
    pub(super) fn resize(&mut self, index: usize, before: usize, after: usize) {
        let usage = &mut self.memory[index];
        usage.current = usage.current.saturating_sub(before).saturating_add(after);
        usage.peak = usage.peak.max(usage.current);
    }

    pub(super) fn spill(&mut self, records: usize, bytes: usize, disk: i64) {
        if records != 0 {
            self.records = self.records.saturating_add(records as i64);
            self.spills += 1;
            self.spilled_bytes = self.spilled_bytes.saturating_add(bytes as i64);
            self.memory.iter_mut().for_each(|m| m.current = 0);
        }
        self.disk = disk;
    }

    pub(super) fn returned(&mut self, row: &Value) {
        self.output = self.output.saturating_add(row.memory() as i64);
    }

    fn append(&self, description: &mut Document, usage: Document) {
        description.extend(doc! {
            "maxAccumulatorMemoryUsageBytes":usage, "totalOutputDataSizeBytes":self.output,
            "usedDisk":self.spills!=0, "spills":self.spills, "spilledDataStorageSize":self.disk,
            "numBytesSpilledEstimate":self.spilled_bytes, "spilledRecords":self.records,
        });
    }
}

impl Grouping {
    pub(in super::super) fn distinct_description(&self) -> Result<Document> {
        let mut root = self.describe_key(true)?;
        for spec in &self.accumulators {
            let value = spec
                .expression
                .serialize_for_plan()?
                .materialize(crate::expression::MAX_RESULT_BYTES)?;
            root.insert(&spec.name, value);
        }
        Ok(doc! {"$groupByDistinctScan":{"newRoot":root}})
    }

    fn describe_key(&self, distinct: bool) -> Result<Document> {
        let key = match (&self.key, distinct) {
            (super::Expression::Field(path), true) => {
                super::Expression::field(path.parts.clone()).serialize_for_plan()?
            }
            _ => self.key.serialize_for_plan()?,
        };
        let mut key = key.materialize(crate::expression::MAX_RESULT_BYTES)?;
        if let Some(field) = &self.key_field {
            let mut named = Document::new();
            named.insert(field, key);
            key = Bson::Document(named);
        }
        Ok(doc! {"_id":key})
    }

    pub(in super::super) fn describe(&mut self, execute: bool) -> Result<Document> {
        let mut fields = self.describe_key(false)?;
        for spec in &self.accumulators {
            fields.insert(&spec.name, spec.explain()?);
        }
        if execute {
            self.metrics = Some(Box::new(Metrics {
                memory: vec![Usage::default(); self.accumulators.len()],
                ..Metrics::default()
            }));
        }
        Ok(doc! {"$group":fields})
    }

    pub(in super::super) fn describe_stats(&self, description: &mut Document) {
        if let Some(stats) = &self.metrics {
            let usage = self
                .accumulators
                .iter()
                .zip(&stats.memory)
                .map(|(spec, mem)| (spec.name.clone(), Bson::Int64(mem.peak as i64)))
                .collect();
            stats.append(description, usage);
        }
    }

    pub(in super::super) fn describe_count(
        field: &bson::FieldName,
        count: Option<u64>,
    ) -> Document {
        let mut spec = doc! {"_id":{"$const":Bson::Null}};
        spec.insert(field, doc! {"$sum":{"$const":1}});
        let mut description = doc! {"$group":spec};
        if let Some(count) = count {
            let mut usage = Document::new();
            let bytes = if count == 0 {
                0
            } else {
                std::mem::size_of::<u64>() as i64
            };
            usage.insert(field, bytes);
            let stats = Metrics {
                output: if count == 0 {
                    0
                } else {
                    bytes + field.len() as i64
                },
                ..Metrics::default()
            };
            stats.append(&mut description, usage);
        }
        description
    }
}
