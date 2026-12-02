//! Command-scoped constants and expression variable resolution.
use super::{expression_path, extract, Data, Dependencies, Expression, Value};
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::collections::HashMap;

/// Values bound once for an expression execution context, including every
/// document processed by one update statement or aggregation command.
#[derive(Clone)]
pub(crate) struct Context {
    now: bson::DateTime,
    cluster_time: Option<bson::Timestamp>,
    variables: HashMap<String, Option<Value>>,
    binding: bool,
    query: bool,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            now: bson::DateTime::now(),
            cluster_time: None,
            variables: HashMap::new(),
            binding: false,
            query: false,
        }
    }
}

impl Context {
    /// Ordinary query execution leaves search metadata unbound. Pipelines
    /// reject its use when no search stage provides it.
    pub fn for_query(&self) -> Self {
        let mut context = self.clone();
        context.query = true;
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
                "NOW" | "CLUSTER_TIME" | "USER_ROLES" | "JS_SCOPE"
            ) {
                return Err(Error::new(
                    4738901,
                    "Location4738901",
                    format!("Attempt to set internal constant: {name}"),
                ));
            }
            if name != "CURRENT"
                && (name.is_empty()
                    || !name.chars().enumerate().all(|(index, ch)| {
                        !ch.is_ascii()
                            || ch.is_ascii_lowercase()
                            || (index > 0 && (ch.is_ascii_alphanumeric() || ch == '_'))
                    }))
            {
                return Err(Error::new(9, "FailedToParse", "invalid user variable name"));
            }
            let mut expression = Expression::parse(value, &self)?;
            // Even an unreachable document reference is illegal. Inspect the
            // parsed tree before folding or evaluating any branches.
            let mut dependencies = Dependencies::default();
            expression.dependencies(&mut dependencies);
            if dependencies.whole || !dependencies.paths.is_empty() {
                return Err(Error::new(
                    4890500,
                    "Location4890500",
                    "command let expressions cannot access document fields",
                ));
            }
            let value = expression.evaluate(&root, None)?;
            self.variables.insert(name.clone(), value);
        }
        self.binding = false;
        Ok(self)
    }

    pub(super) fn parse_reference(&self, value: &str) -> Result<Expression> {
        let (name, path) = if let Some(variable) = value.strip_prefix("$$") {
            let (name, path) = variable.split_once('.').unwrap_or((variable, ""));
            if name.is_empty()
                || !name.chars().enumerate().all(|(index, ch)| {
                    !ch.is_ascii()
                        || ch.is_ascii_alphabetic()
                        || (index > 0 && (ch.is_ascii_digit() || ch == '_'))
                })
            {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "invalid expression variable name",
                ));
            }
            if variable.ends_with('.') {
                return Err(Error::new(40353, "Location40353", "field path ends in '.'"));
            }
            (name, path)
        } else {
            let path = &value[1..];
            if path.is_empty() {
                return Err(Error::new(
                    16872,
                    "Location16872",
                    "'$' is not a field path",
                ));
            }
            ("CURRENT", path)
        };
        let parts = if path.is_empty() {
            Vec::new()
        } else {
            expression_path(path)?
        };
        if let Some(value) = self.variables.get(name) {
            return Ok(bound(value.as_ref(), &parts));
        }
        match name {
            "ROOT" | "CURRENT" => Ok(Expression::Field(parts)),
            "REMOVE" => Ok(Expression::Remove),
            "NOW" if self.binding => Ok(Expression::UnavailableBuiltin("NOW")),
            "CLUSTER_TIME" if self.binding => Ok(Expression::UnavailableBuiltin("CLUSTER_TIME")),
            "USER_ROLES" if self.binding => Ok(Expression::UnavailableBuiltin("USER_ROLES")),
            "JS_SCOPE" if self.binding => Ok(Expression::UnavailableBuiltin("JS_SCOPE")),
            "SEARCH_META" if self.binding => Ok(Expression::Remove),
            "SEARCH_META" if self.query => Ok(Expression::MissingSearchMetadata),
            "NOW" => Ok(bound(
                Some(&Value::from_bson(Bson::DateTime(self.now))?),
                &parts,
            )),
            "USER_ROLES" => Ok(bound(Some(&Value::array(Vec::new())), &parts)),
            "CLUSTER_TIME" => match self.cluster_time {
                Some(time) => Ok(bound(
                    Some(&Value::from_bson(Bson::Timestamp(time))?),
                    &parts,
                )),
                None => Ok(Expression::UnavailableBuiltin("CLUSTER_TIME")),
            },
            "SEARCH_META" => Err(Error::new(
                6347902,
                "Location6347902",
                "search metadata is unavailable",
            )),
            _ => Err(Error::new(
                17276,
                "Location17276",
                "undefined expression variable",
            )),
        }
    }
}

fn bound(value: Option<&Value>, path: &[String]) -> Expression {
    let value = value.and_then(|value| {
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
    });
    value
        .map(Expression::Constant)
        .unwrap_or(Expression::Remove)
}
