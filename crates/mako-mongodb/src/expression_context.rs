//! Command-scoped constants and expression variable resolution.
use super::{expression_path, extract, Data, Dependencies, Expression, Value};
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
};

/// Values bound once for an expression execution context, including every
/// document processed by one update statement or aggregation command.
#[derive(Clone)]
pub(crate) struct Context {
    now: bson::DateTime,
    cluster_time: Option<bson::Timestamp>,
    variables: HashMap<bson::FieldName, Option<Value>>,
    locals: HashMap<bson::FieldName, usize>,
    next_local: Arc<AtomicUsize>,
    binding: bool,
    runtime_constants: bool,
    query: bool,
    validator: bool,
    foreign_pipeline: bool,
    subpipeline_depth: u8,
    api_strict: bool,
    proximity: bool,
    text_score: bool,
    fusion: Option<bool>,
    database: Option<String>,
    local_reads: Vec<Arc<LocalReads>>,
}

pub(crate) struct LocalReads {
    ids: HashSet<usize>,
    observed: AtomicBool,
}

impl LocalReads {
    pub(crate) fn take_observed(&self) -> bool {
        self.observed.swap(false, Ordering::Relaxed)
    }
}

impl Default for Context {
    fn default() -> Self {
        Self {
            now: bson::DateTime::now(),
            cluster_time: None,
            variables: HashMap::new(),
            locals: HashMap::new(),
            next_local: Arc::new(AtomicUsize::new(0)),
            binding: false,
            runtime_constants: true,
            query: false,
            validator: false,
            foreign_pipeline: false,
            subpipeline_depth: 0,
            api_strict: false,
            proximity: false,
            text_score: false,
            fusion: None,
            database: None,
            local_reads: Vec::new(),
        }
    }
}

