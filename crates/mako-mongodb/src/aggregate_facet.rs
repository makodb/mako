//! Independent facet branches consume bounded shared input batches.
use super::{external::Input, Pipeline, Stage};
use crate::{
    error::{Error, Result},
    expression::Dependencies,
    expression_value::Value,
    storage::DocumentTransaction,
};
use bson::{doc, Document, FieldName};
use std::time::{Duration, Instant};

#[path = "aggregate_facet_parse.rs"]
mod parse;

const BUFFER_BYTES: usize = 100 * 1024 * 1024;
const RESULT_BYTES: usize = 100 * 1024 * 1024;

pub(super) struct Branch {
    name: FieldName,
    parsed: Vec<Stage>,
    pipeline: Option<Box<Pipeline>>,
    explain: Option<Box<BranchExplain>>,
    rows: Vec<Value>,
    done: bool,
}

struct BranchExplain {
    stages: Vec<Document>,
    elapsed: Duration,
}

pub(super) struct Facet {
    branches: Vec<Branch>,
    input: Vec<Value>,
    input_bytes: usize,
    result_bytes: usize,
    resume: usize,
    output: Option<Value>,
    done: bool,
}

impl Facet {
    pub(super) fn reads_foreign(&self) -> bool {
        self.branches
            .iter()
            .any(|branch| branch.pipeline.as_ref().is_some_and(|p| p.reads_foreign()))
    }

    pub(super) fn contains_sample(&self) -> bool {
        self.branches.iter().any(|branch| {
            let stages = branch
                .pipeline
                .as_ref()
                .map_or(&branch.parsed, |p| &p.stages);
            stages.iter().any(|s| matches!(s, Stage::Sample(_)))
        })
    }

    pub(super) fn prepare_explain(
        &mut self,
        request: &crate::explain::Request,
        original: Option<&Document>,
    ) -> Result<()> {
        for branch in &mut self.branches {
            let stages = original
                .and_then(|f| f.get_array(&branch.name).ok())
                .map_or(&[][..], |a| a.as_slice());
            let pipeline = branch.pipeline.as_mut().expect("optimized facet branch");
            branch.explain = Some(Box::new(BranchExplain {
                stages: pipeline.describe_pipeline(request, stages)?,
                elapsed: Duration::ZERO,
            }));
            if request.verbosity != crate::explain::Verbosity::QueryPlanner {
                pipeline.explain_rows = Some(vec![0; pipeline.stages.len() + 1].into_boxed_slice());
            }
        }
        Ok(())
    }

    pub(super) fn explain_result(
        &mut self,
        request: &crate::explain::Request,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Document> {
        let mut facets = Document::new();
        for branch in &mut self.branches {
            let pipeline = branch.pipeline.as_mut().expect("optimized facet branch");
            let mut result = branch.explain.take().expect("prepared facet explain");
            pipeline.finish_descriptions(
                &mut result.stages,
                request,
                storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
            )?;
            // The consumer reports only the rows pulled by this branch.
            // Another branch can exhaust the entire shared input.
            result
                .stages
                .insert(0, doc! {"$internalFacetTeeConsumer":{}});
            crate::explain::Response::annotate_stages(
                &mut result.stages,
                pipeline.explain_rows.as_deref(),
                result.elapsed.as_millis() as i64,
            );
            facets.insert(&branch.name, result.stages);
        }
        Ok(doc! {"$facet":facets})
    }

    pub(super) fn optimize(&mut self) -> Result<()> {
        for branch in &mut self.branches {
            if branch.pipeline.is_none() {
                branch.pipeline = Some(Box::new(Pipeline::from_stages(
                    std::mem::take(&mut branch.parsed),
                    &crate::hint::Hint::None,
                    false,
                    0,
                )?));
            }
        }
        Ok(())
    }

    pub(super) fn dependencies(&mut self, dependencies: &mut Dependencies) {
        for branch in &mut self.branches {
            let stages = if let Some(pipeline) = &mut branch.pipeline {
                &mut pipeline.stages
            } else {
                &mut branch.parsed
            };
            super::plan::residual_dependencies(stages, dependencies);
        }
    }

    pub(super) fn push(
        &mut self,
        value: Value,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Option<Value>> {
        self.input_bytes = self.input_bytes.saturating_add(value.cursor_bytes());
        self.input.push(value);
        if self.input_bytes >= BUFFER_BYTES {
            self.process_batch(false, storage)?;
        }
        Ok(self.output.take())
    }

    pub(super) fn finish(
        &mut self,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        if !self.done {
            self.process_batch(true, storage)?;
        }
        Ok(())
    }

    pub(super) fn next(&mut self) -> Option<Value> {
        self.output.take()
    }

    fn process_batch(
        &mut self,
        end: bool,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        let start = self.resume;
        for offset in 0..self.branches.len() {
            let index = (start + offset) % self.branches.len();
            let branch = &mut self.branches[index];
            if branch.done {
                continue;
            }
            let mut position = 0;
            let started = branch.explain.as_ref().map(|_| Instant::now());
            while !branch.done {
                crate::session_cache::check_interrupt()?;
                let (rows, more, paused) = branch.pipeline.as_mut().unwrap().page_facet_values(
                    || {
                        if let Some(value) = self.input.get(position) {
                            position += 1;
                            Ok(Input::Value(value.clone()))
                        } else if end {
                            Ok(Input::End)
                        } else {
                            Ok(Input::Pause)
                        }
                    },
                    storage
                        .as_mut()
                        .map(|(tx, database)| (&mut **tx, *database)),
                )?;
                for value in rows {
                    self.result_bytes = self.result_bytes.saturating_add(value.cursor_bytes());
                    if self.result_bytes > RESULT_BYTES {
                        return Err(Error::new(
                            4031700,
                            "Location4031700",
                            format!("document constructed by $facet is {} bytes, which exceeds the limit of {RESULT_BYTES} bytes", self.result_bytes),
                        ));
                    }
                    branch.rows.push(value);
                }
                branch.done = !more;
                if paused {
                    // The final consumer requests the next shared batch while
                    // still running. Resume that consumer before wrapping.
                    self.resume = index;
                    break;
                }
            }
            if let (Some(metrics), Some(started)) = (&mut branch.explain, started) {
                metrics.elapsed += started.elapsed();
            }
            if branch.done {
                self.resume = (index + 1) % self.branches.len();
            }
        }
        self.input.clear();
        self.input_bytes = 0;
        if self.branches.iter().all(|branch| branch.done) {
            self.output = Some(Value::object(
                self.branches
                    .iter_mut()
                    .map(|branch| {
                        (
                            branch.name.clone(),
                            Value::array(std::mem::take(&mut branch.rows)),
                        )
                    })
                    .collect(),
            ));
            self.done = true;
        }
        Ok(())
    }

    pub(super) fn clear(&mut self) {
        self.input.clear();
        self.output = None;
        // A downstream limit may close the producer before its metrics
        // have been serialized. Retain only branches with a pending explain.
        self.branches.retain(|b| b.explain.is_some());
        self.done = true;
    }
}
