//! Equality joins and correlated foreign pipelines share the ordinary matcher.
use super::Pipeline;
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::{Data, Value},
    hint::Hint,
    storage::DocumentTransaction,
};
use bson::{doc, Bson, Document, FieldName};

#[path = "aggregate_lookup_plan.rs"]
mod plan;

pub(super) struct Lookup {
    database: Option<String>,
    collection: String,
    local: Option<Vec<FieldName>>,
    foreign: Option<FieldName>,
    output: Vec<FieldName>,
    pipeline: Vec<Bson>,
    documents: Option<Bson>,
    bindings: Vec<(FieldName, Expression)>,
    context: Context,
    allow_disk: bool,
    cacheable: bool,
    prefix_cache: bool,
    cached: Option<Value>,
    correlated: Vec<bool>,
    input_cache: Option<super::source::LookupInputCache>,
    basic: bool,
    classic_keys: bool,
    foreign_plan: Option<plan::Plan>,
}

fn parse_error(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}

fn element(name: &FieldName, value: &Bson) -> Result<Vec<u8>> {
    let mut output = name.as_bytes().to_vec();
    output.extend_from_slice(b": ");
    crate::bson_diagnostic::value(&mut output, value)?;
    Ok(output)
}

fn field_path(path: &[u8]) -> Result<Vec<FieldName>> {
    crate::expression::field_path(path).map_err(|error| {
        if error.code != 16411 {
            return error;
        }
        let part = path
            .split(|byte| *byte == b'.')
            .find(|part| part.contains(&0))
            .unwrap();
        Error::from_bytes(
            16411,
            "Location16411",
            [
                b"FieldPath field names may not contain '".as_slice(),
                part,
                b"'.",
            ]
            .concat(),
        )
        .with_context("Consider using $getField or $setField for a field path with '.' or '$'.")
    })
}

