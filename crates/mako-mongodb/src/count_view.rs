//! A count on a view expands into the ordinary aggregation executor.
use super::*;
use bson::doc;

impl<'a> Request<'a> {
    pub(crate) fn parse_view(
        command: &'a Document,
        context: &crate::expression::Context,
    ) -> Result<Self> {
        Self::parse(command, context).map_err(|error| {
            if error.message == b"skip must be nonnegative" {
                if let Some(value) = command.get("skip") {
                    let mut message =
                        b"BSON field 'skip' value must be >= 0, actual value '".to_vec();
                    if crate::bson_diagnostic::value(&mut message, value).is_ok() {
                        message.push(b'\'');
                        return Error::from_bytes(2, "BadValue", message);
                    }
                }
            }
            if error.message == b"limit must be an exact signed 64-bit integer" {
                if let Some(value) = command.get("limit") {
                    let mut message = b"Expected an integer: limit: ".to_vec();
                    if crate::bson_diagnostic::value(&mut message, value).is_ok() {
                        return Error::from_bytes(9, "FailedToParse", message);
                    }
                }
            }
            error
        })
    }

    pub(crate) fn execute_view(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        view: &str,
        command: &Document,
        context: &crate::expression::Context,
    ) -> Result<u64> {
        let _ordering = self.ordering.enter();
        let (source, mut stages) = tx.resolve_view(database, view)?;
        let _physical = tx.source_ordering(database, &source)?.enter();
        if let Ok(query) = command.get_document("query") {
            if !query.is_empty() {
                stages.push(doc! {"$match":query}.into());
            }
        }
        if self.skip != 0 {
            stages.push(doc! {"$skip":self.skip as i64}.into());
        }
        if let Some(limit) = self.limit {
            stages.push(doc! {"$limit":limit as i64}.into());
        }
        stages.push(doc! {"$count":"count"}.into());
        let mut pipeline = crate::aggregate::Pipeline::parse(
            &stages,
            &context.clone().with_database(database),
            true,
            &self.hint,
        )?;
        pipeline.set_api_strict(self.api_strict);
        let generation = tx.collection_generation(database, &source)?;
        pipeline
            .resolve_hint(tx, database, &source, &self.hint, generation.is_some())
            .map_err(|error| {
                error.with_plan_context(|attempted| {
                    pipeline.hint_diagnostic(Some(tx), attempted, database, &source)
                })
            })?;
        let (rows, more) = pipeline
            .page(tx, database, &source, generation, 101)
            .map_err(|error| {
                error.with_executor_context("PlanExecutor error during aggregation")
            })?;
        debug_assert!(!more && rows.len() <= 1);
        let Some(row) = rows.first() else {
            return Ok(0);
        };
        match row.get("count") {
            Some(Bson::Int32(value)) if *value >= 0 => Ok(*value as u64),
            Some(Bson::Int64(value)) if *value >= 0 => Ok(*value as u64),
            _ => Err(Error::new(
                15,
                "Overflow",
                "count exceeds signed 64-bit range",
            )),
        }
    }
}
