//! Distinct retains its BSON set semantics while reading an expanded view.
use super::{values::Values, Request};
use crate::{error::Result, storage::DocumentTransaction};
use bson::{doc, Bson, Document};

impl Request<'_> {
    pub(crate) fn execute_view(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        view: &str,
        command: &Document,
        context: &crate::expression::Context,
    ) -> Result<Vec<Bson>> {
        self.ordering.validate_view()?;
        let (source, mut stages) = tx.resolve_view(database, view)?;
        if let Ok(query) = command.get_document("query") {
            if !query.is_empty() {
                stages.push(doc! {"$match":query}.into());
            }
        }
        // Keep the path root as a residual object transformation. The source
        // query derives its projection from dependencies, as it does for the
        // server's internal distinct path collector.
        let mut retained = Document::new();
        retained.insert(self.path[0].clone(), format!("${}", self.path[0]));
        stages.push(doc! {"$replaceWith":retained}.into());
        let mut pipeline = crate::aggregate::Pipeline::parse(
            &stages,
            &context.clone().with_database(database),
            true,
            &self.hint,
        )?;
        let generation = tx.collection_generation(database, &source)?;
        pipeline
            .resolve_hint(tx, database, &source, &self.hint, generation.is_some())
            .map_err(|error| {
                error.with_plan_context(|| pipeline.hint_diagnostic(database, &source))
            })?;
        let mut values = Values::default();
        loop {
            self.check_deadline()?;
            let (rows, more) = pipeline
                .page(tx, database, &source, generation, 101)
                .map_err(|error| {
                    error.with_executor_context("PlanExecutor error during aggregation")
                })?;
            for row in rows {
                values.document(&row, &self.path)?;
            }
            if !more {
                break;
            }
        }
        values.finish()
    }
}
