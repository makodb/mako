//! Retained foreign execution shared by eager and coalesced lookup.
use super::*;

pub(super) enum Foreign {
    Rows { rows: Value, position: usize },
    Pipeline(Box<Execution>),
}

pub(super) struct Execution {
    pipeline: Pipeline,
    database: String,
    collection: String,
    generation: Option<[u8; 12]>,
    external: bool,
    documents: Option<Value>,
    document_index: usize,
    done: bool,
    cache: Vec<Value>,
    cache_bytes: usize,
    read_snapshot: Option<crate::storage::backend::ReadSnapshot>,
    selected_index: Option<String>,
}

impl Foreign {
    fn rows(rows: Value) -> Self {
        Self::Rows { rows, position: 0 }
    }

    pub fn next(
        &mut self,
        lookup: &mut Lookup,
        tx: &mut DocumentTransaction<'_>,
    ) -> Result<Option<Value>> {
        crate::session_cache::check_interrupt()?;
        match self {
            Self::Rows { rows, position } => {
                let Data::Array(values) = rows.data() else {
                    unreachable!()
                };
                let value = values.get(*position).cloned();
                *position += usize::from(value.is_some());
                Ok(value)
            }
            Self::Pipeline(execution) => {
                let _physical = lookup.ordering.as_ref().map(|value| value.enter());
                execution.next(lookup, tx)
            }
        }
    }
}

