//! Distinct retains its BSON set semantics while reading an expanded view.
use super::{values::Values, Request};
use crate::{error::Result, storage::DocumentTransaction};
use bson::{doc, Bson, Document};

impl Request<'_> {
    pub(crate) fn into_view_pipeline(
        self,
        command: &Document,
    ) -> (Vec<Bson>, crate::hint::Hint, crate::collation::Collation) {
        let mut stages = Vec::new();
        if let Ok(query) = command.get_document("query") {
            if !query.is_empty() {
                stages.push(doc! {"$match":query}.into());
            }
        }
        let key = Bson::from(bson::FieldName::from(self.key));
        stages.push(
            doc! {"$replaceRoot":{"newRoot":{"_internalUnwoundArray":{
                "$_internalFindAllValuesAtPath":key
            }}}}
            .into(),
        );
        stages.push(
            doc! {"$unwind":{"path":"$_internalUnwoundArray","preserveNullAndEmptyArrays":true}}
                .into(),
        );
        stages.push(
            doc! {"$group":{"_id":Bson::Null,"distinct":{"$addToSet":"$_internalUnwoundArray"}}}
                .into(),
        );
        (stages, self.hint, self.ordering)
    }

    pub(crate) fn execute_view(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        view: &str,
        command: &Document,
        context: &crate::expression::Context,
    ) -> Result<Vec<Bson>> {
        let _ordering = self.ordering.enter();
        let (source, mut stages) = tx.resolve_view(database, view)?;
        let _physical = tx.source_ordering(database, &source)?.enter();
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
        let identity = tx.collection_scan_identity(database, &source)?;
        let generation = identity.map(|(generation, _)| generation);
        pipeline
            .resolve_hint(tx, database, &source, &self.hint, generation.is_some())
            .map_err(|error| {
                error.with_plan_context(|attempted| {
                    pipeline.hint_diagnostic(Some(tx), attempted, database, &source)
                })
            })?;
        if let Some((_, id)) = identity {
            pipeline.record_scan(tx, database, id);
        }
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
