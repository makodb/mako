//! $unionWith appends a second cursor after the upstream pipeline drains.
//! Validate and optimize the branch before any results are returned, but defer
//! opening its collection until demanded. No transaction lives across getMore.
use super::{Bson, Context, DocumentTransaction, Error, Hint, Pipeline, Result, Stage, Value};

pub(super) struct Union {
    collection: Option<String>,
    context: Context,
    allow_disk: bool,
    // A view prefix must be planned together with the original branch.
    raw: Vec<Bson>,
    parsed: Vec<Stage>,
    pipeline: Option<Box<Pipeline>>,
    source: Option<Source>,
}

enum Source {
    Documents {
        pending: bool,
    },
    Collection {
        name: String,
        generation: Option<[u8; 12]>,
        ordering: crate::collation::Collation,
    },
}

fn specification(operand: &Bson) -> Result<(Option<&str>, &[Bson])> {
    if let Some(name) = operand.as_str() {
        return Ok((Some(name), &[]));
    }
    let fields = operand.as_document().ok_or_else(|| {
        Error::new(
            9,
            "FailedToParse",
            format!(
                "the $unionWith stage specification must be an object or string, but found {}",
                crate::command::bson_type_name(operand)
            ),
        )
    })?;
    let mut collection = None;
    let mut pipeline: &[Bson] = &[];
    for (key, value) in fields {
        match key.as_str() {
            Some("coll") if matches!(value, Bson::Null | Bson::Undefined) => (),
            Some("coll") => {
                collection = Some(value.as_str().ok_or_else(|| {
                    crate::ddl_request::wrong_type("$unionWith.coll", value, "string")
                })?);
            }
            Some("pipeline") => {
                pipeline = value.as_array().ok_or_else(|| {
                    Error::new(14, "TypeMismatch", "A pipeline must be an array of objects")
                })?;
                if pipeline.iter().any(|stage| stage.as_document().is_none()) {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        "Each element of the 'pipeline' array must be an object",
                    ));
                }
            }
            _ => return Err(crate::ddl_request::unknown("$unionWith", key)),
        }
    }
    Ok((collection, pipeline))
}

impl Union {
    pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let (collection, values) = specification(operand)?;
        if let Some(name) = collection {
            if name.contains('\0') {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "namespaces cannot have embedded null characters",
                ));
            }
            if name.starts_with('.') {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!("Collection names cannot start with '.': {name}"),
                ));
            }
        } else if !values
            .first()
            .and_then(Bson::as_document)
            .is_some_and(|stage| stage.contains_key("$documents"))
        {
            return Err(Error::new(9, "FailedToParse", "$unionWith stage without explicit collection must have a pipeline with $documents as first stage"));
        }
        crate::pipeline_stage::validate_envelope(values)?;
        for stage in values {
            let name = stage.as_document().unwrap().keys().next().unwrap();
            if name == "$out" || name == "$merge" {
                return Err(Error::new(
                    31441,
                    "Location31441",
                    format!("{name} is not allowed within a $unionWith's sub-pipeline"),
                ));
            }
            if name == "$currentOp" {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "$currentOp must be run against the 'admin' database with {aggregate: 1}",
                ));
            }
        }
        let context = context.subpipeline()?;
        let parsed = Pipeline::parse_stages_observed(
            values,
            &context,
            allow_disk,
            collection.is_some(),
            collection.is_none(),
            |_| {},
        )?;
        Ok(Self {
            collection: collection.map(str::to_owned),
            context: context.without_local_tracking(),
            allow_disk,
            raw: if collection.is_some() {
                values.to_vec()
            } else {
                Vec::new()
            },
            parsed,
            pipeline: None,
            source: None,
        })
    }

    pub(super) fn allowed_inside_facet(&self) -> bool {
        self.collection.is_some() && self.parsed.iter().all(Stage::allowed_inside_facet)
    }

    pub(super) fn optimize(&mut self) -> Result<()> {
        // Splitting a native lookup prefix plans the residual pipeline again.
        // The first pass has already moved the parsed branch into its cursor.
        if self.pipeline.is_some() {
            return Ok(());
        }
        self.pipeline = Some(Box::new(Pipeline::from_stages(
            std::mem::take(&mut self.parsed),
            &Hint::None,
            self.collection.is_some(),
            usize::from(self.collection.is_none()),
        )?));
        Ok(())
    }

    pub(super) fn start(
        &mut self,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        let Some(name) = &self.collection else {
            self.source = Some(Source::Documents { pending: true });
            return Ok(());
        };
        let (tx, database) = storage.ok_or_else(|| {
            Error::unsupported("$unionWith requires an aggregation storage context")
        })?;
        if name.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Namespace {database} is not a valid collection name"),
            ));
        }
        let (name, mut view) = tx.resolve_view(database, name)?;
        let planned_for_identifier = crate::collation::matches_identifier();
        let ordering = tx.source_ordering(database, &name)?;
        let _physical = ordering.enter();
        let mut pipeline = self.pipeline.take().unwrap();
        let raw = std::mem::take(&mut self.raw);
        if !view.is_empty() || planned_for_identifier != crate::collation::matches_identifier() {
            view.extend(raw);
            *pipeline = Pipeline::parse(&view, &self.context, self.allow_disk, &Hint::None)?;
        }
        pipeline.set_api_strict(self.context.api_strict());
        let generation = tx
            .collection_read_identity(database, &name)?
            .map(|identity| identity.0);
        pipeline.resolve_hint(tx, database, &name, &Hint::None, generation.is_some())?;
        self.pipeline = Some(Box::new(pipeline.buffered_query()?));
        self.source = Some(Source::Collection {
            name,
            generation,
            ordering,
        });
        Ok(())
    }

    pub(super) fn next(
        &mut self,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Option<Value>> {
        while let Some(source) = &mut self.source {
            crate::session_cache::check_interrupt()?;
            let pipeline = self.pipeline.as_mut().unwrap();
            let (mut rows, more) = match source {
                Source::Documents { pending } => pipeline.page_external_values(
                    || Ok(std::mem::take(pending).then(|| Value::object(Vec::new()))),
                    storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
                )?,
                Source::Collection {
                    name,
                    generation,
                    ordering,
                } => {
                    let _physical = ordering.enter();
                    let (tx, database) = storage.as_mut().ok_or_else(|| {
                        Error::unsupported("$unionWith requires an aggregation storage context")
                    })?;
                    pipeline.page_values(tx, database, name, *generation)?
                }
            };
            if !more {
                self.clear();
            }
            if let Some(row) = rows.pop() {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    pub(super) fn clear(&mut self) {
        self.source = None;
        self.pipeline = None;
        self.raw = Vec::new();
    }
}