impl Context {
    // Once a secondary has evaluated the source, only the command-level
    // bindings are needed to parse the terminal merge pipeline on its primary.
    #[cfg(target_os = "linux")]
    pub(crate) fn output_constants(&self) -> Result<Document> {
        let mut vars = Document::new();
        let mut missing = Vec::new();
        for (field, value) in &self.variables {
            if let Some(value) = value {
                vars.insert(field, value.materialize(crate::MAX_BSON_BYTES)?);
            } else {
                missing.push(Bson::from_string_bytes(field.as_bytes().to_vec()));
            }
        }
        Ok(
            bson::doc! {"now":self.now,"clusterTime":self.cluster_time,"strict":self.api_strict,
            "db":self.database(),"let":vars,"missing":missing},
        )
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn from_output_constants(fields: &Document) -> Result<Self> {
        let invalid = || Error::bad_value("invalid output constants");
        let mut context = Self {
            now: *fields.get_datetime("now").map_err(|_| invalid())?,
            cluster_time: fields.get_timestamp("clusterTime").ok(),
            api_strict: fields.get_bool("strict").map_err(|_| invalid())?,
            database: Some(fields.get_str("db").map_err(|_| invalid())?.to_owned()),
            ..Self::default()
        };
        for (key, value) in fields.get_document("let").map_err(|_| invalid())? {
            context.bind_lookup(key, Some(Value::from_bson(value.clone())?));
        }
        for field in fields.get_array("missing").map_err(|_| invalid())? {
            let name = bson::FieldName::from(field.as_string_bytes().ok_or_else(invalid)?.to_vec());
            context.bind_lookup(&name, None);
        }
        Ok(context)
    }

    pub(crate) fn for_validator(&self) -> Self {
        let mut context = self.for_query();
        context.validator = true;
        context
    }

    pub(crate) fn is_validator(&self) -> bool {
        self.validator
    }

    pub(crate) fn allows_where(&self) -> bool {
        self.query && !self.validator
    }

    pub(crate) fn subpipeline(&self) -> Result<Self> {
        if self.subpipeline_depth >= 20 {
            return Err(Error::new(
                232,
                "MaxSubPipelineDepthExceeded",
                "Maximum number of nested sub-pipelines exceeded. Limit is 20",
            ));
        }
        let mut context = self.clone();
        context.subpipeline_depth += 1;
        Ok(context)
    }

    pub(crate) fn for_lookup_pipeline(&self) -> Self {
        let mut context = self.clone();
        context.foreign_pipeline = true;
        context
    }

    pub(crate) fn is_lookup_pipeline(&self) -> bool {
        self.foreign_pipeline
    }

    /// Record parsed references before optimization can remove a dead branch.
    /// Slot identities distinguish outer bindings from lexical shadowing.
    pub(crate) fn track_locals(&mut self, ids: Vec<usize>) -> Arc<LocalReads> {
        let reads = Arc::new(LocalReads {
            ids: ids.into_iter().collect(),
            observed: AtomicBool::new(false),
        });
        self.local_reads.push(reads.clone());
        reads
    }

    pub(crate) fn without_local_tracking(&self) -> Self {
        let mut context = self.clone();
        context.local_reads.clear();
        context
    }

    pub(crate) fn with_database(mut self, database: &str) -> Self {
        self.database = Some(database.into());
        self
    }

    pub(crate) fn database(&self) -> &str {
        self.database.as_deref().unwrap_or("")
    }

    pub(crate) fn bind_lookup(&mut self, name: &bson::FieldName, value: Option<Value>) {
        self.locals.remove(name);
        self.variables.insert(name.clone(), value);
    }

    pub fn with_api_strict(mut self, strict: bool) -> Self {
        self.api_strict = strict;
        self
    }

    pub(crate) fn api_strict(&self) -> bool {
        self.api_strict
    }

    pub(crate) fn with_text_score(mut self, available: bool) -> Self {
        self.text_score = available;
        self
    }

    pub(crate) fn text_score(&self) -> bool {
        self.text_score
    }

    pub(crate) fn with_fusion(mut self, details: bool) -> Self {
        self.fusion = Some(details);
        self
    }

    pub(crate) fn fusion(&self) -> Option<bool> {
        self.fusion
    }

    pub(crate) fn with_proximity(mut self, available: bool) -> Self {
        self.proximity = available;
        self
    }

    pub(crate) fn proximity(&self) -> bool {
        self.proximity
    }

    /// Ordinary query execution leaves search metadata unbound. Pipelines
    /// reject its use when no search stage provides it.
    pub fn for_query(&self) -> Self {
        let mut context = self.clone();
        context.query = true;
        context
    }

    /// Collection count leaves runtime constants uninitialized. Keep the
    /// references unresolved so an empty scan or a dead branch can avoid them.
    /// View count uses the aggregation context instead.
    pub(crate) fn for_count_query(&self) -> Self {
        let mut context = self.for_query();
        context.runtime_constants = false;
        context
    }

    pub fn with_cluster_time(cluster_time: Option<bson::Timestamp>) -> Self {
        Self {
            cluster_time,
            ..Self::default()
        }
    }

    pub fn bind_let(mut self, variables: &Document) -> Result<Self> {
        self.binding = true;
        let root = Value::object(Vec::new());
        for (name, value) in variables {
            if matches!(
                name.as_str(),
                Some("NOW") | Some("CLUSTER_TIME") | Some("USER_ROLES") | Some("JS_SCOPE")
            ) {
                return Err(Error::new(
                    4738901,
                    "Location4738901",
                    format!("Attempt to set internal constant: {name}"),
                ));
            }
            validate_name(name).map_err(|error| error.with_context("Invalid 'let' parameter"))?;
            let mut expression = Expression::parse(value, &self)?;
            // Even an unreachable document reference is illegal. Inspect the
            // parsed tree before folding or evaluating any branches.
            let mut dependencies = Dependencies::default();
            expression.dependencies(&mut dependencies);
            if dependencies.whole || !dependencies.paths.is_empty() {
                return Err(Error::new(
                    4890500,
                    "Location4890500",
                    "Command let Expression tried to access a field, but this is not allowed becauseCommand let Expressions run before the query examines any documents.",
                ));
            }
            let value = expression.evaluate(&root, None)?;
            self.variables.insert(name.clone(), value);
        }
        self.binding = false;
        Ok(self)
    }

    pub(crate) fn bind_constants(mut self, constants: &Document) -> Result<Self> {
        for (name, value) in constants {
            let mut characters = name.bytes();
            let Some(first) = characters.next() else {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "empty variable names are not allowed",
                ));
            };
            if first.is_ascii() && !first.is_ascii_alphabetic() {
                return Err(name_error(
                    name.as_bytes(),
                    b"' starts with an invalid character for a user variable name",
                ));
            }
            if let Some(character) =
                characters.find(|ch| ch.is_ascii() && !ch.is_ascii_alphanumeric() && *ch != b'_')
            {
                return Err(name_error(
                    name.as_bytes(),
                    &[
                        b"' contains an invalid character for a variable name: '".as_slice(),
                        &[character],
                        b"'",
                    ]
                    .concat(),
                ));
            }
            if matches!(
                name.as_str(),
                Some("ROOT")
                    | Some("REMOVE")
                    | Some("NOW")
                    | Some("CLUSTER_TIME")
                    | Some("USER_ROLES")
                    | Some("JS_SCOPE")
                    | Some("SEARCH_META")
                    | Some("DESCEND")
                    | Some("PRUNE")
                    | Some("KEEP")
            ) {
                return Err(Error::new(
                    17275,
                    "Location17275",
                    "Can't redefine a non-user-writable variable",
                ));
            }
            self.variables
                .insert(name.clone(), Some(Value::from_bson(value.clone())?));
        }
        Ok(self)
    }

    pub(crate) fn define_local(&mut self, name: impl AsRef<[u8]>) -> Result<usize> {
        let name = name.as_ref();
        validate_name(name)?;
        let id = self.next_local.fetch_add(1, Ordering::Relaxed);
        self.locals.insert(name.into(), id);
        Ok(id)
    }

    pub(super) fn parse_reference(&self, value: impl AsRef<[u8]>) -> Result<Expression> {
        let value = value.as_ref();
        let (name, path) = if let Some(variable) = value.strip_prefix(b"$$") {
            let (name, path) = variable
                .iter()
                .position(|byte| *byte == b'.')
                .map(|index| (&variable[..index], &variable[index + 1..]))
                .unwrap_or((variable, b""));
            if name.is_empty()
                || !name.iter().copied().enumerate().all(|(index, ch)| {
                    !ch.is_ascii()
                        || ch.is_ascii_alphabetic()
                        || (index > 0 && (ch.is_ascii_digit() || ch == b'_'))
                })
            {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "invalid expression variable name",
                ));
            }
            if variable.ends_with(b".") {
                return Err(Error::new(
                    40353,
                    "Location40353",
                    "FieldPath must not end with a '.'.",
                ));
            }
            (name, path)
        } else {
            let path = &value[1..];
            if path.is_empty() {
                return Err(Error::new(
                    16872,
                    "Location16872",
                    "'$' by itself is not a valid FieldPath",
                ));
            }
            (b"CURRENT".as_slice(), path)
        };
        let parts = if path.is_empty() {
            Vec::new()
        } else {
            expression_path(path)?
        };
        let reference = super::Reference {
            name: name.into(),
            parts,
        };
        if let Some(id) = self.locals.get(name) {
            for reads in &self.local_reads {
                if reads.ids.contains(id) {
                    reads.observed.store(true, Ordering::Relaxed);
                }
            }
            return Ok(Expression::Variable(*id, reference));
        }
        if let Some(value) = self.variables.get(name) {
            return Ok(bound(value.as_ref(), reference));
        }
        match name {
            b"ROOT" | b"CURRENT" => Ok(Expression::Field(reference)),
            b"REMOVE" => Ok(bound(None, reference)),
            b"NOW" | b"CLUSTER_TIME" | b"USER_ROLES" if self.binding || !self.runtime_constants => {
                Ok(Expression::UnavailableBuiltin(reference))
            }
            b"JS_SCOPE" => Ok(Expression::UnavailableBuiltin(reference)),
            b"SEARCH_META" if self.binding => Ok(Expression::Remove),
            b"SEARCH_META" if self.query => Ok(Expression::MissingSearchMetadata(reference)),
            b"NOW" => Ok(bound(
                Some(&Value::from_bson(Bson::DateTime(self.now))?),
                reference,
            )),
            b"USER_ROLES" => Ok(bound(Some(&Value::array(Vec::new())), reference)),
            b"CLUSTER_TIME" => match self.cluster_time {
                Some(time) => Ok(bound(
                    Some(&Value::from_bson(Bson::Timestamp(time))?),
                    reference,
                )),
                None => Ok(Expression::UnavailableBuiltin(reference)),
            },
            b"SEARCH_META" => Err(Error::new(
                6347902,
                "Location6347902",
                "Can't access $$SEARCH_META without a $search stage earlier in the pipeline",
            )),
            _ => Err(Error::from_bytes(
                17276,
                "Location17276",
                [b"Use of undefined variable: ".as_slice(), name].concat(),
            )),
        }
    }
}

