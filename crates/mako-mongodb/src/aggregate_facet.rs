//! Independent facet branches consume bounded shared input batches.
use super::{external::Input, Pipeline, Stage};
use crate::{
    error::{Error, Result},
    expression::Dependencies,
    expression_value::Value,
    storage::DocumentTransaction,
};
use bson::FieldName;

#[path = "aggregate_facet_parse.rs"]
mod parse;

const BUFFER_BYTES: usize = 100 * 1024 * 1024;
const RESULT_BYTES: usize = 100 * 1024 * 1024;

pub(super) struct Branch {
    name: FieldName,
    parsed: Vec<Stage>,
    pipeline: Option<Box<Pipeline>>,
    rows: Vec<Value>,
    done: bool,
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
        self.branches.clear();
        self.done = true;
    }
}