impl Execution {
    fn pull(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<(Vec<Value>, bool)> {
        let result = if self.external {
            self.pipeline.page_external_values(
                || {
                    let Data::Array(values) = self.documents.as_ref().unwrap().data() else {
                        unreachable!()
                    };
                    let value = values.get(self.document_index).map(|value| {
                        Value::object(vec![("_tempDocumentsField".into(), value.clone())])
                    });
                    self.document_index += usize::from(value.is_some());
                    Ok(value)
                },
                Some((tx, &self.database)),
            )
        } else {
            self.pipeline
                .page_values(tx, &self.database, &self.collection, self.generation)
        };
        result.map_err(|mut error| {
            if error.code != 175 {
                return error;
            }
            if error.message == b"the index used by this cursor was dropped" {
                if let Some(name) = &self.selected_index {
                    error.message =
                        format!("query plan killed :: index '{name}' dropped").into_bytes();
                }
            }
            // A buffered foreign query restores its scan while the running
            // outer executor is pulling a row, after top-level restoration.
            error.during_execution()
        })
    }

    fn next(
        &mut self,
        lookup: &mut Lookup,
        tx: &mut DocumentTransaction<'_>,
    ) -> Result<Option<Value>> {
        if self.done {
            return Ok(None);
        }
        loop {
            crate::session_cache::check_interrupt()?;
            let (mut batch, more) = if let Some(snapshot) = self.read_snapshot.clone() {
                tx.with_read_snapshot(&snapshot, |tx| self.pull(tx))?
            } else {
                self.pull(tx)?
            };
            let value = batch.pop();
            debug_assert!(batch.is_empty());
            if let Some(value) = &value {
                if lookup.cacheable {
                    self.cache_bytes = self.cache_bytes.saturating_add(value.cursor_bytes());
                    if self.cache_bytes > 100 * 1024 * 1024 {
                        lookup.cacheable = false;
                        self.cache.clear();
                    } else {
                        self.cache.push(value.clone());
                    }
                }
            }
            if !more {
                self.done = true;
                self.read_snapshot = None;
                lookup.input_cache = self.pipeline.lookup_input_cache.take();
                if lookup.cacheable {
                    lookup.cached = Some(Value::array(std::mem::take(&mut self.cache)));
                }
            }
            if value.is_some() || self.done {
                return Ok(value);
            }
        }
    }
}

impl Lookup {
    pub(super) fn begin_foreign(
        &mut self,
        input: &Value,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        streaming: bool,
    ) -> Result<Foreign> {
        crate::session_cache::check_interrupt()?;
        if self.ordering.is_none() && self.documents.is_none() {
            self.prepare(tx, database)?;
        }
        let _physical = self.ordering.as_ref().map(|value| value.enter());
        // A basic join resolves a missing foreign source at cursor creation,
        // including an empty initial batch. Later creates cannot supply rows.
        if self.foreign_plan.as_ref().is_some_and(plan::Plan::missing) {
            return Ok(Foreign::rows(Value::array(Vec::new())));
        }
        let database = self.database.as_deref().unwrap_or(database);
        let mut context = self.context.for_lookup_pipeline();
        for (name, expression) in &self.bindings {
            context.bind_lookup(name, expression.evaluate(input, None)?);
        }
        // Bindings still evaluate for every outer row, even if the foreign
        // pipeline never reads them and its result has already been cached.
        if let Some(cached) = &self.cached {
            return Ok(Foreign::rows(cached.clone()));
        }
        let mut stages = self.pipeline.clone();
        if let (Some(local), Some(foreign)) = (&self.local, &self.foreign) {
            let mut values = Vec::new();
            collect(input, local, &mut values);
            if values.is_empty() {
                values.push(Value::null());
            }
            if self.classic_keys {
                Value::array(values.clone()).validate_planned_document()?;
            }
            let values: Vec<_> = values
                .iter()
                .map(|value| value.materialize(usize::MAX))
                .collect::<Result<_>>()?;
            let probes = self
                .foreign_plan
                .as_ref()
                .and_then(|plan| plan.probes(&values));
            // Repeated equality values admit the same point read as one
            // value. Keep the original array for size validation above.
            let query = if values[1..].iter().all(|value| value == &values[0]) {
                Document::from_iter([(
                    foreign.clone(),
                    Bson::Document(doc! {"$eq":values[0].clone()}),
                )])
            } else if values
                .iter()
                .any(|value| matches!(value, Bson::RegularExpression(_)))
            {
                let alternatives: Vec<_> = values
                    .into_iter()
                    .map(|value| {
                        Bson::Document(Document::from_iter([(
                            foreign.clone(),
                            Bson::Document(doc! {"$eq":value}),
                        )]))
                    })
                    .collect();
                doc! {"$or":alternatives}
            } else {
                Document::from_iter([(foreign.clone(), Bson::Document(doc! {"$in":values}))])
            };
            if let Some(plan) = &mut self.foreign_plan {
                let query = crate::query::Query::parse(&query)?;
                let matches = plan.execute(tx, database, &self.collection, &query, probes)?;
                return Ok(Foreign::rows(Value::array(matches)));
            }
            // The join predicate sees the projected view, before the user
            // supplied lookup pipeline executes.
            stages.insert(self.view_stages, Bson::Document(doc! {"$match":query}));
        }
        let replaying = self.prefix_cache
            && self
                .input_cache
                .as_ref()
                .is_some_and(super::super::source::LookupInputCache::ready);
        let documents = if let Some(source) = self.documents.as_ref().filter(|_| !replaying) {
            let value =
                Expression::parse(source, &context)?.evaluate(&Value::object(Vec::new()), None)?;
            match value.as_ref().map(Value::data) {
                Some(Data::Array(_)) => value,
                _ => {
                    return Err(Error::new(
                        5858203,
                        "Location5858203",
                        "an array is expected",
                    ))
                }
            }
        } else {
            None
        };
        let binding_names: Vec<_> = self.bindings.iter().map(|(name, _)| name.clone()).collect();
        let hint = if streaming && self.documents.is_none() {
            match &self.foreign {
                Some(foreign) => {
                    plan::Plan::prepare(tx, database, &self.collection, foreign, false)?
                        .selected_hint()
                }
                None => Hint::None,
            }
        } else {
            Hint::None
        };
        let mut pipeline = if self.documents.is_some() {
            if self.prefix_cache {
                Pipeline::parse_documents_cached(
                    &stages,
                    &context,
                    self.allow_disk,
                    Some((
                        self.correlated.clone(),
                        self.input_cache.take().unwrap_or_default(),
                    )),
                    &binding_names,
                    self.absorbed_match.clone(),
                )?
            } else {
                Pipeline::parse_documents(
                    &stages,
                    &context,
                    self.allow_disk,
                    self.absorbed_match.clone(),
                )?
            }
        } else if self.prefix_cache {
            Pipeline::parse_lookup(
                &stages,
                &context,
                self.allow_disk,
                self.correlated.clone(),
                self.input_cache.take().unwrap_or_default(),
                &binding_names,
                self.absorbed_match.clone(),
            )?
        } else {
            Pipeline::parse_mode(
                &stages,
                &context,
                self.allow_disk,
                &hint,
                true,
                self.absorbed_match.clone(),
            )?
        };
        // Whole-result caching is external to Pipeline; its reference stage
        // still contributes to the expanded length after cache placement.
        if self.cacheable
            || pipeline
                .lookup_input_cache
                .as_ref()
                .is_some_and(|cache| !cache.abandoned())
        {
            super::super::validate_expanded_length(
                &pipeline.stages,
                1 + if self.documents.is_some() { 3 } else { 0 },
            )?;
        }
        pipeline.set_api_strict(context.api_strict());
        let generation = if self.documents.is_some() {
            None
        } else {
            tx.collection_read_identity(database, &self.collection)?
                .map(|identity| identity.0)
        };
        let scan_trial = if self.documents.is_none() {
            pipeline.resolve_hint(tx, database, &self.collection, &hint, generation.is_some())?;
            if generation.is_some() && !replaying {
                if let Some(stats) = &mut self.explain {
                    let clustered = tx.record_layout(database, &self.collection)?.1;
                    pipeline.prepare_lookup_scan(clustered)?;
                    stats.opened(&mut pipeline, clustered);
                }
                if let Some(keys) = pipeline.count_lookup_keys(tx, (database, &self.collection))? {
                    if let Some(stats) = &mut self.explain {
                        stats.keys += keys as i64;
                    }
                }
            }
            pipeline.prepare_lookup_trial(tx, database, &self.collection, generation)?
        } else {
            false
        };

        if streaming {
            pipeline = pipeline.buffered_query()?;
        }
        Ok(Foreign::Pipeline(Box::new(Execution {
            pipeline,
            database: database.to_owned(),
            collection: self.collection.clone(),
            generation,
            external: self.documents.is_some(),
            documents,
            document_index: 0,
            done: false,
            cache: Vec::new(),
            cache_bytes: 0,
            // Trial rows retain values already read. Later scan reads use
            // the resumed command's view, including writes after the trial.
            read_snapshot: if streaming && self.documents.is_none() && !scan_trial {
                Some(tx.capture_read_snapshot()?)
            } else {
                None
            },
            selected_index: match &hint {
                Hint::Index(value) => value.as_str().map(str::to_owned),
                _ => None,
            },
        })))
    }
}
