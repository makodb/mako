//! $unionWith appends a second cursor after the upstream pipeline drains.
//! Validate and optimize the branch before any results are returned, but defer
//! opening its collection until demanded. No transaction lives across getMore.
use super::{Bson, Context, DocumentTransaction, Error, Hint, Pipeline, Result, Stage, Value};
use crate::explain::{Request, Verbosity};
use bson::{doc, Document};

pub(super) struct Union {
    collection: Option<String>,
    context: Context,
    allow_disk: bool,
    // A view prefix must be planned together with the original branch.
    raw: Vec<Bson>,
    parsed: Vec<Stage>,
    pipeline: Option<Box<Pipeline>>,
    source: Option<Source>,
    explaining: bool,
    started: bool,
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

/// Distribute a one-to-one transform or a filter to each side of a union.
/// Preserve the original BSON for later view resolution and explain. The
/// caller also keeps the parsed stage names so aliases survive movement.
pub(super) fn append(
    stages: &mut Vec<Stage>,
    stage: Stage,
    raw: &Bson,
    budget: &mut usize,
) -> Result<()> {
    let n = stages
        .iter()
        .rev()
        .take_while(|s| matches!(s, Stage::Union(_)))
        .count();
    if n == 0 || !matches!(stage, Stage::Match(_) | Stage::Transform(_)) {
        stages.push(stage);
        return Ok(());
    }
    // A large projection after hundreds of consecutive unions must not
    // expand into hundreds of copies in memory. Keep the common suffix
    // when distributing it would cost more than a full input document.
    let cost = crate::codec::value_size(raw)?.saturating_mul(n);
    let Some(left) = budget.checked_sub(cost) else {
        stages.push(stage);
        return Ok(());
    };
    *budget = left;
    let at = stages.len() - n;
    for s in &mut stages[at..] {
        let Stage::Union(union) = s else {
            unreachable!()
        };
        let copy = match &stage {
            Stage::Match(q) => Stage::Match(q.clone()),
            Stage::Transform(t) => Stage::Transform(t.clone()),
            _ => unreachable!(),
        };
        append(&mut union.parsed, copy, raw, budget)?;
        union.raw.push(raw.clone());
    }
    stages.insert(at, stage);
    Ok(())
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
            explaining: false,
            started: false,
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

    pub(super) fn prepare_explain(&mut self, operand: Option<&Bson>) -> Result<()> {
        self.explaining = true;
        // Collectionless branches normally retain only their parsed input.
        if self.collection.is_none() {
            let (_, pipeline) = specification(
                operand.ok_or_else(|| Error::unsupported("missing $unionWith pipeline"))?,
            )?;
            self.raw.splice(..0, pipeline.iter().cloned());
        }
        Ok(())
    }

    pub(super) fn explain(
        &mut self,
        request: &Request,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Document> {
        // The reference describes an untouched branch as pipeline stages,
        // without opening a query cursor. Once opened, its nested explain
        // describes a complete run even when an outer limit stopped early.
        let pending = request.verbosity != Verbosity::QueryPlanner && !self.started;
        let mut nested = Request {
            command: Document::new(),
            nested: true,
            help: false,
            deadline: request.deadline,
            verbosity: if pending && self.collection.is_none() {
                Verbosity::QueryPlanner
            } else {
                request.verbosity
            },
            metadata: Document::new(),
        };
        let mut spec = Document::new();
        let mut raw = std::mem::take(&mut self.raw);
        let mut result = if let Some(original) = &self.collection {
            let (tx, database) = storage.ok_or_else(|| {
                Error::unsupported("$unionWith requires an aggregation storage context")
            })?;
            let (name, mut view) = tx.resolve_view(database, original)?;
            let ordering = tx.source_ordering(database, &name)?;
            let _physical = ordering.enter();
            spec.insert("coll", &name);
            if !view.is_empty() && (pending || request.verbosity == Verbosity::QueryPlanner) {
                view.append(&mut raw);
                raw = view;
            }
            if pending {
                // Before cursor extraction a projection still precedes a
                // following limit. Sorts and groups have zeroed metrics.
                let parsed = Pipeline::parse_source_stages(&raw, &self.context, self.allow_disk)?;
                let mut pipeline = Pipeline::from_stages(parsed, &Hint::None, false, 0)?;
                pipeline.explain_rows = Some(vec![0; pipeline.stages.len() + 1].into_boxed_slice());
                let mut descriptions = pipeline.describe_pipeline(&nested, &raw)?;
                pipeline.finish_descriptions(&mut descriptions, &nested, Some((tx, database)))?;
                doc! {"stages":descriptions}
            } else {
                let mut pipeline =
                    Pipeline::parse(&raw, &self.context, self.allow_disk, &Hint::None)?;
                pipeline.set_api_strict(self.context.api_strict());
                nested.command.insert("pipeline", raw);
                pipeline.explain(tx, (database, &name), &Hint::None, &nested, None)?
            }
        } else {
            let mut pipeline =
                Pipeline::parse_document_source(&raw, &self.context, self.allow_disk)?;
            if nested.verbosity != Verbosity::QueryPlanner {
                // Execution stats reparse the original documents expression.
                // Preserve individual constants in the projection description.
                if let Some(operand) = raw.first().and_then(|v| v.as_document()?.get("$documents"))
                {
                    let projection = crate::projection::Projection::parse_pipeline(
                        &doc! {"_tempDocumentsField":operand},
                        false,
                        &self.context,
                    )?;
                    if let Some(Stage::Transform(t)) = pipeline.stages.first_mut() {
                        if let super::Transform::DocumentsArray(p) = t.as_mut() {
                            *p = projection;
                        }
                    }
                }
            }
            nested.command.insert("pipeline", raw);
            let mut pending_row = Some(Value::object(Vec::new()));
            pipeline.explain_external(
                &nested,
                doc! {"$queue":[{}]},
                || Ok(pending_row.take()),
                storage,
                None,
            )?
        };
        let stages = result
            .remove("stages")
            .ok_or_else(|| Error::unsupported("missing nested aggregation cursor"))?;
        spec.insert("pipeline", stages);
        Ok(doc! {"$unionWith":spec})
    }

    pub(super) fn start(
        &mut self,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<()> {
        self.started = true;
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
        if !view.is_empty() || planned_for_identifier != crate::collation::matches_identifier() {
            if self.explaining {
                view.extend_from_slice(&self.raw);
            } else {
                view.append(&mut self.raw);
            }
            *pipeline = Pipeline::parse(&view, &self.context, self.allow_disk, &Hint::None)?;
        }
        if !self.explaining {
            self.raw = Vec::new();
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
        if !self.explaining {
            self.raw = Vec::new();
        }
    }
}