impl Lookup {
    pub fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let spec = operand.as_document().ok_or_else(|| {
            parse_error(format!(
                "the $lookup stage specification must be an object, but found {}",
                bson_type_name(operand)
            ))
        })?;
        if !spec.contains_key("from") && !spec.contains_key("pipeline") {
            return Err(parse_error("must specify 'pipeline' when 'from' is empty"));
        }
        let mut collection = None;
        let mut database = None;
        let mut local = None;
        let mut foreign = None;
        let mut output = None;
        let mut pipeline = None;
        let mut variables = None;
        for (name, value) in spec {
            match name.as_str() {
                Some("from") => {
                    if let Some(from) = value.as_document() {
                        for (key, _) in from {
                            if key != "db" && key != "coll" {
                                return Err(Error::new(
                                    40415,
                                    "IDLUnknownField",
                                    format!("BSON field 'from.{key}' is an unknown field."),
                                ));
                            }
                        }
                        let db = from.get_str("db").unwrap_or("");
                        let coll = from.get_str("coll").unwrap_or("");
                        if db != "local" || coll != "oplog.rs" {
                            return Err(parse_error(format!(
                                "$lookup with syntax {{from: {{db:<>, coll:<>}},..}} is not supported for db: {db} and coll: {coll}"
                            )));
                        }
                        database = Some(db.to_owned());
                        collection = Some(coll.to_owned());
                    } else {
                        let from = value.as_str().ok_or_else(|| {
                            parse_error(format!(
                                "$lookup 'from' field must be a string, but found {}",
                                bson_type_name(value)
                            ))
                        })?;
                        if from.contains('\0') {
                            return Err(Error::new(
                                73,
                                "InvalidNamespace",
                                "namespaces cannot have embedded null characters",
                            ));
                        }
                        if from.is_empty() {
                            return Err(Error::new(
                                73,
                                "InvalidNamespace",
                                format!("invalid $lookup namespace: {}", context.database()),
                            ));
                        }
                        collection = Some(from.to_owned());
                    }
                }
                Some("pipeline") => {
                    let values = value.as_array().ok_or_else(|| {
                        Error::new(14, "TypeMismatch", "A pipeline must be an array of objects")
                    })?;
                    if values.iter().any(|value| value.as_document().is_none()) {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            "Each element of the 'pipeline' array must be an object",
                        ));
                    }
                    pipeline = Some(values.clone());
                }
                Some("let") => {
                    let Some(object) = value.as_document() else {
                        let mut message = b"$lookup argument '".to_vec();
                        message.extend(element(name, value)?);
                        message.extend_from_slice(b"' must be an object, is type ");
                        message.extend_from_slice(bson_type_name(value).as_bytes());
                        return Err(Error::from_bytes(9, "FailedToParse", message));
                    };
                    variables = Some(object);
                }
                _ => {
                    let Some(text) = value.as_string_bytes() else {
                        let mut message = b"$lookup argument '".to_vec();
                        message.extend_from_slice(name.as_bytes());
                        message.extend_from_slice(b"' must be a string, found ");
                        message.extend(element(name, value)?);
                        message.extend_from_slice(b": ");
                        message.extend_from_slice(bson_type_name(value).as_bytes());
                        return Err(Error::from_bytes(9, "FailedToParse", message));
                    };
                    match name.as_str() {
                        Some("as") => output = Some(text),
                        Some("localField") => local = Some(text),
                        Some("foreignField") => foreign = Some(text),
                        _ => {
                            return Err(Error::from_bytes(
                                9,
                                "FailedToParse",
                                [b"unknown argument to $lookup: ".as_slice(), name.as_bytes()]
                                    .concat(),
                            ))
                        }
                    }
                }
            }
        }
        if collection.is_none() && pipeline.is_none() {
            return Err(parse_error("must specify 'pipeline' when 'from' is empty"));
        }
        let output = output
            .filter(|path| !path.is_empty())
            .ok_or_else(|| parse_error("must specify 'as' field for a $lookup"))?;
        let local = local.filter(|path| !path.is_empty());
        let foreign = foreign.filter(|path| !path.is_empty());
        if pipeline.is_none() && (local.is_none() || foreign.is_none()) {
            return Err(parse_error("$lookup requires either 'pipeline' or both 'localField' and 'foreignField' to be specified"));
        }
        if pipeline.is_none() && variables.is_some() {
            return Err(parse_error(
                "$lookup with a 'let' argument must also specify 'pipeline'",
            ));
        }
        if local.is_some() != foreign.is_some() {
            return Err(parse_error("$lookup requires both or neither of 'localField' and 'foreignField' to be specified"));
        }
        let output = field_path(output)?;
        let local = local.map(field_path).transpose()?;
        if let Some(foreign) = foreign {
            field_path(foreign)?;
        }
        let mut validation = context.clone();
        let mut bindings = Vec::new();
        let mut binding_ids = Vec::new();
        if let Some(variables) = variables {
            for (name, value) in variables {
                binding_ids.push(validation.define_local(name)?);
                // Sibling bindings see the outer scope, not each other.
                bindings.push((name.clone(), Expression::parse(value, context)?));
            }
        }
        let reads = validation.track_locals(binding_ids);
        let numeric = |part: &[u8]| {
            !part.is_empty()
                && (part.len() == 1 || part[0] != b'0')
                && part.iter().all(u8::is_ascii_digit)
        };
        let basic = pipeline.is_none()
            && local
                .as_ref()
                .is_some_and(|path| !path.iter().any(|part| numeric(part.as_bytes())))
            && foreign.is_some_and(|path| !path.split(|byte| *byte == b'.').any(numeric));
        let mut pipeline = pipeline.unwrap_or_default();
        if pipeline
            .iter()
            .any(|stage| stage.as_document().unwrap().len() != 1)
        {
            return Err(Error::new(
                40323,
                "Location40323",
                "A pipeline stage specification object must contain exactly one field.",
            ));
        }
        crate::pipeline_stage::validate_envelope(&pipeline)?;
        let documents = if collection.is_none() {
            if pipeline
                .first()
                .and_then(Bson::as_document)
                .is_some_and(|stage| stage.contains_key("$documents"))
            {
                let stage = pipeline.remove(0);
                let operand = stage
                    .as_document()
                    .unwrap()
                    .get("$documents")
                    .unwrap()
                    .clone();
                Expression::parse(&operand, &validation)?;
                Some(operand)
            } else {
                return Err(parse_error("$lookup stage without a 'from' field must have a pipeline with $documents as first stage"));
            }
        } else {
            None
        };
        for stage in &pipeline {
            let name = stage.as_document().unwrap().keys().next().unwrap();
            if name == "$out" || name == "$merge" {
                return Err(Error::new(
                    51047,
                    "Location51047",
                    format!("{name} is not allowed within a $lookup's sub-pipeline"),
                ));
            }
            if name == "$documents" {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "'$documents' can only be run with {aggregate: 1}",
                ));
            }
        }
        // Local variable references remain nonconstant during eager validation.
        // Actual values are bound separately for each input document.
        let documents_correlated = reads.take_observed();
        let mut correlated = Vec::new();
        Pipeline::parse_stages_observed(
            &pipeline,
            &validation,
            allow_disk,
            documents.is_none(),
            |_| correlated.push(reads.take_observed()),
        )?;
        let cacheable =
            local.is_none() && !documents_correlated && !correlated.iter().any(|value| *value);
        let prefix_cache = local.is_none() && !documents_correlated && !cacheable;
        Ok(Self {
            database,
            collection: collection.unwrap_or_default(),
            local,
            foreign: foreign.map(FieldName::from),
            output,
            pipeline,
            documents,
            bindings,
            context: context.without_local_tracking(),
            allow_disk,
            cacheable,
            prefix_cache,
            cached: None,
            correlated,
            input_cache: None,
            basic,
            classic_keys: true,
            foreign_plan: None,
        })
    }

    pub fn clear(&mut self) {
        self.cached = None;
        self.input_cache = None;
        if let Some(plan) = &mut self.foreign_plan {
            plan.clear();
        }
    }

    pub fn preserves_path(&self, path: &[FieldName]) -> bool {
        !path.starts_with(&self.output) && !self.output.starts_with(path)
    }

    pub fn output_path(&self) -> &[FieldName] {
        &self.output
    }

    // Key construction and query-prefix eligibility share this classification.
    // Foreign hash/index/nested-loop strategies are tracked separately.
    pub fn set_classic_keys(&mut self, classic: bool) {
        self.classic_keys = classic || !self.basic;
    }

    pub fn basic_query(&self) -> bool {
        !self.classic_keys
    }

    pub fn prepare(&mut self, tx: &mut DocumentTransaction<'_>, database: &str) -> Result<()> {
        if !self.classic_keys && self.foreign_plan.is_none() {
            let database = self.database.as_deref().unwrap_or(database);
            self.foreign_plan = Some(plan::Plan::prepare(
                tx,
                database,
                &self.collection,
                self.foreign.as_ref().unwrap(),
                self.allow_disk,
            )?);
        }
        Ok(())
    }

    pub fn validate(&self, tx: &mut DocumentTransaction<'_>, database: &str) -> Result<()> {
        if let Some(plan) = &self.foreign_plan {
            plan.validate(
                tx,
                self.database.as_deref().unwrap_or(database),
                &self.collection,
            )?;
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        input: Value,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
    ) -> Result<Value> {
        crate::session_cache::check_interrupt()?;
        // A basic join resolves a missing foreign source at cursor creation,
        // including an empty initial batch. Later creates cannot supply rows.
        if self.foreign_plan.as_ref().is_some_and(plan::Plan::missing) {
            return Ok(write(&input, &self.output, Value::array(Vec::new())));
        }
        let database = self.database.as_deref().unwrap_or(database);
        let mut context = self.context.clone();
        for (name, expression) in &self.bindings {
            context.bind_lookup(name, expression.evaluate(&input, None)?);
        }
        // Bindings still evaluate for every outer row, even if the foreign
        // pipeline never reads them and its result has already been cached.
        if let Some(cached) = &self.cached {
            return Ok(write(&input, &self.output, cached.clone()));
        }
        let mut stages = self.pipeline.clone();
        if let (Some(local), Some(foreign)) = (&self.local, &self.foreign) {
            let mut values = Vec::new();
            collect(&input, local, &mut values);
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
            let query = if values.len() == 1 {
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
                let matches = plan.execute(tx, database, &self.collection, &query)?;
                return Ok(write(&input, &self.output, Value::array(matches)));
            }
            stages.insert(0, Bson::Document(doc! {"$match":query}));
        }
        let replaying = self.prefix_cache
            && self
                .input_cache
                .as_ref()
                .is_some_and(super::source::LookupInputCache::ready);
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
        let mut document_index = 0;
        let binding_names: Vec<_> = self.bindings.iter().map(|(name, _)| name.clone()).collect();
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
                )?
            } else {
                Pipeline::parse_documents(&stages, &context, self.allow_disk)?
            }
        } else if self.prefix_cache {
            Pipeline::parse_lookup(
                &stages,
                &context,
                self.allow_disk,
                self.correlated.clone(),
                self.input_cache.take().unwrap_or_default(),
                &binding_names,
            )?
        } else {
            Pipeline::parse(&stages, &context, self.allow_disk, &Hint::None)?
        };
        pipeline.set_api_strict(context.api_strict());
        let generation = if self.documents.is_some() {
            None
        } else {
            tx.collection_read_identity(database, &self.collection)?
                .map(|identity| identity.0)
        };
        if self.documents.is_none() {
            pipeline.resolve_hint(
                tx,
                database,
                &self.collection,
                &Hint::None,
                generation.is_some(),
            )?;
        }
        let mut matches = Vec::new();
        let mut bytes = 0usize;
        let mut cache_bytes = 0usize;
        loop {
            crate::session_cache::check_interrupt()?;
            let (batch, more) = if self.documents.is_some() {
                pipeline.page_external_values(
                    || {
                        let Data::Array(values) = documents.as_ref().unwrap().data() else {
                            unreachable!()
                        };
                        let value = values.get(document_index).map(|value| {
                            Value::object(vec![("_tempDocumentsField".into(), value.clone())])
                        });
                        document_index += usize::from(value.is_some());
                        Ok(value)
                    },
                    Some((tx, database)),
                )?
            } else {
                pipeline.page_values(tx, database, &self.collection, generation)?
            };
            for value in batch {
                // The classic builder checks its previous total only after
                // pulling another document. EOF permits a final overshoot.
                let next_bytes = bytes.checked_add(value.cursor_bytes());
                if bytes > 100 * 1024 * 1024 || next_bytes.is_none() {
                    return Err(Error::new(4568, "Location4568", format!(
                        "Total size of documents in {} matching pipeline's $lookup stage exceeds 104857600 bytes", self.collection
                    )));
                }
                bytes = next_bytes.unwrap();
                if self.cacheable {
                    cache_bytes = cache_bytes.saturating_add(value.cursor_bytes());
                    if cache_bytes > 100 * 1024 * 1024 {
                        // Cache exhaustion abandons future caching; it does
                        // not change the current foreign pipeline's result.
                        self.cacheable = false;
                    }
                }
                matches.push(value);
            }
            if !more {
                break;
            }
        }
        let matches = Value::array(matches);
        self.input_cache = pipeline.lookup_input_cache.take();
        if self.cacheable {
            self.cached = Some(matches.clone());
        }
        Ok(write(&input, &self.output, matches))
    }
}

