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

#[path = "aggregate_lookup_explain.rs"]
mod explain;
#[path = "aggregate_lookup_foreign.rs"]
mod foreign;
#[path = "aggregate_lookup_plan.rs"]
mod plan;
#[path = "aggregate_lookup_stream.rs"]
mod stream;

pub(super) struct Lookup {
    database: Option<String>,
    collection: String,
    view_name: Option<String>,
    ordering: Option<crate::collation::Collation>,
    view_stages: usize,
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
    facet_allowed: bool,
    foreign_plan: Option<plan::Plan>,
    unwind: Option<Box<super::unwind::Unwind>>,
    pending: Option<stream::Pending>,
    absorbed_match: Option<crate::query::Query>,
    explain: Option<Box<explain::Metrics>>,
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

pub(super) fn field_path(path: &[u8]) -> Result<Vec<FieldName>> {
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
        let child = context.subpipeline()?;
        let mut validation = child.clone();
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
        let mut documents_random = false;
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
                documents_random = Expression::parse(&operand, &validation)?.uses_random();
                Some(operand)
            } else {
                return Err(parse_error("$lookup stage without explicit collection must have a pipeline with $documents as first stage"));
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
        let documents_correlated = reads.take_observed() || documents_random;
        let mut correlated = Vec::new();
        let mut parsed = Pipeline::parse_stages_observed(
            &pipeline,
            &validation,
            allow_disk,
            documents.is_none(),
            false,
            |_| correlated.push(reads.take_observed()),
        )?;
        // Cache placement inspects the parsed stage, before dead branches fold.
        // Facets and nested lookup pipelines do not export their random flag;
        // a nested lookup's own let expressions still belong to this scope.
        for (stage, correlated) in parsed.iter_mut().zip(&mut correlated) {
            let mut dependencies = crate::expression::Dependencies::default();
            match stage {
                super::Stage::Transform(transform) => {
                    transform.dependencies(&mut dependencies);
                }
                super::Stage::Match(query) => query.dependencies(&mut dependencies),
                super::Stage::Redact(redact) => dependencies.random |= redact.uses_random(),
                super::Stage::GraphLookup(graph) => dependencies.random |= graph.uses_random(),
                super::Stage::Sample(_) => dependencies.random = true,
                super::Stage::Group(group) => group.dependencies(&mut dependencies),
                super::Stage::BucketAuto(bucket) => bucket.dependencies(&mut dependencies),
                super::Stage::Window(window) => window.dependencies(&mut dependencies),
                super::Stage::Lookup(lookup) => {
                    for (_, expression) in &mut lookup.bindings {
                        dependencies.random |= expression.uses_random();
                    }
                }
                _ => (),
            }
            *correlated |= dependencies.random;
        }
        let facet_allowed =
            documents.is_none() && parsed.iter().all(super::Stage::allowed_inside_facet);
        let cacheable =
            local.is_none() && !documents_correlated && !correlated.iter().any(|value| *value);
        let prefix_cache = local.is_none() && !documents_correlated && !cacheable;
        Ok(Self {
            database,
            collection: collection.unwrap_or_default(),
            view_name: None,
            ordering: None,
            view_stages: 0,
            local,
            foreign: foreign.map(FieldName::from),
            output,
            pipeline,
            documents,
            bindings,
            context: child.without_local_tracking(),
            allow_disk,
            cacheable,
            prefix_cache,
            cached: None,
            correlated,
            input_cache: None,
            basic,
            classic_keys: true,
            facet_allowed,
            foreign_plan: None,
            unwind: None,
            pending: None,
            absorbed_match: None,
            explain: None,
        })
    }

    pub fn allowed_inside_facet(&self) -> bool {
        self.facet_allowed
    }

    pub fn clear(&mut self) {
        self.pending = None;
        if let Some(unwind) = &mut self.unwind {
            unwind.clear();
        }
        self.cached = None;
        self.input_cache = None;
        if let Some(plan) = &mut self.foreign_plan {
            plan.clear();
        }
    }

    pub fn preserves_path(&self, path: &[FieldName]) -> bool {
        !path.starts_with(&self.output)
            && !self.output.starts_with(path)
            && self
                .unwind
                .as_ref()
                .is_none_or(|unwind| unwind.input_path(path).is_some())
    }

    pub fn output_path(&self) -> &[FieldName] {
        &self.output
    }

