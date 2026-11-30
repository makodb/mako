//! Initial expression values for computed projections. Operators are added
//! explicitly here so unsupported expressions never become literal objects.
use crate::error::{Error, Result};
use bson::{Bson, Document};

pub(crate) const MAX_RESULT_BYTES: usize = crate::MAX_BSON_BYTES + 16 * 1024;

pub(crate) enum Expression {
    Constant(Bson),
    Field(Vec<String>),
    Array(Vec<Expression>),
    Object(Vec<(String, Expression)>),
    Remove,
    Slice(Vec<Expression>),
}

impl Expression {
    pub fn optimize(self) -> Result<Self> {
        let expression = match self {
            Self::Array(values) => Self::Array(
                values
                    .into_iter()
                    .map(Self::optimize)
                    .collect::<Result<_>>()?,
            ),
            Self::Slice(values) => Self::Slice(
                values
                    .into_iter()
                    .map(Self::optimize)
                    .collect::<Result<_>>()?,
            ),
            Self::Object(values) => Self::Object(
                values
                    .into_iter()
                    .map(|(name, expression)| Ok((name, expression.optimize()?)))
                    .collect::<Result<_>>()?,
            ),
            value => value,
        };
        if !matches!(expression, Self::Constant(_) | Self::Remove) && expression.is_constant() {
            return Ok(expression
                .evaluate(&Document::new())?
                .map(Self::Constant)
                .unwrap_or(Self::Remove));
        }
        Ok(expression)
    }

    fn is_constant(&self) -> bool {
        match self {
            Self::Constant(_) | Self::Remove => true,
            Self::Field(_) => false,
            Self::Array(values) | Self::Slice(values) => values.iter().all(Self::is_constant),
            Self::Object(values) => values.iter().all(|(_, value)| value.is_constant()),
        }
    }

    pub fn parse(value: &Bson) -> Result<Self> {
        match value {
            Bson::String(value) if value.starts_with('$') => {
                let path = if let Some(variable) = value.strip_prefix("$$") {
                    let (name, rest) = variable.split_once('.').unwrap_or((variable, ""));
                    match name {
                        "ROOT" | "CURRENT" => rest,
                        "REMOVE" => return Ok(Self::Remove),
                        _ => {
                            return Err(Error::new(
                                17276,
                                "Location17276",
                                "undefined expression variable",
                            ))
                        }
                    }
                } else {
                    let path = &value[1..];
                    if path.is_empty() {
                        return Err(Error::new(
                            16872,
                            "Location16872",
                            "'$' is not a field path",
                        ));
                    }
                    path
                };
                let parts = if path.is_empty() {
                    Vec::new()
                } else {
                    field_path(path)?
                };
                Ok(Self::Field(parts))
            }
            Bson::Array(values) => Ok(Self::Array(
                values.iter().map(Self::parse).collect::<Result<_>>()?,
            )),
            Bson::Document(document) => {
                if let Some((operator, value)) = document
                    .iter()
                    .next()
                    .filter(|(name, _)| name.starts_with('$'))
                {
                    if document.len() != 1 {
                        return Err(Error::new(
                            15983,
                            "Location15983",
                            "an expression object must have exactly one field",
                        ));
                    }
                    match operator.as_str() {
                        "$literal" | "$const" => Ok(Self::Constant(value.clone())),
                        "$slice" => {
                            let values = value.as_array().ok_or_else(|| {
                                Error::new(
                                    28667,
                                    "Location28667",
                                    "$slice needs two or three arguments",
                                )
                            })?;
                            if !(2..=3).contains(&values.len()) {
                                return Err(Error::new(
                                    28667,
                                    "Location28667",
                                    "$slice needs two or three arguments",
                                ));
                            }
                            Ok(Self::Slice(
                                values.iter().map(Self::parse).collect::<Result<_>>()?,
                            ))
                        }
                        _ => Err(Error::unsupported(format!(
                            "expression {operator} is not implemented"
                        ))),
                    }
                } else {
                    Ok(Self::Object(
                        document
                            .iter()
                            .map(|(name, value)| Ok((name.clone(), Self::parse(value)?)))
                            .collect::<Result<_>>()?,
                    ))
                }
            }
            _ => Ok(Self::Constant(value.clone())),
        }
    }