fn collect(value: &Value, path: &[FieldName], output: &mut Vec<Value>) {
    let Some((field, rest)) = path.split_first() else {
        match value.data() {
            Data::Array(values) => output.extend(values.iter().cloned()),
            _ => output.push(value.clone()),
        }
        return;
    };
    match value.data() {
        Data::Object { .. } => {
            if let Some(child) = value.get(field) {
                collect(child, rest, output);
            }
        }
        Data::Array(values) => {
            let index = field.as_str().and_then(|field| {
                field
                    .parse::<usize>()
                    .ok()
                    .filter(|index| index.to_string() == field)
            });
            if let Some(index) = index {
                if let Some(child) = values.get(index) {
                    collect(child, rest, output);
                }
            } else {
                for child in values.iter().filter(|child| child.fields().is_some()) {
                    collect(child, path, output);
                }
            }
        }
        _ => (),
    }
}

fn write(input: &Value, path: &[FieldName], replacement: Value) -> Value {
    let empty = Value::object(Vec::new());
    let input = if input.fields().is_some() {
        input
    } else {
        &empty
    };
    let value = if path.len() == 1 {
        replacement
    } else {
        write(
            input.get(&path[0]).unwrap_or(&empty),
            &path[1..],
            replacement,
        )
    };
    input.with_literal_field(&path[0], Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn lookup_envelopes_match_reference_diagnostics() {
        let context = Context::default().with_database("lookup_envelopes");
        let mut differences = Vec::new();
        for row in include_str!("../tests/fixtures/lookup_envelopes.tsv").lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let command: Document = bson::from_slice(&unhex(fields[1])).unwrap();
            let result = Pipeline::parse(
                command.get_array("pipeline").unwrap(),
                &context,
                true,
                &Hint::None,
            );
            let expected: i32 = fields[2].parse().unwrap();
            match result {
                Ok(_) if expected != 0 => {
                    differences.push(format!("{}: accepted, expected {expected}", fields[0]))
                }
                Ok(_) => (),
                Err(error) => {
                    if error.code != expected
                        || (expected != 0 && error.message != unhex(fields[3]))
                    {
                        differences.push(format!("{}: {:?}", fields[0], error));
                    }
                }
            }
        }
        assert!(differences.is_empty(), "{differences:#?}");
    }

    #[test]
    fn lookup_local_values_match_reference_query_model() {
        for row in include_str!("../tests/fixtures/lookup_local_values.tsv").lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let document: Document = bson::from_slice(&unhex(fields[1])).unwrap();
            let mut values = Vec::new();
            collect(
                &Value::from_document(document).unwrap(),
                &crate::expression::field_path(fields[0]).unwrap(),
                &mut values,
            );
            if values.is_empty() {
                values.push(Value::null());
            }
            let value = Value::array(values).materialize(usize::MAX).unwrap();
            let actual = bson::to_vec(&doc! {"values":value}).unwrap();
            assert_eq!(actual, unhex(fields[2]), "{}", fields[0]);
        }
    }
}