    // Key construction and query-prefix eligibility share this classification.
    // Foreign hash/index/nested-loop strategies are tracked separately.
    pub fn set_classic_keys(&mut self, classic: bool) {
        self.classic_keys = classic || !self.basic || self.unwind.is_some();
    }

    pub fn basic_query(&self) -> bool {
        !self.classic_keys
    }

    pub fn prepare(&mut self, tx: &mut DocumentTransaction<'_>, database: &str) -> Result<()> {
        if self.ordering.is_none() && self.documents.is_none() {
            let database = self.database.as_deref().unwrap_or(database);
            let (source, mut stages) = tx.resolve_view(database, &self.collection)?;
            let ordering = tx.source_ordering(database, &source)?;
            let _physical = ordering.enter();
            if source != self.collection || !stages.is_empty() {
                self.view_stages = stages.len();
                stages.extend_from_slice(&self.pipeline);
                let mut validation = self.context.clone();
                let mut binding_ids = Vec::new();
                for (name, _) in &self.bindings {
                    binding_ids.push(validation.define_local(name)?);
                }
                let reads = validation.track_locals(binding_ids);
                let mut correlated = Vec::new();
                let mut parsed = Pipeline::parse_stages_observed(
                    &stages,
                    &validation,
                    self.allow_disk,
                    true,
                    false,
                    |_| correlated.push(reads.take_observed()),
                )?;
                for (stage, correlated) in parsed.iter_mut().zip(&mut correlated) {
                    let mut dependencies = crate::expression::Dependencies::default();
                    match stage {
                        super::Stage::Transform(transform) => {
                            transform.dependencies(&mut dependencies);
                        }
                        super::Stage::Match(query) => query.dependencies(&mut dependencies),
                        super::Stage::Redact(redact) => dependencies.random |= redact.uses_random(),
                        super::Stage::GraphLookup(graph) => {
                            dependencies.random |= graph.uses_random()
                        }
                        super::Stage::Sample(_) => dependencies.random = true,
                        super::Stage::Group(group) => group.dependencies(&mut dependencies),
                        super::Stage::BucketAuto(bucket) => bucket.dependencies(&mut dependencies),
                        super::Stage::Window(window) => window.dependencies(&mut dependencies),
                        super::Stage::Lookup(lookup) => {
                            for (_, expression) in &mut lookup.bindings {
                                dependencies.random |= expression.uses_random();
                            }
                        }
                        _ => (),
                    }
                    *correlated |= dependencies.random;
                }
                self.view_name = Some(std::mem::replace(&mut self.collection, source));
                self.pipeline = stages;
                self.correlated = correlated;
                self.cacheable =
                    self.local.is_none() && !self.correlated.iter().any(|value| *value);
                self.prefix_cache = self.local.is_none() && !self.cacheable;
                self.basic = false;
                self.classic_keys = true;
            }
            self.ordering = Some(ordering);
        }
        if !self.classic_keys && self.foreign_plan.is_none() {
            let _physical = self.ordering.as_ref().map(|value| value.enter());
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
    ) -> Result<Option<Value>> {
        if self.unwind.is_some() {
            return self.start_unwind(input, tx, database);
        }
        let mut foreign = match self.begin_foreign(&input, tx, database, false)? {
            foreign::Foreign::Rows { rows, .. } => {
                return Ok(Some(write(&input, &self.output, rows)))
            }
            execution => execution,
        };
        let mut matches = Vec::new();
        let mut bytes = 0usize;
        while let Some(value) = foreign.next(self, tx)? {
            // The classic builder checks its previous total only after
            // pulling another document. EOF permits a final overshoot.
            let next_bytes = bytes.checked_add(value.cursor_bytes());
            if bytes > 100 * 1024 * 1024 || next_bytes.is_none() {
                return Err(Error::new(4568, "Location4568", format!(
                    "Total size of documents in {} matching pipeline's $lookup stage exceeds 104857600 bytes", self.collection
                )));
            }
            bytes = next_bytes.unwrap();
            matches.push(value);
        }
        Ok(Some(write(&input, &self.output, Value::array(matches))))
    }
}

pub(super) fn collect(value: &Value, path: &[FieldName], output: &mut Vec<Value>) {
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

pub(super) fn write(input: &Value, path: &[FieldName], replacement: Value) -> Value {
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