    pub fn evaluate(&self, root: &Document) -> Result<Option<Bson>> {
        Ok(match self {
            Self::Constant(value) => Some(value.clone()),
            Self::Remove => None,
            Self::Field(path) => {
                if path.is_empty() {
                    Some(Bson::Document(root.clone()))
                } else {
                    extract(root, path)
                }
            }
            Self::Array(expressions) => {
                let mut values = Vec::new();
                let mut bytes = 5;
                for expression in expressions {
                    let value = expression.evaluate(root)?.unwrap_or(Bson::Null);
                    bytes += value_size(&value)? + values.len().to_string().len() + 2;
                    check_size(bytes)?;
                    values.push(value);
                }
                Some(Bson::Array(values))
            }
            Self::Object(expressions) => {
                let mut document = Document::new();
                let mut bytes = 5;
                for (name, expression) in expressions {
                    if let Some(value) = expression.evaluate(root)? {
                        append(&mut document, &mut bytes, name, value)?;
                    }
                }
                Some(Bson::Document(document))
            }
            Self::Slice(expressions) => {
                let values = expressions
                    .iter()
                    .map(|expression| expression.evaluate(root))
                    .collect::<Result<Vec<_>>>()?;
                if values.iter().any(|value| {
                    value.is_none() || matches!(value, Some(Bson::Null | Bson::Undefined))
                }) {
                    return Ok(Some(Bson::Null));
                }
                let Some(Bson::Array(array)) = &values[0] else {
                    return Err(Error::new(
                        28724,
                        "Location28724",
                        "first $slice argument must be an array",
                    ));
                };
                let number = |index: usize| {
                    if crate::compare::rank(values[index].as_ref().unwrap()) != 10 {
                        return Err(Error::new(
                            if index == 1 { 28725 } else { 28727 },
                            if index == 1 {
                                "Location28725"
                            } else {
                                "Location28727"
                            },
                            "$slice argument must be numeric",
                        ));
                    }
                    crate::key::numeric_integer(values[index].as_ref().unwrap())?
                        .filter(|number| i32::try_from(*number).is_ok())
                        .ok_or_else(|| {
                            Error::new(
                                if index == 1 { 28726 } else { 28728 },
                                if index == 1 {
                                    "Location28726"
                                } else {
                                    "Location28728"
                                },
                                "$slice argument must be a 32-bit integer",
                            )
                        })
                };
                let second = number(1)?;
                let (skip, limit) = if values.len() == 2 {
                    if second < 0 {
                        (
                            -(second.unsigned_abs().min(array.len() as u64) as i64),
                            second.unsigned_abs() as usize,
                        )
                    } else {
                        (0, second as usize)
                    }
                } else {
                    let limit = number(2)?;
                    if limit <= 0 {
                        return Err(Error::new(
                            28729,
                            "Location28729",
                            "$slice count must be positive",
                        ));
                    }
                    (second, limit as usize)
                };
                Some(Bson::Array(slice(array, skip, limit)))
            }
        })
    }
}

fn extract(document: &Document, path: &[String]) -> Option<Bson> {
    let value = document.get(&path[0])?;
    if path.len() == 1 {
        return Some(value.clone());
    }
    match value {
        Bson::Document(document) => extract(document, &path[1..]),
        Bson::Array(values) => Some(Bson::Array(
            values
                .iter()
                .filter_map(|value| match value {
                    Bson::Document(document) => extract(document, &path[1..]),
                    _ => None,
                })
                .collect(),
        )),
        _ => None,
    }
}

pub(crate) fn field_path(path: &str) -> Result<Vec<String>> {
    if path.is_empty() {
        return Err(Error::new(40352, "Location40352", "field path is empty"));
    }
    if path.ends_with('.') {
        return Err(Error::new(40353, "Location40353", "field path ends in '.'"));
    }
    let parts: Vec<_> = path.split('.').map(str::to_owned).collect();
    for part in &parts {
        if part.is_empty() {
            return Err(Error::new(
                15998,
                "Location15998",
                "field path contains an empty component",
            ));
        }
        if part.starts_with('$') {
            return Err(Error::new(
                16410,
                "Location16410",
                "field path component starts with '$'",
            ));
        }
    }
    if parts.len() > 128 {
        return Err(Error::bad_value("field path exceeds nesting limit"));
    }
    Ok(parts)
}

pub(crate) fn slice(values: &[Bson], skip: i64, limit: usize) -> Vec<Bson> {
    let start = if skip < 0 {
        values.len().saturating_sub(skip.unsigned_abs() as usize)
    } else {
        (skip as usize).min(values.len())
    };
    values[start..].iter().take(limit).cloned().collect()
}

pub(crate) fn value_size(value: &Bson) -> Result<usize> {
    // Borrow the value while measuring it; never clone a large value just to
    // check whether the next output field fits.
    bson::to_vec(&std::collections::BTreeMap::from([("", value)]))
        .map(|bytes| bytes.len() - 7)
        .map_err(|error| Error::new(1, "InternalError", error.to_string()))
}

pub(crate) fn check_size(bytes: usize) -> Result<()> {
    if bytes > MAX_RESULT_BYTES {
        return Err(Error::new(
            10334,
            "BSONObjectTooLarge",
            "projected document exceeds the BSON result limit",
        ));
    }
    Ok(())
}

pub(crate) fn append(
    document: &mut Document,
    bytes: &mut usize,
    name: &str,
    value: Bson,
) -> Result<()> {
    if let Some(old) = document.get(name) {
        *bytes -= name.len() + 2 + value_size(old)?;
    }
    *bytes += name.len() + 2 + value_size(&value)?;
    check_size(*bytes)?;
    document.insert(name, value);
    Ok(())
}
