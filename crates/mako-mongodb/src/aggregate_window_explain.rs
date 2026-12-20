//! Canonical window expressions and retained bytes for executionStats.
use super::*;
use bson::doc;
use std::mem::size_of_val;

#[derive(Default)]
struct Usage {
    peak: usize,
}

pub(super) struct Metrics {
    functions: Vec<Usage>,
    peak: usize,
}

fn serialize(expr: &Expression) -> Result<Bson> {
    expr.serialize_for_plan()?
        .materialize(crate::expression::MAX_RESULT_BYTES)
}

impl Column {
    fn describe(&mut self) -> Result<Document> {
        Ok(match &mut self.input {
            Function::Accumulator(frame) => frame.describe()?,
            Function::Rank(Rank::Document) => doc! {"$documentNumber":{}},
            Function::Rank(Rank::Standard) => doc! {"$rank":{}},
            Function::Rank(Rank::Dense) => doc! {"$denseRank":{}},
            Function::Locf(expr) => doc! {"$locf":serialize(expr)?},
            Function::Linear(expr) => doc! {"$linearFill":serialize(expr)?},
            Function::Shift(shift) => doc! {"$shift":{
                "by":shift.by,
                "output":serialize(&shift.output)?,
                "default":shift.fallback.materialize(crate::expression::MAX_RESULT_BYTES)?
            }},
            Function::MovingAverage(average) => {
                let key = if matches!(average.smoothing, Bson::Int64(_)) {
                    "N"
                } else {
                    "alpha"
                };
                doc! {"$expMovingAvg":{key:average.smoothing.clone(), "input":serialize(&average.input)?}}
            }
        })
    }

    fn state_bytes(&self) -> usize {
        let state = match &self.input {
            Function::Accumulator(frame) => frame.state_bytes().saturating_add(frame.retained()),
            Function::Rank(_) => std::mem::size_of::<Ranks>(),
            Function::MovingAverage(avg) => size_of_val(&avg.state),
            Function::Shift(shift) => {
                size_of_val(shift.as_ref()).saturating_add(shift.fallback.memory())
            }
            Function::Locf(_) | Function::Linear(_) => self.last.as_ref().map_or(0, Value::memory),
        };
        state.saturating_add(size_of_val(self))
    }
}

impl Window {
    pub(in crate::aggregate) fn describe(&mut self, execute: bool) -> Result<Document> {
        let mut spec = Document::new();
        if let Some(partition) = &self.partition {
            spec.insert("partitionBy", serialize(partition)?);
        }
        if let Some(sort) = &self.keys {
            spec.insert("sortBy", sort.diagnostic_pattern());
        }
        let mut output = Document::new();
        for column in &mut self.columns {
            output.insert(column.path.join_names("."), column.describe()?);
        }
        spec.insert("output", output);
        if execute {
            self.metrics = Some(Box::new(Metrics {
                functions: self.columns.iter().map(|_| Usage::default()).collect(),
                peak: 0,
            }));
        }
        Ok(doc! {"$_internalSetWindowFields":spec})
    }

    pub(super) fn track_memory(&mut self) {
        let Some(metrics) = &mut self.metrics else {
            return;
        };
        // Shared lag history is charged once across all shift functions.
        let mut total = self
            .bytes
            .saturating_add(self.history.bytes)
            .saturating_add(size_of_val(self.range_keys.as_slice()));
        for (column, usage) in self.columns.iter().zip(&mut metrics.functions) {
            let state = column.state_bytes();
            total = total.saturating_add(state);
            usage.peak = usage.peak.max(state);
        }
        metrics.peak = metrics.peak.max(total);
    }

    pub(in crate::aggregate) fn describe_stats(&self, description: &mut Document) {
        let Some(metrics) = &self.metrics else { return };
        // A limit can clear the live columns before the plan is rendered.
        let names = description
            .get_document("$_internalSetWindowFields")
            .unwrap()
            .get_document("output")
            .unwrap()
            .keys();
        let usage: Document = names
            .zip(&metrics.functions)
            .map(|(name, usage)| (name.clone(), Bson::Int64(usage.peak as i64)))
            .collect();
        description.insert("maxFunctionMemoryUsageBytes", usage);
        description.insert("maxTotalMemoryUsageBytes", metrics.peak as i64);
        // Blocking sorts account for their spills separately.
        description.insert("usedDisk", false);
    }
}