fn bound(value: Option<&Value>, reference: super::Reference) -> Expression {
    Expression::BoundVariable(variable_path(value, &reference), reference)
}

pub(super) fn local_variable_path(
    value: Option<&Value>,
    path: &[bson::FieldName],
) -> Option<Value> {
    if !path.is_empty() {
        match value.map(Value::data) {
            Some(Data::Object { .. }) => value.unwrap().enable_cursor_cache(),
            Some(Data::Array(values)) => {
                for value in values {
                    if value.fields().is_some() {
                        value.enable_cursor_cache();
                    }
                }
            }
            _ => (),
        }
    }
    variable_path(value, path)
}

pub(super) fn variable_path(value: Option<&Value>, path: &[bson::FieldName]) -> Option<Value> {
    value.and_then(|value| {
        if path.is_empty() {
            Some(value.clone())
        } else if let Data::Array(values) = value.data() {
            Some(Value::array(
                values
                    .iter()
                    .filter_map(|value| extract(value, path))
                    .collect(),
            ))
        } else {
            extract(value, path)
        }
    })
}

fn validate_name(name: impl AsRef<[u8]>) -> Result<()> {
    let name = name.as_ref();
    if name == b"CURRENT" {
        return Ok(());
    }
    let mut characters = name.iter().copied();
    let Some(first) = characters.next() else {
        return Err(Error::new(
            9,
            "FailedToParse",
            "empty variable names are not allowed",
        ));
    };
    if first.is_ascii() && !first.is_ascii_lowercase() {
        return Err(name_error(
            name,
            b"' starts with an invalid character for a user variable name",
        ));
    }
    if let Some(character) =
        characters.find(|ch| ch.is_ascii() && !ch.is_ascii_alphanumeric() && *ch != b'_')
    {
        return Err(name_error(
            name,
            &[
                b"' contains an invalid character for a variable name: '".as_slice(),
                &[character],
                b"'",
            ]
            .concat(),
        ));
    }
    Ok(())
}

fn name_error(name: &[u8], suffix: &[u8]) -> Error {
    Error::from_bytes(9, "FailedToParse", [b"'".as_slice(), name, suffix].concat())
}
